//! The browser build: Better Kumo's Relay is a local server (phones, AI agents, webhooks)
//! and runs only in the desktop app. Settings says so.

use std::path::PathBuf;

/// What Settings reads of the Relay's status (`kumo_relay::RelayStatus` natively).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayStatus {
    pub phones: usize,
    pub ntfy: bool,
    pub chat_online: bool,
}

pub fn better_kumo_running() -> bool {
    false
}

pub fn quit_better_kumo() -> usize {
    0
}

#[allow(dead_code)]
pub fn relay_config_path() -> PathBuf {
    PathBuf::new()
}

#[derive(Default)]
pub struct Bundled {}

impl Bundled {
    pub fn stop(&self) {}

    pub fn status(&self) -> Option<RelayStatus> {
        None
    }

    pub fn error(&self) -> Option<String> {
        Some("Phones and AI agents connect through the desktop app (Kumo for macOS, Windows or Linux).".into())
    }

    pub fn settings_url(&self) -> Option<String> {
        None
    }

    pub fn local_recording(&self) -> Option<crate::present::LocalRecording> {
        None
    }

    pub fn start_local_recording(&self) -> Result<(), String> {
        Err("Local recording runs in the desktop app".into())
    }

    pub fn stop_local_recording(&self) -> Result<(), String> {
        Err("Local recording runs in the desktop app".into())
    }

    #[allow(dead_code)]
    pub fn running(&self) -> bool {
        false
    }
}

pub fn start_at_login() -> bool {
    false
}

pub fn set_start_at_login(_: bool) -> Result<(), String> {
    Err("a web page cannot start at login".into())
}
