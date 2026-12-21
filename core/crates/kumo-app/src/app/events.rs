//! Events from the backend: the office, the call and the chat.

use std::collections::HashSet;

use web_time::Instant;

use iced::{Point, Task};
use kumo_core::ClientOp;
use kumo_core::chat::ChatEvent;
use kumo_core::space::{SessionChat, SpaceUpdate};
use kumo_core::ws::{JoinData, Position};

use super::state::Returning;
use super::{App, Message, PasswordPrompt, PromptKind, Screen, SessionLine, walk_log};
use crate::backend::Event;
use crate::position_log;
use crate::sound::Sound;

/// `KUMO_START_FLOOR=<Floor name>`: enter that Floor instead of the home spot (for test copies
/// of Kumo kept away from colleagues; in the browser, `?KUMO_START_FLOOR=…`).
fn start_floor() -> Option<String> {
    crate::os::env("KUMO_START_FLOOR").filter(|s| !s.trim().is_empty())
}

/// `KUMO_TEST_MIC=<seconds>`: once the call is joined, turn the microphone on for that long,
/// once (for checking capture on a test copy; pair with `DAILY_SFU_TRACE` to see its level).
fn test_mic() -> Option<u64> {
    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let secs = crate::os::env("KUMO_TEST_MIC")?.parse().ok()?;
    (!ONCE.swap(true, std::sync::atomic::Ordering::Relaxed)).then_some(secs)
}

/// The call's roster follows your move (or your join) a moment later, in its own event.
const YOU_ENTER_WINDOW: std::time::Duration = std::time::Duration::from_secs(4);

/// The earshot sound for a change of the call's other people while joined. `you_entered`: you
/// moved or joined within [`YOU_ENTER_WINDOW`], so newcomers are taken as people you walked up to.
fn earshot_sound(
    before: &HashSet<String>,
    now: &HashSet<String>,
    was_joined: bool,
    background: bool,
    you_entered: bool,
    settings: &crate::settings::Settings,
) -> Option<Sound> {
    let added = now.difference(before).next().is_some();
    // People already shown while Joining were never announced.
    let added_for_you = if was_joined { added } else { !now.is_empty() };
    if (background && settings.sound_range && added)
        || (you_entered && settings.sound_range_mine && added_for_you)
    {
        Some(Sound::RangeEnter)
    } else if background
        && settings.sound_range
        && !added
        && before.difference(now).next().is_some()
    {
        Some(Sound::RangeLeave)
    } else {
        None
    }
}

/// A reconnect the server does not take as the same visit (no Floor) goes back to where you
/// stood, not to the Floor's entrance; `KUMO_START_FLOOR` counts only before that.
fn entry_target(
    map: &kumo_core::space::FloorMap,
    uid: &str,
    last_floor: Option<&str>,
    last_spot: Option<(f64, f64)>,
    start: Option<String>,
) -> Option<(String, Option<(f64, f64)>)> {
    match (last_floor, start) {
        (None, Some(f)) => Some((f, None)),
        (Some(f), _) if map.floors.iter().any(|x| x.id == f) => Some((f.to_string(), last_spot)),
        _ => map.entry_point(uid),
    }
}

/// Farther than this from where you stood is somewhere else (world pixels).
const STRAY: f64 = 100.0;
/// How long a walk's marker shows, and how long a way back has to arrive before it is sent
/// again.
pub(super) const WALK_FOR: std::time::Duration = std::time::Duration::from_secs(15);
/// Ways back sent on one connection before Kumo stops trying.
const TRIES: u8 = 3;
/// Connections in a row that gave up before the spot you could not reach stops being yours.
const GIVE_UP_CONNECTIONS: u8 = 2;
/// A move this far in one update is a jump (a teleport), not a step of a walk.
const JUMP: f64 = 400.0;
/// See [`moved_unasked`].
const SETTLE: std::time::Duration = std::time::Duration::from_secs(30);

/// A move after `reconnectAs` restored you (`restored`) that you did not ask for, soon after:
/// the server may restore you and move you afterwards.
fn moved_unasked(
    first: bool,
    restored: bool,
    moved: bool,
    since_placed: std::time::Duration,
    moved_by_you: bool,
) -> bool {
    !first && restored && moved && since_placed < SETTLE && !moved_by_you
}

/// What a placement of yours does to the spot Kumo keeps.
#[derive(Debug, PartialEq)]
enum Step {
    /// Go back to where you stood (if there is a way back; else `Adopt`).
    Back,
    /// Where you are is where you stand.
    Adopt,
    /// Keep the spot; a way back is under way, or this connection gave up on it.
    Hold,
    /// Stop trying on this connection.
    GiveUp,
}

/// `blocked`: following someone, or a Floor change of yours in flight. `since_try`: since the
/// way back was last sent. `stray_jump`: a jump you did not ask for, soon after a reconnect.
fn step(
    first: bool,
    blocked: bool,
    returning: Option<&Returning>,
    since_try: std::time::Duration,
    stray_jump: bool,
) -> Step {
    // A `join` back that did not arrive on its own connection was refused (a password, an
    // error): sending it on every reconnect would repeat the prompt all night.
    if blocked || (first && returning.is_some_and(|r| r.join)) {
        return Step::Adopt;
    }
    if first {
        return Step::Back;
    }
    match returning {
        None if stray_jump => Step::Back,
        None => Step::Adopt,
        Some(r) if r.gave_up || since_try < WALK_FOR => Step::Hold,
        // A refused `join` (a password, an error) would come back with every try.
        Some(r) if r.join => Step::Adopt,
        Some(r) if r.tries < TRIES => Step::Back,
        Some(r) if r.gave_up_connections + 1 >= GIVE_UP_CONNECTIONS => Step::Adopt,
        Some(_) => Step::GiveUp,
    }
}

#[derive(Debug, PartialEq)]
enum WayBack {
    /// The server ignores a `join` to the Floor you are on.
    Walk(Position),
    Join(String, Position),
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= STRAY
}

/// The way back when a connection's first placement is not where you stood, which
/// `reconnectAs` should have restored.
fn way_back(
    floor: &str,
    here: (f64, f64),
    last_floor: Option<&str>,
    last_floor_exists: bool,
    last_spot: Option<(f64, f64)>,
) -> Option<WayBack> {
    let spot = last_spot?;
    let last_floor = last_floor.filter(|_| last_floor_exists)?;
    let to = Position::new(spot.0, spot.1).ok()?;
    if last_floor != floor {
        return Some(WayBack::Join(last_floor.to_string(), to));
    }
    (!near(here, spot)).then_some(WayBack::Walk(to))
}

impl App {
    pub(super) fn on_backend(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::SpaceChanged => {
                let Some(snapshot) = self.backend.space_snapshot() else {
                    return Task::none();
                };
                let Screen::Main(m) = &mut self.screen else {
                    return Task::none();
                };
                let floor_changed =
                    m.office.map.current_floor_id() != snapshot.map.current_floor_id();
                let layout_changed = floor_changed
                    || !std::sync::Arc::ptr_eq(&m.office.map.zones, &snapshot.map.zones)
                    || !std::sync::Arc::ptr_eq(&m.office.map.furniture, &snapshot.map.furniture)
                    || !std::sync::Arc::ptr_eq(&m.office.map.floors, &snapshot.map.floors);
                let was_ready = m.office.connected && m.office.me().is_some();
                if floor_changed
                    || match (m.office.map.me(), snapshot.map.me()) {
                        (Some(before), Some(me)) => (me.x, me.y) != (before.x, before.y),
                        (before, me) => before.is_some() != me.is_some(),
                    }
                {
                    m.moved_at = Some(Instant::now());
                }
                if walk_log()
                    && let (Some(before), Some(me)) = (m.office.map.me(), snapshot.map.me())
                    && (me.x, me.y) != (before.x, before.y)
                {
                    let since_walk = m.walk_sent.map(|sent| sent.elapsed());
                    eprintln!(
                        "walk: server moved me {:.0} px, {:?} after the last move, {:?} after the click",
                        ((me.x - before.x).powi(2) + (me.y - before.y).powi(2)).sqrt(),
                        m.walk_moved.map(|t| t.elapsed()),
                        since_walk,
                    );
                    m.walk_moved = Some(Instant::now());
                    m.walk_sent = None;
                }
                let now = Instant::now();
                for a in snapshot.map.avatars_here() {
                    if let (Some(drink), Some(before)) = (&a.drink, m.office.map.avatars.get(&a.id))
                        && crate::ui::map::newly_taken(before.drink.as_ref(), drink)
                    {
                        m.sips.insert(a.id.clone(), now);
                    }
                }
                m.sips.retain(|id, at| {
                    now - *at < crate::ui::map::DRINK_APPEAR
                        && snapshot.map.avatars.contains_key(id)
                });
                m.office = snapshot;
                let ready = m.office.connected && m.office.me().is_some();
                if !m.office.connected {
                    m.account.calendar.forget_sent();
                }
                let calendar_now = ready && !was_ready;
                let connection = m.office.connection;
                let mut walk_back = None;
                if (connection, m.office.connected) != m.logged {
                    if m.office.connected && connection != m.logged.0 {
                        position_log::log(format_args!(
                            "connection {connection}: reconnectAs at {}; before it: {}; kept: Floor {} at {}",
                            position_log::spot(m.office.reconnect_spot),
                            m.office.previous_close.trim_end_matches("; "),
                            m.last_floor.as_deref().unwrap_or("-"),
                            position_log::spot(m.last_spot),
                        ));
                    } else if !m.office.connected {
                        position_log::log(format_args!("connection {connection} lost"));
                    }
                    m.logged = (connection, m.office.connected);
                }
                let remote_moves = self
                    .backend
                    .remote_moves
                    .load(std::sync::atomic::Ordering::Relaxed);
                if remote_moves != m.remote_moves {
                    m.remote_moves = remote_moves;
                    m.moved_by_user();
                }
                if !m.office.connected {
                    m.entered = None;
                } else if let Some(floor) = m.office.map.current_floor_id() {
                    let first = m.placed != Some(connection);
                    m.entered = Some(connection);
                    m.placed = Some(connection);
                    let me = m.office.map.me();
                    let here = me.map(|me| (me.x, me.y));
                    let following = me.is_some_and(|me| me.following.is_some());
                    let last_floor_exists = m
                        .office
                        .map
                        .floors
                        .iter()
                        .any(|f| Some(&f.id) == m.last_floor.as_ref());
                    let same_floor = m.last_floor.as_deref() == Some(floor);
                    let arrived =
                        same_floor && here.zip(m.last_spot).is_some_and(|(h, s)| near(h, s));
                    if arrived && let Some(r) = m.returning.take() {
                        position_log::log(format_args!(
                            "connection {connection}: back at {} after {} tries",
                            position_log::spot(here),
                            r.tries
                        ));
                    }
                    if first {
                        m.placed_at = Instant::now();
                        // A join sent on an earlier connection was lost with it.
                        m.pending_join = m.pending_join.take().filter(|p| p.floor == floor);
                        if let Some(r) = &mut m.returning {
                            r.tries = 0;
                            r.gave_up = false;
                        }
                    }
                    // A Floor change of yours in flight lands elsewhere on purpose.
                    let heading_elsewhere = m
                        .pending_join
                        .as_ref()
                        .is_some_and(|p| Some(&p.floor) != m.last_floor.as_ref());
                    let was_returning = m.returning.is_some();
                    let jump = here
                        .zip(m.last_spot)
                        .filter(|_| same_floor)
                        .map(|(h, s)| (h.0 - s.0).hypot(h.1 - s.1))
                        .filter(|d| *d > JUMP);
                    let floor_changed = !same_floor && last_floor_exists;
                    let stray_jump = moved_unasked(
                        first,
                        m.office.reconnect_spot.is_some(),
                        jump.is_some() || floor_changed,
                        m.placed_at.elapsed(),
                        m.user_moved_at.is_some_and(|at| at >= m.placed_at),
                    );
                    let decided = step(
                        first,
                        following || heading_elsewhere,
                        m.returning.as_ref(),
                        m.returning
                            .map_or(std::time::Duration::ZERO, |r| r.since.elapsed()),
                        stray_jump,
                    );
                    let back = (decided == Step::Back)
                        .then(|| {
                            way_back(
                                floor,
                                here?,
                                m.last_floor.as_deref(),
                                last_floor_exists,
                                m.last_spot,
                            )
                        })
                        .flatten();
                    if first || decided != Step::Adopt || was_returning {
                        let what = match (&decided, &back) {
                            (_, Some(WayBack::Walk(_))) => "walking back",
                            (_, Some(WayBack::Join(..))) => "joining back",
                            (Step::Hold, _) => "",
                            (Step::GiveUp, _) => "not back; keeping the spot",
                            _ if was_returning => "not back; this spot is yours now",
                            _ => "staying",
                        };
                        if !what.is_empty() {
                            let kept = format!(
                                "kept Floor {} at {}",
                                m.last_floor.as_deref().unwrap_or("-"),
                                position_log::spot(m.last_spot)
                            );
                            position_log::log(format_args!(
                                "connection {connection}: {} on Floor {floor} at {}, {kept}{}{}{}: {what}",
                                if first { "placed" } else { "now" },
                                position_log::spot(here),
                                if following { ", following" } else { "" },
                                if heading_elsewhere {
                                    ", joining elsewhere"
                                } else {
                                    ""
                                },
                                if stray_jump { ", jumped unasked" } else { "" },
                            ));
                        }
                    }
                    let floor = floor.to_string();
                    let tried = |m: &super::Main, join| Returning {
                        since: Instant::now(),
                        tries: m.returning.map_or(0, |r| r.tries).saturating_add(1),
                        join,
                        gave_up: false,
                        gave_up_connections: m.returning.map_or(0, |r| r.gave_up_connections),
                    };
                    match (decided, back) {
                        (Step::Back, Some(WayBack::Walk(to))) => {
                            walk_back = m.last_spot;
                            self.backend
                                .send(ClientOp::Command(kumo_core::ws::Command::Destination(to)));
                            m.returning = Some(tried(m, false));
                        }
                        (Step::Back, Some(WayBack::Join(f, to))) => {
                            let r = tried(m, true);
                            m.join_floor(&self.backend, f, Some(to), None);
                            m.returning = Some(r);
                        }
                        (Step::Hold, _) => {}
                        (Step::GiveUp, _) => {
                            if let Some(r) = &mut m.returning {
                                r.gave_up = true;
                                r.gave_up_connections += 1;
                            }
                        }
                        (Step::Back | Step::Adopt, _) => {
                            if !first
                                && !was_returning
                                && let Some(d) = jump
                            {
                                position_log::log(format_args!(
                                    "connection {connection}: jumped {d:.0} px to {} on Floor {floor}",
                                    position_log::spot(here),
                                ));
                            }
                            if !first && !was_returning && !same_floor {
                                position_log::log(format_args!(
                                    "connection {connection}: Floor {} -> {floor}",
                                    m.last_floor.as_deref().unwrap_or("-"),
                                ));
                            }
                            m.returning = None;
                            m.last_floor = Some(floor);
                            m.last_spot = here;
                        }
                    }
                    if let Some(zone_id) = m.invite_zone.take() {
                        m.moved_by_user();
                        self.backend.send(ClientOp::Command(
                            kumo_core::ws::Command::NavigateToZone { zone_id },
                        ));
                    }
                } else if m.entered != Some(connection) && !m.office.map.floors.is_empty() {
                    // Enter the office as the web client does: the last Floor after a
                    // reconnect, else the home spot, else the first Floor.
                    let uid = m.office.self_uid.clone().unwrap_or_default();
                    let start = start_floor().and_then(|name| {
                        m.office
                            .map
                            .floors
                            .iter()
                            .find(|f| f.name.eq_ignore_ascii_case(&name))
                            .map(|f| f.id.clone())
                    });
                    let target = entry_target(
                        &m.office.map,
                        &uid,
                        m.last_floor.as_deref(),
                        m.last_spot,
                        start,
                    );
                    if let Some((floor, spot)) = target {
                        position_log::log(format_args!(
                            "connection {connection}: no Floor yet, joining {floor} at {}",
                            position_log::spot(spot)
                        ));
                        m.entered = Some(connection);
                        self.backend.send(ClientOp::Join(JoinData {
                            room_name: Some(floor),
                            destination: spot.and_then(|(x, y)| Position::new(x, y).ok()),
                            ..JoinData::default()
                        }));
                    }
                }
                // New people appear where they are; known ones glide (see `on_frame`).
                let here: HashSet<&str> =
                    m.office.map.avatars_here().map(|a| a.id.as_str()).collect();
                m.positions.retain(|id, _| here.contains(id.as_str()));
                m.glides.retain(|id| here.contains(id));
                for a in m.office.map.avatars_here() {
                    m.positions
                        .entry(a.id.clone())
                        .or_insert(Point::new(a.x as f32, a.y as f32));
                }
                if floor_changed {
                    m.positions.clear();
                    m.glides.clear();
                    m.floor_ready = false;
                    m.floor_since = Instant::now();
                    m.walk_target = None;
                    m.follow_me = true;
                    self.floor_notices.clear();
                }
                if let Some((x, y)) = walk_back {
                    m.walk_target = Some((Point::new(x as f32, y as f32), Instant::now()));
                }
                if let Some(pending) = &m.pending_join
                    && m.office.map.current_floor_id() == Some(pending.floor.as_str())
                {
                    // Arrived: now walk (Go to someone on another Floor).
                    if let Some(op) = m.pending_join.take().and_then(|p| p.then) {
                        self.backend.send(op);
                    }
                    if m.password
                        .as_ref()
                        .is_some_and(|p| m.office.map.current_floor_id() == Some(p.floor.as_str()))
                    {
                        m.password = None;
                    }
                }
                if let Some(me) = m.office.map.me()
                    && let Some((target, _)) = m.walk_target
                    && Point::new(me.x as f32, me.y as f32).distance(target) < 60.0
                {
                    m.walk_target = None;
                }
                if m.follow_me
                    && let Some(me) = m.office.map.me()
                    && floor_changed
                {
                    m.camera = m.clamped(crate::ui::map::Camera {
                        center: Point::new(me.x as f32, me.y as f32),
                        ..m.camera
                    });
                    m.camera_goal = None;
                }
                if layout_changed {
                    m.redraw_floor();
                }
                self.join_call_when_ready();
                let images = Task::batch([self.want_office_images(), self.sync_ambience()]);
                let images = Task::batch([images, self.check_privacy()]);
                if calendar_now {
                    return Task::batch([
                        images,
                        Task::done(Message::Account(crate::account::Msg::CalendarTick)),
                    ]);
                }
                return images;
            }
            Event::CallChanged => {
                let before: HashSet<String> = self.others_in_call();
                let was_joined = self.call.phase == kumo_core::call::CallPhase::Joined;
                self.call = self.call_view();
                let joined = self.call.phase == kumo_core::call::CallPhase::Joined;
                if was_joined && !joined {
                    self.mic_asking = None;
                    // A recording's stop is not heard once out of the call (the official client
                    // forgets them on left-meeting too).
                    if let Screen::Main(m) = &mut self.screen {
                        m.present.others_recording.clear();
                    }
                }
                // Out of the call (often by way of Waiting) someone else's screen no longer
                // comes, and the video tick that would see their share end stops too.
                let close_view = matches!(
                    self.call.phase,
                    kumo_core::call::CallPhase::Idle | kumo_core::call::CallPhase::Failed { .. }
                ) && matches!(&self.screen, Screen::Main(m)
                    if m.present.viewing.as_ref().is_some_and(|v| Some(&v.presenter) != m.office.map.self_id.as_ref()));
                // Back in the call: its screens get the whole grace to come back.
                if !was_joined
                    && joined
                    && let Screen::Main(m) = &mut self.screen
                    && let Some(v) = m.present.viewing.as_mut()
                {
                    v.gone_since = None;
                }
                let close = if close_view {
                    self.update_present(crate::present::Msg::CloseView)
                } else {
                    Task::none()
                };
                if self.call.phase == kumo_core::call::CallPhase::Joined {
                    let you_entered = match &mut self.screen {
                        Screen::Main(m) => {
                            if !was_joined {
                                m.moved_at = Some(Instant::now());
                            }
                            m.moved_at.is_some_and(|t| t.elapsed() < YOU_ENTER_WINDOW)
                        }
                        _ => false,
                    };
                    if let Some(sound) = earshot_sound(
                        &before,
                        &self.others_in_call(),
                        was_joined,
                        !self.main_focused(),
                        you_entered,
                        &self.settings,
                    ) {
                        self.chime(sound, true);
                    }
                }
                self.mark_call_tiles();
                let opened = self.open_started_share(was_joined);
                self.update_videos(self.pictures_drawn.cameras);
                if close_view {
                    return close;
                }
                if self.call.phase == kumo_core::call::CallPhase::Joined
                    && !self.call.mic_on
                    && let Some(secs) = test_mic()
                {
                    return Task::batch([
                        opened,
                        Task::done(Message::ToggleMic),
                        Task::perform(
                            crate::os::sleep(std::time::Duration::from_secs(secs)),
                            |_| Message::MicOff,
                        ),
                    ]);
                }
                return opened;
            }
            Event::CallProblem(problem) => {
                self.notify("Camera".into(), problem, false);
                self.call = self.call_view();
            }
            Event::Space(SpaceUpdate::OpenApp { furniture_id }) => {
                return self.app_pushed(furniture_id);
            }
            Event::Space(SpaceUpdate::Cursors(updates)) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.present.pointers.apply(updates, Instant::now());
                }
            }
            Event::Space(SpaceUpdate::Stamp(stamp)) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.present.pointers.stamp(stamp, Instant::now());
                }
            }
            Event::Recording(news) => return self.on_recording(news),
            Event::Broadcast {
                key,
                generation,
                event,
            } => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.on_event(&key, generation, event);
                }
            }
            Event::Space(update) => {
                let effect = match &update {
                    SpaceUpdate::Sound { data, .. } => match crate::sound::server_sound(data) {
                        crate::sound::ServerSound::Effect {
                            url,
                            id,
                            override_mute,
                        } => Some((url, id, override_mute)),
                        _ => None,
                    },
                    _ => None,
                };
                let nudge = matches!(&update, SpaceUpdate::Sound { data, .. } if data["notificationType"] == "nudge");
                self.on_space(update);
                if let Some((url, id, override_mute)) = effect {
                    return self.sound_effect(url, id, override_mute);
                }
                // The nudger's avatar may not be among the Floor's loaded ones.
                if nudge {
                    return self.want_chat_images();
                }
            }
            Event::Chat(event) => return self.on_chat(event),
        }
        Task::none()
    }

    fn on_space(&mut self, update: SpaceUpdate) {
        match update {
            SpaceUpdate::Sound { data, sender_name } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                match data["notificationType"].as_str() {
                    Some("nudge") => self.chime(Sound::Nudge, self.settings.sound_nudges),
                    Some("doorKnock") => self.chime(Sound::Knock, self.settings.sound_knocks),
                    Some("doorOpen") => self.chime(Sound::DoorOpen, self.settings.sound_doors),
                    Some("doorClose") => self.chime(Sound::DoorClose, self.settings.sound_doors),
                    _ => {}
                }
                match data["notificationType"].as_str() {
                    Some("nudge") if self.settings.notify_nudges => {
                        self.nudge_card(&data, &who);
                        self.system_notification(&format!("{who} nudged you"), "");
                    }
                    Some("doorKnock") => {
                        let person_key = kumo_core::space::session::sender_ids(&data)
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        if let Screen::Main(m) = &mut self.screen {
                            let person = person_key.clone();
                            let text = |k: &str| data[k].as_str().map(String::from);
                            let kind = PromptKind::Knock {
                                zone: text("zoneId"),
                                wall: text("wallSegmentId"),
                            };
                            m.push_prompt(kind, person, who.clone());
                        }
                        let title = format!("{who} knocked on the Door");
                        if self.settings.notify_nudges {
                            self.system_notification(&title, "");
                        }
                        let avatar = match &self.screen {
                            Screen::Main(m) => {
                                m.office.person(&person_key).map(|p| p.avatar_url.clone())
                            }
                            _ => None,
                        };
                        let action = crate::inbox::Action::Person {
                            key: person_key.clone(),
                        };
                        self.log(crate::inbox::Item::new(title, action).from(
                            person_key,
                            who.clone(),
                            avatar.unwrap_or_default(),
                        ));
                    }
                    _ => {}
                }
            }
            SpaceUpdate::FollowRequest {
                requester_id,
                sender_name,
            } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                if let Screen::Main(m) = &mut self.screen {
                    m.push_prompt(PromptKind::Follow, requester_id.clone(), who.clone());
                }
                let avatar = match &self.screen {
                    Screen::Main(m) => m.office.person(&requester_id).map(|p| p.avatar_url.clone()),
                    _ => None,
                };
                let new = crate::inbox::Item::new(
                    format!("{who} requested you to follow"),
                    crate::inbox::Action::Person {
                        key: requester_id.clone(),
                    },
                )
                .from(requester_id, who.clone(), avatar.unwrap_or_default());
                self.notify_logged(String::new(), false, new);
            }
            SpaceUpdate::SessionMessage {
                chat,
                sender_id,
                sender_name,
                text,
            } => {
                let sender = sender_name.unwrap_or_else(|| "Someone".into());
                let focused = self.main_focused();
                let mut seen = false;
                if let Screen::Main(m) = &mut self.screen {
                    m.session.push(SessionLine {
                        chat,
                        sender: sender.clone(),
                        text: text.clone(),
                        at: kumo_core::platform::now_ms() as i64,
                        mine: false,
                    });
                    seen = m.session_line_arrived(chat, focused);
                    if m.session.len() > 500 {
                        m.session.drain(..100);
                    }
                }
                if seen {
                    return;
                }
                self.chime(Sound::Message, self.settings.sound_floor_chat);
                let title = match chat {
                    SessionChat::Public => format!("{sender} in Public Chat"),
                    SessionChat::Nearby => format!("{sender} nearby"),
                    SessionChat::Private => format!("{sender} (private)"),
                };
                if self.posts_to_system() {
                    // One per Floor chat: a busy Public Chat would fill Notification Center.
                    crate::notify::show_replacing(&title, &text, &format!("kumo-floor-{chat:?}"));
                }
                let (avatar_url, space, floor) = match &self.screen {
                    Screen::Main(m) => (
                        m.office
                            .person(&sender_id)
                            .map(|p| p.avatar_url.clone())
                            .unwrap_or_default(),
                        m.space.name.clone(),
                        m.office.map.current_floor_id().map(str::to_owned),
                    ),
                    _ => Default::default(),
                };
                let place = match chat {
                    SessionChat::Public => "Public Chat",
                    SessionChat::Nearby => "Nearby",
                    SessionChat::Private => "Private",
                };
                // Office avatars are loaded already.
                let note = crate::cards::Note {
                    target: crate::cards::Target::Floor {
                        chat,
                        space,
                        floor,
                        sender: sender_id.clone(),
                    },
                    sender_id,
                    sender_name: sender,
                    avatar_url,
                    place: Some(place.into()),
                    preview: crate::cards::preview(&text, None, |_| None),
                };
                self.log_note(&note, None);
                self.cards.push(note, Instant::now());
            }
            SpaceUpdate::FloorEntry { message } => {
                // As in the official app: no chime on a busy Floor.
                let few = matches!(&self.screen, Screen::Main(m) if m.office.map.avatars_here().count() < 30);
                self.chime(Sound::Enter, self.settings.sound_enter && few);
                if self.settings.notify_floor_entries {
                    self.system_notification(&message, "");
                    // A presentation over the window, a Floor still loading or Settings hides the dock.
                    let dock_shown = matches!(&self.screen, Screen::Main(m)
                        if m.floor_ready
                            && m.office.map.current_floor().is_some()
                            && !(m.present.viewing.is_some() && m.present.place.fills())
                            && !m.settings_dialog.value());
                    if dock_shown {
                        self.floor_notice(message);
                    } else if self.main_focused() {
                        self.toast(message, "");
                    }
                }
            }
            SpaceUpdate::Broadcast {
                kind, sender_name, ..
            } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                let what = match kind {
                    kumo_core::space::BroadcastKind::Screen => "is presenting",
                    kumo_core::space::BroadcastKind::Camera => "is broadcasting",
                };
                let body = if !crate::calls::AVAILABLE {
                    "Watch it in the Kumospace app."
                } else if self.privacy_hidden.broadcasts {
                    "Hidden while your status is Away or Focusing."
                } else if self.settings.watch_broadcasts {
                    "Kumo shows it over the map."
                } else {
                    "Turn on Watch Broadcasts in Settings to see it here."
                };
                let new =
                    crate::inbox::Item::new(format!("{who} {what}"), crate::inbox::Action::None);
                self.notify_logged(body.into(), true, new);
            }
            SpaceUpdate::AccessRequest { name, .. } => {
                let admin = matches!(&self.screen, Screen::Main(m) if kumo_core::admin::is_admin(m.office.my_role()));
                if admin {
                    self.chime(Sound::Knock, self.settings.sound_knocks);
                    let new = crate::inbox::Item::new(
                        format!("{name} is asking to join"),
                        crate::inbox::Action::People,
                    );
                    self.notify_logged("Let them in from People.".into(), true, new);
                }
            }
            SpaceUpdate::Notice(text) => self.notice_logged(text, ""),
            SpaceUpdate::HostMuted => {
                // The web client turns the microphone off without a word; Kumo says why.
                self.backend.calls.set_mic(false);
                let room = match &self.screen {
                    Screen::Main(m) => m.office.map.me().and_then(|me| {
                        let zone = m.office.map.zones.get(me.zone_id.as_ref()?)?;
                        zone.mute_on_enter.then(|| zone.name.clone())
                    }),
                    _ => None,
                };
                match room {
                    Some(name) => self.notice_logged(
                        "You were muted",
                        format!("{name} mutes people as they enter. Turn your mic on when you want to talk."),
                    ),
                    None => self.notice_logged("You were muted", "A host turned your microphone off."),
                }
            }
            SpaceUpdate::Error { code, message } => {
                let password = matches!(
                    code.as_str(),
                    "ROOM_PASSWORD_REQUIRED" | "ROOM_PASSWORD_INCORRECT"
                );
                if password
                    && let Screen::Main(m) = &mut self.screen
                    && let Some(floor) = m.pending_join.as_ref().map(|p| p.floor.clone())
                {
                    m.password = Some(PasswordPrompt {
                        floor,
                        draft: String::new(),
                        wrong: code == "ROOM_PASSWORD_INCORRECT",
                    });
                    return;
                }
                let body = if message.is_empty() { code } else { message };
                self.notice("Kumospace", body);
            }
            _ => {}
        }
    }

    fn on_chat(&mut self, event: ChatEvent) -> Task<Message> {
        match event {
            ChatEvent::ChannelsChanged => {
                let channels = self.backend.with_chat(|c| c.channels().unwrap_or_default());
                if let (Screen::Main(m), Some(channels)) = (&mut self.screen, channels) {
                    // Read elsewhere (a phone, the official app): its cards close. Only a drop to
                    // 0 tells: thread replies and the open channel never count as unread.
                    let now = Instant::now();
                    let before: std::collections::HashMap<&str, u64> = m
                        .channels
                        .iter()
                        .map(|o| (o.url.as_str(), o.unread))
                        .collect();
                    for c in &channels {
                        if c.unread == 0 && before.get(c.url.as_str()).is_some_and(|&n| n > 0) {
                            self.cards.seen(
                                &crate::cards::Target::Chat {
                                    channel_url: c.url.clone(),
                                    parent_id: None,
                                },
                                now,
                            );
                            crate::notify::withdraw_conversation(&c.url);
                            m.inbox.mark_read_where(|a| {
                                matches!(a, crate::inbox::Action::Chat { channel_url, .. } if *channel_url == c.url)
                            });
                        }
                    }
                    m.channels = channels;
                    if m.self_id.is_empty()
                        && let Some(id) = self.backend.with_chat(|c| c.self_id())
                    {
                        m.self_id = id;
                    }
                }
                return self.want_chat_images();
            }
            ChatEvent::MessagesChanged { channel_url } => {
                let is_open = matches!(&self.screen, Screen::Main(m) if m.chat.open.as_deref() == Some(channel_url.as_str()));
                let windows = self.popouts_of(&channel_url);
                if is_open {
                    self.reload_messages();
                }
                for id in &windows {
                    self.with_pane(*id, |app| app.reload_messages());
                }
                if is_open || !windows.is_empty() {
                    return self.want_chat_images();
                }
            }
            ChatEvent::Typing {
                channel_url,
                user_names,
                quiet_ms,
            } => {
                if let Screen::Main(m) = &mut self.screen {
                    let now = Instant::now();
                    let heard = now
                        .checked_sub(std::time::Duration::from_millis(quiet_ms))
                        .unwrap_or(now);
                    m.typing.set(channel_url, user_names, heard);
                }
            }
            ChatEvent::Connection(state) => {
                if let Screen::Main(m) = &mut self.screen {
                    let was = std::mem::replace(&mut m.connection, state);
                    if state == kumo_core::chat::ConnectionState::Online
                        && was != kumo_core::chat::ConnectionState::Online
                    {
                        return self.unread_cards();
                    }
                }
            }
            ChatEvent::Incoming(msg) => {
                if let Screen::Main(m) = &mut self.screen
                    && msg.parent_id.is_none()
                {
                    m.carded.insert(msg.channel_url.clone(), msg.message_id);
                }
                let watching = self.seen_channels().contains(&msg.channel_url);
                // Shown even with message notifications off.
                if msg.sender_id.is_empty()
                    && msg.category == kumo_core::chat::ChannelCategory::Direct
                    && let Some(id) = recording_ready(&msg.text)
                {
                    return if watching {
                        Task::none()
                    } else {
                        self.recording_card(id, msg.channel_url.clone())
                    };
                }
                let direct = matches!(
                    msg.category,
                    kumo_core::chat::ChannelCategory::Direct
                        | kumo_core::chat::ChannelCategory::Group
                );
                let wanted = (direct && self.settings.notify_messages)
                    || (msg.mentions_me && self.settings.notify_mentions);
                if !watching {
                    if msg.mentions_me {
                        self.chime(Sound::Mention, self.settings.sound_mentions);
                    } else {
                        self.chime(Sound::Message, direct && self.settings.sound_direct);
                    }
                }
                if wanted && !watching {
                    return self.message_card(&msg);
                }
            }
            ChatEvent::Reacted(reaction) => {
                if self.settings.notify_reactions
                    && !self.seen_channels().contains(&reaction.channel_url)
                {
                    return self.reaction_card(&reaction);
                }
            }
            ChatEvent::Error(_) => {}
        }
        Task::none()
    }
}

/// The recording a message's link is to (Kumospace's "Your recording has completed! Download it
/// here: https://www.kumospace.com/recordings/<id>").
pub(super) fn recording_ready(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
        .map(|word| {
            word.trim_start_matches(['[', '\'', '"'])
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ']', '\'', '"'])
        })
        .find_map(crate::desktop::recording_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn a_finished_recording_message_names_its_recording() {
        assert_eq!(
            recording_ready(
                "Your recording has completed! Download it here: \
                 https://www.kumospace.com/recordings/8edfc733-1b10-4d1b-911e-e738eca8a766"
            )
            .as_deref(),
            Some("8edfc733-1b10-4d1b-911e-e738eca8a766")
        );
        let id = "0d6b6d2e-5f39-4c1e-9d0a-2b7c1f3e4a51";
        for text in [
            format!("[here](https://www.kumospace.com/recordings/{id})"),
            format!("Download it: https://www.kumospace.com/recordings/{id}."),
            format!("\"https://www.kumospace.com/recordings/{id}\"!"),
        ] {
            assert_eq!(recording_ready(&text).as_deref(), Some(id), "{text}");
        }
        assert_eq!(
            recording_ready("https://www.kumospace.com/recordings/shared"),
            None
        );
        assert_eq!(recording_ready("Your recording has completed!"), None);
        assert_eq!(recording_ready("see https://www.kumospace.com/demo"), None);
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn settings(range: bool, mine: bool) -> Settings {
        Settings {
            sound_range: range,
            sound_range_mine: mine,
            ..Settings::default()
        }
    }

    #[test]
    fn you_walk_up_to_someone_while_in_front() {
        let on = settings(true, true);
        let (a, ab) = (set(&["a"]), set(&["a", "b"]));
        assert_eq!(
            earshot_sound(&a, &ab, true, false, true, &on),
            Some(Sound::RangeEnter)
        );
        // Turned off, or nobody new, or you stood still: nothing in front.
        assert_eq!(
            earshot_sound(&a, &ab, true, false, true, &settings(true, false)),
            None
        );
        assert_eq!(earshot_sound(&ab, &ab, true, false, true, &on), None);
        assert_eq!(earshot_sound(&a, &ab, true, false, false, &on), None);
        // Walking away rings nothing in front.
        assert_eq!(earshot_sound(&ab, &a, true, false, true, &on), None);
    }

    #[test]
    fn background_keeps_the_official_sounds() {
        let (a, ab) = (set(&["a"]), set(&["a", "b"]));
        let only_range = settings(true, false);
        assert_eq!(
            earshot_sound(&a, &ab, true, true, false, &only_range),
            Some(Sound::RangeEnter)
        );
        assert_eq!(
            earshot_sound(&ab, &a, true, true, false, &only_range),
            Some(Sound::RangeLeave)
        );
        assert_eq!(
            earshot_sound(&a, &ab, true, true, false, &settings(false, true)),
            None
        );
        assert_eq!(
            earshot_sound(&a, &ab, true, true, true, &settings(false, true)),
            Some(Sound::RangeEnter)
        );
    }

    #[test]
    fn joining_where_people_are() {
        let on = settings(true, true);
        let (none, a) = (set(&[]), set(&["a"]));
        // People already shown while Joining count as you entering.
        assert_eq!(
            earshot_sound(&a, &a, false, false, true, &on),
            Some(Sound::RangeEnter)
        );
        // An empty call rings nothing; its people arriving in a later event do (within the window).
        assert_eq!(earshot_sound(&none, &none, false, false, true, &on), None);
        assert_eq!(
            earshot_sound(&none, &a, true, false, true, &on),
            Some(Sound::RangeEnter)
        );
    }

    #[test]
    fn a_reconnect_placed_elsewhere_goes_back() {
        let spot = Some((3000.0, 400.0));
        let back = |floor, here, exists| way_back(floor, here, Some("office"), exists, spot);
        let to_spot = Position::new(3000.0, 400.0).unwrap();
        assert_eq!(
            back("office", (100.0, 5000.0), true),
            Some(WayBack::Walk(to_spot)),
            "the entrance of your Floor: walk"
        );
        assert_eq!(
            back("lobby", (100.0, 5000.0), true),
            Some(WayBack::Join("office".into(), to_spot)),
            "another Floor: join yours"
        );
        assert_eq!(
            back("office", (3040.0, 430.0), true),
            None,
            "where you stood"
        );
        assert_eq!(back("lobby", (1.0, 1.0), false), None, "your Floor is gone");
        assert_eq!(
            way_back("office", (1.0, 1.0), Some("office"), true, None),
            None,
            "no spot yet"
        );
    }

    #[test]
    fn a_way_back_is_tried_a_few_times_then_let_go() {
        use std::time::Duration;
        let r = |tries, join, gave_up, gave_up_connections| Returning {
            since: Instant::now(),
            tries,
            join,
            gave_up,
            gave_up_connections,
        };
        let late = WALK_FOR + Duration::from_secs(1);
        let soon = Duration::from_secs(1);
        let walking = r(1, false, false, 0);
        assert_eq!(
            step(true, false, None, soon, false),
            Step::Back,
            "a new connection"
        );
        assert_eq!(
            step(true, false, Some(&r(3, false, true, 1)), soon, false),
            Step::Back,
            "a new connection after one that gave up"
        );
        assert_eq!(
            step(true, true, None, soon, false),
            Step::Adopt,
            "following"
        );
        assert_eq!(
            step(false, false, None, soon, false),
            Step::Adopt,
            "walking around"
        );
        assert_eq!(
            step(false, false, None, soon, true),
            Step::Back,
            "moved unasked"
        );
        assert_eq!(
            step(false, false, Some(&walking), soon, false),
            Step::Hold,
            "under way"
        );
        assert_eq!(
            step(false, false, Some(&walking), late, false),
            Step::Back,
            "again"
        );
        assert_eq!(
            step(false, false, Some(&r(1, true, false, 0)), late, false),
            Step::Adopt,
            "a join is not sent again"
        );
        assert_eq!(
            step(false, false, Some(&r(TRIES, false, false, 0)), late, false),
            Step::GiveUp,
            "out of tries"
        );
        assert_eq!(
            step(false, false, Some(&r(TRIES, false, true, 1)), late, false),
            Step::Hold,
            "gave up on this connection"
        );
        assert_eq!(
            step(false, false, Some(&r(TRIES, false, false, 1)), late, false),
            Step::Adopt,
            "gave up on two connections: the spot cannot be reached"
        );
        assert_eq!(
            step(false, true, Some(&walking), soon, false),
            Step::Adopt,
            "you joined elsewhere or follow someone"
        );
        let joining = r(1, true, false, 0);
        assert_eq!(
            step(false, false, Some(&joining), soon, false),
            Step::Hold,
            "joining"
        );
        assert_eq!(
            step(true, false, Some(&joining), soon, false),
            Step::Adopt,
            "a join back is not sent again on the next connection"
        );
    }

    #[test]
    fn only_an_unasked_move_soon_after_a_restore_is_stray() {
        use std::time::Duration;
        let soon = Duration::from_secs(5);
        assert!(moved_unasked(false, true, true, soon, false));
        assert!(
            !moved_unasked(true, true, true, soon, false),
            "the first placement"
        );
        assert!(
            !moved_unasked(false, false, true, soon, false),
            "no reconnectAs: an entry join"
        );
        assert!(!moved_unasked(false, true, false, soon, false), "no move");
        assert!(
            !moved_unasked(false, true, true, SETTLE, false),
            "long after"
        );
        assert!(!moved_unasked(false, true, true, soon, true), "you moved");
    }

    #[test]
    fn a_reconnect_goes_back_to_where_you_stood() {
        use kumo_core::space::{FloorInfo, FloorMap, SpawnHome};
        let floor = |id: &str| FloorInfo {
            id: id.into(),
            ..FloorInfo::default()
        };
        let map = FloorMap {
            floors: std::sync::Arc::new(vec![floor("lobby"), floor("office")]),
            spawn_homes: std::sync::Arc::new(
                [(
                    "me".to_string(),
                    SpawnHome {
                        floor_id: "lobby".into(),
                        x: 1.0,
                        y: 2.0,
                    },
                )]
                .into(),
            ),
            ..FloorMap::default()
        };
        let spot = Some((300.0, 400.0));
        assert_eq!(
            entry_target(&map, "me", Some("office"), spot, Some("lobby".into())),
            Some(("office".into(), spot))
        );
        assert_eq!(
            entry_target(&map, "me", None, None, Some("office".into())),
            Some(("office".into(), None))
        );
        assert_eq!(
            entry_target(&map, "me", None, None, None),
            Some(("lobby".into(), Some((1.0, 2.0))))
        );
        assert_eq!(
            entry_target(&map, "me", Some("deleted"), spot, None),
            Some(("lobby".into(), Some((1.0, 2.0))))
        );
    }
}
