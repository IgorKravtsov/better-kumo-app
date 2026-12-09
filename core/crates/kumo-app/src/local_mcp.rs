//! The kumo-mcp server for this computer's agents (docs/architecture.md, kumo-mcp). It runs with
//! Kumo by holding our end of its stdin, which the OS closes however Kumo ends; or on its own,
//! started at login, when the user keeps it running.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(any(windows, target_os = "macos"))]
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
    pub remote_listen: Option<String>,
    pub server: Option<LocalMcpServer>,
    pub error: Option<String>,
}

struct State {
    child: Option<Child>,
    child_remote: Option<String>,
    /// A supervisor stops once this moves past the value it started with.
    generation: u64,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    child: None,
    child_remote: None,
    generation: 0,
    error: None,
});

/// Changes run one at a time and each applies the latest positions, so a slow older change
/// cannot undo a newer one.
static DESIRED: Mutex<Desired> = Mutex::new(Desired {
    keep: None,
    remote: None,
});

struct Desired {
    keep: Option<bool>,
    remote: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Choice {
    keep: bool,
    remote: Option<String>,
}
/// Where the app is after it moved: on macOS `current_exe` keeps naming the old path.
static MOVED_TO: Mutex<Option<PathBuf>> = Mutex::new(None);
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

fn app_exe() -> Option<PathBuf> {
    let moved = MOVED_TO.lock().unwrap_or_else(|e| e.into_inner()).clone();
    moved.or_else(|| std::env::current_exe().ok())
}

fn program() -> Option<PathBuf> {
    program_beside(&app_exe()?)
}

pub fn start() {
    if !enabled() {
        return;
    }
    std::thread::Builder::new()
        .name("kumo-mcp".into())
        .spawn(|| {
            if let Err(e) = reconcile() {
                eprintln!("kumo: kumo-mcp: {e}");
            }
        })
        .ok();
}

/// Not on the UI thread: it can block for several seconds.
pub fn apply_latest() -> Result<(), String> {
    if !enabled() {
        return Err(
            "This copy of Better Kumo Desktop does not run kumo-mcp (KUMO_LOCAL_MCP).".into(),
        );
    }
    reconcile()
}

pub fn status() -> Status {
    let managed = enabled() && program().is_some();
    let marker = LocalMcp::load(&LocalMcp::default_path());
    Status {
        managed,
        keep_running: marker.as_ref().is_some_and(|m| m.keep_running),
        remote_listen: marker.and_then(|m| m.remote_listen),
        server: if managed { running() } else { None },
        error: state().error.clone(),
    }
}

/// A pending click must survive a move, which also invalidates the old paths in the marker and
/// the login item.
pub fn app_moved(exe: &Path, exiting: bool) {
    if !enabled() {
        return;
    }
    *MOVED_TO.lock().unwrap_or_else(|e| e.into_inner()) = Some(exe.to_path_buf());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = apply(latest(), exiting) {
        eprintln!("kumo: kumo-mcp: {e}");
    }
}

/// On the UI thread, so clicks count in the order they were made.
pub fn want_keep_running(on: bool) {
    DESIRED.lock().unwrap_or_else(|e| e.into_inner()).keep = Some(on);
}

/// On the UI thread, so clicks count in the order they were made.
pub fn want_remote(listen: Option<String>) {
    DESIRED.lock().unwrap_or_else(|e| e.into_inner()).remote = Some(listen);
}

fn reconcile() -> Result<(), String> {
    apply_now(true)
}

/// Any success clears an older error, since it applied every switch; a remote change's own error
/// stays beside its switch.
fn apply_now(record_error: bool) -> Result<(), String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let result = apply(latest(), false);
    match &result {
        Ok(()) => state().error = None,
        Err(e) if record_error => state().error = Some(e.clone()),
        Err(_) => {}
    }
    result
}

/// Like [`apply_latest`], but its error belongs beside the remote switch, not with the server's
/// state.
pub fn apply_remote() -> Result<(), String> {
    if !enabled() {
        return Err(
            "This copy of Better Kumo Desktop does not run kumo-mcp (KUMO_LOCAL_MCP).".into(),
        );
    }
    apply_now(false)
}

fn latest() -> Choice {
    let desired = DESIRED.lock().unwrap_or_else(|e| e.into_inner());
    let saved = LocalMcp::load(&LocalMcp::default_path());
    Choice {
        keep: desired
            .keep
            .unwrap_or_else(|| saved.as_ref().is_some_and(|m| m.keep_running)),
        remote: desired
            .remote
            .clone()
            .unwrap_or_else(|| saved.and_then(|m| m.remote_listen)),
    }
}

/// An exit callback cannot own a server that runs with the app.
fn apply(choice: Choice, exiting: bool) -> Result<(), String> {
    let Choice { keep, remote } = choice;
    let remote = remote.as_deref();
    let program = program().ok_or(
        "kumo-mcp is not installed beside Better Kumo Desktop, so agents cannot use the chat \
         through it",
    )?;
    let app = app_exe().ok_or("cannot tell where Better Kumo Desktop is")?;
    let result = if keep {
        keep_running(&app, &program, remote, !exiting)
    } else {
        with_app(&app, &program, remote, exiting)
    };
    let applied = result.is_ok() || keep && with_app(&app, &program, remote, exiting).is_ok();
    // Unapplied, the old server may still serve the old address: the switch must not say otherwise.
    let remote_listen = if applied {
        remote.map(Into::into)
    } else {
        LocalMcp::load(&LocalMcp::default_path()).and_then(|m| m.remote_listen)
    };
    LocalMcp {
        listen: LOCAL_MCP_LISTEN.into(),
        app,
        keep_running: keep && result.is_ok(),
        remote_listen,
    }
    .save(&LocalMcp::default_path())
    .map_err(|e| format!("cannot save kumo-mcp's settings: {e}"))?;
    result
}

fn keep_running(
    app: &Path,
    program: &Path,
    remote: Option<&str>,
    wait: bool,
) -> Result<(), String> {
    // On every start: the app may have moved.
    enable_login(app, remote).map_err(|e| format!("cannot have kumo-mcp start at login: {e}"))?;
    stop_child();
    match running() {
        Some(s)
            if !s.with_app
                && s.version == VERSION
                && s.exe == program
                && s.listen == LOCAL_MCP_LISTEN
                && s.remote_listen.as_deref() == remote =>
        {
            Ok(())
        }
        other => {
            if let Some(s) = other {
                stop(&s);
            }
            spawn_alone(program, remote, wait)
        }
    }
}

fn with_app(app: &Path, program: &Path, remote: Option<&str>, exiting: bool) -> Result<(), String> {
    disable_login(app).map_err(|e| format!("cannot stop kumo-mcp from starting at login: {e}"))?;
    let (ours, same) = {
        let mut s = state();
        let same = s.child_remote.as_deref() == remote;
        let ours = s
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        (ours, same)
    };
    if ours && !same {
        stop_child();
    }
    if !ours || !same {
        if let Some(s) = running() {
            stop(&s);
        }
        if !exiting {
            supervise(program.to_path_buf(), remote.map(Into::into));
        }
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
fn login_item(app: &Path, remote: Option<&str>) -> Result<AutoLaunch, String> {
    #[cfg(windows)]
    let _ = remote;
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name(SERVICE)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser);
    #[cfg(windows)]
    builder
        .set_app_path(&format!("\"{}\"", app.display()))
        .set_args(&[LAUNCH_ARG]);
    #[cfg(target_os = "macos")]
    builder
        .set_app_path(&sibling(app)?.to_string_lossy())
        .set_args(&server_args(remote));
    builder.build().map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn sibling(app: &Path) -> Result<PathBuf, String> {
    program_beside(app).ok_or_else(|| "kumo-mcp is not installed beside Better Kumo Desktop".into())
}

#[cfg(any(windows, target_os = "macos"))]
fn enable_login(app: &Path, remote: Option<&str>) -> Result<(), String> {
    // A new account may not have the folder yet.
    if cfg!(target_os = "macos")
        && let Some(home) = std::env::home_dir()
    {
        let _ = std::fs::create_dir_all(home.join("Library/LaunchAgents"));
    }
    login_item(app, remote)?.enable().map_err(|e| e.to_string())
}

#[cfg(any(windows, target_os = "macos"))]
fn disable_login(app: &Path) -> Result<(), String> {
    let item = login_item(app, None)?;
    // Windows reports a login item the user switched off in Task Manager as disabled, though its
    // Run entry is still there; removing an absent one is no error there.
    if cfg!(windows) || item.is_enabled().unwrap_or(true) {
        item.disable().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// auto-launch 0.6 ignores XDG_CONFIG_HOME and writes the Exec path unescaped, so Linux writes
/// its own autostart entry.
#[cfg(not(any(windows, target_os = "macos")))]
fn autostart_file() -> Result<PathBuf, String> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        .ok_or("no home folder")?;
    Ok(config.join("autostart").join(format!("{SERVICE}.desktop")))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn enable_login(app: &Path, remote: Option<&str>) -> Result<(), String> {
    let file = autostart_file()?;
    let mut words = vec![desktop_exec_arg(&sibling(app)?.to_string_lossy())];
    words.extend(server_args(remote).iter().map(|a| desktop_exec_arg(a)));
    let exec = desktop_value(&words.join(" "));
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=kumo-mcp\n\
         Comment=Kumospace chat for AI agents, from Better Kumo Desktop\nExec={exec}\n\
         NoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, text).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn disable_login(_app: &Path) -> Result<(), String> {
    match std::fs::remove_file(autostart_file()?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// One argument of a desktop entry's Exec, before [`desktop_value`]: `%` is a field code there.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn desktop_exec_arg(arg: &str) -> String {
    let plain = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@".contains(c));
    if plain {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A desktop entry's string escapes, applied over the Exec quoting.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn desktop_value(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(windows)]
pub fn launch_at_login() {
    let remote = LocalMcp::load(&LocalMcp::default_path()).and_then(|m| m.remote_listen);
    if let Some(program) = program()
        && let Err(e) = spawn_alone(&program, remote.as_deref(), false)
    {
        eprintln!("kumo: {e}");
    }
}

fn server_args(remote: Option<&str>) -> Vec<String> {
    let mut args = vec!["serve-http".to_string(), "--local".into()];
    if let Some(listen) = remote {
        args.extend(["--remote-listen".into(), listen.into()]);
    }
    args
}

fn command(program: &Path, remote: Option<&str>) -> Command {
    let mut c = Command::new(program);
    c.args(server_args(remote)).stdout(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn supervise(program: PathBuf, remote: Option<String>) {
    let generation = {
        let mut s = state();
        s.generation += 1;
        s.child_remote = remote.clone();
        s.generation
    };
    std::thread::Builder::new()
        .name("kumo-mcp".into())
        .spawn(move || {
            let mut pause = Duration::from_secs(2);
            loop {
                let mut c = command(&program, remote.as_deref());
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
fn spawn_alone(program: &Path, remote: Option<&str>, wait: bool) -> Result<(), String> {
    let mut c = command(program, remote);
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
            remote_listen: None,
        };
        assert!(alive(&server).is_none(), "this test is no kumo-mcp");
    }

    #[test]
    fn encodes_a_path_for_the_desktop_entry() {
        let exec = |p: &str| desktop_value(&desktop_exec_arg(p));
        assert_eq!(exec("/usr/lib/kumo/kumo-mcp"), "/usr/lib/kumo/kumo-mcp");
        assert_eq!(
            exec("/home/a/Better Kumo Desktop/kumo-mcp"),
            r#""/home/a/Better Kumo Desktop/kumo-mcp""#
        );
        assert_eq!(
            exec("/home/a/100%updated/kumo-mcp"),
            r#""/home/a/100%%updated/kumo-mcp""#
        );
        // Exec quoting gives "/x/a\$b\"c\\d"; the string escapes double each backslash.
        assert_eq!(exec(r#"/x/a$b"c\d"#), r#""/x/a\\$b\\"c\\\\d""#);
    }

    #[test]
    fn a_move_applies_a_click_not_yet_applied() {
        let dir = std::env::temp_dir().join(format!("kumo-moved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("new")).unwrap();
        let exe = dir.join("new/kumo");
        std::fs::write(&exe, "").unwrap();
        let sibling = dir.join(if cfg!(windows) {
            "new/kumo-mcp.exe"
        } else {
            "new/kumo-mcp"
        });
        std::fs::write(&sibling, "").unwrap();
        *MOVED_TO.lock().unwrap() = Some(exe.clone());
        assert_eq!(program(), Some(sibling));
        want_keep_running(false);
        assert!(!latest().keep, "the click wins over the saved setting");
        *MOVED_TO.lock().unwrap() = None;
        DESIRED.lock().unwrap().keep = None;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
