//! Who is typing in one conversation, from Sendbird's `TPST` / `TPEN`.

use std::collections::HashMap;

/// Clients repeat `TPST` while typing, so a typist silent this long has lost their `TPEN`.
pub const STALE_MS: u64 = 10_000;
/// A repeated `TPST` is passed on at most this often, enough for a listener's stale timer.
pub const REPEAT_MS: u64 = 3_000;
/// How often this client repeats its own `TPST` while you type.
pub const SEND_EVERY_MS: u64 = 1_000;

struct Typist {
    name: String,
    since_ms: u64,
    heard_ms: u64,
}

#[derive(Default)]
pub(super) struct Typists {
    users: HashMap<String, Typist>,
    told_ms: u64,
}

impl Typists {
    /// The names to tell listeners, when there is something to tell, and how long ago the
    /// latest of them was heard.
    pub fn heard(
        &mut self,
        user_id: &str,
        name: impl FnOnce() -> String,
        started: bool,
        now_ms: u64,
    ) -> Option<(Vec<String>, u64)> {
        let before = self.names();
        self.users
            .retain(|_, t| now_ms.saturating_sub(t.heard_ms) < STALE_MS);
        if started {
            self.users
                .entry(user_id.to_string())
                .and_modify(|t| t.heard_ms = now_ms)
                .or_insert_with(|| Typist {
                    name: name(),
                    since_ms: now_ms,
                    heard_ms: now_ms,
                });
        } else {
            self.users.remove(user_id);
        }
        let names = self.names();
        let repeat = started && now_ms.saturating_sub(self.told_ms) >= REPEAT_MS;
        let latest = self.users.values().map(|t| t.heard_ms).max();
        (names != before || repeat).then(|| {
            self.told_ms = now_ms;
            (names, latest.map_or(0, |at| now_ms.saturating_sub(at)))
        })
    }

    /// In the order they started typing, so the line does not reshuffle.
    fn names(&self) -> Vec<String> {
        let mut typists: Vec<_> = self.users.iter().collect();
        typists.sort_by(|(a_id, a), (b_id, b)| (a.since_ms, a_id).cmp(&(b.since_ms, b_id)));
        typists.into_iter().map(|(_, t)| t.name.clone()).collect()
    }
}

/// Whether this client says it again: "typing" at most once a second, "stopped" only after a
/// "typing".
pub fn should_send(last: Option<(bool, u64)>, typing: bool, now_ms: u64) -> bool {
    match last {
        Some((true, at)) if typing => now_ms.saturating_sub(at) >= SEND_EVERY_MS,
        Some((false, _)) | None => typing,
        Some((true, _)) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(t: &mut Typists, user: &str, started: bool, now: u64) -> Option<Vec<String>> {
        t.heard(user, || user.to_uppercase(), started, now)
            .map(|(names, _)| names)
    }

    #[test]
    fn typing_is_said_once_a_second_and_stopped_only_after_typing() {
        assert!(should_send(None, true, 0));
        assert!(!should_send(None, false, 0));
        assert!(!should_send(Some((true, 0)), true, SEND_EVERY_MS - 1));
        assert!(should_send(Some((true, 0)), true, SEND_EVERY_MS));
        assert!(should_send(Some((true, 0)), false, 1));
        assert!(!should_send(Some((false, 0)), false, 5_000));
        assert!(should_send(Some((false, 0)), true, 1));
    }

    #[test]
    fn says_how_long_ago_the_latest_typist_was_heard() {
        let mut t = Typists::default();
        heard(&mut t, "amy", true, 0);
        heard(&mut t, "ben", true, 1_000);
        assert_eq!(
            t.heard("ben", String::new, false, 8_000),
            Some((vec!["AMY".into()], 8_000))
        );
    }

    #[test]
    fn a_new_typist_is_told_at_once_and_repeats_only_now_and_then() {
        let mut t = Typists::default();
        assert_eq!(heard(&mut t, "amy", true, 1_000), Some(vec!["AMY".into()]));
        assert_eq!(heard(&mut t, "amy", true, 1_500), None);
        assert_eq!(heard(&mut t, "amy", true, 3_999), None);
        assert_eq!(heard(&mut t, "amy", true, 4_000), Some(vec!["AMY".into()]));
        assert_eq!(heard(&mut t, "amy", false, 4_100), Some(vec![]));
        assert_eq!(heard(&mut t, "amy", false, 4_200), None);
    }

    #[test]
    fn a_typist_whose_stop_was_lost_does_not_come_back_with_someone_else() {
        let mut t = Typists::default();
        heard(&mut t, "amy", true, 0);
        assert_eq!(
            heard(&mut t, "ben", true, STALE_MS + 1),
            Some(vec!["BEN".into()])
        );
    }

    #[test]
    fn typists_keep_the_order_they_started_in() {
        let mut t = Typists::default();
        heard(&mut t, "zed", true, 0);
        assert_eq!(
            heard(&mut t, "amy", true, 10),
            Some(vec!["ZED".into(), "AMY".into()])
        );
    }
}
