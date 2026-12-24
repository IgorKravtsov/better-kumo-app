//! Broadcasts, watched as the official app does: while a Broadcast is on and you are on a
//! Floor, its Agora channel is joined as audience (`agora-audience`, in `calls.rs`) and a
//! draggable window over the map shows the presenter, with a mute button.
//!
//! The rules, from the web client (`SpacePage`'s `jk`/`Nk`, `WebSocketProvider`'s `f_`):
//! - one viewer per Broadcast type, for the first Broadcast of that type, joined with your
//!   census id as the (string) uid, while you are on a Floor (`roomConfig`) and "Watch
//!   Broadcasts" is on; left when the Broadcast ends or you leave the Floor. Kumo also rejoins
//!   on a Floor change for Broadcasts whose `range` is the Floor (`room`).
//! - presenters play at `soundEnabled ? volume : 0`. libwebrtc's binding has no per-track
//!   volume, so Kumo has mute instead of the 0–100 slider.

use std::cell::Cell;
use std::time::Duration;

use web_time::Instant;

use kumo_core::space::{AgoraChannel, BroadcastKind, SpaceState};

/// A Broadcast to watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// The viewer's identity: the Broadcast, and the Floor for Floor-wide ones.
    pub key: String,
    pub broadcast_id: String,
    pub kind: BroadcastKind,
    pub host_id: String,
    pub channel: AgoraChannel,
    /// Your census id, the uid the web client joins with.
    pub uid: String,
}

/// The engine peer id prefix of one viewer's tracks, `agora:<kind>:<generation>:`: a retiring
/// viewer's late teardown cannot remove its replacement's tracks.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub fn peer_prefix(kind: BroadcastKind, generation: u64) -> String {
    let kind = match kind {
        BroadcastKind::Camera => "camera",
        BroadcastKind::Screen => "screen",
    };
    format!("{PEER_PREFIX}{kind}:{generation}:")
}

/// A Broadcast to watch with the Agora client `generation` (see [`Overlay::on_event`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    pub wanted: Wanted,
    pub generation: u64,
}

/// The prefix every Broadcast track shares (to mute them all).
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub const PEER_PREFIX: &str = "agora:";

/// Which Broadcasts the office says to watch now. `allowed`: Kumo has calls, "Watch Broadcasts"
/// is on and others' privacy does not hide them. See [`Hold`] for reconnects.
pub fn wanted(state: &SpaceState, allowed: bool) -> Vec<Wanted> {
    if !allowed || !state.connected {
        return Vec::new();
    }
    let Some(floor) = state.map.current_floor_id() else {
        return Vec::new();
    };
    let Some(uid) = state.self_key.clone().or_else(|| state.map.self_id.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for kind in [BroadcastKind::Camera, BroadcastKind::Screen] {
        let Some(b) = state.broadcasts.iter().find(|b| b.kind == kind) else {
            continue;
        };
        let Some(channel) = b.media.clone() else {
            continue;
        };
        let key = if b.range.as_deref() == Some("room") {
            format!("{}@{floor}", b.id)
        } else {
            b.id.clone()
        };
        out.push(Wanted {
            key,
            broadcast_id: b.id.clone(),
            kind,
            host_id: b.host_id.clone(),
            channel,
            uid: uid.clone(),
        });
    }
    out
}

/// How long viewers outlast an office reconnect: the office's state is empty until it has sent
/// it again.
pub const GRACE: Duration = Duration::from_secs(20);

/// Keeps watching through a short office reconnect instead of leaving and joining Agora again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hold {
    last: Vec<Wanted>,
    /// When the office went away, or came back.
    down_since: Option<Instant>,
    up_since: Option<Instant>,
}

impl Hold {
    /// What to watch: `fresh` ([`wanted`]), or while the office is away (at most [`GRACE`]) and
    /// just after it is back, what was watched before for each type it has not resent yet.
    pub fn next(&mut self, state: &SpaceState, allowed: bool, now: Instant) -> Vec<Wanted> {
        if !allowed {
            *self = Hold::default();
            return Vec::new();
        }
        let fresh = wanted(state, allowed);
        if !state.connected {
            let since = *self.down_since.get_or_insert(now);
            self.up_since = None;
            if now.duration_since(since) >= GRACE {
                self.last.clear();
            }
            return self.last.clone();
        }
        if self.down_since.take().is_some() {
            self.up_since = Some(now);
        }
        let settling = self.up_since.is_some_and(|t| now.duration_since(t) < GRACE);
        let mut out = fresh;
        if settling {
            for w in &self.last {
                if !out.iter().any(|f| f.kind == w.kind) {
                    out.push(w.clone());
                }
            }
        } else {
            self.up_since = None;
        }
        self.last = out.clone();
        out
    }

    /// When [`Self::next`] would answer otherwise with no news from the office: the end of
    /// the grace while it is away, or of the settling once it is back.
    pub fn deadline(&self) -> Option<Instant> {
        self.down_since.or(self.up_since).map(|t| t + GRACE)
    }
}

/// A track a viewer receives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackView {
    /// The presenter's census id (their Agora uid).
    pub user: String,
    pub video: bool,
    /// The engine's peer id for frames.
    pub peer_id: String,
    pub muted: bool,
}

/// What a viewer reports (agora-audience's events, which the browser build does not have).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub enum ViewerEvent {
    Connecting,
    Connected,
    Reconnecting,
    Tracks(Vec<TrackView>),
    Ended(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Live,
    Reconnecting,
    Ended(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub key: String,
    pub kind: BroadcastKind,
    pub host_id: String,
    pub status: Status,
    pub tracks: Vec<TrackView>,
    /// The Agora client whose events it takes, given when the viewer is made; any other
    /// client's events are dropped.
    generation: u64,
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub key: String,
    pub kind: BroadcastKind,
    /// The presenter shown (their census id).
    pub presenter: String,
    /// Their video's engine peer id, when a picture comes.
    pub video_peer: Option<String>,
    pub status: Status,
}

/// The window: the viewers, mute and where it was dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    pub viewers: Vec<Viewer>,
    /// What the viewers were made for, to do nothing while it stays the same.
    wanted: Vec<Wanted>,
    hold: Hold,
    /// The last generation given, and the [`Hold`] deadline a wake-up was asked for.
    generations: u64,
    woken_at: Option<Instant>,
    pub muted: bool,
    /// How far it was dragged from its place (bottom right of the map), in pixels.
    pub offset: (f32, f32),
    /// Its width as chosen; the picture keeps 16:9 under it.
    pub width: f32,
    drag: Option<Drag>,
    /// The last drawing: its width, and the offsets that kept it inside the map.
    drawn: Cell<Option<Drawn>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn {
    width: f32,
    x: (f32, f32),
    y: (f32, f32),
}

/// The window's width: the default, and the smallest and largest it can be made.
pub const WIDTH: f32 = 340.0;
pub const MIN_WIDTH: f32 = 240.0;
pub const MAX_WIDTH: f32 = 1280.0;
const STEP: f32 = 1.25;
/// The bar it becomes on a map too small for the window: as wide as it can be up to
/// [`COMPACT_WIDTH`], and not at all below [`COMPACT_MIN_WIDTH`].
pub const COMPACT_HEIGHT: f32 = 40.0;
const COMPACT_WIDTH: f32 = 240.0;
const COMPACT_MIN_WIDTH: f32 = 120.0;
/// Around the picture: the padding, the header and the controls row.
pub const CHROME: f32 = 92.0;

/// Where it is drawn: the whole window, or the compact bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub compact: bool,
    pub width: f32,
    pub height: f32,
    pub x: f32,
    pub y: f32,
}

/// What it keeps clear of on the map: `margin` around, the map's buttons above (`top`) and on
/// the right (`right`), the dock below (`bottom`, where it starts).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edges {
    pub margin: f32,
    pub top: f32,
    pub bottom: f32,
    pub right: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    /// The cursor where the drag started; known at the first move after the press.
    anchor: Option<(f32, f32)>,
    from: (f32, f32),
    /// By its top left corner: it grows up and left, its bottom right corner staying put.
    resize: Option<f32>,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay {
            viewers: Vec::new(),
            wanted: Vec::new(),
            hold: Hold::default(),
            generations: 0,
            woken_at: None,
            muted: false,
            offset: (0.0, 0.0),
            width: WIDTH,
            drag: None,
            drawn: Cell::new(None),
        }
    }
}

pub fn title(kind: BroadcastKind) -> &'static str {
    match kind {
        BroadcastKind::Camera => "Broadcasting now",
        BroadcastKind::Screen => "Presenting now",
    }
}

impl Overlay {
    /// Follows the office through [`Hold`]: what to watch, when that changed.
    pub fn update(
        &mut self,
        state: &SpaceState,
        allowed: bool,
        now: Instant,
    ) -> Option<Vec<Watch>> {
        let wanted = self.hold.next(state, allowed, now);
        self.sync(&wanted).then(|| self.watching())
    }

    /// The viewers' Broadcasts and the client generation each one takes events from.
    pub fn watching(&self) -> Vec<Watch> {
        self.wanted
            .iter()
            .filter_map(|w| {
                let v = self.viewers.iter().find(|v| v.key == w.key)?;
                Some(Watch {
                    wanted: w.clone(),
                    generation: v.generation,
                })
            })
            .collect()
    }

    /// A [`Hold`] deadline not asked for yet: [`Self::update`] is due again then.
    pub fn wake_at(&mut self) -> Option<Instant> {
        let at = self.hold.deadline();
        if at == self.woken_at {
            return None;
        }
        self.woken_at = at;
        at
    }

    /// Unique for the whole run, not per window: a new office screen gets a new Overlay while an
    /// old client may still be tearing down on the same engine.
    fn next_generation(&mut self) -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.generations = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.generations
    }

    /// A viewer per wanted Broadcast; false when nothing changed.
    pub fn sync(&mut self, wanted: &[Wanted]) -> bool {
        if self.wanted == wanted {
            return false;
        }
        self.wanted = wanted.to_vec();
        self.viewers
            .retain(|v| wanted.iter().any(|w| w.key == v.key));
        for w in wanted {
            if !self.viewers.iter().any(|v| v.key == w.key) {
                let generation = self.next_generation();
                self.viewers.push(Viewer {
                    key: w.key.clone(),
                    kind: w.kind,
                    host_id: w.host_id.clone(),
                    status: Status::Connecting,
                    tracks: Vec::new(),
                    generation,
                });
            }
        }
        if self.viewers.is_empty() {
            self.drag = None;
        }
        true
    }

    /// "Try again" on an ended viewer: a new client, and the next [`Self::sync`] does its work
    /// even with the same Broadcasts.
    pub fn retry(&mut self, key: &str) {
        let generation = self.next_generation();
        if let Some(v) = self.viewers.iter_mut().find(|v| v.key == key) {
            v.status = Status::Connecting;
            v.tracks.clear();
            v.generation = generation;
        }
        self.wanted.clear();
    }

    /// News from the Agora client `generation`: only the viewer's own client is heard.
    pub fn on_event(&mut self, key: &str, generation: u64, event: ViewerEvent) {
        let Some(v) = self
            .viewers
            .iter_mut()
            .find(|v| v.key == key && v.generation == generation)
        else {
            return;
        };
        match event {
            ViewerEvent::Connecting => {
                if v.status != Status::Reconnecting {
                    v.status = Status::Connecting;
                }
            }
            ViewerEvent::Connected => v.status = Status::Live,
            ViewerEvent::Reconnecting => {
                v.status = Status::Reconnecting;
                v.tracks.clear();
            }
            ViewerEvent::Tracks(t) => v.tracks = t,
            ViewerEvent::Ended(reason) => {
                v.status = Status::Ended(reason);
                v.tracks.clear();
            }
        }
    }

    pub fn visible(&self) -> bool {
        !self.viewers.is_empty()
    }

    /// A presentation (screen) first, as it is what people watch; else the camera
    /// Broadcast's first presenter with a live picture, else its host.
    pub fn shown(&self) -> Option<Shown> {
        let v = self
            .viewers
            .iter()
            .find(|v| v.kind == BroadcastKind::Screen && v.status != Status::Connecting)
            .or_else(|| {
                self.viewers
                    .iter()
                    .find(|v| v.kind == BroadcastKind::Camera)
            })
            .or_else(|| self.viewers.first())?;
        let video = v.tracks.iter().find(|t| t.video && !t.muted);
        Some(Shown {
            key: v.key.clone(),
            kind: v.kind,
            presenter: video.map_or_else(|| v.host_id.clone(), |t| t.user.clone()),
            video_peer: video.map(|t| t.peer_id.clone()),
            status: v.status.clone(),
        })
    }

    /// Whether the Broadcasts' audio is off: your sound is off, or they are muted.
    pub fn audio_muted(&self, deafened: bool) -> bool {
        deafened || self.muted
    }

    /// The camera presenters whose voice comes with a Broadcast now (its viewer is live with
    /// their audio track): the ones silenced in the call, as the web client does.
    pub fn voiced_presenters(&self) -> Vec<&str> {
        self.viewers
            .iter()
            .filter(|v| v.kind == BroadcastKind::Camera && v.status == Status::Live)
            .flat_map(|v| v.tracks.iter().filter(|t| !t.video))
            .map(|t| t.user.as_str())
            .collect()
    }

    /// The widest it can be drawn on a map of `map` size (below [`MIN_WIDTH`]: not at all).
    pub fn fit(map: (f32, f32)) -> f32 {
        (map.0 - 32.0)
            .min((map.1 - 80.0 - CHROME) * 16.0 / 9.0 + 20.0)
            .min(MAX_WIDTH)
    }

    /// The width it is drawn at on a map of `map` size: as chosen, but inside the map.
    pub fn drawn_width(&self, map: (f32, f32)) -> f32 {
        self.width.max(MIN_WIDTH).min(Self::fit(map))
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn drag_start(&mut self) {
        self.drag = Some(Drag {
            anchor: None,
            from: self.offset,
            resize: None,
        });
    }

    pub fn resize_start(&mut self) {
        if let Some(d) = self.drawn.get() {
            self.width = self.width.min(d.width);
        }
        self.drag = Some(Drag {
            anchor: None,
            from: self.offset,
            resize: Some(self.width),
        });
    }

    /// One step larger (`grow`) or smaller, from the width it is drawn at.
    pub fn zoom(&mut self, grow: bool) {
        if let Some(d) = self.drawn.get() {
            self.width = self.width.min(d.width);
        }
        let w = if grow {
            self.width * STEP
        } else {
            self.width / STEP
        };
        self.width = w.clamp(MIN_WIDTH, MAX_WIDTH);
    }

    /// `cursor` in window coordinates.
    pub fn drag_to(&mut self, cursor: (f32, f32)) {
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        match (d.anchor, d.resize) {
            (None, _) => d.anchor = Some(cursor),
            // Moving the corner left or up makes it larger, whichever way moved more.
            (Some(a), Some(w)) => {
                let (dx, dy) = (a.0 - cursor.0, (a.1 - cursor.1) * 16.0 / 9.0);
                let grow = if dx.abs() >= dy.abs() { dx } else { dy };
                self.width = (w + grow).clamp(MIN_WIDTH, MAX_WIDTH);
            }
            (Some(a), None) => {
                self.offset = (d.from.0 + cursor.0 - a.0, d.from.1 + cursor.1 - a.1);
            }
        }
    }

    /// The drag ends where it is drawn, so the next one moves it at once.
    pub fn drag_end(&mut self) {
        self.drag = None;
        if let Some(d) = self.drawn.get() {
            self.offset = (
                self.offset.0.clamp(d.x.0, d.x.1),
                self.offset.1.clamp(d.y.0, d.y.1),
            );
        }
    }

    /// The window on a map of `map` size, or the compact bar when the window does not fit, or
    /// nothing when neither does.
    pub fn frame(&self, map: (f32, f32), edges: Edges) -> Option<Frame> {
        let width = self.drawn_width(map);
        let full = (width >= MIN_WIDTH).then_some((width, (width - 20.0) * 9.0 / 16.0 + CHROME));
        let compact = (map.0 - 2.0 * edges.margin).min(COMPACT_WIDTH);
        let compact = (compact >= COMPACT_MIN_WIDTH).then_some((compact, COMPACT_HEIGHT));
        [full.map(|s| (false, s)), compact.map(|s| (true, s))]
            .into_iter()
            .flatten()
            .find_map(|(compact, size)| {
                let (x, y) = self.place(map, size, edges);
                let inside = x >= 0.0 && y >= 0.0 && x + size.0 <= map.0 && y + size.1 <= map.1;
                inside.then_some(Frame {
                    compact,
                    width: size.0,
                    height: size.1,
                    x,
                    y,
                })
            })
    }

    /// Its `(left, top)` for `size`: bottom right moved by the drag, inside `edges` where it
    /// fits; over the map's buttons, then without the margin, where it does not.
    pub fn place(&self, map: (f32, f32), size: (f32, f32), edges: Edges) -> (f32, f32) {
        let range = |lo: f32, hi: f32, plain_hi: f32| {
            let hi = if hi >= lo { hi } else { plain_hi };
            if hi >= lo {
                (lo, hi)
            } else {
                (hi.max(0.0), hi.max(0.0))
            }
        };
        let x = range(
            edges.margin,
            map.0 - size.0 - edges.right,
            map.0 - size.0 - edges.margin,
        );
        let y = range(
            edges.top,
            map.1 - size.1 - edges.margin,
            map.1 - size.1 - edges.margin,
        );
        let base_x = x.1;
        let base_y = map.1 - size.1 - edges.bottom;
        self.drawn.set(Some(Drawn {
            width: size.0,
            x: (x.0 - base_x, 0.0),
            y: (y.0 - base_y, y.1 - base_y),
        }));
        (
            (base_x + self.offset.0).clamp(x.0, x.1),
            (base_y + self.offset.1).clamp(y.0, y.1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::space::ActiveBroadcast;

    fn channel() -> AgoraChannel {
        AgoraChannel {
            app_id: "app".into(),
            channel: "ch".into(),
            token: "tok".into(),
        }
    }

    fn broadcast(id: &str, kind: BroadcastKind, range: &str, media: bool) -> ActiveBroadcast {
        ActiveBroadcast {
            id: id.into(),
            kind,
            host_id: "c-amy".into(),
            presenter_ids: vec!["c-amy".into()],
            range: Some(range.into()),
            media: media.then(channel),
        }
    }

    fn on_floor(floor: &str) -> SpaceState {
        let mut s = SpaceState {
            connected: true,
            self_key: Some("c-me".into()),
            ..SpaceState::default()
        };
        s.map.self_id = Some("c-me".into());
        s.map.avatars.insert(
            "c-me".into(),
            kumo_core::space::floor::Avatar {
                id: "c-me".into(),
                floor_id: Some(floor.into()),
                ..Default::default()
            },
        );
        s
    }

    #[test]
    fn one_viewer_per_type_while_on_a_floor_with_watching_on() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![
            broadcast("b1", BroadcastKind::Camera, "space", true),
            broadcast("b2", BroadcastKind::Camera, "space", true),
            broadcast("b3", BroadcastKind::Screen, "room", true),
        ];
        let w = wanted(&s, true);
        assert_eq!(
            w.iter().map(|w| w.key.as_str()).collect::<Vec<_>>(),
            ["b1", "b3@f1"]
        );
        assert_eq!(w[0].uid, "c-me");
        assert_eq!(w[0].channel, channel());
        assert!(wanted(&s, false).is_empty());
        // No Floor, no connection, no Agora channel: nothing.
        let mut off = s.clone();
        off.map.avatars.clear();
        assert!(wanted(&off, true).is_empty());
        let mut down = s.clone();
        down.connected = false;
        assert!(wanted(&down, true).is_empty());
        let mut bare = on_floor("f1");
        bare.broadcasts = vec![broadcast("b1", BroadcastKind::Camera, "space", false)];
        assert!(wanted(&bare, true).is_empty());
        // A Floor-wide Broadcast is a new viewer on another Floor; a space-wide one is not.
        let mut moved = on_floor("f2");
        moved.broadcasts = s.broadcasts.clone();
        let keys: Vec<String> = wanted(&moved, true).into_iter().map(|w| w.key).collect();
        assert_eq!(keys, ["b1", "b3@f2"]);
    }

    fn track(user: &str, video: bool, muted: bool) -> TrackView {
        TrackView {
            user: user.into(),
            video,
            peer_id: format!("agora:camera:{user}"),
            muted,
        }
    }

    #[test]
    fn the_window_follows_its_viewers() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![broadcast("b1", BroadcastKind::Camera, "space", true)];
        let mut o = Overlay::default();
        assert!(!o.visible() && o.shown().is_none());
        o.sync(&wanted(&s, true));
        assert!(o.visible());
        let shown = o.shown().unwrap();
        assert_eq!(shown.status, Status::Connecting);
        assert_eq!(shown.presenter, "c-amy");
        assert_eq!(shown.video_peer, None);
        assert_eq!(title(shown.kind), "Broadcasting now");

        o.on_event("b1", generation(&o, "b1"), ViewerEvent::Connected);
        o.on_event(
            "b1",
            generation(&o, "b1"),
            ViewerEvent::Tracks(vec![
                track("c-bob", true, true),
                track("c-cid", true, false),
                track("c-cid", false, false),
            ]),
        );
        let shown = o.shown().unwrap();
        assert_eq!(shown.status, Status::Live);
        // The first unmuted picture.
        assert_eq!(shown.presenter, "c-cid");
        assert_eq!(shown.video_peer.as_deref(), Some("agora:camera:c-cid"));

        o.on_event("b1", generation(&o, "b1"), ViewerEvent::Reconnecting);
        assert_eq!(o.shown().unwrap().video_peer, None);
        // `Connecting` during a reconnect still says reconnecting.
        o.on_event("b1", generation(&o, "b1"), ViewerEvent::Connecting);
        assert_eq!(o.shown().unwrap().status, Status::Reconnecting);
        o.on_event("other", 1, ViewerEvent::Connected);

        // A presentation takes the window once it is under way.
        s.broadcasts
            .push(broadcast("b9", BroadcastKind::Screen, "space", true));
        o.sync(&wanted(&s, true));
        assert_eq!(o.shown().unwrap().kind, BroadcastKind::Camera);
        o.on_event("b9", generation(&o, "b9"), ViewerEvent::Connected);
        assert_eq!(o.shown().unwrap().kind, BroadcastKind::Screen);
        assert_eq!(title(BroadcastKind::Screen), "Presenting now");

        // Ended Broadcasts go.
        o.sync(&[]);
        assert!(!o.visible());
    }

    #[test]
    fn mute_and_sound() {
        let mut o = Overlay::default();
        assert!(!o.audio_muted(false));
        assert!(o.audio_muted(true));
        o.muted = true;
        assert!(o.audio_muted(false));
    }

    #[test]
    fn presenters_are_silenced_in_the_call_only_while_their_broadcast_plays() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![
            broadcast("b1", BroadcastKind::Camera, "space", true),
            broadcast("b2", BroadcastKind::Screen, "space", true),
        ];
        let mut o = Overlay::default();
        o.sync(&wanted(&s, true));
        let audio = |user: &str| TrackView {
            video: false,
            ..track(user, false, false)
        };
        // Connecting, or not playable: they are heard in the call.
        o.on_event(
            "b1",
            generation(&o, "b1"),
            ViewerEvent::Tracks(vec![audio("c-amy")]),
        );
        assert!(o.voiced_presenters().is_empty());
        o.on_event("b1", generation(&o, "b1"), ViewerEvent::Connected);
        o.on_event("b2", generation(&o, "b2"), ViewerEvent::Connected);
        o.on_event(
            "b2",
            generation(&o, "b2"),
            ViewerEvent::Tracks(vec![audio("c-zoe"), track("c-zoe", true, false)]),
        );
        assert_eq!(o.voiced_presenters(), ["c-amy"], "camera Broadcasts only");
        o.on_event(
            "b1",
            generation(&o, "b1"),
            ViewerEvent::Tracks(vec![track("c-amy", true, false)]),
        );
        assert!(o.voiced_presenters().is_empty(), "no audio track for them");
        o.on_event(
            "b1",
            generation(&o, "b1"),
            ViewerEvent::Tracks(vec![audio("c-amy")]),
        );
        o.on_event(
            "b1",
            generation(&o, "b1"),
            ViewerEvent::Ended("gave up".into()),
        );
        assert!(o.voiced_presenters().is_empty());
    }

    fn generation(o: &Overlay, key: &str) -> u64 {
        o.viewers.iter().find(|v| v.key == key).unwrap().generation
    }

    #[test]
    fn an_old_clients_late_news_does_not_reach_the_new_one() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![broadcast("b1", BroadcastKind::Camera, "space", true)];
        let mut o = Overlay::default();
        assert!(o.sync(&wanted(&s, true)));
        assert!(!o.sync(&wanted(&s, true)), "nothing changed");
        let first = generation(&o, "b1");
        o.on_event("b1", first, ViewerEvent::Connected);
        o.on_event("b1", first + 7, ViewerEvent::Ended("not ours".into()));
        assert_eq!(o.shown().unwrap().status, Status::Live);
        o.on_event("b1", first, ViewerEvent::Ended("gave up".into()));
        assert_eq!(o.shown().unwrap().status, Status::Ended("gave up".into()));
        // Try again: a new client, connecting, and the next sync does its work.
        o.retry("b1");
        let second = generation(&o, "b1");
        assert!(second > first);
        assert_eq!(o.shown().unwrap().status, Status::Connecting);
        assert_eq!(
            o.update(&s, true, Instant::now()).unwrap()[0].generation,
            second
        );
        o.on_event("b1", first, ViewerEvent::Connected);
        assert_eq!(
            o.shown().unwrap().status,
            Status::Connecting,
            "the old client"
        );
        o.on_event("b1", second, ViewerEvent::Connected);
        assert_eq!(o.shown().unwrap().status, Status::Live);

        // Off and on again: the old client's news that arrives before the new client's first
        // is not taken.
        o.sync(&[]);
        o.sync(&wanted(&s, true));
        let third = generation(&o, "b1");
        assert!(third > second);
        o.on_event("b1", second, ViewerEvent::Connected);
        o.on_event(
            "b1",
            second,
            ViewerEvent::Tracks(vec![track("c-amy", true, false)]),
        );
        assert_eq!(o.shown().unwrap().status, Status::Connecting);
        assert_eq!(o.shown().unwrap().video_peer, None);
        o.on_event("b1", third, ViewerEvent::Connected);
        assert_eq!(o.shown().unwrap().status, Status::Live);
    }

    #[test]
    fn engine_peers_differ_between_a_viewer_and_its_replacement() {
        use std::collections::HashMap;
        // The engine's tracks by (peer, tag), as `WebRtcEngine` keeps them.
        let mut engine: HashMap<(String, &str), &str> = HashMap::new();
        let old = format!("{}c-amy", peer_prefix(BroadcastKind::Camera, 1));
        let new = format!("{}c-amy", peer_prefix(BroadcastKind::Camera, 2));
        engine.insert((old.clone(), "cam-audio"), "old track");
        // The replacement subscribes before the old client's teardown runs.
        engine.insert((new.clone(), "cam-audio"), "new track");
        engine.remove(&(old, "cam-audio"));
        assert_eq!(engine.get(&(new.clone(), "cam-audio")), Some(&"new track"));
        assert!(new.starts_with(PEER_PREFIX));
        assert_eq!(peer_prefix(BroadcastKind::Screen, 3), "agora:screen:3:");
    }

    #[test]
    fn viewers_outlast_a_short_office_reconnect() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![broadcast("b1", BroadcastKind::Camera, "space", true)];
        let mut hold = Hold::default();
        let t0 = Instant::now();
        let keys = |w: Vec<Wanted>| w.into_iter().map(|w| w.key).collect::<Vec<_>>();
        assert_eq!(keys(hold.next(&s, true, t0)), ["b1"]);
        // The office goes away, then comes back empty before resending its state.
        let mut down = s.clone();
        down.connected = false;
        assert_eq!(
            keys(hold.next(&down, true, t0 + Duration::from_secs(5))),
            ["b1"]
        );
        let fresh = on_floor("f1");
        let mut empty = fresh.clone();
        empty.map.avatars.clear();
        let back = t0 + Duration::from_secs(8);
        assert_eq!(keys(hold.next(&empty, true, back)), ["b1"]);
        assert_eq!(
            keys(hold.next(&s, true, back + Duration::from_secs(1))),
            ["b1"]
        );
        // Settled: an ended Broadcast goes.
        assert!(
            hold.next(&fresh, true, back + GRACE + Duration::from_secs(1))
                .is_empty()
        );
        // Away too long, or the setting turned off: nothing.
        hold.next(&s, true, back + GRACE * 2);
        assert_eq!(keys(hold.next(&down, true, back + GRACE * 3)), ["b1"]);
        assert!(hold.next(&down, true, back + GRACE * 5).is_empty());
        assert_eq!(keys(hold.next(&s, true, back + GRACE * 6)), ["b1"]);
        assert!(hold.next(&s, false, back + GRACE * 6).is_empty());
    }

    #[test]
    fn the_holds_deadlines_wake_it_once_each() {
        let mut s = on_floor("f1");
        s.broadcasts = vec![broadcast("b1", BroadcastKind::Camera, "space", true)];
        let mut o = Overlay::default();
        let t0 = Instant::now();
        o.update(&s, true, t0);
        assert_eq!(o.wake_at(), None, "nothing to wait for");
        let mut down = s.clone();
        down.connected = false;
        o.update(&down, true, t0);
        assert_eq!(o.wake_at(), Some(t0 + GRACE));
        assert_eq!(o.wake_at(), None, "asked for once");
        // Woken at the deadline with no news: the viewers go.
        o.update(&down, true, t0 + GRACE);
        assert!(!o.visible());
        // Back, and the office never resends the Broadcast: settled at the next deadline.
        let back = t0 + GRACE * 2;
        o.update(&s, true, back);
        let mut ended = s.clone();
        ended.broadcasts.clear();
        o.update(&down, true, back + Duration::from_secs(1));
        o.update(&ended, true, back + Duration::from_secs(2));
        let at = o.wake_at().unwrap();
        assert_eq!(at, back + Duration::from_secs(2) + GRACE);
        assert!(o.visible(), "held while settling");
        o.update(&ended, true, at);
        assert!(!o.visible());
        assert_eq!(o.wake_at(), None);
    }

    #[test]
    fn it_is_resized_by_its_corner_or_its_buttons() {
        let mut o = Overlay::default();
        assert_eq!(o.width, WIDTH);
        o.resize_start();
        o.drag_to((500.0, 500.0));
        o.drag_to((400.0, 490.0));
        assert_eq!(o.width, WIDTH + 100.0, "left and up: larger");
        o.drag_to((550.0, 500.0));
        assert_eq!(o.width, WIDTH - 50.0, "right: smaller");
        o.drag_to((900.0, 900.0));
        assert_eq!(o.width, MIN_WIDTH);
        o.drag_end();
        assert_eq!(o.offset, (0.0, 0.0), "resizing does not move it");
        o.width = WIDTH;
        o.zoom(true);
        assert_eq!(o.width, WIDTH * 1.25);
        o.zoom(false);
        assert_eq!(o.width, WIDTH);
        for _ in 0..20 {
            o.zoom(true);
        }
        assert_eq!(o.width, MAX_WIDTH);
        // On a map too small for the width chosen, − and resizing start from what is drawn.
        o.width = MAX_WIDTH;
        let w = o.drawn_width((700.0, 900.0));
        assert_eq!(w, 668.0);
        o.place((700.0, 900.0), (w, 400.0), EDGES);
        o.zoom(false);
        assert_eq!(o.width, 668.0 / 1.25);
    }

    const EDGES: Edges = Edges {
        margin: 16.0,
        top: 56.0,
        bottom: 90.0,
        right: 58.0,
    };

    fn inside(f: Frame, map: (f32, f32)) -> bool {
        f.x >= 0.0 && f.y >= 0.0 && f.x + f.width <= map.0 && f.y + f.height <= map.1
    }

    #[test]
    fn on_a_small_map_it_is_a_bar_inside_the_map_or_nothing() {
        let mut o = Overlay::default();
        let full = o.frame((1000.0, 800.0), EDGES).unwrap();
        assert!(!full.compact && full.width == WIDTH && inside(full, (1000.0, 800.0)));
        // The smallest window (220×160) and maps smaller than it, wherever it was dragged.
        for map in [
            (220.0, 160.0),
            (300.0, 200.0),
            (220.0, 100.0),
            (152.0, 40.0),
        ] {
            for offset in [(0.0, 0.0), (-5000.0, -5000.0), (5000.0, 5000.0)] {
                o.offset = offset;
                let f = o.frame(map, EDGES).unwrap();
                assert!(f.compact, "{map:?}");
                assert!(inside(f, map), "{map:?} {offset:?}: {f:?}");
            }
        }
        o.offset = (0.0, 0.0);
        assert_eq!(
            o.frame((220.0, 160.0), EDGES).unwrap(),
            Frame {
                compact: true,
                width: 188.0,
                height: COMPACT_HEIGHT,
                x: 16.0,
                y: 56.0
            }
        );
        // Too small even for the bar.
        assert_eq!(o.frame((140.0, 300.0), EDGES), None);
        assert_eq!(o.frame((400.0, 30.0), EDGES), None);
        // Tall enough but narrow: the window at its smallest, still inside.
        let f = o.frame((272.0, 900.0), EDGES).unwrap();
        assert!(
            !f.compact && f.width == MIN_WIDTH && inside(f, (272.0, 900.0)),
            "{f:?}"
        );
    }

    #[test]
    fn dragging_moves_it_and_it_stays_inside_the_map() {
        let mut o = Overlay::default();
        let edges = EDGES;
        // Before any drag: bottom right, above the dock and left of the map's buttons.
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), edges),
            (622.0, 450.0)
        );
        o.drag_to((5.0, 5.0));
        assert_eq!(o.offset, (0.0, 0.0));
        o.drag_start();
        assert!(o.dragging());
        o.drag_to((500.0, 100.0));
        o.drag_to((400.0, 150.0));
        assert_eq!(o.offset, (-100.0, 50.0));
        o.drag_end();
        o.drag_start();
        o.drag_to((0.0, 0.0));
        o.drag_to((-10.0, 10.0));
        assert_eq!(o.offset, (-110.0, 60.0));
        o.drag_end();
        assert!(!o.dragging());
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), edges),
            (512.0, 510.0)
        );
        // Dragged far away: kept inside, and off the map's buttons.
        o.offset = (-5000.0, 5000.0);
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), edges),
            (16.0, 524.0)
        );
        o.offset = (5000.0, -5000.0);
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), edges),
            (622.0, 56.0)
        );
        // Released there: kept where it is drawn, so the next drag moves it at once.
        o.drag_start();
        o.drag_end();
        assert_eq!(o.offset, (0.0, -394.0));
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), edges),
            (622.0, 56.0)
        );
    }
}
