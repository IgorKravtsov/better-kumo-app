use crate::error::{CoreError, Result};
use crate::platform::{WebSocket, WsMessage};
use crate::ws::{CLOSE_CODE_BANNED, ClientOp, ConnectParams, ServerOp};

/// The normal closure code (RFC 6455).
const CLOSE_NORMAL: u16 = 1000;

#[derive(Debug, Clone, PartialEq)]
pub enum SpaceEvent {
    Op(ServerOp),
    Malformed(String),
    Closed { code: Option<u16>, banned: bool },
}

pub struct SpaceConnection {
    socket: WebSocket,
    tap: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    self_entity: Option<serde_json::Map<String, serde_json::Value>>,
    saw_entities: bool,
}

impl SpaceConnection {
    pub async fn connect(params: &ConnectParams) -> Result<Self> {
        let url = params.url().map_err(|e| CoreError::Socket(e.to_string()))?;
        let socket = WebSocket::connect(url.as_str()).await?;
        Ok(Self {
            socket,
            tap: None,
            self_entity: None,
            saw_entities: false,
        })
    }

    /// Every incoming text frame is also sent here, as received (for Better Kumo's Desktop
    /// bridge, which reads the raw Office frames).
    pub fn tap(&mut self, tap: Option<tokio::sync::mpsc::UnboundedSender<String>>) {
        self.tap = tap;
    }

    /// Sent back as `reconnectAs` on the next connect, so the server keeps the status (as the
    /// official clients do).
    pub fn self_entity(&self) -> Option<String> {
        self.self_entity
            .as_ref()
            .map(|e| serde_json::Value::Object(e.clone()).to_string())
    }

    /// Whether `self_entity` says anything: before the first `entities` frame it does not.
    pub fn saw_entities(&self) -> bool {
        self.saw_entities
    }

    pub async fn send(&mut self, op: &ClientOp) -> Result<()> {
        self.socket.send_text(op.to_frame()).await?;
        Ok(())
    }

    pub async fn next_event(&mut self) -> Option<SpaceEvent> {
        let Ok(msg) = self.socket.next().await? else {
            return Some(SpaceEvent::Closed {
                code: None,
                banned: false,
            });
        };
        Some(match msg {
            WsMessage::Text(text) => {
                if let Some(tap) = &self.tap
                    && tap.send(text.clone()).is_err()
                {
                    self.tap = None;
                }
                match ServerOp::parse(&text) {
                    Ok(op) => {
                        if matches!(op, ServerOp::Entities(_)) {
                            self.saw_entities = true;
                            keep_self_entity(&mut self.self_entity, &text);
                        }
                        SpaceEvent::Op(op)
                    }
                    Err(e) => SpaceEvent::Malformed(e.to_string()),
                }
            }
            WsMessage::Close(code) => SpaceEvent::Closed {
                code,
                banned: code == Some(CLOSE_CODE_BANNED),
            },
        })
    }

    pub async fn close(mut self) {
        self.socket.close(Some(CLOSE_NORMAL)).await;
    }
}

/// As the web client keeps `users.userSelf`: each `entities` item replaces the entity with its
/// id, and `isDeleted` (leaving the Floor) removes it.
fn keep_self_entity(kept: &mut Option<serde_json::Map<String, serde_json::Value>>, frame: &str) {
    use serde_json::Value;
    let id = kept
        .as_ref()
        .and_then(|e| e.get("id")?.as_str().map(str::to_owned));
    // Entities frames carry every move: only one naming you is parsed a second time.
    let names_you = frame.contains("\"self\":true")
        || id
            .as_ref()
            .is_some_and(|id| frame.contains(&format!("\"{id}\"")));
    if !names_you {
        return;
    }
    let Ok(Value::Object(mut root)) = serde_json::from_str(frame) else {
        return;
    };
    let Some(Value::Array(list)) = root.remove("data") else {
        return;
    };
    for entity in list {
        let Value::Object(fields) = entity else {
            continue;
        };
        let is_self = fields.get("self").and_then(Value::as_bool) == Some(true);
        let deleted = fields.get("isDeleted").and_then(Value::as_bool) == Some(true);
        let kept_id = kept.as_ref().and_then(|e| e.get("id"));
        if kept_id.is_some() && fields.get("id") == kept_id {
            *kept = (is_self && !deleted).then_some(fields);
        } else if is_self && !deleted {
            *kept = Some(fields);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept_after(frames: &[&str]) -> Option<serde_json::Value> {
        let mut kept = None;
        for frame in frames {
            keep_self_entity(&mut kept, frame);
        }
        kept.map(serde_json::Value::Object)
    }

    #[test]
    fn your_latest_entity_is_kept() {
        let kept = kept_after(&[
            r#"{"op":"entities","data":[{"id":"e1","self":true,"x":1,"zoneId":"z1"},{"id":"e2","x":5}]}"#,
            r#"{"op":"entities","data":[{"id":"e1","self":true,"x":2}]}"#,
            r#"{"op":"entities","data":[{"id":"e2","x":9}]}"#,
        ]);
        assert_eq!(kept, Some(serde_json::json!({"id":"e1","self":true,"x":2})));
    }

    #[test]
    fn an_item_with_your_id_but_not_self_is_not_you() {
        let kept = kept_after(&[
            r#"{"op":"entities","data":[{"id":"e1","self":true,"x":1}]}"#,
            r#"{"op":"entities","data":[{"id":"e1","x":2}]}"#,
        ]);
        assert_eq!(kept, None);
    }

    #[test]
    fn a_floor_switch_keeps_the_new_entity_in_either_order() {
        let first = r#"{"op":"entities","data":[{"id":"e1","self":true,"x":1}]}"#;
        let new = serde_json::json!({"id":"e2","self":true,"x":5});
        assert_eq!(
            kept_after(&[
                first,
                r#"{"op":"entities","data":[{"id":"e2","self":true,"x":5},{"id":"e1","self":true,"isDeleted":true}]}"#,
            ]),
            Some(new.clone())
        );
        assert_eq!(
            kept_after(&[
                first,
                r#"{"op":"entities","data":[{"id":"e1","self":true,"isDeleted":true},{"id":"e2","self":true,"x":5}]}"#,
            ]),
            Some(new)
        );
    }

    #[test]
    fn leaving_the_floor_forgets_it() {
        let kept = kept_after(&[
            r#"{"op":"entities","data":[{"id":"e1","self":true,"x":1}]}"#,
            r#"{"op":"entities","data":[{"id":"e1","isDeleted":true}]}"#,
        ]);
        assert_eq!(kept, None);
    }
}
