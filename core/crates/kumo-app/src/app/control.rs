//! `kumo-cli desktop …` in the running app: each typed [`Action`] is checked against what the
//! window allows now and done with the window's own logic — the `Message` handlers its buttons
//! send (Settings' switches, Go to, Follow, the call bar), the functions those handlers share
//! (a saved status, Nearby and Public Chat) or the chat engine calls the window makes. Nothing
//! here clicks, writes `settings.json` by hand or runs anything.
//!
//! Each answer says what happened: `done` (it is so now, perhaps already was), `accepted` (asked
//! for and under way: sent to the office server or the call, whose result is not awaited) or
//! `needs_user` (the system or the window asks the user: a consent prompt, the screen picker).
//! Actions that reach other people or cannot be undone are refused without `confirm` (`--yes`),
//! after their target was checked; with `confirm` a target must be an id or a whole name.

use iced::Task;
use kumo_core::call::CallPhase;
use kumo_core::chat::model::MessageRow;
use kumo_core::chat::{ChannelRow, OutgoingMessage, ReactionRequest};
use kumo_core::desktop::control::{ACTIONS, Action, ErrorCode, Needs, Reply};
use kumo_core::space::{Person, SpaceState};
use kumo_core::ws::Availability;
use serde_json::{Value, json};

use super::{App, Main, Message, Screen, SettingKey};
use crate::control::{self as rules, Change, Found};
use crate::desktop::ControlCall;
use crate::settings::CameraBackground;
use crate::ui::map::MapEvent;

/// The most messages one history or search returns.
const MAX_MESSAGES: u32 = 200;
/// The longest message the CLI sends.
const MAX_TEXT: usize = 10_000;
/// The longest status message.
const MAX_STATUS: usize = 500;

/// What an action came to: answered now (with work for the runtime), or answered later by the
/// task, which owns the call.
enum Act {
    Now(Reply, Task<Message>),
    Later(Task<Message>),
}

fn now(reply: Reply) -> Result<Act, Reply> {
    Ok(Act::Now(reply, Task::none()))
}

fn unavailable(message: impl Into<String>) -> Reply {
    Reply::error(ErrorCode::Unavailable, message)
}

fn bad(message: impl Into<String>) -> Reply {
    Reply::error(ErrorCode::BadRequest, message)
}

/// The id people are known by: the account, or the session key of someone without one.
fn pid(p: &Person) -> &str {
    if p.uid.is_empty() { &p.key } else { &p.uid }
}

/// One entry per person: of several sessions (desktop and phone) the one placed in a room, else
/// on a Floor.
fn people(office: &SpaceState) -> Vec<&Person> {
    let rank = |p: &Person| (p.floor_id.is_some(), p.zone_id.is_some());
    let mut out: Vec<&Person> = Vec::new();
    for p in office.people.values().filter(|p| !p.pending) {
        match out.iter().position(|q| pid(q) == pid(p)) {
            Some(i) if rank(p) > rank(out[i]) => out[i] = p,
            Some(_) => {}
            None => out.push(p),
        }
    }
    out.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.key.cmp(&b.key))
    });
    out
}

fn floor_name(office: &SpaceState, id: Option<&str>) -> Value {
    id.and_then(|id| office.map.floors.iter().find(|f| f.id == id))
        .map_or(Value::Null, |f| json!(f.name))
}

fn room_name(office: &SpaceState, id: Option<&str>) -> Value {
    id.and_then(|id| office.zones.get(id))
        .map_or(Value::Null, |z| json!(z.name))
}

fn person_json(office: &SpaceState, p: &Person) -> Value {
    let avatar = office.map.avatars.get(&p.key);
    json!({
        "id": pid(p),
        "key": p.key,
        "name": p.name,
        "availability": p.availability,
        "status_message": p.status_message,
        "idle": p.idle,
        "floor_id": p.floor_id,
        "floor": floor_name(office, p.floor_id.as_deref()),
        "room_id": p.zone_id,
        "room": room_name(office, p.zone_id.as_deref()),
        "is_self": p.is_self || office.self_uid.as_deref() == Some(p.uid.as_str()) && !p.uid.is_empty(),
        "x": avatar.map(|a| a.x.round()),
        "y": avatar.map(|a| a.y.round()),
        "hand_raised": avatar.map(|a| a.hand_raised),
        "following": avatar.and_then(|a| a.following.clone()),
    })
}

fn phase_name(phase: &CallPhase) -> &'static str {
    match phase {
        CallPhase::Idle => "idle",
        CallPhase::Waiting => "waiting",
        CallPhase::Joining => "joining",
        CallPhase::Joined => "joined",
        CallPhase::Failed { .. } => "failed",
    }
}

fn availability(name: &str) -> Result<Availability, Reply> {
    Availability::ALL
        .into_iter()
        .find(|a| a.as_str() == name.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            Reply::error_with(
                ErrorCode::InvalidValue,
                format!("availability \"{name}\" is not one of available, away, focusing"),
                json!({"allowed": ["available", "away", "focusing"]}),
            )
        })
}

fn text_ok(text: &str, what: &str) -> Result<(), Reply> {
    if text.trim().is_empty() {
        return Err(bad(format!("the {what} is empty")));
    }
    if text.chars().count() > MAX_TEXT {
        return Err(bad(format!(
            "the {what} is longer than {MAX_TEXT} characters"
        )));
    }
    Ok(())
}

fn status_ok(text: &str) -> Result<(), Reply> {
    if text.trim().is_empty() {
        return Err(bad("the status is empty"));
    }
    if text.chars().count() > MAX_STATUS {
        return Err(bad(format!(
            "the status is longer than {MAX_STATUS} characters"
        )));
    }
    Ok(())
}

/// One emoji, as the reaction and emote pickers send: no letters or digits.
fn one_emoji(typed: &str) -> Result<String, Reply> {
    let emoji = typed.trim();
    if emoji.is_empty()
        || emoji.chars().count() > 8
        || emoji
            .chars()
            .any(|c| c.is_alphanumeric() || c.is_whitespace())
    {
        return Err(Reply::error(
            ErrorCode::InvalidValue,
            "give one emoji, such as 👍",
        ));
    }
    Ok(emoji.to_string())
}

fn message_json(r: &MessageRow) -> Value {
    json!({
        "id": r.id,
        "channel": r.channel_url,
        "at_ms": r.created_at,
        "edited": r.edited(),
        "sender_id": r.sender_id,
        "sender": r.sender_name,
        "text": r.text,
        "parent_id": (r.parent_id != 0).then_some(r.parent_id),
        "replies": r.reply_count,
        "reactions": r.reactions.iter().map(|x| json!({"emoji": x.key, "users": x.user_ids})).collect::<Vec<_>>(),
        "file": (!r.file_url.is_empty()).then(|| json!({"name": r.file_name, "type": r.file_type})),
    })
}

fn channel_json(c: &ChannelRow) -> Value {
    json!({
        "url": c.url,
        "title": c.title,
        "category": c.category().name(),
        "unread": c.unread,
        "mentions": c.mentions,
        "members": c.member_count,
        "last_message_id": c.last_message_id,
        "last_message_at": c.last_message_at,
        "last_sender": c.last_sender_name,
        "last_text": c.last_message_text.chars().take(200).collect::<String>(),
    })
}

/// "Done" for something that already was as asked.
fn unchanged(what: Value) -> Reply {
    let mut r = Reply::done(what);
    r.result["changed"] = json!(false);
    r
}

/// A Door of a room on your Floor.
struct Door {
    zone: String,
    wall: String,
    open: bool,
    inside: bool,
    name: String,
    info: Value,
}

impl App {
    /// A `kumo-cli desktop …` request: answered now, or by the task it starts. One the client
    /// already gave up on is dropped undone.
    pub(super) fn on_control(&mut self, call: ControlCall) -> Task<Message> {
        if !call.start() {
            return Task::none();
        }
        let result = self.control(&call);
        Self::finish(&call, result)
    }

    fn finish(call: &ControlCall, result: Result<Act, Reply>) -> Task<Message> {
        match result {
            Ok(Act::Now(reply, task)) => {
                call.answer(reply);
                task
            }
            Ok(Act::Later(task)) => task,
            Err(reply) => {
                call.answer(reply);
                Task::none()
            }
        }
    }

    fn screen_name(&self) -> &'static str {
        match self.screen {
            Screen::Loading => "loading",
            Screen::SignIn(_) => "sign_in",
            Screen::Spaces(_) => "spaces",
            Screen::Main(_) => "office",
        }
    }

    fn in_call(&self) -> bool {
        self.call.phase == CallPhase::Joined
    }

    /// Why `needs` cannot be met now, if it cannot.
    fn missing(&self, needs: Needs) -> Option<&'static str> {
        match needs {
            Needs::App => None,
            Needs::Office => (!matches!(self.screen, Screen::Main(_)))
                .then_some("no space is open: sign in and pick a space in Better Kumo Desktop"),
            Needs::Call if self.in_call() => None,
            Needs::Call if self.settings.join_calls => {
                Some("the Floor's call has not connected yet (or the space has no call)")
            }
            Needs::Call => Some("not in the Floor's call (`kumo-cli desktop call join --yes`)"),
            Needs::CallsBuild => (!crate::calls::AVAILABLE).then_some(crate::calls::UNAVAILABLE),
            Needs::Chat => self.backend.chat().is_none().then_some(
                "chat is not connected (signed out, still connecting, or the demo Floor)",
            ),
        }
    }

    fn main_ref(&self) -> Result<&Main, Reply> {
        match &self.screen {
            Screen::Main(m) => Ok(m),
            _ => Err(unavailable(
                "no space is open: sign in and pick a space in Better Kumo Desktop",
            )),
        }
    }

    fn main_mut(&mut self) -> Result<&mut Main, Reply> {
        match &mut self.screen {
            Screen::Main(m) => Ok(m),
            _ => Err(unavailable(
                "no space is open: sign in and pick a space in Better Kumo Desktop",
            )),
        }
    }

    /// Refuses an action that reaches others without `--yes`, naming what it would do.
    fn confirmed(call: &ControlCall, what: String, target: Value) -> Result<(), Reply> {
        if call.request.confirm {
            return Ok(());
        }
        Err(Reply::error_with(
            ErrorCode::NeedsConfirmation,
            format!("{what}: this reaches other people or cannot be undone; repeat with --yes"),
            json!({"would": what, "target": target}),
        ))
    }

    /// A person other than you, by id, session key or name (with `whole`, no part of a name).
    /// A session key stands for its person: their placed session, as Go to picks.
    fn other_person(&self, typed: &str, whole: bool) -> Result<Value, Reply> {
        let m = self.main_ref()?;
        let office = &m.office;
        let list = people(office);
        let found = match office.people.get(typed.trim()) {
            Some(p) => Found::One(list.iter().copied().find(|q| pid(q) == pid(p)).unwrap_or(p)),
            None => {
                let candidates: Vec<(String, String, &Person)> = list
                    .iter()
                    .map(|p| (pid(p).to_string(), p.name.clone(), *p))
                    .collect();
                rules::find(typed, &candidates, whole)
            }
        };
        let p = match found {
            Found::One(p) => p,
            other => {
                return Err(rules::not_one("person", typed, &other, |p| {
                    person_json(office, p)
                }));
            }
        };
        if !p.uid.is_empty() && office.self_uid.as_deref() == Some(p.uid.as_str()) || p.is_self {
            return Err(bad(format!("\"{typed}\" is you")));
        }
        Ok(person_json(office, p))
    }

    fn whoami(&self) -> Value {
        let open = match &self.screen {
            Screen::Main(m) => Some(&m.space),
            _ => None,
        };
        let space = open.or(self.settings.space.as_ref()).map(|s| {
            json!({"name": s.name, "id": s.uid, "title": s.display_name, "guest": s.guest.is_some()})
        });
        let me = match &self.screen {
            Screen::Main(m) => {
                let office = &m.office;
                let avatar = office.map.me();
                let p = office.me();
                json!({
                    "id": office.self_uid,
                    "key": office.self_key,
                    "name": p.map(|p| p.name.clone()),
                    "availability": p.map(|p| p.availability.clone()),
                    "status_message": p.map(|p| p.status_message.clone()),
                    "role": office.my_role(),
                    "floor_id": office.map.current_floor_id(),
                    "floor": floor_name(office, office.map.current_floor_id()),
                    "room_id": avatar.and_then(|a| a.zone_id.clone()),
                    "room": room_name(office, avatar.and_then(|a| a.zone_id.as_deref())),
                    "x": avatar.map(|a| a.x.round()),
                    "y": avatar.map(|a| a.y.round()),
                    "hand_raised": avatar.map(|a| a.hand_raised),
                    "following": avatar.and_then(|a| a.following.clone()),
                    "connected": office.connected,
                })
            }
            _ => Value::Null,
        };
        json!({
            "signed_in": self.backend.session().is_some() || self.backend.is_demo(),
            "screen": self.screen_name(),
            "demo": self.backend.is_demo(),
            "space": space,
            "me": me,
            "app": {"name": crate::APP_NAME, "version": env!("CARGO_PKG_VERSION")},
        })
    }

    fn call_json(&self) -> Value {
        let (gallery, broadcasts_muted) = match &self.screen {
            Screen::Main(m) => (json!(m.gallery), json!(m.broadcast.muted)),
            _ => (Value::Null, Value::Null),
        };
        json!({
            "calls_in_this_build": crate::calls::AVAILABLE,
            "join_calls": self.settings.join_calls,
            "phase": phase_name(&self.call.phase),
            "room": self.call.room_name,
            "mic_on": self.call.mic_on,
            "camera_on": self.backend.calls.camera_on(),
            "sharing_screen": self.backend.calls.screen_live(),
            "share_waiting": self.backend.calls.sharing_screen() && !self.backend.calls.screen_live(),
            "pip": self.pip.is_some(),
            "gallery": gallery,
            "broadcasts_muted": broadcasts_muted,
            "participants": self.participants_json(),
        })
    }

    fn participants_json(&self) -> Vec<Value> {
        self.call
            .tiles
            .iter()
            .filter(|t| t.in_call)
            .map(|t| {
                json!({
                    "key": t.key,
                    "name": t.name,
                    "is_local": t.is_local,
                    "mic_on": t.mic_on,
                    "camera": t.has_camera,
                    "screen": t.has_screen,
                    "speaking": t.speaking,
                })
            })
            .collect()
    }

    fn snapshot(&self) -> Value {
        let who = self.whoami();
        let (office, chat) = match &self.screen {
            Screen::Main(m) => (
                json!({
                    "connected": m.office.connected,
                    "people": people(&m.office).iter().map(|p| person_json(&m.office, p)).collect::<Vec<_>>(),
                }),
                json!({
                    "connected": self.backend.chat().is_some(),
                    "channels": m.channels.iter().map(channel_json).collect::<Vec<_>>(),
                }),
            ),
            _ => (Value::Null, Value::Null),
        };
        let settings: serde_json::Map<String, Value> = rules::ENTRIES
            .iter()
            .map(|e| (e.key.to_string(), e.ty.current(&self.settings)))
            .collect();
        json!({
            "app": {"screen": who["screen"], "demo": who["demo"], "window_open": self.window.is_some()},
            "me": who["me"],
            "space": who["space"],
            "office": office,
            "call": self.call_json(),
            "chat": chat,
            "settings": settings,
        })
    }

    fn capabilities(&self) -> Value {
        let actions: Vec<Value> = ACTIONS
            .iter()
            .map(|a| {
                let why = a.needs.iter().find_map(|n| self.missing(*n));
                json!({
                    "id": a.id,
                    "group": a.group,
                    "summary": a.summary,
                    "confirm": a.confirm,
                    "read_only": a.read_only,
                    "available": why.is_none(),
                    "reason": why,
                })
            })
            .collect();
        json!({
            "context": {
                "screen": self.screen_name(),
                "demo": self.backend.is_demo(),
                "in_call": self.in_call(),
                "chat_connected": self.backend.chat().is_some(),
                "calls_in_this_build": crate::calls::AVAILABLE,
            },
            "actions": actions,
        })
    }

    fn control(&mut self, call: &ControlCall) -> Result<Act, Reply> {
        let action = call.request.action.clone();
        if let Some(info) = action.info()
            && let Some(why) = info.needs.iter().find_map(|n| self.missing(*n))
        {
            return Err(unavailable(why));
        }
        match action {
            Action::Capabilities => now(Reply::done(self.capabilities())),
            Action::Snapshot => now(Reply::done(self.snapshot())),
            Action::Watch { .. } => Err(bad("watch is served by the connection, not the app")),
            Action::Whoami => now(Reply::done(self.whoami())),
            Action::SettingsList => now(rules::get(&[], &self.settings)),
            Action::SettingsGet { keys } => now(rules::get(&keys, &self.settings)),
            Action::SettingsSet { values } => self.settings_set(call, &values, None),
            Action::StatusGet => {
                let me = self.whoami()["me"].clone();
                now(Reply::done(json!({
                    "availability": me["availability"],
                    "status_message": me["status_message"],
                })))
            }
            Action::StatusSet { availability, note } => self.status_set(availability, note),
            Action::SavedStatuses => now(Reply::done(self.saved_json())),
            Action::SavedStatusApply { index } => {
                if index >= self.settings.saved_statuses.len() {
                    return Err(Reply::error(
                        ErrorCode::NotFound,
                        format!("no saved status {index}"),
                    ));
                }
                let task = self.update(Message::ApplySavedStatus(index));
                let saved = &self.settings.saved_statuses[index];
                Ok(Act::Now(
                    Reply::accepted(
                        json!({"applied": index, "message": saved.message, "availability": saved.availability.map(|a| a.as_str())}),
                    ),
                    task,
                ))
            }
            Action::SavedStatusAdd {
                text,
                availability: a,
            } => {
                status_ok(&text)?;
                let a = a.as_deref().map(availability).transpose()?;
                let added = crate::status_note::save(&mut self.settings.saved_statuses, &text, a);
                if added {
                    self.save_checked()?;
                }
                let mut r = Reply::done(self.saved_json());
                r.result["changed"] = json!(added);
                now(r)
            }
            Action::SavedStatusRemove { index } => {
                if index >= self.settings.saved_statuses.len() {
                    return Err(Reply::error(
                        ErrorCode::NotFound,
                        format!("no saved status {index}"),
                    ));
                }
                self.settings.saved_statuses.remove(index);
                if let Screen::Main(m) = &mut self.screen {
                    m.saved_edit = None;
                }
                self.save_checked()?;
                now(Reply::done(self.saved_json()))
            }
            Action::Spaces => now(Reply::done(json!({
                "current": self.whoami()["space"],
                "note": "Switching spaces changes the whole session; do it in the window.",
            }))),
            Action::Floors => {
                let m = self.main_ref()?;
                let office = &m.office;
                let list = people(office);
                let floors: Vec<Value> = office
                    .map
                    .floors
                    .iter()
                    .map(|f| {
                        json!({
                            "id": f.id,
                            "name": f.name,
                            "current": office.map.current_floor_id() == Some(f.id.as_str()),
                            "restricted": f.restricted,
                            "privacy": f.privacy,
                            "people": list.iter().filter(|p| p.floor_id.as_deref() == Some(f.id.as_str())).count(),
                        })
                    })
                    .collect();
                now(Reply::done(json!({ "floors": floors })))
            }
            Action::Rooms { floor } => {
                let floor_id = match floor {
                    Some(f) => Some(self.find_floor(&f)?.0),
                    None => self
                        .main_ref()?
                        .office
                        .map
                        .current_floor_id()
                        .map(String::from),
                };
                let m = self.main_ref()?;
                let office = &m.office;
                let list = people(office);
                let mut rooms: Vec<Value> = office
                    .zones
                    .values()
                    .filter(|z| floor_id.is_none() || floor_id.as_deref() == Some(z.floor_id.as_str()))
                    .map(|z| {
                        let shape = office.map.zones.get(&z.zone_id);
                        json!({
                            "id": z.zone_id,
                            "name": z.name,
                            "floor_id": z.floor_id,
                            "floor": floor_name(office, Some(&z.floor_id)),
                            "open": z.open,
                            "has_door": shape.map(|s| s.door().is_some()),
                            "people": list.iter().filter(|p| p.zone_id.as_deref() == Some(z.zone_id.as_str())).map(|p| p.name.clone()).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                rooms.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                now(Reply::done(json!({ "floor_id": floor_id, "rooms": rooms })))
            }
            Action::People { floor, room, query } => {
                let floor_id = floor.map(|f| self.find_floor(&f)).transpose()?.map(|f| f.0);
                let room_id = room
                    .map(|r| self.find_room(&r, false))
                    .transpose()?
                    .map(|r| r["id"].as_str().unwrap_or_default().to_string());
                let m = self.main_ref()?;
                let office = &m.office;
                let q = query.map(|q| q.to_lowercase());
                let list: Vec<Value> = people(office)
                    .into_iter()
                    .filter(|p| floor_id.is_none() || p.floor_id == floor_id)
                    .filter(|p| room_id.is_none() || p.zone_id == room_id)
                    .filter(|p| q.as_ref().is_none_or(|q| p.name.to_lowercase().contains(q)))
                    .map(|p| person_json(office, p))
                    .collect();
                now(Reply::done(json!({ "people": list })))
            }
            Action::Person { target } => {
                let m = self.main_ref()?;
                let office = &m.office;
                let list = people(office);
                let candidates: Vec<(String, String, &Person)> = list
                    .iter()
                    .map(|p| (pid(p).to_string(), p.name.clone(), *p))
                    .collect();
                let found = match office.people.get(target.trim()) {
                    Some(p) => Found::One(p),
                    None => rules::find(&target, &candidates, false),
                };
                match found {
                    Found::One(p) => now(Reply::done(person_json(office, p))),
                    other => Err(rules::not_one("person", &target, &other, |p| {
                        person_json(office, p)
                    })),
                }
            }
            Action::GoFloor { floor } => {
                let (id, name) = self.find_floor(&floor)?;
                if self.main_ref()?.office.map.current_floor_id() == Some(id.as_str()) {
                    return now(unchanged(json!({"floor_id": id, "floor": name})));
                }
                let task = self.update(Message::ChangeFloor(id.clone()));
                Ok(Act::Now(
                    Reply::accepted(
                        json!({"floor_id": id, "floor": name, "note": "a password Floor asks for its password in the window"}),
                    ),
                    task,
                ))
            }
            Action::GoRoom { room } => self.go_room(&room),
            Action::Move { x, y } => {
                let m = self.main_ref()?;
                let floor = m
                    .office
                    .map
                    .current_floor()
                    .ok_or_else(|| unavailable("not on a Floor yet"))?;
                if !(x.is_finite() && y.is_finite())
                    || x < 0.0
                    || y < 0.0
                    || (floor.width > 0.0 && x > floor.width)
                    || (floor.height > 0.0 && y > floor.height)
                {
                    return Err(Reply::error_with(
                        ErrorCode::InvalidValue,
                        format!(
                            "{x},{y} is outside the Floor ({}×{})",
                            floor.width, floor.height
                        ),
                        json!({"width": floor.width, "height": floor.height}),
                    ));
                }
                let task = self.update(Message::Map(MapEvent::Walk(iced::Point::new(
                    x as f32, y as f32,
                ))));
                Ok(Act::Now(
                    Reply::accepted(json!({"x": x.round(), "y": y.round()})),
                    task,
                ))
            }
            Action::Home => {
                let m = self.main_ref()?;
                let uid = m.office.self_uid.clone().unwrap_or_default();
                if !m.office.map.spawn_homes.contains_key(&uid) {
                    return Err(Reply::error(
                        ErrorCode::NotFound,
                        "no Home set; set one in the Kumospace app",
                    ));
                }
                let task = self.update(Message::GoHome);
                Ok(Act::Now(Reply::accepted(json!({"going": "home"})), task))
            }
            Action::GoPerson { target } => {
                let p = self.other_person(&target, false)?;
                if p["floor_id"].is_null() {
                    return Err(unavailable(format!(
                        "{} is not on a Floor",
                        p["name"].as_str().unwrap_or_default()
                    )));
                }
                let task = self.update(Message::GoTo(p["key"].as_str().unwrap_or_default().into()));
                Ok(Act::Now(Reply::accepted(json!({"to": p})), task))
            }
            Action::Follow { target } => {
                let p = self.other_person(&target, false)?;
                let m = self.main_ref()?;
                let key = p["key"].as_str().unwrap_or_default().to_string();
                if m.office.map.me().and_then(|a| a.following.as_deref()) == Some(key.as_str()) {
                    return now(unchanged(json!({"following": p})));
                }
                if p["floor_id"].as_str() != m.office.map.current_floor_id() {
                    return Err(unavailable(format!(
                        "{} is not on your Floor; only people on your Floor can be followed (`go-person` first)",
                        p["name"].as_str().unwrap_or_default()
                    )));
                }
                let task = self.update(Message::Follow(key));
                Ok(Act::Now(Reply::accepted(json!({"following": p})), task))
            }
            Action::Unfollow => {
                let m = self.main_ref()?;
                let Some(whom) = m.office.map.me().and_then(|a| a.following.clone()) else {
                    return now(unchanged(json!({"following": null})));
                };
                let task = self.update(Message::StopFollowing(whom.clone()));
                Ok(Act::Now(
                    Reply::accepted(json!({"stopped_following": whom})),
                    task,
                ))
            }
            Action::FollowRequest { target } => {
                let p = self.other_person(&target, call.request.confirm)?;
                let m = self.main_ref()?;
                if p["floor_id"].as_str() != m.office.map.current_floor_id() {
                    return Err(unavailable(format!(
                        "{} is not on your Floor",
                        p["name"].as_str().unwrap_or_default()
                    )));
                }
                // The window offers it only to someone not following you yet.
                let me = m.office.map.me().map(|a| a.id.clone());
                let follows_me = me.is_some()
                    && m.office
                        .map
                        .avatars
                        .get(p["key"].as_str().unwrap_or_default())
                        .and_then(|a| a.following.clone())
                        == me;
                if follows_me {
                    return now(unchanged(json!({"follower": p, "following_you": true})));
                }
                Self::confirmed(
                    call,
                    format!(
                        "ask {} to follow you",
                        p["name"].as_str().unwrap_or_default()
                    ),
                    p.clone(),
                )?;
                let task = self.update(Message::RequestFollow(
                    p["key"].as_str().unwrap_or_default().into(),
                ));
                Ok(Act::Now(Reply::accepted(json!({"asked": p})), task))
            }
            Action::FollowerRemove { target } => {
                let p = self.other_person(&target, call.request.confirm)?;
                let m = self.main_ref()?;
                let me = m.office.map.me().map(|a| a.id.clone());
                let follows = m
                    .office
                    .map
                    .avatars
                    .get(p["key"].as_str().unwrap_or_default())
                    .and_then(|a| a.following.clone());
                if follows.is_none() || follows != me {
                    return now(unchanged(json!({"follower": p, "following_you": false})));
                }
                Self::confirmed(
                    call,
                    format!(
                        "stop {} following you",
                        p["name"].as_str().unwrap_or_default()
                    ),
                    p.clone(),
                )?;
                let task = self.update(Message::RemoveFollower(
                    p["key"].as_str().unwrap_or_default().into(),
                ));
                Ok(Act::Now(Reply::accepted(json!({"removed": p})), task))
            }
            Action::Door { room, open } => self.door(room, open),
            Action::Knock { room } => self.knock(call, &room),
            Action::Emote { emoji } => {
                let emoji = one_emoji(&emoji)?;
                let task = self.update(Message::Emote(emoji.clone()));
                Ok(Act::Now(Reply::accepted(json!({"emoji": emoji})), task))
            }
            Action::Hand { up } => {
                let m = self.main_ref()?;
                let raised = m
                    .office
                    .map
                    .me()
                    .map(|a| a.hand_raised)
                    .ok_or_else(|| unavailable("not on a Floor yet"))?;
                if raised == up {
                    return now(unchanged(json!({"hand_raised": up})));
                }
                let task = self.update(Message::ToggleHand);
                Ok(Act::Now(Reply::accepted(json!({"hand_raised": up})), task))
            }
            Action::Nudge { target } => {
                let p = self.other_person(&target, call.request.confirm)?;
                Self::confirmed(
                    call,
                    format!("nudge {}", p["name"].as_str().unwrap_or_default()),
                    p.clone(),
                )?;
                let task =
                    self.update(Message::Nudge(p["key"].as_str().unwrap_or_default().into()));
                Ok(Act::Now(Reply::accepted(json!({"nudged": p})), task))
            }
            Action::CallStatus => now(Reply::done(self.call_json())),
            Action::CallJoin => {
                if self.settings.join_calls {
                    return now(unchanged(self.call_json()));
                }
                if !crate::calls::AVAILABLE && !cfg!(feature = "daily") {
                    return Err(unavailable(crate::calls::UNAVAILABLE));
                }
                Self::confirmed(
                    call,
                    "join the Floor's call (colleagues see you in it)".into(),
                    Value::Null,
                )?;
                let task = self.update(Message::ToggleSetting(SettingKey::Calls));
                let reply = self
                    .save_checked()
                    .map_or_else(|e| e, |()| Reply::accepted(self.call_json()));
                Ok(Act::Now(reply, task))
            }
            Action::CallLeave => {
                if !self.settings.join_calls {
                    return now(unchanged(self.call_json()));
                }
                let task = self.update(Message::ToggleSetting(SettingKey::Calls));
                let reply = self
                    .save_checked()
                    .map_or_else(|e| e, |()| Reply::done(self.call_json()));
                Ok(Act::Now(reply, task))
            }
            Action::Mic { on } => self.mic(call, on),
            Action::Camera { on } => {
                let current = self.backend.calls.camera_on();
                if current == on {
                    return now(unchanged(json!({"camera_on": on})));
                }
                if on && let Some(why) = self.missing(Needs::Call) {
                    return Err(unavailable(why));
                }
                if on {
                    Self::confirmed(
                        call,
                        "turn your camera on (people in earshot see you)".into(),
                        Value::Null,
                    )?;
                }
                let task = self.update(Message::ToggleCamera);
                Ok(Act::Now(
                    Reply::accepted(
                        json!({"camera_on_requested": on, "note": "the system may ask for camera access first"}),
                    ),
                    task,
                ))
            }
            Action::Devices => {
                let backend = self.backend.clone();
                let mic = self.settings.mic_device.clone();
                let speaker = self.settings.speaker_device.clone();
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    crate::os::blocking(move || backend.calls.devices(&backend)),
                    move |devices| match devices {
                        Ok((mics, speakers)) => {
                            call.answer(Reply::done(json!({
                                "microphones": mics,
                                "speakers": speakers,
                                "microphone": mic,
                                "speaker": speaker,
                            })));
                            Message::AudioDevices(mics, speakers)
                        }
                        Err(e) => {
                            call.answer(Reply::error(
                                ErrorCode::Failed,
                                format!("could not read the devices: {e}"),
                            ));
                            Message::ChatDone(Ok(()))
                        }
                    },
                )))
            }
            Action::DeviceSet { mic, speaker } => {
                if mic.is_none() && speaker.is_none() {
                    return Err(bad("give --mic and/or --speaker"));
                }
                let backend = self.backend.clone();
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    crate::os::blocking(move || backend.calls.devices(&backend)),
                    move |devices| match devices {
                        Ok(devices) => Message::ControlDevices(
                            call.clone(),
                            mic.clone(),
                            speaker.clone(),
                            devices,
                        ),
                        Err(e) => {
                            call.answer(Reply::error(
                                ErrorCode::Failed,
                                format!("could not read the devices: {e}"),
                            ));
                            Message::ChatDone(Ok(()))
                        }
                    },
                )))
            }
            Action::ShareStart => {
                if self.backend.calls.screen_live() {
                    return now(unchanged(json!({"sharing_screen": true})));
                }
                // Asked already: the picker is still open, and asking again would start over.
                if self.backend.calls.sharing_screen() {
                    return now(Reply::needs_user(
                        json!({"sharing_screen": false, "next": "choose a screen or window in the picker (closed it? `call share stop`, then start again)"}),
                    ));
                }
                Self::confirmed(
                    call,
                    "share your screen with the people in your call".into(),
                    Value::Null,
                )?;
                // macOS asks which screen or window itself; elsewhere the window lists them, as
                // its Share button does.
                if cfg!(target_os = "macos") {
                    let task = self.update(Message::ShareScreen(None));
                    return Ok(Act::Now(
                        Reply::needs_user(
                            json!({"sharing_screen": false, "next": "choose a screen or window in macOS's picker"}),
                        ),
                        task,
                    ));
                }
                let mut tasks = vec![self.show_window()];
                if self.main_ref()?.share_picker.is_none() {
                    tasks.push(self.update(Message::ToggleScreenShare));
                }
                Ok(Act::Now(
                    Reply::needs_user(
                        json!({"sharing_screen": false, "next": "choose a screen or window in Better Kumo Desktop"}),
                    ),
                    Task::batch(tasks),
                ))
            }
            Action::ShareStop => {
                // The request, not the pictures: stopping also withdraws a share still waiting.
                if !self.backend.calls.sharing_screen() {
                    return now(unchanged(json!({"sharing_screen": false})));
                }
                let task = self.update(Message::ToggleScreenShare);
                Ok(Act::Now(
                    Reply::done(json!({"sharing_screen": self.backend.calls.screen_live()})),
                    task,
                ))
            }
            Action::BroadcastMute { muted } => {
                if self.main_ref()?.broadcast.muted == muted {
                    return now(unchanged(json!({"broadcasts_muted": muted})));
                }
                let task = self.update(Message::BroadcastMute(muted));
                Ok(Act::Now(
                    Reply::done(json!({"broadcasts_muted": self.main_ref()?.broadcast.muted})),
                    task,
                ))
            }
            Action::Pip { on } => {
                if self.pip.is_some() == on {
                    return now(unchanged(json!({"pip": on})));
                }
                // Outside the call the window would close again at once.
                if on && let Some(why) = self.missing(Needs::Call) {
                    return Err(unavailable(why));
                }
                let task = self.update(Message::TogglePip);
                Ok(Act::Now(
                    Reply::done(json!({"pip": self.pip.is_some()})),
                    task,
                ))
            }
            Action::Gallery { on } => {
                if self.main_ref()?.gallery == on {
                    return now(unchanged(json!({"gallery": on})));
                }
                if on && !self.in_call() {
                    return Err(unavailable("Gallery opens only in the call"));
                }
                let task = self.update(Message::ToggleGallery);
                Ok(Act::Now(
                    Reply::done(json!({"gallery": self.main_ref()?.gallery})),
                    task,
                ))
            }
            Action::Participants => {
                let role = self.main_ref()?.office.my_role().map(String::from);
                now(Reply::done(json!({
                    "participants": self.participants_json(),
                    "can_mute_others": kumo_core::admin::can_mute_others(role.as_deref()),
                })))
            }
            Action::ParticipantMute { target } => {
                let role = self.main_ref()?.office.my_role().map(String::from);
                let tiles: Vec<(String, String, kumo_core::call::CallTile)> = self
                    .call
                    .tiles
                    .iter()
                    .filter(|t| t.in_call && !t.is_local)
                    .map(|t| (t.key.clone(), t.name.clone(), t.clone()))
                    .collect();
                let tile = match rules::find(&target, &tiles, call.request.confirm) {
                    Found::One(t) => t,
                    other => {
                        return Err(rules::not_one(
                            "participant",
                            &target,
                            &other,
                            |t| json!({"key": t.key, "name": t.name}),
                        ));
                    }
                };
                if !kumo_core::admin::can_mute_others(role.as_deref()) {
                    return Err(Reply::error(
                        ErrorCode::NotAllowed,
                        "muting others needs the member role or higher",
                    ));
                }
                if !tile.mic_on {
                    return now(unchanged(
                        json!({"key": tile.key, "name": tile.name, "mic_on": false}),
                    ));
                }
                Self::confirmed(
                    call,
                    format!("mute {}'s microphone", tile.name),
                    json!({"key": tile.key}),
                )?;
                let task = self.update(Message::MuteParticipant(tile.key.clone()));
                Ok(Act::Now(
                    Reply::accepted(json!({"muted": tile.key, "name": tile.name})),
                    task,
                ))
            }
            Action::ChatChannels { unread, query } => {
                let m = self.main_ref()?;
                let q = query.map(|q| q.to_lowercase());
                let list: Vec<Value> = m
                    .channels
                    .iter()
                    .filter(|c| !unread || c.unread > 0)
                    .filter(|c| {
                        q.as_ref()
                            .is_none_or(|q| c.title.to_lowercase().contains(q))
                    })
                    .map(channel_json)
                    .collect();
                now(Reply::done(json!({"channels": list})))
            }
            Action::ChatHistory {
                channel,
                limit,
                thread,
            } => self.chat_history(call, &channel, limit, thread),
            Action::ChatSearch {
                query,
                channel,
                limit,
            } => {
                text_ok(&query, "search")?;
                let url = channel.map(|c| self.find_channel(&c, false)).transpose()?;
                let engine = self
                    .backend
                    .chat()
                    .ok_or_else(|| unavailable("chat is not connected"))?;
                let prefix = format!("{}_", engine.space_uid());
                let rows = engine
                    .store()
                    .search_messages(&kumo_core::chat::store::MessageSearch {
                        url_prefix: &prefix,
                        channel_url: url.as_deref(),
                        text: Some(&query),
                        sender_id: None,
                        exclude_sender_id: None,
                        since_ts: 0,
                        limit: limit.unwrap_or(50).clamp(1, MAX_MESSAGES),
                    })
                    .map_err(|e| Reply::error(ErrorCode::Failed, e.to_string()))?;
                now(Reply::done(json!({
                    "messages": rows.iter().map(message_json).collect::<Vec<_>>(),
                    "note": "searches the messages kept on this computer",
                })))
            }
            Action::ChatSend {
                channel,
                user,
                text,
                parent,
            } => self.chat_send(call, channel, user, text, parent),
            Action::ChatEdit {
                channel,
                message,
                text,
            } => {
                text_ok(&text, "message")?;
                let (url, row) = self.own_message(&channel, message, call.request.confirm)?;
                if row.text.trim() == text.trim() {
                    return now(unchanged(message_json(&row)));
                }
                Self::confirmed(
                    call,
                    format!("edit message {message}"),
                    json!({"channel": url, "message": message}),
                )?;
                let engine = self
                    .backend
                    .chat()
                    .ok_or_else(|| unavailable("chat is not connected"))?;
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    self.backend.run(async move {
                        engine
                            .edit_message(&url, message, &text)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    move |r| {
                        call.answer(match &r {
                            Ok(()) => Reply::done(json!({"edited": message})),
                            Err(e) => Reply::error(ErrorCode::Failed, e.clone()),
                        });
                        Message::ChatDone(r)
                    },
                )))
            }
            Action::ChatDelete { channel, message } => {
                let (url, _) = self.own_message(&channel, message, call.request.confirm)?;
                Self::confirmed(
                    call,
                    format!("delete message {message} (cannot be undone)"),
                    json!({"channel": url, "message": message}),
                )?;
                let engine = self
                    .backend
                    .chat()
                    .ok_or_else(|| unavailable("chat is not connected"))?;
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    self.backend.run(async move {
                        engine
                            .delete_message(&url, message)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    move |r| {
                        call.answer(match &r {
                            Ok(()) => Reply::done(json!({"deleted": message})),
                            Err(e) => Reply::error(ErrorCode::Failed, e.clone()),
                        });
                        Message::ChatDone(r)
                    },
                )))
            }
            Action::ChatReact {
                channel,
                message,
                emoji,
                on,
            } => {
                let emoji = one_emoji(&emoji)?;
                let url = self.find_channel(&channel, call.request.confirm)?;
                let engine = self
                    .backend
                    .chat()
                    .ok_or_else(|| unavailable("chat is not connected"))?;
                let me = engine.self_id();
                let row = self.message_row(&url, message)?;
                let mine = row
                    .reactions
                    .iter()
                    .any(|r| r.key == emoji && r.user_ids.contains(&me));
                if mine == on {
                    return now(unchanged(
                        json!({"message": message, "emoji": emoji, "on": on}),
                    ));
                }
                Self::confirmed(
                    call,
                    format!(
                        "{} {emoji} on message {message}",
                        if on { "add" } else { "remove" }
                    ),
                    json!({"channel": url, "message": message}),
                )?;
                if on {
                    let recent = std::mem::take(&mut self.settings.recent_reactions);
                    self.settings.recent_reactions =
                        kumo_core::chat::emoji::remember(recent, &emoji);
                    self.settings.save(&self.backend.data_dir);
                }
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    self.backend.run(async move {
                        engine
                            .set_reaction(&ReactionRequest {
                                channel_url: &url,
                                message_id: message,
                                key: &emoji,
                                added: on,
                            })
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    move |r| {
                        call.answer(match &r {
                            Ok(()) => Reply::done(json!({"message": message, "on": on})),
                            Err(e) => Reply::error(ErrorCode::Failed, e.clone()),
                        });
                        Message::ChatDone(r)
                    },
                )))
            }
            Action::ChatMarkRead { channel } => {
                let url = self.find_channel(&channel, false)?;
                let engine = self
                    .backend
                    .chat()
                    .ok_or_else(|| unavailable("chat is not connected"))?;
                let call = call.clone();
                Ok(Act::Later(Task::perform(
                    self.backend.run(async move {
                        engine.mark_read(&url).await.map_err(|e| e.to_string())
                    }),
                    move |r| {
                        call.answer(match &r {
                            Ok(()) => Reply::done(json!({"marked_read": true})),
                            Err(e) => Reply::error(ErrorCode::Failed, e.clone()),
                        });
                        Message::MarkedRead(r)
                    },
                )))
            }
            Action::FloorChatSend { public, text } => {
                text_ok(&text, "message")?;
                let what = if public {
                    "Public Chat (everyone in the space)"
                } else {
                    "Nearby Chat (people in earshot)"
                };
                Self::confirmed(call, format!("send to {what}"), Value::Null)?;
                let backend = self.backend.clone();
                super::panels::send_floor_chat(self.main_mut()?, &backend, public, &text);
                now(Reply::accepted(
                    json!({"sent_to": if public { "public" } else { "nearby" }}),
                ))
            }
            Action::WindowShow => {
                let task = self.show_window();
                Ok(Act::Now(Reply::done(json!({"window": "shown"})), task))
            }
            Action::WindowHide => {
                let Some(id) = self.window else {
                    return now(unchanged(json!({"window": "hidden"})));
                };
                if !(self.settings.close_to_tray && crate::tray::available()) {
                    return Err(unavailable(
                        "hiding the window would quit the app (close_to_tray is off or there is no tray)",
                    ));
                }
                let task = self.update(Message::CloseRequested(id));
                Ok(Act::Now(Reply::done(json!({"window": "hidden"})), task))
            }
            Action::SettingsOpen => {
                let task = Task::batch([self.show_window(), self.update(Message::OpenSettings)]);
                Ok(Act::Now(Reply::done(json!({"settings": "open"})), task))
            }
            Action::CenterOnMe => {
                let task = self.update(Message::CenterOnMe);
                Ok(Act::Now(Reply::done(json!({"centered": true})), task))
            }
        }
    }

    /// Saves settings and reports a failure instead of a success.
    fn save_checked(&self) -> Result<(), Reply> {
        self.settings.try_save(&self.backend.data_dir).map_err(|e| {
            Reply::error(
                ErrorCode::SaveFailed,
                format!("applied, but not saved: {e}"),
            )
        })
    }

    fn saved_json(&self) -> Value {
        json!({
            "saved": self.settings.saved_statuses.iter().enumerate().map(|(i, s)| json!({
                "index": i,
                "message": s.message,
                "availability": s.availability.map(|a| a.as_str()),
            })).collect::<Vec<_>>(),
        })
    }

    /// The stored picture was read for `settings set … camera_background=picture`.
    pub(super) fn control_settings(
        &mut self,
        call: ControlCall,
        values: &[kumo_core::desktop::control::KeyValue],
        picture: Result<std::sync::Arc<image::RgbaImage>, String>,
    ) -> Task<Message> {
        let result = self.settings_set(&call, values, Some(picture));
        Self::finish(&call, result)
    }

    /// Validates every value first; a picture background is read (off the UI thread) before
    /// anything changes, so a picture that does not read leaves every setting as it was.
    fn settings_set(
        &mut self,
        call: &ControlCall,
        values: &[kumo_core::desktop::control::KeyValue],
        picture: Option<Result<std::sync::Arc<image::RgbaImage>, String>>,
    ) -> Result<Act, Reply> {
        let changes = rules::validate(values, &self.settings)?;
        let wants_picture = changes.iter().any(|(_, c)| {
            *c == Change::CameraBackground(CameraBackground::Picture)
                && self.settings.camera_background != CameraBackground::Picture
        });
        let mut picture = match picture {
            _ if !wants_picture => None,
            _ if !crate::camera_background::have_picture(&self.backend.data_dir) => {
                return Err(Reply::error_with(
                    ErrorCode::InvalidValue,
                    "camera_background: no picture chosen yet; choose one in Settings → Calls → Camera background",
                    json!({"key": "camera_background", "allowed": ["off", "blur"]}),
                ));
            }
            None => {
                let dir = self.backend.data_dir.clone();
                let call = call.clone();
                let values = values.to_vec();
                return Ok(Act::Later(Task::perform(
                    async move {
                        crate::os::blocking(move || crate::camera_background::load(&dir))
                            .await
                            .and_then(|r| r)
                    },
                    move |r| Message::ControlSettings(call.clone(), values.clone(), r),
                )));
            }
            Some(Err(e)) => {
                return Err(Reply::error(
                    ErrorCode::Failed,
                    format!("camera_background: the picture does not read: {e}"),
                ));
            }
            Some(Ok(p)) => Some(p),
        };
        let before: Vec<Value> = changes
            .iter()
            .map(|(e, _)| e.ty.current(&self.settings))
            .collect();
        let mut tasks = Vec::new();
        for (_, change) in &changes {
            let msg = match change.clone() {
                Change::Switch(k, on) => {
                    (rules::switch(&self.settings, k) != on).then_some(Message::ToggleSetting(k))
                }
                Change::OwnCamera(q) => {
                    (self.settings.own_camera != q).then_some(Message::OwnCamera(q))
                }
                Change::ScreenQuality(q) => {
                    (self.settings.screen_quality != q).then_some(Message::ScreenQuality(q))
                }
                Change::CameraBackground(b) if b == self.settings.camera_background => None,
                Change::CameraBackground(CameraBackground::Picture) => {
                    self.camera_background_request += 1;
                    picture.take().map(|p| {
                        Message::CameraBackground(crate::camera_background::Msg::Loaded(
                            Ok(p),
                            crate::camera_background::Origin::Stored(
                                self.camera_background_request,
                            ),
                        ))
                    })
                }
                Change::CameraBackground(b) => Some(Message::CameraBackground(
                    crate::camera_background::Msg::Set(b),
                )),
                Change::Volume(v) => {
                    (self.settings.sound_volume != v).then_some(Message::SoundVolume(v))
                }
                Change::IdleMinutes(m) => {
                    (self.settings.away_when_idle_minutes != m).then_some(Message::IdleMinutes(m))
                }
                Change::NoticeSeconds(s) => {
                    (self.settings.notice_seconds != s).then_some(Message::NoticeSeconds(s))
                }
                Change::ChatTextSize(s) => {
                    (self.settings.chat_text_size != s).then_some(Message::ChatTextSize(s))
                }
                Change::EmojiPickerSize(s) => {
                    (self.settings.emoji_picker_size != s).then_some(Message::EmojiPickerSize(s))
                }
                Change::Theme(t) => (self.settings.theme != t).then_some(Message::SelectTheme(t)),
            };
            if let Some(msg) = msg {
                let task = self.update(msg);
                // The volume slider saves once it rests: that rest, now (its delayed save is
                // not needed).
                if let Change::Volume(v) = change {
                    tasks.push(self.update(Message::SoundVolumeSet(*v)));
                } else {
                    tasks.push(task);
                }
            }
        }
        let task = Task::batch(tasks);
        // What the settings are now, not what was asked: a change the app refused shows.
        let mut results = Vec::new();
        let mut refused = Vec::new();
        for ((e, change), was) in changes.iter().zip(before) {
            let value = e.ty.current(&self.settings);
            let wanted = e.ty.parse(
                &match &value {
                    Value::String(s) => s.clone(),
                    v => v.to_string(),
                },
                &self.settings,
            );
            if wanted.as_ref() != Some(change) {
                refused.push(e.key);
            }
            results.push(
                json!({"key": e.key, "value": value, "previous": was, "changed": was != value}),
            );
        }
        if !refused.is_empty() {
            return Ok(Act::Now(
                Reply::error_with(
                    ErrorCode::Failed,
                    format!("the app did not apply: {}", refused.join(", ")),
                    json!({"settings": results}),
                ),
                task,
            ));
        }
        if let Err(r) = self.save_checked() {
            return Ok(Act::Now(r, task));
        }
        Ok(Act::Now(
            Reply::done(json!({"settings": results, "saved": true})),
            task,
        ))
    }

    fn status_set(&mut self, a: Option<String>, note: Option<String>) -> Result<Act, Reply> {
        if a.is_none() && note.is_none() {
            return Err(bad("give an availability and/or --note"));
        }
        if let Some(n) = &note
            && n.chars().count() > MAX_STATUS
        {
            return Err(bad(format!(
                "the status message is longer than {MAX_STATUS} characters"
            )));
        }
        let wanted = a.as_deref().map(availability).transpose()?;
        let backend = self.backend.clone();
        if note.is_none()
            && let Some(to) = wanted
        {
            self.main_ref()?
                .office
                .me()
                .ok_or_else(|| unavailable("not in the office yet"))?;
            // As the tray and the shortcuts pick one: the new status comes back with its own
            // message, and the one set now stays with the status being left.
            let task = self.update(Message::QuickStatus {
                availability: to,
                note: false,
            });
            self.idle.away = false;
            let message = self.main_ref()?.status_messages.get(to).to_string();
            return Ok(Act::Now(
                Reply::accepted(json!({"availability": to.as_str(), "status_message": message})),
                task,
            ));
        }
        let m = self.main_mut()?;
        let me = m
            .office
            .me()
            .ok_or_else(|| unavailable("not in the office yet"))?;
        // A note alone during an idle Away counts as being back, as in the status menu.
        let availability = wanted.unwrap_or_else(|| super::panels::owner(m));
        let note = note.unwrap_or_else(|| me.status_message.clone());
        let change = crate::status_note::user_change(availability, &note);
        let message = change.message.clone();
        super::panels::apply_status(m, &backend, change);
        self.idle.away = false;
        now(Reply::accepted(
            json!({"availability": availability.as_str(), "status_message": message}),
        ))
    }

    fn find_floor(&self, typed: &str) -> Result<(String, String), Reply> {
        let m = self.main_ref()?;
        let candidates: Vec<(String, String, (String, String))> = m
            .office
            .map
            .floors
            .iter()
            .map(|f| (f.id.clone(), f.name.clone(), (f.id.clone(), f.name.clone())))
            .collect();
        match rules::find(typed, &candidates, false) {
            Found::One(f) => Ok(f),
            other => Err(rules::not_one(
                "Floor",
                typed,
                &other,
                |(id, name)| json!({"id": id, "name": name}),
            )),
        }
    }

    fn find_room(&self, typed: &str, whole: bool) -> Result<Value, Reply> {
        let m = self.main_ref()?;
        let office = &m.office;
        let candidates: Vec<(String, String, Value)> = office
            .zones
            .values()
            .map(|z| {
                (
                    z.zone_id.clone(),
                    z.name.clone(),
                    json!({"id": z.zone_id, "name": z.name, "floor_id": z.floor_id, "floor": floor_name(office, Some(&z.floor_id)), "open": z.open}),
                )
            })
            .collect();
        match rules::find(typed, &candidates, whole) {
            Found::One(r) => Ok(r),
            other => Err(rules::not_one("room", typed, &other, Clone::clone)),
        }
    }

    fn go_room(&mut self, typed: &str) -> Result<Act, Reply> {
        let room = self.find_room(typed, false)?;
        let id = room["id"].as_str().unwrap_or_default().to_string();
        let m = self.main_ref()?;
        if m.office.map.me().and_then(|a| a.zone_id.as_deref()) == Some(id.as_str()) {
            return now(unchanged(json!({"room": room})));
        }
        // The map knows the rooms of your Floor only: another Floor is entered first.
        let Some(z) = m.office.map.zones.get(&id) else {
            return Err(unavailable(format!(
                "{} is on {}; enter that Floor first (`go-floor`)",
                room["name"].as_str().unwrap_or_default(),
                room["floor"].as_str().unwrap_or("another Floor"),
            )));
        };
        let p = iced::Point::new((z.x + z.width / 2.0) as f32, (z.y + z.height / 2.0) as f32);
        let task = self.update(Message::Map(MapEvent::Walk(p)));
        Ok(Act::Now(
            Reply::accepted(json!({"room": room, "walking_to": {"x": p.x, "y": p.y}})),
            task,
        ))
    }

    /// The Door of `room` (default: the room you are in).
    fn door_of(&self, room: Option<&str>, whole: bool) -> Result<Door, Reply> {
        let zone_id = match room {
            Some(r) => self.find_room(r, whole)?["id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            None => {
                let m = self.main_ref()?;
                m.office
                    .map
                    .me()
                    .and_then(|a| a.zone_id.clone())
                    .ok_or_else(|| {
                        Reply::error(
                            ErrorCode::NotFound,
                            "you are not in a room; name one with --room",
                        )
                    })?
            }
        };
        let m = self.main_ref()?;
        let map = &m.office.map;
        let zone = map.zones.get(&zone_id).ok_or_else(|| {
            unavailable("that room is not on your Floor; Doors work only on the Floor you are on")
        })?;
        let wall = zone.door().ok_or_else(|| {
            Reply::error(ErrorCode::NotFound, format!("{} has no Door", zone.name))
        })?;
        Ok(Door {
            zone: zone_id.clone(),
            wall: wall.id.clone(),
            open: zone.open,
            inside: map.me().and_then(|a| a.zone_id.as_deref()) == Some(zone_id.as_str()),
            name: zone.name.clone(),
            info: json!({"id": zone_id, "name": zone.name}),
        })
    }

    fn door(&mut self, room: Option<String>, open: bool) -> Result<Act, Reply> {
        let d = self.door_of(room.as_deref(), false)?;
        if d.open == open {
            return now(unchanged(json!({"room": d.info, "open": open})));
        }
        if open && !d.inside {
            return Err(unavailable(format!(
                "you are outside {}: opening its Door knocks; use `knock` (with --yes)",
                d.name
            )));
        }
        let task = self.update(Message::ToggleDoor(d.zone, d.wall));
        Ok(Act::Now(
            Reply::accepted(json!({"room": d.info, "open": open})),
            task,
        ))
    }

    fn knock(&mut self, call: &ControlCall, room: &str) -> Result<Act, Reply> {
        let d = self.door_of(Some(room), call.request.confirm)?;
        if d.open {
            return Err(unavailable(format!(
                "{}'s Door is open: no need to knock",
                d.name
            )));
        }
        if d.inside {
            return Err(bad(format!("you are inside {}", d.name)));
        }
        Self::confirmed(call, format!("knock on {}'s Door", d.name), d.info.clone())?;
        let task = self.update(Message::ToggleDoor(d.zone, d.wall));
        Ok(Act::Now(Reply::accepted(json!({"knocked": d.info})), task))
    }

    fn mic(&mut self, call: &ControlCall, on: bool) -> Result<Act, Reply> {
        let asking = self.mic_asking.is_some();
        if !on {
            // Off also withdraws a pending ask, so a later Allow does not turn it on.
            if !self.call.mic_on && !asking {
                return now(unchanged(json!({"mic_on": false})));
            }
            let task = self.update(Message::MicOff);
            return Ok(Act::Now(
                Reply::done(json!({"mic_on": false, "changed": true})),
                task,
            ));
        }
        if self.call.mic_on {
            return now(unchanged(json!({"mic_on": true})));
        }
        if let Some(why) = self.missing(Needs::Call) {
            return Err(unavailable(why));
        }
        Self::confirmed(
            call,
            "turn your microphone on (people in earshot hear you)".into(),
            Value::Null,
        )?;
        let waiting = json!({"mic_on": false, "next": "answer macOS's microphone prompt"});
        if asking {
            return now(Reply::needs_user(waiting));
        }
        #[cfg(target_os = "macos")]
        {
            use crate::macos::MicAccess;
            match crate::macos::microphone_access() {
                MicAccess::Refused => {
                    return Err(Reply::error(
                        ErrorCode::NotAllowed,
                        "macOS refuses the microphone to Better Kumo Desktop: allow it in System Settings → Privacy & Security → Microphone",
                    ));
                }
                MicAccess::Unasked => {
                    let task = self.mic_on();
                    return Ok(Act::Now(Reply::needs_user(waiting), task));
                }
                MicAccess::Allowed => {}
            }
        }
        let task = self.mic_on();
        Ok(Act::Now(
            Reply::accepted(json!({"mic_on_requested": true})),
            task,
        ))
    }

    /// The device list read: checks the names, then chooses them as Settings does.
    pub(super) fn control_devices(
        &mut self,
        call: ControlCall,
        mic: Option<String>,
        speaker: Option<String>,
        (mics, speakers): (Vec<String>, Vec<String>),
    ) -> Task<Message> {
        let pick =
            |want: &Option<String>, list: &[String], what: &str| -> Result<Option<String>, Reply> {
                let Some(w) = want else { return Ok(None) };
                let c: Vec<(String, String, String)> = list
                    .iter()
                    .map(|d| (d.clone(), d.clone(), d.clone()))
                    .collect();
                match rules::find(w, &c, false) {
                    Found::One(d) => Ok(Some(d)),
                    other => Err(rules::not_one(what, w, &other, |d| json!(d))),
                }
            };
        let (m, s) = match (
            pick(&mic, &mics, "microphone"),
            pick(&speaker, &speakers, "speaker"),
        ) {
            (Ok(m), Ok(s)) => (m, s),
            (Err(e), _) | (_, Err(e)) => {
                call.answer(e);
                return Task::none();
            }
        };
        let mut tasks = vec![self.update(Message::AudioDevices(mics, speakers))];
        if let Some(name) = m.clone() {
            tasks.push(self.update(Message::MicDevice(name)));
        }
        if let Some(name) = s.clone() {
            tasks.push(self.update(Message::SpeakerDevice(name)));
        }
        call.answer(match self.save_checked() {
            Ok(()) => Reply::done(json!({
                "microphone": self.settings.mic_device,
                "speaker": self.settings.speaker_device,
            })),
            Err(e) => e,
        });
        Task::batch(tasks)
    }

    fn find_channel(&self, typed: &str, whole: bool) -> Result<String, Reply> {
        let m = self.main_ref()?;
        let candidates: Vec<(String, String, String)> = m
            .channels
            .iter()
            .map(|c| (c.url.clone(), c.title.clone(), c.url.clone()))
            .collect();
        match rules::find(typed, &candidates, whole) {
            Found::One(u) => Ok(u),
            other => Err(rules::not_one("conversation", typed, &other, |u| {
                let c = m.channels.iter().find(|c| c.url == *u);
                json!({"url": u, "title": c.map(|c| c.title.clone())})
            })),
        }
    }

    fn rows(&self, url: &str, limit: u32, thread: Option<i64>) -> Vec<MessageRow> {
        match (self.backend.chat(), thread) {
            (Some(e), Some(p)) => e.thread(url, p).unwrap_or_default(),
            (Some(e), None) => e.messages(url, limit).unwrap_or_default(),
            (None, Some(p)) if self.backend.is_demo() => crate::demo::replies(url, p),
            (None, None) if self.backend.is_demo() => crate::demo::messages(url),
            _ => Vec::new(),
        }
    }

    fn message_row(&self, url: &str, id: i64) -> Result<MessageRow, Reply> {
        let engine = self
            .backend
            .chat()
            .ok_or_else(|| unavailable("chat is not connected"))?;
        engine
            .store()
            .message(url, id)
            .map_err(|e| Reply::error(ErrorCode::Failed, e.to_string()))?
            .ok_or_else(|| {
                Reply::error(
                    ErrorCode::NotFound,
                    format!("no message {id} among this conversation's messages kept here"),
                )
            })
    }

    /// One of your own messages: others' cannot be edited or deleted.
    fn own_message(
        &self,
        channel: &str,
        id: i64,
        whole: bool,
    ) -> Result<(String, MessageRow), Reply> {
        let url = self.find_channel(channel, whole)?;
        let engine = self
            .backend
            .chat()
            .ok_or_else(|| unavailable("chat is not connected"))?;
        let row = self.message_row(&url, id)?;
        if row.sender_id != engine.self_id() {
            return Err(Reply::error(
                ErrorCode::NotAllowed,
                format!("message {id} is not yours"),
            ));
        }
        Ok((url, row))
    }

    fn chat_history(
        &mut self,
        call: &ControlCall,
        channel: &str,
        limit: Option<u32>,
        thread: Option<i64>,
    ) -> Result<Act, Reply> {
        let url = self.find_channel(channel, false)?;
        let limit = limit.unwrap_or(30).clamp(1, MAX_MESSAGES);
        let channel_url = url.clone();
        let answer = move |rows: Vec<MessageRow>| {
            let start = rows.len().saturating_sub(limit as usize);
            Reply::done(json!({
                "channel": channel_url,
                "thread": thread,
                "messages": rows[start..].iter().map(message_json).collect::<Vec<_>>(),
            }))
        };
        let rows = self.rows(&url, limit, thread);
        let Some(engine) = self.backend.chat().filter(|_| rows.is_empty()) else {
            return now(answer(rows));
        };
        // Nothing kept yet: one page from the server, then what is kept.
        let call = call.clone();
        let fetch_url = url.clone();
        Ok(Act::Later(Task::perform(
            self.backend.run(async move {
                match thread {
                    Some(p) => engine.load_thread(&fetch_url, p).await.map(|_| ()),
                    None => engine.load_page(&fetch_url, i64::MAX).await.map(|_| ()),
                }
                .map_err(|e| e.to_string())?;
                match thread {
                    Some(p) => engine.thread(&fetch_url, p),
                    None => engine.messages(&fetch_url, limit),
                }
                .map_err(|e| e.to_string())
            }),
            move |r| {
                call.answer(match r {
                    Ok(rows) => answer(rows),
                    Err(e) => Reply::error(
                        ErrorCode::Failed,
                        format!("could not load the history: {e}"),
                    ),
                });
                Message::ChatDone(Ok(()))
            },
        )))
    }

    fn chat_send(
        &mut self,
        call: &ControlCall,
        channel: Option<String>,
        user: Option<String>,
        text: String,
        parent: Option<i64>,
    ) -> Result<Act, Reply> {
        text_ok(&text, "message")?;
        let engine = self
            .backend
            .chat()
            .ok_or_else(|| unavailable("chat is not connected"))?;
        let whole = call.request.confirm;
        let (target, title) = match (channel, user) {
            (Some(c), None) => {
                let url = self.find_channel(&c, whole)?;
                if let Some(p) = parent {
                    self.message_row(&url, p)?;
                }
                let title = self
                    .main_ref()?
                    .channels
                    .iter()
                    .find(|c| c.url == url)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| url.clone());
                (json!({"channel": url, "title": title}), title)
            }
            (None, Some(u)) => {
                if parent.is_some() {
                    return Err(bad("a reply needs --channel"));
                }
                let p = self.other_person(&u, whole)?;
                let uid = p["id"].as_str().unwrap_or_default().to_string();
                if self
                    .main_ref()?
                    .office
                    .person(&uid)
                    .is_none_or(|x| x.uid.is_empty())
                {
                    return Err(unavailable(format!(
                        "{} has no account to message",
                        p["name"].as_str().unwrap_or_default()
                    )));
                }
                let name = p["name"].as_str().unwrap_or_default().to_string();
                (json!({"user": uid, "name": name}), name)
            }
            _ => return Err(bad("give exactly one of --channel or --user")),
        };
        let what = match parent {
            Some(p) => format!("reply to message {p} in {title}"),
            None => format!("send a message to {title}"),
        };
        Self::confirmed(call, what, target.clone())?;
        let call = call.clone();
        // Sent once: a failure or a lost answer is reported, never retried.
        Ok(Act::Later(Task::perform(
            self.backend.run(async move {
                let url = match target["channel"].as_str() {
                    Some(u) => u.to_string(),
                    None => engine
                        .open_direct(target["user"].as_str().unwrap_or_default())
                        .await
                        .map_err(|e| e.to_string())?,
                };
                let ids = engine
                    .send_batch(OutgoingMessage {
                        channel_url: url.clone(),
                        text,
                        files: Vec::new(),
                        parent_id: parent,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>((url, ids))
            }),
            move |r| {
                call.answer(match &r {
                    Ok((url, ids)) => {
                        Reply::done(json!({"channel": url, "message_ids": ids, "parent": parent}))
                    }
                    Err(e) => Reply::error(ErrorCode::Failed, format!("not sent: {e}")),
                });
                Message::ChatDone(r.map(|_| ()))
            },
        )))
    }
}
