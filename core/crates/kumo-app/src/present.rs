//! The call's extras as the official app has them: pinned people in the gallery, watching
//! someone's presentation with pointers, drawings and emoji stamps on it, and Kumospace's
//! own recordings. The wire formats live in `kumo_core::{space::pointer, recording}` and
//! `kumo_daily::recording`; this is the app's state and behaviour around them.

use std::time::Duration;

use web_time::{Instant, SystemTime, UNIX_EPOCH};

use iced::Task;
use iced::widget::image::Handle;
use kumo_core::recording::{self, Recording};
use kumo_core::space::pointer::{self, CursorThrottle, PointerStyle, Pointers};
use kumo_core::ws::{ClientOp, Presenter};

use crate::app::{App, Message, Screen};

/// A presentation is shown at most this wide (pixels of the frame kept).
pub const PRESENTATION_WIDTH: u32 = 1600;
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

/// A cloud recording's news, from the call (`kumo_daily::recording::RecordingEvent`).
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
    /// Sends a waiting pointer position and drops finished stamps.
    PointerTick,
    ToggleRecord,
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

/// The presentation being watched.
#[derive(Debug, Clone)]
pub struct Viewing {
    /// The presenter's census key (`presenterId`).
    pub presenter: String,
    pub frame: Option<(Handle, u32, u32)>,
    /// Your pointer is shown to the others.
    pub pointer_on: bool,
    pub drawing: bool,
    /// Where your pointer is, as fractions.
    pub hover: Option<(f32, f32)>,
}

/// A recording you started.
#[derive(Debug, Clone)]
pub struct MyRecording {
    pub instance_id: String,
    pub recording_id: Option<String>,
    pub since: Instant,
}

#[derive(Debug, Default)]
pub struct Present {
    /// Pinned people (census keys), in the order they were pinned.
    pub pinned: Vec<String>,
    pub viewing: Option<Viewing>,
    pub style: PointerStyle,
    pub pointers: Pointers,
    throttle: CursorThrottle,
    pub recording: Option<MyRecording>,
    /// Others' recordings you are in: instance id → who started it.
    pub others_recording: Vec<(String, String)>,
    pub recordings_open: bool,
    pub recordings: Option<Result<Vec<Recording>, String>>,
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
                backend.send(pointer::join(&key));
                p.viewing = Some(Viewing {
                    presenter: key,
                    frame: None,
                    pointer_on: false,
                    drawing: false,
                    hover: None,
                });
                m.gallery = false;
            }
            Msg::CloseView => {
                if let Some(v) = p.viewing.take() {
                    leave_presentation(&backend, &v, &mut p.throttle, now);
                    p.pointers.clear(&v.presenter);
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
            Msg::PointerUp => {
                if let Some(v) = p.viewing.as_mut()
                    && v.drawing
                {
                    v.drawing = false;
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
            Msg::ToggleRecord => {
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
        if matches!(news, RecordingNews::Started { .. }) {
            self.chime(
                crate::sound::Sound::Recording,
                self.settings.sound_recording,
            );
        }
        let backend = self.backend.clone();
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
                if mine {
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
                    if my_id.as_ref().is_some_and(|me| recorded.contains(me)) {
                        toast = Some((format!("{who} started recording"), String::new()));
                    }
                    p.others_recording.retain(|(i, _)| *i != instance_id);
                    p.others_recording.push((instance_id, who));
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
                    .position(|(i, _)| *i == instance_id)
                {
                    let (_, who) = p.others_recording.remove(i);
                    toast = Some((format!("{who} stopped recording"), String::new()));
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
                    p.others_recording.retain(|(i, _)| *i != id);
                }
            }
        }
        if let Some((title, body)) = toast {
            self.toast(title, body);
        }
        task
    }

    /// The presentation's newest frame, while one is watched.
    pub fn update_presentation_frame(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let Some(v) = m.present.viewing.as_mut() else {
            return;
        };
        let Some(peer) = self
            .call
            .tiles
            .iter()
            .find(|t| t.key == v.presenter && t.has_screen)
            .and_then(|t| t.participant_id.clone())
        else {
            return;
        };
        if let Some((w, h, px)) = self.backend.calls.screen_frame(&peer, PRESENTATION_WIDTH) {
            v.frame = Some((Handle::from_rgba(w, h, px), w, h));
        }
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
    let s = since.elapsed().as_secs();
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
    fn shows_elapsed_time() {
        let since = Instant::now() - Duration::from_secs(3725);
        assert_eq!(elapsed(since), "1:02:05");
        assert_eq!(elapsed(Instant::now() - Duration::from_secs(65)), "1:05");
    }
}
