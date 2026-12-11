//! A speaker that plays off real time. The audio device pulls each remote stream's
//! decoded audio 10 ms at a time, so a stream's `totalSamplesReceived` grows by 48 000 a second
//! while it plays well. On a Mac shared with another call app, the playout was seen pulling
//! only 70 % of that until playout restarted, and the speakers stuttered ("someone drumming on
//! the screen") until then; a converter left for another device rate reads steadily off pace
//! either way ([`crate::output_format`]). [`PlayoutWatch`] notices both and asks for a restart.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use libwebrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use libwebrtc::audio_track::RtcAudioTrack;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// Counts the samples the speaker takes from one heard track. A remote track's sinks are fed
/// as the audio device pulls that track's audio, so the count grows by [`RATE`] a second
/// while playout keeps pace. (`getStats()` would say the same, but on a Daily call it mostly
/// lists no inbound audio at all.)
pub struct Probe {
    pub key: (String, String),
    /// Distinguishes one probe from the next in [`PlayoutWatch`].
    pub id: u64,
    samples: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl Probe {
    pub fn start(runtime: &Handle, key: (String, String), track: RtcAudioTrack, id: u64) -> Self {
        let samples = Arc::new(AtomicU64::new(0));
        let count = samples.clone();
        let task = runtime.spawn(async move {
            let mut stream = NativeAudioStream::with_options(
                track,
                RATE as i32,
                1,
                // Unbounded: a bounded queue drops frames while this task waits, which would
                // read as a slow device.
                NativeAudioStreamOptions {
                    queue_size_frames: None,
                },
            );
            while let Some(frame) = stream.next().await {
                count.fetch_add(u64::from(frame.samples_per_channel), Ordering::Relaxed);
            }
        });
        Self {
            key,
            id,
            samples,
            task,
        }
    }

    pub fn samples(&self) -> u64 {
        self.samples.load(Ordering::Relaxed)
    }

    pub fn alive(&self) -> bool {
        !self.task.is_finished()
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Opus decodes to 48 kHz.
const RATE: f64 = 48_000.0;
/// A rate under this share of real time is slow.
const SLOW: f64 = 0.85;
/// Under this a stream is not being played at all (not this fault).
const STOPPED: f64 = 0.1;
/// Off real time by more than this (either way) in two windows in a row, by nearly the same
/// rate: a converter left for another device rate (see [`crate::output_format`]), restarted
/// even when the format change was not seen. A short runtime stall reads low and then high
/// instead, and the probe's queue drops nothing.
const OFF_PACE: f64 = 0.05;
const STEADY: f64 = 0.02;
/// How long one measurement spans.
const WINDOW: Duration = Duration::from_secs(3);
/// Slow (under [`SLOW`]) measurements in a row before a restart.
const STRIKES: u32 = 2;
/// At most one restart this often.
const COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct PlayoutWatch {
    /// Samples by inbound stream at the window's start.
    start: Option<(Instant, HashMap<String, u64>)>,
    strikes: u32,
    /// The last window's rate when it was off pace.
    off: Option<f64>,
    restarted: Option<Instant>,
}

/// One window's verdict.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// Not a whole window yet, or nothing playing.
    Waiting,
    /// The fastest stream's share of real time.
    Rate(f64),
    /// Slow for [`STRIKES`] windows, or steadily off pace: restart playout.
    Restart(f64),
}

impl PlayoutWatch {
    /// Playout was restarted for another reason: measure afresh, and count it for the cooldown.
    pub fn restarted(&mut self, now: Instant) {
        self.strikes = 0;
        self.off = None;
        self.restarted = Some(now);
        self.start = None;
    }

    /// Feeds the inbound audio streams' samples (by stream id) seen `now`.
    pub fn sample(&mut self, now: Instant, samples: HashMap<String, u64>) -> Verdict {
        let Some((at, before)) = &self.start else {
            self.start = Some((now, samples));
            return Verdict::Waiting;
        };
        let span = now.saturating_duration_since(*at);
        if span < WINDOW {
            return Verdict::Waiting;
        }
        let secs = span.as_secs_f64();
        // The fastest stream: one stream that keeps up means the device does.
        let rate = samples
            .iter()
            .filter_map(|(id, &n)| {
                let was = *before.get(id)?;
                Some(n.saturating_sub(was) as f64 / secs / RATE)
            })
            .filter(|r| *r >= STOPPED)
            .fold(None, |best: Option<f64>, r| {
                Some(best.map_or(r, |b| b.max(r)))
            });
        self.start = Some((now, samples));
        let Some(rate) = rate else {
            self.strikes = 0;
            self.off = None;
            return Verdict::Waiting;
        };
        let cooled = self
            .restarted
            .is_none_or(|t| now.saturating_duration_since(t) >= COOLDOWN);
        if rate >= SLOW {
            self.strikes = 0;
            let off = (rate - 1.0).abs() > OFF_PACE;
            let steady = off && self.off.is_some_and(|was| (was - rate).abs() < STEADY);
            self.off = off.then_some(rate);
            if steady && cooled {
                self.restarted(now);
                return Verdict::Restart(rate);
            }
            return Verdict::Rate(rate);
        }
        self.off = None;
        self.strikes += 1;
        if self.strikes >= STRIKES && cooled {
            self.restarted(now);
            return Verdict::Restart(rate);
        }
        Verdict::Rate(rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    fn one(n: u64) -> HashMap<String, u64> {
        HashMap::from([("a".to_string(), n)])
    }

    #[test]
    fn a_speaker_in_real_time_is_left_alone() {
        let t = Instant::now();
        let mut w = PlayoutWatch::default();
        assert_eq!(w.sample(t, one(0)), Verdict::Waiting);
        assert_eq!(w.sample(at(t, 1), one(48_000)), Verdict::Waiting);
        for k in 1..10 {
            assert!(matches!(
                w.sample(at(t, 3 * k), one(144_000 * k)),
                Verdict::Rate(r) if (r - 1.0).abs() < 1e-9
            ));
        }
    }

    #[test]
    fn a_speaker_at_70_percent_is_restarted_after_two_windows_and_not_again_soon() {
        let t = Instant::now();
        let mut w = PlayoutWatch::default();
        let slow = |k: u64| one((0.7 * RATE) as u64 * 3 * k);
        w.sample(t, slow(0));
        assert!(matches!(w.sample(at(t, 3), slow(1)), Verdict::Rate(_)));
        assert!(
            matches!(w.sample(at(t, 6), slow(2)), Verdict::Restart(r) if (r - 0.7).abs() < 1e-9)
        );
        // Still slow after the restart: not again within the cooldown.
        w.sample(at(t, 7), slow(3));
        assert!(matches!(w.sample(at(t, 10), slow(4)), Verdict::Rate(_)));
        assert!(matches!(w.sample(at(t, 13), slow(5)), Verdict::Rate(_)));
        assert!(matches!(w.sample(at(t, 37), slow(13)), Verdict::Restart(_)));
    }

    #[test]
    fn streams_not_played_or_new_do_not_count() {
        let t = Instant::now();
        let mut w = PlayoutWatch::default();
        w.sample(t, one(0));
        // A stream that stopped (rate 0) and one that only just appeared.
        let later = HashMap::from([("a".to_string(), 0), ("b".to_string(), 999_999)]);
        assert_eq!(w.sample(at(t, 3), later.clone()), Verdict::Waiting);
        assert_eq!(w.sample(at(t, 6), later), Verdict::Waiting);
    }

    #[test]
    fn one_stream_keeping_up_is_enough() {
        let t = Instant::now();
        let mut w = PlayoutWatch::default();
        let both = |k: u64| {
            HashMap::from([
                ("slow".to_string(), 50_000 * k),
                ("fine".to_string(), 144_000 * k),
            ])
        };
        w.sample(t, both(0));
        for k in 1..5 {
            assert!(matches!(w.sample(at(t, 3 * k), both(k)), Verdict::Rate(r) if r >= 1.0 - 1e-9));
        }
    }

    fn paced(rates: &[f64]) -> Vec<Verdict> {
        let t = Instant::now();
        let mut w = PlayoutWatch::default();
        let mut n = 0u64;
        w.sample(t, one(0));
        rates
            .iter()
            .enumerate()
            .map(|(k, r)| {
                n += (r * RATE * 3.0) as u64;
                w.sample(at(t, 3 * (k as u64 + 1)), one(n))
            })
            .collect()
    }

    #[test]
    fn a_steady_rate_off_pace_either_way_is_restarted() {
        for rate in [0.92, 1.088, 2.0] {
            let v = paced(&[rate, rate]);
            assert!(matches!(v[0], Verdict::Rate(_)), "{rate}: {v:?}");
            assert!(matches!(v[1], Verdict::Restart(_)), "{rate}: {v:?}");
        }
    }

    #[test]
    fn a_stall_and_its_catch_up_are_not_restarted() {
        let v = paced(&[0.9, 1.1, 0.93, 1.0, 1.04, 0.96]);
        assert!(v.iter().all(|v| matches!(v, Verdict::Rate(_))), "{v:?}");
    }
}
