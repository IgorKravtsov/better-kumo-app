//! Network quality as the official web client judges it (`WebSocketProvider-BEBMJbmZ.js`,
//! read 2026-12-01): every 2 s it reads the call's packet loss, keeps a running average per
//! direction (`avg · 0.2 + latest · 0.8`, starting at 2 %), and calls the connection bad above
//! 5 % and weak above 2 %. It tells the office with `setNetworkThreshold` (`good`, `low`,
//! `very-low`), and everyone's name plate shows "Slow connection" or "Poor connection".

use std::fmt;

/// How often the official client samples the call's stats.
pub const NETWORK_SAMPLE_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

const WEAK: f64 = 0.02;
const BAD: f64 = 0.05;
const KEEP: f64 = 0.2;
const LATEST: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkQuality {
    #[default]
    Good,
    /// Daily's `warning`: "Slow connection".
    Low,
    /// Daily's `bad`: "Poor connection".
    VeryLow,
}

impl NetworkQuality {
    /// The value of `setNetworkThreshold` and of an entity's `networkThreshold`.
    pub fn wire(self) -> &'static str {
        match self {
            NetworkQuality::Good => "good",
            NetworkQuality::Low => "low",
            NetworkQuality::VeryLow => "very-low",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "good" => Some(NetworkQuality::Good),
            "low" => Some(NetworkQuality::Low),
            "very-low" => Some(NetworkQuality::VeryLow),
            _ => None,
        }
    }

    /// The name plate's words, as the official app writes them; none when the line is fine.
    pub fn label(self) -> Option<&'static str> {
        match self {
            NetworkQuality::Good => None,
            NetworkQuality::Low => Some("Slow connection"),
            NetworkQuality::VeryLow => Some("Poor connection"),
        }
    }
}

impl fmt::Display for NetworkQuality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.wire())
    }
}

/// Cumulative RTP counters of a call (WebRTC's `inbound-rtp`, `outbound-rtp` and
/// `remote-inbound-rtp` stats summed over the call's streams).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketCounts {
    pub received: u64,
    /// Lost on the way to us (may go negative with duplicates, as in WebRTC).
    pub lost: i64,
    pub sent: u64,
    /// Lost on the way from us, as the far end reports it.
    pub remote_lost: i64,
}

/// Turns counter samples into [`NetworkQuality`].
#[derive(Debug, Clone, Default)]
pub struct NetworkMeter {
    last: Option<PacketCounts>,
    recv: Option<f64>,
    send: Option<f64>,
}

impl NetworkMeter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds the counters read now; the first sample only sets the baseline.
    pub fn sample(&mut self, now: PacketCounts) -> NetworkQuality {
        if let Some(last) = self.last.replace(now) {
            let lost = (now.lost - last.lost).max(0) as f64;
            let got = now.received.saturating_sub(last.received) as f64;
            if lost + got > 0.0 {
                average(&mut self.recv, lost / (lost + got));
            }
            let sent = now.sent.saturating_sub(last.sent) as f64;
            let remote_lost = (now.remote_lost - last.remote_lost).max(0) as f64;
            if sent > 0.0 {
                average(&mut self.send, (remote_lost / sent).min(1.0));
            }
        }
        self.quality()
    }

    pub fn quality(&self) -> NetworkQuality {
        let worst = self.recv.unwrap_or(0.0).max(self.send.unwrap_or(0.0));
        if worst > BAD {
            NetworkQuality::VeryLow
        } else if worst > WEAK {
            NetworkQuality::Low
        } else {
            NetworkQuality::Good
        }
    }
}

/// The web client's running average: the first reading counts as 2 %.
fn average(avg: &mut Option<f64>, latest: f64) {
    *avg = Some(match *avg {
        Some(a) => a * KEEP + latest * LATEST,
        None => WEAK,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(received: u64, lost: i64, sent: u64, remote_lost: i64) -> PacketCounts {
        PacketCounts {
            received,
            lost,
            sent,
            remote_lost,
        }
    }

    #[test]
    fn a_clean_line_is_good() {
        let mut m = NetworkMeter::new();
        assert_eq!(m.sample(counts(0, 0, 0, 0)), NetworkQuality::Good);
        for i in 1..5 {
            assert_eq!(
                m.sample(counts(100 * i, 0, 100 * i, 0)),
                NetworkQuality::Good
            );
        }
    }

    #[test]
    fn loss_turns_it_low_then_very_low_and_back() {
        let mut m = NetworkMeter::new();
        m.sample(counts(0, 0, 0, 0));
        // First reading counts as 2 %: not above the threshold yet.
        assert_eq!(m.sample(counts(97, 3, 0, 0)), NetworkQuality::Good);
        // 3 % lost: 0.02·0.2 + 0.03·0.8 = 2.8 %.
        assert_eq!(m.sample(counts(194, 6, 0, 0)), NetworkQuality::Low);
        // 10 % lost: 0.028·0.2 + 0.1·0.8 = 8.6 %.
        assert_eq!(m.sample(counts(284, 16, 0, 0)), NetworkQuality::VeryLow);
        // Clean again: 0.0856·0.2 = 1.7 %.
        assert_eq!(m.sample(counts(384, 16, 0, 0)), NetworkQuality::Good);
    }

    #[test]
    fn what_we_send_counts_too() {
        let mut m = NetworkMeter::new();
        m.sample(counts(0, 0, 0, 0));
        m.sample(counts(100, 0, 100, 10));
        assert_eq!(m.sample(counts(200, 0, 200, 20)), NetworkQuality::VeryLow);
    }

    #[test]
    fn wire_names() {
        for q in [
            NetworkQuality::Good,
            NetworkQuality::Low,
            NetworkQuality::VeryLow,
        ] {
            assert_eq!(NetworkQuality::parse(q.wire()), Some(q));
        }
        assert_eq!(NetworkQuality::Low.label(), Some("Slow connection"));
        assert_eq!(NetworkQuality::Good.label(), None);
    }
}
