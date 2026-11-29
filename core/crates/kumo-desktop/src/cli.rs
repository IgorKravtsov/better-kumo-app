//! Puts the bundled `kumo-mcp` on a terminal's PATH, like an editor's "install the shell command".
//! On macOS and Linux that is a symlink in a folder the terminal searches; on Windows, the app's
//! folder in the user's PATH. Homebrew and APT installs have it on the PATH already.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

#[cfg(windows)]
const NAME: &str = "kumo-mcp.exe";
#[cfg(not(windows))]
const NAME: &str = "kumo-mcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CliState {
    Checking,
    /// This build has no `kumo-mcp` next to it, or it runs from a place a link would not survive.
    Unavailable,
    Missing,
    /// Linked, but into a folder the terminal does not search: `path_hint` says how to add it.
    NeedsPath,
    /// A terminal runs another `kumo-mcp` (an old `cargo install`, a build from source).
    Other,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CliView {
    pub state: CliState,
    pub busy: bool,
    /// What `kumo-mcp` runs in a new terminal.
    pub found: Option<String>,
    /// Where Install puts it; None when it cannot (`Other` in a folder this user cannot write).
    pub target: Option<String>,
    pub path_hint: Option<String>,
    pub reason: Option<String>,
    pub error: Option<String>,
}

impl CliView {
    fn new(state: CliState) -> Self {
        Self {
            state,
            busy: false,
            found: None,
            target: None,
            path_hint: None,
            reason: None,
            error: None,
        }
    }
}

/// What the probe found on this computer; `CliView::from` decides from it.
#[derive(Debug, Default)]
struct Facts {
    bundled: Option<PathBuf>,
    translocated: bool,
    /// The folders a new terminal searches, in order.
    path: Vec<PathBuf>,
    home: PathBuf,
    shell: Option<String>,
}

impl Facts {
    fn gather() -> Self {
        let exe = std::env::current_exe().ok();
        let bundled = exe
            .as_ref()
            .and_then(|e| e.parent())
            .map(|dir| dir.join(NAME))
            .filter(|p| p.is_file())
            .and_then(|p| p.canonicalize().ok());
        Self {
            translocated: exe.is_some_and(|e| e.to_string_lossy().contains("/AppTranslocation/")),
            bundled,
            path: terminal_path(),
            home: std::env::home_dir().unwrap_or_default(),
            shell: std::env::var("SHELL").ok(),
        }
    }

    fn found(&self) -> Option<PathBuf> {
        self.path.iter().map(|d| d.join(NAME)).find(|p| p.is_file())
    }

    fn is_ours(&self, path: &Path) -> bool {
        self.bundled.is_some() && path.canonicalize().ok() == self.bundled
    }

    fn view(&self, writable: impl Fn(&Path) -> bool) -> CliView {
        let Some(bundled) = &self.bundled else {
            let mut view = CliView::new(CliState::Unavailable);
            view.reason = Some("This copy of Better Kumo has no kumo-mcp next to it.".into());
            return view;
        };
        if self.translocated {
            let mut view = CliView::new(CliState::Unavailable);
            view.reason = Some(
                "macOS runs Better Kumo from a temporary copy. Move it to Applications, open it from there and come back."
                    .into(),
            );
            return view;
        }
        let found = self.found();
        let mut view = match &found {
            Some(found) if self.is_ours(found) => CliView::new(CliState::Installed),
            Some(found) => {
                let mut view = CliView::new(CliState::Other);
                // Replacing it where it is wins over the PATH order.
                if !cfg!(windows) {
                    view.target = found
                        .parent()
                        .filter(|dir| writable(dir))
                        .map(|dir| dir.display().to_string());
                }
                view
            }
            None => {
                let dir = target_dir(bundled, &self.path, &self.home, &writable);
                let linked = !cfg!(windows) && self.is_ours(&dir.join(NAME));
                let mut view = CliView::new(if linked {
                    CliState::NeedsPath
                } else {
                    CliState::Missing
                });
                if !cfg!(windows) && !self.path.contains(&dir) {
                    view.path_hint = Some(path_hint(self.shell.as_deref(), &dir, &self.home));
                }
                view.target = Some(dir.display().to_string());
                view
            }
        };
        view.found = found.map(|f| f.display().to_string());
        view
    }
}

/// Unix: a writable folder the terminal already searches, else `~/.local/bin`. Windows: the app's
/// own folder, which goes into the PATH.
fn target_dir(
    bundled: &Path,
    path: &[PathBuf],
    home: &Path,
    writable: &impl Fn(&Path) -> bool,
) -> PathBuf {
    if cfg!(windows) {
        return bundled.parent().unwrap_or(bundled).to_path_buf();
    }
    let local = home.join(".local").join("bin");
    [
        local.clone(),
        home.join("bin"),
        PathBuf::from("/usr/local/bin"),
    ]
    .into_iter()
    .find(|dir| path.contains(dir) && writable(dir))
    .unwrap_or(local)
}

fn path_hint(shell: Option<&str>, dir: &Path, home: &Path) -> String {
    let dir = match dir.strip_prefix(home) {
        Ok(rest) => format!("$HOME/{}", rest.display()),
        Err(_) => dir.display().to_string(),
    };
    let name = shell
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let profile = match name {
        "fish" => return format!("fish_add_path \"{dir}\""),
        "zsh" => "~/.zshrc",
        "bash" if cfg!(target_os = "macos") => "~/.bash_profile",
        "bash" => "~/.bashrc",
        _ => "~/.profile",
    };
    format!("echo 'export PATH=\"{dir}:$PATH\"' >> {profile}")
}

const MARK: &str = "__better_kumo_path__";

/// A GUI app does not get the terminal's PATH (macOS gives it a bare one), so ask the user's shell,
/// as a terminal would start it.
#[cfg(unix)]
fn terminal_path() -> Vec<PathBuf> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script = format!("printf '\\n{MARK}%s{MARK}\\n' \"$PATH\"");
    let asked = run_for(
        std::process::Command::new(shell).args(["-ilc", &script]),
        Duration::from_secs(5),
    );
    asked
        .as_deref()
        .and_then(parse_marked)
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect()
        })
}

/// A new terminal reads the machine's and the user's PATH from the registry, not this process's.
#[cfg(windows)]
fn terminal_path() -> Vec<PathBuf> {
    let script = format!(
        "Write-Output ('{MARK}' + [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User') + '{MARK}')"
    );
    run_for(&mut powershell(&script), Duration::from_secs(10))
        .as_deref()
        .and_then(parse_marked)
        .map(|p| {
            p.split(';')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect()
        })
}

/// Shell start-up files may print anything around the line.
fn parse_marked(output: &str) -> Option<String> {
    let start = output.find(MARK)? + MARK.len();
    let len = output[start..].find(MARK)?;
    Some(output[start..start + len].trim().to_owned())
}

/// Runs a command that may hang (an interactive shell profile waiting for input) for at most `limit`.
fn run_for(command: &mut std::process::Command, limit: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok()
}

#[cfg(windows)]
fn powershell(script: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(unix)]
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(windows)]
fn writable(_: &Path) -> bool {
    true
}

/// The link replaces whatever is at `dir/kumo-mcp` in one step, so a terminal never finds it missing.
#[cfg(unix)]
fn install(bundled: &Path, dir: &Path) -> anyhow::Result<()> {
    use anyhow::Context;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let link = dir.join(NAME);
    let temporary = dir.join(format!(".{NAME}.better-kumo"));
    let _ = std::fs::remove_file(&temporary);
    std::os::unix::fs::symlink(bundled, &temporary)
        .with_context(|| format!("cannot write to {}", dir.display()))?;
    std::fs::rename(&temporary, &link).with_context(|| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot replace {}", link.display())
    })
}

/// Adds the folder to the user's PATH, keeping the value's type (`%USERPROFILE%` entries stay
/// unexpanded), then sets a variable through .NET, which tells Explorer the environment changed.
#[cfg(windows)]
fn install(_: &Path, dir: &Path) -> anyhow::Result<()> {
    let script = r#"
$ErrorActionPreference = 'Stop'
$dir = $env:BETTER_KUMO_DIR
$key = Get-Item 'HKCU:\Environment'
$raw = $key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
$parts = @($raw -split ';' | Where-Object { $_ })
if ($parts -notcontains $dir) {
  $kind = if ($key.GetValueNames() -contains 'Path') { $key.GetValueKind('Path') } else { 'ExpandString' }
  Set-ItemProperty -Path 'HKCU:\Environment' -Name Path -Value (($parts + $dir) -join ';') -Type $kind
  [Environment]::SetEnvironmentVariable('BETTER_KUMO_PATH_CHANGED', '1', 'User')
  [Environment]::SetEnvironmentVariable('BETTER_KUMO_PATH_CHANGED', $null, 'User')
}
Write-Output 'done'
"#;
    let mut command = powershell(script);
    command.env("BETTER_KUMO_DIR", dir);
    match run_for(&mut command, Duration::from_secs(20)) {
        Some(out) if out.contains("done") => Ok(()),
        _ => anyhow::bail!("could not add {} to your PATH", dir.display()),
    }
}

/// The view the guide draws, filled in by a background thread: asking the shell takes a moment.
#[derive(Clone)]
pub struct Cli {
    view: Arc<Mutex<CliView>>,
    running: Arc<AtomicBool>,
    checked: Arc<AtomicBool>,
}

impl Cli {
    pub fn new() -> Self {
        Self {
            view: Arc::new(Mutex::new(CliView::new(CliState::Checking))),
            running: Arc::new(AtomicBool::new(false)),
            checked: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn view(&self) -> CliView {
        let mut view = self
            .view
            .lock()
            .map(|v| v.clone())
            .unwrap_or_else(|_| CliView::new(CliState::Checking));
        view.busy = self.running.load(Ordering::SeqCst);
        view
    }

    pub fn check_once(&self) {
        if !self.checked.load(Ordering::SeqCst) {
            self.check();
        }
    }

    pub fn check(&self) {
        self.run(false);
    }

    pub fn install(&self) {
        self.run(true);
    }

    fn run(&self, install_first: bool) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.checked.store(true, Ordering::SeqCst);
        let this = self.clone();
        std::thread::spawn(move || {
            let mut error = None;
            if install_first {
                let before = Facts::gather();
                let view = before.view(writable);
                match (&before.bundled, &view.target) {
                    (Some(bundled), Some(dir)) if view.state != CliState::Installed => {
                        if let Err(e) = install(bundled, Path::new(dir)) {
                            eprintln!("cli: {e:#}");
                            error = Some(format!("{e:#}"));
                        }
                    }
                    _ => {}
                }
            }
            let mut view = Facts::gather().view(writable);
            view.error = error;
            if let Ok(mut shown) = this.view.lock() {
                *shown = view;
            }
            this.running.store(false, Ordering::SeqCst);
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn facts(dir: &Path, path: Vec<PathBuf>) -> Facts {
        let bundled = dir.join("app").join(NAME);
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, "").unwrap();
        Facts {
            bundled: Some(bundled.canonicalize().unwrap()),
            translocated: false,
            path,
            home: dir.canonicalize().unwrap(),
            shell: Some("/bin/zsh".into()),
        }
    }

    #[test]
    fn it_links_into_a_folder_the_terminal_searches_and_then_counts_as_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let facts = facts(&home, vec![PathBuf::from("/usr/bin"), bin.clone()]);

        let view = facts.view(|_| true);
        assert_eq!(view.state, CliState::Missing);
        assert_eq!(view.target.as_deref(), Some(bin.to_str().unwrap()));
        assert_eq!(view.path_hint, None, "~/bin is on the PATH already");

        install(facts.bundled.as_ref().unwrap(), &bin).unwrap();
        let view = facts.view(|_| true);
        assert_eq!(view.state, CliState::Installed);
        assert_eq!(
            view.found.as_deref(),
            Some(bin.join(NAME).to_str().unwrap())
        );
    }

    #[test]
    fn outside_the_path_it_says_how_to_add_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let facts = facts(&home, vec![PathBuf::from("/usr/bin")]);
        let local = home.join(".local").join("bin");

        let view = facts.view(|_| false);
        assert_eq!(view.state, CliState::Missing);
        assert_eq!(view.target.as_deref(), Some(local.to_str().unwrap()));
        assert_eq!(
            view.path_hint.as_deref(),
            Some(r#"echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc"#)
        );

        install(facts.bundled.as_ref().unwrap(), &local).unwrap();
        assert_eq!(facts.view(|_| true).state, CliState::NeedsPath);
    }

    #[test]
    fn another_copy_first_on_the_path_is_replaced_where_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let cargo = home.join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo).unwrap();
        std::fs::write(cargo.join(NAME), "old").unwrap();
        let facts = facts(&home, vec![cargo.clone()]);

        let view = facts.view(|_| true);
        assert_eq!(view.state, CliState::Other);
        assert_eq!(view.target.as_deref(), Some(cargo.to_str().unwrap()));
        assert_eq!(facts.view(|_| false).target, None);

        install(facts.bundled.as_ref().unwrap(), &cargo).unwrap();
        assert_eq!(facts.view(|_| true).state, CliState::Installed);
    }

    #[test]
    fn without_a_bundled_copy_or_from_a_translocated_app_it_cannot_install() {
        let none = Facts::default().view(|_| true);
        assert_eq!(none.state, CliState::Unavailable);
        let tmp = tempfile::tempdir().unwrap();
        let mut moved = facts(tmp.path(), Vec::new());
        moved.translocated = true;
        assert_eq!(moved.view(|_| true).state, CliState::Unavailable);
    }

    #[test]
    fn hints_follow_the_shell() {
        let home = Path::new("/home/a");
        let dir = home.join(".local/bin");
        assert_eq!(
            path_hint(Some("/usr/bin/fish"), &dir, home),
            r#"fish_add_path "$HOME/.local/bin""#
        );
        assert!(path_hint(None, &dir, home).ends_with(">> ~/.profile"));
    }

    #[test]
    fn the_path_line_is_found_among_shell_noise() {
        let out = format!("Welcome!\n{MARK}/a:/b{MARK}\nbye");
        assert_eq!(parse_marked(&out).as_deref(), Some("/a:/b"));
        assert_eq!(parse_marked("no marker"), None);
    }

    #[test]
    fn a_hanging_command_is_stopped() {
        let started = std::time::Instant::now();
        let out = run_for(
            std::process::Command::new("sleep").arg("10"),
            Duration::from_millis(200),
        );
        assert_eq!(out, None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
