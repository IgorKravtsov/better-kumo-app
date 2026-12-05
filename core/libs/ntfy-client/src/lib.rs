//! Publishes notifications to an [ntfy](https://ntfy.sh) server: one JSON `POST` to the
//! server's root with the topic in the body.

use std::time::Duration;

use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request failed; the error carries no URL, since a server's URL can hold a private
    /// path.
    #[error(transparent)]
    Http(reqwest::Error),
    /// The server refused. Only the status: a server may echo the notification back.
    #[error("ntfy {0}")]
    Status(reqwest::StatusCode),
}

/// A button that opens `url` (ntfy's `view` action).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewAction {
    pub label: String,
    pub url: String,
    /// Dismiss the notification when tapped.
    pub clear: bool,
}

/// One notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub title: String,
    pub message: String,
    /// 1 (min) to 5 (max); 3 is ntfy's default.
    pub priority: u8,
    /// Tags; emoji short codes show as emoji.
    pub tags: Vec<String>,
    /// Opened when the notification is tapped.
    pub click: Option<String>,
    pub actions: Vec<ViewAction>,
}

impl Message {
    /// The JSON body ntfy's publish endpoint takes.
    pub fn to_json(&self) -> serde_json::Value {
        let mut body = json!({
            "topic": self.topic,
            "title": self.title,
            "message": self.message,
            "priority": self.priority,
            "tags": self.tags,
        });
        if let Some(click) = &self.click {
            body["click"] = json!(click);
        }
        if !self.actions.is_empty() {
            body["actions"] = self
                .actions
                .iter()
                .map(|a| json!({ "action": "view", "label": a.label, "url": a.url, "clear": a.clear }))
                .collect();
        }
        body
    }
}

/// An ntfy server, e.g. `https://ntfy.sh`.
#[derive(Clone)]
pub struct Ntfy {
    server: String,
    http: reqwest::Client,
}

impl Ntfy {
    pub fn new(http: reqwest::Client, server: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            http,
        }
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub async fn publish(&self, message: &Message) -> Result<(), Error> {
        let res = self
            .http
            .post(&self.server)
            .json(&message.to_json())
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| Error::Http(e.without_url()))?;
        if !res.status().is_success() {
            return Err(Error::Status(res.status()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// A server answering `status`; returns its URL and the requests it got.
    async fn fake_server(status: u16) -> (String, Arc<Mutex<Vec<String>>>) {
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
                    .push(String::from_utf8_lossy(&buf[..n]).to_string());
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        (format!("http://{addr}/private-path"), seen)
    }

    fn message() -> Message {
        Message {
            topic: "t".into(),
            title: "Amy".into(),
            message: "hi".into(),
            priority: 4,
            tags: vec!["wave".into()],
            click: Some("app://person?id=1".into()),
            actions: vec![ViewAction {
                label: "Open".into(),
                url: "app://person?id=1&via=phone".into(),
                clear: true,
            }],
        }
    }

    #[test]
    fn the_body_is_ntfys_json() {
        assert_eq!(
            message().to_json(),
            json!({
                "topic": "t", "title": "Amy", "message": "hi", "priority": 4, "tags": ["wave"],
                "click": "app://person?id=1",
                "actions": [{ "action": "view", "label": "Open", "url": "app://person?id=1&via=phone", "clear": true }],
            })
        );
        let plain = Message {
            click: None,
            actions: Vec::new(),
            ..message()
        };
        assert!(plain.to_json().get("click").is_none());
        assert!(plain.to_json().get("actions").is_none());
    }

    #[tokio::test]
    async fn publishes_to_the_server() {
        let (server, seen) = fake_server(200).await;
        Ntfy::new(reqwest::Client::new(), &server)
            .publish(&message())
            .await
            .unwrap();
        let request = seen.lock().unwrap()[0].clone();
        assert!(request.starts_with("POST /private-path HTTP/1.1"));
        assert!(request.contains(r#""title":"Amy""#));
    }

    #[tokio::test]
    async fn a_refusal_names_only_the_status() {
        let (server, _) = fake_server(403).await;
        let error = Ntfy::new(reqwest::Client::new(), &server)
            .publish(&message())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "ntfy 403 Forbidden");
    }

    #[tokio::test]
    async fn a_network_error_hides_the_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}/secret", listener.local_addr().unwrap());
        drop(listener);
        let error = Ntfy::new(reqwest::Client::new(), &server)
            .publish(&message())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
}
