//! An unofficial client for Firebase Authentication's REST API (Identity Toolkit and Secure
//! Token), as the Firebase JS SDK uses it: password, anonymous and custom-token sign-in, profile
//! photo updates and ID-token refresh. [`Auth`] keeps one session fresh and saves it through a
//! [`SessionStore`] the application provides (a file, the browser's storage, a keychain…).
//!
//! The project's Web API key is the application's: it is passed in on sign-in and kept in the
//! session. The HTTP client is the application's too, so it picks TLS, timeouts and the user
//! agent. Builds for native targets and `wasm32-unknown-unknown`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

const IDENTITY_TOOLKIT: &str = "https://identitytoolkit.googleapis.com/v1";
const SECURE_TOKEN: &str = "https://securetoken.googleapis.com/v1/token";
const REFRESH_MARGIN_MS: u64 = 120_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Firebase refused: its error code (`INVALID_PASSWORD`, `TOKEN_EXPIRED`…), or `HTTP_<status>`
    /// when the body had none.
    #[error("auth failed: {code}")]
    Api { code: String },
    #[error("not signed in")]
    NotSignedIn,
    #[error("network: {0}")]
    Network(String),
    #[error("decode: {0}")]
    Decode(String),
    /// A [`SessionStore`] could not save or clear.
    #[error("storage: {0}")]
    Storage(String),
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            Error::Decode(e.to_string())
        } else {
            Error::Network(e.to_string())
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Decode(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// A signed-in Firebase user. Stores serialize it as it is (snake_case field names): renaming a
/// field signs everyone out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSession {
    pub uid: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub api_key: String,
    pub refresh_token: String,
    pub id_token: Option<String>,
    pub expires_at_ms: u64,
}

impl AuthSession {
    /// A guest's session: Firebase's anonymous accounts have neither an email nor a name.
    pub fn is_anonymous(&self) -> bool {
        self.email.is_none() && self.display_name.is_none()
    }

    pub fn needs_refresh(&self, now_ms: u64) -> bool {
        self.id_token.is_none() || self.expires_at_ms <= now_ms + REFRESH_MARGIN_MS
    }

    /// The session the Firebase JS SDK keeps in a page's `localStorage`: `key` is its
    /// `firebase:authUser:<apiKey>:<appName>` key, `user` the JSON stored under it.
    pub fn from_web_sdk_user(key: &str, user: &serde_json::Value) -> Result<Self> {
        let missing = |what: &str| Error::Decode(format!("no {what} in the stored user"));
        let api_key = user["apiKey"]
            .as_str()
            .map(String::from)
            .or_else(|| key.split(':').nth(2).map(String::from))
            .ok_or_else(|| missing("api key"))?;
        let tokens = &user["stsTokenManager"];
        Ok(AuthSession {
            uid: user["uid"]
                .as_str()
                .ok_or_else(|| missing("uid"))?
                .to_string(),
            email: user["email"].as_str().map(String::from),
            display_name: user["displayName"].as_str().map(String::from),
            api_key,
            refresh_token: tokens["refreshToken"]
                .as_str()
                .ok_or_else(|| missing("refresh token"))?
                .to_string(),
            id_token: tokens["accessToken"].as_str().map(String::from),
            expires_at_ms: tokens["expirationTime"].as_u64().unwrap_or_default(),
        })
    }
}

/// Where [`Auth`] keeps the session between runs.
pub trait SessionStore: Send + Sync {
    fn load(&self) -> Option<AuthSession>;
    fn save(&self, session: &AuthSession) -> Result<()>;
    fn clear(&self) -> Result<()>;
}

#[derive(Default)]
pub struct MemorySessionStore {
    session: std::sync::Mutex<Option<AuthSession>>,
}

impl SessionStore for MemorySessionStore {
    fn load(&self) -> Option<AuthSession> {
        self.session.lock().ok()?.clone()
    }

    fn save(&self, session: &AuthSession) -> Result<()> {
        if let Ok(mut s) = self.session.lock() {
            *s = Some(session.clone());
        }
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        if let Ok(mut s) = self.session.lock() {
            *s = None;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasswordSignInResponse {
    local_id: String,
    email: Option<String>,
    display_name: Option<String>,
    id_token: String,
    refresh_token: String,
    expires_in: String,
}

#[derive(Deserialize)]
struct RefreshResponse {
    id_token: String,
    refresh_token: String,
    expires_in: String,
    user_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomTokenResponse {
    id_token: String,
    refresh_token: String,
    expires_in: String,
}

#[derive(Deserialize)]
struct LookupResponse {
    #[serde(default)]
    users: Vec<LookupUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LookupUser {
    local_id: String,
    email: Option<String>,
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct FirebaseErrorBody {
    error: FirebaseErrorDetail,
}

#[derive(Deserialize)]
struct FirebaseErrorDetail {
    message: String,
}

#[derive(Clone)]
pub struct FirebaseAuth {
    http: reqwest::Client,
    identity_toolkit: String,
    secure_token: String,
}

impl FirebaseAuth {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            identity_toolkit: IDENTITY_TOOLKIT.into(),
            secure_token: SECURE_TOKEN.into(),
        }
    }

    /// The same client against other hosts (a test server) instead of Google's: Identity
    /// Toolkit's `…/v1` base and Secure Token's `…/v1/token` endpoint.
    pub fn with_hosts(
        mut self,
        identity_toolkit: impl Into<String>,
        secure_token: impl Into<String>,
    ) -> Self {
        self.identity_toolkit = identity_toolkit.into();
        self.secure_token = secure_token.into();
        self
    }

    pub async fn sign_in_with_password(
        &self,
        credentials: PasswordCredentials<'_>,
    ) -> Result<AuthSession> {
        let url = format!(
            "{}/accounts:signInWithPassword?key={}",
            self.identity_toolkit, credentials.api_key
        );
        let body = serde_json::json!({
            "email": credentials.email,
            "password": credentials.password,
            "returnSecureToken": true,
        });
        let res = self.http.post(url).json(&body).send().await?;
        let parsed: PasswordSignInResponse = parse_firebase(res).await?;
        Ok(AuthSession {
            uid: parsed.local_id,
            email: parsed.email,
            display_name: parsed.display_name,
            api_key: credentials.api_key.to_string(),
            refresh_token: parsed.refresh_token,
            id_token: Some(parsed.id_token),
            expires_at_ms: now_ms() + expires_in_ms(&parsed.expires_in),
        })
    }

    /// A new anonymous account, as the Firebase SDK's `signInAnonymously` makes one
    /// (`accounts:signUp` with no email or password): how a guest without an
    /// account joins through an invite link.
    pub async fn sign_in_anonymously(&self, api_key: &str) -> Result<AuthSession> {
        let url = format!("{}/accounts:signUp?key={api_key}", self.identity_toolkit);
        let body = serde_json::json!({ "returnSecureToken": true });
        let res = self.http.post(url).json(&body).send().await?;
        let parsed: PasswordSignInResponse = parse_firebase(res).await?;
        Ok(AuthSession {
            uid: parsed.local_id,
            email: None,
            display_name: None,
            api_key: api_key.to_string(),
            refresh_token: parsed.refresh_token,
            id_token: Some(parsed.id_token),
            expires_at_ms: now_ms() + expires_in_ms(&parsed.expires_in),
        })
    }

    pub async fn sign_in_with_custom_token(
        &self,
        api_key: &str,
        token: &str,
    ) -> Result<AuthSession> {
        let url = format!(
            "{}/accounts:signInWithCustomToken?key={api_key}",
            self.identity_toolkit
        );
        let body = serde_json::json!({ "token": token, "returnSecureToken": true });
        let res = self.http.post(url).json(&body).send().await?;
        let parsed: CustomTokenResponse = parse_firebase(res).await?;
        let lookup = self.lookup(api_key, &parsed.id_token).await?;
        Ok(AuthSession {
            uid: lookup.local_id,
            email: lookup.email,
            display_name: lookup.display_name,
            api_key: api_key.to_string(),
            refresh_token: parsed.refresh_token,
            id_token: Some(parsed.id_token),
            expires_at_ms: now_ms() + expires_in_ms(&parsed.expires_in),
        })
    }

    async fn lookup(&self, api_key: &str, id_token: &str) -> Result<LookupUser> {
        let url = format!("{}/accounts:lookup?key={api_key}", self.identity_toolkit);
        let res = self
            .http
            .post(url)
            .json(&serde_json::json!({ "idToken": id_token }))
            .send()
            .await?;
        let parsed: LookupResponse = parse_firebase(res).await?;
        parsed.users.into_iter().next().ok_or(Error::Api {
            code: "USER_NOT_FOUND".into(),
        })
    }

    /// Sets the account's `photoURL`, as the Firebase SDK's `updateProfile` does.
    pub async fn update_photo_url(
        &self,
        api_key: &str,
        id_token: &str,
        photo_url: &str,
    ) -> Result<()> {
        let url = format!("{}/accounts:update?key={api_key}", self.identity_toolkit);
        let res = self
            .http
            .post(url)
            .json(&update_profile_body(id_token, photo_url))
            .send()
            .await?;
        let _: serde_json::Value = parse_firebase(res).await?;
        Ok(())
    }

    pub async fn refresh(&self, session: &AuthSession) -> Result<AuthSession> {
        let url = format!("{}?key={}", self.secure_token, session.api_key);
        let body = serde_json::json!({
            "grant_type": "refresh_token",
            "refresh_token": session.refresh_token,
        });
        let res = self.http.post(url).json(&body).send().await?;
        let parsed: RefreshResponse = parse_firebase(res).await?;
        if parsed.user_id != session.uid {
            return Err(Error::Api {
                code: "USER_MISMATCH".into(),
            });
        }
        Ok(AuthSession {
            refresh_token: parsed.refresh_token,
            id_token: Some(parsed.id_token),
            expires_at_ms: now_ms() + expires_in_ms(&parsed.expires_in),
            ..session.clone()
        })
    }
}

pub struct PasswordCredentials<'a> {
    pub api_key: &'a str,
    pub email: &'a str,
    pub password: &'a str,
}

fn update_profile_body(id_token: &str, photo_url: &str) -> serde_json::Value {
    serde_json::json!({ "idToken": id_token, "photoUrl": photo_url, "returnSecureToken": true })
}

fn expires_in_ms(raw: &str) -> u64 {
    raw.parse::<u64>().unwrap_or(3600) * 1000
}

async fn parse_firebase<T: serde::de::DeserializeOwned>(res: reqwest::Response) -> Result<T> {
    let status = res.status();
    let text = res.text().await?;
    if status.is_success() {
        return Ok(serde_json::from_str(&text)?);
    }
    let code = serde_json::from_str::<FirebaseErrorBody>(&text)
        .map(|b| b.error.message)
        .unwrap_or_else(|_| format!("HTTP_{}", status.as_u16()));
    Err(Error::Api { code })
}

pub struct Auth {
    firebase: FirebaseAuth,
    store: Arc<dyn SessionStore>,
    current: Mutex<Option<AuthSession>>,
    snapshot: std::sync::Mutex<Option<AuthSession>>,
}

impl Auth {
    pub fn new(firebase: FirebaseAuth, store: Arc<dyn SessionStore>) -> Self {
        let loaded = store.load();
        Self {
            firebase,
            store,
            current: Mutex::new(loaded.clone()),
            snapshot: std::sync::Mutex::new(loaded),
        }
    }

    pub async fn session(&self) -> Option<AuthSession> {
        self.current.lock().await.clone()
    }

    pub fn session_snapshot(&self) -> Option<AuthSession> {
        self.snapshot.lock().ok()?.clone()
    }

    fn publish(&self, session: Option<AuthSession>) {
        if let Ok(mut s) = self.snapshot.lock() {
            *s = session;
        }
    }

    pub async fn set_session(&self, session: AuthSession) -> Result<()> {
        self.store.save(&session)?;
        self.publish(Some(session.clone()));
        *self.current.lock().await = Some(session);
        Ok(())
    }

    pub async fn sign_in_with_password(
        &self,
        credentials: PasswordCredentials<'_>,
    ) -> Result<AuthSession> {
        let session = self.firebase.sign_in_with_password(credentials).await?;
        self.set_session(session.clone()).await?;
        Ok(session)
    }

    pub async fn sign_in_with_custom_token(
        &self,
        api_key: &str,
        token: &str,
    ) -> Result<AuthSession> {
        let session = self
            .firebase
            .sign_in_with_custom_token(api_key, token)
            .await?;
        self.set_session(session.clone()).await?;
        Ok(session)
    }

    /// Signs in as a guest (a new anonymous Firebase account).
    pub async fn sign_in_anonymously(&self, api_key: &str) -> Result<AuthSession> {
        let session = self.firebase.sign_in_anonymously(api_key).await?;
        self.set_session(session.clone()).await?;
        Ok(session)
    }

    pub async fn sign_out(&self) -> Result<()> {
        self.store.clear()?;
        self.publish(None);
        *self.current.lock().await = None;
        Ok(())
    }

    pub async fn uid(&self) -> Result<String> {
        self.session()
            .await
            .map(|s| s.uid)
            .ok_or(Error::NotSignedIn)
    }

    pub async fn id_token(&self) -> Result<String> {
        self.token(false).await
    }

    pub async fn refreshed_id_token(&self) -> Result<String> {
        self.token(true).await
    }

    /// Sets the signed-in account's photo, then takes a fresh token that carries it.
    pub async fn update_photo_url(&self, photo_url: &str) -> Result<()> {
        let token = self.id_token().await?;
        let api_key = self
            .session()
            .await
            .map(|s| s.api_key)
            .ok_or(Error::NotSignedIn)?;
        self.firebase
            .update_photo_url(&api_key, &token, photo_url)
            .await?;
        self.refreshed_id_token().await.map(|_| ())
    }

    async fn token(&self, force: bool) -> Result<String> {
        let mut guard = self.current.lock().await;
        let session = guard.as_ref().ok_or(Error::NotSignedIn)?;
        if !force
            && !session.needs_refresh(now_ms())
            && let Some(token) = &session.id_token
        {
            return Ok(token.clone());
        }
        let refreshed = self.firebase.refresh(session).await?;
        self.store.save(&refreshed)?;
        self.publish(Some(refreshed.clone()));
        let token = refreshed.id_token.clone().unwrap_or_default();
        *guard = Some(refreshed);
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(expires_at_ms: u64, id_token: Option<&str>) -> AuthSession {
        AuthSession {
            uid: "u".into(),
            email: None,
            display_name: None,
            api_key: "k".into(),
            refresh_token: "r".into(),
            id_token: id_token.map(Into::into),
            expires_at_ms,
        }
    }

    #[test]
    fn refreshes_before_expiry() {
        assert!(!session(1_000_000, Some("t")).needs_refresh(800_000));
        assert!(session(1_000_000, Some("t")).needs_refresh(900_000));
        assert!(session(u64::MAX, None).needs_refresh(0));
    }

    #[test]
    fn photo_update_body_matches_the_sdk() {
        assert_eq!(
            update_profile_body("tok", "https://x/y.jpg"),
            serde_json::json!({"idToken": "tok", "photoUrl": "https://x/y.jpg", "returnSecureToken": true})
        );
    }

    #[tokio::test]
    async fn uses_cached_token_without_network() {
        let store = Arc::new(MemorySessionStore::default());
        store.save(&session(u64::MAX / 2, Some("cached"))).unwrap();
        let auth = Auth::new(FirebaseAuth::new(reqwest::Client::new()), store);
        assert_eq!(auth.id_token().await.unwrap(), "cached");
        assert_eq!(auth.uid().await.unwrap(), "u");
    }

    /// A session saved by an earlier release must still load: the field names are the
    /// stores' format.
    #[test]
    fn a_saved_session_still_loads() {
        let saved = r#"{
  "uid": "u1",
  "email": "a@b.c",
  "display_name": "Amy",
  "api_key": "KEY",
  "refresh_token": "r1",
  "id_token": "t1",
  "expires_at_ms": 1700000000000
}"#;
        let session: AuthSession = serde_json::from_str(saved).unwrap();
        assert_eq!(
            session,
            AuthSession {
                uid: "u1".into(),
                email: Some("a@b.c".into()),
                display_name: Some("Amy".into()),
                api_key: "KEY".into(),
                refresh_token: "r1".into(),
                id_token: Some("t1".into()),
                expires_at_ms: 1_700_000_000_000,
            }
        );
        assert_eq!(
            serde_json::to_value(&session).unwrap(),
            serde_json::from_str::<serde_json::Value>(saved).unwrap()
        );
        let guest = r#"{"uid":"g","email":null,"display_name":null,"api_key":"KEY","refresh_token":"r","id_token":null,"expires_at_ms":0}"#;
        assert!(
            serde_json::from_str::<AuthSession>(guest)
                .unwrap()
                .is_anonymous()
        );
    }

    #[test]
    fn maps_the_web_sdk_user() {
        let user = serde_json::json!({
            "uid": "u1",
            "email": "a@b.c",
            "apiKey": "KEY",
            "stsTokenManager": {"refreshToken": "r", "accessToken": "a", "expirationTime": 5}
        });
        let s = AuthSession::from_web_sdk_user("firebase:authUser:OTHER:[DEFAULT]", &user).unwrap();
        assert_eq!(s.uid, "u1");
        assert_eq!(s.api_key, "KEY");
        assert_eq!(s.id_token.as_deref(), Some("a"));
        assert_eq!(s.expires_at_ms, 5);
    }

    #[test]
    fn web_sdk_user_falls_back_to_the_key_for_the_api_key() {
        let user = serde_json::json!({"uid": "u1", "stsTokenManager": {"refreshToken": "r"}});
        let s = AuthSession::from_web_sdk_user("firebase:authUser:KEY:[DEFAULT]", &user).unwrap();
        assert_eq!(s.api_key, "KEY");
        assert_eq!(s.id_token, None);
        let no_refresh = serde_json::json!({"uid": "u1", "apiKey": "KEY"});
        assert!(AuthSession::from_web_sdk_user("k", &no_refresh).is_err());
    }

    #[tokio::test]
    async fn signed_out_has_no_token() {
        let auth = Auth::new(
            FirebaseAuth::new(reqwest::Client::new()),
            Arc::new(MemorySessionStore::default()),
        );
        assert!(matches!(auth.id_token().await, Err(Error::NotSignedIn)));
        assert!(auth.session_snapshot().is_none());
    }
}
