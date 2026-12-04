//! Room lookup and ICE servers (`gs.daily.co`), as daily-js 0.92.2's call machine does them
//! before opening the signalling socket.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

pub const GEO_LOOKUP_BASE: &str = "https://gs.daily.co";
pub const DAILY_JS_VERSION: &str = "0.92.2";

#[derive(Debug, thiserror::Error)]
pub enum RoomError {
    #[error("not a Daily room URL: {0}")]
    BadUrl(String),
    #[error("room lookup failed: {0}")]
    Http(String),
    #[error("the room does not exist")]
    NoRoom,
    #[error("room lookup refused: {0}")]
    Refused(String),
    #[error("room lookup answer without a signalling worker")]
    NoWorker,
}

/// `https://<domain>.daily.co/<room>` split into the parts the lookup needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomUrl {
    pub domain: String,
    pub room: String,
}

impl RoomUrl {
    pub fn parse(url: &str) -> Result<Self, RoomError> {
        let bad = || RoomError::BadUrl(url.to_string());
        let parsed = Url::parse(url).map_err(|_| bad())?;
        let host = parsed.host_str().ok_or_else(bad)?;
        let domain = host
            .split('.')
            .next()
            .filter(|d| !d.is_empty())
            .ok_or_else(bad)?;
        let room = parsed.path().trim_matches('/');
        if room.is_empty() || room.contains('/') {
            return Err(bad());
        }
        Ok(Self {
            domain: domain.to_string(),
            room: room.to_string(),
        })
    }
}

/// `aboutClient`, as daily-js reports itself.
pub fn about_client() -> Value {
    serde_json::json!({ "library": "daily-js", "version": DAILY_JS_VERSION })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    pub worker_id: String,
    pub wss_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Urls {
    One(String),
    Many(Vec<String>),
}

impl Urls {
    pub fn to_vec(&self) -> Vec<String> {
        match self {
            Urls::One(u) => vec![u.clone()],
            Urls::Many(v) => v.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IceServer {
    pub urls: Urls,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IceConfig {
    #[serde(default)]
    pub ice_servers: Vec<IceServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ice_transport_policy: Option<String>,
    /// Expiry, seconds since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exp: Option<f64>,
}

impl IceConfig {
    /// daily-js's fallback when no ICE config is available.
    pub fn google_stun() -> Self {
        Self {
            ice_servers: vec![IceServer {
                urls: Urls::One("stun:stun.l.google.com:19302".into()),
                username: None,
                credential: None,
            }],
            ice_transport_policy: None,
            exp: None,
        }
    }
}

/// The meeting token's claims as the lookup echoes them (`joinProps`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct JoinProps {
    /// `user_name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub u: Option<String>,
    /// `user_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ud: Option<String>,
    /// `is_owner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub o: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The answer of `rooms/check` (daily-js keeps it as `meetingPrivacy`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomInfo {
    #[serde(default)]
    pub room_name: Option<String>,
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub worker: Option<Worker>,
    #[serde(default)]
    pub sig_authz: Option<String>,
    #[serde(default)]
    pub ice_config: Option<IceConfig>,
    #[serde(default)]
    pub join_props: Option<JoinProps>,
    #[serde(default)]
    pub need_to_request: Option<bool>,
    #[serde(default)]
    pub access_level: Option<String>,
    #[serde(default)]
    pub geo_group: Option<String>,
    #[serde(default)]
    pub error: Option<Value>,
    #[serde(default)]
    pub permissions: Option<Value>,
    #[serde(default)]
    pub domain_props: Option<Value>,
    #[serde(default)]
    pub room_props: Option<Value>,
}

impl RoomInfo {
    /// The meeting string the signalling server knows the call by: `domain/roomName`.
    pub fn mtg_str(&self, url: &RoomUrl) -> String {
        format!(
            "{}/{}",
            url.domain,
            self.room_name.as_deref().unwrap_or(&url.room)
        )
    }

    pub fn token_error(&self) -> Option<&str> {
        self.join_props.as_ref().and_then(|p| p.error.as_deref())
    }
}

/// Looks rooms up and fetches ICE servers. `base` is `https://gs.daily.co` except in tests.
#[derive(Clone)]
pub struct RoomClient {
    http: reqwest::Client,
    base: String,
}

impl RoomClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self::with_base(http, GEO_LOOKUP_BASE)
    }

    pub fn with_base(http: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into().trim_end_matches('/').to_string(),
        }
    }

    /// `POST /rooms/check/{domain}/{room}` with the form `aboutClient`, `sessionId`, `joinToken`.
    pub async fn check(
        &self,
        url: &RoomUrl,
        session_id: &str,
        token: &str,
    ) -> Result<RoomInfo, RoomError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("aboutClient", &about_client().to_string())
            .append_pair("sessionId", session_id)
            .append_pair("joinToken", token)
            .finish();
        let resp = self
            .http
            .post(format!(
                "{}/rooms/check/{}/{}",
                self.base, url.domain, url.room
            ))
            .header("Content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| RoomError::Http(e.to_string()))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| RoomError::Http(e.to_string()))?;
        if !status.is_success() {
            return Err(RoomError::Http(format!("{status}: {text}")));
        }
        let value: Value =
            serde_json::from_str(&text).map_err(|e| RoomError::Http(e.to_string()))?;
        if value.is_null() || value.as_object().is_some_and(|o| o.is_empty()) {
            return Err(RoomError::NoRoom);
        }
        let info: RoomInfo =
            serde_json::from_value(value).map_err(|e| RoomError::Http(e.to_string()))?;
        if info.need_to_request.is_none() {
            return Err(match &info.error {
                Some(Value::String(e)) => RoomError::Refused(e.clone()),
                Some(e) => RoomError::Refused(e.to_string()),
                None => RoomError::Refused("Unable to find that meeting".into()),
            });
        }
        if info.worker.as_ref().is_none_or(|w| w.wss_uri.is_empty()) {
            return Err(RoomError::NoWorker);
        }
        Ok(info)
    }

    /// `GET /rooms/ice/{domain}/{room}` → `{iceConfig}`.
    pub async fn ice(&self, url: &RoomUrl) -> Result<IceConfig, RoomError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            ice_config: Option<IceConfig>,
        }
        let resp = self
            .http
            .get(format!(
                "{}/rooms/ice/{}/{}",
                self.base, url.domain, url.room
            ))
            .send()
            .await
            .map_err(|e| RoomError::Http(e.to_string()))?;
        let answer: Answer = resp
            .json()
            .await
            .map_err(|e| RoomError::Http(e.to_string()))?;
        answer
            .ice_config
            .ok_or_else(|| RoomError::Http("no iceConfig".into()))
    }
}

/// daily-js retries a failed signalling connection on the alternate host (`.wss.` → `-wss.`).
pub fn alt_wss_uri(uri: &str) -> String {
    uri.replacen(".wss.", "-wss.", 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_room_urls() {
        assert_eq!(
            RoomUrl::parse("https://kumospace.daily.co/AbC123").unwrap(),
            RoomUrl {
                domain: "kumospace".into(),
                room: "AbC123".into()
            }
        );
        assert!(RoomUrl::parse("https://kumospace.daily.co/").is_err());
        assert!(RoomUrl::parse("nonsense").is_err());
    }

    #[test]
    fn room_info_mtg_str_and_alt_uri() {
        let info: RoomInfo = serde_json::from_value(serde_json::json!({
            "roomName": "AbC123", "needToRequest": false,
            "worker": {"workerId": "w-1", "wssUri": "wss://eu.wss.daily.co/w-1"},
            "joinProps": {"u": "Ada", "ud": "entity-1"}
        }))
        .unwrap();
        let url = RoomUrl::parse("https://kumospace.daily.co/AbC123").unwrap();
        assert_eq!(info.mtg_str(&url), "kumospace/AbC123");
        assert_eq!(info.join_props.unwrap().ud.as_deref(), Some("entity-1"));
        assert_eq!(
            alt_wss_uri("wss://eu.wss.daily.co/w-1"),
            "wss://eu-wss.daily.co/w-1"
        );
    }
}
