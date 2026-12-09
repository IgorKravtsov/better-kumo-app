//! What differs between a native build (tokio, tokio-tungstenite) and the browser
//! (`wasm32-unknown-unknown`: `spawn_local`, `setTimeout`, the browser's `WebSocket`).
//!
//! Code that spawns tasks, sleeps, reads the clock and opens WebSockets only through this
//! crate runs unchanged in both. Native builds use tokio's spawn, timers and `Instant`
//! (pausable in tests) and tokio-tungstenite; which TLS stack tokio-tungstenite uses for
//! `wss://` is the application's choice (its features).
//!
//! On the web nothing is `Send`: the browser runs one thread, and its futures (fetch,
//! WebSocket) hold JavaScript objects. [`MaybeSend`] and [`BoxFuture`] are `Send` on native
//! and unbounded on the web, so traits shared by both can name them.

use std::future::Future;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::*;

mod interval;
pub use interval::Interval;

/// `Send` on native, nothing in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}
/// `Send` on native, nothing in the browser.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// `Sync` on native, nothing in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
/// `Sync` on native, nothing in the browser.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSync for T {}

/// A boxed future: `Send` on native, local in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub type BoxFuture<'a, T> = futures_util::future::BoxFuture<'a, T>;
/// A boxed future: `Send` on native, local in the browser.
#[cfg(target_arch = "wasm32")]
pub type BoxFuture<'a, T> = futures_util::future::LocalBoxFuture<'a, T>;

/// Boxes a future as a [`BoxFuture`].
pub fn boxed<'a, T>(f: impl Future<Output = T> + MaybeSend + 'a) -> BoxFuture<'a, T> {
    Box::pin(f)
}

/// Why a WebSocket failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WsError {
    #[error("socket: {0}")]
    Socket(String),
    /// The handshake took too long (the browser's; natively the OS decides).
    #[error("timeout")]
    Timeout,
}

pub type WsResult<T> = std::result::Result<T, WsError>;

/// What a WebSocket received: text, or the peer's close (with its code, when it sent one).
/// Pings, pongs and binary frames are skipped (the native side answers pings itself; the
/// browser does it for us).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Close(Option<u16>),
}

/// Milliseconds since the Unix epoch (the browser's clock on the web).
pub fn now_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn timeout_elapses_and_sleep_wakes() {
        let slow = time::timeout(
            std::time::Duration::from_millis(50),
            time::sleep(std::time::Duration::from_secs(1)),
        )
        .await;
        assert!(slow.is_err());
        let fast = time::timeout(std::time::Duration::from_secs(1), async { 7 }).await;
        assert_eq!(fast.ok(), Some(7));
    }

    #[tokio::test]
    async fn spawned_task_can_be_aborted() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let task = spawn(async move {
            time::sleep(std::time::Duration::from_secs(3600)).await;
            let _ = tx.send(());
        });
        task.abort();
        assert!(rx.await.is_err());
    }
}
