//! The signalling socket task, after `WssSigChannel` and `SoupSFU` in daily-js 0.92.2's call
//! machine: `join-for-sig` until `sig-ack`, `sig-ack {lTs}` keep-alives when the socket has
//! been quiet for 1.9 s (checked every 2 s), stale-socket detection after 10 s, mediasoup
//! requests matched by `_sendTs`, and reconnects that rejoin with the same meeting session.
//! The presence goes out again every 5 s with `joinedAt` (daily-js's `_heartbeat`): the
//! server drops a session whose presence is ~30 s old. `DAILY_SFU_TRACE=1` prints every
//! frame to stderr, JWTs redacted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, MissedTickBehavior};
use tokio_tungstenite::tungstenite::Message;

use super::proto::{
    self, Ack, Incoming, JOIN_FOR_SIG, SIG_ACK, SIG_DISCONNECT_PRESENCE, SIG_PRESENCE, Soup,
};
use crate::room::{RoomClient, RoomUrl, about_client, alt_wss_uri};

pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const ACK_EVERY: Duration = Duration::from_secs(2);
const QUIET_BEFORE_ACK: Duration = Duration::from_millis(1900);
const STALE_AFTER: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(1425);
/// daily-js's `_heartbeat` interval: the presence is sent again this often.
const PRESENCE_EVERY: Duration = Duration::from_secs(5);
/// A rejoined socket the server closes sooner than this is a refused session…
const SHORT_LIVED: Duration = Duration::from_secs(5);
/// …and after this many in a row the session id is given up (`Ended`), so the caller can
/// join afresh.
const REFUSED_REJOINS: u32 = 3;

#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum SignalError {
    #[error("could not connect the signalling socket: {0}")]
    Connect(String),
    #[error("signalling socket closed")]
    Closed,
    #[error("request {0} timed out")]
    Timeout(String),
    #[error("request canceled")]
    Canceled,
    /// The socket was lost (or the client was reconnecting) before the answer came.
    #[error("signalling socket lost")]
    Lost,
    #[error("{0}")]
    Server(String),
}

/// What is needed to join the signalling channel.
#[derive(Debug, Clone)]
pub struct SignalConfig {
    pub wss_uri: String,
    /// `domain/roomName`.
    pub mtg_str: String,
    /// Our session (participant) id.
    pub session_id: String,
    pub sig_authz: String,
    /// Our presence for `join-for-sig` (see `proto::local_presence`).
    pub presence: Value,
    /// How to look the room up again before a reconnect, as daily-js does: the answer
    /// names the worker that now hosts the meeting and a fresh `sigAuthz`. Without it,
    /// reconnects go back to `wss_uri`.
    pub lookup: Option<Lookup>,
}

/// The room lookup repeated before each reconnect.
#[derive(Clone)]
pub struct Lookup {
    pub rooms: RoomClient,
    pub url: RoomUrl,
    /// The meeting token.
    pub token: String,
}

impl std::fmt::Debug for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lookup")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// Events from the signalling task.
#[derive(Debug, Clone, PartialEq)]
pub enum SignalEvent {
    /// Joined (first `sig-ack`), with the participants already there.
    Joined(Ack),
    Presence {
        peer_id: String,
        presence: Option<proto::Presence>,
        left_reason: Option<String>,
    },
    /// SFU notifications that answer no request (tracks, closed consumers, active speaker).
    Soup(Soup),
    AppMessage {
        from: Option<String>,
        data: Value,
    },
    /// The socket dropped; the task is reconnecting.
    Reconnecting,
    /// Reconnected and rejoined: SFU state (transports, consumers) must be rebuilt.
    Reconnected(Ack),
    /// The room was deleted, or reconnecting failed; the task has ended.
    Ended(String),
}

enum Command {
    Request {
        msg_str: String,
        data: Value,
        reply: oneshot::Sender<Result<Value, SignalError>>,
    },
    Send {
        msg_str: String,
        data: Value,
    },
    Presence(Value),
    Leave {
        done: oneshot::Sender<()>,
    },
}

/// A handle to the signalling task. Dropping every handle closes the socket.
#[derive(Clone)]
pub struct SignalClient {
    commands: mpsc::UnboundedSender<Command>,
    sig_authz: Arc<Mutex<String>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl SignalClient {
    /// Connects, sends `join-for-sig` and waits for the first `sig-ack`.
    pub async fn connect(
        config: SignalConfig,
    ) -> Result<(Self, mpsc::UnboundedReceiver<SignalEvent>), SignalError> {
        let (events_tx, events) = mpsc::unbounded_channel();
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let sig_authz = Arc::new(Mutex::new(config.sig_authz.clone()));
        let mut task = Task {
            shared_authz: sig_authz.clone(),
            config,
            events: events_tx,
            pending: HashMap::new(),
            seq: 0,
            mtg_session_id: None,
            last_recv: Instant::now(),
            last_ack_sent: None,
            after_ack: Vec::new(),
            joined_at: None,
            skip_lookup: false,
            last_presence: Instant::now(),
        };
        let (mut ws, ack) = task.open(true).await?;
        // daily-js stamps `joinedAt` (server time) on the first `sig-ack` and starts its
        // heartbeat, which sends the presence at once: peers do not show a participant
        // without `joinedAt`.
        task.joined_at = Some(ack.server_ts.unwrap_or_else(now_ms));
        if !task.send_presence(&mut ws).await {
            return Err(SignalError::Connect("closed after sig-ack".into()));
        }
        let _ = task.events.send(SignalEvent::Joined(ack.clone()));
        task.dispatch(Incoming::Ack(ack));
        task.dispatch_after_ack();
        tokio::spawn(task.run(ws, commands_rx));
        Ok((
            Self {
                commands,
                sig_authz,
            },
            events,
        ))
    }

    /// The latest `sigAuthz` (the server renews it about every 30 s), for
    /// `join-as-new-peer`.
    pub fn sig_authz(&self) -> String {
        self.sig_authz.lock().map(|a| a.clone()).unwrap_or_default()
    }

    /// A mediasoup request (`sendSoupMsg`): resolves with the answer's `msgData`, or fails
    /// on timeout, cancellation, a lost socket or an `error` in the answer.
    pub async fn request(&self, msg_str: &str, data: Value) -> Result<Value, SignalError> {
        let (reply, rx) = oneshot::channel();
        self.commands
            .send(Command::Request {
                msg_str: msg_str.to_string(),
                data,
                reply,
            })
            .map_err(|_| SignalError::Closed)?;
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(SignalError::Lost),
            Err(_) => Err(SignalError::Timeout(msg_str.to_string())),
        }
    }

    /// `sendSoupMsgNoWait`.
    pub fn send(&self, msg_str: &str, data: Value) {
        let _ = self.commands.send(Command::Send {
            msg_str: msg_str.to_string(),
            data,
        });
    }

    /// Updates our presence (`sig-presence`), and keeps it for rejoins.
    pub fn set_presence(&self, presence: Value) {
        let _ = self.commands.send(Command::Presence(presence));
    }

    /// Leaves: `close-connection` to the SFU, the disconnect presence, then closes.
    pub async fn leave(&self) {
        let (done, rx) = oneshot::channel();
        if self.commands.send(Command::Leave { done }).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
        }
    }
}

struct Task {
    config: SignalConfig,
    /// `config.sig_authz`, shared with the handles.
    shared_authz: Arc<Mutex<String>>,
    events: mpsc::UnboundedSender<SignalEvent>,
    pending: HashMap<String, oneshot::Sender<Result<Value, SignalError>>>,
    seq: u64,
    mtg_session_id: Option<String>,
    last_recv: Instant,
    last_ack_sent: Option<Instant>,
    /// The rest of the frame that held the `sig-ack`.
    after_ack: Vec<Incoming>,
    /// `joinedAt` (server ms) from the first `sig-ack`, part of every presence after it.
    joined_at: Option<u64>,
    /// The next reconnect goes to the worker a `moveMeeting` named, without a lookup.
    skip_lookup: bool,
    last_presence: Instant,
}

enum Reconnect {
    Done(Box<Ws>, Ack),
    Left(oneshot::Sender<()>),
    Failed(String),
}

enum Exit {
    Leave(oneshot::Sender<()>),
    Lost,
    Ended(String),
}

impl Task {
    /// `wssConnect` + `join-for-sig` + wait for `sig-ack`. Odd attempts on first join use the
    /// alternate host, as daily-js does.
    async fn open(&mut self, first: bool) -> Result<(Ws, Ack), SignalError> {
        let mut last_err = String::new();
        for attempt in 0..CONNECT_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(RETRY_DELAY).await;
            }
            let uri = if first && attempt % 2 == 1 {
                alt_wss_uri(&self.config.wss_uri)
            } else {
                self.config.wss_uri.clone()
            };
            match tokio::time::timeout(CONNECT_TIMEOUT, self.join(&uri, first)).await {
                Ok(Ok(ok)) => return Ok(ok),
                Ok(Err(e)) => last_err = e.to_string(),
                Err(_) => last_err = "websocket connection timed out".into(),
            }
        }
        Err(SignalError::Connect(last_err))
    }

    async fn join(&mut self, uri: &str, first: bool) -> Result<(Ws, Ack), SignalError> {
        let (mut ws, _) = tokio_tungstenite::connect_async(uri)
            .await
            .map_err(|e| SignalError::Connect(e.to_string()))?;
        let mut data = json!({
            "sfuRequired": true,
            "presence": self.presence(),
            "sigAuthz": self.config.sig_authz,
            "mtgSession": { "id": self.mtg_session_id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string()) },
            "aboutClient": about_client(),
        });
        if !first {
            data["topology"] = json!(proto::TOPOLOGY_SFU);
        }
        let text = proto::frame(
            JOIN_FOR_SIG,
            data,
            Some((&self.config.mtg_str, &self.config.session_id)),
        );
        trace("out", &text);
        ws.send(Message::text(text))
            .await
            .map_err(|e| SignalError::Connect(e.to_string()))?;
        while let Some(msg) = ws.next().await {
            let msg = msg.map_err(|e| SignalError::Connect(e.to_string()))?;
            let Message::Text(text) = msg else {
                continue;
            };
            trace("in", &text);
            let mut frame = proto::parse(&text).into_iter();
            while let Some(incoming) = frame.next() {
                if let Incoming::Ack(ack) = incoming {
                    // A `sig-batch` may go on after the ack: handled once the join is reported.
                    self.after_ack = frame.collect();
                    if ack.mtg_session_id.is_some() {
                        self.mtg_session_id = ack.mtg_session_id.clone();
                    }
                    if let Some(authz) = &ack.sig_authz {
                        self.set_sig_authz(authz.clone());
                    }
                    self.last_recv = Instant::now();
                    return Ok((ws, ack));
                }
                self.dispatch(incoming);
            }
        }
        Err(SignalError::Connect("closed before sig-ack".into()))
    }

    async fn run(mut self, mut ws: Ws, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut opened = Instant::now();
        let mut rejoined = false;
        let mut refused = 0;
        loop {
            match self.serve(&mut ws, &mut commands).await {
                Exit::Leave(done) => {
                    let _ = ws.close(None).await;
                    let _ = done.send(());
                    return;
                }
                Exit::Ended(reason) => {
                    let _ = ws.close(None).await;
                    self.cancel_pending();
                    let _ = self.events.send(SignalEvent::Ended(reason));
                    return;
                }
                Exit::Lost => {
                    self.cancel_pending();
                    // The server closes a rejoin at once when it no longer accepts this
                    // session id; rejoining with it again would go on forever.
                    if rejoined && opened.elapsed() < SHORT_LIVED {
                        refused += 1;
                    } else {
                        refused = 0;
                    }
                    if refused >= REFUSED_REJOINS {
                        let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                        let _ = self
                            .events
                            .send(SignalEvent::Ended("the server refused the session".into()));
                        return;
                    }
                    let _ = self.events.send(SignalEvent::Reconnecting);
                    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
                    match self.reconnect(&mut commands).await {
                        Reconnect::Done(new_ws, ack) => {
                            ws = *new_ws;
                            opened = Instant::now();
                            rejoined = true;
                            // The ack's presences are everyone there now; the call replaces
                            // its roster with them.
                            let _ = self.events.send(SignalEvent::Reconnected(ack));
                            self.dispatch_after_ack();
                        }
                        Reconnect::Left(done) => {
                            let _ = done.send(());
                            return;
                        }
                        Reconnect::Failed(reason) => {
                            let _ = self.events.send(SignalEvent::Ended(reason));
                            return;
                        }
                    }
                }
            }
        }
    }

    /// Rejoins after a loss. Meanwhile requests fail at once and sends are dropped (they were
    /// for the SFU session the loss ended), the latest presence is kept for after the rejoin,
    /// and a leave gives up at once instead of rejoining first.
    async fn reconnect(&mut self, commands: &mut mpsc::UnboundedReceiver<Command>) -> Reconnect {
        let mut presence: Option<Value> = None;
        let opened = {
            let open = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if !std::mem::take(&mut self.skip_lookup) {
                    self.relookup().await;
                }
                self.open(false).await
            };
            tokio::pin!(open);
            loop {
                tokio::select! {
                    opened = &mut open => break opened,
                    cmd = commands.recv() => match cmd {
                        Some(Command::Request { reply, .. }) => {
                            let _ = reply.send(Err(SignalError::Lost));
                        }
                        Some(Command::Send { .. }) => {}
                        Some(Command::Presence(p)) => presence = Some(p),
                        Some(Command::Leave { done }) => return Reconnect::Left(done),
                        None => return Reconnect::Failed("all handles dropped".into()),
                    },
                }
            }
        };
        match opened {
            Ok((mut ws, ack)) => {
                if let Some(p) = presence {
                    self.config.presence = p;
                }
                // The heartbeat goes on on the new socket at once.
                let _ = self.send_presence(&mut ws).await;
                Reconnect::Done(Box::new(ws), ack)
            }
            Err(e) => Reconnect::Failed(e.to_string()),
        }
    }

    async fn serve(
        &mut self,
        ws: &mut Ws,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Exit {
        let mut tick = tokio::time::interval(ACK_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tokio::select! {
                msg = ws.next() => match msg {
                    Some(Ok(Message::Text(text))) => {
                        trace("in", &text);
                        self.last_recv = Instant::now();
                        for incoming in proto::parse(&text) {
                            match incoming {
                                Incoming::RoomDeleted => return Exit::Ended("room deleted".into()),
                                Incoming::MoveMeeting { wss_uri: Some(uri), .. } => {
                                    // The meeting moved to another worker: rejoin there now.
                                    self.config.wss_uri = uri;
                                    self.skip_lookup = true;
                                    return Exit::Lost;
                                }
                                incoming => self.dispatch(incoming),
                            }
                        }
                    }
                    other @ (Some(Ok(Message::Close(_))) | Some(Err(_)) | None) => {
                        trace("lost", &format!("{other:?}"));
                        return Exit::Lost;
                    }
                    Some(Ok(_)) => self.last_recv = Instant::now(),
                },
                cmd = commands.recv() => match cmd {
                    Some(Command::Request { msg_str, data, reply }) => {
                        let ts = self.next_ts();
                        let mut data = data;
                        data["_sendTs"] = json!(ts);
                        if !self.send(ws, proto::frame(&msg_str, data, None)).await {
                            let _ = reply.send(Err(SignalError::Lost));
                            return Exit::Lost;
                        }
                        self.pending.insert(ts, reply);
                    }
                    Some(Command::Send { msg_str, data }) => {
                        let mut data = data;
                        data["_sendTs"] = json!(self.next_ts());
                        if !self.send(ws, proto::frame(&msg_str, data, None)).await {
                            return Exit::Lost;
                        }
                    }
                    Some(Command::Presence(presence)) => {
                        self.config.presence = presence;
                        if !self.send_presence(ws).await {
                            return Exit::Lost;
                        }
                    }
                    Some(Command::Leave { done }) => {
                        let mut close = json!({});
                        close["_sendTs"] = json!(self.next_ts());
                        self.send(ws, proto::frame(proto::soup::CLOSE_CONNECTION, close, None)).await;
                        self.send(ws, proto::frame(SIG_PRESENCE, json!(SIG_DISCONNECT_PRESENCE), None)).await;
                        self.cancel_pending();
                        return Exit::Leave(done);
                    }
                    None => return Exit::Ended("all handles dropped".into()),
                },
                _ = tick.tick() => {
                    // Requests that timed out (their caller stopped waiting).
                    self.pending.retain(|_, reply| !reply.is_closed());
                    let now = Instant::now();
                    let quiet = now.duration_since(self.last_recv);
                    if quiet > STALE_AFTER && self.last_ack_sent.is_some_and(|t| t > self.last_recv) {
                        return Exit::Lost;
                    }
                    // daily-js's `_heartbeat`: the presence again every 5 s. The server
                    // forgets a participant whose presence is older than about 30 s: it
                    // closes the socket and refuses that session id from then on.
                    if now.duration_since(self.last_presence) >= PRESENCE_EVERY
                        && !self.send_presence(ws).await
                    {
                        return Exit::Lost;
                    }
                    if quiet >= QUIET_BEFORE_ACK {
                        let frame = proto::frame(SIG_ACK, json!({ "lTs": now_ms() }), None);
                        if !self.send(ws, frame).await {
                            return Exit::Lost;
                        }
                        self.last_ack_sent = Some(now);
                    }
                }
            }
        }
    }

    /// `retryFailedConnection`: looks the room up again and takes its worker and
    /// `sigAuthz`; when the lookup fails, the previous worker is tried.
    async fn relookup(&mut self) {
        let Some(lookup) = &self.config.lookup else {
            return;
        };
        match lookup
            .rooms
            .check(&lookup.url, &self.config.session_id, &lookup.token)
            .await
        {
            Ok(info) => {
                if let Some(worker) = info.worker.filter(|w| !w.wss_uri.is_empty()) {
                    self.config.wss_uri = worker.wss_uri;
                }
                if let Some(authz) = info.sig_authz {
                    self.set_sig_authz(authz);
                }
            }
            Err(e) => trace("lookup", &e.to_string()),
        }
    }

    /// Our presence as sent: the latest one set, with `joinedAt` once joined.
    fn presence(&self) -> Value {
        let mut presence = self.config.presence.clone();
        if let (Some(at), Some(p)) = (self.joined_at, presence.as_object_mut()) {
            p.insert("joinedAt".into(), json!(at));
        }
        presence
    }

    async fn send(&self, ws: &mut Ws, text: String) -> bool {
        trace("out", &text);
        ws.send(Message::text(text)).await.is_ok()
    }

    /// Sends our presence (the heartbeat's `maybeSendPresence({forceSend: true})`).
    async fn send_presence(&mut self, ws: &mut Ws) -> bool {
        self.last_presence = Instant::now();
        self.send(ws, proto::frame(SIG_PRESENCE, self.presence(), None))
            .await
    }

    fn set_sig_authz(&mut self, authz: String) {
        if let Ok(mut shared) = self.shared_authz.lock() {
            shared.clone_from(&authz);
        }
        self.config.sig_authz = authz;
    }

    fn next_ts(&mut self) -> String {
        self.seq = (self.seq + 1) % 1_000_000_000;
        proto::send_ts(now_ms(), self.seq)
    }

    fn dispatch(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::Soup(soup) => {
                if let Some(reply) = soup.k_ts.as_ref().and_then(|ts| self.pending.remove(ts)) {
                    let result = match soup.data.get("error") {
                        Some(err) if !err.is_null() => Err(SignalError::Server(error_text(err))),
                        _ if soup.data.get("canceled").and_then(Value::as_bool) == Some(true) => {
                            Err(SignalError::Canceled)
                        }
                        _ => Ok(soup.data.clone()),
                    };
                    let _ = reply.send(result);
                }
                if soup.tracks.is_some()
                    || !soup.consumers_closed.is_empty()
                    || !soup.producers_closed.is_empty()
                    || soup.active_speaker.is_some()
                    || soup.k_ts.is_none()
                {
                    let _ = self.events.send(SignalEvent::Soup(soup));
                }
            }
            Incoming::Presence {
                peer_id,
                presence,
                left_reason,
            } => {
                if peer_id != self.config.session_id {
                    let _ = self.events.send(SignalEvent::Presence {
                        peer_id,
                        presence,
                        left_reason,
                    });
                }
            }
            Incoming::Ack(ack) => {
                // The server renews `sigAuthz` in a `sig-ack` about every 30 s; rejoins
                // must use the latest one.
                if let Some(authz) = ack.sig_authz {
                    self.set_sig_authz(authz);
                }
                for (peer_id, presence) in ack.presences {
                    if peer_id != self.config.session_id {
                        let _ = self.events.send(SignalEvent::Presence {
                            peer_id,
                            presence: Some(presence),
                            left_reason: None,
                        });
                    }
                }
            }
            Incoming::AppMessage { from, data } => {
                let _ = self.events.send(SignalEvent::AppMessage { from, data });
            }
            Incoming::MoveMeeting {
                wss_uri: Some(uri), ..
            } => self.config.wss_uri = uri,
            Incoming::MoveMeeting { .. } | Incoming::RoomDeleted | Incoming::Other(_) => {}
        }
    }

    /// What came in the ack's frame after it.
    fn dispatch_after_ack(&mut self) {
        for incoming in std::mem::take(&mut self.after_ack) {
            self.dispatch(incoming);
        }
    }

    fn cancel_pending(&mut self) {
        for (_, reply) in self.pending.drain() {
            let _ = reply.send(Err(SignalError::Lost));
        }
    }
}

fn error_text(err: &Value) -> String {
    err.get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| err.as_str().map(str::to_string))
        .unwrap_or_else(|| err.to_string())
}

/// `DAILY_SFU_TRACE=1` prints every signalling frame and the call's commands to stderr,
/// tokens redacted.
pub(crate) fn trace(what: &str, text: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("DAILY_SFU_TRACE").is_some_and(|v| v != "0")) {
        eprintln!("daily-sfu {what}: {}", redact_jwts(text));
    }
}

/// Replaces every JWT (`eyJ…`) in `text` with `eyJ…`.
fn redact_jwts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("eyJ") {
        out.push_str(&rest[..at]);
        out.push_str("eyJ…");
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '=')))
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::redact_jwts;

    #[test]
    fn traces_redact_jwts() {
        assert_eq!(
            redact_jwts(r#"{"sigAuthz":"eyJhbGci.eyJzIjoi.c2ln_-x","a":"eyJ"}"#),
            r#"{"sigAuthz":"eyJ…","a":"eyJ…"}"#
        );
        assert_eq!(redact_jwts("plain"), "plain");
    }
}
