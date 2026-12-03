//! Avatars between the server's positions. The server moves a walker in steps (measured ~100 ms,
//! 75 px), but its steps reach us unevenly (`KUMO_WALK_LOG`: 28, 104, 87, 107 ms apart).
//! Gliding over each step as it comes made the pace jump with that unevenness (a step that came
//! early was covered in a rush, a late one left the avatar standing); so an avatar walks at the
//! server's average pace instead, kept about one step behind it, and only speeds up or slows
//! down gently to stay there. Starts and stops ease the same way.

use std::collections::HashMap;
use std::time::Duration;

use iced::Point;
use web_time::Instant;

/// The server's step, assumed until measured.
const STEP: f32 = 0.1;
const MIN_STEP: f32 = 0.05;
const MAX_STEP: f32 = 0.25;
/// How much each new step moves the measured pace: a tenth, so one uneven step barely does.
const LEARN: f32 = 0.1;
/// A gap longer than this is a new walk from standing, not a step of the same one.
const PAUSE: Duration = Duration::from_millis(400);
/// Farther than this is a jump (another Floor, Home, following): no glide.
const JUMP: f32 = 600.0;
/// How far behind the server an avatar walks, in steps: enough that a late step does not
/// leave it standing.
const BEHIND: f32 = 1.0;
/// How quickly (seconds) the distance behind is brought back to `BEHIND`.
const CATCH_UP: f32 = 0.5;
/// The distance behind is averaged over this (seconds): it rises by a step at each one and
/// falls in between, which must not show as a pace that rises and falls.
const LAG_AVERAGE: f32 = 0.3;
/// The slowest an avatar walks, as a share of the pace, until it has arrived.
const SLOWEST: f32 = 0.5;
/// The longest time one frame moves an avatar on.
const MAX_DT: f32 = 0.1;

#[derive(Debug, Clone, Copy)]
struct Walker {
    shown: Point,
    target: Point,
    /// When `target` last changed.
    arrived: Instant,
    /// When `shown` was last moved on.
    moved: Instant,
    /// Seconds per server step and pixels per step, as measured for this avatar.
    step: f32,
    stride: f32,
    /// The distance behind the target, averaged (see `LAG_AVERAGE`).
    lag: f32,
}

impl Walker {
    fn new(at: Point, now: Instant) -> Self {
        Self {
            shown: at,
            target: at,
            arrived: now,
            moved: now,
            step: STEP,
            stride: 0.0,
            lag: 0.0,
        }
    }

    /// The server has the avatar at `target` now.
    fn aim(&mut self, target: Point, now: Instant) {
        let since = now.saturating_duration_since(self.arrived);
        let stride = self.target.distance(target);
        // A first step (no pace measured yet) also starts from standing.
        if since < PAUSE && self.stride > 0.0 {
            let since = since.as_secs_f32();
            self.step = (self.step + (since - self.step) * LEARN).clamp(MIN_STEP, MAX_STEP);
            self.stride += (stride - self.stride) * LEARN;
        } else {
            // From standing: this step is the pace until more come, and the frames that were
            // not drawn meanwhile do not count as time walked.
            self.stride = stride;
            self.moved = now;
        }
        if self.shown.distance(target) > JUMP {
            self.shown = target;
            self.lag = 0.0;
        }
        self.target = target;
        self.arrived = now;
    }

    fn advance(&mut self, now: Instant) -> Point {
        let dt = now
            .saturating_duration_since(self.moved)
            .as_secs_f32()
            .min(MAX_DT);
        self.moved = now;
        let behind = self.shown.distance(self.target);
        self.lag += (behind - self.lag) * (1.0 - (-dt / LAG_AVERAGE).exp());
        if behind < 0.01 {
            self.shown = self.target;
            return self.shown;
        }
        let pace = self.stride.max(1.0) / self.step;
        let speed = (pace + (self.lag - self.stride * BEHIND) / CATCH_UP).max(pace * SLOWEST);
        let move_by = (speed * dt).min(behind);
        let k = move_by / behind;
        self.shown = Point::new(
            self.shown.x + (self.target.x - self.shown.x) * k,
            self.shown.y + (self.target.y - self.shown.y) * k,
        );
        self.shown
    }
}

#[derive(Debug, Default)]
pub struct Glides(HashMap<String, Walker>);

impl Glides {
    /// Where to draw `id` at the frame of `now`, given where the server has it.
    pub fn at(&mut self, id: &str, target: Point, now: Instant) -> Point {
        let Some(w) = self.0.get_mut(id) else {
            self.0.insert(id.to_string(), Walker::new(target, now));
            return target;
        };
        if w.target != target {
            w.aim(target, now);
        }
        w.advance(now)
    }

    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.0.retain(|id, _| keep(id));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: f32) -> Duration {
        Duration::from_secs_f32(n / 1000.0)
    }

    /// Walks `a` 75 px per server step at the given arrival times (ms), drawing at 120 Hz until
    /// `until` ms; returns each frame's (time, x).
    fn walk(arrivals: &[f32], until: f32) -> Vec<(f32, f32)> {
        let mut g = Glides::default();
        let t0 = Instant::now();
        g.at("a", Point::ORIGIN, t0);
        let mut out = Vec::new();
        let mut frame = 0.0;
        let mut target = 0.0;
        while frame < until {
            target = 75.0 * arrivals.iter().filter(|a| **a <= frame).count() as f32;
            let x = g.at("a", Point::new(target, 0.0), t0 + ms(frame)).x;
            out.push((frame, x));
            frame += 1000.0 / 120.0;
        }
        assert_eq!(target, 75.0 * arrivals.len() as f32);
        out
    }

    /// The largest change of the distance moved from one frame to the next, against the
    /// average, between `from` and `to` ms.
    fn unevenness(frames: &[(f32, f32)], from: f32, to: f32) -> f32 {
        let moves: Vec<f32> = frames
            .windows(2)
            .filter(|w| w[0].0 >= from && w[1].0 <= to)
            .map(|w| w[1].1 - w[0].1)
            .collect();
        let mean = moves.iter().sum::<f32>() / moves.len() as f32;
        moves
            .windows(2)
            .map(|m| (m[1] - m[0]).abs() / mean)
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_walk_moves_at_an_even_pace_though_its_steps_come_unevenly() {
        // 40 steps 100 ms apart on the server, each up to 30 ms early or late here.
        let wobble = [0.0, 28.0, -25.0, 12.0, -30.0, 5.0, 30.0, -12.0, 20.0, -18.0];
        let arrivals: Vec<f32> = (1..=40)
            .map(|i| i as f32 * 100.0 + wobble[i % wobble.len()])
            .collect();
        let frames = walk(&arrivals, 5000.0);
        let uneven = unevenness(&frames, 1000.0, 3800.0);
        assert!(uneven < 0.1, "{uneven}");
        // It keeps up: never more than two steps behind, and arrives.
        for (t, x) in &frames {
            let target = 75.0 * arrivals.iter().filter(|a| **a <= *t).count() as f32;
            assert!(target - x < 160.0, "{t}: {x} for {target}");
        }
        assert_eq!(frames.last().map(|f| f.1), Some(3000.0));
    }

    #[test]
    fn the_pace_follows_the_server() {
        let arrivals: Vec<f32> = (1..=25).map(|i| i as f32 * 200.0).collect();
        let frames = walk(&arrivals, 5500.0);
        // 75 px each 200 ms: 375 px a second, about 3.1 px a frame.
        let (a, b) = (frames[300], frames[420]);
        let pace = (b.1 - a.1) / (b.0 - a.0) * 1000.0;
        assert!((pace - 375.0).abs() < 25.0, "{pace}");
    }

    #[test]
    fn a_walk_from_standing_does_not_leap() {
        let mut g = Glides::default();
        let t0 = Instant::now();
        g.at("a", Point::ORIGIN, t0);
        // Long after (no frames meanwhile), the first step.
        let later = t0 + Duration::from_secs(5);
        let first = g.at("a", Point::new(75.0, 0.0), later).x;
        assert!(first < 1.0, "{first}");
        let next = g.at("a", Point::new(75.0, 0.0), later + ms(8.3)).x;
        assert!(next > 0.0 && next < 10.0, "{next}");
    }

    #[test]
    fn jumps_and_new_people_are_not_glided() {
        let mut g = Glides::default();
        let t0 = Instant::now();
        assert_eq!(
            g.at("b", Point::new(500.0, 500.0), t0),
            Point::new(500.0, 500.0)
        );
        let far = Point::new(5000.0, 500.0);
        assert_eq!(g.at("b", far, t0 + ms(10.0)), far);
        g.retain(|id| id != "b");
        assert!(g.0.is_empty());
    }
}
