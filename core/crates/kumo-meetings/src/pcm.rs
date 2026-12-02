//! Call audio as meetings read it: 16 kHz mono 16-bit PCM in 100 ms chunks, each stamped with
//! the wall-clock time of its first sample (what Better Kumo's page script hands the service,
//! and what Kumo's own calls produce from the WebRTC engine's audio taps).

/// The rate meetings record and transcribe at.
pub const RATE: u32 = crate::audio::SAMPLE_RATE;
/// Samples in one chunk: 100 ms.
pub const CHUNK: usize = RATE as usize / 10;

/// 16 kHz mono PCM heard in the call. `peer_id` is the Daily participant, `None` for your own
/// microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcmChunk {
    pub peer_id: Option<String>,
    pub at_ms: i64,
    pub samples: Vec<i16>,
}

/// Turns interleaved audio at any rate into 16 kHz mono: channels are averaged, and each
/// output sample averages the input samples it covers (a box low-pass, enough for speech);
/// slower inputs are interpolated.
#[derive(Debug, Clone)]
pub struct Resampler {
    rate: u32,
    channels: usize,
    /// Input frames consumed so far, as a fraction of an output sample's span.
    phase: u64,
    sum: i64,
    count: i64,
    last: i16,
}

impl Resampler {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            rate: rate.max(1),
            channels: usize::from(channels.max(1)),
            phase: 0,
            sum: 0,
            count: 0,
            last: 0,
        }
    }

    pub fn matches(&self, rate: u32, channels: u16) -> bool {
        self.rate == rate.max(1) && self.channels == usize::from(channels.max(1))
    }

    /// Appends the 16 kHz mono samples of `interleaved` to `out`.
    pub fn push(&mut self, interleaved: &[i16], out: &mut Vec<i16>) {
        let mono = interleaved.chunks_exact(self.channels).map(|frame| {
            let sum: i32 = frame.iter().map(|&s| i32::from(s)).sum();
            (sum / self.channels as i32) as i16
        });
        if self.rate == RATE {
            out.extend(mono);
            return;
        }
        let (rate, target) = (u64::from(self.rate), u64::from(RATE));
        if self.rate > RATE {
            // Every input frame advances `phase` by RATE; an output sample is due each `rate`.
            for s in mono {
                self.sum += i64::from(s);
                self.count += 1;
                self.phase += target;
                if self.phase >= rate {
                    self.phase -= rate;
                    out.push((self.sum / self.count) as i16);
                    self.sum = 0;
                    self.count = 0;
                }
            }
        } else {
            // Upsampling: linear steps from the previous input frame to this one.
            for s in mono {
                while self.phase < target {
                    let t = self.phase as i64;
                    let v = i64::from(self.last)
                        + (i64::from(s) - i64::from(self.last)) * t / target as i64;
                    out.push(v as i16);
                    self.phase += rate;
                }
                self.phase -= target;
                self.last = s;
            }
        }
    }
}

/// Collects 16 kHz samples into [`CHUNK`]-sized chunks on a steady clock: a stream's chunks
/// follow each other exactly, and the clock only jumps back to the wall clock after a gap
/// (dropped audio, a pause), so recordings line up without clicks from timing jitter.
#[derive(Debug, Default)]
pub struct Chunker {
    pending: Vec<i16>,
    /// The wall-clock time of `pending[0]`.
    next_ms: Option<i64>,
}

/// How far the steady clock may drift from the wall clock before it is reset.
const DRIFT_MS: i64 = 300;

impl Chunker {
    /// Adds samples that ended at `now_ms`; returns the chunks completed, `(at_ms, samples)`.
    pub fn push(&mut self, samples: &[i16], now_ms: i64) -> Vec<(i64, Vec<i16>)> {
        let wall_start = now_ms - ms(self.pending.len() + samples.len());
        let start = match self.next_ms {
            Some(t) if (t - wall_start).abs() <= DRIFT_MS => t,
            _ => {
                if self.next_ms.is_some() {
                    // A gap: what was pending belongs to before it; drop it.
                    self.pending.clear();
                }
                now_ms - ms(samples.len())
            }
        };
        self.next_ms = Some(start);
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= CHUNK {
            let rest = self.pending.split_off(CHUNK);
            let chunk = std::mem::replace(&mut self.pending, rest);
            let at = self.next_ms.unwrap_or(start);
            out.push((at, chunk));
            self.next_ms = Some(at + ms(CHUNK));
        }
        out
    }
}

fn ms(samples: usize) -> i64 {
    samples as i64 * 1000 / i64::from(RATE)
}

/// `f32` samples (-1..1) as 16-bit.
pub fn f32_to_i16(s: f32) -> i16 {
    let v = s.clamp(-1.0, 1.0);
    if v < 0.0 {
        (v * 32768.0) as i16
    } else {
        (v * 32767.0) as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_kilohertz_mono_passes_through() {
        let mut r = Resampler::new(16_000, 1);
        let mut out = Vec::new();
        r.push(&[1, 2, 3], &mut out);
        assert_eq!(out, [1, 2, 3]);
    }

    #[test]
    fn stereo_48k_becomes_mono_16k() {
        let mut r = Resampler::new(48_000, 2);
        let mut out = Vec::new();
        // 10 ms of 48 kHz stereo: left 300, right 100 → mono 200.
        let frame: Vec<i16> = (0..480).flat_map(|_| [300i16, 100]).collect();
        r.push(&frame, &mut out);
        assert_eq!(out.len(), 160);
        assert!(out.iter().all(|&s| s == 200));
        // Split across calls, the count still adds up.
        let mut out = Vec::new();
        for part in frame.chunks(14) {
            r.push(part, &mut out);
        }
        assert_eq!(out.len(), 160);
    }

    #[test]
    fn odd_rates_keep_their_length() {
        for rate in [44_100u32, 22_050, 8_000, 24_000] {
            let mut r = Resampler::new(rate, 1);
            let mut out = Vec::new();
            let second: Vec<i16> = (0..rate).map(|i| (i % 100) as i16).collect();
            r.push(&second, &mut out);
            assert!(
                (out.len() as i64 - 16_000).abs() <= 1,
                "{rate}: {}",
                out.len()
            );
        }
    }

    #[test]
    fn upsampling_interpolates() {
        let mut r = Resampler::new(8_000, 1);
        let mut out = Vec::new();
        r.push(&[0, 100, 200], &mut out);
        assert_eq!(out, [0, 0, 0, 50, 100, 150]);
    }

    #[test]
    fn chunks_follow_each_other_on_a_steady_clock() {
        let mut c = Chunker::default();
        // 10 ms frames arriving with a few ms of jitter.
        let mut chunks = Vec::new();
        for i in 0..25i64 {
            let jitter = if i % 2 == 0 { 3 } else { -2 };
            chunks.extend(c.push(&[7; 160], 10_000 + (i + 1) * 10 + jitter));
        }
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].0, 10_000 + 3 - 10 + 10);
        assert_eq!(chunks[1].0, chunks[0].0 + 100, "back to back");
        assert!(chunks.iter().all(|(_, s)| s.len() == CHUNK));
    }

    #[test]
    fn a_gap_resets_the_clock() {
        let mut c = Chunker::default();
        assert!(c.push(&[1; 800], 1_000).is_empty());
        let after = c.push(&[2; CHUNK], 60_000);
        assert_eq!(after, vec![(60_000 - 100, vec![2; CHUNK])]);
    }

    #[test]
    fn floats_become_16_bit() {
        assert_eq!(f32_to_i16(1.5), i16::MAX);
        assert_eq!(f32_to_i16(-1.0), i16::MIN);
        assert_eq!(f32_to_i16(0.0), 0);
    }
}
