use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use web_time::Instant;

use serde_json::Value;
use tokio::sync::mpsc;

use super::floor::FloorMap;
use super::socket::{SpaceConnection, SpaceEvent};
use crate::Auth;
use crate::admin::SpaceSettings;
use crate::calendar::{CalendarEvent, CensusCalendarEvent};
use crate::call::{CallZone, Credentials, Mate};
use crate::chat::notifications::{MyStatus, StatusSignals};
use crate::config::KumoConfig;
use crate::desktop::Presence;
use crate::profile::UserProfile;
use crate::ws::{
    BroadcastStarted, ClientOp, Command, ConnectParams, JoinData, OfficeNotification, Platform,
    ServerOp, TeleportTarget, UserStatus,
};

const KNOCK_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub zone_id: String,
    pub floor_id: String,
    pub name: String,
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub key: String,
    pub uid: String,
    pub name: String,
    pub avatar_url: String,
    pub availability: String,
    /// Since when (ms since the epoch) `availability` holds: the server's time, else when this
    /// client saw it change; `None` while unknown.
    pub availability_since: Option<i64>,
    /// The status message ("lunch"), empty when none.
    pub status_message: String,
    pub idle: bool,
    pub zone_id: Option<String>,
    pub floor_id: Option<String>,
    pub is_self: bool,
    /// Waiting at the door to be let into the space (`connectionStatus: pendingApproval`).
    pub pending: bool,
    /// The meeting they are in now.
    pub calendar_event: Option<CensusCalendarEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinPlace {
    pub floor_id: String,
    pub zone_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCredentials {
    pub daily_url: String,
    pub daily_token: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpaceState {
    pub connected: bool,
    /// Counts the connections of this session: a new one is a reconnect, even to a UI that
    /// never saw the disconnected state in between (a sleeping Mac's dark wakes).
    pub connection: u64,
    /// The `x`, `y` this connection's `reconnectAs` asked for (position log).
    pub reconnect_spot: Option<(f64, f64)>,
    /// How the connections before this one ended (position log).
    pub previous_close: String,
    pub space_uid: String,
    pub zones: HashMap<String, Zone>,
    pub people: HashMap<String, Person>,
    pub self_key: Option<String>,
    /// Known from sign-in, before (or without) a self entry in the census.
    pub self_uid: Option<String>,
    pub self_zone_id: Option<String>,
    pub self_floor_id: Option<String>,
    pub call: Option<CallCredentials>,
    pub recent_knocks: HashMap<String, Instant>,
    /// The current Floor with positions; filled only on the web protocol (`Platform::Web`).
    pub map: FloorMap,
    /// Everyone's events of today (`sharedCalendar`), by Firebase uid.
    pub shared_calendar: Arc<HashMap<String, Vec<CalendarEvent>>>,
    /// Profile fields (`userProfiles`), by Firebase uid.
    pub profiles: Arc<HashMap<String, UserProfile>>,
    /// Space roles from the `config` (`userRoles`), by Firebase uid.
    pub roles: Arc<HashMap<String, String>>,
    pub owner_id: Option<String>,
    /// Settings and Privacy, from the `config`.
    pub settings: SpaceSettings,
    /// Broadcasts on now (`broadcastStarted` until `broadcastEnded`). Their media goes over
    /// Agora, not the Floor's Daily call.
    pub broadcasts: Vec<ActiveBroadcast>,
}

/// A Broadcast or a presentation to the whole Floor (or space): the web client's "stage".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveBroadcast {
    pub id: String,
    pub kind: BroadcastKind,
    /// Census key of whoever started it.
    pub host_id: String,
    /// Census keys of the people on it (the host included).
    pub presenter_ids: Vec<String>,
    /// `room` (the Floor) or `space`.
    pub range: Option<String>,
    /// The Agora channel its media is on, when `broadcastStarted` gave one.
    pub media: Option<AgoraChannel>,
}

/// An Agora channel to watch as audience (`appId`, `channel`, `token` of `broadcastStarted`).
#[derive(Clone, PartialEq, Eq)]
pub struct AgoraChannel {
    pub app_id: String,
    pub channel: String,
    /// Never logged ([`Debug`] leaves out all three).
    pub token: String,
}

impl std::fmt::Debug for AgoraChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgoraChannel").finish_non_exhaustive()
    }
}

impl SpaceState {
    pub fn me(&self) -> Option<&Person> {
        self.people.values().find(|p| p.is_self)
    }

    /// Any device session of the signed-in account, not only this connection.
    pub fn is_mine(&self, p: &Person) -> bool {
        p.is_self
            || (!p.uid.is_empty() && self.self_uid.as_deref() == Some(p.uid.as_str()))
            || self.is_me(&p.key)
    }

    pub fn my_status(&self) -> MyStatus {
        let me = self.me();
        MyStatus::of(StatusSignals {
            known: self.connected && me.is_some(),
            availability: me.and_then(|p| p.availability.parse().ok()),
            idle: me.is_some_and(|p| p.idle),
        })
    }

    /// The signed-in user's role in this space (`owner`, `admin`, `member`, `guest`…).
    pub fn my_role(&self) -> Option<&str> {
        let uid = self.self_uid.as_deref()?;
        if self.owner_id.as_deref() == Some(uid) {
            return Some("owner");
        }
        self.roles.get(uid).map(String::as_str)
    }

    /// People waiting to be let in, by name.
    pub fn pending(&self) -> Vec<&Person> {
        let mut list: Vec<&Person> = self.people.values().filter(|p| p.pending).collect();
        list.sort_by_key(|p| p.name.to_lowercase());
        list
    }

    pub fn person_by_key(&self, key: &str) -> Option<&Person> {
        self.people.get(key)
    }

    pub fn zone_mates(&self) -> Vec<String> {
        let Some(zone) = &self.self_zone_id else {
            return Vec::new();
        };
        self.people
            .values()
            .filter(|p| !p.is_self && p.zone_id.as_ref() == Some(zone))
            .map(|p| p.key.clone())
            .collect()
    }

    pub fn person_by_uid(&self, uid: &str) -> Option<&Person> {
        self.people.values().find(|p| p.uid == uid)
    }

    pub fn call_credentials(&self) -> Option<Credentials> {
        self.call.as_ref().map(|c| Credentials {
            url: c.daily_url.clone(),
            token: c.daily_token.clone(),
        })
    }

    pub fn call_zone(&self) -> CallZone {
        let mate = |p: &Person| Mate {
            key: p.key.clone(),
            name: p.name.clone(),
            avatar: p.avatar_url.clone(),
            presence: Presence::of(p.availability.parse().ok(), false),
        };
        CallZone {
            room_name: self
                .self_zone_id
                .as_ref()
                .and_then(|z| self.zones.get(z))
                .map(|z| z.name.clone())
                .unwrap_or_default(),
            me: self.me().map(mate),
            mates: self
                .zone_mates()
                .iter()
                .filter_map(|key| self.people.get(key))
                .map(mate)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BroadcastKind {
    Camera,
    Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionChat {
    Public,
    Nearby,
    Private,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SpaceUpdate {
    Changed,
    Call(Option<CallCredentials>),
    Sound {
        data: Value,
        sender_name: Option<String>,
    },
    Broadcast {
        kind: BroadcastKind,
        host_id: String,
        sender_name: Option<String>,
    },
    SessionMessage {
        chat: SessionChat,
        sender_id: String,
        sender_name: Option<String>,
        text: String,
    },
    FloorEntry {
        message: String,
    },
    /// Someone asks you to follow them (`notification` `requestFollow`).
    FollowRequest {
        requester_id: String,
        sender_name: Option<String>,
    },
    /// Someone asks to be let into the space (admins answer).
    AccessRequest {
        key: String,
        name: String,
    },
    Notice(String),
    /// A host turned your microphone off (`hostMute`); also sent when you enter a room that
    /// mutes people on entering **(inferred: the web client has no other mute-on-enter code)**.
    HostMuted,
    /// Someone near you opened a furniture app for everyone (`openApp`).
    OpenApp {
        furniture_id: String,
    },
    /// Pointers on presentations you joined (`cursorPositionV2`).
    Cursors(Vec<super::pointer::CursorUpdate>),
    /// An emoji stamped on a presentation you joined.
    Stamp(super::pointer::Stamp),
    Error {
        code: String,
        message: String,
    },
}

impl SpaceUpdate {
    pub fn unnamed_sender(&self) -> Vec<String> {
        match self {
            SpaceUpdate::Sound {
                data,
                sender_name: None,
            } => sender_ids(data).map(String::from).collect(),
            SpaceUpdate::Broadcast {
                host_id,
                sender_name: None,
                ..
            } => vec![host_id.clone()],
            SpaceUpdate::SessionMessage {
                sender_id,
                sender_name: None,
                ..
            } => vec![sender_id.clone()],
            _ => Vec::new(),
        }
    }

    pub fn named(mut self, name: Option<String>) -> Self {
        match &mut self {
            SpaceUpdate::Sound { sender_name, .. }
            | SpaceUpdate::Broadcast { sender_name, .. }
            | SpaceUpdate::SessionMessage { sender_name, .. }
                if sender_name.is_none() =>
            {
                *sender_name = name;
            }
            _ => {}
        }
        self
    }
}

pub const SENDER_KEYS: &[&str] = &[
    "senderId",
    "fromUserId",
    "sourceUserId",
    "userId",
    "firebaseUid",
    "senderFirebaseUid",
    "entityId",
];

pub trait SpaceListener: crate::platform::MaybeSend + crate::platform::MaybeSync {
    fn on_space(&self, update: SpaceUpdate);
}

pub struct SpaceSessionParams {
    pub auth: Arc<Auth>,
    pub config: KumoConfig,
    pub space_name: String,
    pub platform: Platform,
    pub time_zone: String,
    pub listener: Arc<dyn SpaceListener>,
    /// Joining through an invite link: the invitation's id, sent on the socket and on every
    /// `join` ([`crate::invite`]).
    pub invite_token: Option<String>,
    /// A guest's name (`name` on the socket).
    pub guest_name: Option<String>,
}

type FrameTap = Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>;

pub struct SpaceSession {
    state: Arc<Mutex<SpaceState>>,
    tap: FrameTap,
    commands: mpsc::UnboundedSender<ClientOp>,
    task: crate::platform::Task,
    space_name: String,
}

impl SpaceSession {
    pub fn start(params: SpaceSessionParams) -> Self {
        let state = Arc::new(Mutex::new(SpaceState::default()));
        let (tx, rx) = mpsc::unbounded_channel();
        let space_name = params.space_name.clone();
        let tap: FrameTap = Arc::default();
        let task = crate::platform::spawn(run(params, state.clone(), rx, tap.clone()));
        Self {
            state,
            tap,
            commands: tx,
            task,
            space_name,
        }
    }

    pub fn space_name(&self) -> &str {
        &self.space_name
    }

    pub fn snapshot(&self) -> SpaceState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn join_zone(&self, floor_id: &str, zone_id: &str) {
        let _ = self.commands.send(zone_join(floor_id, zone_id, None));
    }

    pub fn join_zone_with_password(&self, floor_id: &str, zone_id: &str, password: &str) {
        let _ = self
            .commands
            .send(zone_join(floor_id, zone_id, Some(password)));
    }

    pub fn join_person(&self, id: &str) -> Option<JoinPlace> {
        let (place, op) = self.snapshot().join_person_target(id)?;
        self.commands.send(op).ok().map(|_| place)
    }

    pub fn leave(&self) {
        let _ = self.commands.send(ClientOp::leave());
    }

    pub fn refresh_daily_token(&self) {
        let _ = self.commands.send(ClientOp::RefreshDailyToken);
    }

    /// The raw incoming Office frames from now on (including after reconnects). One tap at a
    /// time: a new one replaces the old.
    pub fn tap_frames(&self) -> mpsc::UnboundedReceiver<String> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut t) = self.tap.lock() {
            *t = Some(tx);
        }
        rx
    }

    /// Any other op (walking, status, nudge, emote, Nearby Chat). Dropped while disconnected.
    pub fn send(&self, op: ClientOp) {
        let _ = self.commands.send(op);
    }

    pub fn stop(self) {
        let _ = self.commands.send(ClientOp::leave());
        let task = self.task;
        crate::platform::spawn(async move {
            crate::platform::time::sleep(Duration::from_millis(500)).await;
            task.abort();
        });
    }
}

async fn run(
    params: SpaceSessionParams,
    state: Arc<Mutex<SpaceState>>,
    mut commands: mpsc::UnboundedReceiver<ClientOp>,
    tap: FrameTap,
) {
    let mut attempt: u32 = 0;
    let mut reconnect_as: Option<String> = None;
    let mut silent_closes: u32 = 0;
    let mut connection: u64 = 0;
    let mut previous_close = String::new();
    loop {
        let id_token = params.auth.id_token().await;
        if let Err(e) = &id_token {
            note(&mut previous_close, format!("no id token ({e})"));
        }
        if let Ok(id_token) = id_token {
            let self_uid = params.auth.uid().await.ok();
            let connect = ConnectParams {
                ws_base_url: params.config.ws_base_url.clone(),
                space_name: params.space_name.clone(),
                id_token,
                time_zone: if params.time_zone.is_empty() {
                    "UTC".into()
                } else {
                    params.time_zone.clone()
                },
                platform: params.platform,
                reconnect_as: reconnect_as.clone(),
                invite_token: params.invite_token.clone(),
                name: params.guest_name.clone(),
            };
            let conn = SpaceConnection::connect(&connect).await;
            if let Err(e) = &conn {
                note(&mut previous_close, format!("connect failed ({e})"));
            }
            if let Ok(mut conn) = conn {
                conn.tap(tap.lock().ok().and_then(|t| t.clone()));
                attempt = 0;
                connection += 1;
                update(&state, |s| {
                    *s = SpaceState {
                        connected: true,
                        connection,
                        reconnect_spot: reconnect_as.as_deref().and_then(entity_spot),
                        previous_close: std::mem::take(&mut previous_close),
                        self_uid,
                        ..SpaceState::default()
                    }
                });
                params.listener.on_space(SpaceUpdate::Changed);
                let mut heard = false;
                let mut ended = "stream ended".to_string();
                let mut strayed = false;
                let stray_at = test_stray().map(|d| web_time::Instant::now() + d);
                loop {
                    let stray =
                        stray_at.map(|at| at.saturating_duration_since(web_time::Instant::now()));
                    tokio::select! {
                        _ = crate::platform::time::sleep(stray.unwrap_or_default()), if stray.is_some() => {
                            strayed = true;
                            reconnect_as = conn.self_entity().and_then(|e| {
                                let mut v: Value = serde_json::from_str(&e).ok()?;
                                v.as_object_mut()?.remove("x");
                                v.as_object_mut()?.remove("y");
                                Some(v.to_string())
                            });
                            // Dropped without a close, as by a computer going to sleep.
                            break;
                        }
                        event = conn.next_event() => {
                            let Some(event) = event else { break };
                            match event {
                                SpaceEvent::Op(op) => {
                                    heard = true;
                                    apply(&state, op, &params.listener);
                                }
                                SpaceEvent::Malformed(_) => {}
                                SpaceEvent::Closed { banned, code } => {
                                    ended = code.map_or("closed without a code".into(), |c| format!("closed {c}"));
                                    if banned {
                                        params.listener.on_space(SpaceUpdate::Error {
                                            code: "BANNED".into(),
                                            message: "You cannot join this space".into(),
                                        });
                                        return;
                                    }
                                    break;
                                }
                            }
                        }
                        cmd = commands.recv() => {
                            let Some(mut cmd) = cmd else {
                                conn.close().await;
                                return;
                            };
                            if let ClientOp::Join(join) = &mut cmd
                                && join.room_name.is_some()
                                && join.invite_token.is_none()
                            {
                                join.invite_token = params.invite_token.clone();
                            }
                            if conn.send(&cmd).await.is_err() {
                                ended = "send failed".into();
                                break;
                            }
                        }
                    }
                }
                if strayed {
                    note(&mut previous_close, "KUMO_TEST_STRAY".into());
                    attempt = 0;
                    continue;
                }
                silent_closes = if heard { 0 } else { silent_closes + 1 };
                reconnect_as = after_connection(
                    reconnect_as,
                    silent_closes,
                    conn.saw_entities().then(|| conn.self_entity()),
                );
                note(
                    &mut previous_close,
                    format!(
                        "{ended}, heard {heard}, silent closes {silent_closes}, next reconnectAs at {:?}",
                        reconnect_as.as_deref().and_then(entity_spot)
                    ),
                );
            }
        }
        update(&state, |s| {
            s.connected = false;
            s.call = None;
        });
        params.listener.on_space(SpaceUpdate::Call(None));
        params.listener.on_space(SpaceUpdate::Changed);
        attempt += 1;
        crate::platform::time::sleep(Duration::from_secs((1u64 << attempt.min(5)).min(30))).await;
    }
}

/// `KUMO_TEST_STRAY=<seconds>`: ends each connection after that long and reconnects without
/// `x`/`y`, which the server places at 0,0.
fn test_stray() -> Option<Duration> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs: u64 = std::env::var("KUMO_TEST_STRAY").ok()?.parse().ok()?;
        Some(Duration::from_secs(secs))
    }
    #[cfg(target_arch = "wasm32")]
    None
}

fn note(previous_close: &mut String, line: String) {
    // Connects that keep failing through a night must not grow it without end.
    if previous_close.len() < 2000 {
        previous_close.push_str(&line);
        previous_close.push_str("; ");
    }
}

fn entity_spot(entity: &str) -> Option<(f64, f64)> {
    let v: Value = serde_json::from_str(entity).ok()?;
    Some((v["x"].as_f64()?, v["y"].as_f64()?))
}

/// `silent_closes` includes this connection. `seen` is `None` when no `entities` frame came,
/// and `Some(None)` after leaving the Floor.
fn after_connection(
    before: Option<String>,
    silent_closes: u32,
    seen: Option<Option<String>>,
) -> Option<String> {
    match silent_closes {
        0 => seen.unwrap_or(before),
        // A computer going to sleep right after the socket opened: the next try still comes
        // back where you stood.
        1 => before,
        // A refused `reconnectAs` must not block reconnecting.
        _ => None,
    }
}

fn zone_join(floor_id: &str, zone_id: &str, password: Option<&str>) -> ClientOp {
    ClientOp::Join(JoinData {
        room_name: Some(floor_id.to_string()),
        teleport_target: Some(TeleportTarget::Zone {
            zone_id: zone_id.to_string(),
        }),
        destination: None,
        password: password.map(String::from),
        invite_token: None,
    })
}

fn update(state: &Mutex<SpaceState>, f: impl FnOnce(&mut SpaceState)) {
    if let Ok(mut s) = state.lock() {
        f(&mut s);
    }
}

fn apply(state: &Mutex<SpaceState>, op: ServerOp, listener: &Arc<dyn SpaceListener>) {
    let updates = state.lock().map(|mut s| s.apply(op)).unwrap_or_default();
    for update in updates {
        listener.on_space(update);
    }
}

pub fn sender_ids(data: &Value) -> impl Iterator<Item = &str> {
    SENDER_KEYS.iter().filter_map(|k| data[*k].as_str())
}

impl SpaceState {
    pub fn sender(&self, data: &Value) -> Option<&Person> {
        sender_ids(data).find_map(|id| self.person(id))
    }

    pub fn person(&self, id: &str) -> Option<&Person> {
        self.people.get(id).or_else(|| self.person_by_uid(id))
    }

    /// The phone only joins people in a room: it hears only its own zone, and the official
    /// mobile app refuses the common area too.
    pub fn join_person_target(&self, id: &str) -> Option<(JoinPlace, ClientOp)> {
        let person = self.join_candidate(id, true)?;
        if self.is_mine(person) {
            return None;
        }
        let place = JoinPlace {
            floor_id: person.floor_id.clone()?,
            zone_id: person.zone_id.clone()?,
        };
        let op = zone_join(&place.floor_id, &place.zone_id, None);
        Some((place, op))
    }

    /// The desktop app has an avatar, so it walks to the person, entering their floor first as
    /// the web client does before `navigateToZone`.
    pub fn join_person_op(&self, id: &str, my_floor: Option<&str>) -> Option<Vec<ClientOp>> {
        let person = self.join_candidate(id, false)?;
        let floor = person.floor_id.clone()?;
        if self.is_mine(person) {
            return None;
        }
        let walk = ClientOp::Command(Command::NavigateToUser {
            user_id: person.key.clone(),
        });
        if my_floor == Some(floor.as_str()) {
            return Some(vec![walk]);
        }
        let enter = ClientOp::Join(JoinData {
            room_name: Some(floor),
            ..JoinData::default()
        });
        Some(vec![enter, walk])
    }

    /// Search lists every device session, so a tapped one stands for the same account's other
    /// sessions: the phone wants the one in a room, the desktop the one it was asked for.
    fn join_candidate(&self, id: &str, room_first: bool) -> Option<&Person> {
        let tapped = self.people.get(id);
        let uid = tapped.map_or(id, |p| p.uid.as_str());
        if uid.is_empty() {
            return tapped.filter(|p| p.floor_id.is_some());
        }
        let rank = |p: &Person| {
            let (in_room, is_tapped) = (p.zone_id.is_some(), p.key == id);
            if room_first {
                (in_room, is_tapped)
            } else {
                (is_tapped, in_room)
            }
        };
        self.people
            .values()
            .filter(|p| p.uid == uid && p.floor_id.is_some())
            .max_by(|a, b| (rank(a), &a.key).cmp(&(rank(b), &b.key)))
    }

    pub fn sender_name(&self, data: &Value) -> Option<String> {
        sender_ids(data).find_map(|id| self.name_of(id))
    }

    fn name_of(&self, id: &str) -> Option<String> {
        self.person(id)
            .map(|p| p.name.clone())
            .filter(|n| !n.trim().is_empty())
    }

    pub fn is_me(&self, id: &str) -> bool {
        if self.self_key.as_deref() == Some(id) {
            return true;
        }
        let Some(me) = self.me() else {
            return false;
        };
        me.key == id
            || (!me.uid.is_empty()
                && (me.uid == id || self.person(id).is_some_and(|p| p.uid == me.uid)))
    }

    fn names_me(&self, message: &str) -> bool {
        self.me()
            .map(|me| me.name.trim())
            .is_some_and(|name| !name.is_empty() && message.starts_with(&format!("{name} ")))
    }

    fn first_knock(&mut self, ids: &[&str], now: Instant) -> bool {
        let key = ids
            .iter()
            .find_map(|id| self.person(id).map(|p| p.key.clone()))
            .or_else(|| ids.first().map(|id| id.to_string()))
            .unwrap_or_default();
        self.recent_knocks
            .retain(|_, at| now.saturating_duration_since(*at) < KNOCK_WINDOW);
        if self.recent_knocks.contains_key(&key) {
            return false;
        }
        self.recent_knocks.insert(key, now);
        true
    }

    fn broadcast(&mut self, b: BroadcastStarted) -> Vec<SpaceUpdate> {
        let kind = match b.kind.as_deref() {
            Some("screen") => BroadcastKind::Screen,
            _ => BroadcastKind::Camera,
        };
        let id = b.id.clone().unwrap_or_else(|| b.host_user_id.clone());
        self.broadcasts.retain(|x| x.id != id);
        self.broadcasts.push(ActiveBroadcast {
            id,
            kind,
            host_id: b.host_user_id.clone(),
            presenter_ids: b.presenter_ids.clone(),
            range: b.range.clone(),
            media: match (&b.app_id, &b.channel, &b.token) {
                (Some(app_id), Some(channel), Some(token)) => Some(AgoraChannel {
                    app_id: app_id.clone(),
                    channel: channel.clone(),
                    token: token.clone(),
                }),
                _ => None,
            },
        });
        if self.is_me(&b.host_user_id) || b.presenter_ids.iter().any(|id| self.is_me(id)) {
            return vec![SpaceUpdate::Changed];
        }
        vec![
            SpaceUpdate::Broadcast {
                kind,
                sender_name: self.name_of(&b.host_user_id),
                host_id: b.host_user_id,
            },
            SpaceUpdate::Changed,
        ]
    }

    /// Census keys of the people presenting on camera: the web client turns their Floor voice
    /// down to nothing, since the Broadcast carries it.
    pub fn camera_presenters(&self) -> Vec<&str> {
        self.broadcasts
            .iter()
            .filter(|b| b.kind == BroadcastKind::Camera)
            .flat_map(|b| {
                std::iter::once(b.host_id.as_str())
                    .chain(b.presenter_ids.iter().map(String::as_str))
            })
            .collect()
    }

    fn session_message(
        &self,
        chat: SessionChat,
        sender_id: String,
        sender_name: Option<String>,
        text: String,
    ) -> Vec<SpaceUpdate> {
        if self.is_me(&sender_id) {
            return Vec::new();
        }
        vec![SpaceUpdate::SessionMessage {
            chat,
            sender_name: self
                .name_of(&sender_id)
                .or(sender_name.filter(|n| !n.trim().is_empty())),
            sender_id,
            text,
        }]
    }

    fn notification(&mut self, data: Value, now: Instant) -> Vec<SpaceUpdate> {
        match serde_json::from_value::<OfficeNotification>(data.clone()) {
            Ok(OfficeNotification::Chat {
                range,
                sender_id,
                sender_name,
                message,
            }) => {
                let chat = match range.as_str() {
                    "space" => SessionChat::Public,
                    "nearby" | "room" => SessionChat::Nearby,
                    _ => return Vec::new(),
                };
                self.session_message(chat, sender_id, sender_name, message)
            }
            Ok(OfficeNotification::Private {
                sender_id,
                recipient_id,
                sender_name,
                message,
            }) => {
                if !recipient_id.is_some_and(|r| self.is_me(&r)) {
                    return Vec::new();
                }
                self.session_message(SessionChat::Private, sender_id, sender_name, message)
            }
            Ok(OfficeNotification::DoorKnock { sender_id, .. }) => {
                if sender_id.as_deref().is_some_and(|id| self.is_me(id)) {
                    return Vec::new();
                }
                let mut data = data;
                data["notificationType"] = Value::from("doorKnock");
                self.sound(data, now)
            }
            Ok(OfficeNotification::RequestFollow { requester_id }) => {
                if self.is_me(&requester_id) {
                    return Vec::new();
                }
                vec![SpaceUpdate::FollowRequest {
                    sender_name: self.name_of(&requester_id),
                    requester_id,
                }]
            }
            Ok(OfficeNotification::Nudge { sender_id }) => {
                if sender_id.as_deref().is_some_and(|id| self.is_me(id)) {
                    return Vec::new();
                }
                let mut data = data;
                data["notificationType"] = Value::from("nudge");
                self.sound(data, now)
            }
            _ if data["type"].as_str() == Some("enter") => data["message"]
                .as_str()
                .map(str::trim)
                .filter(|m| !m.is_empty() && !self.names_me(m))
                .map(|m| SpaceUpdate::FloorEntry {
                    message: m.to_string(),
                })
                .into_iter()
                .collect(),
            _ if matches!(
                data["type"].as_str(),
                Some("chat" | "private" | "doorKnock")
            ) =>
            {
                Vec::new()
            }
            _ => data["message"]
                .as_str()
                .filter(|m| !m.contains("nudged you") && !m.contains("knocked on the door"))
                .map(|m| SpaceUpdate::Notice(m.to_string()))
                .into_iter()
                .collect(),
        }
    }

    fn sound(&mut self, data: Value, now: Instant) -> Vec<SpaceUpdate> {
        if data["notificationType"].as_str() == Some("doorKnock") {
            let ids: Vec<String> = sender_ids(&data).map(String::from).collect();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            if !self.first_knock(&ids, now) {
                return Vec::new();
            }
        }
        let sender_name = self.sender_name(&data).or_else(|| {
            data["userName"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .map(String::from)
        });
        vec![SpaceUpdate::Sound { data, sender_name }]
    }

    pub fn apply(&mut self, op: ServerOp) -> Vec<SpaceUpdate> {
        self.apply_at(op, Instant::now())
    }

    pub fn apply_at(&mut self, op: ServerOp, now: Instant) -> Vec<SpaceUpdate> {
        match op {
            ServerOp::Config(v) => {
                self.space_uid = v["uid"].as_str().unwrap_or_default().to_string();
                if let Some(roles) = v["userRoles"].as_object() {
                    self.roles = Arc::new(
                        roles
                            .iter()
                            .filter_map(|(uid, r)| Some((uid.clone(), r.as_str()?.to_string())))
                            .collect(),
                    );
                }
                if let Some(owner) = v["ownerId"].as_str() {
                    self.owner_id = Some(owner.to_string());
                }
                if v["displayName"].is_string() {
                    self.settings = SpaceSettings::from_space(&v);
                }
                if v["rooms"].is_array() {
                    self.map.set_config(&v);
                    return vec![SpaceUpdate::Changed];
                }
                Vec::new()
            }
            ServerOp::Zones(delta) => {
                self.map.apply_zones(&delta);
                let floor = self.self_floor_id.clone().unwrap_or_default();
                for z in self.map.zones.values() {
                    self.zones.insert(
                        z.id.clone(),
                        Zone {
                            zone_id: z.id.clone(),
                            floor_id: floor.clone(),
                            name: z.name.clone(),
                            open: z.open,
                        },
                    );
                }
                vec![SpaceUpdate::Changed]
            }
            ServerOp::Furniture(data) => {
                self.map.set_furniture(&data);
                vec![SpaceUpdate::Changed]
            }
            ServerOp::Census(map) => {
                let mut updates = vec![SpaceUpdate::Changed];
                for (key, user) in map {
                    match user {
                        Some(u) => {
                            let existing = self.people.get(&key).cloned();
                            let census_self = u.is_self.unwrap_or(false);
                            let person = Person {
                                key: key.clone(),
                                uid: u
                                    .firebase_uid
                                    .or(existing.as_ref().map(|e| e.uid.clone()))
                                    .unwrap_or_default(),
                                name: u
                                    .name
                                    .or(existing.as_ref().map(|e| e.name.clone()))
                                    .unwrap_or_default(),
                                avatar_url: u
                                    .avatar_url
                                    .or(existing.as_ref().map(|e| e.avatar_url.clone()))
                                    .unwrap_or_default(),
                                idle: match &u.user_status {
                                    Some(st) => st.idle(),
                                    None => existing.as_ref().is_some_and(|e| e.idle),
                                },
                                status_message: match &u.user_status {
                                    Some(st) => st.message.clone().unwrap_or_default(),
                                    None => existing
                                        .as_ref()
                                        .map(|e| e.status_message.clone())
                                        .unwrap_or_default(),
                                },
                                availability_since: availability_since(
                                    existing.as_ref(),
                                    u.user_status.as_ref(),
                                ),
                                availability: u
                                    .user_status
                                    .and_then(|st| st.availability)
                                    .or(existing.as_ref().map(|e| e.availability.clone()))
                                    .unwrap_or_default(),
                                zone_id: u.zone_id,
                                floor_id: u.room_name,
                                is_self: match &self.self_key {
                                    Some(k) => k == &key,
                                    None => {
                                        census_self || existing.as_ref().is_some_and(|e| e.is_self)
                                    }
                                },
                                pending: u.connection_status.as_deref() == Some("pendingApproval"),
                                calendar_event: u.calendar_event,
                            };
                            if person.pending && !existing.as_ref().is_some_and(|e| e.pending) {
                                updates.push(SpaceUpdate::AccessRequest {
                                    key: key.clone(),
                                    name: person.name.clone(),
                                });
                            }
                            if person.is_self {
                                self.self_zone_id = person.zone_id.clone();
                                self.self_floor_id = person.floor_id.clone();
                            }
                            self.map.fill_from_census(
                                &key,
                                &person.name,
                                &person.avatar_url,
                                &person.availability,
                            );
                            self.people.insert(key, person);
                        }
                        None => {
                            self.people.remove(&key);
                        }
                    }
                }
                updates
            }
            ServerOp::SharedCalendar(v) => {
                self.shared_calendar = Arc::new(
                    v.as_object()
                        .map(|m| {
                            m.iter()
                                .map(|(uid, list)| (uid.clone(), crate::calendar::events_of(list)))
                                .collect()
                        })
                        .unwrap_or_default(),
                );
                vec![SpaceUpdate::Changed]
            }
            ServerOp::UserProfiles(v) => {
                self.profiles = Arc::new(
                    v.as_object()
                        .map(|m| {
                            m.iter()
                                .filter_map(|(uid, p)| {
                                    Some((uid.clone(), serde_json::from_value(p.clone()).ok()?))
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                );
                vec![SpaceUpdate::Changed]
            }
            ServerOp::UpdateUserProfile(v) => {
                let (Some(uid), Ok(profile)) = (
                    v["firebaseUid"].as_str(),
                    serde_json::from_value::<UserProfile>(v.clone()),
                ) else {
                    return Vec::new();
                };
                Arc::make_mut(&mut self.profiles).insert(uid.to_string(), profile);
                vec![SpaceUpdate::Changed]
            }
            ServerOp::Entities(list) => {
                let mut changed = self.map.apply_entities(&list);
                let census: Vec<(String, String, String, String)> = list
                    .iter()
                    .filter_map(|e| self.people.get(&e.id))
                    .map(|p| {
                        (
                            p.key.clone(),
                            p.name.clone(),
                            p.avatar_url.clone(),
                            p.availability.clone(),
                        )
                    })
                    .collect();
                for (key, name, avatar, availability) in census {
                    if self
                        .map
                        .avatars
                        .get(&key)
                        .is_some_and(|a| a.name.is_empty())
                    {
                        self.map
                            .fill_from_census(&key, &name, &avatar, &availability);
                    }
                }
                for e in list.iter().filter(|e| e.is_self && !e.is_deleted) {
                    self.self_key = Some(e.id.clone());
                    self.self_zone_id = e.zone_id.clone();
                    self.self_floor_id = e.room_name.clone();
                    for p in self.people.values_mut() {
                        p.is_self = p.key == e.id;
                    }
                    if let Some(p) = self.people.get_mut(&e.id) {
                        p.zone_id = e.zone_id.clone();
                        p.floor_id = e.room_name.clone();
                    }
                    changed = true;
                }
                if changed {
                    vec![SpaceUpdate::Changed]
                } else {
                    Vec::new()
                }
            }
            ServerOp::SpaceZones(map) => {
                for (zone_id, zone) in map {
                    match zone {
                        Some(z) => {
                            self.zones.insert(
                                zone_id.clone(),
                                Zone {
                                    zone_id,
                                    floor_id: z["roomId"].as_str().unwrap_or_default().to_string(),
                                    name: z["displayName"].as_str().unwrap_or_default().to_string(),
                                    open: z["status"].as_str() != Some("closed"),
                                },
                            );
                        }
                        None => {
                            self.zones.remove(&zone_id);
                        }
                    }
                }
                vec![SpaceUpdate::Changed]
            }
            ServerOp::Room(room) => {
                let creds = match (room.room_name, room.daily_url, room.daily_token) {
                    (Some(_), Some(daily_url), Some(daily_token)) => Some(CallCredentials {
                        daily_url,
                        daily_token,
                    }),
                    _ => None,
                };
                self.call = creds.clone();
                vec![SpaceUpdate::Call(creds), SpaceUpdate::Changed]
            }
            // Kumospace answers `refreshDailyToken` with this frame, not with `room`.
            ServerOp::RefreshDailyToken(fresh) => {
                let (Some(daily_url), Some(daily_token)) = (fresh.daily_url, fresh.daily_token)
                else {
                    return Vec::new();
                };
                let creds = Some(CallCredentials {
                    daily_url,
                    daily_token,
                });
                self.call = creds.clone();
                vec![SpaceUpdate::Call(creds), SpaceUpdate::Changed]
            }
            ServerOp::PlaySound(data) if data["notificationType"].as_str() == Some("nudge") => {
                Vec::new()
            }
            ServerOp::PlaySound(data) => self.sound(data, now),
            ServerOp::BroadcastStarted(b) => self.broadcast(b),
            ServerOp::BroadcastEnded(data) => {
                let id = data.as_ref().and_then(|d| d["broadcastId"].as_str());
                let before = self.broadcasts.len();
                self.broadcasts.retain(|b| Some(b.id.as_str()) != id);
                if self.broadcasts.len() == before {
                    Vec::new()
                } else {
                    vec![SpaceUpdate::Changed]
                }
            }
            ServerOp::HostMute(_) => vec![SpaceUpdate::HostMuted],
            ServerOp::OpenApp { furniture_id } => vec![SpaceUpdate::OpenApp { furniture_id }],
            ServerOp::CursorPositionV2(updates) => vec![SpaceUpdate::Cursors(updates)],
            ServerOp::StampEmoji(stamp) => vec![SpaceUpdate::Stamp(stamp)],
            ServerOp::Error(e) => vec![SpaceUpdate::Error {
                code: e.code.unwrap_or_default(),
                message: e.message.unwrap_or_default(),
            }],
            ServerOp::Notification(v) => self.notification(v, now),
            _ => Vec::new(),
        }
    }
}

/// Since when a person's availability holds after a census entry: the server's
/// `availabilityUpdatedAt` when it sends one, else now if the availability changed, else as
/// before.
fn availability_since(existing: Option<&Person>, status: Option<&UserStatus>) -> Option<i64> {
    if let Some(at) = status.and_then(|s| s.availability_updated_at) {
        return Some(at as i64);
    }
    let new = status.and_then(|s| s.availability.as_deref());
    match (existing, new) {
        (Some(e), Some(a)) if e.availability == a => e.availability_since,
        (_, Some(_)) => Some(crate::platform::now_ms() as i64),
        (Some(e), None) => e.availability_since,
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink(Mutex<Vec<SpaceUpdate>>);

    impl SpaceListener for Sink {
        fn on_space(&self, update: SpaceUpdate) {
            self.0.lock().unwrap().push(update);
        }
    }

    #[test]
    fn tracks_people_zones_and_call() {
        let state = Mutex::new(SpaceState::default());
        let sink: Arc<dyn SpaceListener> = Arc::new(Sink(Mutex::new(Vec::new())));
        let census = ServerOp::parse(
            r#"{"op":"census","data":{"a":{"firebaseUid":"u1","name":"Amy","zoneId":"z1","roomName":"f1"},"me":{"firebaseUid":"u0","name":"Me","zoneId":"z1","roomName":"f1","isSelf":true}}}"#,
        )
        .unwrap();
        apply(&state, census, &sink);
        let zones = ServerOp::parse(
            r#"{"op":"spaceZones","data":{"z1":{"zoneId":"z1","roomId":"f1","displayName":"Room","status":"open"}}}"#,
        )
        .unwrap();
        apply(&state, zones, &sink);
        let room = ServerOp::parse(
            r#"{"op":"room","data":{"roomName":"f1","dailyUrl":"https://x.daily.co/r","dailyToken":"t"}}"#,
        )
        .unwrap();
        apply(&state, room, &sink);
        let s = state.lock().unwrap();
        assert_eq!(s.zone_mates(), vec!["a".to_string()]);
        assert_eq!(s.zones["z1"].name, "Room");
        assert_eq!(s.call.as_ref().unwrap().daily_url, "https://x.daily.co/r");
    }

    #[test]
    fn a_token_refresh_replaces_the_credentials_with_or_without_a_room_before() {
        let mut state = SpaceState::default();
        let op = |s: &str| ServerOp::parse(s).unwrap();
        let fresh = |token: &str| {
            op(&format!(
                r#"{{"op":"refreshDailyToken","data":{{"dailyUrl":"https://x.daily.co/r","dailyToken":"{token}"}}}}"#
            ))
        };
        // The Relay's mirror attaches late and may never have seen `room`.
        let updates = state.apply(fresh("first"));
        assert_eq!(state.call.as_ref().unwrap().daily_token, "first");
        assert!(updates.contains(&SpaceUpdate::Call(state.call.clone())));
        state.apply(op(
            r#"{"op":"room","data":{"roomName":"f1","dailyUrl":"https://x.daily.co/r","dailyToken":"old"}}"#,
        ));
        let updates = state.apply(fresh("new"));
        let call = state.call.clone().unwrap();
        assert_eq!(call.daily_token, "new");
        assert!(updates.contains(&SpaceUpdate::Call(Some(call))));
        let partial = op(r#"{"op":"refreshDailyToken","data":{"dailyToken":"bad"}}"#);
        assert!(state.apply(partial).is_empty());
        assert_eq!(state.call.as_ref().unwrap().daily_token, "new", "kept");
    }

    #[test]
    fn reads_roles_profiles_calendars_and_access_requests() {
        let mut state = SpaceState {
            self_uid: Some("u0".into()),
            ..SpaceState::default()
        };
        let op = |s: &str| ServerOp::parse(s).unwrap();
        state.apply(op(
            r#"{"op":"config","data":{"uid":"sp","displayName":"Acme","ownerId":"u9","userRoles":{"u0":"admin","u1":"member"},"privacySettings":{"type":"closed"}}}"#,
        ));
        assert_eq!(state.my_role(), Some("admin"));
        assert_eq!(state.settings.display_name, "Acme");
        assert_eq!(state.settings.privacy, Some(crate::admin::Privacy::Closed));
        state.self_uid = Some("u9".into());
        assert_eq!(state.my_role(), Some("owner"));

        state.apply(op(
            r#"{"op":"userProfiles","data":{"u1":{"jobTitle":"PM","phoneNumber":"1"}}}"#,
        ));
        state.apply(op(
            r#"{"op":"updateUserProfile","data":{"firebaseUid":"u2","description":"Hi"}}"#,
        ));
        assert_eq!(state.profiles["u1"].job_title.as_deref(), Some("PM"));
        assert_eq!(state.profiles["u2"].description.as_deref(), Some("Hi"));

        state.apply(op(
            r#"{"op":"sharedCalendar","data":{"u1":[{"id":"e","summary":"Sync","startTime":"2026-12-01T09:00:00Z","endTime":"2026-12-01T10:00:00Z"},"junk"]}}"#,
        ));
        assert_eq!(state.shared_calendar["u1"].len(), 1);

        let updates = state.apply(op(
            r#"{"op":"census","data":{"c1":{"firebaseUid":"u5","name":"Guest","connectionStatus":"pendingApproval"},"c2":{"firebaseUid":"u1","name":"Amy","calendarEvent":{"name":"Sync","startTime":"s","endTime":"e","attendees":["a@x.io"]}},"c3":{"firebaseUid":"u6","name":"Odd","calendarEvent":{"attendees":7}}}}"#,
        ));
        assert!(updates.contains(&SpaceUpdate::AccessRequest {
            key: "c1".into(),
            name: "Guest".into()
        }));
        assert_eq!(state.pending().len(), 1);
        assert_eq!(
            state.people["c2"]
                .calendar_event
                .as_ref()
                .and_then(|e| e.name.as_deref()),
            Some("Sync")
        );
        assert_eq!(state.people["c3"].calendar_event, None);
        // Still waiting: no second request.
        let again = state.apply(op(
            r#"{"op":"census","data":{"c1":{"firebaseUid":"u5","name":"Guest","connectionStatus":"pendingApproval"}}}"#,
        ));
        assert_eq!(again, vec![SpaceUpdate::Changed]);
    }

    #[test]
    fn access_and_profile_ops_serialize_like_the_web_client() {
        use crate::ws::{AccessDecision, UserUpdate};
        assert_eq!(
            ClientOp::HandlePendingAccessRequest {
                action: AccessDecision::Approve,
                user_id: "c1".into()
            }
            .to_frame(),
            r#"{"op":"handlePendingAccessRequest","data":{"action":"approve","userId":"c1"}}"#
        );
        assert_eq!(
            ClientOp::UpdateUser(UserUpdate {
                display_name: Some("Amy".into()),
                avatar_url: None
            })
            .to_frame(),
            r#"{"op":"updateUser","data":{"displayName":"Amy"}}"#
        );
        assert_eq!(
            ClientOp::UploadSelfCalendar {
                events: vec![serde_json::json!({"id": "e"})]
            }
            .to_frame(),
            r#"{"op":"uploadSelfCalendar","data":{"events":[{"id":"e"}]}}"#
        );
    }

    #[test]
    fn reconnect_as_follows_the_last_entity_heard() {
        let before = Some("old".to_string());
        assert_eq!(
            after_connection(before.clone(), 1, None),
            before,
            "one silent close"
        );
        assert_eq!(after_connection(before.clone(), 2, None), None, "refused");
        assert_eq!(after_connection(before.clone(), 0, None), before);
        assert_eq!(after_connection(before.clone(), 0, Some(None)), None);
        assert_eq!(
            after_connection(before, 0, Some(Some("new".into()))),
            Some("new".into())
        );
    }

    #[test]
    fn availability_since_is_the_servers_time_or_when_it_changed() {
        let mut state = SpaceState::default();
        let census = |status: &str| {
            ServerOp::parse(&format!(
                r#"{{"op":"census","data":{{"me":{{"firebaseUid":"u0","isSelf":true,"userStatus":{status}}}}}}}"#
            ))
            .unwrap()
        };
        let since = |s: &SpaceState| s.people["me"].availability_since;
        state.apply(census(
            r#"{"availability":"away","availabilityUpdatedAt":1700000000000}"#,
        ));
        assert_eq!(since(&state), Some(1_700_000_000_000));
        state.apply(census(r#"{"availability":"away"}"#));
        assert_eq!(since(&state), Some(1_700_000_000_000), "unchanged: kept");
        state.apply(census(r#"{"availability":"focusing"}"#));
        assert!(
            since(&state).is_some_and(|t| t > 1_700_000_000_000),
            "changed: now"
        );
    }

    #[test]
    fn my_status_comes_from_my_census_entry_while_connected() {
        let mut state = SpaceState {
            connected: true,
            ..SpaceState::default()
        };
        assert_eq!(state.my_status(), MyStatus::Unknown);
        let census = |status: &str| {
            ServerOp::parse(&format!(
                r#"{{"op":"census","data":{{"me":{{"firebaseUid":"u0","name":"Me","isSelf":true,"userStatus":{status}}},"a":{{"firebaseUid":"u1","name":"Amy","userStatus":{{"availability":"available"}}}}}}}}"#
            ))
            .unwrap()
        };
        state.apply(census(r#"{"availability":"focusing","setBy":"user"}"#));
        assert_eq!(state.my_status(), MyStatus::Focusing);
        state.apply(census(r#"{"availability":"away","setBy":"idle"}"#));
        assert_eq!(state.my_status(), MyStatus::Unknown);
        state.apply(
            ServerOp::parse(r#"{"op":"census","data":{"me":{"name":"Me","zoneId":"z1"}}}"#)
                .unwrap(),
        );
        assert_eq!(state.my_status(), MyStatus::Unknown);
        state.apply(census(r#"{"availability":"away"}"#));
        assert_eq!(state.my_status(), MyStatus::Away);
        state.connected = false;
        assert_eq!(state.my_status(), MyStatus::Unknown);
    }

    #[test]
    fn nudge_names_the_sender_from_the_office() {
        let mut state = SpaceState::default();
        state.apply(
            ServerOp::parse(r#"{"op":"census","data":{"c1":{"firebaseUid":"u1","name":"Amy"}}}"#)
                .unwrap(),
        );
        let updates = state.apply(
            ServerOp::parse(r#"{"op":"notification","data":{"type":"nudge","senderId":"c1"}}"#)
                .unwrap(),
        );
        assert_eq!(
            updates,
            vec![SpaceUpdate::Sound {
                data: serde_json::json!({"type":"nudge","senderId":"c1","notificationType":"nudge"}),
                sender_name: Some("Amy".into()),
            }]
        );
        assert!(
            state
                .apply(ServerOp::parse(r#"{"op":"config","data":{"uid":"s1"}}"#).unwrap())
                .is_empty()
        );
    }

    #[test]
    fn the_nudge_sound_is_not_a_second_nudge() {
        let mut state = office();
        assert!(
            frame(
                &mut state,
                r#"{"op":"playSound","data":{"notificationType":"nudge","url":"https://cdn.example.test/nudge.mp3"}}"#
            )
            .is_empty()
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"nudge","senderId":"c-me-phone"}}"#
            )
            .is_empty()
        );
    }

    fn office() -> SpaceState {
        let mut state = SpaceState::default();
        state.apply(
            ServerOp::parse(
                r#"{"op":"census","data":{"c-amy":{"firebaseUid":"uid-amy","name":"Amy"},"c-me":{"firebaseUid":"uid-me","name":"Me"},"c-me-phone":{"firebaseUid":"uid-me","name":"Me"}}}"#,
            )
            .unwrap(),
        );
        state.apply(
            ServerOp::parse(
                r#"{"op":"entities","data":[{"id":"c-me","type":"user","self":true}]}"#,
            )
            .unwrap(),
        );
        state
    }

    fn frame(state: &mut SpaceState, frame: &str) -> Vec<SpaceUpdate> {
        state.apply(ServerOp::parse(frame).unwrap())
    }

    fn floor_join(floor: &str) -> ClientOp {
        ClientOp::Join(JoinData {
            room_name: Some(floor.into()),
            ..JoinData::default()
        })
    }

    fn walk(key: &str) -> ClientOp {
        ClientOp::Command(Command::NavigateToUser {
            user_id: key.into(),
        })
    }

    /// Me on this phone (in the lobby) and on the desktop (in a room); Ihor on his phone (no
    /// floor) and his desktop (in Turquoise); Amy in the common area of floor f2.
    fn two_device_office() -> SpaceState {
        let mut state = SpaceState {
            self_uid: Some("uid-me".into()),
            ..SpaceState::default()
        };
        frame(
            &mut state,
            r#"{"op":"census","data":{
                "c-me-phone":{"firebaseUid":"uid-me","name":"Me","isSelf":true},
                "c-me-desk":{"firebaseUid":"uid-me","name":"Me","roomName":"f1","zoneId":"z-amber"},
                "c-ihor-phone":{"firebaseUid":"uid-ihor","name":"Ihor"},
                "c-ihor-desk":{"firebaseUid":"uid-ihor","name":"Ihor","roomName":"f1","zoneId":"z-turquoise"},
                "c-amy":{"firebaseUid":"uid-amy","name":"Amy","roomName":"f2"}}}"#,
        );
        state
    }

    #[test]
    fn the_phone_joins_the_room_of_someone_on_two_devices_from_either_entry() {
        let state = two_device_office();
        let turquoise = Some((
            JoinPlace {
                floor_id: "f1".into(),
                zone_id: "z-turquoise".into(),
            },
            zone_join("f1", "z-turquoise", None),
        ));
        assert_eq!(state.join_person_target("c-ihor-desk"), turquoise);
        assert_eq!(state.join_person_target("c-ihor-phone"), turquoise);
        assert_eq!(state.join_person_target("uid-ihor"), turquoise);

        let mut state = two_device_office();
        frame(
            &mut state,
            r#"{"op":"census","data":{"c-ihor-phone":{"firebaseUid":"uid-ihor","name":"Ihor","roomName":"f2"}}}"#,
        );
        assert_eq!(state.join_person_target("c-ihor-phone"), turquoise);
    }

    #[test]
    fn the_phone_joins_nobody_outside_a_room() {
        let state = two_device_office();
        assert_eq!(state.join_person_target("c-amy"), None);
        assert_eq!(state.join_person_target("c-nobody"), None);
        assert_eq!(state.join_person_target(""), None);
    }

    #[test]
    fn my_other_devices_count_as_me_and_are_never_joined() {
        let state = two_device_office();
        assert!(state.people["c-me-phone"].is_self);
        assert!(!state.people["c-me-desk"].is_self);
        assert!(state.is_mine(&state.people["c-me-desk"]));
        assert!(!state.is_mine(&state.people["c-ihor-desk"]));
        assert_eq!(state.join_person_target("c-me-desk"), None);
        assert_eq!(state.join_person_target("uid-me"), None);
    }

    /// The relay's mirror of the desktop page: no sign-in uid, and the self entry is the desktop.
    fn desktop_mirror() -> SpaceState {
        let mut state = two_device_office();
        state.self_uid = None;
        for p in state.people.values_mut() {
            p.is_self = p.key == "c-me-desk";
        }
        state
    }

    #[test]
    fn the_desktop_walks_to_people_entering_their_floor_first() {
        let state = desktop_mirror();
        assert_eq!(
            state.join_person_op("uid-ihor", Some("f1")),
            Some(vec![walk("c-ihor-desk")])
        );
        assert_eq!(
            state.join_person_op("c-ihor-phone", Some("f2")),
            Some(vec![floor_join("f1"), walk("c-ihor-desk")])
        );
        assert_eq!(
            state.join_person_op("c-amy", None),
            Some(vec![floor_join("f2"), walk("c-amy")])
        );
        assert_eq!(state.join_person_op("c-me-phone", Some("f2")), None);

        let mut state = desktop_mirror();
        frame(
            &mut state,
            r#"{"op":"census","data":{"c-ihor-phone":{"firebaseUid":"uid-ihor","name":"Ihor","roomName":"f2"}}}"#,
        );
        assert_eq!(
            state.join_person_op("c-ihor-phone", Some("f2")),
            Some(vec![walk("c-ihor-phone")])
        );
        assert_eq!(state.join_person_op("c-nobody", Some("f1")), None);
    }

    #[test]
    fn broadcasts_from_others_name_the_host() {
        let mut state = office();
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"broadcastStarted","data":{"id":"b1","type":"screen","hostUserId":"c-amy","presenterIds":["c-amy"],"range":"space"}}"#
            ),
            vec![
                SpaceUpdate::Broadcast {
                    kind: BroadcastKind::Screen,
                    host_id: "c-amy".into(),
                    sender_name: Some("Amy".into()),
                },
                SpaceUpdate::Changed
            ]
        );
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"broadcastStarted","data":{"id":"b2","type":"camera","hostUserId":"c-new"}}"#
            ),
            vec![
                SpaceUpdate::Broadcast {
                    kind: BroadcastKind::Camera,
                    host_id: "c-new".into(),
                    sender_name: None,
                },
                SpaceUpdate::Changed
            ]
        );
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"broadcastStarted","data":{"id":"b3","type":"camera","hostUserId":"c-me"}}"#
            ),
            vec![SpaceUpdate::Changed]
        );
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"broadcastStarted","data":{"id":"b4","type":"camera","hostUserId":"c-me-phone"}}"#
            ),
            vec![SpaceUpdate::Changed]
        );
        assert_eq!(state.broadcasts.len(), 4);
        assert_eq!(state.camera_presenters(), ["c-new", "c-me", "c-me-phone"]);
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"broadcastEnded","data":{"broadcastId":"b1"}}"#
            ),
            vec![SpaceUpdate::Changed]
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"broadcastEnded","data":{"broadcastId":"b1"}}"#
            )
            .is_empty()
        );
        assert_eq!(state.broadcasts.len(), 3);
        assert_eq!(
            frame(&mut state, r#"{"op":"hostMute"}"#),
            vec![SpaceUpdate::HostMuted]
        );
    }

    #[test]
    fn session_chat_by_range() {
        let mut state = office();
        let chat = |range: &str, sender: &str| {
            format!(
                r#"{{"op":"notification","data":{{"type":"chat","range":"{range}","senderId":"{sender}","message":"hi there","id":"m1"}}}}"#
            )
        };
        let message = |chat: SessionChat, sender_id: &str, sender_name: Option<&str>| {
            vec![SpaceUpdate::SessionMessage {
                chat,
                sender_id: sender_id.into(),
                sender_name: sender_name.map(String::from),
                text: "hi there".into(),
            }]
        };
        assert_eq!(
            frame(&mut state, &chat("space", "c-amy")),
            message(SessionChat::Public, "c-amy", Some("Amy"))
        );
        assert_eq!(
            frame(&mut state, &chat("nearby", "c-amy")),
            message(SessionChat::Nearby, "c-amy", Some("Amy"))
        );
        assert_eq!(
            frame(&mut state, &chat("room", "c-stranger")),
            message(SessionChat::Nearby, "c-stranger", None)
        );
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"chat","range":"space","senderId":"c-x","senderName":"Xu","message":"hi there"}}"#
            ),
            message(SessionChat::Public, "c-x", Some("Xu"))
        );
        assert!(frame(&mut state, &chat("space", "c-me")).is_empty());
        assert!(frame(&mut state, &chat("space", "c-me-phone")).is_empty());
        assert!(frame(&mut state, &chat("custom", "c-amy")).is_empty());
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"chat","range":"space"}}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn private_session_messages_only_when_sent_to_me() {
        let mut state = office();
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"private","senderId":"c-amy","recipientId":"c-me","message":"psst"}}"#
            ),
            vec![SpaceUpdate::SessionMessage {
                chat: SessionChat::Private,
                sender_id: "c-amy".into(),
                sender_name: Some("Amy".into()),
                text: "psst".into(),
            }]
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"private","senderId":"c-amy","recipientId":"c-bo","message":"psst"}}"#
            )
            .is_empty()
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"private","senderId":"c-me","recipientId":"c-me","message":"note"}}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn nudge_and_knock_texts_are_not_notices() {
        let mut state = office();
        for frame_text in [
            r#"{"op":"notification","data":{"type":"social","message":"Amy nudged you"}}"#,
            r#"{"op":"notification","data":{"type":"config","message":"Amy knocked on the door"}}"#,
            r#"{"op":"notification","data":{"type":"nudge","senderId":"c-amy"}}"#,
        ] {
            assert!(
                !frame(&mut state, frame_text)
                    .iter()
                    .any(|u| matches!(u, SpaceUpdate::Notice(_))),
                "{frame_text}"
            );
        }
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"social","message":"Amy waved at you"}}"#
            ),
            vec![SpaceUpdate::Notice("Amy waved at you".into())]
        );
    }

    #[test]
    fn someone_else_joining_the_floor_is_a_floor_entry() {
        let mut state = office();
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"enter","message":"Amy joined the Floor"}}"#
            ),
            vec![SpaceUpdate::FloorEntry {
                message: "Amy joined the Floor".into()
            }]
        );
        let me = state.me().map(|p| p.name.clone()).unwrap_or_default();
        assert!(!me.is_empty());
        assert!(
            frame(
                &mut state,
                &format!(
                    r#"{{"op":"notification","data":{{"type":"enter","message":"{me} joined the Floor"}}}}"#
                )
            )
            .is_empty()
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"enter"}}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn other_notifications_stay_notices() {
        let mut state = office();
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"leave","message":"Amy left the Floor"}}"#
            ),
            vec![SpaceUpdate::Notice("Amy left the Floor".into())]
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"somethingNew"}}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn follow_requests_name_the_requester() {
        let mut state = office();
        assert_eq!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"requestFollow","requesterId":"c-amy"}}"#
            ),
            vec![SpaceUpdate::FollowRequest {
                requester_id: "c-amy".into(),
                sender_name: Some("Amy".into()),
            }]
        );
        assert!(
            frame(
                &mut state,
                r#"{"op":"notification","data":{"type":"requestFollow","requesterId":"c-me-phone"}}"#
            )
            .is_empty(),
            "my own request from another device"
        );
    }

    #[test]
    fn a_knock_by_a_stranger_is_named_from_the_frame() {
        let mut state = office();
        let updates = frame(
            &mut state,
            r#"{"op":"notification","data":{"type":"doorKnock","senderId":"c-guest","roomId":"f1","zoneId":"z1","wallSegmentId":"w1","userName":"Guest"}}"#,
        );
        let [SpaceUpdate::Sound { data, sender_name }] = updates.as_slice() else {
            panic!("expected one knock, got {updates:?}");
        };
        assert_eq!(sender_name.as_deref(), Some("Guest"));
        assert_eq!(data["zoneId"], "z1");
        assert_eq!(data["wallSegmentId"], "w1");
    }

    #[test]
    fn one_knock_alerts_once_from_either_source() {
        let mut state = office();
        let start = Instant::now();
        let sound = ServerOp::parse(
            r#"{"op":"playSound","data":{"notificationType":"doorKnock","fromUserId":"c-amy"}}"#,
        )
        .unwrap();
        let notification = ServerOp::parse(
            r#"{"op":"notification","data":{"type":"doorKnock","senderId":"c-amy"}}"#,
        )
        .unwrap();
        let knocks = |updates: Vec<SpaceUpdate>| {
            updates
                .iter()
                .filter(
                    |u| matches!(u, SpaceUpdate::Sound { sender_name: Some(n), .. } if n == "Amy"),
                )
                .count()
        };
        assert_eq!(knocks(state.apply_at(sound.clone(), start)), 1);
        assert_eq!(
            knocks(state.apply_at(notification.clone(), start + Duration::from_secs(1))),
            0
        );
        assert_eq!(
            knocks(state.apply_at(notification.clone(), start + Duration::from_secs(10))),
            1
        );
        assert_eq!(
            knocks(state.apply_at(sound, start + Duration::from_secs(11))),
            0
        );
        let alert = crate::chat::alert::space_alert(
            &state
                .apply_at(notification, start + Duration::from_secs(30))
                .remove(0),
        )
        .unwrap();
        assert_eq!(alert.title, "Amy is knocking");
        let bo = ServerOp::parse(
            r#"{"op":"playSound","data":{"notificationType":"doorKnock","fromUserId":"c-bo"}}"#,
        )
        .unwrap();
        assert_eq!(state.apply_at(bo, start + Duration::from_secs(30)).len(), 1);
    }

    #[test]
    fn unnamed_updates_take_a_name_from_elsewhere() {
        let update = SpaceUpdate::Broadcast {
            kind: BroadcastKind::Camera,
            host_id: "c-x".into(),
            sender_name: None,
        };
        assert_eq!(update.unnamed_sender(), vec!["c-x".to_string()]);
        let named = update.named(Some("Xu".into()));
        assert!(named.unnamed_sender().is_empty());
        assert_eq!(named.clone().named(Some("Other".into())), named);
    }
}
