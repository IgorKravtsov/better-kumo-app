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
}

impl SpaceConnection {
    pub async fn connect(params: &ConnectParams) -> Result<Self> {
        let url = params.url().map_err(|e| CoreError::Socket(e.to_string()))?;
        let socket = WebSocket::connect(url.as_str()).await?;
        Ok(Self { socket, tap: None })
    }

    /// Every incoming text frame is also sent here, as received (for Better Kumo's Desktop
    /// bridge, which reads the raw Office frames).
    pub fn tap(&mut self, tap: Option<tokio::sync::mpsc::UnboundedSender<String>>) {
        self.tap = tap;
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
                    Ok(op) => SpaceEvent::Op(op),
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
