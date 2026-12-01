//! Alert sounds: a new message, a mention, a nudge, a knock, someone entering the Floor.
//!
//! The sounds are synthesized here (short decaying tones; our own, so nothing to license)
//! rather than decoded from files. A sound is made when it plays, the audio device is opened
//! for it and closed again right after: nothing is held while Kumo is quiet. One sound plays
//! at a time; alerts that arrive while one is playing are skipped.

use std::f32::consts::TAU;
#[cfg(not(target_arch = "wasm32"))]
use std::num::NonZero;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

const RATE: u32 = 44_100;
/// The official app plays its alerts at 20 % volume.
const VOLUME: f32 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Message,
    Mention,
    Nudge,
    Knock,
    Enter,
}

#[cfg(not(target_arch = "wasm32"))]
static PLAYING: AtomicBool = AtomicBool::new(false);

/// Plays a sound on the default output in the background.
#[cfg(not(target_arch = "wasm32"))]
pub fn play(sound: Sound) {
    if PLAYING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("kumo-sound".into())
        .spawn(move || {
            let samples = samples(sound);
            let length = Duration::from_secs_f32(samples.len() as f32 / RATE as f32);
            if let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() {
                sink.log_on_drop(false);
                sink.mixer().add(rodio::buffer::SamplesBuffer::new(
                    NonZero::new(1).expect("one channel"),
                    NonZero::new(RATE).expect("a sample rate"),
                    samples,
                ));
                // Let the device drain before it is closed.
                std::thread::sleep(length + Duration::from_millis(150));
            }
            PLAYING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        PLAYING.store(false, Ordering::SeqCst);
    }
}

/// Plays a sound through Web Audio (the browser mixes; no device to hold).
#[cfg(target_arch = "wasm32")]
pub fn play(sound: Sound) {
    crate::web::play(&samples(sound), RATE as f32);
}

/// A note: start (s), frequency (Hz), length (s), decay rate (1/s), loudness.
type Note = (f32, f32, f32, f32, f32);

fn notes(sound: Sound) -> &'static [Note] {
    match sound {
        // Two soft bell notes, a fifth apart.
        Sound::Message => &[(0.0, 880.0, 0.35, 9.0, 0.8), (0.09, 1318.5, 0.45, 8.0, 0.7)],
        // Three rising notes: brighter, so a mention stands out from a plain message.
        Sound::Mention => &[
            (0.0, 1046.5, 0.3, 10.0, 0.7),
            (0.08, 1318.5, 0.3, 10.0, 0.7),
            (0.16, 1568.0, 0.5, 7.0, 0.8),
        ],
        // A low double buzz, like a phone on a desk.
        Sound::Nudge => &[(0.0, 196.0, 0.16, 6.0, 1.0), (0.2, 196.0, 0.16, 6.0, 1.0)],
        // Two knocks on wood: short, low and fast-decaying.
        Sound::Knock => &[
            (0.0, 150.0, 0.12, 38.0, 1.0),
            (0.17, 150.0, 0.12, 38.0, 1.0),
        ],
        // An upward chime.
        Sound::Enter => &[(0.0, 659.3, 0.3, 9.0, 0.6), (0.1, 987.8, 0.45, 7.0, 0.7)],
    }
}

/// The sound as mono samples at [`RATE`].
pub fn samples(sound: Sound) -> Vec<f32> {
    let notes = notes(sound);
    let end = notes.iter().map(|n| n.0 + n.2).fold(0.0, f32::max);
    let mut out = vec![0.0f32; (end * RATE as f32).ceil() as usize];
    for &(start, freq, length, decay, loudness) in notes {
        let first = (start * RATE as f32) as usize;
        let count = (length * RATE as f32) as usize;
        for i in 0..count {
            let t = i as f32 / RATE as f32;
            // 4 ms attack against clicks, exponential decay, and a fade over the last 20 ms.
            let attack = (t / 0.004).min(1.0);
            let release = ((length - t) / 0.02).clamp(0.0, 1.0);
            let envelope = attack * release * (-decay * t).exp() * loudness;
            let tone = match sound {
                // A buzz: a square-ish wave with vibrato.
                Sound::Nudge => {
                    let wobble = 1.0 + 0.03 * (TAU * 28.0 * t).sin();
                    let x = (TAU * freq * wobble * t).sin();
                    (x * 3.0).tanh() * 0.5
                }
                // A knock: the pitch falls fast, with a little of the octave above.
                Sound::Knock => {
                    let f = freq * (1.0 + 1.5 * (-60.0 * t).exp());
                    (TAU * f * t).sin() + 0.3 * (TAU * 2.0 * f * t).sin()
                }
                // A bell: the fundamental and two quieter partials.
                _ => {
                    (TAU * freq * t).sin()
                        + 0.25 * (TAU * 2.0 * freq * t).sin()
                        + 0.08 * (TAU * 3.0 * freq * t).sin()
                }
            };
            if let Some(s) = out.get_mut(first + i) {
                *s += tone * envelope;
            }
        }
    }
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 0.0 {
        let gain = VOLUME / peak;
        out.iter_mut().for_each(|s| *s *= gain);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_short_quiet_and_end_in_silence() {
        for sound in [
            Sound::Message,
            Sound::Mention,
            Sound::Nudge,
            Sound::Knock,
            Sound::Enter,
        ] {
            let s = samples(sound);
            let secs = s.len() as f32 / RATE as f32;
            assert!((0.2..0.8).contains(&secs), "{sound:?}: {secs} s");
            let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!((peak - VOLUME).abs() < 1e-4, "{sound:?}: peak {peak}");
            assert!(
                s.first().unwrap().abs() < 1e-3,
                "{sound:?} starts with a click"
            );
            assert!(
                s.last().unwrap().abs() < 1e-3,
                "{sound:?} ends with a click"
            );
        }
    }
}
