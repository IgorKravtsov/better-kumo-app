//! The animation frame and the slower tick.

use std::time::Duration;

use web_time::Instant;

use iced::Point;

use super::{App, Screen};
use crate::chat_state::ThreadMode;
use crate::ui::map::Camera;

const TOAST_TTL: Duration = Duration::from_secs(6);
const RECENTRE_AFTER: Duration = Duration::from_secs(4);
/// How fast the camera glides to a goal (per second).
const CAMERA_EASE: f32 = 12.0;

impl App {
    /// A frame started at `raw` (see `frame_clock` for the time it is drawn at).
    pub(super) fn on_frame(&mut self, raw: Instant) {
        let tick = crate::frame_clock::frame(raw);
        let now = tick.at;
        crate::frame_trace::step(tick.dt);
        self.sweep_toasts(now);
        self.cards.sweep(now);
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if !m.thread_panel.value()
            && !m.thread_panel.is_animating(now)
            && m.thread
                .as_ref()
                .is_some_and(|t| t.mode == ThreadMode::Panel)
        {
            m.thread = None;
        }
        if !m.conversation.value()
            && !m.conversation.is_animating(now)
            && let Some(url) = m.open.take()
        {
            self.backend.with_chat(|c| c.close(&url));
        }
        // Whole refreshes since the last frame (one for the first after a pause: a camera glide
        // that starts after a while does not leap).
        let dt = tick.dt.min(0.1);
        m.last_frame = Some(now);
        for a in m.office.map.avatars_here() {
            let target = Point::new(a.x as f32, a.y as f32);
            let shown = m.glides.at(&a.id, target, now);
            if let Some(before) = m.positions.insert(a.id.clone(), shown)
                && a.is_self
            {
                crate::frame_trace::walked(before.distance(shown), dt);
            }
        }
        if let Some(goal) = m.camera_goal {
            // Ease toward the goal; a fresh goal (another click) just retargets.
            let k = 1.0 - (-CAMERA_EASE * dt).exp();
            let zoom = m.camera.zoom + (goal.zoom - m.camera.zoom) * k;
            let center = m.camera.center + (goal.center - m.camera.center) * k;
            let done = (zoom - goal.zoom).abs() < 0.0005 && center.distance(goal.center) < 0.5;
            m.camera = if done { goal } else { Camera { center, zoom } };
            if done {
                m.camera_goal = None;
            }
            m.redraw_map();
        }
        if m.follow_me
            && let Some(me) = m.office.map.me()
            && let Some(p) = m.positions.get(&me.id).copied()
            // Near the Floor's edge it stays in view rather than centred on you.
            && let want = m.clamped(Camera {
                center: p,
                ..m.camera
            })
            && want != m.camera
        {
            match &mut m.camera_goal {
                Some(goal) => goal.center = want.center,
                None => m.camera = want,
            }
            m.redraw_map();
        }
    }

    fn sweep_toasts(&mut self, now: Instant) {
        let alive = |t: &super::Toast| t.anim.value() || t.anim.is_animating(now);
        self.toasts.retain(alive);
        self.floor_notices.retain(alive);
    }

    pub(super) fn tick(&mut self) {
        let now = Instant::now();
        for t in self.toasts.iter_mut().chain(&mut self.floor_notices) {
            if t.anim.value() && now - t.at >= TOAST_TTL {
                t.anim.go_mut(false, now);
            }
        }
        self.sweep_toasts(now);
        self.cards.tick(now);
        self.cards.sweep(now);
        if let Screen::Main(m) = &mut self.screen {
            if m.walk_target
                .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(15))
            {
                m.walk_target = None;
            }
            if let Some(me) = m.office.map.me()
                && m.parked
                    .is_some_and(|p| p.distance(Point::new(me.x as f32, me.y as f32)) >= 1.0)
            {
                m.parked = None;
            }
            // With the whole Floor in view you are always in view: recentring would only undo
            // where the user put the Floor.
            if !m.follow_me
                && m.parked.is_none()
                && !m.floor_fits()
                && let Some(me) = m.office.map.me()
            {
                let at = Point::new(me.x as f32, me.y as f32);
                let view = m.map_view.get();
                let screen = m.camera.to_screen(view, at);
                let in_view =
                    (0.0..view.width).contains(&screen.x) && (0.0..view.height).contains(&screen.y);
                let (still, back) = recentre(m.still, at, in_view, now);
                m.still = still;
                if back {
                    m.follow_me = true;
                    let goal = m.camera_goal.unwrap_or(m.camera);
                    m.camera_goal = Some(m.clamped(Camera { center: at, ..goal }));
                }
            }
        }
    }
}

fn recentre(
    still: Option<(Point, Instant)>,
    at: Point,
    in_view: bool,
    now: Instant,
) -> (Option<(Point, Instant)>, bool) {
    match still {
        Some((p, since)) if p.distance(at) < 1.0 => {
            let back = in_view && now - since >= RECENTRE_AFTER;
            (if back { None } else { still }, back)
        }
        _ => (Some((at, now)), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_comes_back_only_after_you_stand_in_view() {
        let t0 = Instant::now();
        let here = Point::new(100.0, 100.0);
        let later = t0 + RECENTRE_AFTER;
        let (still, back) = recentre(None, here, true, t0);
        assert!(!back);
        let (still, back) = recentre(still, Point::new(150.0, 100.0), true, later);
        assert!(!back);
        assert!(!recentre(still, Point::new(150.0, 100.0), true, later).1);
        let (_, back) = recentre(
            still,
            Point::new(150.0, 100.0),
            true,
            later + RECENTRE_AFTER,
        );
        assert!(back);
        let (_, back) = recentre(
            still,
            Point::new(150.0, 100.0),
            false,
            later + RECENTRE_AFTER,
        );
        assert!(!back);
    }
}
