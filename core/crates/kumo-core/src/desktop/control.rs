//! Better Kumo Desktop's local control interface: `kumo-cli desktop …` asks the running app to
//! do what its window does (settings, status, the office, the call, chat) and answers with what
//! actually happened.
//!
//! **Transport.** The single-instance port of Better Kumo Desktop (`kumo-app/src/desktop.rs`):
//! the app listens on 127.0.0.1 and writes the port and a random secret to `instance` in its data
//! folder, readable by the user only. A client connects, sends [`CONTROL_HELLO`], the secret and
//! one [`Request`] as a JSON line; the app answers one [`Reply`] line and closes. A `watch`
//! request instead gets one JSON event per line until either side hangs up. Nothing listens
//! beyond loopback and nothing works without the secret: only the user who runs the app can
//! read it.
//!
//! **Actions.** [`Action`] is the whole vocabulary: typed, explicit (`on`/`off`, never a blind
//! toggle) and checked by the app before anything changes. [`ACTIONS`] describes each one for
//! `capabilities` and `--help`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A second launch handing over its arguments (`kumospace://` links).
pub const INSTANCE_HELLO: &str = "kumo-instance 1";
pub const CONTROL_HELLO: &str = "kumo-control 1";
/// The port and secret, in the data folder.
pub const INSTANCE_FILE: &str = "instance";
/// The longest request body: a 10 000-character message fits, escaped.
pub const MAX_REQUEST: u64 = 128 * 1024;
pub const MAX_REPLY: u64 = 32 * 1024 * 1024;
/// How long the app may take to answer: chat history and sends wait for the server.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// `watch` takes a snapshot at most this often…
pub const WATCH_MIN_MS: u64 = 500;
/// …and at least this often, so a quiet stream still beats within [`HEARTBEAT`] and a little.
pub const WATCH_MAX_MS: u64 = 10_000;
/// A quiet `watch` stream says it is alive this often.
pub const HEARTBEAT: Duration = Duration::from_secs(15);
/// How long `watch` waits for one snapshot before skipping that tick.
pub const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

/// Better Kumo Desktop's data folder: `KUMO_DATA_DIR`, else the platform's place for "Kumo".
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("KUMO_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Kumo")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Kumo")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("kumo")
    }
}

pub fn parse_instance(text: &str) -> Option<(u16, &str)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let secret = lines.next()?.trim();
    (!secret.is_empty()).then_some((port, secret))
}

/// One `key=value` of `settings set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

/// Everything a client may ask. Person, room, floor and channel targets are ids or names; the
/// app resolves them and refuses an unknown or ambiguous one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Capabilities,
    Snapshot,
    /// Events as JSON lines until the client hangs up (handled by the listener, not the UI).
    Watch {
        #[serde(default)]
        events: Vec<String>,
        #[serde(default)]
        interval_ms: Option<u64>,
    },
    Whoami,
    SettingsList,
    SettingsGet {
        keys: Vec<String>,
    },
    SettingsSet {
        values: Vec<KeyValue>,
    },
    StatusGet,
    StatusSet {
        #[serde(default)]
        availability: Option<String>,
        #[serde(default)]
        note: Option<String>,
    },
    SavedStatuses,
    SavedStatusApply {
        index: usize,
    },
    SavedStatusAdd {
        text: String,
        #[serde(default)]
        availability: Option<String>,
    },
    SavedStatusRemove {
        index: usize,
    },
    Spaces,
    Floors,
    Rooms {
        #[serde(default)]
        floor: Option<String>,
    },
    People {
        #[serde(default)]
        floor: Option<String>,
        #[serde(default)]
        room: Option<String>,
        #[serde(default)]
        query: Option<String>,
    },
    Person {
        target: String,
    },
    GoFloor {
        floor: String,
    },
    GoRoom {
        room: String,
    },
    Move {
        x: f64,
        y: f64,
    },
    Home,
    GoPerson {
        target: String,
    },
    Follow {
        target: String,
    },
    Unfollow,
    FollowRequest {
        target: String,
    },
    FollowerRemove {
        target: String,
    },
    Door {
        #[serde(default)]
        room: Option<String>,
        open: bool,
    },
    Knock {
        room: String,
    },
    Emote {
        emoji: String,
    },
    Hand {
        up: bool,
    },
    Nudge {
        target: String,
    },
    CallStatus,
    CallJoin,
    CallLeave,
    Mic {
        on: bool,
    },
    Camera {
        on: bool,
    },
    Devices,
    DeviceSet {
        #[serde(default)]
        mic: Option<String>,
        #[serde(default)]
        speaker: Option<String>,
    },
    ShareStart,
    ShareStop,
    BroadcastMute {
        muted: bool,
    },
    Pip {
        on: bool,
    },
    Gallery {
        on: bool,
    },
    Participants,
    ParticipantMute {
        target: String,
    },
    ChatChannels {
        #[serde(default)]
        unread: bool,
        #[serde(default)]
        query: Option<String>,
    },
    ChatHistory {
        channel: String,
        #[serde(default)]
        limit: Option<u32>,
        #[serde(default)]
        thread: Option<i64>,
    },
    ChatSearch {
        query: String,
        #[serde(default)]
        channel: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ChatSend {
        #[serde(default)]
        channel: Option<String>,
        #[serde(default)]
        user: Option<String>,
        text: String,
        #[serde(default)]
        parent: Option<i64>,
    },
    ChatEdit {
        channel: String,
        message: i64,
        text: String,
    },
    ChatDelete {
        channel: String,
        message: i64,
    },
    ChatReact {
        channel: String,
        message: i64,
        emoji: String,
        on: bool,
    },
    ChatMarkRead {
        channel: String,
    },
    FloorChatSend {
        public: bool,
        text: String,
    },
    WindowShow,
    WindowHide,
    SettingsOpen,
    CenterOnMe,
}

impl Action {
    /// The stable id, as in [`ACTIONS`] and the JSON's `action`.
    pub fn id(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v["action"].as_str().map(String::from))
            .unwrap_or_default()
    }

    pub fn info(&self) -> Option<&'static ActionInfo> {
        let id = self.id();
        ACTIONS.iter().find(|a| a.id == id)
    }
}

/// An action and whether the user confirmed it: `{"action": "nudge", "target": "Amy",
/// "confirm": true}`. Unknown actions and fields are refused, not ignored.
///
/// `confirm` rides in the same flat object as the action's own fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub action: Action,
    /// The user confirmed an action that affects others or cannot be undone (`--yes`).
    pub confirm: bool,
}

impl Serialize for Request {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut v = serde_json::to_value(&self.action).map_err(serde::ser::Error::custom)?;
        if let Some(o) = v.as_object_mut() {
            o.insert("confirm".into(), Value::Bool(self.confirm));
        }
        v.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut v = Value::deserialize(d)?;
        let confirm = match v.as_object_mut().and_then(|o| o.remove("confirm")) {
            None => false,
            Some(Value::Bool(b)) => b,
            Some(_) => return Err(D::Error::custom("confirm must be true or false")),
        };
        let given: Vec<String> = v
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        let action = Action::deserialize(v).map_err(D::Error::custom)?;
        // serde does not check `deny_unknown_fields` for variants without fields: every key
        // given must be one the action has.
        let known = serde_json::to_value(&action).map_err(D::Error::custom)?;
        if let Some(extra) = given.iter().find(|k| known.get(k.as_str()).is_none()) {
            return Err(D::Error::custom(format!("unknown field `{extra}`")));
        }
        Ok(Self { action, confirm })
    }
}

/// What an action needs before the app can do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Needs {
    /// Nothing: answers on any screen.
    App,
    /// Signed in, with a space open (the office, the demo Floor included).
    Office,
    /// In the Floor's call.
    Call,
    /// A build with calls (camera, microphone, screens).
    CallsBuild,
    /// The chat server connected (not in the demo).
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ActionInfo {
    pub id: &'static str,
    pub group: &'static str,
    pub summary: &'static str,
    pub needs: &'static [Needs],
    /// Refused without `confirm`: it reaches other people, publishes you, or cannot be undone.
    /// For an on/off action only turning it on is (the microphone, the camera).
    pub confirm: bool,
    pub read_only: bool,
}

const fn info(
    id: &'static str,
    group: &'static str,
    summary: &'static str,
    needs: &'static [Needs],
    confirm: bool,
    read_only: bool,
) -> ActionInfo {
    ActionInfo {
        id,
        group,
        summary,
        needs,
        confirm,
        read_only,
    }
}

use Needs::{App as A, Call as C, CallsBuild as B, Chat as H, Office as O};

pub const ACTIONS: &[ActionInfo] = &[
    info(
        "capabilities",
        "meta",
        "What can be done now, and why not",
        &[A],
        false,
        true,
    ),
    info(
        "snapshot",
        "meta",
        "The app's state at once: you, office, call, chat, settings",
        &[A],
        false,
        true,
    ),
    info(
        "watch",
        "meta",
        "Changes as JSON lines (presence, me, call, chat, settings)",
        &[A],
        false,
        true,
    ),
    info(
        "whoami",
        "account",
        "You: name, ids, space, status and place",
        &[A],
        false,
        true,
    ),
    info(
        "settings_list",
        "settings",
        "Every setting the CLI may change, with its value and choices",
        &[A],
        false,
        true,
    ),
    info(
        "settings_get",
        "settings",
        "Values of the named settings",
        &[A],
        false,
        true,
    ),
    info(
        "settings_set",
        "settings",
        "Changes settings; all are checked before any is applied",
        &[A],
        false,
        false,
    ),
    info(
        "status_get",
        "status",
        "Your availability and status message",
        &[O],
        false,
        true,
    ),
    info(
        "status_set",
        "status",
        "Sets availability and/or the status message",
        &[O],
        false,
        false,
    ),
    info(
        "saved_statuses",
        "status",
        "The status menu's saved statuses",
        &[A],
        false,
        true,
    ),
    info(
        "saved_status_apply",
        "status",
        "Sets a saved status",
        &[O],
        false,
        false,
    ),
    info(
        "saved_status_add",
        "status",
        "Saves a status for later",
        &[A],
        false,
        false,
    ),
    info(
        "saved_status_remove",
        "status",
        "Removes a saved status",
        &[A],
        false,
        false,
    ),
    info(
        "spaces",
        "office",
        "The open space (switching spaces is not offered)",
        &[A],
        false,
        true,
    ),
    info("floors", "office", "The space's Floors", &[O], false, true),
    info(
        "rooms",
        "office",
        "Rooms with their Doors and people",
        &[O],
        false,
        true,
    ),
    info(
        "people",
        "office",
        "People online, where they are and their status",
        &[O],
        false,
        true,
    ),
    info(
        "person",
        "office",
        "One person, by id or name",
        &[O],
        false,
        true,
    ),
    info(
        "go_floor",
        "office",
        "Enters another Floor",
        &[O],
        false,
        false,
    ),
    info(
        "go_room",
        "office",
        "Walks into a room on your Floor",
        &[O],
        false,
        false,
    ),
    info(
        "move",
        "office",
        "Walks to x,y on your Floor",
        &[O],
        false,
        false,
    ),
    info("home", "office", "Goes to your Home", &[O], false, false),
    info(
        "go_person",
        "office",
        "Walks to a person",
        &[O],
        false,
        false,
    ),
    info("follow", "office", "Follows a person", &[O], false, false),
    info("unfollow", "office", "Stops following", &[O], false, false),
    info(
        "follow_request",
        "office",
        "Asks a person to follow you (they see a prompt)",
        &[O],
        true,
        false,
    ),
    info(
        "follower_remove",
        "office",
        "Stops a person following you",
        &[O],
        true,
        false,
    ),
    info(
        "door",
        "office",
        "Opens or closes a room's Door (default: yours)",
        &[O],
        false,
        false,
    ),
    info(
        "knock",
        "office",
        "Knocks on a closed room's Door (people inside see it)",
        &[O],
        true,
        false,
    ),
    info(
        "emote",
        "office",
        "Shows an emoji reaction over your avatar",
        &[O],
        false,
        false,
    ),
    info(
        "hand",
        "office",
        "Raises or lowers your hand",
        &[O],
        false,
        false,
    ),
    info(
        "nudge",
        "office",
        "Nudges a person (they get a notification)",
        &[O],
        true,
        false,
    ),
    info(
        "call_status",
        "calls",
        "The call: phase, microphone, camera, screen",
        &[A],
        false,
        true,
    ),
    info(
        "call_join",
        "calls",
        "Joins the Floor's call (colleagues see you in it)",
        &[O],
        true,
        false,
    ),
    info(
        "call_leave",
        "calls",
        "Leaves the Floor's call",
        &[O],
        false,
        false,
    ),
    info(
        "mic",
        "calls",
        "Microphone on (in the call, --yes, the system's consent) or off",
        &[B],
        true,
        false,
    ),
    info(
        "camera",
        "calls",
        "Camera on (in the call, --yes, the system's consent) or off",
        &[B],
        true,
        false,
    ),
    info(
        "devices",
        "calls",
        "Microphones and speakers",
        &[B],
        false,
        true,
    ),
    info(
        "device_set",
        "calls",
        "Chooses the microphone and/or speakers by name",
        &[B],
        false,
        false,
    ),
    info(
        "share_start",
        "calls",
        "Starts sharing a screen: you choose which in the system's or the window's picker",
        &[C, B],
        true,
        false,
    ),
    info(
        "share_stop",
        "calls",
        "Stops sharing your screen",
        &[C, B],
        false,
        false,
    ),
    info(
        "broadcast_mute",
        "calls",
        "Mutes or unmutes Broadcasts",
        &[O],
        false,
        false,
    ),
    info(
        "pip",
        "calls",
        "Opens (in the call) or closes the call's pop-out window",
        &[A],
        false,
        false,
    ),
    info(
        "gallery",
        "calls",
        "Shows or hides Gallery",
        &[O],
        false,
        false,
    ),
    info(
        "participants",
        "calls",
        "People in the call, their microphone, camera and screen",
        &[O],
        false,
        true,
    ),
    info(
        "participant_mute",
        "calls",
        "Mutes someone's microphone (members and up)",
        &[C],
        true,
        false,
    ),
    info(
        "chat_channels",
        "chat",
        "Conversations, with unread counts",
        &[O],
        false,
        true,
    ),
    info(
        "chat_history",
        "chat",
        "A conversation's (or thread's) messages",
        &[O],
        false,
        true,
    ),
    info(
        "chat_search",
        "chat",
        "Searches the messages kept on this computer",
        &[H],
        false,
        true,
    ),
    info(
        "chat_send",
        "chat",
        "Sends a message (to a conversation, a person, or as a reply)",
        &[H],
        true,
        false,
    ),
    info("chat_edit", "chat", "Edits your message", &[H], true, false),
    info(
        "chat_delete",
        "chat",
        "Deletes your message (cannot be undone)",
        &[H],
        true,
        false,
    ),
    info(
        "chat_react",
        "chat",
        "Adds or removes your reaction on a message",
        &[H],
        true,
        false,
    ),
    info(
        "chat_mark_read",
        "chat",
        "Marks a conversation read",
        &[H],
        false,
        false,
    ),
    info(
        "floor_chat_send",
        "chat",
        "Sends to Nearby Chat or Public Chat",
        &[O],
        true,
        false,
    ),
    info(
        "window_show",
        "window",
        "Shows the window",
        &[A],
        false,
        false,
    ),
    info(
        "window_hide",
        "window",
        "Hides the window to the tray",
        &[A],
        false,
        false,
    ),
    info(
        "settings_open",
        "window",
        "Opens Settings in the window",
        &[O],
        false,
        false,
    ),
    info(
        "center_on_me",
        "window",
        "Centers the map on you",
        &[O],
        false,
        false,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It happened, or already was so.
    Done,
    /// Asked for and under way, not yet confirmed: sent to the office server (a walk, a Floor
    /// change) or to the call (microphone, camera), whose result is not awaited.
    Accepted,
    /// Waiting for the user in the app or the system: a consent prompt, a screen picker.
    NeedsUser,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No Better Kumo Desktop runs for this data folder.
    NotRunning,
    /// Something answered on the port but not as Better Kumo Desktop (or an older one).
    NoAnswer,
    /// No answer in time: the outcome is unknown and nothing is retried.
    Timeout,
    BadRequest,
    UnknownAction,
    UnknownKey,
    InvalidValue,
    NotFound,
    Ambiguous,
    /// Not possible now (signed out, no call, no chat, not in this build); see the message.
    Unavailable,
    /// Repeat with `--yes`.
    NeedsConfirmation,
    /// Your role does not allow it.
    NotAllowed,
    Failed,
    SaveFailed,
}

impl ErrorCode {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::BadRequest | Self::UnknownAction | Self::UnknownKey | Self::InvalidValue => 2,
            Self::NotRunning | Self::NoAnswer => 3,
            Self::NeedsConfirmation => 4,
            Self::Timeout => 6,
            Self::NotFound
            | Self::Ambiguous
            | Self::Unavailable
            | Self::NotAllowed
            | Self::Failed
            | Self::SaveFailed => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub status: Outcome,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

impl Reply {
    pub fn done(result: Value) -> Self {
        Self {
            ok: true,
            status: Outcome::Done,
            result,
            error: None,
        }
    }

    pub fn accepted(result: Value) -> Self {
        Self {
            status: Outcome::Accepted,
            ..Self::done(result)
        }
    }

    pub fn needs_user(result: Value) -> Self {
        Self {
            status: Outcome::NeedsUser,
            ..Self::done(result)
        }
    }

    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::error_with(code, message, Value::Null)
    }

    pub fn error_with(code: ErrorCode, message: impl Into<String>, details: Value) -> Self {
        Self {
            ok: false,
            status: Outcome::Failed,
            result: Value::Null,
            error: Some(ErrorBody {
                code,
                message: message.into(),
                details,
            }),
        }
    }

    /// 0 when it worked; 5 when the user still has to act; else the error's code.
    pub fn exit_code(&self) -> i32 {
        match (&self.error, self.status) {
            (Some(e), _) => e.code.exit_code(),
            (None, Outcome::NeedsUser) => 5,
            (None, Outcome::Failed) => 1,
            (None, _) => 0,
        }
    }
}

/// Why the app could not be asked.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientError {
    NotRunning(PathBuf),
    NoAnswer(String),
    Timeout,
    TooLong,
}

impl ClientError {
    pub fn reply(&self) -> Reply {
        match self {
            Self::NotRunning(dir) => Reply::error_with(
                ErrorCode::NotRunning,
                format!(
                    "Better Kumo Desktop is not running for {}. Open it and try again; the CLI \
                     never starts it or reads its files instead.",
                    dir.display()
                ),
                serde_json::json!({ "data_dir": dir }),
            ),
            Self::NoAnswer(why) => Reply::error(
                ErrorCode::NoAnswer,
                format!(
                    "Better Kumo Desktop did not answer ({why}). An older version without the \
                     control interface, or another program on its port."
                ),
            ),
            Self::TooLong => Reply::error(
                ErrorCode::BadRequest,
                format!("the request is longer than {MAX_REQUEST} bytes"),
            ),
            Self::Timeout => Reply::error(
                ErrorCode::Timeout,
                "Better Kumo Desktop did not answer in time; whether it acted is unknown and \
                 nothing was retried. Check with a read command.",
            ),
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reply = self.reply();
        f.write_str(&reply.error.map(|e| e.message).unwrap_or_default())
    }
}

fn open(dir: &Path, request: &Request) -> Result<TcpStream, ClientError> {
    let not_running = || ClientError::NotRunning(dir.to_path_buf());
    let text = std::fs::read_to_string(dir.join(INSTANCE_FILE)).map_err(|_| not_running())?;
    let (port, secret) = parse_instance(&text).ok_or_else(not_running)?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    // A stale file of a quit app: nothing listens there.
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| not_running())?;
    let body = serde_json::to_string(request).map_err(|e| ClientError::NoAnswer(e.to_string()))?;
    if body.len() as u64 > MAX_REQUEST {
        return Err(ClientError::TooLong);
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    write!(stream, "{CONTROL_HELLO}\n{secret}\n{body}\n")
        .and_then(|_| stream.flush())
        .map_err(|e| ClientError::NoAnswer(e.to_string()))?;
    Ok(stream)
}

fn read_line(reader: &mut impl BufRead) -> Result<Option<String>, ClientError> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(line)),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(ClientError::Timeout)
        }
        Err(e) => Err(ClientError::NoAnswer(e.to_string())),
    }
}

/// Asks the running app once.
pub fn request(dir: &Path, request: &Request) -> Result<Reply, ClientError> {
    let stream = open(dir, request)?;
    // The app's own deadline plus the way there and back.
    let _ = stream.set_read_timeout(Some(REPLY_TIMEOUT + Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.take(MAX_REPLY));
    let line = read_line(&mut reader)?
        .ok_or_else(|| ClientError::NoAnswer("the connection closed without an answer".into()))?;
    serde_json::from_str(&line)
        .map_err(|e| ClientError::NoAnswer(format!("unreadable answer: {e}")))
}

/// How a `watch` stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEnd {
    /// `on_event` asked to stop.
    Stopped,
    /// The deadline passed.
    Deadline,
    /// The app hung up (it quit).
    Closed,
}

/// Streams `watch` events to `on_event` until it returns false, `deadline` passes, the app hangs
/// up or the connection fails. The reply is the app's answer to the request itself.
pub fn watch(
    dir: &Path,
    request: &Request,
    deadline: Option<std::time::Instant>,
    mut on_event: impl FnMut(Value) -> bool,
) -> Result<(Reply, WatchEnd), ClientError> {
    let stream = open(dir, request)?;
    // A beat is due every HEARTBEAT, after a pause of at most WATCH_MAX_MS and a snapshot
    // that may wait SNAPSHOT_TIMEOUT.
    let quiet =
        HEARTBEAT + Duration::from_millis(WATCH_MAX_MS) + SNAPSHOT_TIMEOUT + Duration::from_secs(5);
    let _ = stream.set_read_timeout(Some(REPLY_TIMEOUT + Duration::from_secs(5)));
    let mut reader = BufReader::new(stream);
    let first = read_line(&mut reader)?
        .ok_or_else(|| ClientError::NoAnswer("the connection closed without an answer".into()))?;
    let reply: Reply = serde_json::from_str(&first)
        .map_err(|e| ClientError::NoAnswer(format!("unreadable answer: {e}")))?;
    if !reply.ok {
        return Ok((reply, WatchEnd::Closed));
    }
    loop {
        let wait = match deadline {
            Some(d) => match d.checked_duration_since(std::time::Instant::now()) {
                Some(left) if !left.is_zero() => left.min(quiet),
                _ => return Ok((reply, WatchEnd::Deadline)),
            },
            None => quiet,
        };
        // Socket timers may fire a little early: a wait that was the time left still ends there.
        let until_deadline = wait < quiet;
        let _ = reader.get_ref().set_read_timeout(Some(wait));
        match read_line(&mut reader) {
            Ok(Some(line)) => {
                let Ok(event) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                // Heartbeats only prove the app is still there.
                if event["event"] == "heartbeat" {
                    continue;
                }
                if !on_event(event) {
                    return Ok((reply, WatchEnd::Stopped));
                }
            }
            Ok(None) => return Ok((reply, WatchEnd::Closed)),
            Err(ClientError::Timeout) if until_deadline => {
                return Ok((reply, WatchEnd::Deadline));
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_are_flat_json_with_a_stable_action_id() {
        let r = Request {
            action: Action::SettingsSet {
                values: vec![KeyValue {
                    key: "own_camera".into(),
                    value: "high".into(),
                }],
            },
            confirm: false,
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            json!({"action": "settings_set", "values": [{"key": "own_camera", "value": "high"}], "confirm": false})
        );
        assert_eq!(serde_json::from_value::<Request>(v).unwrap(), r);
        let bare: Request = serde_json::from_str(r#"{"action":"whoami"}"#).unwrap();
        assert_eq!(bare.action, Action::Whoami);
        assert!(!bare.confirm);
        assert_eq!(Action::Mic { on: true }.id(), "mic");
    }

    #[test]
    fn unknown_actions_and_fields_are_refused() {
        assert!(serde_json::from_str::<Request>(r#"{"action":"format_disk"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"action":"mic"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"action":"mic","on":"yes"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"action":"whoami","foo":1}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"action":"call_join","target":"x"}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"action":"mic","on":true,"x":1}"#).is_err());
        // Optional fields may be left out or given.
        assert!(serde_json::from_str::<Request>(r#"{"action":"watch"}"#).is_ok());
        assert!(
            serde_json::from_str::<Request>(r#"{"action":"watch","events":[],"interval_ms":500}"#)
                .is_ok()
        );
    }

    #[test]
    fn every_action_is_described_once() {
        let mut ids: Vec<_> = ACTIONS.iter().map(|a| a.id).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "duplicate ids");
        let samples = [
            Action::Capabilities,
            Action::Snapshot,
            Action::Watch {
                events: vec![],
                interval_ms: None,
            },
            Action::Whoami,
            Action::SettingsList,
            Action::SettingsGet { keys: vec![] },
            Action::SettingsSet { values: vec![] },
            Action::StatusGet,
            Action::StatusSet {
                availability: None,
                note: None,
            },
            Action::SavedStatuses,
            Action::SavedStatusApply { index: 0 },
            Action::SavedStatusAdd {
                text: String::new(),
                availability: None,
            },
            Action::SavedStatusRemove { index: 0 },
            Action::Spaces,
            Action::Floors,
            Action::Rooms { floor: None },
            Action::People {
                floor: None,
                room: None,
                query: None,
            },
            Action::Person {
                target: String::new(),
            },
            Action::GoFloor {
                floor: String::new(),
            },
            Action::GoRoom {
                room: String::new(),
            },
            Action::Move { x: 0.0, y: 0.0 },
            Action::Home,
            Action::GoPerson {
                target: String::new(),
            },
            Action::Follow {
                target: String::new(),
            },
            Action::Unfollow,
            Action::FollowRequest {
                target: String::new(),
            },
            Action::FollowerRemove {
                target: String::new(),
            },
            Action::Door {
                room: None,
                open: true,
            },
            Action::Knock {
                room: String::new(),
            },
            Action::Emote {
                emoji: String::new(),
            },
            Action::Hand { up: true },
            Action::Nudge {
                target: String::new(),
            },
            Action::CallStatus,
            Action::CallJoin,
            Action::CallLeave,
            Action::Mic { on: true },
            Action::Camera { on: true },
            Action::Devices,
            Action::DeviceSet {
                mic: None,
                speaker: None,
            },
            Action::ShareStart,
            Action::ShareStop,
            Action::BroadcastMute { muted: true },
            Action::Pip { on: true },
            Action::Gallery { on: true },
            Action::Participants,
            Action::ParticipantMute {
                target: String::new(),
            },
            Action::ChatChannels {
                unread: false,
                query: None,
            },
            Action::ChatHistory {
                channel: String::new(),
                limit: None,
                thread: None,
            },
            Action::ChatSearch {
                query: String::new(),
                channel: None,
                limit: None,
            },
            Action::ChatSend {
                channel: None,
                user: None,
                text: String::new(),
                parent: None,
            },
            Action::ChatEdit {
                channel: String::new(),
                message: 0,
                text: String::new(),
            },
            Action::ChatDelete {
                channel: String::new(),
                message: 0,
            },
            Action::ChatReact {
                channel: String::new(),
                message: 0,
                emoji: String::new(),
                on: true,
            },
            Action::ChatMarkRead {
                channel: String::new(),
            },
            Action::FloorChatSend {
                public: false,
                text: String::new(),
            },
            Action::WindowShow,
            Action::WindowHide,
            Action::SettingsOpen,
            Action::CenterOnMe,
        ];
        assert_eq!(samples.len(), ACTIONS.len());
        for a in samples {
            assert!(a.info().is_some(), "{} is not in ACTIONS", a.id());
        }
    }

    #[test]
    fn exit_codes_tell_kinds_of_failure_apart() {
        assert_eq!(Reply::done(Value::Null).exit_code(), 0);
        assert_eq!(Reply::accepted(Value::Null).exit_code(), 0);
        assert_eq!(Reply::needs_user(Value::Null).exit_code(), 5);
        assert_eq!(Reply::error(ErrorCode::InvalidValue, "").exit_code(), 2);
        assert_eq!(
            Reply::error(ErrorCode::NeedsConfirmation, "").exit_code(),
            4
        );
        assert_eq!(ClientError::NotRunning("/x".into()).reply().exit_code(), 3);
        assert_eq!(ClientError::Timeout.reply().exit_code(), 6);
    }

    #[test]
    fn a_missing_or_stale_instance_file_means_not_running() {
        let dir = std::env::temp_dir().join(format!("kumo-control-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let req = Request {
            action: Action::Whoami,
            confirm: false,
        };
        assert_eq!(
            request(&dir, &req),
            Err(ClientError::NotRunning(dir.clone()))
        );
        // A port nothing listens on (bound, then dropped).
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(dir.join(INSTANCE_FILE), format!("{port}\nsecret\n")).unwrap();
        assert_eq!(
            request(&dir, &req),
            Err(ClientError::NotRunning(dir.clone()))
        );
        std::fs::write(dir.join(INSTANCE_FILE), "garbage").unwrap();
        assert_eq!(
            request(&dir, &req),
            Err(ClientError::NotRunning(dir.clone()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_listener_that_hangs_up_is_no_answer() {
        let dir = std::env::temp_dir().join(format!("kumo-control-hup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(dir.join(INSTANCE_FILE), format!("{port}\nsecret\n")).unwrap();
        let t = std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            drop(s);
        });
        let req = Request {
            action: Action::Whoami,
            confirm: false,
        };
        assert!(matches!(request(&dir, &req), Err(ClientError::NoAnswer(_))));
        t.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
