//! A small client for the Chrome DevTools Protocol, for attaching to a running Chromium or
//! Electron app started with `--remote-debugging-port`:
//!
//! - [`targets`] lists its pages, workers… (`GET /json/list`);
//! - [`Session::connect`] attaches to one target's `webSocketDebuggerUrl`, then
//!   [`Session::call`] sends commands (answers are matched by id) and the returned
//!   [`Events`] receive the events the enabled domains send;
//! - [`evaluate`] runs one expression on a target over a fresh connection.
//!
//! Only the transport is here: commands and their parameters are plain JSON, as the
//! protocol documents them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// How long [`Session::call`] waits for an answer unless told otherwise.
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The DevTools endpoint could not be reached over HTTP.
    #[error("{0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    Socket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("{0}")]
    Decode(#[from] serde_json::Error),
    /// The connection closed before the answer came.
    #[error("disconnected")]
    Disconnected,
    /// No answer within the call timeout.
    #[error("no answer")]
    Timeout,
    /// The browser answered with an error object.
    #[error("cdp error: {0}")]
    Protocol(Value),
    /// The evaluated expression threw.
    #[error("page error: {0}")]
    Exception(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// One debuggable target, as `/json/list` describes it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Target {
    #[serde(default)]
    pub id: String,
    /// `page`, `service_worker`, `iframe`…
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    /// Missing while another client is attached to the target.
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub web_socket_debugger_url: Option<String>,
}

/// The targets of the browser whose DevTools HTTP endpoint is `devtools_url`
/// (`http://host:port`).
pub async fn targets(http: &reqwest::Client, devtools_url: &str) -> Result<Vec<Target>> {
    let base = devtools_url.trim_end_matches('/');
    Ok(http
        .get(format!("{base}/json/list"))
        .send()
        .await?
        .json()
        .await?)
}

/// `ws_url` with its host replaced by `devtools_url`'s: the browser names itself
/// (`127.0.0.1:9222`) in debugger URLs, which is wrong when it is reached through another
/// address or a forwarded port.
pub fn local_ws_url(devtools_url: &str, ws_url: &str) -> String {
    let host = devtools_url
        .split("://")
        .nth(1)
        .unwrap_or(devtools_url)
        .split('/')
        .next()
        .unwrap_or_default();
    match ws_url
        .split_once("://")
        .and_then(|(scheme, rest)| rest.split_once('/').map(|(_, path)| (scheme, path)))
    {
        Some((scheme, path)) if !host.is_empty() => format!("{scheme}://{host}/{path}"),
        _ => ws_url.to_string(),
    }
}

/// Runs `expression` on the target at `ws_url` over a connection of its own and returns its
/// value (`Runtime.evaluate` with `returnByValue`; `null` when the browser refused the
/// command). Waits as long as the target takes.
pub async fn evaluate(ws_url: &str, expression: &str) -> Result<Value> {
    let (mut session, _events) = Session::connect(ws_url).await?;
    session.set_call_timeout(None);
    let reply = session
        .call(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )
        .await;
    let value = match reply {
        Ok(result) => result["result"]["value"].clone(),
        Err(Error::Protocol(_)) => Value::Null,
        Err(e) => return Err(e),
    };
    session.close();
    Ok(value)
}

/// An event a target sent: `method` (`Network.webSocketFrameReceived`…) and its `params`.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub method: String,
    pub params: Value,
}

/// The events of one [`Session`]. Dropping it ends the session at the next event.
pub type Events = mpsc::UnboundedReceiver<Event>;

type Pending = (Value, oneshot::Sender<Value>);

/// A connection to one target. Dropping it (and every clone of an `Arc` holding it) closes
/// the connection; [`Session::abort`] closes it at once.
pub struct Session {
    commands: mpsc::UnboundedSender<Pending>,
    seq: AtomicU64,
    timeout: Option<Duration>,
    pump: tokio::task::JoinHandle<()>,
}

impl Session {
    /// Attaches to the target whose `webSocketDebuggerUrl` is `ws_url`. Must run inside a
    /// tokio runtime: the connection is served by a task of its own.
    pub async fn connect(ws_url: &str) -> Result<(Self, Events)> {
        let (socket, _) = tokio_tungstenite::connect_async(ws_url).await?;
        let (mut sink, mut stream) = socket.split();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Pending>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<Event>();
        let pump = tokio::spawn(async move {
            let mut pending: HashMap<u64, oneshot::Sender<Value>> = HashMap::new();
            loop {
                tokio::select! {
                    cmd = cmd_rx.recv() => {
                        let Some((msg, tx)) = cmd else {
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        };
                        if let Some(id) = msg["id"].as_u64() { pending.insert(id, tx); }
                        if sink.send(Message::text(msg.to_string())).await.is_err() { break; }
                    }
                    incoming = stream.next() => {
                        let Some(Ok(Message::Text(text))) = incoming else {
                            if matches!(incoming, Some(Ok(_))) { continue; }
                            break;
                        };
                        let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                        if let Some(id) = v["id"].as_u64() {
                            if let Some(tx) = pending.remove(&id) { let _ = tx.send(v); }
                            continue;
                        }
                        let Some(method) = v["method"].as_str() else { continue };
                        let event = Event { method: method.to_string(), params: v["params"].clone() };
                        if event_tx.send(event).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let session = Self {
            commands: cmd_tx,
            seq: AtomicU64::new(1),
            timeout: Some(DEFAULT_CALL_TIMEOUT),
            pump,
        };
        Ok((session, event_rx))
    }

    /// How long [`Session::call`] waits for an answer; `None` waits for as long as the
    /// connection lasts. [`DEFAULT_CALL_TIMEOUT`] unless set.
    pub fn set_call_timeout(&mut self, timeout: Option<Duration>) {
        self.timeout = timeout;
    }

    /// Sends a command and returns its `result`.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.seq.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.commands
            .send((json!({ "id": id, "method": method, "params": params }), tx))
            .map_err(|_| Error::Disconnected)?;
        let reply = match self.timeout {
            Some(timeout) => tokio::time::timeout(timeout, rx)
                .await
                .map_err(|_| Error::Timeout)?,
            None => rx.await,
        }
        .map_err(|_| Error::Disconnected)?;
        if let Some(err) = reply.get("error") {
            return Err(Error::Protocol(err.clone()));
        }
        Ok(reply["result"].clone())
    }

    /// Evaluates `expression` in the page (awaiting a returned promise) and returns its value;
    /// [`Error::Exception`] when it threw.
    pub async fn evaluate(&self, expression: &str) -> Result<Value> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
            )
            .await?;
        if let Some(ex) = result.get("exceptionDetails") {
            return Err(Error::Exception(
                ex["exception"]["description"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
            ));
        }
        Ok(result["result"]["value"].clone())
    }

    /// Closes the connection once the commands already sent are written.
    pub fn close(self) {}

    /// Closes the connection now; calls still waiting fail with [`Error::Disconnected`].
    pub fn abort(&self) {
        self.pump.abort();
    }
}

#[cfg(test)]
mod tests;
