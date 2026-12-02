//! Avatars between the server's positions. The office server moves a walking avatar in steps
//! (measured: every ~100 ms, 75 px each); easing toward each step made the walk surge and
//! stall ten times a second. Each step is instead covered at an even pace over the time the
//! server takes between steps, so a walk reads as one steady movement about one step behind.

use std::collections::HashMap;
use std::time::Duration;

use iced::Point;
use web_time::Instant;

/// The server's step until one is measured, and the range a measurement is kept in.
const STEP: f32 = 0.1;
const MIN_STEP: f32 = 0.05;
const MAX_STEP: f32 = 0.25;
/// A gap longer than this is a new walk from standing, not a step of the same one.
const PAUSE: Duration = Duration::from_millis(400);
/// Farther than this is a jump (another Floor, Home, following): no glide.
const JUMP: f32 = 600.0;

#[derive(Debug, Clone, Copy)]
struct Glide {
    from: Point,
    to: Point,
    start: Instant,
    /// Seconds per server step, as measured for this avatar.
    step: f32,
}

impl Glide {
    fn at(&self, now: Instant) -> Point {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / self.step).min(1.0);
        Point::new(
            self.from.x + (self.to.x - self.from.x) * t,
            self.from.y + (self.to.y - self.from.y) * t,
        )
    }
}

#[derive(Debug, Default)]
pub struct Glides(HashMap<String, Glide>);

impl Glides {
    /// Where to draw `id` now, given where the server has it.
    pub fn at(&mut self, id: &str, target: Point, now: Instant) -> Point {
        let Some(g) = self.0.get_mut(id) else {
            self.0.insert(
                id.to_string(),
                Glide {
                    from: target,
                    to: target,
                    start: now,
                    step: STEP,
                },
            );
            return target;
        };
        if g.to != target {
            let shown = g.at(now);
            let since = now.saturating_duration_since(g.start);
            if since < PAUSE {
                // Mix in the gap just measured: it follows the server's own pace.
                g.step = (g.step * 0.7 + since.as_secs_f32() * 0.3).clamp(MIN_STEP, MAX_STEP);
            }
            g.from = if shown.distance(target) > JUMP {
                target
            } else {
                shown
            };
            g.to = target;
            g.start = now;
        }
        g.at(now)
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

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_walk_moves_at_an_even_pace() {
        let mut g = Glides::default();
        let t0 = Instant::now();
        assert_eq!(g.at("a", Point::new(0.0, 0.0), t0), Point::new(0.0, 0.0));
        // The server's steps: 75 px every 100 ms.
        let mut shown = Vec::new();
        for step in 1..=4u64 {
            let at = t0 + ms(step * 100);
            let target = Point::new(75.0 * step as f32, 0.0);
            shown.push(g.at("a", target, at).x);
            shown.push(g.at("a", target, at + ms(50)).x);
        }
        // Each 50 ms covers the same distance: no surge after a step, no stall before the next.
        let moves: Vec<f32> = shown.windows(2).map(|w| w[1] - w[0]).collect();
        for m in &moves[1..] {
            assert!((m - 37.5).abs() < 1.0, "{moves:?}");
        }
        assert_eq!(g.at("a", Point::new(300.0, 0.0), t0 + ms(600)).x, 300.0);
    }

    #[test]
    fn the_pace_follows_the_server() {
        let mut g = Glides::default();
        let t0 = Instant::now();
        g.at("a", Point::new(0.0, 0.0), t0);
        for step in 1..=20u64 {
            g.at(
                "a",
                Point::new(10.0 * step as f32, 0.0),
                t0 + ms(step * 200),
            );
        }
        let step = g.0["a"].step;
        assert!((step - 0.2).abs() < 0.01, "{step}");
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
        assert_eq!(g.at("b", far, t0 + ms(10)), far);
        g.retain(|id| id != "b");
        assert!(g.0.is_empty());
    }
}
