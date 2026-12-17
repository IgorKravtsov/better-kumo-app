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
    run: Mutex<Option<Run>>,
    /// A Relay asked to stop; the next one waits for it to let go of the port and relay.toml.
    stopping: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Which run may still report: a stopped one's late status or error must not show.
    generation: std::sync::atomic::AtomicU64,
}

/// The running (or starting) Relay, and whom it was started for: its phones may only ever see
/// that account in that space.
pub struct Run {
    pub space: String,
    pub uid: String,
    pub stop: tokio::sync::oneshot::Sender<()>,
    pub task: tokio::task::JoinHandle<()>,
}

impl Bundled {
    /// Whether a Relay runs or is starting for this space and account.
    pub fn runs_for(&self, space: &str, uid: &str) -> bool {
        self.run.lock().is_ok_and(|r| {
            r.as_ref()
                .is_some_and(|r| r.space.eq_ignore_ascii_case(space) && r.uid == uid)
        })
    }

    /// The number the next run reports under; every newer start or stop silences older runs.
    pub fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    /// Which run is current: a new one (another space or account) has a new number.
    pub fn run(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn current(&self, generation: u64) -> bool {
        self.generation.load(std::sync::atomic::Ordering::SeqCst) == generation
    }

    pub fn started(&self, run: Run) {
        if let Ok(mut slot) = self.run.lock() {
            *slot = Some(run);
        }
    }

    /// Asks the Relay to stop (sign-out, another space or account); it does not wait.
    pub fn stop(&self) {
        self.next_generation();
        let run = self.run.lock().ok().and_then(|mut r| r.take());
        if let Some(run) = run {
            let _ = run.stop.send(());
            if let Ok(mut stopping) = self.stopping.lock() {
                *stopping = Some(run.task);
            }
        }
        if let Ok(mut r) = self.relay.lock() {
            *r = None;
        }
        if let Ok(mut e) = self.error.lock() {
            *e = None;
        }
    }

    /// The Relay last asked to stop, for the next one to wait for.
    pub fn take_stopping(&self) -> Option<tokio::task::JoinHandle<()>> {
        self.stopping.lock().ok()?.take()
    }

    pub fn clear_relay(&self, generation: u64) {
        if self.current(generation)
            && let Ok(mut r) = self.relay.lock()
        {
            *r = None;
        }
    }

    pub fn set_relay(&self, generation: u64, relay: Arc<Relay>) {
        if !self.current(generation) {
            return;
        }
        if let Ok(mut r) = self.relay.lock() {
            *r = Some(relay);
        }
        if let Ok(mut e) = self.error.lock() {
            *e = None;
        }
    }

    pub fn run_failed(&self, generation: u64, e: String) {
        if self.current(generation) {
            self.set_error(e);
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

    pub fn relay(&self) -> Option<Arc<Relay>> {
        self.relay.lock().ok()?.clone()
    }

    /// The meetings recorder (Better Kumo's local recording); `None` without a running Relay.
    pub fn local_recording(&self) -> Option<crate::present::LocalRecording> {
        let relay = self.relay()?;
        let status = relay.meetings()?;
        Some(local_recording(&status, relay.meetings_auto_start()))
    }

    /// Starts a local recording now, as the Relay's Settings → Meetings does.
    pub fn start_local_recording(&self) -> Result<(), String> {
        let relay = self.relay().ok_or(NOT_RUNNING)?;
        relay.start_meeting_now().map_err(|e| format!("{e:#}"))
    }

    pub fn stop_local_recording(&self) -> Result<(), String> {
        let relay = self.relay().ok_or(NOT_RUNNING)?;
        relay.stop_meeting_now();
        Ok(())
    }

    pub fn local_action(&self, action: crate::present::LocalAction) -> Result<(), String> {
        use crate::present::LocalAction;
        let relay = self.relay().ok_or(NOT_RUNNING)?;
        match action {
            LocalAction::Pause => relay.pause_meeting_recording(),
            LocalAction::Continue => relay.resume_meeting_recording(),
            LocalAction::Note(text) => relay.add_meeting_note(&text),
            LocalAction::PauseTranscription => relay.pause_transcription(),
            LocalAction::ResumeTranscription => relay.resume_transcription(),
        }
        .map_err(|e| format!("{e:#}"))
    }
}

pub const NOT_RUNNING: &str = "Phones and agents (the bundled Relay) are not running";

/// The meetings service's status as the dock's Record shows it.
fn local_recording(
    status: &kumo_meetings::MeetingsStatus,
    auto_start: bool,
) -> crate::present::LocalRecording {
    use crate::present::LocalPhase;
    use kumo_meetings::{Activity, ModuleState};
    let phase = match &status.activity {
        Activity::NeedsModule => LocalPhase::NoModule {
            installing: match status.module {
                ModuleState::Installing { percent, .. } => Some(percent),
                _ => None,
            },
        },
        Activity::Off => LocalPhase::Off,
        Activity::Unavailable => LocalPhase::Unavailable,
        Activity::NotInCall => LocalPhase::NotInCall,
        Activity::Listening => LocalPhase::Listening,
        Activity::Waiting { seconds_left, .. } => LocalPhase::Waiting {
            seconds_left: *seconds_left,
        },
        Activity::Recording { since_ms, .. } => LocalPhase::Recording {
            since_ms: *since_ms,
        },
        Activity::Paused {
            since_ms,
            paused_ms,
        } => LocalPhase::Paused {
            since_ms: *since_ms,
            paused_ms: *paused_ms,
        },
    };
    crate::present::LocalRecording {
        phase,
        auto_start,
        transcribing: status.transcribing,
        transcription: status
            .transcription
            .busy()
            .then(|| status.transcription.line()),
        transcription_paused: matches!(
            status.transcription,
            kumo_meetings::Transcription::Paused { .. }
        ),
        model_download: status.model_download,
        problem: status.problem.clone(),
    }
}

/// Start at login, for Kumo itself.
pub fn autostart() -> Option<AutoLaunch> {
    autostart_for(&std::env::current_exe().ok()?)
}

fn autostart_for(exe: &std::path::Path) -> Option<AutoLaunch> {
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

/// macOS: start at login names the executable's path, which a renamed bundle (or a Homebrew
/// upgrade to the new name) leaves behind; point it at `exe` once nothing is at that path.
#[cfg(target_os = "macos")]
pub fn repair_start_at_login(exe: &std::path::Path) {
    let Some(agent) = std::env::var_os("HOME")
        .map(|home| std::path::Path::new(&home).join("Library/LaunchAgents/kumo.plist"))
    else {
        return;
    };
    let Ok(plist) = std::fs::read_to_string(&agent) else {
        return;
    };
    if !points_nowhere(&plist) {
        return;
    }
    if let Some(Err(e)) = autostart_for(exe).map(|a| a.enable()) {
        eprintln!("kumo: start at login still starts a missing app: {e}");
    }
}

/// Whether the LaunchAgent's program (its first absolute path) is gone.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn points_nowhere(plist: &str) -> bool {
    plist
        .split("<string>")
        .filter_map(|s| s.split_once("</string>").map(|(v, _)| v))
        .find(|v| v.starts_with('/'))
        .is_some_and(|program| !std::path::Path::new(program).exists())
}

pub fn set_start_at_login(on: bool) -> Result<(), String> {
    let a = autostart().ok_or("start at login is not available here")?;
    if on { a.enable() } else { a.disable() }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_launch_agent_for_a_moved_app_points_nowhere() {
        let plist =
            |p: &str| format!("<key>ProgramArguments</key><array><string>{p}</string></array>");
        assert!(points_nowhere(&plist(
            "/nowhere/Kumo.app/Contents/MacOS/kumo"
        )));
        assert!(!points_nowhere(&plist("/bin/sh")));
        assert!(!points_nowhere("<string>kumo</string>"));
    }

    #[test]
    fn the_relay_is_stopped_for_another_account_or_space() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let bundled = Bundled::default();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = rt.spawn(async move {
            let _ = stopped.await;
        });
        bundled.started(Run {
            space: "acme".into(),
            uid: "u1".into(),
            stop,
            task,
        });
        assert!(bundled.runs_for("ACME", "u1"));
        assert!(!bundled.runs_for("acme", "u2"), "another account");
        assert!(!bundled.runs_for("other", "u1"), "another space");

        bundled.stop();
        assert!(!bundled.runs_for("acme", "u1"));
        let previous = bundled
            .take_stopping()
            .expect("the next Relay waits for it");
        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), previous)
                .await
                .expect("the stop signal ends it")
                .unwrap();
        });
    }

    #[test]
    fn reads_the_meetings_status_for_the_dock() {
        use crate::present::LocalPhase;
        use kumo_meetings::{Activity, MeetingsStatus, ModuleState};
        let status = |activity, module| MeetingsStatus {
            activity,
            module,
            ..MeetingsStatus::default()
        };
        let r = local_recording(
            &status(
                Activity::Recording {
                    since_ms: 1_000,
                    people: vec!["Ann".into()],
                },
                ModuleState::Ready {
                    version: "1".into(),
                },
            ),
            false,
        );
        assert_eq!(r.phase, LocalPhase::Recording { since_ms: 1_000 });
        assert!(r.recording() && r.installed() && !r.auto_start);
        let r = local_recording(
            &status(
                Activity::NeedsModule,
                ModuleState::Installing {
                    step: "x".into(),
                    percent: 40,
                },
            ),
            true,
        );
        assert_eq!(
            r.phase,
            LocalPhase::NoModule {
                installing: Some(40)
            }
        );
        assert!(!r.installed() && r.auto_start);
        let r = local_recording(&status(Activity::NeedsModule, ModuleState::Missing), false);
        assert_eq!(r.phase, LocalPhase::NoModule { installing: None });
    }

    #[test]
    fn recognises_better_kumo_by_process_name() {
        assert!(is_better_kumo(std::ffi::OsStr::new("better-kumo")));
        assert!(is_better_kumo(std::ffi::OsStr::new("Better Kumo")));
        assert!(is_better_kumo(std::ffi::OsStr::new("BETTER-KUMO.EXE")));
        assert!(!is_better_kumo(std::ffi::OsStr::new("kumo")));
        assert!(!is_better_kumo(std::ffi::OsStr::new("Kumospace")));
    }
}
