//! Native: tokio's runtime and timers, tokio-tungstenite WebSockets.

use std::future::Future;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use super::{WsError, WsMessage, WsResult as Result};

pub mod time {
    //! tokio's timers and `Instant` (pausable in tests).
    pub use tokio::time::error::Elapsed;
    pub use tokio::time::{Instant, sleep, sleep_until, timeout};
}

/// The runtime tasks are spawned on: tokio's handle.
pub type Runtime = tokio::runtime::Handle;

/// A spawned task; dropping it detaches the task, [`Task::abort`] stops it.
pub struct Task(tokio::task::JoinHandle<()>);

impl Task {
    pub fn abort(&self) {
        self.0.abort();
    }
}

/// Runs a future in the background (tokio::spawn).
pub fn spawn<F>(future: F) -> Task
where
    F: Future<Output = ()> + Send + 'static,
{
    Task(tokio::spawn(future))
}

/// Runs a future on `runtime`.
pub fn spawn_on<F>(runtime: &Runtime, future: F) -> Task
where
    F: Future<Output = ()> + Send + 'static,
{
    Task(runtime.spawn(future))
}

fn socket_error(e: impl std::fmt::Display) -> WsError {
    WsError::Socket(e.to_string())
}

/// A WebSocket client connection (tokio-tungstenite, with the TLS the application enabled).
pub struct WebSocket(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
);

impl WebSocket {
    pub async fn connect(url: &str) -> Result<Self> {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(socket_error)?;
        Ok(Self(socket))
    }

    /// Connects offering one subprotocol (`Sec-WebSocket-Protocol`).
    pub async fn connect_with_protocol(url: &str, protocol: &str) -> Result<Self> {
        let mut request = url.into_client_request().map_err(socket_error)?;
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(protocol).map_err(socket_error)?,
        );
        let (socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(socket_error)?;
        Ok(Self(socket))
    }

    pub async fn send_text(&mut self, text: String) -> Result<()> {
        self.0
            .send(Message::text(text))
            .await
            .map_err(socket_error)?;
        Ok(())
    }

    /// The next text frame or close; `None` once the stream ended. Cancel-safe.
    pub async fn next(&mut self) -> Option<Result<WsMessage>> {
        loop {
            return Some(match self.0.next().await? {
                Ok(Message::Text(text)) => Ok(WsMessage::Text(text.to_string())),
                Ok(Message::Close(frame)) => Ok(WsMessage::Close(frame.map(|f| u16::from(f.code)))),
                Ok(
                    Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_),
                ) => {
                    continue;
                }
                Err(e) => Err(socket_error(e)),
            });
        }
    }

    /// Closes with `code` (and an empty reason), or with no close frame payload.
    pub async fn close(&mut self, code: Option<u16>) {
        let frame = code.map(|code| CloseFrame {
            code: code.into(),
            reason: "".into(),
        });
        let _ = self.0.close(frame).await;
    }
}
