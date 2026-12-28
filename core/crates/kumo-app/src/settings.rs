#[cfg(not(target_arch = "wasm32"))]
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRef {
    pub name: String,
    pub uid: String,
    pub display_name: String,
    /// Joined through an invite link: its invitation and the guest's name (never saved).
    #[serde(skip)]
    pub guest: Option<GuestJoin>,
}

/// How a guest came in: the invitation (`inviteToken`) and the name they gave.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GuestJoin {
    pub invite_token: Option<String>,
    pub name: Option<String>,
    /// The Floor and room the link leads to.
    pub floor_id: Option<String>,
    pub zone_id: Option<String>,
}

impl SpaceRef {
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self {
            name: v["name"].as_str()?.to_string(),
            uid: v["uid"].as_str()?.to_string(),
            display_name: v["displayName"]
                .as_str()
                .or_else(|| v["name"].as_str())
                .unwrap_or_default()
                .to_string(),
            guest: None,
        })
    }
}

/// Preferences that survive a restart. Small and human-readable on purpose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub space: Option<SpaceRef>,
    pub notify_messages: bool,
    pub notify_mentions: bool,
    pub notify_reactions: bool,
    pub notify_nudges: bool,
    pub notify_floor_entries: bool,
    /// Alerts also go to the system's notifications while Kumo is in the background.
    pub system_notifications: bool,
    /// Seconds a message card or toast stays on screen when left alone; 0 (the default): until
    /// you close it.
    pub notice_seconds: u32,
    /// The size of chat text (messages in every chat, the message boxes) and the emoji in it.
    #[serde(deserialize_with = "lenient_chat_text_size")]
    pub chat_text_size: u32,
    /// The size of the emoji in the emoji pickers: the composer's, reactions, quick reactions
    /// and the map's React menu.
    #[serde(deserialize_with = "lenient_emoji_picker_size")]
    pub emoji_picker_size: u32,
    /// All alert sounds; each kind below can be turned off on its own, as in the official
    /// app's Settings → Alerts.
    pub sounds: bool,
    pub sound_direct: bool,
    pub sound_mentions: bool,
    /// Nearby and Public Chat ("Floor messages" in the official app).
    pub sound_floor_chat: bool,
    pub sound_nudges: bool,
    pub sound_knocks: bool,
    /// Someone enters the Floor; like the official app, only while it has fewer than 30 people.
    pub sound_enter: bool,
    /// A Door of your Room opens or closes.
    pub sound_doors: bool,
    /// Someone enters or leaves your earshot in a call, while Kumo is in the background (as in
    /// the official app).
    pub sound_range: bool,
    /// The entry sound for your own approach (or joining where people are), also while focused.
    pub sound_range_mine: bool,
    /// A recording of your call starts.
    pub sound_recording: bool,
    /// Furniture sounds the server plays to the people near it (a cat, a car, a gong), a drink
    /// poured, emoji sounds. The official app has no switch for them: only sound off silences
    /// them.
    pub sound_effects: bool,
    /// Music furniture near you, looping (a campfire, a stereo). The official app has no
    /// switch for it either; a loop you cannot stop can be too much. Off until turned on.
    pub ambient_sounds: bool,
    /// What each sound plays, by [`crate::sound::Sound::id`]; missing ones play the official
    /// app's.
    pub sound_choices: std::collections::BTreeMap<String, crate::sound::SoundChoice>,
    /// Alert volume in percent; the official app's is 20.
    pub sound_volume: u8,
    /// Speakers for alerts and furniture sounds, apart from the call's; none follows the system.
    pub sound_device: Option<crate::sound::OutputDevice>,
    pub show_names: bool,
    /// Room names over the map. Off by default: the official app has none, and they cover
    /// the name plates at the doors.
    pub show_rooms: bool,
    /// Walk with a double click, as the official app does by default; off, one click walks.
    pub double_click_to_walk: bool,
    /// Single-key shortcuts on the map (`?` lists them), as in the official app.
    pub keyboard_shortcuts: bool,
    /// Shows or hides People over a presentation that fills the window; a lowercase ASCII letter.
    #[serde(deserialize_with = "lenient_people_key")]
    pub people_key: char,
    /// The Map window: the whole Floor with everyone on it (`M`).
    pub show_minimap: bool,
    /// What is drawn around the Floor.
    pub backdrop: Backdrop,
    /// The card in the map's top left corner: Floor, room and how many are online. Off by
    /// default; while the office connects it shows anyway.
    pub show_place: bool,
    /// Cameras (yours and everyone's) show as in a mirror, as the official app's default.
    pub mirror_videos: bool,
    #[serde(deserialize_with = "lenient_own_camera")]
    pub own_camera: OwnCamera,
    #[serde(deserialize_with = "lenient_camera_background")]
    pub camera_background: CameraBackground,
    pub zoom: f32,
    /// `"system"`, a built-in theme's id or a custom theme's id (see `themes`).
    pub theme: String,
    pub custom_themes: Vec<crate::themes::CustomTheme>,
    /// Statuses saved in the status menu, to set again with one click.
    #[serde(deserialize_with = "crate::status_note::lenient_saved")]
    pub saved_statuses: Vec<crate::status_note::SavedStatus>,
    /// The status menu's Saved section is folded.
    pub saved_statuses_collapsed: bool,
    /// How avatars and name plates look (Settings → Avatars).
    pub avatar: crate::look::AvatarLook,
    /// Be in the Floor's call (hear people in earshot, talk with the mic on), as the official
    /// app always is: on by default, and turned on once for older installs (see
    /// `calls_on_by_default`); colleagues see you in the call.
    pub join_calls: bool,
    /// False in files saved before calls became the default: `load` turns calls on once and
    /// sets it.
    #[serde(default)]
    pub calls_on_by_default: bool,
    /// See and hear Broadcasts (Agora audience). On by default, as in the Kumospace app: viewers
    /// are not shown to anyone, unlike being in the call.
    pub watch_broadcasts: bool,
    /// Closing the window that shows your own shared screen stops sharing it.
    pub stop_share_with_view: bool,
    /// A share that starts in your earshot opens Gallery with it over all of Kumo's window; with
    /// Gallery already open it opens there whatever this says.
    pub open_nearby_screens: bool,
    /// Shared screens are drawn sharpened (`screen_texture::SHARPNESS`).
    pub sharpen_screens: bool,
    /// "Keep both" when the Better Kumo tray app runs: no more asking. While it runs, it keeps
    /// the phones and agents and Kumo's own Relay waits.
    pub keep_better_kumo: bool,
    /// Microphone and speakers by name (ids change between runs); none: the system's.
    pub mic_device: Option<String>,
    pub speaker_device: Option<String>,
    /// The camera by name; none: the first the system lists.
    pub camera_device: Option<String>,
    /// Closing the window keeps Kumo running in the tray (menu bar); off, it quits.
    pub close_to_tray: bool,
    /// macOS: the menu bar icon is a black-and-white template like its neighbours.
    pub monochrome_tray_icon: bool,
    /// Away after this many minutes without input on the computer (`idle`); 0 is off.
    pub away_when_idle_minutes: u32,
    /// The conversation's and the thread panel's widths (dragged on their right edge).
    pub chat_width: f32,
    pub thread_width: f32,
    /// The newest reactions first (see `kumo_core::chat::emoji::remember`): the reaction
    /// picker's "Recently used".
    pub recent_reactions: Vec<String>,
    /// The reactions a message's hover actions offer with one click (Settings → Chat).
    pub quick_reactions: Vec<String>,
    /// The sidebar's groups you closed.
    pub sidebar_collapsed: SidebarCollapsed,
    /// The resolution your screen is shared at.
    pub screen_quality: ScreenQuality,
    /// The sidebar's width (dragged on its right edge).
    pub sidebar_width: f32,
    /// How the sidebar orders direct messages.
    pub sidebar_sort: SidebarSort,
    /// Where the settings dialog was moved and how big it was made; none: the default size in
    /// the middle of the window.
    pub settings_frame: Option<crate::settings_page::Frame>,
    /// The setup guide (`onboarding`) was finished or closed. False for a new install, so it
    /// opens with the first space; files saved before the guide existed read true: people
    /// already using Kumo never see it unasked.
    #[serde(default = "yes")]
    pub guide_seen: bool,
    /// Whose cameras and screens you do not see (see `others_privacy`).
    pub others_privacy: crate::others_privacy::OthersPrivacy,
    /// Build mode's choices (its Customize menu, the panel's side, what you placed lately).
    pub build: BuildPrefs,
    /// Its Settings page is shown: `others_privacy::SECRET` was typed in Settings since the app started.
    #[serde(skip)]
    pub others_privacy_unlocked: bool,
}

fn yes() -> bool {
    true
}

/// The quick reactions until others are chosen.
pub const QUICK_REACTIONS: [&str; 4] = ["👍", "❤️", "😂", "🎉"];

/// The choices for [`Settings::notice_seconds`].
pub const NOTICE_SECONDS: [u32; 5] = [0, 5, 10, 30, 60];

/// The choices for [`Settings::chat_text_size`].
pub const CHAT_TEXT_SIZES: [u32; 5] = [12, 14, 16, 18, 20];
pub const DEFAULT_CHAT_TEXT_SIZE: u32 = 14;

/// The choices for [`Settings::emoji_picker_size`].
pub const EMOJI_PICKER_SIZES: [u32; 5] = [20, 24, 28, 32, 40];
pub const DEFAULT_EMOJI_PICKER_SIZE: u32 = 20;

/// The choice nearest to `v`: a hand-edited file may hold any number.
fn nearest(choices: &[u32], v: u32) -> u32 {
    *choices
        .iter()
        .min_by_key(|c| c.abs_diff(v))
        .expect("choices are not empty")
}

impl Settings {
    /// Puts `emoji` in `slot`; one already in another slot trades places with it, so none
    /// shows twice.
    pub fn set_quick_reaction(&mut self, slot: usize, emoji: String) {
        let mut quick = self.quick_reactions();
        if slot >= quick.len() {
            return;
        }
        match quick.iter().position(|q| *q == emoji) {
            Some(other) => quick.swap(slot, other),
            None => quick[slot] = emoji,
        }
        self.quick_reactions = quick.to_vec();
    }

    /// The [`QUICK_REACTIONS`]' slots, each the chosen emoji or else the default one.
    pub fn quick_reactions(&self) -> [String; QUICK_REACTIONS.len()] {
        std::array::from_fn(|i| {
            self.quick_reactions
                .get(i)
                .filter(|e| !e.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| QUICK_REACTIONS[i].to_string())
        })
    }

    /// How long a notice stays when left alone; `None`: until it is closed.
    pub fn notice_ttl(&self) -> Option<Duration> {
        (self.notice_seconds > 0).then(|| Duration::from_secs(self.notice_seconds.into()))
    }
}

/// A hand-edited key that is not one letter falls back to `P` instead of failing the whole file.
fn lenient_people_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<char, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let mut chars = value.as_str().unwrap_or_default().chars();
    Ok(match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => c.to_ascii_lowercase(),
        _ => 'p',
    })
}

/// A value from a later version (after a downgrade) or a hand edit must not reset every setting.
fn lenient_own_camera<'de, D: serde::Deserializer<'de>>(d: D) -> Result<OwnCamera, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// Not a number (a hand-edited file): the default, rather than every setting reset with it.
fn lenient_chat_text_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(
        serde_json::from_value(serde_json::Value::deserialize(d)?)
            .unwrap_or(DEFAULT_CHAT_TEXT_SIZE),
    )
}

fn lenient_emoji_picker_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?)
        .unwrap_or(DEFAULT_EMOJI_PICKER_SIZE))
}

fn lenient_camera_background<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CameraBackground, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            space: None,
            notify_messages: true,
            notify_mentions: true,
            notify_reactions: true,
            notify_nudges: true,
            notify_floor_entries: false,
            system_notifications: true,
            notice_seconds: 0,
            chat_text_size: DEFAULT_CHAT_TEXT_SIZE,
            emoji_picker_size: DEFAULT_EMOJI_PICKER_SIZE,
            sounds: true,
            sound_direct: true,
            sound_mentions: true,
            sound_floor_chat: true,
            sound_nudges: true,
            sound_knocks: true,
            sound_enter: true,
            sound_doors: true,
            sound_range: true,
            sound_range_mine: true,
            sound_recording: true,
            sound_effects: true,
            ambient_sounds: false,
            sound_choices: Default::default(),
            sound_volume: 20,
            sound_device: None,
            show_names: true,
            show_rooms: false,
            double_click_to_walk: true,
            keyboard_shortcuts: true,
            people_key: 'p',
            show_minimap: false,
            backdrop: Backdrop::default(),
            show_place: false,
            mirror_videos: true,
            own_camera: OwnCamera::default(),
            camera_background: CameraBackground::default(),
            zoom: 0.5,
            theme: crate::themes::SYSTEM.into(),
            custom_themes: Vec::new(),
            saved_statuses: Vec::new(),
            saved_statuses_collapsed: false,
            join_calls: true,
            calls_on_by_default: true,
            guide_seen: false,
            watch_broadcasts: true,
            stop_share_with_view: true,
            open_nearby_screens: true,
            sharpen_screens: true,
            keep_better_kumo: false,
            mic_device: None,
            speaker_device: None,
            camera_device: None,
            close_to_tray: true,
            monochrome_tray_icon: true,
            away_when_idle_minutes: 10,
            chat_width: crate::chat_state::DEFAULT_WIDTH,
            thread_width: crate::chat_state::DEFAULT_WIDTH,
            recent_reactions: Vec::new(),
            quick_reactions: QUICK_REACTIONS.map(String::from).to_vec(),
            sidebar_collapsed: SidebarCollapsed::default(),
            sidebar_sort: SidebarSort::default(),
            sidebar_width: crate::theme::SIDEBAR_WIDTH,
            settings_frame: None,
            screen_quality: ScreenQuality::default(),
            avatar: crate::look::AvatarLook::official(),
            others_privacy: Default::default(),
            build: BuildPrefs::default(),
            others_privacy_unlocked: false,
        }
    }
}

/// The resolution a shared screen is sent at: its own, or at most 1080 or 720 pixels high.
/// Lower takes less memory and processor (the encoder keeps several frames of the screen);
/// higher keeps small text sharp.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenQuality {
    #[default]
    Full,
    P1080,
    P720,
}

impl ScreenQuality {
    pub const ALL: [ScreenQuality; 3] = [Self::Full, Self::P1080, Self::P720];

    /// The highest picture sent; 0: the screen's own.
    pub fn max_height(self) -> u32 {
        match self {
            Self::Full => 0,
            Self::P1080 => 1080,
            Self::P720 => 720,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
        }
    }
}

/// How large your own camera is kept for showing; what others see does not change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OwnCamera {
    #[default]
    Low,
    Medium,
    High,
}

impl OwnCamera {
    pub const ALL: [OwnCamera; 3] = [Self::Low, Self::Medium, Self::High];

    pub fn max_side(self) -> u32 {
        match self {
            Self::Low => crate::calls::THUMB,
            Self::Medium => 360,
            Self::High => 720,
        }
    }
}

impl std::fmt::Display for OwnCamera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        })
    }
}

/// Behind you on your camera: the room as it is, blurred, or a picture of your own
/// ([`crate::camera_background`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraBackground {
    #[default]
    Off,
    Blur,
    Picture,
}

impl CameraBackground {
    pub const ALL: [CameraBackground; 3] = [Self::Off, Self::Blur, Self::Picture];
}

impl std::fmt::Display for CameraBackground {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "As it is",
            Self::Blur => "Blurred",
            Self::Picture => "A picture",
        })
    }
}

/// The order of the sidebar's direct messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SidebarSort {
    #[default]
    Newest,
    Oldest,
    NameAz,
    NameZa,
}

impl SidebarSort {
    pub const ALL: [SidebarSort; 4] = [Self::Newest, Self::Oldest, Self::NameAz, Self::NameZa];

    pub fn icon(self) -> crate::icons::Icon {
        use crate::icons::Icon;
        match self {
            Self::Newest => Icon::ClockArrowDown,
            Self::Oldest => Icon::ClockArrowUp,
            Self::NameAz => Icon::ArrowDownAZ,
            Self::NameZa => Icon::ArrowDownZA,
        }
    }
}

impl std::fmt::Display for SidebarSort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Newest => "Newest first",
            Self::Oldest => "Oldest first",
            Self::NameAz => "Name A–Z",
            Self::NameZa => "Name Z–A",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildPrefs {
    /// "Snap Furniture to grid": placing and moving keep to a 20 px grid.
    pub snap: bool,
    /// "Show grid overlay".
    pub grid: bool,
    /// "Move Furniture with Room" (Floor managers): a room's furniture follows it.
    pub move_with_room: bool,
    /// The catalog panel is on the right of the map instead of the left.
    pub right: bool,
    /// The catalog items you placed last, newest first (Kumo's "Recent").
    pub recent: Vec<String>,
    /// When "Latest Arrivals" was last closed (Unix seconds): newer items are marked NEW.
    pub seen_new: i64,
}

impl Default for BuildPrefs {
    fn default() -> Self {
        Self {
            snap: false,
            grid: false,
            move_with_room: true,
            right: false,
            recent: Vec::new(),
            seen_new: 0,
        }
    }
}

/// How many items "Recent" keeps.
pub const RECENT: usize = 12;

impl BuildPrefs {
    pub fn placed(&mut self, stock: &str) {
        self.recent.retain(|s| s != stock);
        self.recent.insert(0, stock.to_string());
        self.recent.truncate(RECENT);
    }
}

/// Which of the sidebar's conversation groups are closed; all open by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarCollapsed {
    pub channels: bool,
    pub direct: bool,
    pub groups: bool,
    /// Direct messages with people online now.
    pub online: bool,
    pub offline: bool,
}

impl SidebarCollapsed {
    pub fn get(&self, section: crate::app::Section) -> bool {
        *self.slot(section)
    }

    pub fn toggle(&mut self, section: crate::app::Section) {
        let slot = self.slot_mut(section);
        *slot = !*slot;
    }

    fn slot(&self, section: crate::app::Section) -> &bool {
        use crate::app::Section;
        match section {
            Section::Channels => &self.channels,
            Section::Direct => &self.direct,
            Section::Groups => &self.groups,
            Section::Online => &self.online,
            Section::Offline => &self.offline,
        }
    }

    fn slot_mut(&mut self, section: crate::app::Section) -> &mut bool {
        use crate::app::Section;
        match section {
            Section::Channels => &mut self.channels,
            Section::Direct => &mut self.direct,
            Section::Groups => &mut self.groups,
            Section::Online => &mut self.online,
            Section::Offline => &mut self.offline,
        }
    }
}

/// Around the Floor: the theme's gradient, or a picture of your own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Backdrop {
    /// The picture's file name in the data folder (a copy, so the original may move).
    pub picture: Option<String>,
    /// The picture shifts a little as the view moves, as if far behind the Floor.
    pub parallax: bool,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            picture: None,
            parallax: true,
        }
    }
}

/// The settings' key in the browser's `localStorage`.
#[cfg(target_arch = "wasm32")]
const STORAGE_KEY: &str = "kumo.settings";

impl Settings {
    /// What plays for `sound`.
    pub fn sound_choice(&self, sound: crate::sound::Sound) -> crate::sound::SoundChoice {
        self.sound_choices
            .get(sound.id())
            .cloned()
            .unwrap_or_default()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn path(dir: &Path) -> std::path::PathBuf {
        dir.join("settings.json")
    }

    pub fn load(dir: &Path) -> Self {
        #[cfg(target_arch = "wasm32")]
        let text = {
            let _ = dir;
            crate::web::load(STORAGE_KEY)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let text = fs::read_to_string(Self::path(dir)).ok();
        let mut settings: Self = text
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        settings.chat_text_size = nearest(&CHAT_TEXT_SIZES, settings.chat_text_size);
        settings.emoji_picker_size = nearest(&EMOJI_PICKER_SIZES, settings.emoji_picker_size);
        if settings.turn_calls_on_once() {
            settings.save(dir);
        }
        settings
    }

    /// See [`Settings::calls_on_by_default`]; true when it changed something.
    fn turn_calls_on_once(&mut self) -> bool {
        if self.calls_on_by_default {
            return false;
        }
        self.calls_on_by_default = true;
        self.join_calls = true;
        true
    }

    /// The browser keeps them in `localStorage`.
    #[cfg(target_arch = "wasm32")]
    pub fn save(&self, _: &Path) {
        if let Ok(text) = serde_json::to_string(self) {
            crate::web::store(STORAGE_KEY, &text);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self, dir: &Path) {
        let _ = self.try_save(dir);
    }

    /// Saves, and says why not: `kumo-cli desktop` must not report a change it could not keep.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn try_save(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let path = Self::path(dir);
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn own_earshot_sound_is_on_unless_turned_off() {
        let old: super::Settings = serde_json::from_str("{}").unwrap();
        assert!(
            old.sound_range_mine,
            "missing from an older settings.json: on"
        );
        let off = super::Settings {
            sound_range_mine: false,
            ..super::Settings::default()
        };
        let back: super::Settings =
            serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.sound_range_mine);
    }

    use super::*;

    #[test]
    fn build_prefs_read_older_files_and_keep_recent_short() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.build.move_with_room && !old.build.snap && old.build.recent.is_empty());
        let part: Settings = serde_json::from_str(r#"{"build": {"snap": true}}"#).unwrap();
        assert!(part.build.snap && part.build.move_with_room);

        let mut b = BuildPrefs::default();
        for i in 0..20 {
            b.placed(&format!("s{i}"));
        }
        b.placed("s15");
        assert_eq!(b.recent.len(), RECENT);
        assert_eq!(b.recent[0], "s15", "placed again: first, once");
        assert_eq!(b.recent.iter().filter(|s| *s == "s15").count(), 1);
    }

    #[test]
    fn calls_are_turned_on_once_for_installs_that_saved_them_off() {
        let mut old: Settings =
            serde_json::from_str(r#"{"join_calls": false}"#).expect("old settings");
        assert!(!old.join_calls && !old.calls_on_by_default);
        assert!(old.turn_calls_on_once());
        assert!(old.join_calls);
        // Turned off afterwards: it stays off.
        old.join_calls = false;
        let saved: Settings = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        let mut again = saved;
        assert!(!again.turn_calls_on_once());
        assert!(!again.join_calls);
        let mut fresh = Settings::default();
        assert!(!fresh.turn_calls_on_once() && fresh.join_calls);
    }

    #[test]
    fn a_camera_background_is_kept_and_an_unknown_one_is_off() {
        let read = |json: &str| {
            let text = format!(r#"{{"camera_background": {json}, "show_rooms": true}}"#);
            let s: Settings = serde_json::from_str(&text).expect("settings");
            (s.camera_background, s.show_rooms)
        };
        assert_eq!(read(r#""Blur""#), (CameraBackground::Blur, true));
        assert_eq!(read(r#""Picture""#), (CameraBackground::Picture, true));
        assert_eq!(read(r#""Video""#), (CameraBackground::Off, true));
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.camera_background, CameraBackground::Off);
    }

    #[test]
    fn low_is_the_old_own_camera_and_none_is_beyond_what_is_drawn() {
        assert_eq!(OwnCamera::Low.max_side(), crate::calls::THUMB);
        assert!(
            OwnCamera::ALL
                .iter()
                .all(|q| (crate::calls::THUMB..=720).contains(&q.max_side()))
        );
    }

    #[test]
    fn an_unknown_own_camera_falls_back_to_low_and_keeps_the_rest() {
        let own = |json: &str| {
            let text = format!(r#"{{"own_camera": {json}, "show_rooms": true}}"#);
            let s: Settings = serde_json::from_str(&text).expect("settings load");
            (s.own_camera, s.show_rooms)
        };
        assert_eq!(own(r#""High""#), (OwnCamera::High, true));
        assert_eq!(own(r#""Ultra""#), (OwnCamera::Low, true));
        assert_eq!(own("7"), (OwnCamera::Low, true));
        let old: Settings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.own_camera, OwnCamera::Low);
    }

    #[test]
    fn a_bad_people_key_falls_back_to_p_and_keeps_the_rest() {
        let key = |json: &str| {
            let text = format!(r#"{{"people_key": {json}, "show_rooms": true}}"#);
            let s: Settings = serde_json::from_str(&text).expect("settings load");
            (s.people_key, s.show_rooms)
        };
        assert_eq!(key(r#""x""#), ('x', true));
        assert_eq!(key(r#""X""#), ('x', true));
        for bad in [r#""pp""#, r#""""#, r#""з""#, "7", "null"] {
            assert_eq!(key(bad), ('p', true), "{bad}");
        }
        let old: Settings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.people_key, 'p');
    }

    #[test]
    fn others_privacy_keeps_its_defaults_for_missing_keys() {
        let dir = std::env::temp_dir().join(format!("kumo-privacy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            Settings::path(&dir),
            r#"{"others_privacy": {"hide_when_away": false}}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(
            loaded.others_privacy,
            crate::others_privacy::OthersPrivacy {
                hide_when_away: false,
                ..Default::default()
            }
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_others_privacy_page_is_locked_again_on_every_load() {
        let dir = std::env::temp_dir().join(format!("kumo-privacy-lock-{}", std::process::id()));
        Settings {
            others_privacy_unlocked: true,
            ..Settings::default()
        }
        .save(&dir);
        let saved = fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(!saved.contains("others_privacy_unlocked"));
        fs::write(Settings::path(&dir), r#"{"others_privacy_unlocked": true}"#).unwrap();
        assert!(!Settings::load(&dir).others_privacy_unlocked);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_reactions_fill_missing_slots_with_defaults() {
        let s = Settings {
            quick_reactions: vec!["🦀".into(), " ".into()],
            ..Settings::default()
        };
        assert_eq!(
            s.quick_reactions(),
            ["🦀", "❤️", "😂", "🎉"].map(String::from)
        );
        let s = Settings {
            quick_reactions: ["a", "b", "c", "d", "e"].map(String::from).to_vec(),
            ..Settings::default()
        };
        assert_eq!(s.quick_reactions(), ["a", "b", "c", "d"].map(String::from));
    }

    #[test]
    fn a_quick_reaction_already_shown_trades_places() {
        let mut s = Settings::default();
        s.set_quick_reaction(0, "🦀".into());
        assert_eq!(
            s.quick_reactions(),
            ["🦀", "❤️", "😂", "🎉"].map(String::from)
        );
        s.set_quick_reaction(3, "🦀".into());
        assert_eq!(
            s.quick_reactions(),
            ["🎉", "❤️", "😂", "🦀"].map(String::from)
        );
        s.set_quick_reaction(9, "🔥".into());
        assert_eq!(
            s.quick_reactions(),
            ["🎉", "❤️", "😂", "🦀"].map(String::from)
        );
    }

    #[test]
    fn round_trips_and_tolerates_missing_fields() {
        let dir = std::env::temp_dir().join(format!("kumo-settings-{}", std::process::id()));
        let s = Settings {
            space: Some(SpaceRef {
                name: "acme".into(),
                uid: "u1".into(),
                display_name: "Acme".into(),
                guest: None,
            }),
            zoom: 0.8,
            chat_width: 612.0,
            recent_reactions: vec!["🦀".into()],
            ..Settings::default()
        };
        s.save(&dir);
        assert_eq!(Settings::load(&dir), s);
        fs::write(Settings::path(&dir), r#"{"zoom": 1.0}"#).unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.zoom, 1.0);
        assert!(loaded.notify_messages);
        assert!(loaded.double_click_to_walk && loaded.keyboard_shortcuts);
        assert!(!loaded.show_minimap);
        assert_eq!(
            loaded.others_privacy,
            crate::others_privacy::OthersPrivacy::default()
        );
        assert!(!loaded.others_privacy_unlocked);
        assert_eq!(loaded.backdrop, Backdrop::default());
        assert!(!loaded.show_place, "the place card is hidden by default");
        assert!(loaded.sounds && loaded.sound_knocks);
        assert!(
            loaded.sound_effects,
            "furniture sounds are on, as in the official app"
        );
        assert!(
            !loaded.ambient_sounds,
            "music furniture is quiet until turned on"
        );
        assert!(loaded.close_to_tray);
        assert!(loaded.monochrome_tray_icon);
        assert_eq!(loaded.away_when_idle_minutes, 10);
        assert_eq!(loaded.notice_seconds, 0, "notices stay until closed");
        assert_eq!(
            loaded.chat_text_size, 14,
            "the chat's text as before the setting"
        );
        assert_eq!(loaded.emoji_picker_size, 20, "the pickers' emoji as before");
        assert!(
            loaded.system_notifications,
            "system notifications on, as before the switch"
        );
        assert_eq!(loaded.notice_ttl(), None);
        assert_eq!(loaded.chat_width, crate::chat_state::DEFAULT_WIDTH);
        assert!(loaded.recent_reactions.is_empty());
        assert_eq!(loaded.quick_reactions(), QUICK_REACTIONS.map(String::from));
        assert!(
            loaded.guide_seen,
            "a file from before the setup guide: its user never sees it unasked"
        );
        assert!(!Settings::default().guide_seen, "a new install sees it");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn sizes_outside_the_choices_load_as_the_nearest_choice() {
        assert!(CHAT_TEXT_SIZES.contains(&DEFAULT_CHAT_TEXT_SIZE));
        assert!(EMOJI_PICKER_SIZES.contains(&DEFAULT_EMOJI_PICKER_SIZE));
        let dir = std::env::temp_dir().join(format!("kumo-sizes-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            Settings::path(&dir),
            r#"{"chat_text_size": 11, "emoji_picker_size": 56}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.chat_text_size, 12);
        assert_eq!(loaded.emoji_picker_size, 40);
        fs::write(
            Settings::path(&dir),
            r#"{"chat_text_size": -1, "emoji_picker_size": "big", "notify_messages": false}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.chat_text_size, DEFAULT_CHAT_TEXT_SIZE);
        assert_eq!(loaded.emoji_picker_size, DEFAULT_EMOJI_PICKER_SIZE);
        assert!(
            !loaded.notify_messages,
            "a bad size keeps the other settings"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn loading_turns_saved_off_calls_on_once_and_saves_that() {
        assert!(
            Settings::default().join_calls,
            "the official app is always in the call"
        );
        let dir = std::env::temp_dir().join(format!("kumo-settings-calls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), r#"{"join_calls": false}"#).unwrap();
        let loaded = Settings::load(&dir);
        assert!(loaded.join_calls && loaded.calls_on_by_default);
        let saved = std::fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(saved.contains(r#""calls_on_by_default": true"#), "{saved}");
        // Switched off afterwards: it stays off.
        let mut off = loaded;
        off.join_calls = false;
        off.save(&dir);
        assert!(!Settings::load(&dir).join_calls);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
