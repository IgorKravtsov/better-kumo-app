//! The phone's Desktop screen, through Kumo: Better Kumo's Relay drives "the desktop app" through
//! a small page interface (`kumo_relay::desktop::DevTools`): it injects `page.js`, calls
//! `window.__kumo.state()`, `census()`, `nearby()`, `send(frame)`, … and reads the Office frames
//! the page receives. For Kumospace Electron that is DevTools; here Kumo answers the same calls
//! from its own office state, in the JSON `page.js` returns, and sends the phone's commands
//! (walk, change floor, status, nudge, Nearby Chat) on its own Office socket.
//!
//! Calls (`call()`, `handoff()`, `media()`) answer "not in a call" until Kumo has its own Daily
//! client.

// The browser build has no Relay to answer: the page interface is native only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::VecDeque;
use std::sync::{Mutex, Weak};

#[cfg(not(target_arch = "wasm32"))]
use futures_util::future::BoxFuture;
use kumo_core::ClientOp;
use kumo_core::space::{SessionChat, SpaceState};
#[cfg(not(target_arch = "wasm32"))]
use kumo_relay::desktop::{DevTools, PageEvent, PageEvents};
use serde_json::{Value, json};

use crate::backend::Backend;

/// Nearby Chat as the page lists it: the server echoes nothing back to us, so our own lines are
/// kept here when sent.
#[derive(Debug, Clone, PartialEq)]
pub struct NearbyLine {
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub text: String,
    pub zone_id: Option<String>,
    pub at_ms: i64,
}

#[derive(Default)]
pub struct NearbyLog {
    lines: Mutex<VecDeque<NearbyLine>>,
    next: std::sync::atomic::AtomicU64,
}

impl NearbyLog {
    const KEEP: usize = 200;

    pub fn push(&self, mut line: NearbyLine) {
        if line.id.is_empty() {
            let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            line.id = format!("kumo-{}-{n}", line.at_ms);
        }
        if let Ok(mut l) = self.lines.lock() {
            l.push_back(line);
            while l.len() > Self::KEEP {
                l.pop_front();
            }
        }
    }

    pub fn snapshot(&self) -> Vec<NearbyLine> {
        self.lines
            .lock()
            .map(|l| l.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// From a live update, if it is Nearby Chat.
    pub fn record(
        &self,
        chat: SessionChat,
        sender_id: &str,
        sender_name: Option<&str>,
        text: &str,
        zone_id: Option<String>,
    ) {
        if chat != SessionChat::Nearby {
            return;
        }
        self.push(NearbyLine {
            id: String::new(),
            sender_id: sender_id.to_string(),
            sender_name: sender_name.unwrap_or_default().to_string(),
            text: text.to_string(),
            zone_id,
            at_ms: kumo_core::platform::now_ms() as i64,
        });
    }
}

// ----- What page.js returns, from Kumo's state -----

fn availability(s: &SpaceState, key: &str, fallback: &str) -> (String, bool) {
    match s.person_by_key(key) {
        Some(p) => (
            if p.availability.is_empty() {
                fallback.to_string()
            } else {
                p.availability.clone()
            },
            p.idle,
        ),
        None => (fallback.to_string(), false),
    }
}

/// Kumo's side of the call, as page.js reads it from Daily.
#[derive(Debug, Clone, Copy, Default)]
pub struct PageCall {
    pub joined: bool,
    pub mic: bool,
    pub handed_off: bool,
}

impl PageCall {
    pub fn of(calls: &crate::calls::Calls) -> Self {
        let view = calls.view();
        Self {
            joined: view.phase == kumo_core::call::CallPhase::Joined,
            mic: view.mic_on,
            handed_off: calls.handed_off(),
        }
    }
}

/// The people a phone that takes the call over hears: your room's (page.js `call().peers`).
fn call_peers(s: &SpaceState) -> Vec<String> {
    let me = s.map.me();
    let Some(zone) = me.and_then(|m| m.zone_id.as_ref()) else {
        return Vec::new();
    };
    s.map
        .avatars_here()
        .filter(|a| !a.is_self && a.zone_id.as_ref() == Some(zone))
        .map(|a| a.id.clone())
        .collect()
}

pub(crate) fn call_room_name(s: &SpaceState) -> String {
    s.map
        .me()
        .and_then(|m| m.zone_id.as_ref())
        .and_then(|z| s.map.zones.get(z))
        .map(|z| z.name.clone())
        .unwrap_or_default()
}

/// `window.__kumo.call()`: the Floor call's credentials, for a phone to take it over.
pub fn page_call(s: &SpaceState) -> Value {
    let (Some(creds), Some(me)) = (s.call_credentials(), s.map.me()) else {
        return Value::Null;
    };
    json!({
        "url": creds.url, "token": creds.token, "selfId": me.id,
        "peers": call_peers(s), "roomName": call_room_name(s),
    })
}

/// `window.__kumo.state()`. Null until Kumo stands on a Floor.
pub fn page_state(s: &SpaceState, call: PageCall) -> Value {
    let map = &s.map;
    let Some(floor) = map.current_floor() else {
        return Value::Null;
    };
    let me = map.me();
    let people: Vec<Value> = map
        .avatars_here()
        .map(|a| {
            let (av, idle) = availability(s, &a.id, &a.availability);
            json!({
                "id": a.id, "uid": a.uid, "name": a.name, "avatar": a.avatar_url,
                "x": a.x, "y": a.y, "zoneId": a.zone_id, "self": a.is_self,
                "availability": av, "idle": idle, "message": "",
            })
        })
        .collect();
    json!({
        "floorId": floor.id,
        "width": floor.width,
        "height": floor.height,
        "floors": map.floors.iter().map(|f| json!({"id": f.id, "name": f.name})).collect::<Vec<_>>(),
        "self": me.map(|m| {
            let (av, _) = availability(s, &m.id, &m.availability);
            json!({"id": m.id, "x": m.x, "y": m.y, "zoneId": m.zone_id, "availability": av, "message": ""})
        }),
        "zones": map.zones.values().filter(|z| z.width > 0.0 && z.height > 0.0).map(|z| json!({
            "id": z.id, "name": z.name, "x": z.x, "y": z.y, "w": z.width, "h": z.height, "open": z.open,
        })).collect::<Vec<_>>(),
        "people": people,
        "audio": call.joined && call.mic,
        "video": false,
        "earshot": if call.joined {
            map.in_earshot().iter().map(|a| a.id.clone()).collect::<Vec<_>>()
        } else {
            Vec::new()
        },
        "inCall": call.joined,
        "call": if (call.joined || call.handed_off) && s.call_credentials().is_some() {
            json!({"roomName": call_room_name(s), "peers": call_peers(s)})
        } else {
            Value::Null
        },
    })
}

/// `window.__kumo.census()`: everyone in the space, Floors and Zone names, to seed the mirror.
pub fn page_census(s: &SpaceState) -> Value {
    let census: serde_json::Map<String, Value> = s
        .people
        .values()
        .map(|p| {
            (
                p.key.clone(),
                json!({
                    "firebaseUid": p.uid, "name": p.name, "avatarUrl": p.avatar_url,
                    "userStatus": {"availability": p.availability, "setBy": if p.idle { "idle" } else { "user" }},
                    "zoneId": p.zone_id, "roomName": p.floor_id,
                }),
            )
        })
        .collect();
    let mut zones = serde_json::Map::new();
    for z in s.zones.values() {
        zones.insert(z.zone_id.clone(), Value::from(z.name.clone()));
    }
    for z in s.map.zones.values() {
        zones.insert(z.id.clone(), Value::from(z.name.clone()));
    }
    json!({
        "census": census,
        "floors": s.map.floors.iter().map(|f| json!({"id": f.id, "name": f.name})).collect::<Vec<_>>(),
        "zones": zones,
    })
}

/// An avatar's Firebase uid; entity frames often leave it out and the census has it.
pub fn uid_of(s: &SpaceState, a: &kumo_core::space::Avatar) -> String {
    if !a.uid.is_empty() {
        return a.uid.clone();
    }
    s.person_by_key(&a.id)
        .map(|p| p.uid.clone())
        .unwrap_or_default()
}

/// Firebase uids of the people a Nearby message reaches, as the web client lists them.
fn participants(s: &SpaceState) -> Vec<String> {
    let mut ids: Vec<String> = s
        .map
        .in_earshot()
        .iter()
        .map(|a| uid_of(s, a))
        .filter(|u| !u.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// `window.__kumo.nearby()`.
pub fn page_nearby(s: &SpaceState, log: &[NearbyLine]) -> Value {
    let map = &s.map;
    let Some(me) = map.me() else {
        return Value::Null;
    };
    let zone_name = me
        .zone_id
        .as_ref()
        .and_then(|z| map.zones.get(z))
        .map(|z| z.name.clone());
    json!({
        "selfId": me.id,
        "floorId": map.current_floor_id(),
        "zoneId": me.zone_id,
        "zoneName": zone_name,
        "participantIds": participants(s),
        "messages": log.iter().map(|m| json!({
            "id": m.id, "senderId": m.sender_id, "senderName": m.sender_name,
            "message": m.text, "zoneId": m.zone_id, "at": m.at_ms,
        })).collect::<Vec<_>>(),
    })
}

/// `window.__kumo.home()`.
pub fn page_home(s: &SpaceState) -> Value {
    let uid = s
        .self_uid
        .clone()
        .or_else(|| s.map.me().map(|m| m.uid.clone()))
        .unwrap_or_default();
    match s.map.spawn_homes.get(&uid) {
        Some(h) => json!({
            "roomId": h.floor_id, "x": h.x, "y": h.y,
            "currentFloor": s.map.current_floor_id(),
        }),
        None => Value::Null,
    }
}

/// `window.__kumo.personOf(id)`: census keys and Firebase uids both name a person.
pub fn page_person_of(s: &SpaceState, id: &str) -> Value {
    match s.person(id) {
        Some(p) => json!({"uid": p.uid, "name": p.name}),
        None => Value::Null,
    }
}

/// The arguments of `window.__kumo.<fn>(a, b)`, which the Relay writes as JSON literals.
fn call_args(expression: &str, function: &str) -> Option<Vec<Value>> {
    let rest = expression.strip_prefix(&format!("window.__kumo.{function}("))?;
    let inner = rest.strip_suffix(')')?;
    serde_json::from_str::<Vec<Value>>(&format!("[{inner}]")).ok()
}

/// The space and account a bundled Relay was started for.
#[derive(Clone)]
pub struct RelayOwner {
    pub space: String,
    pub uid: String,
}

impl RelayOwner {
    /// The Relay's phones and agents may only reach the space and account they were paired for.
    pub fn check(&self, backend: &Backend) -> anyhow::Result<()> {
        let space = backend.space_name().unwrap_or_default();
        let uid = backend.session().map(|s| s.uid).unwrap_or_default();
        if space.eq_ignore_ascii_case(&self.space) && uid == self.uid {
            Ok(())
        } else {
            anyhow::bail!("Kumo has another space or account open")
        }
    }
}

/// Kumo as "the desktop app" for the Relay.
pub struct KumoPage {
    backend: Weak<Backend>,
    owner: RelayOwner,
}

impl KumoPage {
    pub fn new(backend: Weak<Backend>, owner: RelayOwner) -> Self {
        Self { backend, owner }
    }

    pub(crate) fn answer(&self, expression: &str) -> anyhow::Result<Value> {
        let backend = self
            .backend
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("Kumo is closing"))?;
        self.owner.check(&backend)?;
        let snapshot = || backend.space_snapshot_quiet();
        let e = expression.trim();
        // page.js itself: there is nothing to inject.
        if e.starts_with("(() =>") {
            return Ok(Value::Bool(true));
        }
        let value = match e {
            "window.__kumo.state()" => snapshot()
                .map(|s| page_state(&s, PageCall::of(&backend.calls)))
                .unwrap_or(Value::Null),
            "window.__kumo.census()" => snapshot().map(|s| page_census(&s)).unwrap_or(Value::Null),
            "window.__kumo.nearby()" => snapshot()
                .map(|s| page_nearby(&s, &backend.nearby.snapshot()))
                .unwrap_or(Value::Null),
            "window.__kumo.home()" => snapshot().map(|s| page_home(&s)).unwrap_or(Value::Null),
            "window.__kumo.call()" => snapshot().map(|s| page_call(&s)).unwrap_or(Value::Null),
            // As page.js: a phone can take the call while there is one to take.
            "window.__kumo.handoff()" => {
                let callable = snapshot().is_some_and(|s| s.call_credentials().is_some());
                if callable {
                    backend.calls.hand_off();
                    backend.notify(crate::backend::Event::CallChanged);
                }
                Value::Bool(callable)
            }
            "window.__kumo.reclaim()" => {
                let had = backend.calls.reclaim();
                if had {
                    // Joins again on the office update, when calls are on.
                    backend.notify(crate::backend::Event::SpaceChanged);
                }
                Value::Bool(had)
            }
            "window.__kumo.broadcastShown()" => Value::Bool(false),
            "location.pathname" => {
                Value::from(format!("/{}", backend.space_name().unwrap_or_default()))
            }
            _ => return self.call(&backend, e),
        };
        Ok(value)
    }

    fn call(&self, backend: &Backend, e: &str) -> anyhow::Result<Value> {
        if let Some(args) = call_args(e, "send") {
            let frame = args.first().and_then(Value::as_str).unwrap_or_default();
            return Ok(Value::Bool(send_frame(backend, frame)));
        }
        if let Some(args) = call_args(e, "sendNearby") {
            let frame = args.first().and_then(Value::as_str).unwrap_or_default();
            let floor = args.get(1).and_then(Value::as_str);
            let Some(s) = backend.space_snapshot_quiet() else {
                return Ok(Value::Bool(false));
            };
            // The page refuses when the people nearby changed since the phone looked.
            let data = serde_json::from_str::<Value>(frame).unwrap_or_default()["data"].clone();
            let mut wanted: Vec<String> = data["participantIds"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            wanted.sort();
            let me = s.map.me();
            if floor != s.map.current_floor_id()
                || data["zoneId"].as_str() != me.and_then(|m| m.zone_id.as_deref())
                || wanted != participants(&s)
            {
                return Ok(Value::from("moved"));
            }
            let sent = send_frame(backend, frame);
            if sent && let Some(me) = me {
                backend.nearby.push(NearbyLine {
                    id: String::new(),
                    sender_id: me.id.clone(),
                    sender_name: me.name.clone(),
                    text: data["message"].as_str().unwrap_or_default().to_string(),
                    zone_id: me.zone_id.clone(),
                    at_ms: kumo_core::platform::now_ms() as i64,
                });
            }
            return Ok(Value::Bool(sent));
        }
        if let Some(args) = call_args(e, "media") {
            if !backend.calls.active() {
                return Ok(Value::Bool(false));
            }
            if let Some(audio) = args.first().and_then(Value::as_bool) {
                backend.calls.set_mic(audio);
            }
            return Ok(Value::Bool(true));
        }
        if let Some(args) = call_args(e, "personOf") {
            let id = args.first().and_then(Value::as_str).unwrap_or_default();
            return Ok(backend
                .space_snapshot_quiet()
                .map(|s| page_person_of(&s, id))
                .unwrap_or(Value::Null));
        }
        anyhow::bail!(
            "Kumo does not answer this page call: {}",
            e.chars().take(60).collect::<String>()
        )
    }
}

fn moves_you(op: &ClientOp) -> bool {
    use kumo_core::ws::Command;
    match op {
        ClientOp::Join(j) => j.room_name.is_some(),
        ClientOp::Command(c) => matches!(
            c,
            Command::Destination(_)
                | Command::NavigateToZone { .. }
                | Command::NavigateToUser { .. }
                | Command::FollowUser { .. }
                | Command::North { .. }
                | Command::South { .. }
                | Command::East { .. }
                | Command::West { .. }
        ),
        _ => false,
    }
}

fn send_frame(backend: &Backend, frame: &str) -> bool {
    match serde_json::from_str::<ClientOp>(frame) {
        Ok(op) if backend.space_connected() => {
            if moves_you(&op) {
                backend
                    .remote_moves
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            backend.send(op);
            true
        }
        _ => false,
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl DevTools for KumoPage {
    fn attach(&self) -> BoxFuture<'_, anyhow::Result<PageEvents>> {
        Box::pin(async move {
            let backend = self
                .backend
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("Kumo is closing"))?;
            self.owner.check(&backend)?;
            let mut frames = backend
                .tap_office()
                .ok_or_else(|| anyhow::anyhow!("Kumo is not in a space yet"))?;
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(frame) = frames.recv().await {
                    if tx.send(PageEvent::OfficeFrame(frame)).is_err() {
                        break;
                    }
                }
            });
            Ok(rx)
        })
    }

    fn detach(&self) {}

    fn evaluate<'a>(&'a self, expression: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
        Box::pin(async move { self.answer(expression) })
    }

    fn bind_office_socket(&self) -> BoxFuture<'_, anyhow::Result<bool>> {
        Box::pin(async move {
            Ok(self
                .backend
                .upgrade()
                .is_some_and(|b| self.owner.check(&b).is_ok() && b.space_connected()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::desktop::{DesktopState, NearbyRoom};
    use kumo_core::ws::ServerOp;

    fn office() -> SpaceState {
        let mut s = SpaceState {
            connected: true,
            self_uid: Some("u-me".into()),
            ..SpaceState::default()
        };
        let op = |name: &str, data: Value| {
            ServerOp::parse(&json!({"op": name, "data": data}).to_string()).unwrap()
        };
        s.apply(op("config", json!({"uid": "s1", "rooms": [{"id": "f1", "displayName": "Office", "width": 2000, "height": 1000, "audioRange": 400}],
            "spawnHomes": {"u-me": {"roomId": "f1", "x": 100, "y": 200}}})));
        s.apply(op("census", json!({
            "me": {"firebaseUid": "u-me", "name": "Me", "userStatus": {"availability": "available"}, "zoneId": "z1", "roomName": "f1"},
            "amy": {"firebaseUid": "u-amy", "name": "Amy", "userStatus": {"availability": "away"}, "zoneId": "z1", "roomName": "f1"}
        })));
        s.apply(op("zones", json!({"created": {"z1": {"id": "z1", "displayName": "Rose", "x": 0, "y": 0, "width": 600, "height": 400}}})));
        s.apply(op("entities", json!([
            {"id": "me", "type": "user", "self": true, "x": 100, "y": 100, "zoneId": "z1", "roomName": "f1", "name": "Me"},
            {"id": "amy", "type": "user", "x": 150, "y": 120, "zoneId": "z1", "roomName": "f1", "name": "Amy"}
        ])));
        s
    }

    #[test]
    fn the_relay_reads_kumos_state_as_the_desktop_app_s() {
        let s = office();
        let state = DesktopState::from_page(page_state(&s, PageCall::default()))
            .expect("parses like page.js output");
        assert_eq!(state.floor_id.as_deref(), Some("f1"));
        assert_eq!(state.people.len(), 2);
        assert!(state.people.iter().any(|p| p.is_self));
        let amy = state.people.iter().find(|p| p.name == "Amy").unwrap();
        assert_eq!(
            amy.availability.map(|a| a.as_str()),
            Some("away"),
            "from the census"
        );
    }

    #[test]
    fn the_phone_sees_kumo_s_call_and_can_take_it_over() {
        let mut s = office();
        assert_eq!(page_call(&s), Value::Null, "no credentials yet");
        s.apply(
            ServerOp::parse(
                r#"{"op":"room","data":{"roomName":"f1","dailyUrl":"https://k.daily.co/r","dailyToken":"t"}}"#,
            )
            .unwrap(),
        );
        let call = page_call(&s);
        assert_eq!(call["url"], "https://k.daily.co/r");
        assert_eq!(call["selfId"], "me");
        assert_eq!(call["peers"], json!(["amy"]));
        assert_eq!(call["roomName"], "Rose");

        let out = DesktopState::from_page(page_state(&s, PageCall::default())).unwrap();
        assert!(
            !out.in_call && out.call.is_none(),
            "not joined: nothing to show"
        );

        let joined = PageCall {
            joined: true,
            mic: true,
            handed_off: false,
        };
        let state = DesktopState::from_page(page_state(&s, joined)).unwrap();
        assert!(state.in_call && state.audio);
        assert_eq!(state.earshot, ["amy"]);
        assert_eq!(state.call.unwrap().peers, ["amy"]);

        let handed = PageCall {
            handed_off: true,
            ..PageCall::default()
        };
        let state = DesktopState::from_page(page_state(&s, handed)).unwrap();
        assert!(!state.in_call, "Kumo left the call to the phone");
        assert_eq!(state.call.unwrap().room_name, "Rose");
    }

    #[test]
    fn nearby_chat_and_home_answer_like_the_page() {
        let s = office();
        let log = NearbyLog::default();
        log.record(
            SessionChat::Nearby,
            "amy",
            Some("Amy"),
            "hi",
            Some("z1".into()),
        );
        log.record(SessionChat::Public, "amy", Some("Amy"), "everyone", None);
        let room = NearbyRoom::from_page(page_nearby(&s, &log.snapshot())).unwrap();
        assert_eq!(room.floor_id(), Some("f1"));
        let out = room.outgoing("hello");
        assert!(
            out.to_frame().contains("u-amy"),
            "a message reaches the people in earshot"
        );
        let chat = room.chat();
        assert_eq!(chat.messages.len(), 1, "only Nearby Chat");
        assert_eq!(page_home(&s)["roomId"], "f1");
        assert_eq!(page_person_of(&s, "u-amy")["name"], "Amy");
        let census = page_census(&s);
        assert_eq!(census["zones"]["z1"], "Rose");
        assert_eq!(census["census"]["amy"]["firebaseUid"], "u-amy");
    }

    #[test]
    fn reads_the_relay_s_call_arguments() {
        let frame = ClientOp::Nudge {
            user_id: "amy".into(),
        }
        .to_frame();
        let e = format!("window.__kumo.send({})", Value::String(frame.clone()));
        assert_eq!(call_args(&e, "send").unwrap()[0], Value::String(frame));
        let e = "window.__kumo.sendNearby(\"{}\", \"f1\")";
        assert_eq!(call_args(e, "sendNearby").unwrap()[1], "f1");
        assert_eq!(
            call_args("window.__kumo.media(true, null)", "media").unwrap()[1],
            Value::Null
        );
        assert!(call_args("window.__kumo.state()", "send").is_none());
    }
}
