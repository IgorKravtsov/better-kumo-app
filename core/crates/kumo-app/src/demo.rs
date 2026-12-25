//! Offline Floor for development: `KUMO_DEMO_FLOOR=<dir> kumo` draws a Floor from JSON dumps of
//! the Kumospace desktop app's Redux store (`space.spaceConfig`, `space.zones`,
//! `space.furniture`, `users.usersMap`, as `kumo-cdp.mjs state <path>` prints them), without
//! signing in or connecting. Nothing is sent anywhere.

use std::path::Path;

use kumo_core::ClientOp;
use kumo_core::chat::{ChannelRow, MemberRow, MessageRow, MessageState, ReactionRow};
use kumo_core::space::SpaceState;
use kumo_core::ws::{Command, ServerOp};
use serde_json::{Value, json};

#[cfg(not(target_arch = "wasm32"))]
pub const ENV: &str = "KUMO_DEMO_FLOOR";

/// `KUMO_DEMO_FLOOR=builtin` (or `?demo` on the browser build's page): a small made-up Floor
/// built into Kumo instead of the dumps, so the demo needs no files.
pub const BUILTIN: &str = "builtin";

pub fn dir() -> Option<std::path::PathBuf> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::var_os(ENV).map(Into::into)
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::query("demo").map(|_| BUILTIN.into())
    }
}

fn read(dir: &Path, name: &str) -> Value {
    if dir == Path::new(BUILTIN) {
        return builtin(name);
    }
    std::fs::read_to_string(dir.join(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

/// The built-in Floor's picture: an animated GIF made by Kumo itself ([`picture`]), so the
/// demo shows a moving picture on the Floor without fetching one.
pub const PICTURE_GIF: &str = "https://pictures.demo.invalid/wave.gif";

/// The bytes of a picture the demo makes itself instead of fetching it.
pub fn picture(url: &str) -> Option<Vec<u8>> {
    (url == PICTURE_GIF && dir().is_some()).then(wave_gif)
}

/// A ball crossing a framed card and back, 16 frames of 80 ms.
fn wave_gif() -> Vec<u8> {
    use crate::theme;
    const W: u32 = 160;
    const H: u32 = 120;
    const FRAMES: u32 = 16;
    let rgba = |c: iced::Color| image::Rgba(c.into_rgba8());
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
        let _ = enc.set_repeat(image::codecs::gif::Repeat::Infinite);
        for i in 0..FRAMES {
            let phase = i as f32 / FRAMES as f32 * std::f32::consts::TAU;
            let (cx, cy) = (
                W as f32 / 2.0 + phase.sin() * 48.0,
                H as f32 / 2.0 - phase.cos().abs() * 24.0 + 12.0,
            );
            let img = image::RgbaImage::from_fn(W, H, |x, y| {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                if x < 6 || y < 6 || x >= W - 6 || y >= H - 6 {
                    rgba(theme::INK)
                } else if (fx - cx).hypot(fy - cy) <= 18.0 {
                    rgba(theme::DARK.primary)
                } else if y >= H - 22 && x < 6 + (W - 12) * (i + 1) / FRAMES {
                    rgba(theme::DARK.mention)
                } else {
                    rgba(theme::ZONE_FILL)
                }
            });
            let delay = image::Delay::from_numer_denom_ms(80, 1);
            let _ = enc.encode_frame(image::Frame::from_parts(img, 0, 0, delay));
        }
    }
    out
}

/// The built-in Floor: four rooms around an open area, a few colleagues, and a GIF hung as a
/// picture beside you.
fn builtin(name: &str) -> Value {
    let room = |id: &str, name: &str, x: i32, y: i32, w: i32, h: i32, open: bool| {
        json!({"id": id, "x": x, "y": y, "width": w, "height": h, "displayName": name,
        "status": if open { "open" } else { "closed" }, "type": "office",
        "wallSegments": [
            {"id": format!("{id}-n"), "x": 0, "y": 0, "width": w, "height": 24, "behavior": {"type": "none"}},
            {"id": format!("{id}-w"), "x": 0, "y": 0, "width": 24, "height": h, "behavior": {"type": "none"}},
            {"id": format!("{id}-e"), "x": w - 24, "y": 0, "width": 24, "height": h, "behavior": {"type": "none"}},
            {"id": format!("{id}-s1"), "x": 0, "y": h - 24, "width": w / 2 - 60, "height": 24, "behavior": {"type": "none"}},
            {"id": format!("{id}-door"), "x": w / 2 - 60, "y": h - 24, "width": 120, "height": 24, "behavior": {"type": "door"}},
            {"id": format!("{id}-s2"), "x": w / 2 + 60, "y": h - 24, "width": w / 2 - 60, "height": 24, "behavior": {"type": "none"}}
        ]})
    };
    let person = |id: &str, name: &str, x: i32, y: i32, zone: Option<&str>, availability: &str| {
        json!({"id": id, "type": "user", "x": x, "y": y, "zoneId": zone, "roomName": "demo-floor",
            "name": name, "userStatus": {"availability": availability}})
    };
    match name {
        "spaceConfig.json" => json!({"uid": "demo", "rooms": [{
            "id": "demo-floor", "displayName": "Demo floor", "width": 2400, "height": 1600,
            "audioRange": 400, "features": {"fog": true}
        }]}),
        "zones.json" => {
            let rooms = [
                room("rose", "Rose Office", 200, 150, 600, 450, true),
                room("oak", "Oak Room", 900, 150, 600, 450, false),
                room("pine", "Pine Room", 1600, 150, 600, 450, true),
                room("lounge", "Lounge", 900, 1000, 700, 450, true),
            ];
            Value::Object(
                rooms
                    .into_iter()
                    .map(|z| (z["id"].as_str().unwrap_or_default().to_string(), z))
                    .collect(),
            )
        }
        "usersMap.json" => {
            let mut me = person(SELF_ID, "You", 1200, 800, None, "available");
            me["self"] = json!(true);
            let mut eve = person("eve", "Eve Moss", 1150, 1250, Some("lounge"), "available");
            eve["drink"] = json!({"type": "pepperoniPizza", "remaining": 0.6});
            let mut finn = person("finn", "Finn Hale", 1700, 850, None, "available");
            finn["drink"] = json!({"type": "coffee", "remaining": 1});
            let people = [
                me,
                person("amy", "Amy Lee", 400, 350, Some("rose"), "available"),
                person("bob", "Bob Stone", 520, 380, Some("rose"), "available"),
                person("cleo", "Cleo Park", 1150, 350, Some("oak"), "focusing"),
                person("dan", "Dan Ruiz", 1800, 400, Some("pine"), "away"),
                eve,
                finn,
            ];
            Value::Object(
                people
                    .into_iter()
                    .map(|p| (p["id"].as_str().unwrap_or_default().to_string(), p))
                    .collect(),
            )
        }
        // Things to click and hear, with the official app's pictures and sounds (fetched from
        // Kumospace's public asset host like any Floor's).
        "furniture.json" => {
            let item = |id: &str,
                        title: &str,
                        x: i32,
                        y: i32,
                        size: (i32, i32, i32),
                        image: &str,
                        behavior: Value| {
                json!({"id": id, "title": title, "x": x, "y": y, "width": size.0,
                    "height": size.1, "imgWidth": size.2, "imgHeight": size.2, "elevation": 7,
                    "imageUrl": format!("https://assets.kumospace.com/furniture/{image}/0.png"),
                    "behavior": behavior})
            };
            let picture = json!({"id": "gif-picture", "title": "Picture", "x": 1380, "y": 700,
                "width": 240, "height": 30, "imgWidth": 240, "imgHeight": 180, "elevation": 0,
                "imageUrl": PICTURE_GIF,
                "behavior": {"type": "customImage", "data": {"imageUrl": PICTURE_GIF}}});
            let items = [
                picture,
                item(
                    "coffee",
                    "Coffee Tray",
                    1380,
                    720,
                    (200, 160, 360),
                    "fun/coffee-tray",
                    json!({"type": "drink", "data": {"allowedDrinks": ["coffee"]}}),
                ),
                item(
                    "bar",
                    "Drink Tray",
                    1020,
                    720,
                    (160, 200, 240),
                    "decor/drink-tray-01",
                    json!({"type": "drink", "data":
                        {"allowedDrinks": ["beer", "margarita", "redWine", "whiskey"]}}),
                ),
                item(
                    "snacks",
                    "Snacks",
                    1250,
                    1150,
                    (160, 200, 240),
                    "decor/drink-tray-01",
                    json!({"type": "drink", "data":
                        {"allowedDrinks": ["pepperoniPizza", "cookieStar", "donutGlazed"]}}),
                ),
                item(
                    "cat",
                    "Cat",
                    1200,
                    560,
                    (240, 160, 360),
                    "decor/halloween-2021-cat",
                    json!({"type": "soundEffect", "data": {"action": "playSound",
                        "audioRange": "nearby", "url": "https://assets.kumospace.com/audio/cat.mp3"}}),
                ),
                item(
                    "birds",
                    "Bird Song",
                    1560,
                    900,
                    (80, 120, 160),
                    "decor/desk-plant-01",
                    json!({"type": "staticMusic", "data": {"audioRange": "nearby",
                        "randomizeStart": true,
                        "url": "https://assets.kumospace.com/audio/ambient_05_birds.mp3"}}),
                ),
            ];
            Value::Object(
                items
                    .into_iter()
                    .map(|f| (f["id"].as_str().unwrap_or_default().to_string(), f))
                    .collect(),
            )
        }
        _ => Value::Null,
    }
}

/// `KUMO_DEMO_TOUR=1`: the demo moves by itself, for timing the drawing (`KUMO_FRAME_TRACE`):
/// you walk round the Floor in the server's steps, two others pace, and the zoom, Settings and
/// the panels open and close in turn (see [`tour_steps`]).
pub fn tour() -> bool {
    crate::os::env("KUMO_DEMO_TOUR").is_some_and(|v| v != "0")
}

/// The server moves a walker 75 px every 100 ms (see `glide`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const TOUR_STEP: std::time::Duration = std::time::Duration::from_millis(100);
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const TOUR_STRIDE: f32 = 75.0;

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
type Spot = (f32, f32);

/// The point `distance` along the closed path through `corners`.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn along(corners: &[Spot], distance: f32) -> Spot {
    let legs: Vec<(Spot, Spot, f32)> = corners
        .iter()
        .zip(corners.iter().cycle().skip(1))
        .map(|(a, b)| (*a, *b, ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()))
        .collect();
    let total: f32 = legs.iter().map(|l| l.2).sum();
    if total <= 0.0 {
        return corners.first().copied().unwrap_or_default();
    }
    let mut d = distance.rem_euclid(total);
    for (a, b, len) in &legs {
        if d <= *len {
            let t = d / len;
            return (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        }
        d -= len;
    }
    corners[0]
}

/// Moves the walkers to where they are after `step` server steps: you round the middle of the
/// Floor (any Floor, a dumped one too), and on the built-in one Amy and Finn to and fro.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn tour_step(state: &mut SpaceState, step: u64) {
    let d = step as f32 * TOUR_STRIDE;
    let (w, h) = state
        .map
        .current_floor()
        .map_or((2400.0, 1600.0), |f| (f.width as f32, f.height as f32));
    let me = state.map.self_id.clone().unwrap_or_else(|| SELF_ID.into());
    let round = [
        (w * 0.3, h * 0.45),
        (w * 0.7, h * 0.45),
        (w * 0.7, h * 0.55),
        (w * 0.3, h * 0.55),
    ];
    let walks: [(&str, &[Spot], f32); 3] = [
        (&me, &round, d),
        ("amy", &[(300.0, 350.0), (700.0, 350.0)], d * 0.5),
        ("finn", &[(1700.0, 850.0), (2100.0, 1300.0)], d * 0.7),
    ];
    for (id, corners, distance) in walks {
        let (x, y) = along(corners, distance);
        if let Some(a) = state.map.avatars.get_mut(id) {
            a.x = f64::from(x.round());
            a.y = f64::from(y.round());
        }
    }
}

/// What the tour does besides walking, and when (from the start): zooms that ease, Settings,
/// the chat and the people panel opening and closing.
pub fn tour_steps() -> Vec<(std::time::Duration, crate::app::Message)> {
    use crate::app::Message;
    let s = std::time::Duration::from_millis;
    vec![
        (s(4000), Message::ZoomBy(1.25)),
        (s(5000), Message::ZoomBy(1.0 / 1.25)),
        (s(6000), Message::OpenSettings),
        (s(7000), Message::CloseSettings),
        (s(8000), Message::ToggleChat),
        (s(9000), Message::ToggleChat),
        (s(10000), Message::TogglePeople),
        (s(11000), Message::TogglePeople),
        (s(12000), Message::ZoomBy(1.0 / 1.25)),
        (s(13000), Message::ZoomBy(1.25)),
        // Again: what only the first opening costs.
        (s(14000), Message::OpenSettings),
        (s(15000), Message::CloseSettings),
    ]
}

fn op(name: &str, data: Value) -> Option<ServerOp> {
    ServerOp::parse(&json!({"op": name, "data": data}).to_string()).ok()
}

pub fn load(dir: &Path) -> SpaceState {
    let mut state = SpaceState {
        connected: true,
        ..SpaceState::default()
    };
    let users = read(dir, "usersMap.json");
    let entities: Vec<Value> = users
        .as_object()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    let census: serde_json::Map<String, Value> = entities
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?.to_string(), e.clone())))
        .collect();
    let furniture: Vec<Value> = read(dir, "furniture.json")
        .as_object()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    let ops = [
        op("config", read(dir, "spaceConfig.json")),
        op("census", Value::Object(census)),
        op("entities", Value::Array(entities)),
        op("zones", json!({"created": read(dir, "zones.json")})),
        op("furniture", json!({"furniture": furniture})),
    ];
    for op in ops.into_iter().flatten() {
        state.apply(op);
    }
    account_extras(&mut state);
    state
}

/// The demo user's address, for working out which demo meetings are theirs.
pub const EMAIL: &str = "you@demo.invalid";

fn first_zone(dir: &Path) -> Option<String> {
    read(dir, "zones.json")
        .as_object()?
        .values()
        .filter_map(|z| z["id"].as_str().map(String::from))
        .next_back()
}

fn at(minutes: i64) -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(minutes)).to_string()
}

/// `member_time_zones`' demo answer.
pub fn time_zones(state: &SpaceState) -> std::collections::HashMap<String, jiff::tz::TimeZone> {
    const ZONES: [&str; 4] = [
        "America/New_York",
        "Europe/London",
        "Asia/Kolkata",
        "America/Los_Angeles",
    ];
    let mut uids: Vec<&str> = state
        .people
        .values()
        .filter(|p| !p.is_self)
        .map(|p| p.uid.as_str())
        .collect();
    uids.sort_unstable();
    uids.into_iter()
        .zip(ZONES.iter().cycle())
        .filter_map(|(uid, z)| Some((uid.to_string(), jiff::tz::TimeZone::get(z).ok()?)))
        .collect()
}

/// Made-up profile, calendar and admin data, so those screens show something offline: you are
/// an admin, a guest waits at the door, people have job titles and meetings.
fn account_extras(state: &mut SpaceState) {
    use std::sync::Arc;

    use kumo_core::calendar::{CensusCalendarEvent, events_of};
    use kumo_core::profile::UserProfile;

    let me_key = state.me().map(|p| p.key.clone());
    let self_uid = state.self_uid.get_or_insert_with(|| SELF_ID.into()).clone();
    for p in state.people.values_mut() {
        if p.uid.is_empty() {
            p.uid = if Some(&p.key) == me_key.as_ref() {
                self_uid.clone()
            } else {
                p.key.clone()
            };
        }
    }
    if state.roles.is_empty() {
        state.roles = Arc::new([(self_uid.clone(), "admin".to_string())].into());
    }
    if state.settings.display_name.is_empty() {
        state.settings.display_name = "Demo floor".into();
        state.settings.description = "Where the demo team works".into();
        state.settings.privacy = Some(kumo_core::admin::Privacy::Closed);
        state.settings.allow_guests_present = true;
    }
    let other = state
        .people
        .values()
        .filter(|p| !p.is_self)
        .map(|p| p.uid.clone())
        .min();
    let profile = |job: &str, phone: &str, about: &str| UserProfile {
        job_title: Some(job.into()),
        phone_number: Some(phone.into()),
        description: Some(about.into()),
    };
    let profiles = Arc::make_mut(&mut state.profiles);
    profiles.insert(
        self_uid.clone(),
        profile(
            "Product designer",
            "",
            "Floors, furniture and the odd emoji.",
        ),
    );
    if let Some(uid) = &other {
        profiles.insert(
            uid.clone(),
            profile("Engineer", "+1 (555) 010-2030", "Ask me about calls."),
        );
        let events = events_of(&json!([
            {"id": "o1", "summary": "Planning", "startTime": at(-15), "endTime": at(30)},
            {"id": "o2", "summary": "1:1", "startTime": at(60), "endTime": at(90),
             "isPrivate": true, "shouldShowAsBusy": true, "organizerEmail": "someone@demo.invalid"},
            {"id": "o3", "summary": "Retro", "startTime": at(150), "endTime": at(210)},
        ]));
        Arc::make_mut(&mut state.shared_calendar).insert(uid.clone(), events);
        if let Some(p) = state.people.values_mut().find(|p| &p.uid == uid) {
            p.calendar_event = Some(CensusCalendarEvent {
                name: Some("Planning".into()),
                start_time: at(-15),
                end_time: at(30),
                ..CensusCalendarEvent::default()
            });
        }
    }
    // Status messages, on the map and in the people list.
    for p in state.people.values_mut() {
        if !p.status_message.is_empty() {
            continue;
        }
        if p.is_self {
            p.status_message = "Reviewing the new floor plan".into();
        } else if Some(&p.uid) == other.as_ref() {
            p.status_message = "Lunch with the team, back at 2 — ping me on chat".into();
        }
    }
    state.people.insert(
        "demo-guest".into(),
        kumo_core::space::Person {
            key: "demo-guest".into(),
            uid: "demo-guest".into(),
            name: "Jordan Visitor".into(),
            avatar_url: String::new(),
            availability: "available".into(),
            availability_since: None,
            idle: false,
            zone_id: None,
            floor_id: None,
            is_self: false,
            pending: true,
            calendar_event: None,
            status_message: String::new(),
        },
    );
}

/// Your demo calendar: a meeting going on, one starting in three minutes in a room of the
/// demo Floor, and a video call later.
pub fn calendar_events() -> Vec<Value> {
    let zone = dir().and_then(|d| first_zone(&d));
    let mut soon = json!({
        "id": "m2", "summary": "Team sync", "startTime": at(3), "endTime": at(33),
        "organizerEmail": EMAIL, "location": "Main room"
    });
    if let Some(z) = zone {
        soon["kumoRoom"] = json!({"spaceName": "demo", "zoneId": z});
    }
    vec![
        json!({"id": "m1", "summary": "Design review", "startTime": at(-10), "endTime": at(20),
               "organizerEmail": EMAIL, "attendees": [{"email": EMAIL, "replyStatus": "accepted"}]}),
        soon,
        json!({"id": "m3", "summary": "Customer call", "startTime": at(120), "endTime": at(150),
               "organizerEmail": EMAIL, "location": "https://meet.google.com/abc-defg-hij"}),
    ]
}

/// What one sip or bite takes: the web client draws food in six stages (`round((1 −
/// remaining) · 5)`), so presumably the server takes a fifth.
const SIP_SIZE: f32 = 0.2;

/// What the server sends back to the demo's user besides the office: a clicked sound effect
/// plays (`playSound` with its link).
pub fn reply(state: &SpaceState, op: &ClientOp) -> Vec<kumo_core::space::SpaceUpdate> {
    let ClientOp::InteractFurniture(r) = op else {
        return Vec::new();
    };
    let Some(f) = state
        .map
        .furniture_by_id(&r.furniture_id)
        .filter(|f| f.behavior == "soundEffect")
    else {
        return Vec::new();
    };
    match f.data["url"].as_str() {
        Some(url) => vec![kumo_core::space::SpaceUpdate::Sound {
            data: json!({"notificationType": "other", "url": url}),
            sender_name: None,
        }],
        None => Vec::new(),
    }
}

/// Plays the server's part for what the user does on the demo Floor: Doors open and close,
/// hands go up, follows start and stop, and walking jumps to the spot. Returns whether the
/// office changed.
pub fn echo(state: &mut SpaceState, op: &ClientOp) -> bool {
    let me = state.map.self_id.clone().unwrap_or_default();
    match op {
        ClientOp::OpenDoor(d) | ClientOp::CloseDoor(d) => {
            let open = matches!(op, ClientOp::OpenDoor(_));
            let inside = state.map.me().and_then(|a| a.zone_id.as_deref()) == Some(&d.zone_id);
            if open && !inside {
                // A knock: nobody is behind a demo Door.
                return false;
            }
            if let Some(z) = std::sync::Arc::make_mut(&mut state.map.zones).get_mut(&d.zone_id) {
                z.open = open;
            }
            if let Some(z) = state.zones.get_mut(&d.zone_id) {
                z.open = open;
            }
            true
        }
        ClientOp::SetUserStatus(change) => {
            let availability = change.availability.as_str().to_string();
            if let Some(a) = state.map.avatars.get_mut(&me) {
                a.availability = availability.clone();
            }
            match state.people.values_mut().find(|p| p.is_self) {
                Some(p) => {
                    if p.availability != availability {
                        p.availability_since = Some(kumo_core::platform::now_ms() as i64);
                    }
                    p.availability = availability;
                    p.status_message = change.message.clone();
                    true
                }
                None => false,
            }
        }
        ClientOp::Emote { emoji } => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.emoji = Some(emoji.clone()))
            .is_some(),
        ClientOp::SetHandRaised { is_hand_raised } => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.hand_raised = *is_hand_raised)
            .is_some(),
        ClientOp::FillDrink { drink_type } => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| {
                a.drink = Some(kumo_core::space::Drink {
                    kind: drink_type.clone(),
                    remaining: 1.0,
                })
            })
            .is_some(),
        ClientOp::ConsumeItem => state
            .map
            .avatars
            .get_mut(&me)
            .and_then(|a| {
                let left = a.drink.as_ref()?.remaining - SIP_SIZE;
                match &mut a.drink {
                    Some(d) if left > 0.01 => d.remaining = left,
                    _ => a.drink = None,
                }
                Some(())
            })
            .is_some(),
        ClientOp::DeafenSelf { is_deafened } => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.deafened = *is_deafened)
            .is_some(),
        ClientOp::Command(Command::FollowUser { user_id }) => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.following = Some(user_id.clone()))
            .is_some(),
        ClientOp::Command(Command::StopFollowing { .. }) => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.following = None)
            .is_some(),
        ClientOp::Command(Command::RemoveFollower { user_id }) => state
            .map
            .avatars
            .get_mut(user_id)
            .map(|a| a.following = None)
            .is_some(),
        ClientOp::Command(Command::Destination(p)) => {
            let zone = state.map.zone_at(p.x(), p.y()).map(|z| z.id.clone());
            state
                .map
                .avatars
                .get_mut(&me)
                .map(|a| {
                    (a.x, a.y) = (p.x(), p.y());
                    a.zone_id = zone;
                })
                .is_some()
        }
        _ => false,
    }
}

/// The call extras on show: someone with their sound off, someone on a weak line, a
/// presentation on the Floor (`KUMO_DEMO_SHOW=extras`).
pub fn call_extras(state: &mut SpaceState) {
    let mut others: Vec<String> = state
        .map
        .avatars_here()
        .filter(|a| !a.is_self)
        .map(|a| a.id.clone())
        .collect();
    others.sort();
    if let Some(a) = others.first().and_then(|id| state.map.avatars.get_mut(id)) {
        a.deafened = true;
    }
    if let Some(a) = others.get(1).and_then(|id| state.map.avatars.get_mut(id)) {
        a.network = Some(kumo_core::call::NetworkQuality::Low);
    }
    if let Some(host) = others.get(2).or(others.first()) {
        state.broadcasts.push(kumo_core::space::ActiveBroadcast {
            id: "demo-broadcast".into(),
            kind: kumo_core::space::BroadcastKind::Screen,
            host_id: host.clone(),
            presenter_ids: vec![host.clone()],
            range: Some("room".into()),
            // No Agora channel: the demo never joins one.
            media: None,
        });
    }
}

/// Everyone else with an emoji reaction over their avatar (`KUMO_DEMO_SHOW=emote`).
pub fn reactions(state: &mut SpaceState) {
    let emoji = ["👍", "🎉", "😂", "❤️"].into_iter().cycle();
    let mut others: Vec<_> = state
        .map
        .avatars
        .values_mut()
        .filter(|a| !a.is_self)
        .collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    for (a, e) in others.into_iter().zip(emoji) {
        a.emoji = Some(e.to_string());
    }
}

/// You and every other person with a hand up (`KUMO_DEMO_SHOW=hands`).
pub fn raise_hands(state: &mut SpaceState) {
    let mut ids: Vec<_> = state.map.avatars.keys().cloned().collect();
    ids.sort();
    for (i, id) in ids.iter().enumerate() {
        if let Some(a) = state.map.avatars.get_mut(id)
            && (a.is_self || i % 2 == 0)
        {
            a.hand_raised = true;
        }
    }
}

/// Build mode's catalogs offline: what is on the demo Floor, and two plain rooms (no walls).
pub fn catalogs(state: &SpaceState) -> crate::build::Catalogs {
    use kumo_core::space::build::{StockFurniture, StockZone};
    let mut furniture: Vec<StockFurniture> = Vec::new();
    for f in state.map.furniture.iter() {
        if f.stock_furniture_id.is_empty() || f.behavior == "kiosk" {
            continue;
        }
        match furniture.iter_mut().find(|s| s.id == f.stock_furniture_id) {
            Some(s) => {
                let more = StockFurniture::of_placed(f);
                s.images.extend(more.images);
                s.allowed_rotations = s.images.keys().copied().collect();
            }
            None => furniture.push(StockFurniture::of_placed(f)),
        }
    }
    furniture.sort_by(|a, b| a.title.cmp(&b.title));
    let room = |id: &str, title: &str, w: f64, h: f64| StockZone {
        id: id.into(),
        title: title.into(),
        thumbnail_url: String::new(),
        sizes: [(0, (w, h))].into(),
        images: Default::default(),
    };
    // The demo Floor's items carry no category: guess one from the title, so the sections show.
    for s in &mut furniture {
        if s.category.is_empty() {
            s.category = demo_category(&s.title).into();
        }
    }
    // A sample of the real catalog, for sections, colours and rotations; its pictures come
    // from Kumospace's public asset host, so offline the tiles show initials.
    let sample: Value =
        serde_json::from_str(include_str!("../assets/demo-catalog.json")).unwrap_or_default();
    let list = |k: &str| sample[k].as_array().cloned().unwrap_or_default();
    let mut more: Vec<StockFurniture> = list("furniture")
        .iter()
        .filter_map(StockFurniture::parse)
        .collect();
    // The last two, just released: "Latest Arrivals".
    let now = crate::build::now_secs();
    for (i, s) in more.iter_mut().rev().take(2).enumerate() {
        s.released_at = Some(now - 3600 * (i as i64 + 1));
    }
    furniture.extend(more);
    let groups = list("groups")
        .iter()
        .filter_map(kumo_core::space::build::VariantGroup::parse)
        .collect();
    let mut floorings: Vec<_> = list("floorings")
        .iter()
        .filter_map(kumo_core::space::build::StockBackground::parse)
        .collect();
    kumo_core::space::build::sort_floorings(&mut floorings);
    crate::build::Catalogs {
        furniture,
        groups,
        floorings,
        zones: vec![
            room("demo-office", "Office", 600.0, 600.0),
            room("demo-meeting", "Meeting room", 1000.0, 800.0),
        ],
        walls: Vec::new(),
    }
}

fn demo_category(title: &str) -> &'static str {
    let t = title.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&[
        "chair", "sofa", "couch", "stool", "bench", "seat", "ottoman", "pouf",
    ]) {
        "seating"
    } else if has(&["table", "desk"]) {
        "tables"
    } else if has(&["plant", "tree", "cactus", "flower", "fern", "palm"]) {
        "plants"
    } else if has(&["rug", "carpet", "mat"]) {
        "rugs"
    } else {
        "decor"
    }
}

/// A fresh id for what the demo creates.
pub fn new_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "demo-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// A made-up chat for screenshots and UI work. No real people or messages.
pub const SELF_ID: &str = "demo-me";

fn member(id: &str, name: &str) -> MemberRow {
    MemberRow {
        user_id: id.into(),
        nickname: name.into(),
        profile_url: String::new(),
        is_online: true,
    }
}

pub fn channels() -> Vec<ChannelRow> {
    let me = member(SELF_ID, "You");
    let ch = |url: &str,
              kind: &str,
              title: &str,
              unread: u64,
              mentions: u64,
              at: i64,
              members: Vec<MemberRow>| ChannelRow {
        url: url.into(),
        custom_type: kind.into(),
        raw_name: title.into(),
        title: title.into(),
        cover_url: String::new(),
        member_count: members.len() as u64,
        unread,
        mentions,
        frozen: false,
        last_message_id: 0,
        last_message_at: at,
        last_message_text: String::new(),
        last_sender_name: String::new(),
        members,
    };
    let now = kumo_core::platform::now_ms() as i64;
    vec![
        ch(
            "demo-general",
            "custom",
            "general",
            3,
            0,
            now - 60_000,
            vec![
                me.clone(),
                member("a", "Avery Quinn"),
                member("b", "Rowan Park"),
            ],
        ),
        ch(
            "demo-design",
            "custom",
            "design",
            0,
            0,
            now - 3_600_000,
            vec![me.clone(), member("a", "Avery Quinn")],
        ),
        ch(
            "demo-launch",
            "custom",
            "launch-week",
            5,
            1,
            now - 120_000,
            vec![me.clone(), member("b", "Rowan Park")],
        ),
        ch(
            "demo-random",
            "custom",
            "random",
            0,
            0,
            now - 86_400_000,
            vec![me.clone()],
        ),
        ch(
            "demo-avery",
            "user",
            "Avery Quinn",
            1,
            0,
            now - 30_000,
            vec![me.clone(), member("a", "Avery Quinn")],
        ),
        ch(
            "demo-rowan",
            "user",
            "Rowan Park",
            0,
            0,
            now - 7_200_000,
            vec![me.clone(), member("b", "Rowan Park")],
        ),
        ch(
            "demo-sam",
            "user",
            "Sam Okafor",
            0,
            0,
            now - 90_000_000,
            vec![me.clone(), member("c", "Sam Okafor")],
        ),
        // With people on the Floor, so the sidebar's direct messages have someone online.
        ch(
            "demo-cleo",
            "user",
            "Cleo Park",
            2,
            0,
            now - 600_000,
            vec![me.clone(), member("cleo", "Cleo Park")],
        ),
        ch(
            "demo-dan",
            "user",
            "Dan Ruiz",
            0,
            0,
            now - 5_400_000,
            vec![me.clone(), member("dan", "Dan Ruiz")],
        ),
        ch(
            "demo-amy-sam",
            "group_dms",
            "Amy Lee, Sam Okafor",
            0,
            0,
            now - 10_800_000,
            vec![
                me.clone(),
                member("amy", "Amy Lee"),
                member("c", "Sam Okafor"),
            ],
        ),
        ch(
            "demo-self",
            "user",
            "You (you)",
            0,
            0,
            now - 172_800_000,
            vec![me],
        ),
    ]
}

pub fn messages(url: &str) -> Vec<MessageRow> {
    let now = kumo_core::platform::now_ms() as i64;
    let msg = |id: i64,
               ago_min: i64,
               sender: &str,
               name: &str,
               text: &str,
               reactions: Vec<ReactionRow>,
               replies: u64| MessageRow {
        channel_url: url.into(),
        id,
        state: MessageState::Sent,
        kind: "user".into(),
        created_at: now - ago_min * 60_000,
        updated_at: 0,
        sender_id: sender.into(),
        sender_name: name.into(),
        sender_avatar: String::new(),
        text: text.into(),
        parent_id: 0,
        reply_count: replies,
        reactions,
        file_url: String::new(),
        file_name: String::new(),
        file_type: String::new(),
    };
    let r = |key: &str, ids: &[&str]| ReactionRow {
        key: key.into(),
        user_ids: ids.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        msg(
            1,
            1500,
            "b",
            "Rowan Park",
            "Morning! Standup moved to **10:30** today.",
            vec![],
            0,
        ),
        msg(
            2,
            1498,
            "a",
            "Avery Quinn",
            "Thanks — I'll be in the *Rose Office* after that.",
            vec![r("👍", &["b", SELF_ID])],
            0,
        ),
        msg(
            3,
            42,
            "a",
            "Avery Quinn",
            "New build is up. Release notes: https://example.com/notes",
            vec![],
            2,
        ),
        msg(
            4,
            41,
            "a",
            "Avery Quinn",
            "Can someone check the `kumo-app` memory numbers on Windows?",
            vec![],
            0,
        ),
        msg(
            5,
            12,
            SELF_ID,
            "You",
            "On it. ~170 MB on a full floor on macOS, will compare.",
            vec![r("🎉", &["a", "b"]), r("❤️", &["a"])],
            0,
        ),
        msg(
            6,
            3,
            "b",
            "Rowan Park",
            "Nice. Let's demo it in the launch-week sync ✨",
            vec![],
            0,
        ),
        // Files: a photo Kumo cannot load (shown as the file), and a file of another kind.
        MessageRow {
            file_url: "https://example.invalid/IMG_2041.heic".into(),
            file_name: "IMG_2041.heic".into(),
            file_type: "image/heic".into(),
            kind: "file".into(),
            ..msg(7, 2, "a", "Avery Quinn", "", vec![], 0)
        },
        MessageRow {
            file_url: "https://example.invalid/floor-plan.zip".into(),
            file_name: "floor-plan.zip".into(),
            file_type: "application/zip".into(),
            kind: "file".into(),
            ..msg(8, 1, SELF_ID, "You", "", vec![], 0)
        },
    ]
}

/// Messages that arrive a moment after the demo opens (`KUMO_DEMO_SHOW=cards`), for the
/// message cards: a mention in a channel from someone on the Floor, a GIF in a direct message,
/// a line in Public Chat, someone joining the Floor, a longer direct message and a reply in a
/// direct message's thread.
pub fn incoming() -> Vec<crate::backend::Event> {
    use crate::backend::Event;
    use kumo_core::chat::{ChatEvent, IncomingMessage};
    use kumo_core::space::{SessionChat, SpaceUpdate};
    let channels = channels();
    let reply = |url: &str,
                 parent: Option<i64>,
                 id: i64,
                 sender: &str,
                 name: &str,
                 text: &str,
                 mentions_me: bool| {
        let channel = channels.iter().find(|c| c.url == url);
        Event::Chat(ChatEvent::Incoming(IncomingMessage {
            channel_url: url.into(),
            channel_title: channel.map(|c| c.title.clone()).unwrap_or_default(),
            category: channel.map_or(kumo_core::chat::ChannelCategory::Direct, |c| c.category()),
            message_id: id,
            parent_id: parent,
            created_at: kumo_core::platform::now_ms() as i64,
            sender_id: sender.into(),
            sender_name: name.into(),
            text: text.into(),
            mentions_me,
            channel_is_open: false,
        }))
    };
    let chat = |url: &str, id: i64, sender: &str, name: &str, text: &str, mentions_me: bool| {
        reply(url, None, id, sender, name, text, mentions_me)
    };
    vec![
        chat(
            "demo-launch",
            900,
            "amy",
            "Amy Lee",
            &format!(
                "{} can you **review** the [launch notes](https://example.com/notes) before 3?",
                kumo_core::chat::markdown::mention_markup("user", SELF_ID, "You")
            ),
            true,
        ),
        chat(
            "demo-avery",
            901,
            "a",
            "Avery Quinn",
            "![party](https://media.giphy.com/media/demo/giphy.gif)",
            false,
        ),
        Event::Space(SpaceUpdate::SessionMessage {
            chat: SessionChat::Public,
            sender_id: "cleo".into(),
            sender_name: Some("Cleo Park".into()),
            text: "Pizza in the Lounge in 10 minutes 🍕".into(),
        }),
        Event::Space(SpaceUpdate::FloorEntry {
            message: "Finn Hale joined the Floor".into(),
        }),
        chat(
            "demo-sam",
            902,
            "c",
            "Sam Okafor",
            "Are you free for a quick call about the `kumo-app` release?\nIt's about the Windows build.",
            false,
        ),
        reply(
            "demo-avery",
            Some(3),
            903,
            "a",
            "Avery Quinn",
            "Release notes are updated, see the thread.",
            false,
        ),
    ]
}

/// Nudges that arrive a moment after the demo opens (`KUMO_DEMO_SHOW=nudges`): three from Amy,
/// then one from someone the office does not know (neither Message nor Go to).
pub fn nudges() -> Vec<crate::backend::Event> {
    use kumo_core::space::SpaceUpdate;
    let nudge = |sender: &str, name: &str| {
        crate::backend::Event::Space(SpaceUpdate::Sound {
            data: serde_json::json!({ "notificationType": "nudge", "senderId": sender }),
            sender_name: Some(name.into()),
        })
    };
    vec![
        nudge("amy", "Amy Lee"),
        nudge("amy", "Amy Lee"),
        nudge("amy", "Amy Lee"),
        nudge("someone-away", "Dana Ruiz"),
    ]
}

/// `KUMO_DEMO_SHOT=<file.png>` (with `KUMO_DEMO_SHOT_AFTER=<seconds>`, 6 by default): saves a
/// picture of the demo's window, drawn by Kumo itself, so it needs no screen recording rights.
#[cfg(not(target_arch = "wasm32"))]
pub fn screenshot<M: Send + 'static>(window: iced::window::Id) -> iced::Task<M> {
    let (Some(path), Some(_)) = (std::env::var_os("KUMO_DEMO_SHOT"), dir()) else {
        return iced::Task::none();
    };
    let after = std::env::var("KUMO_DEMO_SHOT_AFTER")
        .ok()
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(6.0);
    iced::Task::perform(
        crate::os::sleep(std::time::Duration::from_secs_f32(after)),
        |_| (),
    )
    .then(move |_| iced::window::screenshot(window))
    .then(move |shot| {
        let saved =
            image::RgbaImage::from_raw(shot.size.width, shot.size.height, shot.rgba.to_vec())
                .map(|img| img.save(&path));
        eprintln!("kumo: demo screenshot {:?}: {saved:?}", path);
        iced::Task::none()
    })
}

pub fn replies(url: &str, parent: i64) -> Vec<MessageRow> {
    let mut rows: Vec<MessageRow> = messages(url).into_iter().take(2).collect();
    for (i, r) in rows.iter_mut().enumerate() {
        r.id = 100 + i as i64;
        r.parent_id = parent;
        r.reactions.clear();
    }
    rows[0].text = "Looks great — the map feels instant now.".into();
    rows[1].text = "Agreed. Shipping it to the team tomorrow.".into();
    rows
}

/// The demo space's recordings (the Recordings list in Settings).
pub fn recordings() -> Vec<kumo_core::recording::Recording> {
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default();
    kumo_core::recording::finished(kumo_core::recording::parse_list(serde_json::json!([
        {"id": "9b2f4c1a-0d3e-4f5a-8b6c-7d8e9f0a1b2c", "status": "finished", "startTimestamp": now - 3600.0 * 26.0,
         "duration": 1845, "roomId": "demo-floor", "firebaseUid": SELF_ID},
        {"id": "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f", "status": "finished", "startTimestamp": now - 3600.0 * 3.0,
         "duration": 312, "roomId": "demo-floor", "firebaseUid": "demo-amy",
         "sharedWithFirebaseUids": [SELF_ID]},
    ])))
}

/// A made-up presentation from the first person in the call, with pointers, a drawing and a
/// stamp on it (`KUMO_DEMO_SHOW=gallery,present`).
pub fn presentation(main: &mut crate::app::Main, call: &mut kumo_core::call::CallView) {
    use kumo_core::space::pointer::{CursorPosition, CursorUpdate, Stamp};
    // Nobody in earshot: the first other person on the Floor joins the made-up call.
    if !call.tiles.iter().any(|t| !t.is_local)
        && let Some(a) = main.office.map.avatars_here().find(|a| !a.is_self)
    {
        call.phase = kumo_core::call::CallPhase::Joined;
        call.tiles.push(kumo_core::call::CallTile {
            key: a.id.clone(),
            participant_id: Some(a.id.clone()),
            name: a.name.clone(),
            avatar: a.avatar_url.clone(),
            presence: kumo_core::desktop::Presence::Offline,
            is_local: false,
            in_call: true,
            mic_on: true,
            has_camera: false,
            has_screen: false,
            speaking: false,
        });
    }
    let Some(tile) = call.tiles.iter_mut().find(|t| !t.is_local) else {
        return;
    };
    tile.has_screen = true;
    let presenter = tile.key.clone();
    let (w, h) = (1280u32, 720u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let slide = y > 120 && y < 600 && x > 120 && x < 1160;
            let (r, g, b) = if slide {
                (245, 246, 250)
            } else {
                (30 + (x / 20) as u8, 40, 70 + (y / 12) as u8)
            };
            let bar = slide && (200..230).contains(&y) && x < 700;
            let (r, g, b) = if bar { (40, 60, 120) } else { (r, g, b) };
            px.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let now = web_time::Instant::now();
    let mut others: Vec<(String, String)> = call
        .tiles
        .iter()
        .filter(|t| !t.is_local && t.key != presenter)
        .map(|t| (t.key.clone(), t.name.clone()))
        .collect();
    // Nobody else watching: two made-up viewers, one drawing and one stamping.
    if others.is_empty() {
        others = vec![
            ("demo-viewer-1".into(), "Dana Viewer".into()),
            ("demo-viewer-2".into(), "Lee Viewer".into()),
        ];
    }
    let mut updates = Vec::new();
    for (i, (key, name)) in others.iter().take(2).enumerate() {
        let at = |x: f64, y: f64, drawing: bool, emoji: Option<&str>| CursorPosition {
            user_id: Some(key.clone()),
            user_name: Some(name.clone()),
            x: Some(x),
            y: Some(y),
            emoji: emoji.map(String::from),
            drawing_color: (emoji.is_none()).then(|| "#EF4444".to_string()),
            is_drawing: drawing.then_some(true),
        };
        let positions = if i == 0 {
            (0..12)
                .map(|k| {
                    at(
                        0.3 + k as f64 * 0.02,
                        0.62 + (k as f64 * 0.5).sin() * 0.03,
                        true,
                        None,
                    )
                })
                .collect()
        } else {
            vec![at(0.7, 0.4, false, Some("1f44d"))]
        };
        updates.push(CursorUpdate {
            presenter_id: presenter.clone(),
            user_id: key.clone(),
            cursor_positions: positions,
        });
    }
    main.present.pointers.apply(updates, now);
    main.present.pointers.stamp(
        Stamp {
            presenter_id: presenter.clone(),
            user_id: main.office.map.self_id.clone().unwrap_or_default(),
            emoji: "1f389".into(),
            x: 0.55,
            y: 0.3,
            timestamp: None,
        },
        now,
    );
    main.present.viewing = Some(crate::present::Viewing {
        presenter,
        frame: Some(crate::ui::screen_texture::ScreenFrame::new(w, h, px)),
        pointer_on: true,
        drawing: false,
        hover: Some((0.42, 0.5)),
        gone_since: None,
    });
    main.gallery = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_catalog_has_sections_colours_and_floorings() {
        let state = load(Path::new(BUILTIN));
        let c = catalogs(&state);
        assert!(c.groups.len() >= 2 && c.floorings.len() >= 2);
        for g in &c.groups {
            assert!(
                g.variants
                    .iter()
                    .all(|v| c.furniture.iter().any(|s| s.id == v.stock_id)),
                "every colour of {} is in the sample",
                g.title
            );
        }
        let seating = kumo_core::space::build::section(&c.furniture, &c.groups, "seating");
        assert!(seating.len() >= 2);
        assert!(c.furniture.iter().any(|s| s.allowed_rotations.len() == 4));
    }

    #[test]
    fn the_tour_walks_round_its_path() {
        let path = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)];
        assert_eq!(along(&path, 0.0), (0.0, 0.0));
        assert_eq!(along(&path, 50.0), (50.0, 0.0));
        assert_eq!(along(&path, 125.0), (100.0, 25.0));
        assert_eq!(along(&path, 300.0), (0.0, 0.0));
        let mut state = load(Path::new(BUILTIN));
        tour_step(&mut state, 1);
        let me = state.map.avatars.get(SELF_ID).expect("you");
        assert_eq!((me.x, me.y), (795.0, 720.0));
    }

    #[test]
    fn the_builtin_floor_needs_no_files() {
        let state = load(Path::new(BUILTIN));
        assert_eq!(state.map.floors.len(), 1);
        assert_eq!(state.map.zones.len(), 4);
        assert_eq!(state.map.avatars.len(), 7);
        assert!(state.map.avatars.contains_key(SELF_ID));
        assert_eq!(state.map.furniture.len(), 6);
        assert!(state.map.avatars["finn"].drink.is_some());

        let picture = state.map.furniture_by_id("gif-picture").unwrap();
        assert_eq!(
            crate::ui::map::gif_sources(picture).collect::<Vec<_>>(),
            [PICTURE_GIF]
        );
    }

    #[test]
    fn the_builtin_picture_is_an_animated_gif() {
        let shape = crate::images::Shape::Picture { w: 120, h: 90 };
        let l = crate::images::prepare(&wave_gif(), shape).unwrap();
        assert!(l.is_animated());
        assert_eq!(l.size(), (120, 90));
    }

    #[test]
    fn trays_fill_sips_empty_and_the_cat_meows() {
        let mut s = load(Path::new(BUILTIN));
        let drink = |s: &SpaceState| s.map.me().unwrap().drink.clone();
        assert!(echo(
            &mut s,
            &ClientOp::FillDrink {
                drink_type: "coffee".into()
            }
        ));
        assert_eq!(drink(&s).unwrap().remaining, 1.0);
        for _ in 0..4 {
            assert!(echo(&mut s, &ClientOp::ConsumeItem));
        }
        assert!((drink(&s).unwrap().remaining - 0.2).abs() < 1e-4);
        assert!(echo(&mut s, &ClientOp::ConsumeItem));
        assert_eq!(drink(&s), None, "the last sip empties it");
        assert!(!echo(&mut s, &ClientOp::ConsumeItem), "nothing in hand");

        let click = |id: &str| {
            ClientOp::InteractFurniture(kumo_core::ws::FurnitureRef {
                furniture_id: id.into(),
                room_id: "demo-floor".into(),
            })
        };
        let meow = reply(&s, &click("cat"));
        let [kumo_core::space::SpaceUpdate::Sound { data, .. }] = meow.as_slice() else {
            panic!("{meow:?}")
        };
        assert!(matches!(
            crate::sound::server_sound(data),
            crate::sound::ServerSound::Effect { url, .. } if url.ends_with("/cat.mp3")
        ));
        assert!(reply(&s, &click("coffee")).is_empty());
    }

    #[test]
    fn loads_a_dumped_floor() {
        let dir = std::env::temp_dir().join(format!("kumo-demo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = |n: &str, v: Value| std::fs::write(dir.join(n), v.to_string()).unwrap();
        w(
            "spaceConfig.json",
            json!({"uid": "s", "rooms": [{"id": "f1", "displayName": "F", "width": 100, "height": 100}]}),
        );
        w(
            "zones.json",
            json!({"z1": {"id": "z1", "x": 0, "y": 0, "width": 50, "height": 50, "displayName": "Room"}}),
        );
        w(
            "furniture.json",
            json!({"d": {"id": "d", "x": 10, "y": 10, "imageUrl": "https://a/d.png"}}),
        );
        w(
            "usersMap.json",
            json!({"me": {"id": "me", "type": "user", "self": true, "name": "Me", "x": 5, "y": 5, "roomName": "f1", "zoneId": "z1"}}),
        );
        let s = load(&dir);
        assert_eq!(s.map.current_floor().unwrap().name, "F");
        assert_eq!(s.map.zones.len(), 1);
        assert_eq!(s.map.furniture.len(), 1);
        assert_eq!(s.me().unwrap().name, "Me");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn echoes_doors_hands_and_follows() {
        use kumo_core::ws::DoorData;
        let mut s = SpaceState::default();
        for (name, data) in [
            (
                "zones",
                json!({"created": {"z1": {"id": "z1", "x": 0, "y": 0, "width": 50, "height": 50,
                    "wallSegments": [{"id": "w1", "x": 25, "y": 50, "width": 20, "height": 10,
                        "behavior": {"type": "door"}}]}}}),
            ),
            (
                "entities",
                json!([{"id": "me", "type": "user", "self": true, "x": 5, "y": 5, "roomName": "f1", "zoneId": "z1"},
                       {"id": "amy", "type": "user", "x": 90, "y": 90, "roomName": "f1", "followingUserId": "me"}]),
            ),
        ] {
            s.apply(op(name, data).unwrap());
        }
        let door = DoorData {
            room_id: "f1".into(),
            zone_id: "z1".into(),
            wall_segment_id: "w1".into(),
        };
        assert!(echo(&mut s, &ClientOp::CloseDoor(door.clone())));
        assert!(!s.map.zones["z1"].open);
        assert!(echo(&mut s, &ClientOp::OpenDoor(door.clone())));
        assert!(s.map.zones["z1"].open);
        assert!(echo(
            &mut s,
            &ClientOp::SetHandRaised {
                is_hand_raised: true
            }
        ));
        assert!(s.map.me().unwrap().hand_raised);
        assert!(echo(
            &mut s,
            &ClientOp::Command(Command::RemoveFollower {
                user_id: "amy".into()
            })
        ));
        assert!(s.map.followers().is_empty());
        let out = kumo_core::ws::Position::new(80.0, 80.0).unwrap();
        assert!(echo(&mut s, &ClientOp::Command(Command::Destination(out))));
        assert_eq!(s.map.me().unwrap().zone_id, None);
        assert!(
            !echo(&mut s, &ClientOp::OpenDoor(door)),
            "from outside it knocks"
        );
    }
}
