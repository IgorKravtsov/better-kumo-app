//! The call's extras as the official app has them: pinned people in the gallery, watching
//! someone's presentation with pointers, drawings and emoji stamps on it, and Kumospace's
//! own recordings. The wire formats live in `kumo_core::{space::pointer, recording}` and
//! `daily_sfu::recording`; this is the app's state and behaviour around them.

use std::time::Duration;

use web_time::{Instant, SystemTime, UNIX_EPOCH};

use iced::Task;
use kumo_core::recording::{self, Recording};
use kumo_core::space::pointer::{self, CursorThrottle, PointerStyle, Pointers};
use kumo_core::ws::{ClientOp, Presenter};

use crate::app::{App, Message, Screen};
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
    LocalDone(Result<(), String>),
    /// Reads the local recorder's status again.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    LocalTick,
    Registered(Result<(), String>),
    ToggleRecordings,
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
    Recording {
        since_ms: i64,
    },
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
    /// The speech model downloading (percent).
    pub model_download: Option<u8>,
    pub problem: Option<String>,
}

impl LocalRecording {
    pub fn recording(&self) -> bool {
        matches!(self.phase, LocalPhase::Recording { .. })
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
        let mut line = match &self.phase {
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
        };
        if let Some(p) = self.model_download {
            line.push_str(&format!(" · speech model {p}%"));
        }
        if self.transcribing > 0 {
            line.push_str(&format!(" · transcribing {}…", self.transcribing));
        }
        line
    }
}

/// Moving or resizing the presentation's window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlaceMsg {
    /// By its title, from where it is drawn now.
    Start(iced::Rectangle),
    /// By its bottom right corner, from where it is drawn now.
    Resize(iced::Rectangle),
    /// The cursor, in window coordinates.
    Move(iced::Point),
    End,
}

/// Small enough to keep a presentation in a corner and see the office around it.
pub const MIN_VIEW: iced::Size = iced::Size::new(200.0, 130.0);
/// Below this width the header shows only the title, the pointer (while on), mode and close.
pub const COMPACT_WIDTH: f32 = 520.0;
/// Below this width the pointer's colours and emoji do not fit beside the rest of the header.
pub const PALETTE_WIDTH: f32 = 860.0;

/// How a presentation is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// Over all of Kumo's window, with nothing of the office beside it.
    #[default]
    App,
    /// In a window over the map that moves and resizes.
    Window,
    /// Over the whole screen (macOS full screen).
    Screen,
}

/// How the presentation is shown and where its window is: kept from one presentation to the
/// next, as the official app keeps its window.
#[derive(Debug, Clone, Default)]
pub struct Place {
    /// As moved or resized, in map coordinates; `None`: over the whole map.
    pub rect: Option<iced::Rectangle>,
    pub mode: ViewMode,
    /// The chat is open over a presentation that fills the window.
    pub chat: bool,
    drag: Option<PlaceDrag>,
}

impl Place {
    /// The presentation fills Kumo's window or the screen.
    pub fn fills(&self) -> bool {
        self.mode != ViewMode::Window
    }
}

#[derive(Debug, Clone, Copy)]
struct PlaceDrag {
    resize: bool,
    /// The cursor where the drag started; known at the first move after the press.
    anchor: Option<iced::Point>,
    from: iced::Rectangle,
}

impl Place {
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn on(&mut self, msg: PlaceMsg) {
        match msg {
            PlaceMsg::Start(from) | PlaceMsg::Resize(from) => {
                self.drag = Some(PlaceDrag {
                    resize: matches!(msg, PlaceMsg::Resize(_)),
                    anchor: None,
                    from,
                });
            }
            PlaceMsg::Move(p) => {
                let Some(d) = self.drag.as_mut() else { return };
                let Some(a) = d.anchor else {
                    d.anchor = Some(p);
                    return;
                };
                let (dx, dy) = (p.x - a.x, p.y - a.y);
                let f = d.from;
                self.rect = Some(if d.resize {
                    iced::Rectangle {
                        width: (f.width + dx).max(MIN_VIEW.width),
                        height: (f.height + dy).max(MIN_VIEW.height),
                        ..f
                    }
                } else {
                    iced::Rectangle {
                        x: f.x + dx,
                        y: f.y + dy,
                        ..f
                    }
                });
            }
            PlaceMsg::End => self.drag = None,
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
    pub recordings: Option<Result<Vec<Recording>, String>>,
    pub menu: Option<DockMenu>,
    /// The local recorder, as last read; `None` without the bundled Relay.
    pub local: Option<LocalRecording>,
    /// A Start or Stop of the local recorder is on its way.
    pub local_busy: bool,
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
        let me = m.office.map.self_id.clone();
        let p = &mut m.present;
        let now = Instant::now();
        let mut toast: Option<(String, String)> = None;
        let mut task = Task::none();
        match msg {
            Msg::TogglePin(key) => {
                if let Some(i) = p.pinned.iter().position(|k| *k == key) {
                    p.pinned.remove(i);
                } else {
                    p.pinned.push(key);
                }
            }
            Msg::View(key) => {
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
                m.gallery = false;
            }
            Msg::CloseView => {
                // It also closes by itself (the share ended), maybe in the middle of a drag.
                p.place.on(PlaceMsg::End);
                if let Some(v) = p.viewing.take() {
                    leave_presentation(&backend, &v, &mut p.throttle, now);
                    p.pointers.clear(&v.presenter);
                    if p.place.mode == ViewMode::Screen {
                        p.place.mode = ViewMode::App;
                        task = set_mode(false);
                    }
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
            Msg::Mode(mode) if p.viewing.is_some() => {
                let was = p.place.mode;
                p.place.mode = mode;
                if (was == ViewMode::Screen) != (mode == ViewMode::Screen) {
                    task = set_mode(mode == ViewMode::Screen);
                }
            }
            Msg::Mode(_) => {}
            Msg::Chat => p.place.chat = !p.place.chat,
            Msg::Place(d) => p.place.on(d),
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
                if p.recordings_open {
                    p.recordings = None;
                    task = Task::perform(backend.recordings(m.space.name.clone()), |r| {
                        Msg::RecordingsLoaded(r).into()
                    });
                }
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
        if let Some((title, body)) = toast {
            self.toast(title, body);
        }
        task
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
        if let Some((title, body)) = toast {
            self.toast(title, body);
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

    /// The presentation's newest frame, while one is watched; closes it once the share ended.
    pub fn update_presentation_frame(&mut self) -> Option<Task<Message>> {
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
        if m.office.map.self_id.as_ref() == Some(&v.presenter) {
            if let Some((w, h, px)) = self.backend.calls.own_screen_frame(PRESENTATION_WIDTH) {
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
        if let Some(peer) = peer
            && let Some((w, h, px)) = self.backend.calls.screen_frame(&peer, PRESENTATION_WIDTH)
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
    fn the_presentation_window_moves_and_resizes_and_stays_on_the_map() {
        let map = iced::Size::new(1000.0, 700.0);
        let mut place = Place::default();
        let first = place.frame(map);
        assert_eq!((first.x, first.y), (24.0, 64.0), "over the map at first");
        place.on(PlaceMsg::Start(first));
        place.on(PlaceMsg::Move(iced::Point::new(100.0, 100.0)));
        place.on(PlaceMsg::Move(iced::Point::new(60.0, 130.0)));
        place.on(PlaceMsg::End);
        let moved = place.frame(map);
        assert_eq!((moved.x, moved.y), (0.0, 94.0), "kept inside on the left");
        place.on(PlaceMsg::Resize(moved));
        place.on(PlaceMsg::Move(iced::Point::new(500.0, 500.0)));
        place.on(PlaceMsg::Move(iced::Point::new(-900.0, 500.0)));
        place.on(PlaceMsg::End);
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
