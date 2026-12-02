//! Broadcasts, watched as the official app does: while a Broadcast is on and you are on a
//! Floor, its Agora channel is joined as audience (`kumo-agora`, in `calls.rs`) and a
//! draggable window over the map shows the presenter, "Broadcasting now" (camera) or
//! "Presenting now" (screen), with a volume slider from 0 to 100.
//!
//! The rules, from the web client (`SpacePage`'s `jk`/`Nk`, `WebSocketProvider`'s `f_`):
//! - one viewer per Broadcast type, for the first Broadcast of that type, joined with your
//!   census id as the (string) uid, while you are on a Floor (`roomConfig`); left when the
//!   Broadcast ends or you leave the Floor. Kumo also rejoins on a Floor change for Broadcasts
//!   whose `range` is the Floor (`room`), and waits for the "Join calls" setting, as calls do.
//! - every presenter's audio plays at `soundEnabled ? volume : 0`: nothing while your sound is
//!   off. (libwebrtc's binding has no per-track volume, so above 0 it plays at full volume.)
//!
//! This module is the state, without iced, so it is tested without a window.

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

/// The engine peer id prefix of a viewer's tracks.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub fn peer_prefix(kind: BroadcastKind) -> &'static str {
    match kind {
        BroadcastKind::Camera => "agora:camera:",
        BroadcastKind::Screen => "agora:screen:",
    }
}

/// The prefix every Broadcast track shares (to mute them all).
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub const PEER_PREFIX: &str = "agora:";

/// Which Broadcasts to watch now. `allowed`: calls are built in and turned on.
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

/// What a viewer reports (kumo-agora's events, which the browser build does not have).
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
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub kind: BroadcastKind,
    /// The presenter shown (their census id).
    pub presenter: String,
    /// Their video's engine peer id, when a picture comes.
    pub video_peer: Option<String>,
    pub status: Status,
}

/// The window: the viewers, its volume and where it was dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    pub viewers: Vec<Viewer>,
    /// 0–100, as the official slider (default 100).
    pub volume: u8,
    /// How far it was dragged from its place (bottom right of the map), in pixels.
    pub offset: (f32, f32),
    /// Its width; the picture keeps 16:9 under it.
    pub width: f32,
    drag: Option<Drag>,
}

/// The window's width: the default, and the smallest and largest it can be made.
pub const WIDTH: f32 = 340.0;
pub const MIN_WIDTH: f32 = 240.0;
pub const MAX_WIDTH: f32 = 1280.0;
/// One click on the window's − or +.
const STEP: f32 = 1.25;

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
            volume: 100,
            offset: (0.0, 0.0),
            width: WIDTH,
            drag: None,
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
    /// Keeps a viewer per wanted Broadcast: new ones start connecting, the others go.
    pub fn sync(&mut self, wanted: &[Wanted]) {
        self.viewers
            .retain(|v| wanted.iter().any(|w| w.key == v.key));
        for w in wanted {
            if !self.viewers.iter().any(|v| v.key == w.key) {
                self.viewers.push(Viewer {
                    key: w.key.clone(),
                    kind: w.kind,
                    host_id: w.host_id.clone(),
                    status: Status::Connecting,
                    tracks: Vec::new(),
                });
            }
        }
        if self.viewers.is_empty() {
            self.drag = None;
        }
    }

    pub fn on_event(&mut self, key: &str, event: ViewerEvent) {
        let Some(v) = self.viewers.iter_mut().find(|v| v.key == key) else {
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
            kind: v.kind,
            presenter: video.map_or_else(|| v.host_id.clone(), |t| t.user.clone()),
            video_peer: video.map(|t| t.peer_id.clone()),
            status: v.status.clone(),
        })
    }

    /// Whether the Broadcasts' audio is off: your sound is off, or the volume is 0.
    pub fn audio_muted(&self, deafened: bool) -> bool {
        deafened || self.volume == 0
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(100);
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

    /// Starts resizing by the top left corner.
    pub fn resize_start(&mut self) {
        self.drag = Some(Drag {
            anchor: None,
            from: self.offset,
            resize: Some(self.width),
        });
    }

    /// One step larger (`grow`) or smaller.
    pub fn zoom(&mut self, grow: bool) {
        let w = if grow {
            self.width * STEP
        } else {
            self.width / STEP
        };
        self.width = w.clamp(MIN_WIDTH, MAX_WIDTH);
    }

    /// The cursor moved (window coordinates) while dragging.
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

    pub fn drag_end(&mut self) {
        self.drag = None;
    }

    /// The window's place in a map of `map` size, for a window of `size`: bottom right, above
    /// the dock (`bottom` clear of the map's bottom), as the Kumospace app shows it, plus where it
    /// was dragged; kept inside the map with `margin` around, below `top` and left of `right`
    /// (the map's buttons). `(left, top)`.
    pub fn place(
        &self,
        map: (f32, f32),
        size: (f32, f32),
        margin: f32,
        (top, bottom, right): (f32, f32, f32),
    ) -> (f32, f32) {
        let max_x = (map.0 - size.0 - right).max(margin);
        let max_y = (map.1 - size.1 - margin).max(top);
        let x = (max_x + self.offset.0).clamp(margin, max_x);
        let y = (map.1 - size.1 - bottom + self.offset.1).clamp(top, max_y);
        (x, y)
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
    fn one_viewer_per_type_while_on_a_floor_with_calls_on() {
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

        o.on_event("b1", ViewerEvent::Connected);
        o.on_event(
            "b1",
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

        o.on_event("b1", ViewerEvent::Reconnecting);
        assert_eq!(o.shown().unwrap().video_peer, None);
        // `Connecting` during a reconnect still says reconnecting.
        o.on_event("b1", ViewerEvent::Connecting);
        assert_eq!(o.shown().unwrap().status, Status::Reconnecting);
        o.on_event("other", ViewerEvent::Connected);

        // A presentation takes the window once it is under way.
        s.broadcasts
            .push(broadcast("b9", BroadcastKind::Screen, "space", true));
        o.sync(&wanted(&s, true));
        assert_eq!(o.shown().unwrap().kind, BroadcastKind::Camera);
        o.on_event("b9", ViewerEvent::Connected);
        assert_eq!(o.shown().unwrap().kind, BroadcastKind::Screen);
        assert_eq!(title(BroadcastKind::Screen), "Presenting now");

        // Ended Broadcasts go.
        o.sync(&[]);
        assert!(!o.visible());
    }

    #[test]
    fn volume_and_sound() {
        let mut o = Overlay::default();
        assert_eq!(o.volume, 100);
        assert!(!o.audio_muted(false));
        assert!(o.audio_muted(true));
        o.set_volume(250);
        assert_eq!(o.volume, 100);
        o.set_volume(0);
        assert!(o.audio_muted(false));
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
    }

    #[test]
    fn dragging_moves_it_and_it_stays_inside_the_map() {
        let mut o = Overlay::default();
        let edges = (56.0, 90.0, 58.0);
        // Before any drag: bottom right, above the dock and left of the map's buttons.
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), 16.0, edges),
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
            o.place((1000.0, 800.0), (320.0, 260.0), 16.0, edges),
            (512.0, 510.0)
        );
        // Dragged far away: kept inside, and off the map's buttons.
        o.offset = (-5000.0, 5000.0);
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), 16.0, edges),
            (16.0, 524.0)
        );
        o.offset = (5000.0, -5000.0);
        assert_eq!(
            o.place((1000.0, 800.0), (320.0, 260.0), 16.0, edges),
            (622.0, 56.0)
        );
    }
}
