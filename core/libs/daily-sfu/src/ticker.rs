//! A periodic timer on `native_web_rt`'s clock: tokio's `interval` with
//! `MissedTickBehavior::Delay`, also in the browser.

use std::time::Duration;

use native_web_rt::time::{Instant, sleep_until};

pub(crate) struct Ticker {
    next: Instant,
    every: Duration,
}

impl Ticker {
    /// Ticks first at `first`, then `every` after each tick.
    pub(crate) fn starting_at(first: Instant, every: Duration) -> Self {
        Self { next: first, every }
    }

    /// Ticks first `every` from now.
    pub(crate) fn new(every: Duration) -> Self {
        Self::starting_at(Instant::now() + every, every)
    }

    /// Waits for the next tick. Cancel-safe: a wait dropped before it ends leaves the tick due.
    pub(crate) async fn tick(&mut self) {
        sleep_until(self.next).await;
        self.next = Instant::now() + self.every;
    }
}
