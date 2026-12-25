use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Auth;
use crate::api::{ApiError, Endpoint, HttpMethod, Paginated};
use crate::error::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatConfigChannel {
    pub channel_url: String,
    #[serde(default)]
    pub unread_message_count: u64,
    #[serde(default)]
    pub unread_mention_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatConfig {
    pub user_id: String,
    pub session_token: String,
    #[serde(default)]
    pub channels: Vec<ChatConfigChannel>,
}

#[derive(Clone)]
pub struct KumoApi {
    http: reqwest::Client,
    base_url: String,
    auth: Arc<Auth>,
}

impl KumoApi {
    pub fn new(http: reqwest::Client, base_url: String, auth: Arc<Auth>) -> Self {
        Self {
            http,
            base_url,
            auth,
        }
    }

    pub fn auth(&self) -> &Arc<Auth> {
        &self.auth
    }

    pub async fn get<T: DeserializeOwned>(&self, endpoint: &Endpoint) -> Result<T> {
        self.request(endpoint, None).await
    }

    pub async fn send<T: DeserializeOwned>(&self, endpoint: &Endpoint, body: &Value) -> Result<T> {
        self.request(endpoint, Some(body)).await
    }

    pub async fn get_path(&self, path: &str) -> Result<Value> {
        let url = format!(
            "{}/v1/{}",
            self.base_url.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let token = self.auth.id_token().await?;
        let res = self.http.get(url).bearer_auth(token).send().await?;
        decode(res).await
    }

    async fn request<T: DeserializeOwned>(
        &self,
        endpoint: &Endpoint,
        body: Option<&Value>,
    ) -> Result<T> {
        let url = endpoint
            .url(&self.base_url)
            .map_err(|e| CoreError::Network(e.to_string()))?;
        let mut forced = false;
        loop {
            let token = if forced {
                self.auth.refreshed_id_token().await?
            } else {
                self.auth.id_token().await?
            };
            let builder = match endpoint.method() {
                HttpMethod::Get => self.http.get(url.clone()),
                HttpMethod::Post => self.http.post(url.clone()),
                HttpMethod::Put => self.http.put(url.clone()),
                HttpMethod::Delete => self.http.delete(url.clone()),
            };
            let builder = builder.bearer_auth(token);
            let builder = match body {
                Some(b) => builder.json(b),
                None => builder,
            };
            let res = builder
                .send()
                .await
                .map_err(|_| ApiError::network_failure())?;
            if res.status().as_u16() == 401 && !forced {
                forced = true;
                continue;
            }
            return decode(res).await;
        }
    }

    pub async fn self_spaces(&self) -> Result<Vec<Value>> {
        let value: Value = self.get(&Endpoint::SelfSpaces).await?;
        Ok(items_of(value))
    }

    pub async fn recent_spaces(&self) -> Result<Vec<Value>> {
        let value: Value = self.get(&Endpoint::RecentSpaces).await?;
        Ok(items_of(value))
    }

    pub async fn default_space(&self) -> Result<Option<String>> {
        let value: Value = self.get(&Endpoint::DefaultSpace).await?;
        Ok(value.get("defaultSpace").and_then(|v| {
            v.as_str()
                .map(String::from)
                .or_else(|| v.get("name")?.as_str().map(String::from))
        }))
    }

    pub async fn space(&self, space_name: &str) -> Result<Value> {
        self.get(&Endpoint::Space {
            space_name: space_name.into(),
        })
        .await
    }

    pub async fn chat_config(&self, space_name: &str) -> Result<ChatConfig> {
        self.get(&Endpoint::SpaceChatConfig {
            space_name: space_name.into(),
        })
        .await
    }

    pub async fn delete_chat_message(&self, channel_url: &str, message_id: i64) -> Result<()> {
        let _: Value = self
            .request(
                &Endpoint::DeleteChatMessage {
                    channel_url: channel_url.into(),
                    message_id: message_id.to_string(),
                },
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn soft_delete_file_message(&self, channel_url: &str, message_id: i64) -> Result<()> {
        let _: Value = self
            .request(
                &Endpoint::SoftDeleteFileMessage {
                    channel_url: channel_url.into(),
                    message_id: message_id.to_string(),
                },
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn create_direct_channel(
        &self,
        space_uid: &str,
        user_ids: [&str; 2],
    ) -> Result<Value> {
        self.send(
            &Endpoint::CreateChatChannel,
            &serde_json::json!({ "channelType": "user", "spaceUid": space_uid, "userIds": user_ids }),
        )
        .await
    }

    pub async fn mint_login_token(&self) -> Result<String> {
        let value: Value = self.request(&Endpoint::DesktopLoginToken, None).await?;
        value
            .get("idToken")
            .or_else(|| value.get("token"))
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| CoreError::Decode("no token in desktop token response".into()))
    }

    /// `PUT /v1/users/me {displayName}`.
    pub async fn update_display_name(&self, name: &str) -> Result<()> {
        let _: Value = self
            .send(
                &Endpoint::UpdateMe,
                &serde_json::json!({ "displayName": name }),
            )
            .await?;
        Ok(())
    }

    /// `PUT /v1/users/me/profile/{space}`.
    pub async fn update_profile(
        &self,
        space_name: &str,
        profile: &crate::profile::UserProfile,
    ) -> Result<()> {
        let _: Value = self
            .send(
                &Endpoint::UpdateMyProfile {
                    space_name: space_name.into(),
                },
                &profile.body(),
            )
            .await?;
        Ok(())
    }

    /// The raw events of `[start, end]` from the connected calendar; `None` when no calendar is
    /// connected (the API answers 401, which the web client takes as "not connected").
    pub async fn calendar_events(&self, start: &str, end: &str) -> Result<Option<Vec<Value>>> {
        let endpoint = Endpoint::CalendarEvents {
            start: start.into(),
            end: end.into(),
        };
        let url = endpoint
            .url(&self.base_url)
            .map_err(|e| CoreError::Network(e.to_string()))?;
        let token = self.auth.id_token().await?;
        let res = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| ApiError::network_failure())?;
        if res.status().as_u16() == 401 {
            return Ok(None);
        }
        let value: Value = decode(res).await?;
        Ok(Some(match value {
            Value::Null => Vec::new(),
            v => items_of(v),
        }))
    }

    /// `POST /v1/userInvitations/bulk`; `used_csv` when the list came from a CSV file.
    pub async fn invite_by_email(
        &self,
        space_name: &str,
        emails: &[String],
        used_csv: bool,
    ) -> Result<()> {
        let _: Value = self
            .send(
                &Endpoint::BulkInvite,
                &crate::admin::bulk_invite_body(space_name, emails, used_csv),
            )
            .await?;
        Ok(())
    }

    /// `GET /v1/invitations/{id}`: where an invite link leads.
    pub async fn invitation(&self, id: &str) -> Result<crate::invite::Invitation> {
        self.get(&Endpoint::Invitation { id: id.into() }).await
    }

    /// The space's recordings you may see (`GET /v1/recordings/spaces/{space}`).
    pub async fn recordings(&self, space_name: &str) -> Result<Vec<crate::recording::Recording>> {
        let v: Value = self
            .get(&Endpoint::SpaceRecordings {
                space_name: space_name.into(),
            })
            .await?;
        Ok(crate::recording::parse_list(v))
    }

    /// A download link for a recording, good for a few seconds.
    pub async fn recording_link(&self, recording_id: &str) -> Result<String> {
        let v: Value = self
            .get(&Endpoint::RecordingAccessLink {
                recording_id: recording_id.into(),
            })
            .await?;
        crate::recording::access_link(&v)
            .ok_or_else(|| CoreError::Decode("no accessLink in the answer".into()))
    }

    /// Registers a recording you started (`POST /v1/recordings`).
    pub async fn register_recording(&self, body: &Value) -> Result<()> {
        let _: Value = self.send(&Endpoint::CreateRecording, body).await?;
        Ok(())
    }

    /// Ends a recording you started (`POST /v1/recordings/{id}/stop`).
    pub async fn stop_recording(&self, recording_id: &str) -> Result<()> {
        let _: Value = self
            .request(
                &Endpoint::StopRecording {
                    recording_id: recording_id.into(),
                },
                None,
            )
            .await?;
        Ok(())
    }

    /// `POST /v1/invitations`, answered with the new link.
    pub async fn create_invitation(&self, body: &Value) -> Result<String> {
        let answer: Value = self.send(&Endpoint::CreateInvitation, body).await?;
        crate::admin::invitation_link(&answer)
            .ok_or_else(|| CoreError::Decode("no id in the invitation".into()))
    }

    /// `PUT /v1/spaces/{space}`.
    pub async fn update_space(&self, space_name: &str, body: &Value) -> Result<()> {
        let _: Value = self
            .send(
                &Endpoint::UpdateSpace {
                    space_name: space_name.into(),
                },
                body,
            )
            .await?;
        Ok(())
    }

    pub async fn user_roles(&self, space_name: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = None;
        loop {
            let page: Paginated<Value> = self
                .get(&Endpoint::SpaceUserRoles {
                    space_name: space_name.into(),
                    next: next.take(),
                })
                .await?;
            out.extend(page.items);
            match page.metadata.next {
                Some(cursor) if !cursor.is_empty() => next = Some(cursor),
                _ => return Ok(out),
            }
        }
    }
}

impl KumoApi {
    /// A whole build-mode catalog, every page.
    pub async fn stock_catalog(&self, catalog: crate::api::Catalog) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = None;
        loop {
            // A page (`{items, metadata: {next}}`), or a plain list.
            let page: Value = self
                .get(&Endpoint::StockCatalog {
                    catalog,
                    next: next.take(),
                })
                .await?;
            let (items, cursor) = match page {
                Value::Array(items) => (items, None),
                mut v => (
                    match v["items"].take() {
                        Value::Array(items) => items,
                        _ => Vec::new(),
                    },
                    v["metadata"]["next"].as_str().map(String::from),
                ),
            };
            let page_empty = items.is_empty();
            out.extend(items);
            match cursor {
                // An empty page or the same cursor again would loop for ever.
                Some(cursor)
                    if !cursor.is_empty()
                        && !page_empty
                        && next.as_deref() != Some(cursor.as_str())
                        && out.len() < 5000 =>
                {
                    next = Some(cursor)
                }
                _ => return Ok(out),
            }
        }
    }

    /// A furniture edit; answers the new item's id for a creation.
    pub async fn furniture(
        &self,
        space_name: &str,
        floor_id: &str,
        req: &crate::space::build::FurnitureRequest,
    ) -> Result<Option<String>> {
        use crate::space::build::FurnitureRequest as R;
        let (space_name, floor_id) = (space_name.to_string(), floor_id.to_string());
        let answer: Value = match req {
            R::Create(body) => {
                self.send(
                    &Endpoint::CreateFurniture {
                        space_name,
                        floor_id,
                    },
                    body,
                )
                .await?
            }
            R::Update { id, body } => {
                self.send(
                    &Endpoint::UpdateFurniture {
                        space_name,
                        floor_id,
                        furniture_id: id.clone(),
                    },
                    body,
                )
                .await?
            }
            R::Delete { id } => {
                self.get(&Endpoint::DeleteFurniture {
                    space_name,
                    floor_id,
                    furniture_id: id.clone(),
                })
                .await?
            }
        };
        Ok(answer["id"].as_str().map(String::from))
    }

    /// A room edit.
    pub async fn zone(
        &self,
        space_name: &str,
        floor_id: &str,
        req: &crate::space::build::ZoneRequest,
    ) -> Result<()> {
        use crate::space::build::ZoneRequest as R;
        let (space_name, floor_id) = (space_name.to_string(), floor_id.to_string());
        let _: Value = match req {
            R::Create(body) => {
                self.send(
                    &Endpoint::CreateZone {
                        space_name,
                        floor_id,
                    },
                    body,
                )
                .await?
            }
            R::Update { id, body } => {
                self.send(
                    &Endpoint::UpdateZone {
                        space_name,
                        floor_id,
                        zone_id: id.clone(),
                    },
                    body,
                )
                .await?
            }
            R::Delete { id, with_furniture } => {
                self.get(&Endpoint::DeleteZone {
                    space_name,
                    floor_id,
                    zone_id: id.clone(),
                    delete_furniture: *with_furniture,
                })
                .await?
            }
            R::Flooring {
                zone: Some(zone),
                stock_background,
                ..
            } => {
                self.send(
                    &Endpoint::UpdateZone {
                        space_name,
                        floor_id,
                        zone_id: zone.clone(),
                    },
                    &R::flooring_body(stock_background),
                )
                .await?
            }
            R::Flooring {
                zone: None,
                stock_background,
                ..
            } => {
                self.send(
                    &Endpoint::UpdateFloor {
                        space_name,
                        floor_id,
                    },
                    &R::flooring_body(stock_background),
                )
                .await?
            }
            R::Wall { zone, wall, body } => {
                self.send(
                    &Endpoint::UpdateWall {
                        space_name,
                        floor_id,
                        zone_id: zone.clone(),
                        wall_id: wall.clone(),
                    },
                    body,
                )
                .await?
            }
        };
        Ok(())
    }
}

fn items_of(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        Value::Object(mut map) => match map.remove("items") {
            Some(Value::Array(items)) => items,
            _ => vec![Value::Object(map)],
        },
        other => vec![other],
    }
}

async fn decode<T: DeserializeOwned>(res: reqwest::Response) -> Result<T> {
    let status = res.status();
    let text = res.text().await?;
    if !status.is_success() {
        return Err(ApiError::from_response(status.as_u16(), &text).into());
    }
    let text = if status.as_u16() == 204 || text.is_empty() {
        "null"
    } else {
        text.as_str()
    };
    Ok(serde_json::from_str(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chat_config() {
        let config: ChatConfig = serde_json::from_str(
            r#"{"userId":"u1","sessionToken":"s","channels":[{"channel_url":"c1","unread_message_count":3}]}"#,
        )
        .unwrap();
        assert_eq!(config.channels[0].unread_message_count, 3);
        assert_eq!(config.channels[0].unread_mention_count, 0);
    }

    #[test]
    fn extracts_items() {
        assert_eq!(items_of(serde_json::json!({"items":[1,2]})).len(), 2);
        assert_eq!(items_of(serde_json::json!([1])).len(), 1);
    }
}
