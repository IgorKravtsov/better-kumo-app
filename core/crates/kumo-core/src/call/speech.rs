//! Who is speaking, from the audio levels measured on this computer: what we hear of each
//! person and what our microphone picks up. Raw levels flicker between syllables, so speech
//! starts at a clear level and lasts until the voice has stayed low for a moment; the call
//! machine only hears about it when somebody starts or stops.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use web_time::Instant;

use super::machine::SPEAKING_LEVEL;
use super::types::AudioLevel;

/// How often the levels are read: libwebrtc's `audioLevel` is the peak of the last 100 ms.
pub const SPEECH_SAMPLE_EVERY: Duration = Duration::from_millis(100);
/// Speech starts at this level (0..1, linear peak: about −28 dBFS), well above line noise.
pub const SPEECH_START: f32 = 0.04;
/// Speech goes on while the voice stays at this level, lower than [`SPEECH_START`] so a
/// softer word does not end it.
pub const SPEECH_KEEP: f32 = 0.025;
/// Speech ends once the voice stayed below [`SPEECH_KEEP`] this long: pauses between words
/// keep the ring on.
pub const SPEECH_HOLD: Duration = Duration::from_millis(400);

const _: () = assert!(SPEECH_KEEP > SPEAKING_LEVEL && SPEECH_START > SPEECH_KEEP);

struct Talk {
    level: f32,
    loud_at: Instant,
}

/// The people speaking now, by call participant id; several may speak at once.
#[derive(Default)]
pub struct Speech {
    talking: HashMap<String, Talk>,
}

impl Speech {
    /// Takes the latest level of everyone heard (anyone left out is silent). When somebody
    /// started or stopped speaking, returns the levels the call machine needs: each speaker's
    /// latest clear level (above [`SPEAKING_LEVEL`]) and 0 for those who stopped.
    pub fn sample(
        &mut self,
        levels: impl IntoIterator<Item = (String, f32)>,
        now: Instant,
    ) -> Option<Vec<AudioLevel>> {
        let before: HashSet<String> = self.talking.keys().cloned().collect();
        let mut heard = HashSet::new();
        for (id, level) in levels {
            let speaking = self.talking.contains_key(&id);
            if level >= SPEECH_START || (speaking && level >= SPEECH_KEEP) {
                self.talking.insert(
                    id.clone(),
                    Talk {
                        level,
                        loud_at: now,
                    },
                );
            }
            heard.insert(id);
        }
        self.talking
            .retain(|id, t| heard.contains(id) && now.duration_since(t.loud_at) < SPEECH_HOLD);
        let after: HashSet<&String> = self.talking.keys().collect();
        if before.iter().collect::<HashSet<_>>() == after {
            return None;
        }
        let mut out: Vec<AudioLevel> = self
            .talking
            .iter()
            .map(|(id, t)| AudioLevel {
                participant_id: id.clone(),
                level: t.level,
            })
            .chain(
                before
                    .into_iter()
                    .filter(|id| !self.talking.contains_key(id))
                    .map(|participant_id| AudioLevel {
                        participant_id,
                        level: 0.0,
                    }),
            )
            .collect();
        out.sort_by(|a, b| a.participant_id.cmp(&b.participant_id));
        Some(out)
    }

    /// Whether `id` is speaking now.
    pub fn is_speaking(&self, id: &str) -> bool {
        self.talking.contains_key(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn levels(of: &[(&str, f32)]) -> Vec<(String, f32)> {
        of.iter().map(|(id, l)| (id.to_string(), *l)).collect()
    }

    fn speakers(out: &[AudioLevel]) -> Vec<&str> {
        out.iter()
            .filter(|l| l.level > SPEAKING_LEVEL)
            .map(|l| l.participant_id.as_str())
            .collect()
    }

    #[test]
    fn speech_starts_at_once_above_the_threshold() {
        let t0 = Instant::now();
        let mut s = Speech::default();
        assert_eq!(s.sample(levels(&[("amy", 0.03)]), t0), None);
        let out = s.sample(levels(&[("amy", 0.2)]), at(t0, 100)).unwrap();
        assert_eq!(speakers(&out), ["amy"]);
        assert!(s.is_speaking("amy"));
    }

    #[test]
    fn a_pause_shorter_than_the_hold_keeps_speech_on() {
        let t0 = Instant::now();
        let mut s = Speech::default();
        s.sample(levels(&[("amy", 0.2)]), t0).unwrap();
        // A softer word keeps it; silence for less than the hold too.
        assert_eq!(s.sample(levels(&[("amy", 0.03)]), at(t0, 100)), None);
        assert_eq!(s.sample(levels(&[("amy", 0.0)]), at(t0, 200)), None);
        assert_eq!(s.sample(levels(&[("amy", 0.0)]), at(t0, 400)), None);
        assert!(s.is_speaking("amy"));
        // 400 ms after the last clear level it ends, said once.
        let out = s.sample(levels(&[("amy", 0.0)]), at(t0, 500)).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].level, 0.0);
        assert!(!s.is_speaking("amy"));
        assert_eq!(s.sample(levels(&[("amy", 0.0)]), at(t0, 600)), None);
    }

    #[test]
    fn a_level_between_the_thresholds_does_not_start_speech() {
        let t0 = Instant::now();
        let mut s = Speech::default();
        for n in 0..10 {
            assert_eq!(s.sample(levels(&[("amy", 0.03)]), at(t0, n * 100)), None);
        }
    }

    #[test]
    fn several_people_speak_at_once_and_only_changes_are_said() {
        let t0 = Instant::now();
        let mut s = Speech::default();
        let out = s
            .sample(levels(&[("amy", 0.3), ("bo", 0.1), ("me", 0.0)]), t0)
            .unwrap();
        assert_eq!(speakers(&out), ["amy", "bo"]);
        assert_eq!(
            s.sample(levels(&[("amy", 0.5), ("bo", 0.2)]), at(t0, 100)),
            None
        );
        let out = s
            .sample(
                levels(&[("amy", 0.5), ("bo", 0.2), ("me", 0.1)]),
                at(t0, 200),
            )
            .unwrap();
        assert_eq!(speakers(&out), ["amy", "bo", "me"]);
    }

    #[test]
    fn someone_no_longer_heard_stops_speaking_at_once() {
        let t0 = Instant::now();
        let mut s = Speech::default();
        s.sample(levels(&[("amy", 0.3), ("bo", 0.3)]), t0).unwrap();
        let out = s.sample(levels(&[("bo", 0.3)]), at(t0, 100)).unwrap();
        assert_eq!(speakers(&out), ["bo"]);
        assert!(
            out.iter()
                .any(|l| l.participant_id == "amy" && l.level == 0.0)
        );
    }
}
