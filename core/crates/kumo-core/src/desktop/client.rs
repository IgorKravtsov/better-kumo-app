use std::time::Duration;

use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::api::{
    AgentsRequest, DeviceRequest, FloorRequest, FollowRequest, Handoff, JoinPersonRequest,
    LeaseRequest, MediaRequest, MirroringRequest, MoveRequest, NtfyRequest, NudgeRequest, OkReply,
    RelayError, RelayStatus, StatusRequest, ViewingRequest, ZoneRequest, routes,
};
use super::nearby::{NearbyChat, NearbyChatRequest};
use super::state::{DesktopCall, DesktopState, DesktopTarget};
use crate::chat::notifications::NotificationsRequest;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A diagnostics reply is 300 redacted log lines; anything far larger is not one.
const DIAGNOSTICS_LIMIT: usize = 4 * 1024 * 1024;
const PAIR_LINK_PREFIX: &str = "kumowatch://relay";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPairing {
    pub url: String,
    pub secret: String,
}

impl RelayPairing {
    pub fn from_link(link: &str) -> Option<Self> {
        let link = link.trim();
        if !link.starts_with(PAIR_LINK_PREFIX) {
            return None;
        }
        let parsed = url::Url::parse(link).ok()?;
        let value = |name: &str| {
            parsed
                .query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
                .filter(|v| !v.is_empty())
        };
        Some(Self {
            url: value("url")?,
            secret: value("secret")?,
        })
    }
}

#[derive(Clone)]
pub struct RelayClient {
    http: reqwest::Client,
    pairing: RelayPairing,
}

impl RelayClient {
    pub fn new(http: reqwest::Client, pairing: RelayPairing) -> Self {
        Self { http, pairing }
    }

    pub fn pairing(&self) -> &RelayPairing {
        &self.pairing
    }

    pub async fn status(&self) -> Result<RelayStatus, RelayError> {
        self.get(routes::STATUS).await
    }

    pub async fn set_mirroring(&self, enabled: bool) -> Result<RelayStatus, RelayError> {
        self.send(
            Method::PUT,
            routes::MIRRORING,
            &MirroringRequest { enabled },
        )
        .await
    }

    pub async fn set_agents(&self, enabled: bool) -> Result<RelayStatus, RelayError> {
        self.send(Method::PUT, routes::AGENTS, &AgentsRequest { enabled })
            .await
    }

    /// A missing server keeps the relay's current server.
    pub async fn set_ntfy(
        &self,
        topic: Option<String>,
        server: Option<String>,
    ) -> Result<RelayStatus, RelayError> {
        self.send(Method::PUT, routes::NTFY, &NtfyRequest { topic, server })
            .await
    }

    pub async fn set_notifications(
        &self,
        request: &NotificationsRequest,
    ) -> Result<RelayStatus, RelayError> {
        self.send(Method::PUT, routes::NOTIFICATIONS, request).await
    }

    pub async fn set_viewing(&self, channel_url: Option<String>) -> Result<(), RelayError> {
        let _: OkReply = self
            .send(
                Method::PUT,
                routes::VIEWING,
                &ViewingRequest { channel_url },
            )
            .await?;
        Ok(())
    }

    pub async fn report_phone_activity(&self) -> Result<(), RelayError> {
        let _: OkReply = self
            .send(Method::POST, routes::PHONE_ACTIVITY, &serde_json::json!({}))
            .await?;
        Ok(())
    }

    pub async fn send_test_alert(&self) -> Result<RelayStatus, RelayError> {
        self.send(Method::POST, routes::TEST, &serde_json::json!({}))
            .await
    }

    pub async fn register_device(
        &self,
        token: &str,
        name: &str,
    ) -> Result<RelayStatus, RelayError> {
        self.send(
            Method::PUT,
            &routes::device(token),
            &DeviceRequest {
                enabled: true,
                name: name.to_string(),
            },
        )
        .await
    }

    pub async fn remove_device(&self, token: &str) -> Result<(), RelayError> {
        self.request(Method::DELETE, &routes::device(token), None::<&()>, None)
            .await
            .map(|_| ())
    }

    pub async fn desktop(&self) -> Result<DesktopState, RelayError> {
        self.get(routes::DESKTOP).await
    }

    pub async fn move_to(&self, spot: MoveRequest) -> Result<DesktopState, RelayError> {
        self.send(Method::POST, routes::MOVE, &spot).await
    }

    pub async fn enter_zone(&self, zone_id: &str) -> Result<DesktopState, RelayError> {
        self.send(
            Method::POST,
            routes::ZONE,
            &ZoneRequest {
                zone_id: zone_id.to_string(),
            },
        )
        .await
    }

    pub async fn go(&self, target: DesktopTarget) -> Result<DesktopState, RelayError> {
        match target {
            DesktopTarget::Zone(zone_id) => self.enter_zone(&zone_id).await,
            DesktopTarget::Spot(spot) => self.move_to(spot).await,
        }
    }

    pub async fn switch_floor(&self, floor_id: &str) -> Result<DesktopState, RelayError> {
        self.send(
            Method::POST,
            routes::FLOOR,
            &FloorRequest {
                floor_id: floor_id.to_string(),
            },
        )
        .await
    }

    pub async fn follow(&self, user_id: Option<String>) -> Result<DesktopState, RelayError> {
        self.send(Method::POST, routes::FOLLOW, &FollowRequest { user_id })
            .await
    }

    pub async fn set_status(&self, status: &StatusRequest) -> Result<DesktopState, RelayError> {
        self.send(Method::POST, routes::AVAILABILITY, status).await
    }

    pub async fn set_media(&self, media: MediaRequest) -> Result<DesktopState, RelayError> {
        self.send(Method::POST, routes::MEDIA, &media).await
    }

    pub async fn join_person(&self, user_id: &str) -> Result<DesktopState, RelayError> {
        self.send(
            Method::POST,
            routes::JOIN_PERSON,
            &JoinPersonRequest {
                user_id: user_id.to_string(),
            },
        )
        .await
    }

    pub async fn go_home(&self) -> Result<DesktopState, RelayError> {
        self.send(Method::POST, routes::HOME, &serde_json::json!({}))
            .await
    }

    pub async fn nudge(&self, user_id: &str) -> Result<(), RelayError> {
        let _: OkReply = self
            .send(
                Method::POST,
                routes::NUDGE,
                &NudgeRequest {
                    user_id: user_id.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn nearby_chat(&self) -> Result<NearbyChat, RelayError> {
        self.get(routes::NEARBY_CHAT).await
    }

    /// The computer's version and redacted recent log, for a problem report.
    pub async fn diagnostics(&self) -> Result<super::api::Diagnostics, RelayError> {
        let body = self
            .request(
                Method::GET,
                routes::DIAGNOSTICS,
                None::<&()>,
                Some(DIAGNOSTICS_LIMIT),
            )
            .await?;
        decode(&body)
    }

    pub async fn send_nearby(&self, message: &str) -> Result<(), RelayError> {
        let _: OkReply = self
            .send(
                Method::POST,
                routes::NEARBY_CHAT,
                &NearbyChatRequest {
                    message: message.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn call(&self) -> Result<DesktopCall, RelayError> {
        self.get(routes::CALL).await
    }

    pub async fn handoff(&self) -> Result<Handoff, RelayError> {
        self.send(Method::POST, routes::HANDOFF, &serde_json::json!({}))
            .await
    }

    pub async fn renew(&self, lease_id: &str) -> Result<(), RelayError> {
        self.lease_request(routes::LEASE, lease_id).await
    }

    pub async fn reclaim(&self, lease_id: &str) -> Result<(), RelayError> {
        self.lease_request(routes::RECLAIM, lease_id).await
    }

    async fn lease_request(&self, path: &str, lease_id: &str) -> Result<(), RelayError> {
        let _: OkReply = self
            .send(
                Method::POST,
                path,
                &LeaseRequest {
                    lease_id: lease_id.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, RelayError> {
        let body = self.request(Method::GET, path, None::<&()>, None).await?;
        decode(&body)
    }

    async fn send<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &B,
    ) -> Result<T, RelayError> {
        let body = self.request(method, path, Some(body), None).await?;
        decode(&body)
    }

    async fn request<B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
        limit: Option<usize>,
    ) -> Result<String, RelayError> {
        let url = format!("{}{path}", self.pairing.url.trim_end_matches('/'));
        let mut request = self
            .http
            .request(method, url)
            .timeout(REQUEST_TIMEOUT)
            .bearer_auth(&self.pairing.secret);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| RelayError::Network(e.to_string()))?;
        let status = response.status().as_u16();
        let text = match limit {
            None => response
                .text()
                .await
                .map_err(|e| RelayError::Network(e.to_string()))?,
            Some(limit) => {
                let mut response = response;
                let mut bytes = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|e| RelayError::Network(e.to_string()))?
                {
                    bytes.extend_from_slice(&chunk);
                    if bytes.len() > limit {
                        return Err(RelayError::Protocol("the reply is too large".into()));
                    }
                }
                String::from_utf8_lossy(&bytes).into_owned()
            }
        };
        if (200..300).contains(&status) {
            Ok(text)
        } else {
            Err(RelayError::from_reply(status, &text))
        }
    }
}

fn decode<T: DeserializeOwned>(body: &str) -> Result<T, RelayError> {
    serde_json::from_str(body).map_err(|e| RelayError::Protocol(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_oversized_diagnostics_reply_is_refused() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await;
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            let chunk = vec![b' '; 64 * 1024];
            // Endless, like a relay that keeps sending: only the size cap ends it.
            while socket.write_all(&chunk).await.is_ok() {}
        });
        let client = RelayClient::new(
            reqwest::Client::new(),
            RelayPairing {
                url,
                secret: "s".into(),
            },
        );
        match client.diagnostics().await {
            Err(RelayError::Protocol(e)) => assert!(e.contains("too large"), "{e}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pair_links_carry_the_relay_address_and_secret() {
        assert_eq!(
            RelayPairing::from_link(
                "kumowatch://relay?url=http%3A%2F%2F10.0.0.2%3A8787&secret=s3cr%2Bt"
            ),
            Some(RelayPairing {
                url: "http://10.0.0.2:8787".into(),
                secret: "s3cr+t".into(),
            })
        );
        assert_eq!(RelayPairing::from_link("kumowatch://relay?url=x"), None);
        assert_eq!(
            RelayPairing::from_link("https://evil/?url=a&secret=b"),
            None
        );
    }
}
