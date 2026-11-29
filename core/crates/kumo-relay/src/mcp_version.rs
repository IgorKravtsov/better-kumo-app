//! Spots an AI agent still running a kumo-mcp older than this Relay.
//!
//! The Relay and kumo-mcp ship in one bundle, but an agent keeps the kumo-mcp process it started
//! until the agent (or its MCP server) restarts. An old kumo-mcp reads `/v1/events` into the event
//! kinds it knew, so a newer kind can stall it. kumo-mcp names itself in its `User-Agent`
//! (`kumo-mcp/<version>`); builds from before that sent the shared `kumowatch/<version>`, and
//! nothing else built from this repository asks for `/v1/events`, so those count as kumo-mcp too.

use std::sync::Mutex;
use std::time::{Duration, Instant};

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

/// `None` when either version can't be read; an unreadable kumo-mcp version is treated as older.
fn older(version: &str, than: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        let core = v.split(['-', '+']).next()?;
        core.split('.').map(|n| n.parse().ok()).collect()
    };
    match (parse(version), parse(than)) {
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
            "kumo-mcp is out of date ({version}, Better Kumo {}). Restart your AI agent so it starts the new kumo-mcp.",
            self.relay_version
        )
    }
}

pub struct McpVersions {
    relay_version: String,
    quiet: Duration,
    stale: Mutex<Option<(String, Instant)>>,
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

    /// Records a kumo-mcp request. A current kumo-mcp clears the notice: it is most likely the
    /// restarted agent. If an old one keeps running beside it, its next request raises it again.
    pub fn saw(&self, user_agent: &str) {
        let Some(version) = from_user_agent(user_agent) else {
            return;
        };
        let Ok(mut stale) = self.stale.lock() else {
            return;
        };
        *stale = older(version, &self.relay_version).then(|| (version.into(), Instant::now()));
    }

    pub fn stale(&self) -> Option<StaleMcp> {
        let stale = self.stale.lock().ok()?;
        let (version, at) = stale.as_ref()?;
        (at.elapsed() < self.quiet).then(|| StaleMcp {
            version: version.clone(),
            relay_version: self.relay_version.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_kumo_mcp_from_its_user_agent_and_old_builds_from_the_shared_one() {
        assert_eq!(from_user_agent("kumo-mcp/0.2.20"), Some("0.2.20"));
        assert_eq!(from_user_agent("kumowatch/0.2.18"), Some("0.2.18"));
        assert_eq!(from_user_agent("kumo-mcp/"), Some(""));
        assert_eq!(from_user_agent("curl/8.7.1"), None);
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(older("0.2.9", "0.2.10"));
        assert!(older("0.2.18", "0.2.19"));
        assert!(!older("0.2.19", "0.2.19"));
        assert!(!older("0.3.0", "0.2.19"));
        assert!(!older("0.2.19-dev", "0.2.19"));
        assert!(older("", "0.2.19"));
        assert!(!older("0.2.19", "dev"));
    }

    #[test]
    fn an_old_kumo_mcp_raises_the_notice_and_a_current_one_clears_it() {
        let versions = McpVersions::new("0.2.19", QUIET);
        versions.saw("curl/8.7.1");
        versions.saw("kumo-mcp/0.2.19");
        assert_eq!(versions.stale(), None);
        versions.saw("kumowatch/0.2.18");
        let stale = versions.stale().unwrap();
        assert_eq!(
            stale.notice(),
            "kumo-mcp is out of date (0.2.18, Better Kumo 0.2.19). Restart your AI agent so it starts the new kumo-mcp."
        );
        versions.saw("kumo-mcp/0.2.19");
        assert_eq!(versions.stale(), None);
        versions.saw("kumo-mcp/");
        assert!(
            versions
                .stale()
                .unwrap()
                .notice()
                .contains("an unknown version")
        );
    }

    #[test]
    fn the_notice_ends_once_the_old_kumo_mcp_goes_quiet() {
        let versions = McpVersions::new("0.2.19", Duration::ZERO);
        versions.saw("kumo-mcp/0.2.18");
        assert_eq!(versions.stale(), None);
    }
}
