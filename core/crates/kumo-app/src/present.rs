//! The call's extras as the official app has them: pinned people in the gallery, watching
//! someone's presentation with pointers, drawings and emoji stamps on it, and Kumospace's
//! own recordings. The wire formats live in `kumo_core::{space::pointer, recording}` and
//! `daily_sfu::recording`; this is the app's state and behaviour around them.

use std::time::Duration;

use web_time::{Instant, SystemTime, UNIX_EPOCH};

use iced::Task;
use kumo_core::recording::{self, Recording};
use kumo_core::space::SessionChat;
use kumo_core::space::pointer::{self, CursorThrottle, PointerStyle, Pointers};
use kumo_core::ws::{ClientOp, Presenter};

use crate::app::{App, Message, Screen};
use crate::ui::grab::Edges;
use crate::ui::screen_texture::ScreenFrame;

/// A presentation is shown at most this wide (pixels of the frame kept).
pub const PRESENTATION_WIDTH: u32 = 2560;
/// The pointer colours offered (the web client has a free colour picker; these are its
/// default grey and five clear ones).
pub const COLORS: [&str; 6] = [
    pointer::DEFAULT_COLOR,
    "#EF4444",
    "#F59E0B",
    "#22C55E",
    "#3B82F6",
    "#A855F7",
];
/// Emoji pointers offered (the web client opens a full picker).
pub const EMOJI: [&str; 6] = ["👍", "❤️", "😂", "🎉", "👏", "🔥"];

/// A cloud recording's news, from the call (`daily_sfu::recording::RecordingEvent`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub enum RecordingNews {
    Started {
        recording_id: String,
        instance_id: String,
        started_by: Option<String>,
        recorded: Vec<String>,
    },
    Stopped {
        instance_id: String,
    },
    Error {
        instance_id: Option<String>,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// Pins or unpins someone in the gallery (census key).
    TogglePin(String),
    /// Opens someone's presentation (census key).
    View(String),
    CloseView,
    TogglePointer,
    Style(PointerStyle),
    /// The mouse over the presentation: `(x, y)` as fractions.
    PointerMove(f32, f32),
    PointerLeave,
    PointerDown(f32, f32, f32, f32),
    PointerUp,
    /// How the presentation is shown: over Kumo's window, in a window of its own, or full
    /// screen.
    Mode(ViewMode),
    /// The chat over a presentation that fills Kumo's window, or not.
    Chat,
    /// Everyone's cameras in a panel beside a presentation that fills Kumo's window, or not.
    People,
    /// Moves that panel to the other side of the presentation.
    PeopleSide,
    /// Moving or resizing its window.
    Place(PlaceMsg),
    /// The next (`true`) or previous presentation.
    Switch(bool),
    /// Sends a waiting pointer position and drops finished stamps.
    PointerTick,
    /// Present while calls are off: offers to join the call.
    OfferJoin,
    /// Joins the call from the offer (turns on Settings → Calls).
    JoinCall,
    /// Record's dropdown: Kumospace's cloud recording or Better Kumo's local one.
    ToggleRecordMenu,
    CloseMenu,
    ToggleRecord,
    /// The bundled Relay's meetings recorder, now (as its Settings page's Start and Stop).
    StartLocal,
    StopLocal,
    Local(LocalAction),
    LocalNote(String),
    LocalDone(Result<(), String>),
    /// A note was saved, or not: the text it was sent with.
    LocalNoted(Result<(), String>, String),
    /// Reads the local recorder's status again.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    LocalTick,
    Registered(Result<(), String>),
    ToggleRecordings,
    ToggleOlderRecordings,
    /// See `App::open_recording`.
    ShowRecording {
        id: String,
        link: Option<String>,
    },
    RecordingsLoaded(Result<Vec<Recording>, String>),
    Download(String),
    DownloadLink(Result<String, String>),
}

impl From<Msg> for Message {
    fn from(m: Msg) -> Self {
        Message::Present(m)
    }
}

impl Viewing {
    /// Shows a new frame (drawn from one texture it is written into: `screen_texture`).
    fn show(&mut self, w: u32, h: u32, px: Vec<u8>) {
        if self
            .frame
            .as_ref()
            .is_none_or(|f| (f.width, f.height) != (w, h))
            && std::env::var_os("DAILY_SFU_TRACE").is_some()
        {
            eprintln!("kumo: presentation frames {w}×{h}");
        }
        self.frame = Some(ScreenFrame::new(w, h, px));
    }
}

/// The presentation being watched.
#[derive(Debug, Clone)]
pub struct Viewing {
    /// The presenter's census key (`presenterId`).
    pub presenter: String,
    pub frame: Option<ScreenFrame>,
    /// Your pointer is shown to the others.
    pub pointer_on: bool,
    pub drawing: bool,
    /// Where your pointer is, as fractions.
    pub hover: Option<(f32, f32)>,
    /// When the presenter's screen left the call.
    pub gone_since: Option<Instant>,
}

/// How long a watched screen may be missing from the call before its view closes: long enough
/// to outlast a brief drop of the SFU's tracks while it reconnects.
pub const SHARE_GONE: Duration = Duration::from_secs(4);

impl Viewing {
    /// Whether the presenter has stopped sharing: their screen has been out of the call for
    /// [`SHARE_GONE`].
    fn ended(&mut self, in_call: bool, now: Instant) -> bool {
        if in_call {
            self.gone_since = None;
            return false;
        }
        now.duration_since(*self.gone_since.get_or_insert(now)) >= SHARE_GONE
    }
}

/// How long after joining the call its participants (and their shares) keep arriving; a share
/// that starts within it does not open by itself.
const JOIN_SETTLE: Duration = Duration::from_secs(5);

/// The call's shares as last seen, to tell a share that starts from one that only comes into
/// earshot, comes back after a brief drop, or was there when you joined.
#[derive(Debug, Default)]
pub struct Shares {
    /// Census keys: `None` while shared, else when the share left.
    seen: std::collections::HashMap<String, Option<Instant>>,
    joined_at: Option<Instant>,
}

impl Shares {
    /// Takes the call's shares at `now` (`near`: in your earshot, `all`: anywhere in the call)
    /// and gives the first one near you that has just started.
    pub fn update<'a>(
        &mut self,
        was_joined: bool,
        near: impl Iterator<Item = &'a str>,
        all: impl Iterator<Item = &'a str>,
        now: Instant,
    ) -> Option<String> {
        if !was_joined {
            self.joined_at = Some(now);
        }
        let settled = self
            .joined_at
            .is_some_and(|t| now.duration_since(t) >= JOIN_SETTLE);
        let started = |key: &str| match self.seen.get(key) {
            None => true,
            Some(None) => false,
            Some(Some(gone)) => now.duration_since(*gone) >= SHARE_GONE,
        };
        let new = near
            .filter(|k| settled && started(k))
            .min()
            .map(String::from);
        let all: std::collections::HashSet<&str> = all.collect();
        for (key, gone) in self.seen.iter_mut() {
            if gone.is_none() && !all.contains(key.as_str()) {
                *gone = Some(now);
            }
        }
        self.seen
            .retain(|_, gone| gone.is_none_or(|t| now.duration_since(t) < SHARE_GONE));
        for key in all {
            self.seen.insert(key.to_string(), None);
        }
        new
    }
}

impl crate::app::Main {
    /// The share watched is in the Gallery, filling Kumo's window.
    pub(crate) fn share_fills(&self) -> bool {
        self.present.viewing.is_some() && self.gallery
    }

    /// The dock's Gallery: the share watched comes into it or leaves it for its window, as its
    /// own buttons would. `true`: opened with no share, for one going on nearby.
    pub(crate) fn toggle_gallery(&mut self) -> bool {
        self.gallery = !self.gallery;
        self.gallery_auto = false;
        if self.present.viewing.is_some() {
            self.present.place.window = !self.gallery;
            return false;
        }
        self.gallery
    }

    /// `key`'s share is about to be watched: one opened from the map brings its own Gallery,
    /// unless you last chose the window.
    pub(crate) fn gallery_for_share(&mut self, key: &str) {
        let watching = self.present.viewing.as_ref();
        if watching.is_none() && !self.gallery && !self.present.place.window {
            self.gallery = true;
            self.gallery_auto = true;
        }
        if watching.is_some_and(|v| v.presenter != key) {
            // Choosing another share yourself makes the Gallery yours.
            self.gallery_auto = false;
        }
    }

    /// A share's (or the Gallery's) mode chosen: `Some(full)` when the window must go full
    /// screen or leave it.
    pub(crate) fn choose_view_mode(&mut self, mode: ViewMode) -> Option<bool> {
        let watching = self.present.viewing.is_some();
        let place = &mut self.present.place;
        match mode {
            ViewMode::Window if watching => {
                self.gallery = false;
                self.gallery_auto = false;
                // Remembered for the next share.
                place.window = true;
                None
            }
            ViewMode::App | ViewMode::Screen if watching || self.gallery => {
                if watching {
                    place.window = false;
                }
                // Opened for the share, so it closes with it.
                if !self.gallery {
                    self.gallery = true;
                    self.gallery_auto = true;
                }
                let full = mode == ViewMode::Screen;
                (place.full_screen != full).then(|| {
                    place.full_screen = full;
                    full
                })
            }
            _ => None,
        }
    }

    /// The Gallery and its full screen, in the share header's terms.
    pub fn view_mode(&self) -> ViewMode {
        if !self.gallery {
            ViewMode::Window
        } else if self.present.place.full_screen {
            ViewMode::Screen
        } else {
            ViewMode::App
        }
    }

    /// A share that fills hides the office's chat: there the chat over the share toggles.
    pub fn toggle_chat(&mut self, now: Instant) {
        if self.share_fills() {
            self.present.place.chat = !self.present.place.chat;
        } else {
            let open = !self.chat_panel.value();
            self.chat_panel.go_mut(open, now);
        }
    }

    /// Shows the open conversation, over a share that fills too (the office's chat is hidden
    /// under it).
    pub(crate) fn show_conversation(&mut self, now: Instant) {
        self.conversation.go_mut(true, now);
        if !self.chat_panel.value() {
            self.chat_panel.go_mut(true, now);
        }
        if self.share_fills() {
            self.present.place.chat = true;
        }
    }

    /// The field of the conversation shown in the chat, for C to type in at once.
    pub fn chat_field(&self) -> Option<iced::widget::Id> {
        let shown = if self.share_fills() {
            self.present.place.chat
        } else {
            self.chat_panel.value()
        };
        (shown
            && self.chat.open.is_some()
            && self.conversation.value()
            && !self.pane_covered(&self.chat))
        .then(|| match self.chat.edit {
            Some(_) => self.chat.ids.edit.clone(),
            None => self.chat.ids.composer.clone(),
        })
    }

    /// The Gallery's faces are on screen: no share covers them.
    pub fn faces_shown(&self) -> bool {
        self.gallery && !self.share_fills()
    }

    /// The People panel is on screen: open beside a share, and no chat over it.
    pub fn people_shown(&self) -> bool {
        let p = &self.present.place;
        self.share_fills() && p.people && !(p.chat && p.people_left)
    }

    /// Over a share that fills, the chat over it.
    pub fn chat_shown(&self) -> bool {
        if self.share_fills() {
            self.present.place.chat
        } else {
            self.chat_panel.value()
        }
    }

    /// Public Chat (`public`) or Nearby Chat is in the conversation pane, on screen.
    pub fn session_shown(&self, public: bool) -> bool {
        self.session_open
            && self.session_public == public
            && self.conversation.value()
            && self.chat_shown()
    }

    /// What the row of Public Chat (`public`) or Nearby Chat counts: private lines show in both,
    /// and under Nearby until one of them is seen.
    pub fn session_unread_of(&self, public: bool) -> u64 {
        let u = &self.session_unread;
        if public { u[1] } else { u[0] + u[2] }
    }

    /// A Floor chat line came in; `focused`: the main window has the keys. Whether it was seen
    /// (no chime or card then, as for a conversation you are reading).
    pub fn session_line_arrived(&mut self, chat: SessionChat, focused: bool) -> bool {
        let seen = focused
            && !self.modal_open()
            && match chat {
                SessionChat::Public => self.session_shown(true),
                SessionChat::Nearby => self.session_shown(false),
                SessionChat::Private => self.session_shown(true) || self.session_shown(false),
            };
        if !seen {
            self.session_unread[session_slot(chat)] += 1;
        }
        seen
    }

    /// Clears the count of the Floor chat on screen, and returns it (its cards go too); run after
    /// every update, since it comes back on screen in many ways (the C key, a share, the
    /// window's focus, a dialog closing).
    pub fn sync_session_seen(&mut self, focused: bool) -> Option<SessionChat> {
        let public = self.session_public;
        if !(focused && !self.modal_open() && self.session_shown(public)) {
            return None;
        }
        let chat = if public {
            SessionChat::Public
        } else {
            SessionChat::Nearby
        };
        self.session_unread[session_slot(chat)] = 0;
        self.session_unread[session_slot(SessionChat::Private)] = 0;
        Some(chat)
    }
}

fn session_slot(chat: SessionChat) -> usize {
    match chat {
        SessionChat::Nearby => 0,
        SessionChat::Public => 1,
        SessionChat::Private => 2,
    }
}

/// A recording you started.
#[derive(Debug, Clone)]
pub struct MyRecording {
    pub instance_id: String,
    pub recording_id: Option<String>,
    pub since: Instant,
}

/// What the dock's Present or Record has open above the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockMenu {
    /// Calls are off: one click joins the call to present.
    JoinToPresent,
    /// Record's choice of recording.
    Record,
}

impl DockMenu {
    /// Opens `menu`, or closes it when it is the one open.
    pub fn toggle(open: Option<DockMenu>, menu: DockMenu) -> Option<DockMenu> {
        (open != Some(menu)).then_some(menu)
    }
}

/// Where the bundled Relay's meetings recorder is (Better Kumo's local recording).
#[derive(Debug, Clone, PartialEq, Eq)]
// The browser build has no Relay: only the desktop app reads these from it.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum LocalPhase {
    /// The meetings module is not installed; `Some` while it installs (percent).
    NoModule {
        installing: Option<u8>,
    },
    /// Ready; recordings start by hand.
    Off,
    /// Automatic recording waits for Kumo's call.
    Unavailable,
    /// Automatic recording waits for people nearby.
    NotInCall,
    /// Automatic recording listens for a conversation to start.
    Listening,
    /// A conversation started: recording begins in `seconds_left`.
    Waiting {
        seconds_left: u64,
    },
    /// `since_ms` is the start moved later by the pauses, so `now - since_ms` is the time
    /// recorded.
    Recording {
        since_ms: i64,
    },
    Paused {
        since_ms: i64,
        paused_ms: i64,
    },
}

/// What the dock's Record asks the local recorder besides Start and Stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalAction {
    Pause,
    Continue,
    Note(String),
    PauseTranscription,
    ResumeTranscription,
}

/// Someone else's cloud recording. It follows its starter's conversation (the official client
/// records whoever is in earshot of them), so it is yours exactly while they are in your earshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherRecording {
    pub instance_id: String,
    /// The starter's call session id.
    pub started_by: Option<String>,
    pub who: String,
}

impl OtherRecording {
    /// Its starter, while in your earshot (`near`: the call's tiles).
    pub fn near<'a>(
        &self,
        near: &'a [kumo_core::call::CallTile],
    ) -> Option<&'a kumo_core::call::CallTile> {
        let id = self.started_by.as_deref()?;
        near.iter()
            .find(|t| !t.is_local && t.participant_id.as_deref() == Some(id))
    }
}

/// The local recorder's state, as Better Kumo shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalRecording {
    pub phase: LocalPhase,
    /// Automatic recording (Relay Settings → Meetings) is on.
    pub auto_start: bool,
    /// Meetings being transcribed now.
    pub transcribing: usize,
    /// What transcription is doing, for people; `None` while there is nothing to transcribe.
    pub transcription: Option<String>,
    pub transcription_paused: bool,
    /// The speech model downloading (percent).
    pub model_download: Option<u8>,
    pub problem: Option<String>,
}

impl LocalRecording {
    pub fn recording(&self) -> bool {
        matches!(self.phase, LocalPhase::Recording { .. })
    }

    pub fn paused(&self) -> bool {
        matches!(self.phase, LocalPhase::Paused { .. })
    }

    pub fn installed(&self) -> bool {
        !matches!(self.phase, LocalPhase::NoModule { .. })
    }

    /// Recording, about to start or transcribing: worth watching closely.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn busy(&self) -> bool {
        self.transcribing > 0
            || self.model_download.is_some()
            || matches!(
                self.phase,
                LocalPhase::Recording { .. }
                    | LocalPhase::Waiting { .. }
                    | LocalPhase::NoModule {
                        installing: Some(_)
                    }
            )
    }

    /// One line: the phase with its time, then transcriptions and the speech model.
    pub fn line(&self, now_ms: i64) -> String {
        let mut line = self.phase_line(now_ms);
        if let Some(p) = self.model_download {
            line.push_str(&format!(" · speech model {p}%"));
        }
        match &self.transcription {
            Some(t) => {
                line.push_str(" · ");
                line.push_str(&t.to_lowercase());
            }
            None if self.transcribing > 0 => {
                line.push_str(&format!(" · transcribing {}…", self.transcribing))
            }
            None => {}
        }
        line
    }

    pub fn phase_line(&self, now_ms: i64) -> String {
        match &self.phase {
            LocalPhase::NoModule { installing: None } => {
                "The meetings module is not installed".into()
            }
            LocalPhase::NoModule {
                installing: Some(p),
            } => format!("Installing the meetings module… {p}%"),
            LocalPhase::Off => "Not recording".into(),
            LocalPhase::Unavailable => "Waiting for the call".into(),
            LocalPhase::NotInCall => "Waiting for people nearby".into(),
            LocalPhase::Listening => "Listening for a conversation".into(),
            LocalPhase::Waiting { seconds_left } => format!("Starting in {seconds_left} s"),
            LocalPhase::Recording { since_ms } => {
                format!(
                    "Recording {}",
                    clock(((now_ms - since_ms).max(0) / 1000) as u64)
                )
            }
            LocalPhase::Paused {
                since_ms,
                paused_ms,
            } => format!(
                "Paused at {}",
                clock(((paused_ms - since_ms).max(0) / 1000) as u64)
            ),
        }
    }
}

/// Moving or resizing the presentation's window. Points are the cursor in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlaceMsg {
    /// By its title.
    Start(iced::Point),
    Resize(Edges, iced::Point),
    /// By the people panel's inner edge: where, the panel's width as drawn and the most it
    /// may take.
    PeopleResize(iced::Point, f32, f32),
    Move(iced::Point),
    End,
}

/// Small enough to keep a presentation in a corner and see the office around it.
pub const MIN_VIEW: iced::Size = iced::Size::new(200.0, 130.0);
/// Below this width the header shows only the title, the pointer (while on), mode and close.
pub const COMPACT_WIDTH: f32 = 520.0;
/// Below this width the pointer's colours and emoji do not fit beside the rest of the header.
pub const PALETTE_WIDTH: f32 = 860.0;

/// The people panel is no narrower than one small tile.
pub const PEOPLE_MIN: f32 = 160.0;
/// It takes at most this share of the room beside the presentation, so the presentation stays.
pub const PEOPLE_SHARE: f32 = 0.6;
/// Its width at first.
pub const PEOPLE_WIDTH: f32 = 260.0;
pub const PEOPLE_PAD: f32 = 10.0;
pub const PEOPLE_GAP: f32 = 8.0;
/// Its inner edge, held to resize it.
pub const PEOPLE_EDGE: f32 = 6.0;
/// Tiles narrower than this go one under another.
const PEOPLE_TILE: f32 = 180.0;

/// The people panel's room inside its padding and edge, its columns, and a tile's outer width.
fn people_grid(width: f32) -> (f32, usize, f32) {
    let inner = width - 2.0 * PEOPLE_PAD - PEOPLE_EDGE;
    let cols = (((inner + PEOPLE_GAP) / (PEOPLE_TILE + PEOPLE_GAP)).floor() as usize).max(1);
    let tile = (inner - PEOPLE_GAP * (cols - 1) as f32) / cols as f32;
    (inner, cols, tile.max(0.0))
}

/// The people panel's columns and its tiles' picture width, at `width` wide.
pub fn people_tiles(width: f32) -> (usize, f32) {
    let (_, cols, tile) = people_grid(width);
    (cols, (tile - crate::ui::office::TILE_CHROME.width).max(0.0))
}

/// The distance from the `i`th of `in_row` tiles in a row of the people panel to the panel's side
/// toward the picture, its left side unless the panel is on the `left`.
pub fn people_reach(width: f32, in_row: usize, i: usize, left: bool) -> f32 {
    let (inner, _, tile) = people_grid(width);
    let row = in_row as f32 * tile + in_row.saturating_sub(1) as f32 * PEOPLE_GAP;
    // A short last row is centred.
    let before = (inner - row) / 2.0 + i as f32 * (tile + PEOPLE_GAP);
    let after = inner - before - tile;
    PEOPLE_PAD + PEOPLE_EDGE + if left { after } else { before }
}

pub const FULL_SCREEN_HINT: &str = "Full screen (Esc leaves it)";
pub const LEAVE_FULL_SCREEN_HINT: &str = "Leave full screen (Esc)";

/// How a presentation is shown: what [`crate::app::Main::view_mode`] makes of the Gallery and
/// its full screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// In the Gallery, over all of Kumo's window, with everyone's cameras beside it.
    App,
    /// In a window over the map that moves and resizes: the Gallery is off.
    Window,
    /// The Gallery over the whole screen (macOS full screen).
    Screen,
}

/// Where a presentation goes and where its window is: kept from one presentation to the
/// next, as the official app keeps its window.
#[derive(Debug, Clone)]
pub struct Place {
    /// As moved or resized, in map coordinates; `None`: over the whole map.
    pub rect: Option<iced::Rectangle>,
    /// You last put a share in its window over the map: the next one opens there.
    pub window: bool,
    /// The Gallery is over the whole screen (macOS full screen), with a share in it or not.
    pub full_screen: bool,
    /// The chat is open over a presentation in the Gallery.
    pub chat: bool,
    /// Everyone's cameras beside a presentation in the Gallery.
    pub people: bool,
    /// That panel's width, as resized.
    pub people_width: f32,
    /// That panel is on the left of the presentation (on its right at first).
    pub people_left: bool,
    /// That panel's width as last drawn, which the room beside the presentation may narrow.
    pub people_drawn: std::cell::Cell<f32>,
    drag: Option<PlaceDrag>,
    /// The people panel's edge held: where the press was, the width then and the most.
    people_drag: Option<(f32, f32, f32)>,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            rect: None,
            window: false,
            full_screen: false,
            chat: false,
            people: true,
            people_width: PEOPLE_WIDTH,
            people_left: false,
            people_drawn: std::cell::Cell::new(PEOPLE_WIDTH),
            drag: None,
            people_drag: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PlaceDrag {
    resize: Option<Edges>,
    anchor: iced::Point,
    from: iced::Rectangle,
}

impl Place {
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.people_drag.is_some()
    }

    pub fn drag_cursor(&self) -> Option<iced::mouse::Interaction> {
        if self.people_drag.is_some() {
            return Some(iced::mouse::Interaction::ResizingHorizontally);
        }
        let d = self.drag?;
        Some(
            d.resize
                .map_or(iced::mouse::Interaction::Grabbing, Edges::cursor),
        )
    }

    pub fn on(&mut self, msg: PlaceMsg, map: iced::Size) {
        let start = |resize, anchor| PlaceDrag {
            resize,
            anchor,
            from: self.frame(map),
        };
        match msg {
            PlaceMsg::Start(at) => self.drag = Some(start(None, at)),
            PlaceMsg::Resize(edges, at) => self.drag = Some(start(Some(edges), at)),
            PlaceMsg::PeopleResize(at, drawn, most) => {
                self.people_drag = Some((at.x, drawn, most.max(PEOPLE_MIN)));
            }
            PlaceMsg::Move(p) if self.people_drag.is_some() => {
                let Some((anchor, from, most)) = self.people_drag else {
                    return;
                };
                // Its inner edge follows the pointer: the left edge of a panel on the right.
                let dx = p.x - anchor;
                let width = if self.people_left {
                    from + dx
                } else {
                    from - dx
                };
                self.people_width = width.clamp(PEOPLE_MIN, most);
            }
            PlaceMsg::Move(p) => {
                let Some(d) = self.drag else { return };
                let (dx, dy) = (p.x - d.anchor.x, p.y - d.anchor.y);
                let f = d.from;
                self.rect = Some(if let Some(e) = d.resize {
                    // Clamped here, not in `frame`: frame would push a window grown past the
                    // map back, moving the edge not held.
                    let (mut x0, mut y0) = (f.x, f.y);
                    let (mut x1, mut y1) = (f.x + f.width, f.y + f.height);
                    if e.left {
                        x0 = (x0 + dx).clamp(0.0, (x1 - MIN_VIEW.width).max(0.0));
                    }
                    if e.right {
                        x1 = (x1 + dx)
                            .clamp(x0 + MIN_VIEW.width, map.width.max(x0 + MIN_VIEW.width));
                    }
                    if e.top {
                        y0 = (y0 + dy).clamp(0.0, (y1 - MIN_VIEW.height).max(0.0));
                    }
                    if e.bottom {
                        y1 = (y1 + dy)
                            .clamp(y0 + MIN_VIEW.height, map.height.max(y0 + MIN_VIEW.height));
                    }
                    iced::Rectangle {
                        x: x0,
                        y: y0,
                        width: x1 - x0,
                        height: y1 - y0,
                    }
                } else {
                    iced::Rectangle {
                        x: f.x + dx,
                        y: f.y + dy,
                        ..f
                    }
                });
            }
            PlaceMsg::End => {
                self.drag = None;
                self.people_drag = None;
            }
        }
    }

    /// Where it is drawn on a map of `map` size: as placed, kept inside the map; at first
    /// over the map clear of its buttons and the dock.
    pub fn frame(&self, map: iced::Size) -> iced::Rectangle {
        let r = self.rect.unwrap_or(iced::Rectangle {
            x: 24.0,
            y: 64.0,
            width: map.width - 48.0,
            height: map.height - 160.0,
        });
        let width = r.width.max(MIN_VIEW.width).min(map.width).max(0.0);
        let height = r.height.max(MIN_VIEW.height).min(map.height).max(0.0);
        iced::Rectangle {
            x: r.x.clamp(0.0, (map.width - width).max(0.0)),
            y: r.y.clamp(0.0, (map.height - height).max(0.0)),
            width,
            height,
        }
    }
}

#[derive(Debug, Default)]
pub struct Present {
    /// Where the presentation's window is.
    pub place: Place,
    /// Pinned people (census keys), in the order they were pinned.
    pub pinned: Vec<String>,
    pub viewing: Option<Viewing>,
    pub style: PointerStyle,
    pub pointers: Pointers,
    throttle: CursorThrottle,
    pub recording: Option<MyRecording>,
    /// Others' recordings in the call, wherever they are; shown only while their starter is
    /// in earshot (see [`OtherRecording`]).
    pub others_recording: Vec<OtherRecording>,
    pub recordings_open: bool,
    /// The list shows the rows [`crate::ui::widgets::fold_recordings`] folds away.
    pub older_recordings: bool,
    pub recordings: Option<Result<Vec<Recording>, String>>,
    /// The recording a link or a notification opened Settings → Recordings on: marked there.
    pub shown_recording: Option<String>,
    pub menu: Option<DockMenu>,
    /// The local recorder, as last read; `None` without the bundled Relay.
    pub local: Option<LocalRecording>,
    /// A Start or Stop of the local recorder is on its way.
    pub local_busy: bool,
    pub local_note: String,
}

impl Present {
    pub fn is_pinned(&self, key: &str) -> bool {
        self.pinned.iter().any(|k| k == key)
    }

    /// Tiles in the gallery's order: pinned people first, in the order they were pinned.
    pub fn order<'a, T>(
        &self,
        tiles: impl Iterator<Item = &'a T>,
        key: impl Fn(&T) -> &str,
    ) -> Vec<&'a T>
    where
        T: 'a,
    {
        let mut out: Vec<&T> = tiles.collect();
        out.sort_by_key(|t| {
            self.pinned
                .iter()
                .position(|k| k == key(t))
                .unwrap_or(usize::MAX)
        });
        out
    }

    /// Something needs a timer: a pointer position waits, or stamps and drawings fade.
    pub fn ticking(&self) -> bool {
        self.throttle.waiting() || self.viewing.is_some() && self.pointers.busy()
    }

    /// The local recorder is read every second while Record's menu is open or it is busy.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn watching_local(&self) -> bool {
        self.menu == Some(DockMenu::Record) || self.local.as_ref().is_some_and(|l| l.busy())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

impl App {
    pub fn update_present(&mut self, msg: Msg) -> Task<Message> {
        let backend = self.backend.clone();
        let call = self.call.clone();
        if let Msg::JoinCall = msg {
            return self.join_call_from_offer();
        }
        if let Msg::View(_) = msg
            && !crate::calls::AVAILABLE
        {
            self.toast("Calls", crate::calls::UNAVAILABLE);
            return Task::none();
        }
        if let Msg::Switch(next) = msg {
            let Screen::Main(m) = &self.screen else {
                return Task::none();
            };
            let Some(current) = m.present.viewing.as_ref().map(|v| v.presenter.as_str()) else {
                return Task::none();
            };
            let list = &self.presenting;
            let n = list.len();
            if n < 2 {
                return Task::none();
            }
            let i = list.iter().position(|k| k == current).unwrap_or(0);
            let key = list[if next { (i + 1) % n } else { (i + n - 1) % n }].clone();
            return self.update_present(Msg::View(key));
        }
        let window = self.main_window();
        let set_mode = move |full: bool| match window {
            Some(id) => iced::window::set_mode(
                id,
                if full {
                    iced::window::Mode::Fullscreen
                } else {
                    iced::window::Mode::Windowed
                },
            ),
            None => Task::none(),
        };
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        if let Msg::Mode(mode) = msg {
            let full = m.choose_view_mode(mode);
            let task = full.map_or_else(Task::none, set_mode);
            return Task::batch([task, self.sync_full_screen()]);
        }
        if let Msg::View(key) = &msg {
            m.gallery_for_share(key);
        }
        let me = m.office.map.self_id.clone();
        let p = &mut m.present;
        let now = Instant::now();
        let mut toast: Option<(String, String)> = None;
        let mut task = Task::none();
        let mut closed: Option<String> = None;
        match msg {
            Msg::TogglePin(key) => {
                if let Some(i) = p.pinned.iter().position(|k| *k == key) {
                    p.pinned.remove(i);
                } else {
                    p.pinned.push(key);
                }
            }
            Msg::View(key) => {
                // Leaving and joining again would blank the screen and turn your pointer off.
                if p.viewing.as_ref().is_some_and(|v| v.presenter == key) {
                    return Task::none();
                }
                if let Some(v) = p.viewing.take() {
                    leave_presentation(&backend, &v, &mut p.throttle, now);
                }
                // Your own presentation needs no joining: you present it.
                if me.as_ref() != Some(&key) {
                    backend.send(pointer::join(&key));
                }
                p.viewing = Some(Viewing {
                    presenter: key,
                    frame: None,
                    pointer_on: false,
                    drawing: false,
                    hover: None,
                    gone_since: None,
                });
            }
            Msg::CloseView => {
                // It also closes by itself (the share ended), maybe in the middle of a drag.
                p.place.on(PlaceMsg::End, m.map_view.get());
                if let Some(v) = p.viewing.take() {
                    closed = Some(v.presenter.clone());
                    leave_presentation(&backend, &v, &mut p.throttle, now);
                    p.pointers.clear(&v.presenter);
                    p.place.chat = false;
                    // Your own screen's window closed: the share stops with it, if so set.
                    if me.as_ref() == Some(&v.presenter)
                        && self.settings.stop_share_with_view
                        && backend.calls.sharing_screen()
                    {
                        task = Task::batch([task, Task::done(Message::ToggleScreenShare)]);
                    }
                }
            }
            Msg::TogglePointer => {
                if let Some(v) = p.viewing.as_mut() {
                    v.pointer_on = !v.pointer_on;
                    v.drawing = false;
                    if v.pointer_on {
                        // The web client joins again when the pointer is turned on.
                        backend.send(pointer::join(&v.presenter));
                    } else {
                        if let Some(op) = p.throttle.flush(now) {
                            backend.send(op);
                        }
                        backend.send(pointer::cursor_left(&v.presenter));
                    }
                }
            }
            Msg::Style(style) => p.style = style,
            Msg::PointerMove(x, y) => {
                if let Some(v) = p.viewing.as_mut() {
                    v.hover = Some((x, y));
                    if v.pointer_on {
                        let data =
                            pointer::cursor(&v.presenter, x as f64, y as f64, &p.style, v.drawing);
                        if let Some(me) = me.as_deref() {
                            p.pointers.draw_mine(&v.presenter, me, &data, now);
                        }
                        if let Some(op) = p.throttle.push(data, now) {
                            backend.send(op);
                        }
                    }
                }
            }
            Msg::PointerLeave => {
                if let Some(v) = p.viewing.as_mut() {
                    v.hover = None;
                    v.drawing = false;
                    if v.pointer_on {
                        if let Some(op) = p.throttle.flush(now) {
                            backend.send(op);
                        }
                        backend.send(pointer::cursor_left(&v.presenter));
                    }
                }
            }
            Msg::PointerDown(x, y, w, h) => {
                if let Some(v) = p.viewing.as_mut()
                    && v.pointer_on
                {
                    match &p.style {
                        PointerStyle::Emoji(e) => {
                            let op = pointer::stamp(
                                &v.presenter,
                                e,
                                x as f64,
                                y as f64,
                                w as f64,
                                h as f64,
                                now_ms(),
                            );
                            backend.send(op);
                        }
                        PointerStyle::Color(_) => {
                            v.drawing = true;
                            if let Some(op) = p.throttle.flush(now) {
                                backend.send(op);
                            }
                        }
                    }
                }
            }
            Msg::Mode(_) => {}
            Msg::Chat => p.place.chat = !p.place.chat,
            Msg::People => p.place.people = !p.place.people,
            Msg::PeopleSide => p.place.people_left = !p.place.people_left,
            Msg::Place(d) => p.place.on(d, m.map_view.get()),
            Msg::Switch(_) => {}
            Msg::PointerUp => {
                if let Some(v) = p.viewing.as_mut()
                    && v.drawing
                {
                    v.drawing = false;
                    // Your stroke ends here, not at your next move.
                    if let (Some(me), Some((x, y))) = (me.as_deref(), v.hover) {
                        let data =
                            pointer::cursor(&v.presenter, x as f64, y as f64, &p.style, false);
                        p.pointers.draw_mine(&v.presenter, me, &data, now);
                    }
                    if let Some(op) = p.throttle.flush(now) {
                        backend.send(op);
                    }
                }
            }
            Msg::PointerTick => {
                if let Some(op) = p.throttle.tick(now) {
                    backend.send(op);
                }
                p.pointers.prune(now);
            }
            Msg::JoinCall => {}
            Msg::OfferJoin => p.menu = DockMenu::toggle(p.menu, DockMenu::JoinToPresent),
            Msg::ToggleRecordMenu => {
                p.menu = DockMenu::toggle(p.menu, DockMenu::Record);
                p.local = backend.bundled.local_recording();
            }
            Msg::CloseMenu => p.menu = None,
            Msg::LocalTick => p.local = backend.bundled.local_recording(),
            Msg::StartLocal | Msg::StopLocal => {
                let start = matches!(msg, Msg::StartLocal);
                let bundled = backend.bundled.clone();
                p.local_busy = true;
                task = Task::perform(
                    crate::os::blocking(move || {
                        if start {
                            bundled.start_local_recording()
                        } else {
                            bundled.stop_local_recording()
                        }
                    }),
                    |r| Msg::LocalDone(r.and_then(|r| r)).into(),
                );
            }
            Msg::LocalNote(text) => p.local_note = text,
            Msg::Local(LocalAction::Note(_)) => {
                let typed = p.local_note.clone();
                let text = typed.trim().to_string();
                if text.is_empty() {
                    return Task::none();
                }
                let bundled = backend.bundled.clone();
                p.local_busy = true;
                task = Task::perform(
                    crate::os::blocking(move || bundled.local_action(LocalAction::Note(text))),
                    move |r| Msg::LocalNoted(r.and_then(|r| r), typed).into(),
                );
            }
            Msg::Local(action) => {
                let bundled = backend.bundled.clone();
                p.local_busy = true;
                task = Task::perform(
                    crate::os::blocking(move || bundled.local_action(action)),
                    |r| Msg::LocalDone(r.and_then(|r| r)).into(),
                );
            }
            Msg::LocalNoted(r, typed) => {
                // Kept when it failed; what was typed meanwhile stays.
                if r.is_ok() {
                    p.local_note = p
                        .local_note
                        .strip_prefix(typed.as_str())
                        .unwrap_or(&p.local_note)
                        .trim_start()
                        .to_string();
                }
                p.local_busy = false;
                p.local = backend.bundled.local_recording();
                if let Err(e) = r {
                    toast = Some(("Local recording".into(), e));
                }
            }
            Msg::LocalDone(r) => {
                p.local_busy = false;
                p.local = backend.bundled.local_recording();
                if let Err(e) = r {
                    toast = Some(("Local recording".into(), e));
                }
            }
            Msg::ToggleRecord => {
                p.menu = None;
                if let Some(r) = &p.recording {
                    backend.calls.stop_recording(&r.instance_id);
                } else if call.phase != kumo_core::call::CallPhase::Joined {
                    toast = Some(("Join the call to record".into(), String::new()));
                } else {
                    let instance_id = uuid::Uuid::new_v4().to_string();
                    if backend.calls.start_recording(&instance_id) {
                        p.recording = Some(MyRecording {
                            instance_id,
                            recording_id: None,
                            since: now,
                        });
                        toast = Some(("Starting the recording…".into(), String::new()));
                    } else {
                        toast = Some(("Join the call to record".into(), String::new()));
                    }
                }
            }
            Msg::Registered(Ok(())) => {}
            Msg::Registered(Err(e)) => {
                toast = Some(("Kumospace did not take the recording".into(), e));
            }
            Msg::ToggleRecordings => {
                p.recordings_open = !p.recordings_open;
                p.shown_recording = None;
                if p.recordings_open {
                    p.recordings = None;
                    task = Task::perform(backend.recordings(m.space.name.clone()), |r| {
                        Msg::RecordingsLoaded(r).into()
                    });
                }
            }
            Msg::ToggleOlderRecordings => p.older_recordings = !p.older_recordings,
            Msg::ShowRecording { id, link } => {
                let link_given = link.is_some();
                // Read again: a recording that just finished is not in a list read before.
                p.recordings_open = true;
                p.recordings = None;
                p.shown_recording = Some(id.clone());
                let list = Task::perform(backend.recordings(m.space.name.clone()), |r| {
                    Msg::RecordingsLoaded(r).into()
                });
                // Not downloadable here (another space's, a colleague's): the website. The demo's
                // ids are made up, and a `kumospace://` link has no page.
                let page = link.filter(|l| l.starts_with("http") && !backend.is_demo());
                task = match (link_given, page) {
                    (true, Some(page)) => {
                        let link = Task::perform(backend.recording_link(id), move |r| {
                            Msg::DownloadLink(Ok(r.unwrap_or(page))).into()
                        });
                        Task::batch([list, link])
                    }
                    (true, None) => {
                        let link = Task::perform(backend.recording_link(id), |r| {
                            Msg::DownloadLink(r).into()
                        });
                        Task::batch([list, link])
                    }
                    (false, _) => list,
                };
            }
            Msg::RecordingsLoaded(r) => {
                p.recordings = Some(r.map(recording::finished));
            }
            Msg::Download(id) => {
                task = Task::perform(backend.recording_link(id), |r| Msg::DownloadLink(r).into());
            }
            Msg::DownloadLink(Ok(url)) => {
                crate::web_link::open(&url);
            }
            Msg::DownloadLink(Err(e)) => {
                toast = Some(("Could not retrieve download link".into(), e));
            }
        }
        let _ = me;
        let next = closed.and_then(|gone| m.share_view_closed(&gone, &call).map(String::from));
        if let Some((title, body)) = toast {
            self.toast(title, body);
        }
        let task = Task::batch([task, self.sync_full_screen()]);
        // Opened at once, not queued: nothing may land between the close and the handoff.
        match next {
            Some(key) => Task::batch([task, self.update_present(Msg::View(key))]),
            None => task,
        }
    }

    /// Full screen is the Gallery's: it ends when the Gallery closes.
    pub(crate) fn sync_full_screen(&mut self) -> Task<Message> {
        let window = self.main_window();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        if !m.present.place.full_screen || m.gallery {
            return Task::none();
        }
        m.present.place.full_screen = false;
        window.map_or(Task::none(), |id| {
            iced::window::set_mode(id, iced::window::Mode::Windowed)
        })
    }

    /// A cloud recording's news from the call.
    pub fn on_recording(&mut self, news: RecordingNews) -> Task<Message> {
        let backend = self.backend.clone();
        let near = self.call.tiles.clone();
        let names: Vec<(String, String)> = self
            .call
            .tiles
            .iter()
            .filter_map(|t| Some((t.participant_id.clone()?, t.name.clone())))
            .collect();
        let my_id = self
            .call
            .tiles
            .iter()
            .find(|t| t.is_local)
            .and_then(|t| t.participant_id.clone());
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let floor = m.office.map.current_floor_id().map(String::from);
        let space = m.space.name.clone();
        let p = &mut m.present;
        let mut toast: Option<(String, String)> = None;
        // Someone else's recording is news (`Toast::lasting`); yours is a confirmation.
        let mut theirs = false;
        let mut task = Task::none();
        let started = matches!(news, RecordingNews::Started { .. });
        match news {
            RecordingNews::Started {
                recording_id,
                instance_id,
                started_by,
                recorded,
            } => {
                let mine = p
                    .recording
                    .as_ref()
                    .is_some_and(|r| r.instance_id == instance_id);
                let known = p
                    .recording
                    .as_ref()
                    .is_some_and(|r| r.recording_id.as_deref() == Some(recording_id.as_str()))
                    || p.others_recording
                        .iter()
                        .any(|r| r.instance_id == instance_id);
                if known {
                    // Rejoining the call tells of the running recordings again.
                } else if mine {
                    if let Some(r) = p.recording.as_mut() {
                        r.recording_id = Some(recording_id.clone());
                        r.since = Instant::now();
                    }
                    if let Some(floor) = floor {
                        let body = recording::register_body(&recording_id, &space, &floor, None);
                        task = Task::perform(backend.register_recording(body), |r| {
                            Msg::Registered(r).into()
                        });
                    }
                    toast = Some((
                        "Recording".into(),
                        "Recordings are saved for 30 days".into(),
                    ));
                } else {
                    let who = started_by
                        .as_deref()
                        .and_then(|id| names.iter().find(|(p, _)| p == id))
                        .map_or("Someone".to_string(), |(_, n)| n.clone());
                    // As the official client: only those in the recording hear of it. One floor
                    // call holds every conversation, so a recording of two people elsewhere is
                    // none of yours (and outlives its starter leaving the call).
                    if my_id.as_ref().is_some_and(|me| recorded.contains(me)) {
                        toast = Some((format!("{who} started recording"), String::new()));
                        theirs = true;
                    }
                    p.others_recording.retain(|r| r.instance_id != instance_id);
                    p.others_recording.push(OtherRecording {
                        instance_id,
                        started_by,
                        who,
                    });
                }
            }
            RecordingNews::Stopped { instance_id } => {
                if let Some(r) = p.recording.take_if(|r| r.instance_id == instance_id) {
                    if let Some(id) = r.recording_id {
                        task = Task::perform(backend.stop_recording(id), |r| {
                            Msg::Registered(r).into()
                        });
                    }
                    toast = Some(("Recording stopped".into(), String::new()));
                } else if let Some(i) = p
                    .others_recording
                    .iter()
                    .position(|r| r.instance_id == instance_id)
                {
                    let r = p.others_recording.remove(i);
                    if r.near(&near).is_some() {
                        toast = Some((format!("{} stopped recording", r.who), String::new()));
                        theirs = true;
                    }
                }
            }
            RecordingNews::Error {
                instance_id,
                message,
            } => {
                let mine = p.recording.as_ref().is_some_and(|r| {
                    instance_id.is_none() || instance_id.as_deref() == Some(r.instance_id.as_str())
                });
                if mine {
                    let started = p.recording.take().and_then(|r| r.recording_id).is_some();
                    let title = if started {
                        "Recording stopped due to error"
                    } else {
                        "Recording could not start"
                    };
                    toast = Some((title.into(), message));
                } else if let Some(id) = instance_id {
                    p.others_recording.retain(|r| r.instance_id != id);
                }
            }
        }
        if started && toast.is_some() {
            self.chime(
                crate::sound::Sound::Recording,
                self.settings.sound_recording,
            );
        }
        self.mark_call_tiles();
        match toast {
            Some((title, body)) if theirs => self.notice_logged(title, body),
            Some((title, body)) => self.toast(title, body),
            None => {}
        }
        task
    }

    /// Joins the call from Present's or Record's offer: Settings → Calls turned on.
    fn join_call_from_offer(&mut self) -> Task<Message> {
        if let Screen::Main(m) = &mut self.screen
            && m.present.menu == Some(DockMenu::JoinToPresent)
        {
            m.present.menu = None;
        }
        if self.settings.join_calls {
            return Task::none();
        }
        self.update(Message::ToggleSetting(crate::app::SettingKey::Calls))
    }

    /// The presentation's newest frame, while one is watched and `in_sight` (see
    /// `sync_pictures_sight`); closes it once the share ended, in sight or not.
    pub fn update_presentation_frame(&mut self, in_sight: bool) -> Option<Task<Message>> {
        let Screen::Main(m) = &mut self.screen else {
            return None;
        };
        let v = m.present.viewing.as_mut()?;
        // `KUMO_DEMO_LIVE=<seconds>` (demo): a moving 2560×1656 screen at the video tick for
        // that long, then the view closes, to measure what live frames cost and leave behind.
        if crate::demo::dir().is_some()
            && let Some(secs) = crate::os::env("KUMO_DEMO_LIVE").and_then(|s| s.parse::<u64>().ok())
        {
            static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
            let start = *START.get_or_init(Instant::now);
            if start.elapsed() > Duration::from_secs(secs) {
                if std::env::var_os("KUMO_DEMO_LIVE_DONE").is_none() {
                    eprintln!("demo-live: closed");
                    // SAFETY: only this (UI) thread reads or writes it.
                    unsafe { std::env::set_var("KUMO_DEMO_LIVE_DONE", "1") };
                }
                m.present.viewing = None;
                if std::mem::take(&mut m.gallery_auto) {
                    m.gallery = false;
                }
                return None;
            }
            if !in_sight {
                return None;
            }
            let (w, h) = (2560u32, 1656u32);
            let shift = (start.elapsed().as_millis() / 16) as u32;
            let mut px = vec![0u8; (w * h * 4) as usize];
            for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                p.copy_from_slice(&[((x + shift) / 10) as u8, (y / 7) as u8, 120, 255]);
            }
            v.show(w, h, px);
            return None;
        }
        // None yet (a view just opened, or its picture let go in the tray): the latest frame,
        // even one handed out before.
        let again = v.frame.is_none();
        if m.office.map.self_id.as_ref() == Some(&v.presenter) {
            if in_sight
                && let Some((w, h, px)) = self
                    .backend
                    .calls
                    .own_screen_frame(PRESENTATION_WIDTH, again)
            {
                v.show(w, h, px);
            }
            return None;
        }
        // A Broadcast keeps the tick going while the call reconnects, when it has no screens.
        if self.call.phase != kumo_core::call::CallPhase::Joined {
            return None;
        }
        let peer = self
            .call
            .tiles
            .iter()
            .find(|t| t.key == v.presenter && t.has_screen)
            .and_then(|t| t.participant_id.clone())
            .or_else(|| {
                self.call
                    .beyond
                    .iter()
                    .find(|b| b.key == v.presenter && b.has_screen)
                    .map(|b| b.participant_id.clone())
            });
        if v.ended(peer.is_some(), Instant::now()) {
            return Some(self.update_present(Msg::CloseView));
        }
        if in_sight
            && let Some(peer) = peer
            && let Some((w, h, px)) =
                self.backend
                    .calls
                    .screen_frame(&peer, PRESENTATION_WIDTH, again)
        {
            v.show(w, h, px);
        }
        None
    }

    /// Tells the office you present (or stopped), as the web client does around its share.
    pub fn announce_presenting(&self, on: bool) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        let Some(me) = m.office.map.self_id.clone() else {
            return;
        };
        let p = Presenter { presenter_id: me };
        self.backend.send(if on {
            ClientOp::StartScreenshare(p)
        } else {
            ClientOp::StopScreenshare(p)
        });
    }
}

fn leave_presentation(
    backend: &crate::backend::Backend,
    v: &Viewing,
    throttle: &mut CursorThrottle,
    now: Instant,
) {
    if let Some(op) = throttle.flush(now) {
        backend.send(op);
    }
    if v.pointer_on {
        backend.send(pointer::cursor_left(&v.presenter));
    }
    backend.send(pointer::leave(&v.presenter));
}

/// How long a recording has run, `m:ss` or `h:mm:ss`.
pub fn elapsed(since: Instant) -> String {
    clock(since.elapsed().as_secs())
}

/// Seconds as `m:ss` or `h:mm:ss`.
pub fn clock(s: u64) -> String {
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// How often the pointer timer runs (the drawing interval).
pub const TICK: Duration = pointer::SEND_EVERY_DRAWING;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_from_the_people_panel_clears_the_whole_panel() {
        let (cols, _) = people_tiles(260.0);
        assert_eq!(cols, 1);
        assert_eq!(people_reach(260.0, 1, 0, false), PEOPLE_PAD + PEOPLE_EDGE);
        assert_eq!(people_reach(260.0, 1, 0, true), PEOPLE_PAD + PEOPLE_EDGE);
        let (cols, _) = people_tiles(400.0);
        assert_eq!(cols, 2);
        // Inner 374: two tiles of 183 with a gap of 8.
        assert_eq!(
            people_reach(400.0, 2, 0, false),
            16.0,
            "the tile beside the edge"
        );
        assert_eq!(
            people_reach(400.0, 2, 1, false),
            16.0 + 191.0,
            "past the other tile"
        );
        assert_eq!(
            people_reach(400.0, 2, 0, true),
            16.0 + 191.0,
            "a panel on the left"
        );
        assert_eq!(
            people_reach(400.0, 1, 0, false),
            16.0 + 95.5,
            "a short row, centred"
        );
    }

    #[test]
    fn the_presentation_window_moves_and_resizes_and_stays_on_the_map() {
        let map = iced::Size::new(1000.0, 700.0);
        let mut place = Place::default();
        let first = place.frame(map);
        assert_eq!((first.x, first.y), (24.0, 64.0), "over the map at first");
        place.on(PlaceMsg::Start(iced::Point::new(100.0, 100.0)), map);
        place.on(PlaceMsg::Move(iced::Point::new(60.0, 130.0)), map);
        place.on(PlaceMsg::End, map);
        let moved = place.frame(map);
        assert_eq!((moved.x, moved.y), (0.0, 94.0), "kept inside on the left");
        let corner = Edges {
            right: true,
            bottom: true,
            ..Edges::default()
        };
        place.on(
            PlaceMsg::Resize(corner, iced::Point::new(500.0, 500.0)),
            map,
        );
        place.on(PlaceMsg::Move(iced::Point::new(-900.0, 500.0)), map);
        place.on(PlaceMsg::End, map);
        let small = place.frame(map);
        assert_eq!(small.width, MIN_VIEW.width, "no smaller than the smallest");
        assert!(!place.dragging());
        // A smaller map later: still all on it.
        let tiny = place.frame(iced::Size::new(150.0, 100.0));
        assert_eq!(
            (tiny.x, tiny.y, tiny.width, tiny.height),
            (0.0, 0.0, 150.0, 100.0)
        );
    }

    #[test]
    fn only_a_share_that_starts_in_earshot_opens_by_itself() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut shares = Shares::default();
        let mut update = |joined: bool, near: &[&'static str], all: &[&'static str], s| {
            shares.update(joined, near.iter().copied(), all.iter().copied(), at(s))
        };
        assert_eq!(
            update(false, &["ann"], &["ann"], 0),
            None,
            "there when you joined"
        );
        assert_eq!(update(true, &[], &[], 1), None, "the call still settling");
        assert_eq!(
            update(true, &["ann"], &["ann"], 2),
            None,
            "back within the grace"
        );
        assert_eq!(
            update(true, &["bob"], &["ann", "bob"], 3),
            None,
            "the call still settling"
        );
        assert_eq!(
            update(true, &["bob", "cy"], &["ann", "bob", "cy"], 10),
            Some("cy".into()),
            "cy starts sharing in your earshot"
        );
        assert_eq!(
            update(true, &["cy"], &["ann", "bob", "cy"], 11),
            None,
            "once"
        );
        assert_eq!(
            update(true, &[], &["dee"], 12),
            None,
            "dee shares beyond your earshot"
        );
        assert_eq!(
            update(true, &["dee"], &["dee"], 13),
            None,
            "walking up to dee's share"
        );
        assert_eq!(update(true, &[], &[], 14), None);
        assert_eq!(update(true, &["dee"], &["dee"], 16), None, "a brief drop");
        assert_eq!(update(true, &[], &[], 20), None);
        assert_eq!(
            update(true, &["dee"], &["dee"], 30),
            Some("dee".into()),
            "dee shares again"
        );
        assert_eq!(
            update(false, &["eve"], &["dee", "eve"], 40),
            None,
            "a reconnect"
        );
    }

    #[test]
    fn the_people_panel_resizes_by_its_inner_edge_on_either_side() {
        let map = iced::Size::new(1000.0, 700.0);
        let mut place = Place::default();
        assert_eq!(place.people_width, PEOPLE_WIDTH);
        // On the right: its left edge, dragged left, widens it.
        let press = |x| PlaceMsg::PeopleResize(iced::Point::new(x, 300.0), PEOPLE_WIDTH, 600.0);
        place.on(press(700.0), map);
        assert!(place.dragging());
        place.on(PlaceMsg::Move(iced::Point::new(600.0, 320.0)), map);
        assert_eq!(place.people_width, PEOPLE_WIDTH + 100.0);
        place.on(PlaceMsg::Move(iced::Point::new(5000.0, 320.0)), map);
        assert_eq!(place.people_width, PEOPLE_MIN, "no narrower than one tile");
        place.on(PlaceMsg::Move(iced::Point::new(-5000.0, 320.0)), map);
        assert_eq!(
            place.people_width, 600.0,
            "no wider than the most it may take"
        );
        place.on(PlaceMsg::End, map);
        assert!(!place.dragging());
        assert_eq!(place.rect, None, "the presentation's window stays");
        // On the left: its right edge, dragged right, widens it.
        place.people_left = true;
        place.on(
            PlaceMsg::PeopleResize(iced::Point::new(600.0, 300.0), 600.0, 600.0),
            map,
        );
        place.on(PlaceMsg::Move(iced::Point::new(550.0, 300.0)), map);
        place.on(PlaceMsg::End, map);
        assert_eq!(
            place.people_width, 550.0,
            "it narrows as soon as it is dragged in"
        );
    }

    #[test]
    fn the_presentation_window_resizes_by_every_edge_and_corner() {
        let map = iced::Size::new(1000.0, 700.0);
        let from = iced::Rectangle::new(
            iced::Point::new(300.0, 200.0),
            iced::Size::new(400.0, 300.0),
        );
        let drag_from = |from: iced::Rectangle, edges: Edges, by: (f32, f32)| {
            let mut place = Place {
                rect: Some(from),
                ..Place::default()
            };
            place.on(PlaceMsg::Resize(edges, iced::Point::new(500.0, 500.0)), map);
            place.on(
                PlaceMsg::Move(iced::Point::new(500.0 + by.0, 500.0 + by.1)),
                map,
            );
            place.on(PlaceMsg::End, map);
            let r = place.frame(map);
            (r.x, r.y, r.width, r.height)
        };
        let drag = |edges, by| drag_from(from, edges, by);
        let left = Edges {
            left: true,
            ..Edges::default()
        };
        let top = Edges {
            top: true,
            ..Edges::default()
        };
        let top_left = Edges {
            left: true,
            top: true,
            ..Edges::default()
        };
        let top_right = Edges {
            right: true,
            top: true,
            ..Edges::default()
        };
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        let bottom = Edges {
            bottom: true,
            ..Edges::default()
        };
        let bottom_right = Edges {
            right: true,
            bottom: true,
            ..Edges::default()
        };
        assert_eq!(
            drag(left, (-50.0, 30.0)),
            (250.0, 200.0, 450.0, 300.0),
            "the right edge stays"
        );
        assert_eq!(
            drag(top, (20.0, -40.0)),
            (300.0, 160.0, 400.0, 340.0),
            "the bottom stays"
        );
        assert_eq!(drag(top_left, (30.0, 20.0)), (330.0, 220.0, 370.0, 280.0));
        assert_eq!(drag(top_right, (30.0, 20.0)), (300.0, 220.0, 430.0, 280.0));
        assert_eq!(
            drag(left, (900.0, 0.0)),
            (700.0 - MIN_VIEW.width, 200.0, MIN_VIEW.width, 300.0),
            "the left edge stops at the smallest width, the right edge still put"
        );
        assert_eq!(
            drag(top_left, (-900.0, -900.0)),
            (0.0, 0.0, 700.0, 500.0),
            "stops at the map's top left"
        );
        assert_eq!(
            drag(right, (900.0, 0.0)),
            (300.0, 200.0, 700.0, 300.0),
            "stops at the map's right, the left edge still put"
        );
        assert_eq!(
            drag(bottom, (0.0, 900.0)),
            (300.0, 200.0, 400.0, 500.0),
            "stops at the map's bottom, the top still put"
        );
        assert_eq!(
            drag(bottom_right, (-900.0, -900.0)),
            (300.0, 200.0, MIN_VIEW.width, MIN_VIEW.height)
        );
        let at_left =
            iced::Rectangle::new(iced::Point::new(0.0, 200.0), iced::Size::new(400.0, 300.0));
        assert_eq!(
            drag_from(at_left, left, (-50.0, 0.0)),
            (0.0, 200.0, 400.0, 300.0),
            "already at the map's left: nothing moves"
        );
    }

    #[test]
    fn a_presentation_ends_once_its_screen_stays_out_of_the_call() {
        let mut v = Viewing {
            presenter: "p".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        };
        let t = Instant::now();
        assert!(!v.ended(true, t));
        assert!(!v.ended(false, t), "gone a moment: a reconnect");
        assert!(!v.ended(true, t + SHARE_GONE), "back in time");
        assert!(!v.ended(false, t + SHARE_GONE));
        assert!(!v.ended(false, t + SHARE_GONE * 2 - Duration::from_millis(1)));
        assert!(v.ended(false, t + SHARE_GONE * 2), "gone for good");
    }

    #[test]
    fn pinned_people_come_first_in_pin_order() {
        let p = Present {
            pinned: vec!["c".into(), "a".into()],
            ..Present::default()
        };
        let tiles = ["a", "b", "c", "d"];
        let order: Vec<&&str> = p.order(tiles.iter(), |t| t);
        assert_eq!(order, [&"c", &"a", &"b", &"d"]);
        assert!(p.is_pinned("a") && !p.is_pinned("b"));
    }

    #[test]
    fn present_and_record_menus_open_one_at_a_time() {
        use DockMenu::*;
        assert_eq!(DockMenu::toggle(None, Record), Some(Record));
        assert_eq!(
            DockMenu::toggle(Some(Record), Record),
            None,
            "a second click closes"
        );
        assert_eq!(
            DockMenu::toggle(Some(Record), JoinToPresent),
            Some(JoinToPresent)
        );
        let mut p = Present::default();
        assert!(!p.watching_local());
        p.menu = Some(Record);
        assert!(
            p.watching_local(),
            "read every second while Record's menu is open"
        );
        p.menu = Some(JoinToPresent);
        assert!(!p.watching_local());
        p.local = Some(local(LocalPhase::Waiting { seconds_left: 5 }));
        assert!(p.watching_local(), "and while it is about to record");
    }

    fn local(phase: LocalPhase) -> LocalRecording {
        LocalRecording {
            phase,
            auto_start: false,
            transcribing: 0,
            transcription: None,
            transcription_paused: false,
            model_download: None,
            problem: None,
        }
    }

    #[test]
    fn others_recording_is_yours_while_its_starter_is_in_earshot() {
        let tile = |id: &str, local: bool| kumo_core::call::CallTile {
            key: id.into(),
            participant_id: Some(id.into()),
            name: id.into(),
            avatar: String::new(),
            presence: kumo_core::desktop::Presence::Available,
            is_local: local,
            in_call: true,
            mic_on: false,
            has_camera: false,
            has_screen: false,
            speaking: false,
        };
        let r = OtherRecording {
            instance_id: "i1".into(),
            started_by: Some("s-vai".into()),
            who: "Vaibhav".into(),
        };
        let near = [tile("s-me", true), tile("s-vai", false)];
        assert_eq!(r.near(&near).map(|t| t.key.as_str()), Some("s-vai"));
        // Walked away (or they left the call): no banner; back in earshot, it shows again.
        assert!(r.near(&near[..1]).is_none());
        assert!(
            OtherRecording {
                started_by: None,
                ..r
            }
            .near(&near)
            .is_none()
        );
    }

    #[test]
    fn writes_the_local_recorders_state() {
        let now = 1_000_000;
        let rec = local(LocalPhase::Recording {
            since_ms: now - 95_000,
        });
        assert_eq!(rec.line(now), "Recording 1:35");
        assert!(rec.recording() && rec.busy());
        let long = local(LocalPhase::Recording {
            since_ms: now - 3_725_000,
        });
        assert_eq!(long.line(now), "Recording 1:02:05");
        assert_eq!(
            local(LocalPhase::Waiting { seconds_left: 12 }).line(now),
            "Starting in 12 s"
        );
        assert_eq!(
            local(LocalPhase::Listening).line(now),
            "Listening for a conversation"
        );
        assert_eq!(local(LocalPhase::Off).line(now), "Not recording");
        let missing = local(LocalPhase::NoModule { installing: None });
        assert!(!missing.installed() && !missing.busy());
        assert_eq!(missing.line(now), "The meetings module is not installed");
        assert_eq!(
            local(LocalPhase::NoModule {
                installing: Some(40)
            })
            .line(now),
            "Installing the meetings module… 40%"
        );
        let transcribing = LocalRecording {
            transcribing: 2,
            model_download: Some(30),
            ..local(LocalPhase::Off)
        };
        assert_eq!(
            transcribing.line(now),
            "Not recording · speech model 30% · transcribing 2…"
        );
        assert!(transcribing.busy() && !transcribing.recording());
        let paused = LocalRecording {
            transcribing: 1,
            transcription: Some("Transcription paused at 40%".into()),
            transcription_paused: true,
            ..local(LocalPhase::Paused {
                since_ms: now - 200_000,
                paused_ms: now - 100_000,
            })
        };
        assert_eq!(
            paused.line(now),
            "Paused at 1:40 · transcription paused at 40%"
        );
        assert!(paused.paused() && !paused.recording());
        let clock_skew = local(LocalPhase::Recording { since_ms: now + 5 });
        assert_eq!(clock_skew.line(now), "Recording 0:00");
    }

    #[test]
    fn shows_elapsed_time() {
        let since = Instant::now() - Duration::from_secs(3725);
        assert_eq!(elapsed(since), "1:02:05");
        assert_eq!(elapsed(Instant::now() - Duration::from_secs(65)), "1:05");
    }
}
