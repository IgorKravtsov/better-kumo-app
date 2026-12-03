//! The time animations are drawn at. A frame starts when the GPU hands out a picture to draw
//! into, which waits for the screen by a varying amount, so the clock read at each frame's
//! start wobbles (measured with `KUMO_FRAME_TRACE`: 5 to 13 ms apart on a 120 Hz screen) while
//! the screen shows each frame exactly one refresh after the last. Moving things by those
//! wobbly steps looks jerky; so, as a browser's `requestAnimationFrame` does, each frame's time
//! advances by whole refreshes instead, and only follows the real clock when it drifts.

use std::cell::RefCell;
use std::time::Duration;

use web_time::Instant;

/// A pause longer than this ends the run of frames: the next one starts the clock again.
const RESTART: Duration = Duration::from_millis(100);
/// Refresh intervals remembered for the estimate of the screen's refresh.
const HISTORY: usize = 30;
/// The share of the distance to the real clock made up at each frame.
const DRIFT_TAKEN: f32 = 0.1;
/// The refresh assumed until a few frames have been seen.
const NOMINAL: f32 = 1.0 / 60.0;

#[derive(Debug, Default)]
pub struct FrameClock {
    /// The last frame's real start and the time it was given.
    last: Option<(Instant, Instant)>,
    intervals: Vec<f32>,
}

/// One frame's time and how far it is from the last frame's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tick {
    pub at: Instant,
    /// Seconds since the last frame, in whole refreshes; one refresh for a first frame.
    pub dt: f32,
}

impl FrameClock {
    /// The screen's refresh interval in seconds: the mean of the latest intervals, leaving
    /// out missed frames (two refreshes or more: longer than 1.6 times the median).
    /// Not the median itself: wobbly starts spread the intervals evenly round it.
    pub fn period(&self) -> f32 {
        if self.intervals.len() < 3 {
            return NOMINAL;
        }
        let mut v = self.intervals.clone();
        v.sort_by(f32::total_cmp);
        let median = v[v.len() / 2];
        let kept: Vec<f32> = v.into_iter().filter(|i| *i <= median * 1.6).collect();
        (kept.iter().sum::<f32>() / kept.len() as f32).clamp(1.0 / 240.0, 1.0 / 20.0)
    }

    /// The time of the frame that started at `raw`.
    pub fn tick(&mut self, raw: Instant) -> Tick {
        let Some((last_raw, last_at)) = self
            .last
            .filter(|(last_raw, _)| raw.saturating_duration_since(*last_raw) < RESTART)
        else {
            self.last = Some((raw, raw));
            return Tick {
                at: raw,
                dt: self.period(),
            };
        };
        let interval = raw.saturating_duration_since(last_raw).as_secs_f32();
        if interval > 0.0 {
            if self.intervals.len() == HISTORY {
                self.intervals.remove(0);
            }
            self.intervals.push(interval);
        }
        let period = self.period();
        // Whole refreshes from the last frame's time to now, at least one.
        let ahead = raw.saturating_duration_since(last_at).as_secs_f32();
        let steps = (ahead / period).round().max(1.0);
        let predicted = last_at + Duration::from_secs_f32(steps * period);
        // Signed: how far the real clock is ahead of the prediction. A tenth of it is taken
        // each frame, so the clock follows the real one without passing its wobble on; far
        // off (a refresh estimate gone wrong), it starts again from the real one.
        let drift = if raw >= predicted {
            raw.duration_since(predicted).as_secs_f32()
        } else {
            -predicted.duration_since(raw).as_secs_f32()
        };
        // Too few frames yet to know the refresh: the real clock meanwhile.
        let at = if drift.abs() > 2.0 * period || self.intervals.len() < 3 {
            raw
        } else if drift >= 0.0 {
            predicted + Duration::from_secs_f32(drift * DRIFT_TAKEN)
        } else {
            predicted - Duration::from_secs_f32(-drift * DRIFT_TAKEN)
        };
        self.last = Some((raw, at));
        Tick {
            at,
            dt: at.saturating_duration_since(last_at).as_secs_f32(),
        }
    }

    /// The time to draw at now: the current frame's while frames run, else the clock's.
    pub fn now_at(&self, now: Instant) -> Instant {
        match self.last {
            Some((raw, at)) if now.saturating_duration_since(raw) < RESTART => at,
            _ => now,
        }
    }
}

thread_local! {
    static CLOCK: RefCell<FrameClock> = RefCell::new(FrameClock::default());
}

/// A frame started at `raw` (`window::frames()`): its time for everything it draws.
pub fn frame(raw: Instant) -> Tick {
    CLOCK.with_borrow_mut(|c| c.tick(raw))
}

/// The time an animation is drawn at (see the module's notes); outside a run of frames, now.
pub fn now() -> Instant {
    let now = Instant::now();
    CLOCK.with_borrow(|c| c.now_at(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: f32) -> Duration {
        Duration::from_secs_f32(n / 1000.0)
    }

    #[test]
    fn wobbly_frame_starts_give_even_steps() {
        let mut c = FrameClock::default();
        let t0 = Instant::now();
        // A 120 Hz screen whose frames start up to 2 ms early or late (the trace measures 1 to
        // 1.5 ms on average).
        let wobble = [0.0, 1.5, -2.0, 1.0, -0.5, 2.0, -1.5, 0.25, -1.0, 1.75];
        let mut ats = Vec::new();
        for i in 0..60 {
            let raw = t0 + ms(i as f32 * 8.333 + 10.0 + wobble[i % wobble.len()]);
            ats.push(c.tick(raw));
        }
        // Once the refresh is known, every step is one refresh.
        for w in ats[10..].windows(2) {
            let step = w[1].at.duration_since(w[0].at).as_secs_f32() * 1000.0;
            assert!((step - 8.333).abs() < 0.6, "{step}");
            assert!((w[1].dt * 1000.0 - step).abs() < 0.01);
        }
    }

    #[test]
    fn a_missed_frame_is_two_refreshes() {
        let mut c = FrameClock::default();
        let t0 = Instant::now();
        let mut raw = t0;
        for _ in 0..10 {
            raw += ms(16.667);
            c.tick(raw);
        }
        raw += ms(33.0);
        let t = c.tick(raw);
        assert!((t.dt * 1000.0 - 33.33).abs() < 1.0, "{}", t.dt);
    }

    #[test]
    fn a_pause_starts_again_and_the_clock_never_drifts() {
        let mut c = FrameClock::default();
        let t0 = Instant::now();
        let first = c.tick(t0);
        assert_eq!(first.at, t0);
        assert!((first.dt - NOMINAL).abs() < 1e-6);
        // After a second without frames the first frame is at its own time, a refresh after.
        let later = t0 + Duration::from_secs(1);
        let t = c.tick(later);
        assert_eq!(t.at, later);
        assert!(t.dt < 0.05, "no jump after a pause: {}", t.dt);
        // Frames slower than the estimate: the clock keeps up with the real one.
        let mut raw = later;
        for _ in 0..30 {
            raw += ms(16.667);
            let t = c.tick(raw);
            let drift = if t.at > raw { t.at - raw } else { raw - t.at };
            assert!(drift <= ms(17.0), "{drift:?}");
        }
        assert_eq!(
            c.now_at(raw + ms(5.0)),
            c.last.map(|l| l.1).expect("a frame")
        );
        assert_eq!(c.now_at(raw + ms(500.0)), raw + ms(500.0));
    }
}
