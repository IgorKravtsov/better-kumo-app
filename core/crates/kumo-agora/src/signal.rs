//! The gateway WebSocket: requests answered by `_id`, events, and the SDK's keepalive (a
//! `ping` request every 3 s once joined, `ping_back {pingpongElapse}` after each answer; after
//! 10 unanswered pings and 10 s of silence the connection counts as lost).

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

use crate::proto::{self, Event, Incoming};

/// `SIGNAL_REQUEST_TIMEOUT`.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The ping interval.
pub const PING_INTERVAL: Duration = Duration::from_secs(3);
/// `PING_PONG_TIME_OUT` pings and `WEBSOCKET_TIMEOUT_MIN` of silence.
const PING_LIMIT: u32 = 10;
const SILENCE_LIMIT: Duration = Duration::from_secs(10);
/// The time a connection may take to open (`forceCloseTimeout`).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const SWEEP_SLACK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SignalError {
    #[error("gateway connection failed: {0}")]
    Connect(String),
    #[error("gateway connection closed")]
    Closed,
    #[error("gateway did not answer {0}")]
    Timeout(String),
    #[error("gateway refused {kind} ({code:?})")]
    Refused { kind: String, code: Option<i64> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SignalEvent {
    Event(Event),
    /// The socket is gone (closed by the gateway, a network error or the keepalive).
    Closed(String),
}

enum Cmd {
    Request {
        kind: String,
        message: Option<Value>,
        reply: oneshot::Sender<Result<Value, SignalError>>,
    },
    StartPings,
    Close,
}

/// A connected gateway socket.
pub struct Signal {
    tx: mpsc::UnboundedSender<Cmd>,
    pub url: String,
}

impl Drop for Signal {
    /// Closes the socket (a close frame, at most [`CLOSE_TIMEOUT`]), whichever way the
    /// session ended.
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Close);
    }
}

impl Signal {
    pub async fn connect(
        url: &str,
    ) -> Result<(Signal, mpsc::UnboundedReceiver<SignalEvent>), SignalError> {
        let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| SignalError::Connect("timed out".into()))?
            .map_err(|e| SignalError::Connect(e.to_string()))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let (events, events_rx) = mpsc::unbounded_channel();
        tokio::spawn(run(ws, rx, events));
        Ok((
            Signal {
                tx,
                url: url.to_string(),
            },
            events_rx,
        ))
    }

    /// Sends a request and waits for its answer (at most [`REQUEST_TIMEOUT`]); an answer that
    /// is not `success` is [`SignalError::Refused`].
    pub async fn request(&self, kind: &str, message: Option<Value>) -> Result<Value, SignalError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Cmd::Request {
                kind: kind.to_string(),
                message,
                reply,
            })
            .map_err(|_| SignalError::Closed)?;
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(SignalError::Closed),
            Err(_) => Err(SignalError::Timeout(kind.to_string())),
        }
    }

    /// Starts the keepalive (the SDK does once `join_v3` succeeded).
    pub fn start_pings(&self) {
        let _ = self.tx.send(Cmd::StartPings);
    }

    pub fn close(&self) {
        let _ = self.tx.send(Cmd::Close);
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum Pending {
    Reply(String, oneshot::Sender<Result<Value, SignalError>>, Instant),
    Ping(Instant),
}

/// Drops the requests whose callers stopped waiting and the pings that will not be answered.
fn sweep(pending: &mut HashMap<String, Pending>, now: Instant) {
    pending.retain(|_, p| match p {
        Pending::Reply(_, reply, sent) => {
            // A second past the caller's own timeout, which then reports it as one.
            !reply.is_closed() && now.duration_since(*sent) <= REQUEST_TIMEOUT + SWEEP_SLACK
        }
        Pending::Ping(sent) => now.duration_since(*sent) <= PING_INTERVAL * PING_LIMIT,
    });
}

async fn run(
    ws: Ws,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: mpsc::UnboundedSender<SignalEvent>,
) {
    let (mut sink, mut stream) = ws.split();
    let mut pending: HashMap<String, Pending> = HashMap::new();
    let mut pinging = false;
    let mut unanswered = 0u32;
    let mut last_message = Instant::now();
    let mut ticker = tokio::time::interval(PING_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let reason = loop {
        tokio::select! {
            frame = stream.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Close(c))) => {
                        break c.map(|c| format!("closed ({}) {}", c.code, c.reason)).unwrap_or_else(|| "closed".into());
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break e.to_string(),
                    None => break "closed".into(),
                };
                last_message = Instant::now();
                match proto::parse_incoming(&text) {
                    Some(Incoming::Response { id, ok, message }) => match pending.remove(&id) {
                        Some(Pending::Reply(kind, reply, _)) => {
                            let _ = reply.send(if ok {
                                Ok(message)
                            } else {
                                Err(SignalError::Refused { kind, code: proto::error_code(&message) })
                            });
                        }
                        Some(Pending::Ping(sent)) => {
                            unanswered = 0;
                            let elapsed = sent.elapsed().as_millis() as u64;
                            let back = proto::notice(proto::types::PING_BACK, serde_json::json!({"pingpongElapse": elapsed}));
                            if sink.send(Message::Text(back.into())).await.is_err() {
                                break "send failed".into();
                            }
                        }
                        None => {}
                    },
                    Some(Incoming::Event { kind, message }) => {
                        let _ = events.send(SignalEvent::Event(proto::parse_event(&kind, &message)));
                    }
                    None => {}
                }
            }
            cmd = cmds.recv() => match cmd {
                Some(Cmd::Request { kind, message, reply }) => {
                    let id = crate::ap::random_hex(6);
                    let frame = proto::request(&id, &kind, message);
                    if sink.send(Message::Text(frame.into())).await.is_err() {
                        let _ = reply.send(Err(SignalError::Closed));
                        break "send failed".into();
                    }
                    pending.insert(id, Pending::Reply(kind, reply, Instant::now()));
                }
                Some(Cmd::StartPings) => pinging = true,
                Some(Cmd::Close) | None => {
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, sink.send(Message::Close(None))).await;
                    break "left".into();
                }
            },
            _ = ticker.tick() => {
                sweep(&mut pending, Instant::now());
                if !pinging {
                    continue;
                }
                unanswered += 1;
                if unanswered >= PING_LIMIT && last_message.elapsed() > SILENCE_LIMIT {
                    break "ping timeout".into();
                }
                let id = crate::ap::random_hex(6);
                let frame = proto::request(&id, proto::types::PING, None);
                if sink.send(Message::Text(frame.into())).await.is_err() {
                    break "send failed".into();
                }
                pending.insert(id, Pending::Ping(Instant::now()));
            }
        }
    };
    for (_, p) in pending.drain() {
        if let Pending::Reply(_, reply, _) = p {
            let _ = reply.send(Err(SignalError::Closed));
        }
    }
    let _ = events.send(SignalEvent::Closed(reason));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stale_requests_and_pings_are_swept() {
        let mut pending = HashMap::new();
        let (waiting, _rx) = oneshot::channel();
        let (gone, rx) = oneshot::channel();
        drop(rx);
        let (late, _late_rx) = oneshot::channel();
        let start = Instant::now();
        pending.insert(
            "a".into(),
            Pending::Reply("subscribe".into(), waiting, start),
        );
        pending.insert("b".into(), Pending::Reply("subscribe".into(), gone, start));
        pending.insert("p".into(), Pending::Ping(start));
        sweep(&mut pending, start);
        assert!(pending.contains_key("a") && !pending.contains_key("b"));
        // At the caller's own timeout it is still there: the caller reports a timeout, not
        // a closed socket.
        tokio::time::advance(REQUEST_TIMEOUT).await;
        sweep(&mut pending, Instant::now());
        assert!(pending.contains_key("a"));
        tokio::time::advance(SWEEP_SLACK + Duration::from_millis(1)).await;
        pending.insert(
            "c".into(),
            Pending::Reply("leave".into(), late, Instant::now()),
        );
        sweep(&mut pending, Instant::now());
        let mut keys: Vec<&String> = pending.keys().collect();
        keys.sort();
        assert_eq!(keys, ["c", "p"]);
        tokio::time::advance(PING_INTERVAL * PING_LIMIT).await;
        sweep(&mut pending, Instant::now());
        assert!(!pending.contains_key("p"));
    }
}
