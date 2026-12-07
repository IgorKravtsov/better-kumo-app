//! When Kumo stops responding for [`STALL`], macOS's `sample` records every thread's stack to
//! `hangs/` in the data folder, so a freeze someone only heard (a frozen call stutters through
//! the speakers) can be traced to the lock or call it waits on. The window beats on every
//! message and on a one-second timer; a stall is a beat that stays away.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use web_time::Instant;

/// No beat for this long is a hang.
const STALL: Duration = Duration::from_secs(4);
/// At most one sample this often: a long freeze is one record.
const BETWEEN: Duration = Duration::from_secs(600);
/// How long `sample` watches.
const SAMPLE_SECS: &str = "3";
/// The heartbeat timer.
pub const BEAT: Duration = Duration::from_secs(1);

/// Milliseconds since [`start`] at the last beat.
static LAST: AtomicU64 = AtomicU64::new(0);
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    STARTED.get().map_or(0, |s| s.elapsed().as_millis() as u64)
}

/// The window is alive.
pub fn beat() {
    LAST.store(now_ms(), Ordering::Relaxed);
}

/// Starts the watcher (macOS, where `sample` comes with the system).
pub fn start() {
    if !cfg!(target_os = "macos") || STARTED.set(Instant::now()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kumo-hang-watch".into())
        .spawn(|| {
            let mut sampled: Option<Instant> = None;
            loop {
                std::thread::sleep(BEAT);
                let quiet =
                    Duration::from_millis(now_ms().saturating_sub(LAST.load(Ordering::Relaxed)));
                if quiet >= STALL && sampled.is_none_or(|at| at.elapsed() >= BETWEEN) {
                    sampled = Some(Instant::now());
                    record(quiet);
                }
            }
        });
}

fn record(quiet: Duration) {
    let dir = crate::paths::data_dir().join("hangs");
    let _ = std::fs::create_dir_all(&dir);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let file = dir.join(format!("hang-{stamp}.txt"));
    let done = std::process::Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg(SAMPLE_SECS)
        .arg("-mayDie")
        .arg("-file")
        .arg(&file)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    // After the sample: a freeze may hold stderr itself.
    eprintln!(
        "kumo: not responding for {:.1}s; threads sampled to {} ({done:?})",
        quiet.as_secs_f32(),
        file.display()
    );
}
