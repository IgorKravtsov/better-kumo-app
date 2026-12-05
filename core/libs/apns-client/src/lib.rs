//! Sends notifications through the Apple Push Notification service (APNs) HTTP/2 API with
//! token-based authentication: an ES256 JWT signed with the team's `.p8` key, reused for 50
//! minutes (Apple accepts a token for an hour and refuses one renewed too often).
//!
//! The payload is the application's (`{"aps": {...}, ...}`); this crate sends it to one
//! device and says whether the device token is no longer valid.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};

const PRODUCTION: &str = "https://api.push.apple.com";
const SANDBOX: &str = "https://api.sandbox.push.apple.com";
const TOKEN_LIFETIME_SECS: u64 = 50 * 60;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The key is not a PKCS#8 EC private key (Apple's `.p8` file), or signing failed.
    #[error(transparent)]
    Key(#[from] jsonwebtoken::errors::Error),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    /// APNs refused the notification (400 or 410) for a reason other than the device token.
    #[error("APNs rejected: {0}")]
    Rejected(String),
    #[error("APNs {status}: {body}")]
    Status { status: u16, body: String },
    #[error("poisoned")]
    Poisoned,
}

/// What became of a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// The device token is bad or no longer registered: stop sending to it.
    InvalidToken,
}

/// Who sends, and to which app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    /// The Apple Developer team id (the JWT's `iss`).
    pub team_id: String,
    /// The id of the `.p8` key (the JWT's `kid`).
    pub key_id: String,
    /// The app's bundle id (`apns-topic`).
    pub topic: String,
    /// APNs' development environment rather than production.
    pub sandbox: bool,
}

pub struct Apns {
    credentials: Credentials,
    key: EncodingKey,
    host: String,
    http: reqwest::Client,
    jwt: Mutex<Option<(String, u64)>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

impl Apns {
    /// `key_pem` is the `.p8` file's contents. `http` must be able to speak HTTP/2.
    pub fn new(
        http: reqwest::Client,
        credentials: Credentials,
        key_pem: &[u8],
    ) -> Result<Self, Error> {
        let key = EncodingKey::from_ec_pem(key_pem)?;
        let host = if credentials.sandbox {
            SANDBOX
        } else {
            PRODUCTION
        }
        .to_string();
        Ok(Self {
            credentials,
            key,
            host,
            http,
            jwt: Mutex::new(None),
        })
    }

    /// Another APNs host (a test server) instead of Apple's.
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    /// The provider token, signed again once it is 50 minutes old.
    pub fn token(&self) -> Result<String, Error> {
        let mut cached = self.jwt.lock().map_err(|_| Error::Poisoned)?;
        if let Some((jwt, issued)) = cached.as_ref()
            && now_secs() < issued + TOKEN_LIFETIME_SECS
        {
            return Ok(jwt.clone());
        }
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.credentials.key_id.clone());
        let issued = now_secs();
        let claims = json!({ "iss": self.credentials.team_id, "iat": issued });
        let jwt = jsonwebtoken::encode(&header, &claims, &self.key)?;
        *cached = Some((jwt.clone(), issued));
        Ok(jwt)
    }

    /// Sends an alert (`apns-push-type: alert`, priority 10) with `payload` to one device.
    pub async fn send(&self, device_token: &str, payload: &Value) -> Result<Outcome, Error> {
        let res = self
            .http
            .post(format!("{}/3/device/{device_token}", self.host))
            .bearer_auth(self.token()?)
            .header("apns-topic", &self.credentials.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .json(payload)
            .timeout(TIMEOUT)
            .send()
            .await?;
        match res.status().as_u16() {
            200 => Ok(Outcome::Delivered),
            400 | 410 => {
                let text = res.text().await.unwrap_or_default();
                if text.contains("BadDeviceToken") || text.contains("Unregistered") {
                    Ok(Outcome::InvalidToken)
                } else {
                    Err(Error::Rejected(text))
                }
            }
            status => Err(Error::Status {
                status,
                body: res.text().await.unwrap_or_default(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    const TEST_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgO1tRImgfoxucZ3ov
L91F1/6E161tbBWByrm3pllvcNChRANCAAQq4michGbNlyLBIPpx2icv9KgraS30
yFZoHbshe5hHGmeZAyghIZ8vktMST5G7S9AFaYGbigH81DrGZZ8ImGb3
-----END PRIVATE KEY-----";

    fn apns() -> Apns {
        Apns::new(
            reqwest::Client::new(),
            Credentials {
                team_id: "TEAM123456".into(),
                key_id: "KEY1234567".into(),
                topic: "com.example.app".into(),
                sandbox: true,
            },
            TEST_KEY.as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn signs_and_reuses_the_jwt() {
        let apns = apns();
        assert_eq!(apns.host, SANDBOX);
        let jwt = apns.token().unwrap();
        assert_eq!(jwt.split('.').count(), 3);
        assert_eq!(apns.token().unwrap(), jwt);
    }

    #[test]
    fn refuses_a_key_that_is_not_a_p8() {
        let credentials = Credentials {
            team_id: "T".into(),
            key_id: "K".into(),
            topic: "t".into(),
            sandbox: false,
        };
        assert!(matches!(
            Apns::new(reqwest::Client::new(), credentials, b"nope"),
            Err(Error::Key(_))
        ));
    }

    /// An APNs stand-in answering `status` and `body`; returns its URL and the requests.
    async fn fake_apns(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn sends_an_alert_to_the_device() {
        let (host, seen) = fake_apns(200, "").await;
        let outcome = apns()
            .with_host(host)
            .send("abc123", &json!({ "aps": { "alert": "hi" } }))
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::Delivered);
        let request = seen.lock().unwrap()[0].clone();
        assert!(request.starts_with("post /3/device/abc123 "));
        assert!(request.contains("\r\napns-topic: com.example.app\r\n"));
        assert!(request.contains("\r\napns-push-type: alert\r\n"));
        assert!(request.contains("\r\napns-priority: 10\r\n"));
        assert!(request.contains("\r\nauthorization: bearer "));
    }

    #[tokio::test]
    async fn a_dead_token_is_reported_not_failed() {
        let (host, _) = fake_apns(410, r#"{"reason":"Unregistered"}"#).await;
        let outcome = apns()
            .with_host(host)
            .send("abc", &json!({}))
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::InvalidToken);
    }

    #[tokio::test]
    async fn other_refusals_are_errors() {
        let (host, _) = fake_apns(400, r#"{"reason":"PayloadTooLarge"}"#).await;
        let error = apns()
            .with_host(host)
            .send("abc", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"APNs rejected: {"reason":"PayloadTooLarge"}"#
        );
        let (host, _) = fake_apns(500, "down").await;
        let error = apns()
            .with_host(host)
            .send("abc", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "APNs 500: down");
    }
}
