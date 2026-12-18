//! The animation frame and the slower tick.

use std::time::Duration;

use web_time::Instant;

use iced::Point;

use super::{App, Screen};
use crate::chat_state::ThreadMode;
use crate::ui::map::Camera;

/// Confirmations and Floor notices always leave after this; other toasts follow the settings.
const SHORT_TTL: Duration = Duration::from_secs(6);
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
        if !m.chat.thread_panel.value()
            && !m.chat.thread_panel.is_animating(now)
            && m.chat
                .thread
                .as_ref()
                .is_some_and(|t| t.mode == ThreadMode::Panel)
        {
            m.chat.thread = None;
        }
        if !m.conversation.value() && !m.conversation.is_animating(now) {
            m.session_open = false;
            if let Some(url) = m.chat.open.take() {
                self.backend.with_chat(|c| c.close(&url));
                m.drafts.stash(&url, &mut m.chat.composer);
                m.chat.composer.clear();
            }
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

    /// A toast or card will leave on its own: only then does the tick need to run.
    pub(super) fn notices_expire(&self) -> bool {
        let timed = self.lasting_ttl().is_some();
        // A closed one may outlive the last frame (the frame clock lags): the tick sweeps it.
        !self.floor_notices.is_empty()
            || self
                .toasts
                .iter()
                .any(|t| timed || !t.lasting || !t.anim.value())
            || self.cards.expiring(timed)
    }

    /// Unseen while Kumo is not in front: their time starts on its return (`Focused`).
    fn lasting_ttl(&self) -> Option<Duration> {
        self.settings.notice_ttl().filter(|_| self.main_focused())
    }

    pub(super) fn tick(&mut self) {
        let now = Instant::now();
        let ttl = self.lasting_ttl();
        for t in self.toasts.iter_mut().chain(&mut self.floor_notices) {
            let ttl = if t.lasting { ttl } else { Some(SHORT_TTL) };
            if t.anim.value() && ttl.is_some_and(|ttl| now - t.at >= ttl) {
                t.anim.go_mut(false, now);
            }
        }
        self.sweep_toasts(now);
        self.cards.tick(now, ttl);
        self.cards.sweep(now);
        if let Screen::Main(m) = &mut self.screen
            && m.walk_target
                .is_some_and(|(_, at)| at.elapsed() > super::events::WALK_FOR)
        {
            m.walk_target = None;
        }
    }
}
