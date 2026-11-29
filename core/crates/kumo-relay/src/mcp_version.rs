//! Spots an AI agent still running a kumo-mcp older than this Relay.
//!
//! The Relay and kumo-mcp ship in one bundle, but an agent keeps the kumo-mcp process it started
//! until the agent (or its MCP server) restarts, and `kumo-mcp serve-http` runs on its own until
//! restarted. An old kumo-mcp reads `/v1/events` into the event kinds it knew, so a newer kind can
//! stall it. kumo-mcp names itself in its `User-Agent` (`kumo-mcp/<version>`); builds from before
//! that sent the shared `kumowatch/<version>`, and nothing else built from this repository asks for
//! `/v1/events`, so those count as kumo-mcp too.
//!
//! Wall-clock time, because `Instant` stops while the computer sleeps (macOS and Linux) and would
//! keep the notice up past its time; `Instant` only stands in when the clock was set back.

use std::cmp::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

pub const USER_AGENT_PREFIX: &str = "kumo-mcp/";
const LEGACY_USER_AGENT_PREFIX: &str = "kumowatch/";

/// An old kumo-mcp silent this long has probably exited with its agent.
pub const QUIET: Duration = Duration::from_secs(10 * 60);

/// The kumo-mcp version a request to `/v1/events` came from, if it came from kumo-mcp.
pub fn from_user_agent(user_agent: &str) -> Option<&str> {
    let user_agent = user_agent.trim();
    user_agent
        .strip_prefix(USER_AGENT_PREFIX)
        .or_else(|| user_agent.strip_prefix(LEGACY_USER_AGENT_PREFIX))
        .map(|rest| rest.split_whitespace().next().unwrap_or_default())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    // Numeric identifiers rank below alphanumeric ones (SemVer 11.4.3); the variant order does it.
    Number(u64),
    Text(String),
}

/// A SemVer version, enough to order two of them. Build metadata is dropped: it has no precedence.
#[derive(Debug, PartialEq, Eq)]
struct Version {
    core: [u64; 3],
    pre: Vec<Identifier>,
}

fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let text = text
            .split_once('+')
            .map_or(text, |(version, _build)| version);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut parts = core.split('.');
        let core = [
            number(parts.next()?)?,
            number(parts.next()?)?,
            number(parts.next()?)?,
        ];
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        None
                    } else if let Some(n) = number(id) {
                        Some(Identifier::Number(n))
                    } else {
                        Some(Identifier::Text(id.into()))
                    }
                })
                .collect::<Option<_>>()?,
        };
        Some(Self { core, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| {
            // A release outranks its prereleases; prereleases compare identifier by identifier.
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `false` when the Relay's own version can't be read; an unreadable kumo-mcp version counts as older.
fn older(version: &str, than: &str) -> bool {
    match (Version::parse(version), Version::parse(than)) {
        (Some(version), Some(than)) => version < than,
        (None, Some(_)) => true,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleMcp {
    /// What the old kumo-mcp called itself; empty when it sent no readable version.
    pub version: String,
    pub relay_version: String,
}

impl StaleMcp {
    pub fn notice(&self) -> String {
        let version = if self.version.is_empty() {
            "an unknown version"
        } else {
            &self.version
        };
        format!(
            "kumo-mcp is out of date ({version}, Better Kumo {}). Restart your AI agent if it starts kumo-mcp, or restart the standalone kumo-mcp server if you use it over HTTP (kumo-mcp serve-http).",
            self.relay_version
        )
    }
}

struct Seen {
    version: String,
    wall: SystemTime,
    monotonic: Instant,
}

impl Seen {
    fn age(&self, wall: SystemTime, monotonic: Instant) -> Duration {
        wall.duration_since(self.wall)
            .unwrap_or_else(|_| monotonic.saturating_duration_since(self.monotonic))
    }
}

pub struct McpVersions {
    relay_version: String,
    quiet: Duration,
    stale: Mutex<Option<Seen>>,
}

impl Default for McpVersions {
    fn default() -> Self {
        Self::new(env!("CARGO_PKG_VERSION"), QUIET)
    }
}

impl McpVersions {
    pub fn new(relay_version: &str, quiet: Duration) -> Self {
        Self {
            relay_version: relay_version.into(),
            quiet,
            stale: Mutex::new(None),
        }
    }

    pub fn saw(&self, user_agent: &str) {
        self.saw_at(user_agent, SystemTime::now(), Instant::now());
    }

    /// Records a kumo-mcp request. A current kumo-mcp leaves the notice alone: an old one may
    /// still run beside it (another agent, or a `serve-http` server), so only the old one going
    /// quiet ends it.
    fn saw_at(&self, user_agent: &str, wall: SystemTime, monotonic: Instant) {
        let Some(version) = from_user_agent(user_agent) else {
            return;
        };
        if !older(version, &self.relay_version) {
            return;
        }
        // Unreadable versions show as unknown, not as sent: a client's claim stays out of the UI.
        let version = if Version::parse(version).is_some() {
            version.into()
        } else {
            String::new()
        };
        if let Ok(mut stale) = self.stale.lock() {
            *stale = Some(Seen {
                version,
                wall,
                monotonic,
            });
        }
    }

    pub fn stale(&self) -> Option<StaleMcp> {
        self.stale_at(SystemTime::now(), Instant::now())
    }

    fn stale_at(&self, wall: SystemTime, monotonic: Instant) -> Option<StaleMcp> {
        let stale = self.stale.lock().ok()?;
        let seen = stale.as_ref()?;
        (seen.age(wall, monotonic) < self.quiet).then(|| StaleMcp {
            version: seen.version.clone(),
            relay_version: self.relay_version.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn reads_kumo_mcp_from_its_user_agent_and_old_builds_from_the_shared_one() {
        assert_eq!(from_user_agent("kumo-mcp/0.2.20"), Some("0.2.20"));
        assert_eq!(from_user_agent("kumowatch/0.2.18"), Some("0.2.18"));
        assert_eq!(from_user_agent("kumo-mcp/"), Some(""));
        assert_eq!(from_user_agent("curl/8.7.1"), None);
    }

    #[test]
    fn compares_versions_by_semver_precedence() {
        assert!(older("0.2.9", "0.2.10"));
        assert!(older("0.2.18", "0.2.19"));
        assert!(!older("0.2.19", "0.2.19"));
        assert!(!older("0.3.0", "0.2.19"));
        assert!(!older("0.2.19+build.5", "0.2.19"));
        assert!(!older("0.2.19", "0.2.19+build.5"));
        assert!(older("", "0.2.19"));
        assert!(older("not-a-version", "0.2.19"));
        assert!(!older("0.2.19", "dev"));
    }

    #[test]
    fn a_prerelease_is_older_than_its_release() {
        assert!(older("0.2.19-dev", "0.2.19"));
        assert!(older("0.2.19-rc.1", "0.2.19"));
        assert!(!older("0.2.19", "0.2.19-rc.1"));
        assert!(!older("0.2.19-rc.1", "0.2.18"));
        // The SemVer spec's own example order.
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in order.windows(2) {
            assert!(older(pair[0], pair[1]), "{} < {}", pair[0], pair[1]);
            assert!(!older(pair[1], pair[0]), "{} > {}", pair[1], pair[0]);
        }
    }

    #[test]
    fn reads_only_well_formed_versions() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a..b",
            "1.2.3-a_b",
            "v1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(Version::parse("1.2.3-alpha-1.0+exp.sha").is_some());
    }

    #[test]
    fn an_old_kumo_mcp_raises_the_notice() {
        let versions = McpVersions::new("0.2.19", QUIET);
        versions.saw("curl/8.7.1");
        versions.saw("kumo-mcp/0.2.19");
        assert_eq!(versions.stale(), None);
        versions.saw("kumowatch/0.2.18");
        let stale = versions.stale().unwrap();
        assert_eq!(stale.version, "0.2.18");
        assert_eq!(
            stale.notice(),
            "kumo-mcp is out of date (0.2.18, Better Kumo 0.2.19). Restart your AI agent if it starts kumo-mcp, or restart the standalone kumo-mcp server if you use it over HTTP (kumo-mcp serve-http)."
        );
    }

    #[test]
    fn malformed_and_empty_versions_show_as_unknown() {
        for agent in ["kumo-mcp/", "kumo-mcp/not-a-version", "kumowatch/<b>1</b>"] {
            let versions = McpVersions::new("0.2.19", QUIET);
            versions.saw(agent);
            let stale = versions.stale().unwrap();
            assert_eq!(stale.version, "", "{agent}");
            assert!(stale.notice().contains("an unknown version"), "{agent}");
        }
    }

    #[test]
    fn a_current_kumo_mcp_does_not_clear_an_old_one_still_asking() {
        let versions = McpVersions::new("0.2.19", QUIET);
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let at = |m: u32| (wall + MINUTE * m, mono + MINUTE * m);

        let (w, m) = at(0);
        versions.saw_at("kumo-mcp/0.2.18", w, m);
        let (w, m) = at(1);
        versions.saw_at("kumo-mcp/0.2.19", w, m);
        assert!(versions.stale_at(w, m).is_some());
        let (w, m) = at(5);
        versions.saw_at("kumo-mcp/0.2.18", w, m);
        let (w, m) = at(6);
        versions.saw_at("kumo-mcp/0.2.19", w, m);
        assert!(versions.stale_at(w, m).is_some());
        // Ten minutes past the old one's last request, current requests or not.
        let (w, m) = at(14);
        versions.saw_at("kumo-mcp/0.2.19", w, m);
        assert!(versions.stale_at(w, m).is_some());
        let (w, m) = at(15);
        assert_eq!(versions.stale_at(w, m), None);
    }

    #[test]
    fn the_notice_ends_once_the_old_kumo_mcp_goes_quiet() {
        let versions = McpVersions::new("0.2.19", Duration::ZERO);
        versions.saw("kumo-mcp/0.2.18");
        assert_eq!(versions.stale(), None);
    }

    #[test]
    fn time_asleep_counts_and_a_clock_set_back_falls_back_to_the_monotonic_one() {
        let versions = McpVersions::new("0.2.19", QUIET);
        let (wall, mono) = (SystemTime::now(), Instant::now());
        versions.saw_at("kumo-mcp/0.2.18", wall, mono);
        // Asleep for an hour: the wall clock moved, the monotonic one barely did.
        assert_eq!(
            versions.stale_at(wall + MINUTE * 60, mono + Duration::from_secs(1)),
            None
        );
        // The clock was set back a day: by the monotonic clock it ends ten minutes on.
        let back = wall - MINUTE * 60 * 24;
        assert!(versions.stale_at(back, mono + MINUTE * 9).is_some());
        assert_eq!(versions.stale_at(back, mono + MINUTE * 11), None);
    }
}
