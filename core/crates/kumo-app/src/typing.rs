//! Who is typing in each conversation, as the chat engine tells it.

use std::collections::HashMap;
use std::time::Duration;

use web_time::Instant;

/// The engine repeats a typist every few seconds while they type, so silence this long means
/// they stopped and the "stopped" was lost.
pub const STALE: Duration = Duration::from_secs(10);
/// How long each of the three dots stays lit.
pub const DOT_STEP: Duration = Duration::from_millis(400);

struct Typists {
    names: Vec<String>,
    last: Instant,
}

#[derive(Default)]
pub struct Typing {
    channels: HashMap<String, Typists>,
    /// The lit dot, the same everywhere; `TypingTick` moves it.
    dot: usize,
}

impl Typing {
    /// An empty list clears it.
    pub fn set(&mut self, channel_url: String, names: Vec<String>, now: Instant) {
        if names.is_empty() {
            self.channels.remove(&channel_url);
        } else {
            self.channels
                .insert(channel_url, Typists { names, last: now });
        }
    }

    pub fn get(&self, channel_url: &str) -> Option<(&[String], usize)> {
        self.channels
            .get(channel_url)
            .map(|t| (t.names.as_slice(), self.dot))
    }

    pub fn any(&self) -> bool {
        !self.channels.is_empty()
    }

    /// Moves the dots on and forgets those gone quiet.
    pub fn tick(&mut self, now: Instant) {
        self.dot = (self.dot + 1) % 3;
        self.channels
            .retain(|_, t| now.saturating_duration_since(t.last) < STALE);
    }
}

pub fn line(names: &[String]) -> String {
    let names: Vec<&str> = names
        .iter()
        .map(|n| match n.trim() {
            "" => "Someone",
            n => n,
        })
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => format!("{one} is typing"),
        [a, b] => format!("{a} and {b} are typing"),
        [a, b, c] => format!("{a}, {b} and {c} are typing"),
        _ => "Several people are typing".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn says_who_is_typing_in_english() {
        assert_eq!(line(&names(&["Amy"])), "Amy is typing");
        assert_eq!(line(&names(&["Amy", "Ben"])), "Amy and Ben are typing");
        assert_eq!(
            line(&names(&["Amy", "Ben", "Cy"])),
            "Amy, Ben and Cy are typing"
        );
        assert_eq!(
            line(&names(&["A", "B", "C", "D"])),
            "Several people are typing"
        );
        assert_eq!(line(&names(&[""])), "Someone is typing");
        assert_eq!(line(&[]), "");
    }

    #[test]
    fn someone_quiet_for_a_while_has_stopped() {
        let t0 = Instant::now();
        let mut t = Typing::default();
        t.set("c".into(), names(&["Amy"]), t0);
        t.tick(t0 + STALE / 2);
        assert!(t.get("c").is_some());
        // Told again: kept.
        t.set("c".into(), names(&["Amy"]), t0 + STALE / 2);
        t.tick(t0 + STALE);
        assert!(t.get("c").is_some());
        t.tick(t0 + STALE / 2 + STALE);
        assert!(t.get("c").is_none());
        assert!(!t.any());
    }

    #[test]
    fn nobody_typing_clears_it() {
        let t0 = Instant::now();
        let mut t = Typing::default();
        t.set("c".into(), names(&["Amy"]), t0);
        t.set("c".into(), Vec::new(), t0);
        assert!(t.get("c").is_none());
        assert!(!t.any());
    }

    #[test]
    fn the_dots_light_up_in_turn() {
        let t0 = Instant::now();
        let mut t = Typing::default();
        t.set("c".into(), names(&["Amy"]), t0);
        let lit = |t: &Typing| t.get("c").map(|g| g.1);
        assert_eq!(lit(&t), Some(0));
        t.tick(t0);
        assert_eq!(lit(&t), Some(1));
        t.tick(t0);
        t.tick(t0);
        assert_eq!(lit(&t), Some(0));
    }
}
