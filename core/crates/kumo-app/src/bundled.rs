//! Better Kumo inside Kumo: the Relay (phones: notifications over ntfy / APNs, pairing; AI
//! agents over MCP; webhooks; the Settings page) runs in this process, so the tray app is not
//! needed. It shares `~/.config/kumowatch/relay.toml` with Better Kumo, so phones and agents
//! set up there keep working. Kumo is the Kumospace client itself, so the Relay's Desktop
//! bridge (the phone's Desktop screen) reads and drives Kumo directly (`bridge::KumoPage`)
//! instead of the official app over DevTools.
//!
//! Both apps cannot hold the Relay's port at once, and both would show the user in the office;
//! Kumo warns while Better Kumo runs and offers to quit it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, WindowsEnableMode};
use kumo_relay::{Relay, RelayStatus};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

/// Process names of the Better Kumo tray app on each system.
const BETTER_KUMO: [&str; 3] = ["better-kumo", "Better Kumo", "better-kumo.exe"];

fn processes() -> Option<System> {
    System::new_with_specifics(RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()))
        .ok()
}

fn is_better_kumo(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    BETTER_KUMO.iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// Is the Better Kumo tray app running?
pub fn better_kumo_running() -> bool {
    let Some(mut sys) = processes() else {
        return false;
    };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes().values().any(|p| is_better_kumo(p.name()))
}

/// Asks every Better Kumo process to quit; returns how many were asked.
pub fn quit_better_kumo() -> usize {
    let Some(mut sys) = processes() else {
        return 0;
    };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes()
        .values()
        .filter(|p| is_better_kumo(p.name()))
        .filter(|p| {
            p.kill_with(sysinfo::Signal::Term)
                .unwrap_or_else(|| p.kill())
        })
        .count()
}

pub fn relay_config_path() -> PathBuf {
    kumo_relay::config::default_config_path()
}

#[derive(Default)]
pub struct Bundled {
    relay: Mutex<Option<Arc<Relay>>>,
    error: Mutex<Option<String>>,
}

impl Bundled {
    pub fn set_relay(&self, relay: Arc<Relay>) {
        if let Ok(mut r) = self.relay.lock() {
            *r = Some(relay);
        }
    }

    pub fn set_error(&self, e: String) {
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(e);
        }
    }

    pub fn status(&self) -> Option<RelayStatus> {
        self.relay.lock().ok()?.as_ref().map(|r| r.status())
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok()?.clone()
    }

    /// The Relay's own pages, served on loopback (Settings, pairing).
    pub fn settings_url(&self) -> Option<String> {
        let relay = self.relay.lock().ok()?.clone()?;
        let port = relay.config()?.port();
        Some(format!("http://127.0.0.1:{port}/settings"))
    }

    pub fn running(&self) -> bool {
        self.relay.lock().is_ok_and(|r| r.is_some())
    }
}

/// Start at login, for Kumo itself.
pub fn autostart() -> Option<AutoLaunch> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    let exe = if cfg!(windows) {
        format!("\"{exe}\"")
    } else {
        exe.into_owned()
    };
    AutoLaunchBuilder::new()
        .set_app_name("kumo")
        .set_app_path(&exe)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()
        .ok()
}

pub fn start_at_login() -> bool {
    autostart().is_some_and(|a| a.is_enabled().unwrap_or(false))
}

pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let a = autostart().ok_or("start at login is not available here")?;
    if on { a.enable() } else { a.disable() }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_better_kumo_by_process_name() {
        assert!(is_better_kumo(std::ffi::OsStr::new("better-kumo")));
        assert!(is_better_kumo(std::ffi::OsStr::new("Better Kumo")));
        assert!(is_better_kumo(std::ffi::OsStr::new("BETTER-KUMO.EXE")));
        assert!(!is_better_kumo(std::ffi::OsStr::new("kumo")));
        assert!(!is_better_kumo(std::ffi::OsStr::new("Kumospace")));
    }
}
