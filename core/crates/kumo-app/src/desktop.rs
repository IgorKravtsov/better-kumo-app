//! Kumo and the desktop around it: one running copy, `kumospace://` links handed over by the
//! system, and the tray menu. Everything the system tells Kumo outside its window arrives here
//! as a [`DesktopEvent`] and reaches the app through the [`events`] subscription.
//!
//! **One copy.** The first Kumo listens on a loopback port and writes the port and a random
//! secret to `instance` in its data folder (readable by the user only). A later launch reads
//! it, sends the secret and its arguments, and quits; the running Kumo shows its window and
//! acts on any `kumospace://` link among them. Windows and Linux open links by starting
//! `kumo <link>`, so they arrive this way. macOS sends a running app an Apple Event instead
//! (see `macos.rs`). Another data folder (`KUMO_DATA_DIR`) is another copy.
//!
//! **Control.** The same port and secret take `kumo-cli desktop …` requests
//! (`kumo_core::desktop::control`): each arrives as [`DesktopEvent::Control`], the app does it
//! with the window's own logic (`app/control.rs`) and answers through [`ControlCall::answer`].
//! A `watch` request stays open and gets the changes between snapshots, one JSON line each.

// The browser build has one instance per tab and no command line: only the links remain.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, clippy::forget_non_drop))]

use std::io::{BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

use iced::futures::Stream;
use kumo_core::desktop::control::{
    self, Action, CONTROL_HELLO, ErrorCode, INSTANCE_HELLO, Reply, Request,
};
use kumo_core::ws::Availability;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Debug, Clone, PartialEq)]
pub enum DesktopEvent {
    /// Show the window and bring it to the front.
    Show,
    /// A `kumospace://` link from the browser or another launch.
    Link(String),
    /// A status picked in the tray menu.
    SetStatus(Availability),
    /// A trackpad pinch (macOS): AppKit's magnification, + to zoom in.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Pinch(f32),
    /// Kumo became the active app (a click on it, ⌘Tab, the Dock).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Activated,
    /// A window left full screen (macOS), whoever asked.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    FullScreenLeft,
    Quit,
    /// A `kumo-cli desktop …` request; answered through [`ControlCall::answer`].
    Control(ControlCall),
}

/// A control request and the way back to the connection that sent it. Answered once; a call
/// dropped unanswered tells the client that the app did not handle it.
#[derive(Clone)]
pub struct ControlCall {
    pub request: Request,
    state: std::sync::Arc<Mutex<CallState>>,
}

struct CallState {
    reply: Option<std::sync::mpsc::Sender<Reply>>,
    started: bool,
}

impl ControlCall {
    pub fn new(request: Request) -> (Self, std::sync::mpsc::Receiver<Reply>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = CallState {
            reply: Some(tx),
            started: false,
        };
        (
            Self {
                request,
                state: std::sync::Arc::new(Mutex::new(state)),
            },
            rx,
        )
    }

    /// Whether the app may still do it: false once the client was told it timed out before the
    /// app got to it, so a late request is never done behind its back.
    pub fn start(&self) -> bool {
        let Ok(mut s) = self.state.lock() else {
            return false;
        };
        s.started = s.reply.is_some();
        s.started
    }

    /// Gives up waiting: whether the app had already started it. A call the app no longer
    /// holds at all was dropped unanswered: `None`.
    fn abandon(state: &std::sync::Weak<Mutex<CallState>>) -> Option<bool> {
        let state = state.upgrade()?;
        let mut s = state.lock().ok()?;
        s.reply = None;
        Some(s.started)
    }

    pub fn answer(&self, reply: Reply) {
        if let Some(tx) = self.state.lock().ok().and_then(|mut s| s.reply.take()) {
            let _ = tx.send(reply);
        }
    }
}

impl std::fmt::Debug for ControlCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the request's text: it may carry a message being sent.
        write!(f, "ControlCall({})", self.request.action.id())
    }
}

impl PartialEq for ControlCall {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.state, &other.state)
    }
}

type Channel = (
    UnboundedSender<DesktopEvent>,
    Mutex<Option<UnboundedReceiver<DesktopEvent>>>,
);

fn channel() -> &'static Channel {
    static CHANNEL: std::sync::OnceLock<Channel> = std::sync::OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = unbounded_channel();
        (tx, Mutex::new(Some(rx)))
    })
}

/// From any thread: the tray, the instance listener, Apple Events.
pub fn send(event: DesktopEvent) {
    let _ = channel().0.send(event);
}

pub fn events() -> impl Stream<Item = DesktopEvent> {
    let rx = channel().1.lock().ok().and_then(|mut r| r.take());
    iced::futures::stream::unfold(rx, |rx| async move {
        let mut rx = rx?;
        let event = rx.recv().await?;
        Some((event, Some(rx)))
    })
}

/// The `kumospace://` links among command-line arguments.
pub fn links(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .filter(|a| {
            a.get(..12)
                .is_some_and(|s| s.eq_ignore_ascii_case("kumospace://"))
        })
        .collect()
}

/// What a link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkAction {
    /// `kumospace://login?token=…`: the browser hand-off after signing in on the web.
    SignIn,
    /// `kumospace://chat/channel?channelUrl=…`: open a conversation, and with Kumo's own
    /// `parentMessageId=…` the thread a reply was written in.
    OpenChannel { url: String, parent_id: Option<i64> },
    /// `kumospace://recordings/<id>`: a finished cloud recording, in Settings → Recordings.
    Recording(String),
    /// Anything else only brings Kumo to the front.
    Show,
}

pub fn link_action(link: &str) -> LinkAction {
    let Ok(url) = url::Url::parse(link.trim()) else {
        return LinkAction::Show;
    };
    if !url.scheme().eq_ignore_ascii_case("kumospace") {
        return LinkAction::Show;
    }
    let path = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
    let query = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    match path.trim_end_matches('/') {
        "login" if query("token").is_some() => LinkAction::SignIn,
        "chat/channel" => match query("channelUrl") {
            Some(url) => LinkAction::OpenChannel {
                url,
                parent_id: query("parentMessageId")
                    .and_then(|p| p.parse().ok())
                    .filter(|p| *p > 0),
            },
            None => LinkAction::Show,
        },
        other => match other
            .strip_prefix("recordings/")
            .filter(|id| is_recording_id(id))
        {
            Some(id) => LinkAction::Recording(id.to_string()),
            None => LinkAction::Show,
        },
    }
}

/// The recording a link is to: the page the finished-recording message links to (`https://www.kumospace.com/recordings/<id>`), or `kumospace://recordings/<id>`.
pub fn recording_id(link: &str) -> Option<String> {
    let url = url::Url::parse(link.trim()).ok()?;
    if url.scheme().eq_ignore_ascii_case("kumospace") {
        return match link_action(link) {
            LinkAction::Recording(id) => Some(id),
            _ => None,
        };
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let kumospace = host == "kumospace.com" || host.ends_with(".kumospace.com");
    if !kumospace || !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let id = url
        .path()
        .strip_prefix("/recordings/")?
        .trim_end_matches('/');
    is_recording_id(id).then(|| id.to_string())
}

/// Kumospace's recording ids are UUIDs; another page under `/recordings/` is not one.
fn is_recording_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok()
}

/// Whether this process is the one Kumo, or handed its arguments over to it.
pub enum Instance {
    First,
    Handed,
}

fn instance_file(dir: &Path) -> PathBuf {
    dir.join(control::INSTANCE_FILE)
}

/// Hands `args` to a running Kumo, or becomes the running Kumo.
///
/// Ownership is an OS lock on `instance.lock`, held until the process exits: two launches at
/// once (a double click) cannot both win, and a crashed owner's lock goes with its process.
pub fn claim(dir: &Path, args: &[String]) -> Instance {
    let _ = std::fs::create_dir_all(dir);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"));
    let lock = match lock {
        Ok(f) => f,
        Err(e) => {
            eprintln!("kumo: single instance: {e}");
            return Instance::First;
        }
    };
    match lock.try_lock() {
        Ok(()) => {
            // Held for the life of the process.
            std::mem::forget(lock);
            if let Err(e) = listen(dir) {
                // Kumo still works, only without forwarding.
                eprintln!("kumo: single instance: {e}");
            }
            Instance::First
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            // The owner may still be starting and not yet listening.
            for _ in 0..20 {
                if let Ok(text) = std::fs::read_to_string(instance_file(dir))
                    && let Some((port, secret)) = control::parse_instance(&text)
                    && hand_over(port, secret, args).is_ok()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Instance::Handed
        }
        Err(std::fs::TryLockError::Error(e)) => {
            eprintln!("kumo: single instance: {e}");
            Instance::First
        }
    }
}

fn hand_over(port: u16, secret: &str, args: &[String]) -> std::io::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let body = serde_json::to_string(args).unwrap_or_else(|_| "[]".into());
    write!(stream, "{INSTANCE_HELLO}\n{secret}\n{body}\n")?;
    stream.flush()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    if answer.trim() == "ok" {
        Ok(())
    } else {
        Err(std::io::Error::other("another program holds Kumo's port"))
    }
}

fn listen(dir: &Path) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let secret = random_secret();
    std::fs::create_dir_all(dir)?;
    write_private(&instance_file(dir), &format!("{port}\n{secret}\n"))?;
    let secret = std::sync::Arc::new(secret);
    std::thread::Builder::new()
        .name("kumo-instance".into())
        .spawn(move || {
            // Each connection on its own thread, a few at once: a client that sends slowly
            // must not keep a real second launch from getting through. Only the handshake
            // counts here; control requests and watchers have their own budgets after it.
            static HANDSHAKES: AtomicUsize = AtomicUsize::new(0);
            for stream in listener.incoming().flatten() {
                let Some(slot) = Slot::take(&HANDSHAKES, MAX_HANDSHAKES) else {
                    continue;
                };
                let secret = secret.clone();
                let _ = std::thread::Builder::new()
                    .name("kumo-instance-conn".into())
                    .spawn(move || {
                        let received = receive(stream, &secret);
                        drop(slot);
                        match received {
                            Some(Received::Args(args)) => {
                                for link in links(args) {
                                    send(DesktopEvent::Link(link));
                                }
                                send(DesktopEvent::Show);
                            }
                            Some(Received::Control(stream, line)) => serve_control(stream, &line),
                            None => {}
                        }
                    });
            }
        })?;
    Ok(())
}

/// Connections still saying hello.
const MAX_HANDSHAKES: usize = 8;
/// Control requests being answered at once.
const MAX_REQUESTS: usize = 8;
/// `watch` streams at once.
const MAX_WATCHERS: usize = 4;

/// One of a budget's places, given back when dropped (a panic included).
struct Slot(&'static AtomicUsize);

impl Slot {
    fn take(count: &'static AtomicUsize, max: usize) -> Option<Self> {
        if count.fetch_add(1, SeqCst) >= max {
            count.fetch_sub(1, SeqCst);
            return None;
        }
        Some(Self(count))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

enum Received {
    /// A second launch's arguments (already answered "ok").
    Args(Vec<String>),
    /// A control request's line, not yet parsed, and the stream to answer on.
    Control(TcpStream, String),
}

fn receive(stream: TcpStream, secret: &str) -> Option<Received> {
    // The whole handshake, not each read, must finish within the deadline.
    let deadline = web_time::Instant::now() + Duration::from_secs(2);
    // The hello and the secret come before the body.
    let mut reader = BufReader::new(stream.take(control::MAX_REQUEST + 256));
    let mut line = || {
        let mut s = Vec::new();
        loop {
            let left = deadline.checked_duration_since(web_time::Instant::now())?;
            reader
                .get_ref()
                .get_ref()
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))
                .ok()?;
            let mut byte = [0u8; 1];
            match reader.read(&mut byte) {
                Ok(0) => return None,
                Ok(_) if byte[0] == b'\n' => break,
                Ok(_) => s.push(byte[0]),
                Err(_) => return None,
            }
        }
        let s = String::from_utf8(s).ok()?;
        Some(s.trim_end_matches('\r').to_string())
    };
    let hello = line()?;
    if (hello != INSTANCE_HELLO && hello != CONTROL_HELLO) || !same(&line()?, secret) {
        return None;
    }
    let body = line()?;
    let mut stream = reader.into_inner().into_inner();
    if hello == CONTROL_HELLO {
        return Some(Received::Control(stream, body));
    }
    let args: Vec<String> = serde_json::from_str(&body).ok()?;
    stream.write_all(b"ok\n").ok()?;
    Some(Received::Args(args))
}

/// Parses a control line: an unknown action is told apart from a malformed request.
fn parse_request(line: &str) -> Result<Request, Reply> {
    serde_json::from_str(line).map_err(|e| {
        let action = serde_json::from_str::<serde_json::Value>(line)
            .ok()
            .and_then(|v| v["action"].as_str().map(String::from));
        match action {
            Some(a) if !control::ACTIONS.iter().any(|i| i.id == a) => Reply::error(
                ErrorCode::UnknownAction,
                format!("unknown action \"{a}\"; `kumo-cli desktop capabilities` lists them"),
            ),
            _ => Reply::error(ErrorCode::BadRequest, format!("bad request: {e}")),
        }
    })
}

/// Asks the app and waits for its answer.
fn ask_app(request: Request, timeout: Duration) -> Reply {
    let (call, rx) = ControlCall::new(request);
    // Weak, so that a call the app drops unanswered closes the channel.
    let state = std::sync::Arc::downgrade(&call.state);
    send(DesktopEvent::Control(call));
    let dropped = || {
        Reply::error(
            ErrorCode::Failed,
            "Better Kumo Desktop did not handle the request (it may be quitting)",
        )
    };
    match rx.recv_timeout(timeout) {
        Ok(reply) => reply,
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => dropped(),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let started = ControlCall::abandon(&state);
            // An answer that came between the timeout and giving up still counts.
            if let Ok(reply) = rx.try_recv() {
                return reply;
            }
            match started {
                None => dropped(),
                Some(false) => Reply::error_with(
                    ErrorCode::Timeout,
                    "Better Kumo Desktop was busy and did not get to the request in time; \
                     nothing was done and it will not be done later",
                    serde_json::json!({"started": false}),
                ),
                Some(true) => {
                    let mut reply = control::ClientError::Timeout.reply();
                    if let Some(e) = reply.error.as_mut() {
                        e.details = serde_json::json!({"started": true});
                    }
                    reply
                }
            }
        }
    }
}

fn write_line(stream: &mut TcpStream, value: &impl serde::Serialize) -> std::io::Result<()> {
    let mut text = serde_json::to_string(value).map_err(std::io::Error::other)?;
    text.push('\n');
    stream.write_all(text.as_bytes())?;
    stream.flush()
}

fn serve_control(mut stream: TcpStream, line: &str) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let request = match parse_request(line) {
        Ok(r) => r,
        Err(reply) => {
            let _ = write_line(&mut stream, &reply);
            return;
        }
    };
    let busy = |what: &str| {
        Reply::error(
            ErrorCode::Unavailable,
            format!("Better Kumo Desktop is busy: too many {what} at once; try again"),
        )
    };
    static REQUESTS: AtomicUsize = AtomicUsize::new(0);
    static WATCHERS: AtomicUsize = AtomicUsize::new(0);
    if let Action::Watch {
        events,
        interval_ms,
    } = &request.action
    {
        let filters = match crate::control::watch_filters(events) {
            Ok(f) => f,
            Err(reply) => {
                let _ = write_line(&mut stream, &reply);
                return;
            }
        };
        let Some(_slot) = Slot::take(&WATCHERS, MAX_WATCHERS) else {
            let _ = write_line(&mut stream, &busy("watchers"));
            return;
        };
        let every = Duration::from_millis(
            interval_ms
                .unwrap_or(1000)
                .clamp(control::WATCH_MIN_MS, control::WATCH_MAX_MS),
        );
        watch(stream, filters, every);
        return;
    }
    let Some(_slot) = Slot::take(&REQUESTS, MAX_REQUESTS) else {
        let _ = write_line(&mut stream, &busy("requests"));
        return;
    };
    let reply = ask_app(request, control::REPLY_TIMEOUT);
    let _ = write_line(&mut stream, &reply);
}

/// Whether the client hung up (a read sees the end) without waiting.
fn hung_up(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let mut byte = [0u8; 1];
    let gone = match stream.peek(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
    };
    let _ = stream.set_nonblocking(false);
    gone
}

/// Snapshots every `every`, and the changes between them as JSON lines, until the client hangs
/// up or the app quits.
fn watch(mut stream: TcpStream, filters: Vec<String>, every: Duration) {
    let snapshot = || {
        ask_app(
            Request {
                action: Action::Snapshot,
                confirm: false,
            },
            control::SNAPSHOT_TIMEOUT,
        )
    };
    let first = snapshot();
    if !first.ok {
        let _ = write_line(&mut stream, &first);
        return;
    }
    let started = Reply::done(serde_json::json!({
        "watching": filters,
        "interval_ms": every.as_millis() as u64,
    }));
    if write_line(&mut stream, &started).is_err() {
        return;
    }
    let mut previous = first.result;
    let mut quiet_since = web_time::Instant::now();
    let mut missed = 0;
    loop {
        std::thread::sleep(every);
        if hung_up(&stream) {
            return;
        }
        let next = snapshot();
        let events = if next.ok {
            missed = 0;
            let events = crate::control::watch_events(&previous, &next.result, &filters);
            previous = next.result;
            events
        } else {
            // A busy app (a held menu, a live resize) skips a tick; only one that stays
            // unanswerable ends the stream.
            missed += 1;
            if missed >= 3 {
                let _ = write_line(
                    &mut stream,
                    &serde_json::json!({"event": "closed", "reason": next.error.map(|e| e.message)}),
                );
                return;
            }
            Vec::new()
        };
        for event in &events {
            if write_line(&mut stream, event).is_err() {
                return;
            }
        }
        if !events.is_empty() {
            quiet_since = web_time::Instant::now();
        } else if quiet_since.elapsed() >= control::HEARTBEAT {
            quiet_since = web_time::Instant::now();
            if write_line(&mut stream, &serde_json::json!({"event": "heartbeat"})).is_err() {
                return;
            }
        }
    }
}

/// No early exit, so the secret cannot be guessed byte by byte from response times.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn random_secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the system's random source on every platform.
    (0..4)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(
                web_time::SystemTime::now()
                    .duration_since(web_time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            format!("{:016x}", h.finish())
        })
        .collect()
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&tmp)?.write_all(text.as_bytes())?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_out_kumospace_links() {
        let args = [
            "kumo",
            "--x",
            "kumospace://login?token=a",
            "KUMOSPACE://chat/channel",
        ];
        assert_eq!(
            links(args.map(String::from)),
            vec!["kumospace://login?token=a", "KUMOSPACE://chat/channel"]
        );
        assert!(links(["https://kumospace.com".to_string()]).is_empty());
    }

    #[test]
    fn tells_what_a_link_asks_for() {
        assert_eq!(
            link_action("kumospace://login?token=abc.def&linkedPath=/x"),
            LinkAction::SignIn
        );
        assert_eq!(link_action("kumospace://login"), LinkAction::Show);
        assert_eq!(
            link_action("kumospace://chat/channel?channelUrl=sendbird_group_1"),
            LinkAction::OpenChannel {
                url: "sendbird_group_1".into(),
                parent_id: None
            }
        );
        for (p, parent_id) in [("42", Some(42)), ("0", None), ("-3", None), ("x", None)] {
            assert_eq!(
                link_action(&format!(
                    "kumospace://chat/channel?channelUrl=c&parentMessageId={p}"
                )),
                LinkAction::OpenChannel {
                    url: "c".into(),
                    parent_id
                }
            );
        }
        assert_eq!(link_action("kumospace://"), LinkAction::Show);
        assert_eq!(
            link_action("https://evil.example/login?token=x"),
            LinkAction::Show
        );
        assert_eq!(
            link_action("kumospace://recordings/8edfc733-1b10-4d1b-911e-e738eca8a766"),
            LinkAction::Recording("8edfc733-1b10-4d1b-911e-e738eca8a766".into())
        );
        assert_eq!(link_action("kumospace://recordings/"), LinkAction::Show);
        assert_eq!(link_action("kumospace://recordings/a/b"), LinkAction::Show);
    }

    #[test]
    fn finds_the_recording_a_link_is_to() {
        let id = "8edfc733-1b10-4d1b-911e-e738eca8a766";
        for link in [
            format!("https://www.kumospace.com/recordings/{id}"),
            format!("https://kumospace.com/recordings/{id}/"),
            format!("kumospace://recordings/{id}"),
        ] {
            assert_eq!(recording_id(&link).as_deref(), Some(id), "{link}");
        }
        for link in [
            format!("https://evil.example/recordings/{id}"),
            format!("https://kumospace.com.evil.example/recordings/{id}"),
            "https://www.kumospace.com/recordings/".to_string(),
            format!("https://www.kumospace.com/recordings/{id}/download"),
            "https://www.kumospace.com/demo".to_string(),
            format!("ftp://kumospace.com/recordings/{id}"),
        ] {
            assert_eq!(recording_id(&link), None, "{link}");
        }
    }

    #[test]
    fn a_second_launch_hands_its_arguments_to_the_first() {
        let dir = std::env::temp_dir().join(format!("kumo-instance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The channel's receiver is the app's; this test reads it in its place.
        let mut rx = channel().1.lock().unwrap().take().unwrap();
        assert!(matches!(claim(&dir, &[]), Instance::First));
        let args = vec!["kumo".to_string(), "kumospace://login?token=t".to_string()];
        assert!(matches!(claim(&dir, &args), Instance::Handed));
        let got = |rx: &mut UnboundedReceiver<DesktopEvent>| {
            for _ in 0..100 {
                if let Ok(e) = rx.try_recv() {
                    return Some(e);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            None
        };
        assert_eq!(
            got(&mut rx),
            Some(DesktopEvent::Link("kumospace://login?token=t".into()))
        );
        assert_eq!(got(&mut rx), Some(DesktopEvent::Show));

        // A wrong secret is turned away and changes nothing.
        let text = std::fs::read_to_string(instance_file(&dir)).unwrap();
        let (port, _) = control::parse_instance(&text).unwrap();
        assert!(hand_over(port, "wrong", &args).is_err());
        assert_eq!(rx.try_recv().ok(), None);

        // A control request arrives as an event, and its answer goes back to the client.
        let client_dir = dir.clone();
        let client = std::thread::spawn(move || {
            control::request(
                &client_dir,
                &Request {
                    action: Action::SettingsGet {
                        keys: vec!["own_camera".into()],
                    },
                    confirm: false,
                },
            )
        });
        let Some(DesktopEvent::Control(call)) = got(&mut rx) else {
            panic!("no control event");
        };
        assert_eq!(
            call.request.action,
            Action::SettingsGet {
                keys: vec!["own_camera".into()]
            }
        );
        call.answer(Reply::done(serde_json::json!({"value": "high"})));
        let reply = client.join().unwrap().unwrap();
        assert!(reply.ok);
        assert_eq!(reply.result["value"], "high");

        // An unknown action is refused by the listener, without reaching the app.
        let mut raw = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let secret = control::parse_instance(&text).unwrap().1.to_string();
        write!(
            raw,
            "{CONTROL_HELLO}\n{secret}\n{{\"action\":\"format_disk\"}}\n"
        )
        .unwrap();
        let mut answer = String::new();
        raw.read_to_string(&mut answer).unwrap();
        let reply: Reply = serde_json::from_str(answer.trim()).unwrap();
        assert_eq!(reply.error.unwrap().code, ErrorCode::UnknownAction);
        assert_eq!(rx.try_recv().ok(), None);

        // The wrong secret gets nothing at all.
        let mut raw = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(raw, "{CONTROL_HELLO}\nwrong\n{{\"action\":\"whoami\"}}\n").unwrap();
        let mut answer = String::new();
        let _ = raw.read_to_string(&mut answer);
        assert!(answer.is_empty(), "{answer}");
        assert_eq!(rx.try_recv().ok(), None);

        // A call the app drops unanswered tells the client so.
        let (call, reply_rx) = ControlCall::new(Request {
            action: Action::Whoami,
            confirm: false,
        });
        drop(call);
        assert!(reply_rx.recv().is_err());

        let _ = std::fs::remove_dir_all(dir);

        // A stale file a crashed Kumo left (no lock held) does not stop the next launch.
        let stale = std::env::temp_dir().join(format!("kumo-stale-{}", std::process::id()));
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(instance_file(&stale), "1\nsecret\n").unwrap();
        assert!(matches!(claim(&stale, &[]), Instance::First));
        let _ = std::fs::remove_dir_all(stale);
    }

    #[test]
    fn a_call_given_up_on_before_it_started_is_never_done() {
        let request = Request {
            action: Action::Whoami,
            confirm: false,
        };
        let (call, rx) = ControlCall::new(request.clone());
        let state = std::sync::Arc::downgrade(&call.state);
        assert_eq!(ControlCall::abandon(&state), Some(false), "not started yet");
        assert!(!call.start(), "the app must drop it");
        call.answer(Reply::done(serde_json::Value::Null));
        assert!(rx.try_recv().is_err());

        let (call, rx) = ControlCall::new(request);
        let state = std::sync::Arc::downgrade(&call.state);
        assert!(call.start());
        assert_eq!(
            ControlCall::abandon(&state),
            Some(true),
            "already under way"
        );
        call.answer(Reply::done(serde_json::Value::Null));
        assert!(rx.try_recv().is_err());
        drop(call);
        assert_eq!(ControlCall::abandon(&state), None, "dropped unanswered");
    }

    #[test]
    fn slots_are_given_back_when_dropped() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let a = Slot::take(&COUNT, 2).unwrap();
        let b = Slot::take(&COUNT, 2).unwrap();
        assert!(Slot::take(&COUNT, 2).is_none());
        drop(a);
        let c = Slot::take(&COUNT, 2).unwrap();
        drop((b, c));
        assert_eq!(COUNT.load(SeqCst), 0);
    }

    #[test]
    fn secrets_differ() {
        let (a, b) = (random_secret(), random_secret());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(same(&a, &a.clone()) && !same(&a, &b));
    }
}
