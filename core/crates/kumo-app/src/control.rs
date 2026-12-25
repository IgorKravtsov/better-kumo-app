//! The parts of `kumo-cli desktop` that need no window: which settings the CLI may change and
//! how their values are spelled, finding a person, room, Floor or conversation from what was
//! typed, and the changes `watch` reports between two snapshots. `app/control.rs` does the
//! actions themselves with the window's own logic.

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use kumo_core::desktop::control::{ErrorCode, KeyValue, Reply};
use serde_json::{Value, json};

use crate::app::SettingKey;
use crate::settings::{CameraBackground, OwnCamera, ScreenQuality, Settings};

/// How a setting's value is typed and checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    /// A switch, changed through Settings' own toggle (`Message::ToggleSetting`).
    Switch(SettingKey),
    OwnCamera,
    ScreenQuality,
    CameraBackground,
    /// Alert volume in percent.
    Volume,
    IdleMinutes,
    NoticeSeconds,
    ChatTextSize,
    EmojiPickerSize,
    Theme,
}

#[derive(Debug)]
pub struct Entry {
    pub key: &'static str,
    pub ty: Ty,
    pub summary: &'static str,
}

const fn entry(key: &'static str, ty: Ty, summary: &'static str) -> Entry {
    Entry { key, ty, summary }
}

/// The settings the CLI may read and change: plain preferences of this computer. Left out on
/// purpose: being in the call (`call join`/`leave`, it shows you to colleagues), system
/// notifications (the system asks), devices (`devices`), others' privacy (a hidden page),
/// sign-in and anything with a secret.
pub const ENTRIES: &[Entry] = &[
    entry(
        "own_camera",
        Ty::OwnCamera,
        "How sharp your own camera looks to you; others see the same either way",
    ),
    entry(
        "screen_quality",
        Ty::ScreenQuality,
        "The resolution your shared screen is sent at",
    ),
    entry(
        "camera_background",
        Ty::CameraBackground,
        "Behind you on your camera; picture needs one chosen in Settings → Calls first",
    ),
    entry(
        "open_nearby_screens",
        Ty::Switch(SettingKey::OpenNearbyScreens),
        "A share starting in your earshot opens over the window",
    ),
    entry(
        "watch_broadcasts",
        Ty::Switch(SettingKey::Broadcasts),
        "See and hear Broadcasts (viewers are not shown to anyone)",
    ),
    entry(
        "sharpen_screens",
        Ty::Switch(SettingKey::SharpenScreens),
        "Shared screens are drawn sharpened",
    ),
    entry(
        "stop_share_with_view",
        Ty::Switch(SettingKey::StopShareWithView),
        "Closing your own share's window stops sharing",
    ),
    entry(
        "mirror_videos",
        Ty::Switch(SettingKey::MirrorVideos),
        "Cameras show as in a mirror",
    ),
    entry(
        "show_names",
        Ty::Switch(SettingKey::Names),
        "Names under avatars",
    ),
    entry(
        "show_rooms",
        Ty::Switch(SettingKey::RoomNames),
        "Room names over the map",
    ),
    entry(
        "show_minimap",
        Ty::Switch(SettingKey::MiniMap),
        "The Map window",
    ),
    entry(
        "show_place",
        Ty::Switch(SettingKey::PlaceCard),
        "The Floor and room card in the map's corner",
    ),
    entry(
        "double_click_to_walk",
        Ty::Switch(SettingKey::DoubleClickWalk),
        "Walk with a double click (off: one click)",
    ),
    entry(
        "keyboard_shortcuts",
        Ty::Switch(SettingKey::Shortcuts),
        "Single-key shortcuts on the map",
    ),
    entry(
        "close_to_tray",
        Ty::Switch(SettingKey::CloseToTray),
        "Closing the window keeps the app in the tray",
    ),
    entry(
        "monochrome_tray_icon",
        Ty::Switch(SettingKey::MonochromeTrayIcon),
        "A black-and-white menu bar icon (macOS)",
    ),
    entry(
        "notify_messages",
        Ty::Switch(SettingKey::Messages),
        "Alerts for direct messages",
    ),
    entry(
        "notify_mentions",
        Ty::Switch(SettingKey::Mentions),
        "Alerts for @mentions",
    ),
    entry(
        "notify_reactions",
        Ty::Switch(SettingKey::Reactions),
        "Alerts for reactions to your messages",
    ),
    entry(
        "notify_nudges",
        Ty::Switch(SettingKey::Nudges),
        "Alerts for nudges",
    ),
    entry(
        "notify_floor_entries",
        Ty::Switch(SettingKey::FloorEntries),
        "Alerts when someone enters your Floor",
    ),
    entry("sounds", Ty::Switch(SettingKey::Sounds), "All alert sounds"),
    entry(
        "sound_direct",
        Ty::Switch(SettingKey::SoundDirect),
        "Sound for direct messages",
    ),
    entry(
        "sound_mentions",
        Ty::Switch(SettingKey::SoundMentions),
        "Sound for @mentions",
    ),
    entry(
        "sound_floor_chat",
        Ty::Switch(SettingKey::SoundFloorChat),
        "Sound for Nearby and Public Chat",
    ),
    entry(
        "sound_nudges",
        Ty::Switch(SettingKey::SoundNudges),
        "Sound for nudges",
    ),
    entry(
        "sound_knocks",
        Ty::Switch(SettingKey::SoundKnocks),
        "Sound for knocks",
    ),
    entry(
        "sound_enter",
        Ty::Switch(SettingKey::SoundEnter),
        "Sound when someone enters the Floor",
    ),
    entry(
        "sound_doors",
        Ty::Switch(SettingKey::SoundDoors),
        "Sound for your room's Door",
    ),
    entry(
        "sound_range",
        Ty::Switch(SettingKey::SoundRange),
        "Sound when people come into earshot",
    ),
    entry(
        "sound_range_mine",
        Ty::Switch(SettingKey::SoundRangeMine),
        "Sound when you come into someone's earshot",
    ),
    entry(
        "sound_recording",
        Ty::Switch(SettingKey::SoundRecording),
        "Sound when a recording starts",
    ),
    entry(
        "sound_effects",
        Ty::Switch(SettingKey::SoundEffects),
        "Furniture and emoji sounds",
    ),
    entry(
        "ambient_sounds",
        Ty::Switch(SettingKey::AmbientSounds),
        "Looping music furniture near you",
    ),
    entry("sound_volume", Ty::Volume, "Alert volume, 0–100 percent"),
    entry(
        "away_when_idle_minutes",
        Ty::IdleMinutes,
        "Away after this many idle minutes (0: never)",
    ),
    entry(
        "notice_seconds",
        Ty::NoticeSeconds,
        "Seconds a notice stays (0: until closed)",
    ),
    entry("chat_text_size", Ty::ChatTextSize, "Chat text size"),
    entry(
        "emoji_picker_size",
        Ty::EmojiPickerSize,
        "Emoji size in the emoji pickers",
    ),
    entry("theme", Ty::Theme, "The colour theme"),
];

pub fn entry_of(key: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.key == key)
}

/// A checked change, in the app's own types.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Switch(SettingKey, bool),
    OwnCamera(OwnCamera),
    ScreenQuality(ScreenQuality),
    CameraBackground(CameraBackground),
    Volume(u8),
    IdleMinutes(u32),
    NoticeSeconds(u32),
    ChatTextSize(u32),
    EmojiPickerSize(u32),
    Theme(String),
}

pub fn switch(s: &Settings, key: SettingKey) -> bool {
    match key {
        SettingKey::Messages => s.notify_messages,
        SettingKey::Mentions => s.notify_mentions,
        SettingKey::Reactions => s.notify_reactions,
        SettingKey::Nudges => s.notify_nudges,
        SettingKey::FloorEntries => s.notify_floor_entries,
        SettingKey::SystemNotifications => s.system_notifications,
        SettingKey::Names => s.show_names,
        SettingKey::RoomNames => s.show_rooms,
        SettingKey::Calls => s.join_calls,
        SettingKey::CloseToTray => s.close_to_tray,
        SettingKey::MonochromeTrayIcon => s.monochrome_tray_icon,
        SettingKey::DoubleClickWalk => s.double_click_to_walk,
        SettingKey::Shortcuts => s.keyboard_shortcuts,
        SettingKey::MiniMap => s.show_minimap,
        SettingKey::PlaceCard => s.show_place,
        SettingKey::Sounds => s.sounds,
        SettingKey::SoundDirect => s.sound_direct,
        SettingKey::SoundMentions => s.sound_mentions,
        SettingKey::SoundFloorChat => s.sound_floor_chat,
        SettingKey::SoundNudges => s.sound_nudges,
        SettingKey::SoundKnocks => s.sound_knocks,
        SettingKey::SoundEnter => s.sound_enter,
        SettingKey::SoundDoors => s.sound_doors,
        SettingKey::SoundRange => s.sound_range,
        SettingKey::SoundRangeMine => s.sound_range_mine,
        SettingKey::SoundRecording => s.sound_recording,
        SettingKey::SoundEffects => s.sound_effects,
        SettingKey::AmbientSounds => s.ambient_sounds,
        SettingKey::Broadcasts => s.watch_broadcasts,
        SettingKey::StopShareWithView => s.stop_share_with_view,
        SettingKey::OpenNearbyScreens => s.open_nearby_screens,
        SettingKey::SharpenScreens => s.sharpen_screens,
        SettingKey::MirrorVideos => s.mirror_videos,
        SettingKey::PrivacyAway => s.others_privacy.hide_when_away,
        SettingKey::PrivacyFocusing => s.others_privacy.hide_when_focusing,
        SettingKey::PrivacyDoors => s.others_privacy.hide_behind_closed_doors,
        SettingKey::PrivacyOutside => s.others_privacy.hide_outside_closed_room,
        SettingKey::PrivacyBroadcastsAway => s.others_privacy.hide_broadcasts_when_away,
        SettingKey::PrivacyBroadcastsFocusing => s.others_privacy.hide_broadcasts_when_focusing,
    }
}

pub fn own_camera_name(q: OwnCamera) -> &'static str {
    match q {
        OwnCamera::Low => "low",
        OwnCamera::Medium => "medium",
        OwnCamera::High => "high",
    }
}

pub fn screen_quality_name(q: ScreenQuality) -> &'static str {
    match q {
        ScreenQuality::Full => "full",
        ScreenQuality::P1080 => "1080p",
        ScreenQuality::P720 => "720p",
    }
}

pub fn camera_background_name(b: CameraBackground) -> &'static str {
    match b {
        CameraBackground::Off => "off",
        CameraBackground::Blur => "blur",
        CameraBackground::Picture => "picture",
    }
}

/// `on`/`off` and their usual spellings.
pub fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" | "enabled" => Some(true),
        "off" | "false" | "no" | "0" | "disabled" => Some(false),
        _ => None,
    }
}

fn theme_ids(s: &Settings) -> Vec<String> {
    std::iter::once(crate::themes::SYSTEM.to_string())
        .chain(crate::themes::PRESETS.iter().map(|p| p.id.to_string()))
        .chain(s.custom_themes.iter().map(|c| c.id.clone()))
        .collect()
}

impl Ty {
    pub fn type_name(self) -> &'static str {
        match self {
            Ty::Switch(_) => "bool",
            Ty::Volume => "integer",
            Ty::IdleMinutes | Ty::NoticeSeconds | Ty::ChatTextSize | Ty::EmojiPickerSize => {
                "number"
            }
            _ => "choice",
        }
    }

    /// The accepted values, as the CLI spells them.
    pub fn values(self, s: &Settings) -> Vec<String> {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        match self {
            Ty::Switch(_) => names(&["on", "off"]),
            Ty::OwnCamera => OwnCamera::ALL
                .map(own_camera_name)
                .map(String::from)
                .to_vec(),
            Ty::ScreenQuality => ScreenQuality::ALL
                .map(screen_quality_name)
                .map(String::from)
                .to_vec(),
            Ty::CameraBackground => CameraBackground::ALL
                .map(camera_background_name)
                .map(String::from)
                .to_vec(),
            Ty::Volume => names(&["0..100"]),
            Ty::IdleMinutes => crate::idle::MINUTES.map(|m| m.to_string()).to_vec(),
            Ty::NoticeSeconds => crate::settings::NOTICE_SECONDS
                .map(|m| m.to_string())
                .to_vec(),
            Ty::ChatTextSize => crate::settings::CHAT_TEXT_SIZES
                .map(|m| m.to_string())
                .to_vec(),
            Ty::EmojiPickerSize => crate::settings::EMOJI_PICKER_SIZES
                .map(|m| m.to_string())
                .to_vec(),
            Ty::Theme => theme_ids(s),
        }
    }

    /// The value now, as JSON: a bool for switches, a number for numbers, else its name.
    pub fn current(self, s: &Settings) -> Value {
        match self {
            Ty::Switch(k) => json!(switch(s, k)),
            Ty::OwnCamera => json!(own_camera_name(s.own_camera)),
            Ty::ScreenQuality => json!(screen_quality_name(s.screen_quality)),
            Ty::CameraBackground => json!(camera_background_name(s.camera_background)),
            Ty::Volume => json!(s.sound_volume),
            Ty::IdleMinutes => json!(s.away_when_idle_minutes),
            Ty::NoticeSeconds => json!(s.notice_seconds),
            Ty::ChatTextSize => json!(s.chat_text_size),
            Ty::EmojiPickerSize => json!(s.emoji_picker_size),
            Ty::Theme => json!(s.theme),
        }
    }

    pub fn parse(self, v: &str, s: &Settings) -> Option<Change> {
        let lower = v.trim().to_ascii_lowercase();
        let number = || lower.parse::<u32>().ok();
        Some(match self {
            Ty::Switch(k) => Change::Switch(k, parse_bool(v)?),
            Ty::OwnCamera => Change::OwnCamera(
                *OwnCamera::ALL
                    .iter()
                    .find(|q| own_camera_name(**q) == lower)?,
            ),
            Ty::ScreenQuality => {
                // "1080" and "original" read as people say them.
                let lower = match lower.as_str() {
                    "1080" => "1080p",
                    "720" => "720p",
                    "original" | "native" => "full",
                    other => other,
                };
                Change::ScreenQuality(
                    *ScreenQuality::ALL
                        .iter()
                        .find(|q| screen_quality_name(**q) == lower)?,
                )
            }
            Ty::CameraBackground => {
                let lower = match lower.as_str() {
                    "none" | "as-is" => "off",
                    "blurred" => "blur",
                    other => other,
                };
                Change::CameraBackground(
                    *CameraBackground::ALL
                        .iter()
                        .find(|b| camera_background_name(**b) == lower)?,
                )
            }
            Ty::Volume => Change::Volume(u8::try_from(number()?).ok().filter(|v| *v <= 100)?),
            Ty::IdleMinutes => {
                Change::IdleMinutes(number().filter(|m| crate::idle::MINUTES.contains(m))?)
            }
            Ty::NoticeSeconds => Change::NoticeSeconds(
                number().filter(|m| crate::settings::NOTICE_SECONDS.contains(m))?,
            ),
            Ty::ChatTextSize => Change::ChatTextSize(
                number().filter(|m| crate::settings::CHAT_TEXT_SIZES.contains(m))?,
            ),
            Ty::EmojiPickerSize => Change::EmojiPickerSize(
                number().filter(|m| crate::settings::EMOJI_PICKER_SIZES.contains(m))?,
            ),
            Ty::Theme => Change::Theme(theme_ids(s).into_iter().find(|id| *id == v.trim())?),
        })
    }
}

/// A setting for `list` and `get`.
pub fn describe(e: &Entry, s: &Settings) -> Value {
    json!({
        "key": e.key,
        "value": e.ty.current(s),
        "type": e.ty.type_name(),
        "values": e.ty.values(s),
        "summary": e.summary,
    })
}

fn unknown_key(key: &str) -> Value {
    json!({
        "code": "unknown_key",
        "key": key,
        "message": format!("unknown setting \"{key}\"; `kumo-cli desktop settings list` shows them"),
    })
}

/// The values of `keys`, or every unknown key at once.
pub fn get(keys: &[String], s: &Settings) -> Reply {
    let unknown: Vec<Value> = keys
        .iter()
        .filter(|k| entry_of(k).is_none())
        .map(|k| unknown_key(k))
        .collect();
    if !unknown.is_empty() {
        return Reply::error_with(
            ErrorCode::UnknownKey,
            first_message(&unknown),
            json!({ "errors": unknown }),
        );
    }
    let entries: Vec<&Entry> = if keys.is_empty() {
        ENTRIES.iter().collect()
    } else {
        keys.iter().filter_map(|k| entry_of(k)).collect()
    };
    Reply::done(json!({ "settings": entries.iter().map(|e| describe(e, s)).collect::<Vec<_>>() }))
}

fn first_message(errors: &[Value]) -> String {
    let first = errors[0]["message"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    match errors.len() {
        1 => first,
        n => format!("{first} (and {} more)", n - 1),
    }
}

/// Checks the whole set before anything changes: unknown keys, bad values and a key given
/// twice are all reported, and none is applied.
pub fn validate(values: &[KeyValue], s: &Settings) -> Result<Vec<(&'static Entry, Change)>, Reply> {
    if values.is_empty() {
        return Err(Reply::error(
            ErrorCode::BadRequest,
            "nothing to set: give key=value pairs",
        ));
    }
    let mut errors = Vec::new();
    let mut changes: Vec<(&'static Entry, Change)> = Vec::new();
    for (i, kv) in values.iter().enumerate() {
        let Some(e) = entry_of(&kv.key) else {
            errors.push(unknown_key(&kv.key));
            continue;
        };
        if values[..i].iter().any(|o| o.key == kv.key) {
            errors.push(json!({
                "code": "invalid_value",
                "key": kv.key,
                "message": format!("{} is given more than once", kv.key),
            }));
            continue;
        }
        match e.ty.parse(&kv.value, s) {
            Some(c) => changes.push((e, c)),
            None => errors.push(json!({
                "code": "invalid_value",
                "key": kv.key,
                "value": kv.value,
                "allowed": e.ty.values(s),
                "message": format!(
                    "{}: \"{}\" is not one of {}",
                    kv.key,
                    kv.value,
                    e.ty.values(s).join(", ")
                ),
            })),
        }
    }
    if errors.is_empty() {
        return Ok(changes);
    }
    let code = if errors.iter().any(|e| e["code"] == "unknown_key") {
        ErrorCode::UnknownKey
    } else {
        ErrorCode::InvalidValue
    };
    Err(Reply::error_with(
        code,
        first_message(&errors),
        json!({ "errors": errors }),
    ))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Found<T> {
    One(T),
    None,
    Many(Vec<T>),
    /// Names that only contain what was typed, where a whole name or an id is needed.
    Partial(Vec<T>),
}

/// Finds by id first, then by a name equal to `typed` (ignoring case), then (unless `whole`) by
/// a name that contains it. Candidates come as (id, name, item). A confirmed action that reaches
/// someone asks for `whole`: part of a name could mean whoever matches at that moment.
pub fn find<T: Clone>(typed: &str, candidates: &[(String, String, T)], whole: bool) -> Found<T> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Found::None;
    }
    if let Some((_, _, t)) = candidates.iter().find(|(id, _, _)| id == typed) {
        return Found::One(t.clone());
    }
    let lower = typed.to_lowercase();
    let exact = |n: &str| n.to_lowercase() == lower;
    let part = |n: &str| n.to_lowercase().contains(&lower);
    for (partial, pass) in [(false, &exact as &dyn Fn(&str) -> bool), (true, &part)] {
        let mut hits: Vec<T> = candidates
            .iter()
            .filter(|(_, name, _)| pass(name))
            .map(|(_, _, t)| t.clone())
            .collect();
        match hits.len() {
            0 => continue,
            _ if whole && partial => return Found::Partial(hits),
            1 => return Found::One(hits.remove(0)),
            _ => return Found::Many(hits),
        }
    }
    Found::None
}

/// `Found` as the reply's error, naming the candidates of an ambiguous name.
pub fn not_one<T>(
    what: &str,
    typed: &str,
    found: &Found<T>,
    describe: impl Fn(&T) -> Value,
) -> Reply {
    match found {
        Found::Many(hits) => Reply::error_with(
            ErrorCode::Ambiguous,
            format!(
                "\"{typed}\" matches {} {what}s; use an id from the candidates",
                hits.len()
            ),
            json!({ "candidates": hits.iter().map(describe).collect::<Vec<_>>() }),
        ),
        Found::Partial(hits) => Reply::error_with(
            ErrorCode::Ambiguous,
            format!(
                "\"{typed}\" is only part of a {what}'s name; with --yes give the whole name or an id"
            ),
            json!({ "candidates": hits.iter().map(describe).collect::<Vec<_>>() }),
        ),
        _ => Reply::error(ErrorCode::NotFound, format!("no {what} \"{typed}\"")),
    }
}

pub const WATCH_KINDS: [&str; 6] = ["presence", "me", "call", "chat", "settings", "app"];

/// The kinds to report; none given is all of them.
pub fn watch_filters(events: &[String]) -> Result<Vec<String>, Reply> {
    let mut out = Vec::new();
    for e in events.iter().flat_map(|e| e.split(',')) {
        let e = e.trim();
        if e.is_empty() {
            continue;
        }
        if !WATCH_KINDS.contains(&e) {
            return Err(Reply::error_with(
                ErrorCode::InvalidValue,
                format!(
                    "unknown event kind \"{e}\"; one of {}",
                    WATCH_KINDS.join(", ")
                ),
                json!({ "allowed": WATCH_KINDS }),
            ));
        }
        if !out.iter().any(|o| o == e) {
            out.push(e.to_string());
        }
    }
    if out.is_empty() {
        out = WATCH_KINDS.map(String::from).to_vec();
    }
    Ok(out)
}

fn by_id<'a>(list: &'a Value, field: &str) -> Vec<(&'a str, &'a Value)> {
    list.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| Some((v[field].as_str()?, v)))
                .collect()
        })
        .unwrap_or_default()
}

/// The changes from snapshot `a` to `b`, as `{"event": "<kind>.<what>", …}`.
pub fn watch_events(a: &Value, b: &Value, kinds: &[String]) -> Vec<Value> {
    let on = |k: &str| kinds.iter().any(|x| x == k);
    let mut out = Vec::new();
    if on("app") && a["app"]["screen"] != b["app"]["screen"] {
        out.push(
            json!({"event": "app.screen", "from": a["app"]["screen"], "to": b["app"]["screen"]}),
        );
    }
    if on("me") {
        let (ma, mb) = (&a["me"], &b["me"]);
        for (field, event) in [
            ("availability", "me.status"),
            ("status_message", "me.status"),
            ("floor_id", "me.place"),
            ("room_id", "me.place"),
            ("following", "me.following"),
            ("hand_raised", "me.hand"),
        ] {
            if ma[field] != mb[field] && !out.iter().any(|e: &Value| e["event"] == event) {
                out.push(json!({"event": event, "me": mb}));
            }
        }
    }
    if on("presence") {
        let pa = by_id(&a["office"]["people"], "id");
        let pb = by_id(&b["office"]["people"], "id");
        for (id, p) in &pb {
            match pa.iter().find(|(i, _)| i == id) {
                None => out.push(json!({"event": "presence.online", "person": p})),
                Some((_, old)) => {
                    let place = |v: &Value| (v["floor_id"].clone(), v["room_id"].clone());
                    let status = |v: &Value| {
                        (
                            v["availability"].clone(),
                            v["status_message"].clone(),
                            v["idle"].clone(),
                        )
                    };
                    if place(old) != place(p) {
                        out.push(json!({"event": "presence.moved", "person": p, "from": {"floor_id": old["floor_id"], "room_id": old["room_id"]}}));
                    }
                    if status(old) != status(p) {
                        out.push(json!({"event": "presence.status", "person": p}));
                    }
                }
            }
        }
        for (id, p) in &pa {
            if !pb.iter().any(|(i, _)| i == id) {
                out.push(json!({"event": "presence.offline", "person": p}));
            }
        }
    }
    if on("call") {
        let (ca, cb) = (&a["call"], &b["call"]);
        for field in ["phase", "mic_on", "camera_on", "sharing_screen"] {
            if ca[field] != cb[field] {
                out.push(
                    json!({"event": format!("call.{field}"), "from": ca[field], "to": cb[field]}),
                );
            }
        }
        let keys = |c: &Value| -> Vec<String> {
            c["participants"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|p| p["key"].as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        let (ka, kb) = (keys(ca), keys(cb));
        for k in kb.iter().filter(|k| !ka.contains(k)) {
            out.push(json!({"event": "call.joined", "key": k}));
        }
        for k in ka.iter().filter(|k| !kb.contains(k)) {
            out.push(json!({"event": "call.left", "key": k}));
        }
    }
    if on("chat") {
        let ca = by_id(&a["chat"]["channels"], "url");
        for (url, c) in by_id(&b["chat"]["channels"], "url") {
            let old = ca.iter().find(|(u, _)| *u == url).map(|(_, v)| *v);
            let last = |v: &Value| v["last_message_id"].as_i64().unwrap_or(0);
            match old {
                None if last(c) > 0 => out.push(json!({"event": "chat.message", "channel": c})),
                Some(o) if last(o) < last(c) => {
                    out.push(json!({"event": "chat.message", "channel": c}));
                }
                Some(o) if o["unread"] != c["unread"] => {
                    out.push(json!({"event": "chat.unread", "channel": c}));
                }
                _ => {}
            }
        }
    }
    if on("settings")
        && let (Some(sa), Some(sb)) = (a["settings"].as_object(), b["settings"].as_object())
    {
        for (k, v) in sb {
            if sa.get(k) != Some(v) {
                out.push(
                    json!({"event": "settings.changed", "key": k, "from": sa.get(k), "to": v}),
                );
            }
        }
    }
    let at = kumo_core::platform::now_ms();
    for e in &mut out {
        e["at_ms"] = json!(at);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(k: &str, v: &str) -> KeyValue {
        KeyValue {
            key: k.into(),
            value: v.into(),
        }
    }

    #[test]
    fn the_five_main_settings_take_friendly_names() {
        let s = Settings::default();
        let ok = validate(
            &[
                kv("own_camera", "High"),
                kv("screen_quality", "1080p"),
                kv("camera_background", "blur"),
                kv("open_nearby_screens", "off"),
                kv("watch_broadcasts", "false"),
            ],
            &s,
        )
        .unwrap();
        let changes: Vec<Change> = ok.into_iter().map(|(_, c)| c).collect();
        assert_eq!(
            changes,
            vec![
                Change::OwnCamera(OwnCamera::High),
                Change::ScreenQuality(ScreenQuality::P1080),
                Change::CameraBackground(CameraBackground::Blur),
                Change::Switch(SettingKey::OpenNearbyScreens, false),
                Change::Switch(SettingKey::Broadcasts, false),
            ]
        );
        assert_eq!(
            Ty::ScreenQuality.parse("720", &s),
            Some(Change::ScreenQuality(ScreenQuality::P720))
        );
        assert_eq!(
            Ty::CameraBackground.parse("off", &s),
            Some(Change::CameraBackground(CameraBackground::Off))
        );
    }

    #[test]
    fn one_bad_value_rejects_the_whole_set_and_reports_every_problem() {
        let s = Settings::default();
        let err = validate(
            &[
                kv("own_camera", "ultra"),
                kv("screen_quality", "1080p"),
                kv("nope", "1"),
                kv("screen_quality", "720p"),
            ],
            &s,
        )
        .unwrap_err();
        let e = err.error.clone().unwrap();
        assert_eq!(e.code, ErrorCode::UnknownKey);
        let errors = e.details["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert_eq!(errors[0]["allowed"], json!(["low", "medium", "high"]));
        assert!(
            errors[2]["message"]
                .as_str()
                .unwrap()
                .contains("more than once")
        );
        assert_eq!(err.exit_code(), 2);
        let empty = validate(&[], &s).unwrap_err();
        assert_eq!(empty.error.unwrap().code, ErrorCode::BadRequest);
    }

    #[test]
    fn numbers_and_themes_are_checked_against_their_choices() {
        let s = Settings::default();
        assert_eq!(Ty::Volume.parse("35", &s), Some(Change::Volume(35)));
        assert_eq!(Ty::Volume.parse("101", &s), None);
        assert_eq!(Ty::Volume.parse("-1", &s), None);
        assert_eq!(
            Ty::IdleMinutes.parse("15", &s),
            Some(Change::IdleMinutes(15))
        );
        assert_eq!(Ty::IdleMinutes.parse("7", &s), None);
        assert_eq!(
            Ty::ChatTextSize.parse("18", &s),
            Some(Change::ChatTextSize(18))
        );
        assert_eq!(Ty::ChatTextSize.parse("15", &s), None);
        assert_eq!(
            Ty::EmojiPickerSize.parse("40", &s),
            Some(Change::EmojiPickerSize(40))
        );
        assert_eq!(Ty::EmojiPickerSize.parse("22", &s), None);
        assert_eq!(
            Ty::Theme.parse("dark", &s),
            Some(Change::Theme("dark".into()))
        );
        assert_eq!(Ty::Theme.parse("neon", &s), None);
    }

    #[test]
    fn every_entry_reads_back_what_it_writes() {
        let s = Settings::default();
        for e in ENTRIES {
            let current = e.ty.current(&s);
            let typed = match &current {
                Value::Bool(b) => if *b { "on" } else { "off" }.to_string(),
                Value::Number(n) => n.to_string(),
                Value::String(v) => v.clone(),
                other => panic!("{}: {other}", e.key),
            };
            assert!(e.ty.parse(&typed, &s).is_some(), "{} = {typed}", e.key);
        }
        let mut keys: Vec<_> = ENTRIES.iter().map(|e| e.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), ENTRIES.len());
        assert!(
            entry_of("join_calls").is_none(),
            "joining the call is not a setting here"
        );
    }

    #[test]
    fn get_lists_all_or_refuses_unknown_keys() {
        let s = Settings::default();
        let all = get(&[], &s);
        assert_eq!(
            all.result["settings"].as_array().unwrap().len(),
            ENTRIES.len()
        );
        let one = get(&["own_camera".into()], &s);
        assert_eq!(one.result["settings"][0]["value"], "low");
        let bad = get(&["own_camera".into(), "secret".into()], &s);
        assert_eq!(bad.error.unwrap().code, ErrorCode::UnknownKey);
    }

    #[test]
    fn names_resolve_by_id_then_exactly_then_by_part() {
        let people = vec![
            ("u1".to_string(), "Amy Pond".to_string(), 1),
            ("u2".to_string(), "Amy Santiago".to_string(), 2),
            ("u3".to_string(), "Rory".to_string(), 3),
        ];
        assert_eq!(find("u2", &people, false), Found::One(2));
        assert_eq!(find("rory", &people, false), Found::One(3));
        assert_eq!(find("pond", &people, false), Found::One(1));
        assert_eq!(find("amy", &people, false), Found::Many(vec![1, 2]));
        assert_eq!(find("zed", &people, false), Found::None);
        assert_eq!(find("  ", &people, false), Found::None);
        // A confirmed action takes only an id or a whole name.
        assert_eq!(find("u2", &people, true), Found::One(2));
        assert_eq!(find("rory", &people, true), Found::One(3));
        assert_eq!(find("pond", &people, true), Found::Partial(vec![1]));
        let r = not_one("person", "pond", &find("pond", &people, true), |n| json!(n));
        assert_eq!(r.error.unwrap().code, ErrorCode::Ambiguous);
        let r = not_one("person", "amy", &find("amy", &people, false), |n| json!(n));
        assert_eq!(r.error.as_ref().unwrap().code, ErrorCode::Ambiguous);
        assert_eq!(r.error.unwrap().details["candidates"], json!([1, 2]));
    }

    #[test]
    fn watch_filters_default_to_all_and_refuse_unknown_kinds() {
        assert_eq!(watch_filters(&[]).unwrap().len(), WATCH_KINDS.len());
        assert_eq!(
            watch_filters(&["presence,chat".into(), "chat".into()]).unwrap(),
            vec!["presence", "chat"]
        );
        assert!(watch_filters(&["mouse".into()]).is_err());
    }

    #[test]
    fn watch_reports_what_changed_between_snapshots() {
        let a = json!({
            "app": {"screen": "office"},
            "me": {"availability": "available", "floor": "f1"},
            "office": {"people": [
                {"id": "u1", "name": "Amy", "availability": "available", "floor_id": "f1", "room_id": null},
                {"id": "u2", "name": "Rory", "availability": "available", "floor_id": "f1", "room_id": null},
            ]},
            "call": {"phase": "idle", "mic_on": false, "participants": []},
            "chat": {"channels": [{"url": "c1", "unread": 0, "last_message_id": 5}]},
            "settings": {"own_camera": "low"},
        });
        let b = json!({
            "app": {"screen": "office"},
            "me": {"availability": "away", "floor": "f1"},
            "office": {"people": [
                {"id": "u1", "name": "Amy", "availability": "focusing", "floor_id": "f1", "room_id": "z1"},
                {"id": "u3", "name": "Clara", "availability": "available", "floor_id": "f1", "room_id": null},
            ]},
            "call": {"phase": "joined", "mic_on": false, "participants": [{"key": "k1"}]},
            "chat": {"channels": [{"url": "c1", "unread": 1, "last_message_id": 6}]},
            "settings": {"own_camera": "high"},
        });
        let all = watch_filters(&[]).unwrap();
        let events: Vec<String> = watch_events(&a, &b, &all)
            .iter()
            .map(|e| e["event"].as_str().unwrap().to_string())
            .collect();
        for want in [
            "me.status",
            "presence.moved",
            "presence.status",
            "presence.online",
            "presence.offline",
            "call.phase",
            "call.joined",
            "chat.message",
            "settings.changed",
        ] {
            assert!(
                events.iter().any(|e| e == want),
                "{want} missing from {events:?}"
            );
        }
        assert!(watch_events(&a, &a, &all).is_empty());
        let only_chat = watch_events(&a, &b, &["chat".into()]);
        assert_eq!(only_chat.len(), 1);
        // A conversation new since the last snapshot (a first message) is a message.
        let mut c = b.clone();
        c["chat"]["channels"] = json!([
            {"url": "c1", "unread": 1, "last_message_id": 6},
            {"url": "c2", "unread": 1, "last_message_id": 9},
        ]);
        let new = watch_events(&b, &c, &["chat".into()]);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0]["channel"]["url"], "c2");
        // A move between two rooms of the same name is a move.
        let mut d = b.clone();
        d["me"] =
            json!({"availability": "away", "floor_id": "f1", "room_id": "z1", "room": "Booth"});
        let mut e = d.clone();
        e["me"]["room_id"] = json!("z2");
        let moved = watch_events(&d, &e, &["me".into()]);
        assert_eq!(moved[0]["event"], "me.place");
    }
}
