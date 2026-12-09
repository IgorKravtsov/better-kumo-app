use std::time::Duration;

use crate::time::{Instant, sleep_until};

/// tokio's `Interval` with `MissedTickBehavior::Delay`, also in the browser (which has no tokio
/// timers): the first tick is one period from now.
pub struct Interval {
    next: Instant,
    every: Duration,
}

impl Interval {
    pub fn new(every: Duration) -> Self {
        Self {
            next: Instant::now() + every,
            every,
        }
    }

    /// Cancel-safe: dropping a pending tick keeps its deadline.
    pub async fn tick(&mut self) {
        sleep_until(self.next).await;
        let now = Instant::now();
        // tokio's tolerance before a tick counts as missed.
        self.next = if now > self.next + Duration::from_millis(5) {
            now + self.every
        } else {
            self.next + self.every
        };
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn keeps_the_schedule_and_delays_after_a_late_tick() {
        let start = Instant::now();
        let mut t = Interval::new(Duration::from_secs(2));
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        // Taken a little late (within tokio's 5 ms): the next one stays on the schedule.
        tokio::time::advance(Duration::from_millis(2003)).await;
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_millis(4003));
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_secs(6));
        // Taken half a second late: the schedule moves to it.
        tokio::time::advance(Duration::from_millis(2500)).await;
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_millis(8500));
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_millis(10500));
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_tick_keeps_its_deadline() {
        let start = Instant::now();
        let mut t = Interval::new(Duration::from_secs(2));
        let _ = tokio::time::timeout(Duration::from_secs(1), t.tick()).await;
        t.tick().await;
        assert_eq!(start.elapsed(), Duration::from_secs(2));
    }
}
