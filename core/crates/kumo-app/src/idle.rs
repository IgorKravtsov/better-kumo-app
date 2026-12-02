//! Away while nobody is at the computer, like the official app: after the chosen minutes
//! without keyboard, mouse or trackpad input anywhere on the system, Kumo sets the status to
//! Away with `setBy: "idle"`; on the next input it sets Available again. Only Available turns
//! into Away (Focusing and a chosen Away stay), and only an idle Away (set by Kumo, or shown as
//! `setBy: "idle"` in the census) turns back.
//!
//! System idle time: macOS and Windows as the Relay reads it (`kumo_relay::idle`: the HID idle
//! timer, `GetLastInputInfo`). Linux over D-Bus: GNOME's `org.gnome.Mutter.IdleMonitor`, else
//! `org.freedesktop.ScreenSaver.GetSessionIdleTime` (KDE and others). When neither answers,
//! the idle time is unknown and the status is left alone.

use kumo_core::ws::Availability;

/// How often Kumo reads the idle time.
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// The choices in Settings, in minutes; 0 is off.
pub const MINUTES: [u32; 5] = [0, 5, 10, 15, 30];

/// Seconds since the last input on this computer; `None` when the system can't tell.
pub async fn idle_seconds() -> Option<u64> {
    #[cfg(any(target_os = "macos", windows))]
    {
        kumo_relay::idle::idle_seconds()
    }
    #[cfg(not(any(target_os = "macos", windows, target_arch = "wasm32")))]
    {
        linux::idle_seconds().await
    }
    // The browser does not tell a page about input outside it.
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    GoAway,
    ComeBack,
}

/// What this computer's idle rule has done.
#[derive(Debug, Default)]
pub struct Idle {
    /// Kumo set Away because nobody was at this computer.
    pub away: bool,
    /// This computer has already gone Away in its current stretch without input. Another device
    /// of the user's (Kumo or the official app on a second computer) that sets Available again
    /// wins until someone touches this one; otherwise the two take turns every few seconds.
    spent: bool,
}

impl Idle {
    /// What to do after a reading. `shown_idle`: the census shows an idle Away (`setBy: "idle"`).
    pub fn step(
        &mut self,
        idle: Option<u64>,
        minutes: u32,
        availability: Option<Availability>,
        shown_idle: bool,
    ) -> Option<Step> {
        // Set Available (or anything else) elsewhere: a later Away is not this rule's.
        if availability != Some(Availability::Away) {
            self.away = false;
        }
        let step = step(idle, minutes, availability, self.away || shown_idle)
            .filter(|s| *s != Step::GoAway || !self.spent);
        if let Some(idle) = idle
            && idle < u64::from(minutes) * 60
        {
            self.spent = false;
        }
        match step {
            Some(Step::GoAway) => {
                self.away = true;
                self.spent = true;
            }
            Some(Step::ComeBack) => self.away = false,
            None => {}
        }
        step
    }
}

/// What to do after a reading. `idle_away`: the current Away is an idle one.
pub fn step(
    idle: Option<u64>,
    minutes: u32,
    availability: Option<Availability>,
    idle_away: bool,
) -> Option<Step> {
    let idle = idle?;
    if minutes == 0 {
        return None;
    }
    match availability? {
        Availability::Available if idle >= u64::from(minutes) * 60 => Some(Step::GoAway),
        Availability::Away if idle_away && idle < CHECK_EVERY.as_secs() => Some(Step::ComeBack),
        _ => None,
    }
}

#[cfg(not(any(target_os = "macos", windows, target_arch = "wasm32")))]
mod linux {
    use std::time::Duration;

    pub async fn idle_seconds() -> Option<u64> {
        let conn = zbus::Connection::session().await.ok()?;
        let call = |dest, path, iface, method| {
            let conn = conn.clone();
            async move {
                let reply = tokio::time::timeout(
                    Duration::from_secs(2),
                    conn.call_method(Some(dest), path, Some(iface), method, &()),
                )
                .await
                .ok()?
                .ok()?;
                Some(reply)
            }
        };
        if let Some(reply) = call(
            "org.gnome.Mutter.IdleMonitor",
            "/org/gnome/Mutter/IdleMonitor/Core",
            "org.gnome.Mutter.IdleMonitor",
            "GetIdletime",
        )
        .await
            && let Ok(ms) = reply.body().deserialize::<u64>()
        {
            return Some(ms / 1000);
        }
        let reply = call(
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
            "GetSessionIdleTime",
        )
        .await?;
        reply
            .body()
            .deserialize::<u32>()
            .ok()
            .map(|ms| u64::from(ms) / 1000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Availability::*;

    #[test]
    fn available_turns_away_after_the_chosen_minutes() {
        assert_eq!(step(Some(599), 10, Some(Available), false), None);
        assert_eq!(
            step(Some(600), 10, Some(Available), false),
            Some(Step::GoAway)
        );
        // Off, unknown idle time, or not in the office: nothing.
        assert_eq!(step(Some(9999), 0, Some(Available), false), None);
        assert_eq!(step(None, 10, Some(Available), false), None);
        assert_eq!(step(Some(9999), 10, None, false), None);
    }

    #[test]
    fn focusing_and_a_chosen_away_are_left_alone() {
        assert_eq!(step(Some(9999), 10, Some(Focusing), false), None);
        assert_eq!(step(Some(0), 10, Some(Away), false), None);
        assert_eq!(step(Some(9999), 10, Some(Away), true), None);
    }

    #[test]
    fn another_device_setting_available_wins_until_this_computer_is_used() {
        let mut idle = Idle::default();
        assert_eq!(
            idle.step(Some(700), 10, Some(Available), false),
            Some(Step::GoAway)
        );
        // The user's other computer set Available; this one is still untouched.
        assert_eq!(idle.step(Some(715), 10, Some(Available), false), None);
        assert_eq!(idle.step(Some(9000), 10, Some(Available), false), None);
        // Someone used this computer, then left it again: Away once more.
        assert_eq!(idle.step(Some(2), 10, Some(Available), false), None);
        assert_eq!(
            idle.step(Some(600), 10, Some(Available), false),
            Some(Step::GoAway)
        );
    }

    #[test]
    fn an_idle_away_comes_back_on_input() {
        assert_eq!(step(Some(3), 10, Some(Away), true), Some(Step::ComeBack));
        assert_eq!(step(Some(20), 10, Some(Away), true), None);
    }
}
