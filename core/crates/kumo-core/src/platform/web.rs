//! The browser: `wasm-bindgen-futures` for tasks, `setTimeout` for timers, the browser's
//! `WebSocket` (gloo-net) and `localStorage` for the signed-in session.

use std::future::Future;
use std::time::Duration;

use futures_util::future::{AbortHandle, Abortable};
use futures_util::{SinkExt, StreamExt};
use gloo_net::websocket::futures::WebSocket as GlooSocket;
use gloo_net::websocket::{Message, State, WebSocketError};

use super::WsMessage;
use crate::auth::{AuthSession, SessionStore};
use crate::error::{CoreError, Result};

pub mod time {
    //! `setTimeout` timers and `performance.now()`.
    use std::future::Future;
    use std::time::Duration;

    pub use web_time::Instant;

    /// A [`timeout`] that ran out.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Elapsed;

    impl std::fmt::Display for Elapsed {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("deadline has elapsed")
        }
    }

    impl std::error::Error for Elapsed {}

    pub async fn sleep(duration: Duration) {
        // setTimeout takes an i32 of milliseconds: cap at about 24 days.
        let ms = duration.as_millis().min(i32::MAX as u128) as u32;
        gloo_timers::future::TimeoutFuture::new(ms).await;
    }

    pub async fn sleep_until(deadline: Instant) {
        sleep(deadline.saturating_duration_since(Instant::now())).await;
    }

    pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, Elapsed> {
        use futures_util::future::{Either, select};
        let future = std::pin::pin!(future);
        let timer = std::pin::pin!(sleep(duration));
        match select(future, timer).await {
            Either::Left((out, _)) => Ok(out),
            Either::Right(_) => Err(Elapsed),
        }
    }
}

/// The browser has one runtime: the page's event loop.
#[derive(Debug, Clone, Default)]
pub struct Runtime;

impl Runtime {
    pub fn current() -> Self {
        Self
    }

    pub fn spawn<F: Future<Output = ()> + 'static>(&self, future: F) -> Task {
        spawn(future)
    }
}

/// A spawned task; dropping it detaches the task, [`Task::abort`] stops it.
pub struct Task(AbortHandle);

impl Task {
    pub fn abort(&self) {
        self.0.abort();
    }
}

/// Runs a future on the page's event loop (`wasm_bindgen_futures::spawn_local`).
pub fn spawn<F>(future: F) -> Task
where
    F: Future<Output = ()> + 'static,
{
    let (handle, registration) = AbortHandle::new_pair();
    wasm_bindgen_futures::spawn_local(async move {
        let _ = Abortable::new(future, registration).await;
    });
    Task(handle)
}

/// Runs a future on `runtime` (there is only one).
pub fn spawn_on<F>(_runtime: &Runtime, future: F) -> Task
where
    F: Future<Output = ()> + 'static,
{
    spawn(future)
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// A WebSocket client connection: the browser's `WebSocket`.
pub struct WebSocket(Option<GlooSocket>);

fn socket_error(e: impl std::fmt::Display) -> CoreError {
    CoreError::Socket(e.to_string())
}

impl WebSocket {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::opened(GlooSocket::open(url).map_err(socket_error)?).await
    }

    /// Connects offering one subprotocol (`new WebSocket(url, protocol)`).
    pub async fn connect_with_protocol(url: &str, protocol: &str) -> Result<Self> {
        Self::opened(GlooSocket::open_with_protocol(url, protocol).map_err(socket_error)?).await
    }

    /// Waits for the handshake, as a native connect does.
    async fn opened(socket: GlooSocket) -> Result<Self> {
        let started = time::Instant::now();
        loop {
            match socket.state() {
                State::Open => return Ok(Self(Some(socket))),
                State::Connecting if started.elapsed() < CONNECT_TIMEOUT => {
                    time::sleep(Duration::from_millis(20)).await;
                }
                State::Connecting => return Err(CoreError::Timeout),
                State::Closing | State::Closed => {
                    return Err(CoreError::Socket("the WebSocket did not open".into()));
                }
            }
        }
    }

    pub async fn send_text(&mut self, text: String) -> Result<()> {
        let socket = self.0.as_mut().ok_or_else(|| socket_error("closed"))?;
        socket.send(Message::Text(text)).await.map_err(socket_error)
    }

    /// The next text frame or close; `None` once the stream ended. Cancel-safe.
    pub async fn next(&mut self) -> Option<Result<WsMessage>> {
        let socket = self.0.as_mut()?;
        loop {
            return Some(match socket.next().await? {
                Ok(Message::Text(text)) => Ok(WsMessage::Text(text)),
                Ok(Message::Bytes(_)) => continue,
                Err(WebSocketError::ConnectionClose(event)) => {
                    // 1005 "no status received" and 1006 "abnormal closure" are the browser's
                    // own, never sent by the peer: tungstenite reports neither as a code.
                    let code = (!matches!(event.code, 1005 | 1006)).then_some(event.code);
                    Ok(WsMessage::Close(code))
                }
                Err(e) => Err(socket_error(e)),
            });
        }
    }

    /// Closes with `code` (and an empty reason), or without a code.
    pub async fn close(&mut self, code: Option<u16>) {
        if let Some(socket) = self.0.take() {
            let _ = socket.close(code, code.map(|_| ""));
        }
    }
}

/// The signed-in session in the page's `localStorage`, under one key (per origin). On a shared
/// origin (`*.github.io`, where every project site of the owner can read the same storage) it
/// is kept in `sessionStorage` instead: gone with the tab, and out of reach of the other sites.
pub struct LocalStorageSessionStore {
    key: String,
}

impl LocalStorageSessionStore {
    pub fn new(key: impl Into<String>) -> Self {
        Self { key: key.into() }
    }

    fn storage() -> Result<web_sys::Storage> {
        let window = web_sys::window().ok_or_else(|| CoreError::Storage("no window".into()))?;
        let host = window.location().hostname().unwrap_or_default();
        let storage = if shared_origin(&host) {
            window.session_storage()
        } else {
            window.local_storage()
        };
        storage
            .ok()
            .flatten()
            .ok_or_else(|| CoreError::Storage("web storage is not available".into()))
    }
}

/// Hosts whose storage other people's (or the owner's other) sites share.
pub fn shared_origin(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host.ends_with(".github.io") || host == "github.io"
}

fn js_storage_error(e: wasm_bindgen::JsValue) -> CoreError {
    CoreError::Storage(format!("{e:?}"))
}

impl SessionStore for LocalStorageSessionStore {
    fn load(&self) -> Option<AuthSession> {
        let text = Self::storage().ok()?.get_item(&self.key).ok()??;
        serde_json::from_str(&text).ok()
    }

    fn save(&self, session: &AuthSession) -> Result<()> {
        Self::storage()?
            .set_item(&self.key, &serde_json::to_string(session)?)
            .map_err(js_storage_error)
    }

    fn clear(&self) -> Result<()> {
        Self::storage()?
            .remove_item(&self.key)
            .map_err(js_storage_error)
    }
}
