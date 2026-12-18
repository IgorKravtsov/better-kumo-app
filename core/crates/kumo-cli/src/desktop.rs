//! `kumo-cli desktop …`: drives the running Better Kumo Desktop through its local control
//! interface (`kumo_core::desktop::control`). Unlike the other commands, which open a session
//! of their own (a second you in the office), these act in the app's own session and window.
//! Nothing here reads or writes the app's files beyond its `instance` port file, starts it, or
//! retries an action whose answer was lost.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand, ValueEnum};
use kumo_core::desktop::control::{self, Action, KeyValue, Reply, Request};
use serde_json::Value;

const AFTER_HELP: &str = "\
Exit codes: 0 done or accepted; 1 refused or failed; 2 bad usage, unknown key or invalid value;
3 Better Kumo Desktop is not running (it is never started for you); 4 needs --yes;
5 waiting for you in the app or the system (a consent prompt, the screen picker);
6 no answer in time (the outcome is unknown and nothing was retried).

Main settings: own_camera=low|medium|high  screen_quality=full|1080p|720p
camera_background=off|blur|picture  open_nearby_screens=on|off  watch_broadcasts=on|off
`kumo-cli desktop settings list` shows them all with their values.";

#[derive(Args)]
#[command(after_help = AFTER_HELP)]
pub struct Desktop {
    /// The app's data folder (default: KUMO_DATA_DIR, else the platform's Kumo folder).
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Print the app's answer as JSON (one object; `watch`: one per line).
    #[arg(long, global = true)]
    json: bool,
    /// Confirm an action that reaches other people or cannot be undone.
    #[arg(long, short = 'y', global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnOff {
    On,
    Off,
}

impl OnOff {
    fn on(self) -> bool {
        matches!(self, OnOff::On)
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// What can be done now, and why not.
    Capabilities,
    /// The app's whole state at once (you, office, call, chat, settings).
    Snapshot,
    /// You: name, ids, space, status and place.
    Whoami,
    /// The open space.
    Spaces,
    /// Prints changes as JSON lines until stopped (Ctrl-C, --count or --duration).
    Watch {
        /// Kinds: presence, me, call, chat, settings, app (comma-separated; default all).
        #[arg(long, value_delimiter = ',')]
        events: Vec<String>,
        /// How often the app compares snapshots (500–10000).
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        /// Stop after this many events.
        #[arg(long)]
        count: Option<usize>,
        /// Stop after this many seconds.
        #[arg(long)]
        duration: Option<u64>,
    },
    /// Settings: list, get, set.
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// Your status and saved statuses.
    #[command(subcommand)]
    Status(StatusCmd),
    /// Floors, rooms, people and moving around.
    #[command(subcommand)]
    Office(OfficeCmd),
    /// The Floor's call: microphone, camera, devices, screens.
    #[command(subcommand)]
    Call(CallCmd),
    /// Conversations: read, search, send, edit, react.
    #[command(subcommand)]
    Chat(ChatCmd),
    /// The app's window.
    #[command(subcommand)]
    Window(WindowCmd),
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// Every setting the CLI may change, with its value and allowed values.
    List,
    /// The values of the named settings.
    Get {
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Changes settings: all are checked first, then applied together, then saved.
    Set {
        /// key=value pairs (or a single `key value`).
        #[arg(required = true)]
        pairs: Vec<String>,
    },
}

#[derive(Subcommand)]
enum StatusCmd {
    Get,
    /// Sets availability (available, away, focusing) and/or the status message; an availability
    /// alone brings back that status's own message.
    Set {
        availability: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// The saved statuses, by index.
    Saved,
    Apply {
        index: usize,
    },
    Save {
        text: String,
        #[arg(long)]
        availability: Option<String>,
    },
    Remove {
        index: usize,
    },
}

#[derive(Subcommand)]
enum OfficeCmd {
    Floors,
    Rooms {
        #[arg(long)]
        floor: Option<String>,
    },
    People {
        #[arg(long)]
        floor: Option<String>,
        #[arg(long)]
        room: Option<String>,
        #[arg(long)]
        query: Option<String>,
    },
    /// One person by id, session key or name.
    Person {
        target: String,
    },
    GoFloor {
        floor: String,
    },
    GoRoom {
        room: String,
    },
    /// Walks to x,y on your Floor.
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
    /// Asks someone to follow you (--yes).
    FollowRequest {
        target: String,
    },
    /// Stops someone following you (--yes).
    FollowerRemove {
        target: String,
    },
    /// Opens or closes a Door (default: the room you are in).
    Door {
        state: DoorState,
        #[arg(long)]
        room: Option<String>,
    },
    /// Knocks on a closed room (--yes).
    Knock {
        room: String,
    },
    Emote {
        emoji: String,
    },
    Hand {
        state: HandState,
    },
    /// Nudges someone (--yes).
    Nudge {
        target: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum DoorState {
    Open,
    Close,
}

#[derive(Clone, Copy, ValueEnum)]
enum HandState {
    Up,
    Down,
}

#[derive(Subcommand)]
enum CallCmd {
    Status,
    /// Joins the Floor's call (--yes: colleagues see you in it).
    Join,
    Leave,
    /// Microphone on (--yes) or off.
    Mic {
        state: OnOff,
    },
    /// Camera on (--yes) or off.
    Camera {
        state: OnOff,
    },
    Devices,
    /// Chooses the microphone and/or speakers by name.
    DeviceSet {
        #[arg(long)]
        mic: Option<String>,
        #[arg(long)]
        speaker: Option<String>,
    },
    /// Screen sharing: start (--yes; you choose the screen in macOS's picker or the window's
    /// list) or stop.
    Share {
        state: ShareState,
    },
    Broadcasts {
        state: MuteState,
    },
    Pip {
        state: OnOff,
    },
    Gallery {
        state: OnOff,
    },
    Participants,
    /// Mutes someone's microphone (--yes; members and up).
    Mute {
        target: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ShareState {
    Start,
    Stop,
}

#[derive(Clone, Copy, ValueEnum)]
enum MuteState {
    Mute,
    Unmute,
}

#[derive(Subcommand)]
enum ChatCmd {
    Channels {
        #[arg(long)]
        unread: bool,
        #[arg(long)]
        query: Option<String>,
    },
    /// A conversation's (or thread's) latest messages.
    History {
        channel: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        thread: Option<i64>,
    },
    /// Searches the messages kept on this computer.
    Search {
        query: String,
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Sends a message (--yes) to --channel or --user, or replies with --reply-to.
    Send {
        text: String,
        #[arg(long, conflicts_with = "user")]
        channel: Option<String>,
        #[arg(long)]
        user: Option<String>,
        #[arg(long)]
        reply_to: Option<i64>,
    },
    /// Edits your message (--yes).
    Edit {
        channel: String,
        message: i64,
        text: String,
    },
    /// Deletes your message (--yes; cannot be undone).
    Delete {
        channel: String,
        message: i64,
    },
    /// Adds (on) or removes (off) your reaction (--yes).
    React {
        channel: String,
        message: i64,
        emoji: String,
        state: OnOff,
    },
    MarkRead {
        channel: String,
    },
    /// Sends to Nearby or Public Chat (--yes).
    FloorSend {
        to: FloorChat,
        text: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum FloorChat {
    Nearby,
    Public,
}

#[derive(Subcommand)]
enum WindowCmd {
    Show,
    /// Hides the window to the tray (refused when that would quit the app).
    Hide,
    /// Opens Settings.
    Settings,
    /// Centers the map on you.
    Center,
}

fn pairs(raw: &[String]) -> Result<Vec<KeyValue>, String> {
    if raw.len() == 2 && !raw[0].contains('=') && !raw[1].contains('=') {
        return Ok(vec![KeyValue {
            key: raw[0].clone(),
            value: raw[1].clone(),
        }]);
    }
    raw.iter()
        .map(|p| match p.split_once('=') {
            Some((k, v)) if !k.trim().is_empty() => Ok(KeyValue {
                key: k.trim().to_string(),
                value: v.trim().to_string(),
            }),
            _ => Err(format!("\"{p}\" is not key=value")),
        })
        .collect()
}

fn action(cmd: Cmd) -> Result<Action, String> {
    Ok(match cmd {
        Cmd::Capabilities => Action::Capabilities,
        Cmd::Snapshot => Action::Snapshot,
        Cmd::Whoami => Action::Whoami,
        Cmd::Spaces => Action::Spaces,
        Cmd::Watch {
            events,
            interval_ms,
            ..
        } => Action::Watch {
            events,
            interval_ms: Some(interval_ms),
        },
        Cmd::Settings(c) => match c {
            SettingsCmd::List => Action::SettingsList,
            SettingsCmd::Get { keys } => Action::SettingsGet { keys },
            SettingsCmd::Set { pairs: p } => Action::SettingsSet { values: pairs(&p)? },
        },
        Cmd::Status(c) => match c {
            StatusCmd::Get => Action::StatusGet,
            StatusCmd::Set { availability, note } => Action::StatusSet { availability, note },
            StatusCmd::Saved => Action::SavedStatuses,
            StatusCmd::Apply { index } => Action::SavedStatusApply { index },
            StatusCmd::Save { text, availability } => Action::SavedStatusAdd { text, availability },
            StatusCmd::Remove { index } => Action::SavedStatusRemove { index },
        },
        Cmd::Office(c) => match c {
            OfficeCmd::Floors => Action::Floors,
            OfficeCmd::Rooms { floor } => Action::Rooms { floor },
            OfficeCmd::People { floor, room, query } => Action::People { floor, room, query },
            OfficeCmd::Person { target } => Action::Person { target },
            OfficeCmd::GoFloor { floor } => Action::GoFloor { floor },
            OfficeCmd::GoRoom { room } => Action::GoRoom { room },
            OfficeCmd::Move { x, y } => Action::Move { x, y },
            OfficeCmd::Home => Action::Home,
            OfficeCmd::GoPerson { target } => Action::GoPerson { target },
            OfficeCmd::Follow { target } => Action::Follow { target },
            OfficeCmd::Unfollow => Action::Unfollow,
            OfficeCmd::FollowRequest { target } => Action::FollowRequest { target },
            OfficeCmd::FollowerRemove { target } => Action::FollowerRemove { target },
            OfficeCmd::Door { state, room } => Action::Door {
                room,
                open: matches!(state, DoorState::Open),
            },
            OfficeCmd::Knock { room } => Action::Knock { room },
            OfficeCmd::Emote { emoji } => Action::Emote { emoji },
            OfficeCmd::Hand { state } => Action::Hand {
                up: matches!(state, HandState::Up),
            },
            OfficeCmd::Nudge { target } => Action::Nudge { target },
        },
        Cmd::Call(c) => match c {
            CallCmd::Status => Action::CallStatus,
            CallCmd::Join => Action::CallJoin,
            CallCmd::Leave => Action::CallLeave,
            CallCmd::Mic { state } => Action::Mic { on: state.on() },
            CallCmd::Camera { state } => Action::Camera { on: state.on() },
            CallCmd::Devices => Action::Devices,
            CallCmd::DeviceSet { mic, speaker } => Action::DeviceSet { mic, speaker },
            CallCmd::Share {
                state: ShareState::Start,
            } => Action::ShareStart,
            CallCmd::Share {
                state: ShareState::Stop,
            } => Action::ShareStop,
            CallCmd::Broadcasts { state } => Action::BroadcastMute {
                muted: matches!(state, MuteState::Mute),
            },
            CallCmd::Pip { state } => Action::Pip { on: state.on() },
            CallCmd::Gallery { state } => Action::Gallery { on: state.on() },
            CallCmd::Participants => Action::Participants,
            CallCmd::Mute { target } => Action::ParticipantMute { target },
        },
        Cmd::Chat(c) => match c {
            ChatCmd::Channels { unread, query } => Action::ChatChannels { unread, query },
            ChatCmd::History {
                channel,
                limit,
                thread,
            } => Action::ChatHistory {
                channel,
                limit,
                thread,
            },
            ChatCmd::Search {
                query,
                channel,
                limit,
            } => Action::ChatSearch {
                query,
                channel,
                limit,
            },
            ChatCmd::Send {
                text,
                channel,
                user,
                reply_to,
            } => {
                if channel.is_none() == user.is_none() {
                    return Err("give exactly one of --channel or --user".into());
                }
                if reply_to.is_some() && channel.is_none() {
                    return Err("--reply-to needs --channel".into());
                }
                Action::ChatSend {
                    channel,
                    user,
                    text,
                    parent: reply_to,
                }
            }
            ChatCmd::Edit {
                channel,
                message,
                text,
            } => Action::ChatEdit {
                channel,
                message,
                text,
            },
            ChatCmd::Delete { channel, message } => Action::ChatDelete { channel, message },
            ChatCmd::React {
                channel,
                message,
                emoji,
                state,
            } => Action::ChatReact {
                channel,
                message,
                emoji,
                on: state.on(),
            },
            ChatCmd::MarkRead { channel } => Action::ChatMarkRead { channel },
            ChatCmd::FloorSend { to, text } => Action::FloorChatSend {
                public: matches!(to, FloorChat::Public),
                text,
            },
        },
        Cmd::Window(c) => match c {
            WindowCmd::Show => Action::WindowShow,
            WindowCmd::Hide => Action::WindowHide,
            WindowCmd::Settings => Action::SettingsOpen,
            WindowCmd::Center => Action::CenterOnMe,
        },
    })
}

fn show_value(v: &Value) -> String {
    match v {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    }
}

/// The answer for people: settings as lines, everything else as indented JSON.
fn print_human(action_id: &str, reply: &Reply) {
    if let Some(e) = &reply.error {
        eprintln!(
            "error ({}): {}",
            serde_json::to_value(e.code)
                .unwrap_or_default()
                .as_str()
                .unwrap_or("?"),
            e.message
        );
        if let Some(errors) = e.details["errors"].as_array().filter(|a| a.len() > 1) {
            for x in errors {
                eprintln!("  - {}", x["message"].as_str().unwrap_or_default());
            }
        }
        if let Some(allowed) = e.details["errors"][0]["allowed"]
            .as_array()
            .filter(|_| e.details["errors"].as_array().is_some_and(|a| a.len() == 1))
        {
            eprintln!(
                "  allowed: {}",
                allowed
                    .iter()
                    .map(show_value)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if let Some(c) = e.details["candidates"].as_array() {
            eprintln!("  candidates:");
            for x in c {
                eprintln!("    {x}");
            }
        }
        return;
    }
    let r = &reply.result;
    match action_id {
        "settings_list" | "settings_get" => {
            for s in r["settings"].as_array().into_iter().flatten() {
                if action_id == "settings_get" {
                    println!(
                        "{}={}",
                        s["key"].as_str().unwrap_or_default(),
                        show_value(&s["value"])
                    );
                } else {
                    let values: Vec<String> = s["values"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(show_value)
                        .collect();
                    println!(
                        "{:<24} {:<10} [{}]  {}",
                        s["key"].as_str().unwrap_or_default(),
                        show_value(&s["value"]),
                        values.join("|"),
                        s["summary"].as_str().unwrap_or_default()
                    );
                }
            }
        }
        "settings_set" => {
            for s in r["settings"].as_array().into_iter().flatten() {
                let key = s["key"].as_str().unwrap_or_default();
                if s["changed"] == true {
                    println!(
                        "{key}={} (was {})",
                        show_value(&s["value"]),
                        show_value(&s["previous"])
                    );
                } else {
                    println!("{key}={} (unchanged)", show_value(&s["value"]));
                }
            }
            if r["saved"] == true {
                println!("saved");
            }
        }
        _ => {
            let status = serde_json::to_value(reply.status).unwrap_or_default();
            if status != "done" {
                println!("{}", status.as_str().unwrap_or_default());
            }
            if !r.is_null() {
                println!("{}", serde_json::to_string_pretty(r).unwrap_or_default());
            }
        }
    }
}

/// Runs `kumo-cli desktop …` and returns the exit code.
pub fn run(args: Desktop) -> i32 {
    let dir = args.data_dir.clone().unwrap_or_else(control::data_dir);
    let (count, duration) = match &args.command {
        Cmd::Watch {
            count, duration, ..
        } => (*count, *duration),
        _ => (None, None),
    };
    let action = match action(args.command) {
        Ok(a) => a,
        Err(e) => {
            let reply = Reply::error(control::ErrorCode::BadRequest, e);
            emit(args.json, "", &reply);
            return reply.exit_code();
        }
    };
    let id = action.id();
    let request = Request {
        action,
        confirm: args.yes,
    };
    if id == "watch" {
        let mut seen = 0usize;
        let deadline = duration.and_then(|d| Instant::now().checked_add(Duration::from_secs(d)));
        let mut out = std::io::stdout().lock();
        let mut closed_pipe = false;
        let mut closed_why = None;
        let result = control::watch(&dir, &request, deadline, |event| {
            if event["event"] == "closed" {
                closed_why = event["reason"].as_str().map(String::from);
            }
            // A closed pipe (`watch | head -1`) ends the watch quietly.
            if writeln!(out, "{event}").and_then(|_| out.flush()).is_err() {
                closed_pipe = true;
                return false;
            }
            seen += 1;
            count.is_none_or(|c| seen < c)
        });
        return match result {
            Ok((reply, _)) if !reply.ok => {
                emit(args.json, &id, &reply);
                reply.exit_code()
            }
            // The app quit before the count or the duration was reached.
            Ok((_, control::WatchEnd::Closed)) if !closed_pipe => {
                let reply = Reply::error(
                    control::ErrorCode::NoAnswer,
                    match closed_why {
                        Some(why) => format!("Better Kumo Desktop ended the watch: {why}"),
                        None => "Better Kumo Desktop closed the watch (it quit)".into(),
                    },
                );
                emit(args.json, &id, &reply);
                reply.exit_code()
            }
            Ok(_) => 0,
            Err(e) => {
                let reply = e.reply();
                emit(args.json, &id, &reply);
                reply.exit_code()
            }
        };
    }
    let reply = control::request(&dir, &request).unwrap_or_else(|e| e.reply());
    emit(args.json, &id, &reply);
    reply.exit_code()
}

fn emit(json: bool, id: &str, reply: &Reply) {
    if json {
        // A watch is a JSON-lines stream: its last word is one line too. A closed pipe
        // (`| head -1`) is not an error worth a panic.
        let text = if id == "watch" {
            serde_json::to_string(reply)
        } else {
            serde_json::to_string_pretty(reply)
        };
        let _ = writeln!(std::io::stdout(), "{}", text.unwrap_or_default());
    } else {
        print_human(id, reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(subcommand)]
        c: Top,
    }

    #[derive(Subcommand)]
    enum Top {
        Desktop(Desktop),
    }

    fn parse(args: &[&str]) -> Result<(Action, bool), String> {
        let t = T::try_parse_from(std::iter::once("kumo-cli").chain(args.iter().copied()))
            .map_err(|e| e.to_string())?;
        let Top::Desktop(d) = t.c;
        Ok((action(d.command)?, d.yes))
    }

    #[test]
    fn settings_set_takes_pairs_or_one_key_and_value() {
        let (a, _) = parse(&[
            "desktop",
            "settings",
            "set",
            "own_camera=high",
            "screen_quality=1080p",
        ])
        .unwrap();
        assert_eq!(
            a,
            Action::SettingsSet {
                values: vec![
                    KeyValue {
                        key: "own_camera".into(),
                        value: "high".into()
                    },
                    KeyValue {
                        key: "screen_quality".into(),
                        value: "1080p".into()
                    },
                ]
            }
        );
        let (a, _) = parse(&["desktop", "settings", "set", "watch_broadcasts", "off"]).unwrap();
        assert_eq!(
            a,
            Action::SettingsSet {
                values: vec![KeyValue {
                    key: "watch_broadcasts".into(),
                    value: "off".into()
                }]
            }
        );
        assert!(parse(&["desktop", "settings", "set", "a=1", "nonsense"]).is_err());
        assert!(parse(&["desktop", "settings", "set"]).is_err());
    }

    #[test]
    fn switches_are_explicit_and_yes_is_global() {
        let (a, yes) = parse(&["desktop", "call", "camera", "on", "--yes"]).unwrap();
        assert_eq!(a, Action::Camera { on: true });
        assert!(yes);
        assert!(parse(&["desktop", "call", "camera", "toggle"]).is_err());
        assert!(parse(&["desktop", "call", "mic"]).is_err());
        let (a, yes) = parse(&["desktop", "-y", "office", "nudge", "Amy"]).unwrap();
        assert_eq!(
            a,
            Action::Nudge {
                target: "Amy".into()
            }
        );
        assert!(yes);
        let (a, _) = parse(&["desktop", "office", "door", "close"]).unwrap();
        assert_eq!(
            a,
            Action::Door {
                room: None,
                open: false
            }
        );
    }

    #[test]
    fn a_message_needs_exactly_one_target() {
        assert!(parse(&["desktop", "chat", "send", "hi"]).is_err());
        assert!(
            parse(&[
                "desktop",
                "chat",
                "send",
                "hi",
                "--channel",
                "a",
                "--user",
                "b"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "desktop",
                "chat",
                "send",
                "hi",
                "--user",
                "b",
                "--reply-to",
                "4"
            ])
            .is_err()
        );
        let (a, _) = parse(&[
            "desktop",
            "chat",
            "send",
            "hi",
            "--channel",
            "General",
            "--reply-to",
            "4",
        ])
        .unwrap();
        assert_eq!(
            a,
            Action::ChatSend {
                channel: Some("General".into()),
                user: None,
                text: "hi".into(),
                parent: Some(4)
            }
        );
    }

    #[test]
    fn a_closed_app_is_exit_code_3_without_starting_it() {
        let dir = std::env::temp_dir().join(format!("kumo-cli-closed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = T::try_parse_from([
            "kumo-cli",
            "desktop",
            "--json",
            "--data-dir",
            dir.to_str().unwrap(),
            "settings",
            "get",
            "own_camera",
        ])
        .unwrap();
        let Top::Desktop(d) = t.c;
        assert_eq!(run(d), 3);
        assert!(!dir.exists(), "the CLI must not create the app's folder");
    }
}
