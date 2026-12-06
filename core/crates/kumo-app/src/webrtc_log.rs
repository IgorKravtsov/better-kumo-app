//! With `DAILY_SFU_TRACE` set, libwebrtc's warnings and errors, and its notes about audio
//! devices, go to stderr: the call's media problems (a microphone that records nothing) show
//! only there.
//!
//! With `KUMO_MEM_LOG` set, iced's image atlas reports its size whenever it changes: the atlas
//! is one texture of 2048×2048 pages (16 MB each); it grows on demand and lets the empty pages
//! at its end go (`core/vendor/README.md`).

use std::sync::atomic::{AtomicUsize, Ordering};

struct Stderr;

const ATLAS: &str = "iced_wgpu::image::atlas";

fn webrtc() -> bool {
    std::env::var_os("DAILY_SFU_TRACE").is_some()
}

fn mem() -> bool {
    std::env::var_os("KUMO_MEM_LOG").is_some()
}

static WEBRTC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static MEM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
/// The atlas's page count last reported (`usize::MAX`: none yet).
static ATLAS_PAGES: AtomicUsize = AtomicUsize::new(usize::MAX);

impl log::Log for Stderr {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        meta.level() <= log::Level::Debug
            && ((meta.target() == "libwebrtc" && *WEBRTC.get_or_init(webrtc))
                || (meta.target() == ATLAS && *MEM.get_or_init(mem)))
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if record.target() == ATLAS {
            atlas(record);
            return;
        }
        let text = record.args().to_string();
        if record.level() <= log::Level::Warn || about_audio(&text) {
            eprintln!("libwebrtc {}: {}", record.level(), text.trim_end());
        }
    }

    fn flush(&self) {}
}

/// "Atlas layers: N (busy: B, allocations: A)", printed when N changes.
fn atlas(record: &log::Record) {
    let text = record.args().to_string();
    let Some(rest) = text.strip_prefix("Atlas layers: ") else {
        return;
    };
    let pages: usize = rest
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    if ATLAS_PAGES.swap(pages, Ordering::Relaxed) != pages {
        eprintln!("mem: image atlas {text} = {} MB of GPU memory", pages * 16);
    }
}

fn about_audio(text: &str) -> bool {
    ["udio", "ecord", "icrophone", "AUHAL", "ADM", "Adm"]
        .iter()
        .any(|w| text.contains(w))
}

static LOGGER: Stderr = Stderr;

pub fn install() {
    if (webrtc() || mem()) && log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
}
