//! kumo-mcp for this computer's agents (`kumo_core::desktop::LocalMcp`): Kumo runs
//! `kumo-mcp serve-http --local` beside itself, and the kumo-mcp an agent starts passes its calls
//! on to it. By default the server lives as long as Kumo: it holds our end of its stdin and stops
//! when that closes, however Kumo ends. "Keep kumo-mcp running after you quit" starts it on its
//! own instead and has the system start it at login (a LaunchAgent, the Run key, XDG autostart).
//!
//! Test copies of Kumo (their own `KUMO_DATA_DIR`) leave the user's server alone unless
//! `KUMO_LOCAL_MCP=1`; `KUMO_LOCAL_MCP=0` turns it off.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode, WindowsEnableMode};
use kumo_core::desktop::{LOCAL_MCP_LISTEN, LocalMcp, LocalMcpServer};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, Signal, System};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The service's name: the LaunchAgent's label, the Run key's value, the autostart file.
const SERVICE: &str = if cfg!(target_os = "macos") {
    "com.kumowatch.kumo-mcp"
} else {
    "kumo-mcp"
};
/// How long an old server gets to let go of the port before it is killed.
const STOP_WAIT: Duration = Duration::from_secs(3);
const RESTART_MAX: Duration = Duration::from_secs(60);

/// What Settings → AI agents shows.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// This Kumo runs kumo-mcp (not a test copy, and kumo-mcp is installed beside it).
    pub managed: bool,
    pub keep_running: bool,
    pub server: Option<LocalMcpServer>,
    pub error: Option<String>,
}

struct State {
    /// The server running with Kumo.
    child: Option<Child>,
    /// Bumped to stop the supervisor of an earlier child.
    generation: u64,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    child: None,
    generation: 0,
    error: None,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn enabled() -> bool {
    match std::env::var("KUMO_LOCAL_MCP").ok().as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => std::env::var_os("KUMO_DATA_DIR").is_none(),
    }
}

/// kumo-mcp beside Kumo's program, as every package installs it.
fn program() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "kumo-mcp.exe"
    } else {
        "kumo-mcp"
    };
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

/// At start, off the UI thread: runs kumo-mcp the way the user chose last time.
pub fn start() {
    if !enabled() {
        return;
    }
    std::thread::Builder::new()
        .name("kumo-mcp".into())
        .spawn(|| {
            let keep = LocalMcp::load(&LocalMcp::default_path()).is_some_and(|m| m.keep_running);
            if let Err(e) = apply(keep) {
                eprintln!("kumo: kumo-mcp: {e}");
                state().error = Some(e);
            }
        })
        .ok();
}

/// "Keep kumo-mcp running after you quit". Blocks for up to a few seconds.
pub fn set_keep_running(on: bool) -> Result<(), String> {
    if !enabled() {
        return Err(
            "This copy of Better Kumo Desktop does not run kumo-mcp (KUMO_LOCAL_MCP).".into(),
        );
    }
    let result = apply(on);
    state().error = result.as_ref().err().cloned();
    result
}

pub fn status() -> Status {
    let managed = enabled() && program().is_some();
    Status {
        managed,
        keep_running: LocalMcp::load(&LocalMcp::default_path()).is_some_and(|m| m.keep_running),
        server: if managed { running() } else { None },
        error: state().error.clone(),
    }
}

fn apply(keep: bool) -> Result<(), String> {
    let program = program().ok_or(
        "kumo-mcp is not installed beside Better Kumo Desktop, so agents cannot use the chat \
         through it",
    )?;
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    let result = if keep {
        keep_running(&program)
    } else {
        with_app(&program)
    };
    if keep && result.is_err() {
        // It could not go on its own: it stays with the app.
        let _ = with_app(&program);
    }
    LocalMcp {
        listen: LOCAL_MCP_LISTEN.into(),
        app,
        keep_running: keep && result.is_ok(),
    }
    .save(&LocalMcp::default_path())
    .map_err(|e| format!("cannot save kumo-mcp's settings: {e}"))?;
    result
}

fn keep_running(program: &Path) -> Result<(), String> {
    let service = service(program).ok_or("starting kumo-mcp at login is not available here")?;
    // The system's folder for it may not exist yet (a new account).
    if let Some(dir) = service_dir() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Every start: the app (and kumo-mcp with it) may have moved.
    service
        .enable()
        .map_err(|e| format!("cannot have kumo-mcp start at login: {e}"))?;
    stop_child();
    match running() {
        Some(s) if !s.with_app && s.version == VERSION => Ok(()),
        other => {
            if let Some(s) = other {
                stop(s.pid);
            }
            spawn_alone(program)
        }
    }
}

fn with_app(program: &Path) -> Result<(), String> {
    if let Some(service) = service(program)
        && service.is_enabled().unwrap_or(false)
    {
        service
            .disable()
            .map_err(|e| format!("cannot stop kumo-mcp from starting at login: {e}"))?;
    }
    let ours = state()
        .child
        .as_mut()
        .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    if !ours {
        // One left running on its own, or one from an earlier Kumo still stopping.
        if let Some(s) = running() {
            stop(s.pid);
        }
        supervise(program.to_path_buf());
    }
    Ok(())
}

fn service_dir() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    if cfg!(target_os = "macos") {
        Some(home.join("Library/LaunchAgents"))
    } else if cfg!(windows) {
        None
    } else {
        Some(
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("autostart"),
        )
    }
}

fn service(program: &Path) -> Option<AutoLaunch> {
    let path = program.to_string_lossy();
    let path = if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        path.into_owned()
    };
    AutoLaunchBuilder::new()
        .set_app_name(SERVICE)
        .set_app_path(&path)
        .set_args(&["serve-http", "--local"])
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()
        .ok()
}

fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(["serve-http", "--local"]).stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // kumo-mcp is a console program: no window for it.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Runs the server with Kumo, starting it again if it ends on its own.
fn supervise(program: PathBuf) {
    let generation = {
        let mut s = state();
        s.generation += 1;
        s.generation
    };
    std::thread::Builder::new()
        .name("kumo-mcp".into())
        .spawn(move || {
            let mut pause = Duration::from_secs(2);
            loop {
                let mut c = command(&program);
                c.arg("--with-app").stdin(Stdio::piped());
                let started = Instant::now();
                {
                    let mut s = state();
                    if s.generation != generation {
                        return;
                    }
                    match c.spawn() {
                        Ok(child) => {
                            s.child = Some(child);
                            s.error = None;
                        }
                        Err(e) => s.error = Some(format!("cannot start kumo-mcp: {e}")),
                    }
                }
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let mut s = state();
                    if s.generation != generation {
                        return;
                    }
                    let Some(child) = s.child.as_mut() else { break };
                    match child.try_wait() {
                        Ok(None) => continue,
                        Ok(Some(code)) => {
                            eprintln!("kumo: kumo-mcp ended ({code}); starting it again");
                            s.error = Some(format!("kumo-mcp ended ({code}); starting it again"));
                        }
                        Err(_) => {}
                    }
                    s.child = None;
                    break;
                }
                if started.elapsed() > RESTART_MAX {
                    pause = Duration::from_secs(2);
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(RESTART_MAX);
            }
        })
        .ok();
}

fn stop_child() {
    let child = {
        let mut s = state();
        s.generation += 1;
        s.child.take()
    };
    if let Some(mut child) = child {
        // Closing its stdin asks it to stop; it lets go of the port at once.
        drop(child.stdin.take());
        let deadline = Instant::now() + STOP_WAIT;
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Started on its own: it outlives Kumo.
fn spawn_alone(program: &Path) -> Result<(), String> {
    let mut c = command(program);
    c.stdin(Stdio::null());
    let log = crate::paths::data_dir().join("kumo-mcp.log");
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        Ok(file) => c.stderr(file),
        Err(_) => c.stderr(Stdio::null()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Not in Kumo's process group, so what stops Kumo does not stop it.
        c.process_group(0);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("cannot start kumo-mcp: {e}"))?;
    // Reaped if it ends while Kumo runs.
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn processes(which: ProcessesToUpdate<'_>) -> Option<System> {
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing().with_processes(ProcessRefreshKind::nothing()),
    )
    .ok()?;
    sys.refresh_processes(which, true);
    Some(sys)
}

/// The server its file names, if that process is still a kumo-mcp.
fn running() -> Option<LocalMcpServer> {
    let server = LocalMcpServer::load(&LocalMcpServer::default_path())?;
    let pid = Pid::from_u32(server.pid);
    let sys = processes(ProcessesToUpdate::Some(&[pid]))?;
    let p = sys.process(pid)?;
    p.name()
        .to_string_lossy()
        .to_ascii_lowercase()
        .starts_with("kumo-mcp")
        .then_some(server)
}

/// Asks it to stop, then kills it if it still holds on after [`STOP_WAIT`].
fn stop(pid: u32) {
    let pid = Pid::from_u32(pid);
    let Some(sys) = processes(ProcessesToUpdate::Some(&[pid])) else {
        return;
    };
    let Some(p) = sys.process(pid) else { return };
    if !p.kill_with(Signal::Term).unwrap_or(false) {
        p.kill();
        return;
    }
    let deadline = Instant::now() + STOP_WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if processes(ProcessesToUpdate::Some(&[pid])).is_some_and(|s| s.process(pid).is_none()) {
            return;
        }
    }
    if let Some(sys) = processes(ProcessesToUpdate::Some(&[pid]))
        && let Some(p) = sys.process(pid)
    {
        p.kill();
    }
}
