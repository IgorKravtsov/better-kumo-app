//! The browser build updates with the page: there is nothing to install.

use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/IgorKravtsov/better-kumo-app/releases/latest";
pub const FIRST_CHECK: Duration = Duration::from_secs(20);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

pub struct Install;

impl Install {
    pub fn current() -> Self {
        Self
    }

    pub fn way(&self) -> Way {
        Way::Never
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Way {
    InApp,
    Command(&'static str),
    Download,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum UpdateState {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(String),
    Downloading {
        version: String,
        percent: u8,
    },
    Restarting(String),
    Failed(String),
}

pub async fn latest_version(_: kumo_core::http::HttpClient) -> Result<String, String> {
    Err("the browser build updates with the page".into())
}

pub fn is_newer(_: &str, _: &str) -> bool {
    false
}

pub async fn install(
    _: kumo_core::http::HttpClient,
    _: String,
    _: impl Fn(u8),
) -> Result<(), String> {
    Err("the browser build updates with the page".into())
}

pub fn relaunch() {}
