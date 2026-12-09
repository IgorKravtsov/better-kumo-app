//! The kumo-mcp server for this computer's agents (docs/architecture.md, kumo-mcp). It runs with
//! Kumo by holding our end of its stdin, which the OS closes however Kumo ends; or on its own,
//! started at login, when the user keeps it running.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode, WindowsEnableMode};
use kumo_core::desktop::{LOCAL_MCP_LISTEN, LocalMcp, LocalMcpServer};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, Signal, UpdateKind};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SERVICE: &str = if cfg!(target_os = "macos") {
    "com.kumowatch.kumo-mcp"
} else {
    "kumo-mcp"
};
/// Windows starts `kumo.exe` with this at login: kumo-mcp.exe is a console program, and only a
/// process started with `CREATE_NO_WINDOW` gets no console window.
#[cfg(windows)]
pub const LAUNCH_ARG: &str = "--start-kumo-mcp";
const STOP_WAIT: Duration = Duration::from_secs(3);
const READY_WAIT: Duration = Duration::from_secs(5);
const RESTART_MAX: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct Status {
    /// Not a test copy, and kumo-mcp is installed beside Kumo.
    pub managed: bool,
    pub keep_running: bool,
    pub server: Option<LocalMcpServer>,
    pub error: Option<String>,
}

struct State {
    child: Option<Child>,
    /// A supervisor stops once this moves past the value it started with.
    generation: u64,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    child: None,
    generation: 0,
    error: None,
});

/// The switch's latest position. Changes run one at a time and each applies the latest
/// position, so a slow older change cannot undo a newer one.
static DESIRED: Mutex<Option<bool>> = Mutex::new(None);
static TURN: Mutex<()> = Mutex::new(());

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

fn program_beside(exe: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "kumo-mcp.exe"
    } else {
        "kumo-mcp"
    };
    let path = exe.parent()?.join(name);
    path.is_file().then_some(path)
}

fn program() -> Option<PathBuf> {
    program_beside(&std::env::current_exe().ok()?)
}

pub fn start() {
    if !enabled() {
        return;
    }
    std::thread::Builder::new()
        .name("kumo-mcp".into())
        .spawn(|| {
            if let Err(e) = reconcile(None) {
                eprintln!("kumo: kumo-mcp: {e}");
            }
        })
        .ok();
}

/// Applies the latest [`want_keep_running`]. Blocks for up to several seconds: not on the UI
/// thread.
pub fn set_keep_running() -> Result<(), String> {
    if !enabled() {
        return Err(
            "This copy of Better Kumo Desktop does not run kumo-mcp (KUMO_LOCAL_MCP).".into(),
        );
    }
    reconcile(None)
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

/// The app moved (macOS: `Kumo.app` renamed at exit): the marker and the login item must name
/// the new path, or agents fall back to working without the app until it starts again.
pub fn app_moved(exe: &Path) {
    if !enabled() {
        return;
    }
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let path = LocalMcp::default_path();
    let Some(mut marker) = LocalMcp::load(&path).filter(|m| !m.app.exists()) else {
        return;
    };
    marker.app = exe.to_path_buf();
    if let Err(e) = marker.save(&path) {
        eprintln!("kumo: cannot save kumo-mcp's settings: {e}");
    }
    if !marker.keep_running {
        return;
    }
    if let Some(Err(e)) = service(exe).map(|s| s.enable()) {
        eprintln!("kumo: kumo-mcp still starts at login from the old path: {e}");
    }
    // The running server tells agents to run `kumo-mcp watch` from its own, now missing, path.
    if let Some(program) = program_beside(exe)
        && let Some(s) = running().filter(|s| !s.with_app && s.exe != program)
    {
        stop(&s);
        if let Err(e) = spawn_alone(&program, false) {
            eprintln!("kumo: {e}");
        }
    }
}

/// On the UI thread, so clicks count in the order they were made.
pub fn want_keep_running(on: bool) {
    *DESIRED.lock().unwrap_or_else(|e| e.into_inner()) = Some(on);
}

fn reconcile(request: Option<bool>) -> Result<(), String> {
    if let Some(on) = request {
        want_keep_running(on);
    }
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let keep = DESIRED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or_else(|| {
            LocalMcp::load(&LocalMcp::default_path()).is_some_and(|m| m.keep_running)
        });
    let result = apply(keep);
    state().error = result.as_ref().err().cloned();
    result
}

fn apply(keep: bool) -> Result<(), String> {
    let program = program().ok_or(
        "kumo-mcp is not installed beside Better Kumo Desktop, so agents cannot use the chat \
         through it",
    )?;
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    let result = if keep {
        keep_running(&app, &program)
    } else {
        with_app(&app, &program)
    };
    if keep && result.is_err() {
        let _ = with_app(&app, &program);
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

fn keep_running(app: &Path, program: &Path) -> Result<(), String> {
    let service = service(app).ok_or("starting kumo-mcp at login is not available here")?;
    // A new account may not have the folder yet.
    if let Some(dir) = service_dir() {
        let _ = std::fs::create_dir_all(dir);
    }
    // On every start: the app may have moved.
    service
        .enable()
        .map_err(|e| format!("cannot have kumo-mcp start at login: {e}"))?;
    stop_child();
    match running() {
        Some(s)
            if !s.with_app
                && s.version == VERSION
                && s.exe == program
                && s.listen == LOCAL_MCP_LISTEN =>
        {
            Ok(())
        }
        other => {
            if let Some(s) = other {
                stop(&s);
            }
            spawn_alone(program, true)
        }
    }
}

fn with_app(app: &Path, program: &Path) -> Result<(), String> {
    if let Some(service) = service(app) {
        // Windows reports a login item the user switched off in Task Manager as disabled, though
        // its Run entry is still there; removing an absent one is no error there.
        if cfg!(windows) || service.is_enabled().unwrap_or(true) {
            service
                .disable()
                .map_err(|e| format!("cannot stop kumo-mcp from starting at login: {e}"))?;
        }
    }
    let ours = state()
        .child
        .as_mut()
        .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    if !ours {
        if let Some(s) = running() {
            stop(&s);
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

fn service(app: &Path) -> Option<AutoLaunch> {
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name(SERVICE)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser);
    #[cfg(windows)]
    builder
        .set_app_path(&format!("\"{}\"", app.display()))
        .set_args(&[LAUNCH_ARG]);
    #[cfg(not(windows))]
    builder
        .set_app_path(&program_beside(app)?.to_string_lossy())
        .set_args(&["serve-http", "--local"]);
    builder.build().ok()
}

#[cfg(windows)]
pub fn launch_at_login() {
    if let Some(program) = program()
        && let Err(e) = spawn_alone(&program, false)
    {
        eprintln!("kumo: {e}");
    }
}

fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(["serve-http", "--local"]).stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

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

/// With `wait`, reports a server that ends at once (its port taken, no token) instead of
/// claiming it runs.
fn spawn_alone(program: &Path, wait: bool) -> Result<(), String> {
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
        // What stops Kumo's process group must not stop it.
        c.process_group(0);
    }
    let mut child = c
        .spawn()
        .map_err(|e| format!("cannot start kumo-mcp: {e}"))?;
    let deadline = Instant::now() + READY_WAIT;
    let pid = child.id();
    let ready = || {
        LocalMcpServer::load(&LocalMcpServer::default_path())
            .is_some_and(|s| s.pid == pid && s.listen == LOCAL_MCP_LISTEN)
    };
    while wait && !ready() {
        if let Ok(Some(code)) = child.try_wait() {
            return Err(format!(
                "kumo-mcp ended at once ({code}); see {}",
                log.display()
            ));
        }
        if Instant::now() >= deadline {
            // It must not bind later and compete with the server that replaces it.
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "kumo-mcp did not start within {} s; see {}",
                READY_WAIT.as_secs(),
                log.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether `server`'s pid still belongs to that server: the pid may have gone to another process
/// since the file was written.
fn alive(server: &LocalMcpServer) -> Option<sysinfo::System> {
    let pid = Pid::from_u32(server.pid);
    let mut sys = sysinfo::System::new_with_specifics(RefreshKind::nothing()).ok()?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let p = sys.process(pid)?;
    let name = p.name().to_string_lossy().to_ascii_lowercase();
    let args: Vec<String> = p
        .cmd()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let serves = args.iter().any(|a| a == "serve-http") && args.iter().any(|a| a == "--local");
    // It wrote `started` once it listened, a moment after it started.
    let same_start = p.start_time() <= server.started && server.started - p.start_time() < 120;
    (name.starts_with("kumo-mcp") && serves && same_start).then_some(sys)
}

fn running() -> Option<LocalMcpServer> {
    let server = LocalMcpServer::load(&LocalMcpServer::default_path())?;
    alive(&server).map(|_| server)
}

/// Signals only while the pid is still that server.
fn stop(server: &LocalMcpServer) {
    let pid = Pid::from_u32(server.pid);
    let Some(sys) = alive(server) else { return };
    let Some(p) = sys.process(pid) else { return };
    if !p.kill_with(Signal::Term).unwrap_or(false) {
        p.kill();
        return;
    }
    let deadline = Instant::now() + STOP_WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if alive(server).is_none() {
            return;
        }
    }
    if let Some(sys) = alive(server)
        && let Some(p) = sys.process(pid)
    {
        p.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pid_that_went_to_another_process_is_not_the_server() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let server = LocalMcpServer {
            pid: std::process::id(),
            version: VERSION.into(),
            listen: LOCAL_MCP_LISTEN.into(),
            with_app: true,
            started: now,
            exe: PathBuf::new(),
        };
        assert!(alive(&server).is_none(), "this test is no kumo-mcp");
    }
}
