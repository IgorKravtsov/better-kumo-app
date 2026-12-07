//! Pointers on a presentation (the web client's "pointer sharing"): everyone watching
//! someone's screen share may show their pointer on it, draw on it, and stamp emoji on it.
//! Read from the web client's `PresentationPointerOverlay` and `WebSocketProvider` bundles
//! (2026-12-01; `docs/kumospace-api.md` "Pointers and stamps").
//!
//! - Watching a presentation sends `joinScreenshare {presenterId}`, closing it
//!   `leaveScreenshare`; turning your pointer on sends `joinScreenshare` again.
//! - Your pointer: `cursorPosition {presenterId, x, y, emoji?, drawingColor?, isDrawing?}`,
//!   `x`/`y` as fractions of the presentation, at most every 100 ms (20 ms while drawing);
//!   `{presenterId}` alone when it leaves the presentation.
//! - A click with an emoji pointer: `stampEmoji {presenterId, emoji, x, y, timestamp}`, the
//!   emoji as `emoji-picker-react`'s "unified" code (`1f44d`, `2764-fe0f`) and the point 10 px
//!   up and left of the click. With a colour pointer a press draws until release.
//! - The server sends `cursorPositionV2 [{presenterId, userId, cursorPositions: [..]}]` and
//!   `stampEmoji {presenterId, userId, emoji, x, y, timestamp}`. A stamp lives 2 s; others'
//!   stamps show from 300 ms to 1.3 s, your own from 0. Drawings fade 4 s after the last stroke.

use std::collections::HashMap;
use std::time::Duration;

use web_time::Instant;

use serde::{Deserialize, Serialize};

use crate::ws::{ClientOp, Presenter};

/// The web client's default pointer colour.
pub const DEFAULT_COLOR: &str = "#AFAFAF";
/// How often the pointer is sent: every 100 ms, every 20 ms while drawing.
pub const SEND_EVERY: Duration = Duration::from_millis(100);
pub const SEND_EVERY_DRAWING: Duration = Duration::from_millis(20);
/// A stamp's life, and when someone else's shows.
pub const STAMP_LIFE: Duration = Duration::from_millis(2000);
const STAMP_SHOW: Duration = Duration::from_millis(300);
const STAMP_HIDE: Duration = Duration::from_millis(1300);
/// A drawing disappears this long after its last stroke.
pub const DRAWING_LIFE: Duration = Duration::from_millis(4000);
/// The web client stamps 10 px up and left of the click (a 40 px emoji's corner).
pub const STAMP_OFFSET_PX: f64 = 10.0;

/// `cursorPosition`'s data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorData {
    pub presenter_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<Frac>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<Frac>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_drawing: Option<bool>,
}

/// A fraction of the presentation's width or height, `0..=1` (kept as an `f64` with `Eq`
/// for the op enum; non-finite values never get here).
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Frac(pub f64);

impl Eq for Frac {}

/// `stampEmoji`'s data as the client sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StampData {
    pub presenter_id: String,
    pub emoji: String,
    pub x: Frac,
    pub y: Frac,
    /// Milliseconds since the epoch.
    pub timestamp: u64,
}

/// One pointer sample from `cursorPositionV2`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorPosition {
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub emoji: Option<String>,
    #[serde(default)]
    pub drawing_color: Option<String>,
    #[serde(default)]
    pub is_drawing: Option<bool>,
}

/// One entry of `cursorPositionV2`: someone's latest samples on one presentation.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorUpdate {
    pub presenter_id: String,
    pub user_id: String,
    #[serde(default)]
    pub cursor_positions: Vec<CursorPosition>,
}

/// A stamp from the server.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub presenter_id: String,
    #[serde(default)]
    pub user_id: String,
    pub emoji: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub timestamp: Option<f64>,
}

/// What your pointer looks like: a coloured arrow (that draws) or an emoji (that stamps).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerStyle {
    Color(String),
    /// The emoji itself (not its unified code).
    Emoji(String),
}

impl Default for PointerStyle {
    fn default() -> Self {
        Self::Color(DEFAULT_COLOR.into())
    }
}

/// `emoji-picker-react`'s "unified" code of an emoji: its code points in lower-case hex,
/// joined by `-`.
pub fn unified(emoji: &str) -> String {
    emoji
        .chars()
        .map(|c| format!("{:x}", c as u32))
        .collect::<Vec<_>>()
        .join("-")
}

/// The emoji of a unified code; `None` when it is not one.
pub fn from_unified(code: &str) -> Option<String> {
    let s: Option<String> = code
        .split('-')
        .map(|h| u32::from_str_radix(h, 16).ok().and_then(char::from_u32))
        .collect();
    s.filter(|s| !s.is_empty())
}

/// Someone else's pointer, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Pointer {
    pub user_id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub emoji: Option<String>,
    pub color: Option<String>,
}

/// A stroke: the points one person drew in one colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub color: String,
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Default, Clone)]
struct Drawing {
    strokes: Vec<Stroke>,
    drawing: bool,
    last: Option<Instant>,
}

/// The pointers, drawings and stamps on presentations, as the server reports them.
#[derive(Debug, Default, Clone)]
pub struct Pointers {
    /// You, once you drew: your strokes are drawn as you make them, and the server's echo of
    /// them (if it sends one) is not added twice.
    me: Option<String>,
    cursors: HashMap<String, HashMap<String, CursorPosition>>,
    drawings: HashMap<(String, String), Drawing>,
    stamps: Vec<(Stamp, Instant)>,
}

impl Pointers {
    /// Applies `cursorPositionV2`.
    pub fn apply(&mut self, updates: Vec<CursorUpdate>, now: Instant) {
        for u in updates {
            // Your own strokes are drawn as you make them (`draw_mine`).
            if self.me.as_deref() == Some(u.user_id.as_str()) {
                if let Some(last) = u.cursor_positions.last().cloned() {
                    self.cursors
                        .entry(u.presenter_id)
                        .or_default()
                        .insert(u.user_id, last);
                }
                continue;
            }
            self.add(u, now);
        }
    }

    /// Your own pointer on `presenter_id`'s presentation, drawing or not: drawn at once, as the
    /// server does not send you your own strokes.
    pub fn draw_mine(&mut self, presenter_id: &str, me: &str, data: &CursorData, now: Instant) {
        self.me = Some(me.to_string());
        self.add(
            CursorUpdate {
                presenter_id: presenter_id.to_string(),
                user_id: me.to_string(),
                cursor_positions: vec![CursorPosition {
                    user_id: Some(me.to_string()),
                    user_name: None,
                    x: data.x.map(|f| f.0),
                    y: data.y.map(|f| f.0),
                    emoji: data.emoji.clone(),
                    drawing_color: data.drawing_color.clone(),
                    is_drawing: data.is_drawing,
                }],
            },
            now,
        );
    }

    fn add(&mut self, u: CursorUpdate, now: Instant) {
        {
            let drawing = self
                .drawings
                .entry((u.presenter_id.clone(), u.user_id.clone()))
                .or_default();
            for p in &u.cursor_positions {
                match (p.x, p.y, p.is_drawing, &p.drawing_color) {
                    (Some(x), Some(y), Some(true), Some(color)) if x > 0.0 && y > 0.0 => {
                        let continues = drawing.drawing
                            && drawing.strokes.last().is_some_and(|s| &s.color == color);
                        if !continues {
                            drawing.strokes.push(Stroke {
                                color: color.clone(),
                                points: Vec::new(),
                            });
                        }
                        if let Some(s) = drawing.strokes.last_mut() {
                            s.points.push((x, y));
                        }
                        drawing.drawing = true;
                        drawing.last = Some(now);
                    }
                    _ => drawing.drawing = false,
                }
            }
            let Some(last) = u.cursor_positions.last().cloned() else {
                return;
            };
            self.cursors
                .entry(u.presenter_id)
                .or_default()
                .insert(u.user_id, last);
        }
    }

    pub fn stamp(&mut self, stamp: Stamp, now: Instant) {
        self.stamps.push((stamp, now));
    }

    /// Forgets a presentation (it ended, or you closed it).
    pub fn clear(&mut self, presenter_id: &str) {
        self.cursors.remove(presenter_id);
        self.drawings.retain(|(p, _), _| p != presenter_id);
        self.stamps.retain(|(s, _)| s.presenter_id != presenter_id);
    }

    /// Drops stamps and drawings that are gone; true while something is still animating.
    pub fn prune(&mut self, now: Instant) -> bool {
        self.stamps
            .retain(|(_, at)| now.saturating_duration_since(*at) < STAMP_LIFE);
        for d in self.drawings.values_mut() {
            if !d.drawing
                && d.last
                    .is_some_and(|t| now.saturating_duration_since(t) >= DRAWING_LIFE)
            {
                d.strokes.clear();
                d.last = None;
            }
        }
        self.drawings.retain(|_, d| !d.strokes.is_empty());
        !self.stamps.is_empty() || !self.drawings.is_empty()
    }

    /// Stamps or drawings are showing (they fade, so a timer should run).
    pub fn busy(&self) -> bool {
        !self.stamps.is_empty() || !self.drawings.is_empty()
    }

    /// Others' pointers on `presenter_id`'s presentation (not yours, not the presenter's, and
    /// only ones on it), as the web client draws them.
    pub fn pointers(&self, presenter_id: &str, me: Option<&str>) -> Vec<Pointer> {
        let mut out: Vec<Pointer> = self
            .cursors
            .get(presenter_id)
            .into_iter()
            .flatten()
            .filter(|(user, _)| user.as_str() != presenter_id && Some(user.as_str()) != me)
            .filter_map(|(user, p)| {
                let (x, y) = (p.x?, p.y?);
                (x > 0.0 && y > 0.0).then(|| Pointer {
                    user_id: user.clone(),
                    name: p.user_name.clone().unwrap_or_default(),
                    x,
                    y,
                    emoji: p.emoji.as_deref().and_then(from_unified),
                    color: p.drawing_color.clone(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        out
    }

    /// The strokes drawn on a presentation, yours included (drawn locally, see `draw_mine`).
    pub fn strokes(&self, presenter_id: &str) -> Vec<&Stroke> {
        let mut keys: Vec<_> = self
            .drawings
            .keys()
            .filter(|(p, _)| p == presenter_id)
            .collect();
        keys.sort();
        keys.into_iter()
            .flat_map(|k| self.drawings[k].strokes.iter())
            .collect()
    }

    /// The stamps showing on a presentation now: `(emoji, x, y)`.
    pub fn stamps(
        &self,
        presenter_id: &str,
        me: Option<&str>,
        now: Instant,
    ) -> Vec<(String, f64, f64)> {
        self.stamps
            .iter()
            .filter(|(s, _)| s.presenter_id == presenter_id)
            .filter(|(s, at)| {
                let age = now.saturating_duration_since(*at);
                let from = if Some(s.user_id.as_str()) == me {
                    Duration::ZERO
                } else {
                    STAMP_SHOW
                };
                age >= from && age < STAMP_HIDE
            })
            .filter_map(|(s, _)| Some((from_unified(&s.emoji)?, s.x, s.y)))
            .collect()
    }
}

/// Sends your pointer no more often than the web client does: the latest position waits
/// until the interval has passed (lodash `throttle` with a trailing call).
#[derive(Debug, Default, Clone)]
pub struct CursorThrottle {
    last_sent: Option<Instant>,
    pending: Option<CursorData>,
}

impl CursorThrottle {
    /// A new position; `Some` when it may go now.
    pub fn push(&mut self, data: CursorData, now: Instant) -> Option<ClientOp> {
        let every = if data.is_drawing == Some(true) {
            SEND_EVERY_DRAWING
        } else {
            SEND_EVERY
        };
        if self
            .last_sent
            .is_some_and(|t| now.saturating_duration_since(t) < every)
        {
            self.pending = Some(data);
            return None;
        }
        self.pending = None;
        self.last_sent = Some(now);
        Some(ClientOp::CursorPosition(data))
    }

    /// The trailing position, once its interval has passed.
    pub fn tick(&mut self, now: Instant) -> Option<ClientOp> {
        let data = self.pending.take()?;
        match self.push(data.clone(), now) {
            Some(op) => Some(op),
            None => {
                self.pending = Some(data);
                None
            }
        }
    }

    /// Sends what is waiting at once (the web client flushes before a stamp or leaving).
    pub fn flush(&mut self, now: Instant) -> Option<ClientOp> {
        let data = self.pending.take()?;
        self.last_sent = Some(now);
        Some(ClientOp::CursorPosition(data))
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
}

/// Your pointer at `(x, y)` (fractions) on `presenter_id`'s presentation.
pub fn cursor(
    presenter_id: &str,
    x: f64,
    y: f64,
    style: &PointerStyle,
    drawing: bool,
) -> CursorData {
    let (emoji, color) = match style {
        PointerStyle::Emoji(e) if !drawing => (Some(unified(e)), None),
        PointerStyle::Emoji(_) => (None, None),
        PointerStyle::Color(c) => (None, Some(c.clone())),
    };
    CursorData {
        presenter_id: presenter_id.into(),
        x: Some(Frac(x.clamp(0.0, 1.0))),
        y: Some(Frac(y.clamp(0.0, 1.0))),
        emoji,
        drawing_color: color,
        is_drawing: drawing.then_some(true),
    }
}

/// Your pointer left the presentation.
pub fn cursor_left(presenter_id: &str) -> ClientOp {
    ClientOp::CursorPosition(CursorData {
        presenter_id: presenter_id.into(),
        ..CursorData::default()
    })
}

/// A stamp at a click `(x, y)` (fractions) on a presentation `width × height` pixels big on
/// screen, placed as the web client places it.
pub fn stamp(
    presenter_id: &str,
    emoji: &str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    timestamp_ms: u64,
) -> ClientOp {
    let fx = if width > 0.0 {
        x - STAMP_OFFSET_PX / width
    } else {
        x
    };
    let fy = if height > 0.0 {
        y - STAMP_OFFSET_PX / height
    } else {
        y
    };
    ClientOp::StampEmoji(StampData {
        presenter_id: presenter_id.into(),
        emoji: unified(emoji),
        x: Frac(fx),
        y: Frac(fy),
        timestamp: timestamp_ms,
    })
}

pub fn join(presenter_id: &str) -> ClientOp {
    ClientOp::JoinScreenshare(Presenter {
        presenter_id: presenter_id.into(),
    })
}

pub fn leave(presenter_id: &str) -> ClientOp {
    ClientOp::LeaveScreenshare(Presenter {
        presenter_id: presenter_id.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::ServerOp;

    #[test]
    fn your_own_strokes_show_as_you_draw_and_their_echo_is_not_doubled() {
        let now = Instant::now();
        let style = PointerStyle::Color("#ff0000".into());
        let mut p = Pointers::default();
        for (x, drawing) in [(0.1, true), (0.2, true), (0.3, true), (0.4, false)] {
            p.draw_mine("pres", "me", &cursor("pres", x, 0.5, &style, drawing), now);
        }
        assert_eq!(p.strokes("pres").len(), 1);
        assert_eq!(p.strokes("pres")[0].points.len(), 3);
        let echo = |x: f64| CursorPosition {
            user_id: Some("me".into()),
            x: Some(x),
            y: Some(0.5),
            drawing_color: Some("#ff0000".into()),
            is_drawing: Some(true),
            ..CursorPosition::default()
        };
        p.apply(
            vec![CursorUpdate {
                presenter_id: "pres".into(),
                user_id: "me".into(),
                cursor_positions: vec![echo(0.1), echo(0.2)],
            }],
            now,
        );
        assert_eq!(p.strokes("pres").len(), 1);
        assert_eq!(p.strokes("pres")[0].points.len(), 3);
        // Others' strokes still come from the server.
        p.apply(
            vec![CursorUpdate {
                presenter_id: "pres".into(),
                user_id: "amy".into(),
                cursor_positions: vec![echo(0.6), echo(0.7)],
            }],
            now,
        );
        assert_eq!(p.strokes("pres").len(), 2);
    }

    #[test]
    fn ops_match_the_web_client() {
        let c = cursor("c-amy", 0.25, 0.5, &PointerStyle::default(), false);
        assert_eq!(
            ClientOp::CursorPosition(c).to_frame(),
            r##"{"op":"cursorPosition","data":{"presenterId":"c-amy","x":0.25,"y":0.5,"drawingColor":"#AFAFAF"}}"##
        );
        let c = cursor("c-amy", 0.25, 0.5, &PointerStyle::Emoji("👍".into()), false);
        assert_eq!(
            ClientOp::CursorPosition(c).to_frame(),
            r#"{"op":"cursorPosition","data":{"presenterId":"c-amy","x":0.25,"y":0.5,"emoji":"1f44d"}}"#
        );
        let c = cursor(
            "c-amy",
            0.1,
            0.2,
            &PointerStyle::Color("#ff0000".into()),
            true,
        );
        assert_eq!(
            ClientOp::CursorPosition(c).to_frame(),
            r##"{"op":"cursorPosition","data":{"presenterId":"c-amy","x":0.1,"y":0.2,"drawingColor":"#ff0000","isDrawing":true}}"##
        );
        assert_eq!(
            cursor_left("c-amy").to_frame(),
            r#"{"op":"cursorPosition","data":{"presenterId":"c-amy"}}"#
        );
        assert_eq!(
            stamp("c-amy", "❤️", 0.5, 0.5, 1000.0, 500.0, 1_700_000_000_000).to_frame(),
            r#"{"op":"stampEmoji","data":{"presenterId":"c-amy","emoji":"2764-fe0f","x":0.49,"y":0.48,"timestamp":1700000000000}}"#
        );
        assert_eq!(
            join("c-amy").to_frame(),
            r#"{"op":"joinScreenshare","data":{"presenterId":"c-amy"}}"#
        );
        assert_eq!(
            leave("c-amy").to_frame(),
            r#"{"op":"leaveScreenshare","data":{"presenterId":"c-amy"}}"#
        );
        assert_eq!(
            ClientOp::StartScreenshare(Presenter {
                presenter_id: "c-me".into()
            })
            .to_frame(),
            r#"{"op":"startScreenshare","data":{"presenterId":"c-me"}}"#
        );
    }

    #[test]
    fn unified_codes_round_trip() {
        assert_eq!(unified("😀"), "1f600");
        assert_eq!(unified("❤️"), "2764-fe0f");
        assert_eq!(from_unified("1f600").as_deref(), Some("😀"));
        assert_eq!(from_unified("2764-fe0f").as_deref(), Some("❤️"));
        assert_eq!(from_unified("zz"), None);
        assert_eq!(from_unified(""), None);
    }

    #[test]
    fn pointers_from_the_server() {
        let now = Instant::now();
        let op = ServerOp::parse(
            r##"{"op":"cursorPositionV2","data":[
                {"presenterId":"c-p","userId":"c-amy","cursorPositions":[
                    {"userId":"c-amy","userName":"Amy","x":0.1,"y":0.1},
                    {"userId":"c-amy","userName":"Amy","x":0.2,"y":0.3,"emoji":"1f600"}]},
                {"presenterId":"c-p","userId":"c-me","cursorPositions":[{"x":0.5,"y":0.5}]},
                {"presenterId":"c-p","userId":"c-bo","cursorPositions":[{"userName":"Bo"}]},
                {"presenterId":"c-p","userId":"c-cy","cursorPositions":[
                    {"userName":"Cy","x":0.1,"y":0.1,"isDrawing":true,"drawingColor":"#f00"},
                    {"userName":"Cy","x":0.2,"y":0.2,"isDrawing":true,"drawingColor":"#f00"}]}
            ]}"##,
        )
        .unwrap();
        let ServerOp::CursorPositionV2(updates) = op else {
            panic!("{op:?}")
        };
        let mut p = Pointers::default();
        p.apply(updates, now);
        let shown = p.pointers("c-p", Some("c-me"));
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].name, "Amy");
        assert_eq!((shown[0].x, shown[0].y), (0.2, 0.3));
        assert_eq!(shown[0].emoji.as_deref(), Some("😀"));
        assert_eq!(shown[1].color.as_deref(), Some("#f00"));
        let strokes = p.strokes("c-p");
        assert_eq!(strokes.len(), 1);
        assert_eq!(strokes[0].points, vec![(0.1, 0.1), (0.2, 0.2)]);
        // Cy lifts the pen; the drawing fades 4 s later.
        p.apply(
            vec![CursorUpdate {
                presenter_id: "c-p".into(),
                user_id: "c-cy".into(),
                cursor_positions: vec![CursorPosition {
                    x: Some(0.3),
                    y: Some(0.3),
                    ..Default::default()
                }],
            }],
            now,
        );
        assert!(p.prune(now + Duration::from_secs(3)));
        assert_eq!(p.strokes("c-p").len(), 1);
        assert!(!p.prune(now + Duration::from_secs(5)));
        assert!(p.strokes("c-p").is_empty());
        p.clear("c-p");
        assert!(p.pointers("c-p", None).is_empty());
    }

    #[test]
    fn stamps_show_and_go() {
        let now = Instant::now();
        let op = ServerOp::parse(
            r#"{"op":"stampEmoji","data":{"presenterId":"c-p","userId":"c-amy","emoji":"1f389","x":0.4,"y":0.6,"timestamp":1}}"#,
        )
        .unwrap();
        let ServerOp::StampEmoji(s) = op else {
            panic!("{op:?}")
        };
        let mut p = Pointers::default();
        p.stamp(s.clone(), now);
        p.stamp(
            Stamp {
                user_id: "c-me".into(),
                ..s
            },
            now,
        );
        assert_eq!(p.stamps("c-p", Some("c-me"), now).len(), 1);
        let later = now + Duration::from_millis(400);
        assert_eq!(
            p.stamps("c-p", Some("c-me"), later),
            vec![("🎉".to_string(), 0.4, 0.6), ("🎉".to_string(), 0.4, 0.6)]
        );
        assert!(p.stamps("c-p", Some("c-me"), now + STAMP_HIDE).is_empty());
        assert!(p.prune(now + Duration::from_millis(1900)));
        assert!(!p.prune(now + STAMP_LIFE));
    }

    #[test]
    fn throttles_like_lodash() {
        let t0 = Instant::now();
        let mut t = CursorThrottle::default();
        let at = |ms| t0 + Duration::from_millis(ms);
        let c = |x| cursor("p", x, 0.5, &PointerStyle::default(), false);
        assert!(t.push(c(0.1), at(0)).is_some());
        assert!(t.push(c(0.2), at(30)).is_none());
        assert!(t.push(c(0.3), at(60)).is_none());
        assert!(t.tick(at(90)).is_none());
        let Some(ClientOp::CursorPosition(d)) = t.tick(at(100)) else {
            panic!()
        };
        assert_eq!(d.x, Some(Frac(0.3)));
        assert!(!t.waiting());
        assert!(t.push(c(0.4), at(150)).is_none());
        assert!(t.flush(at(151)).is_some());
        let d = cursor("p", 0.1, 0.1, &PointerStyle::default(), true);
        assert!(t.push(d.clone(), at(160)).is_none());
        assert!(t.push(d, at(171)).is_some());
    }
}
