//! Updates, as Better Kumo does them (`kumo-desktop/src/updater.rs`): the latest version is the
//! tag GitHub's `releases/latest` redirects to; the release file is downloaded next to the app,
//! checked against its minisign signature (the release key in `packaging/release-minisign.pub`,
//! signatures in the `release-files` prerelease, the signed file name bound in the trusted
//! comment) and only then installed.
//!
//! - **macOS:** `Better-Kumo-Desktop-macOS-<arm64|x64>-<v>.zip` (the Mac's own processor, also under
//!   Rosetta). The new bundle replaces the old one in place, then Kumo restarts. A Homebrew
//!   install is told to run `brew upgrade --cask better-kumo-desktop` instead.
//! - **Windows:** `Better-Kumo-Desktop-Windows-x64-<v>-Setup.exe`, run silently over the installed Kumo with
//!   `/relaunch=1`, which starts Kumo again when it is done (`packaging/windows/kumo.iss`).
//!   The portable zip gets the download page.
//! - **Linux:** the APT package updates with the system, so Kumo only says so; a tarball gets
//!   the download page.
//!
//! A build from source (`target/debug`, `target/release`) never updates.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};

const REPO: &str = "https://github.com/IgorKravtsov/better-kumo-app";
const SIGNATURES: &str =
    "https://github.com/IgorKravtsov/better-kumo-app/releases/download/release-files";
const PUBLIC_KEY: &str = include_str!("../../../../packaging/release-minisign.pub");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/IgorKravtsov/better-kumo-app/releases/latest";
pub const FIRST_CHECK: Duration = Duration::from_secs(20);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const STAGING: &str = ".kumo-update-";
/// Finder, Launchpad and Spotlight show the file's name whenever it differs from
/// `CFBundleDisplayName`.
const BUNDLE: &str = "Better Kumo Desktop.app";
/// The release zip still carries it: Kumos up to 0.3.6 take exactly `Kumo.app` out of an update.
const OLD_BUNDLE: &str = "Kumo.app";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    MacApp {
        bundle: PathBuf,
        homebrew: bool,
    },
    /// Installed by Kumo's Setup (an uninstaller sits next to it).
    WindowsSetup,
    /// The Debian package: `/usr/lib/kumo/kumo`.
    Apt,
    /// A portable zip or a tarball: no installer to run.
    Folder,
    Source,
}

/// How the user gets a newer version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// Kumo downloads, checks and installs it, then restarts.
    InApp,
    /// A command to run in a terminal.
    Command(&'static str),
    /// The release page.
    Download,
    Never,
}

impl Install {
    pub fn current() -> Self {
        match std::env::current_exe().and_then(|p| p.canonicalize()) {
            Ok(exe) => Self::detect(&exe, Path::new("/")),
            Err(_) => Self::Source,
        }
    }

    fn detect(exe: &Path, root: &Path) -> Self {
        let names: Vec<_> = exe
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let profile = |name: &String| name == "release" || name == "debug";
        let built = names.windows(2).any(|w| w[0] == "target" && profile(&w[1]))
            || names.windows(3).any(|w| w[0] == "target" && profile(&w[2]));
        if built {
            return Self::Source;
        }
        if let Some(bundle) = exe
            .ancestors()
            .find(|p| p.extension().is_some_and(|e| e == "app"))
        {
            let cask = ["opt/homebrew/Caskroom", "usr/local/Caskroom"]
                .iter()
                .flat_map(|dir| ["better-kumo-desktop", "kumo"].map(|c| root.join(dir).join(c)))
                .any(|cask| cask.is_dir());
            let homebrew = cask
                && [BUNDLE, OLD_BUNDLE]
                    .iter()
                    .any(|name| bundle == root.join("Applications").join(name));
            return Self::MacApp {
                bundle: bundle.to_path_buf(),
                homebrew,
            };
        }
        if exe == root.join("usr/lib/kumo/kumo") {
            return Self::Apt;
        }
        let setup = exe
            .parent()
            .is_some_and(|dir| dir.join("unins000.exe").is_file());
        if setup {
            Self::WindowsSetup
        } else {
            Self::Folder
        }
    }

    pub fn way(&self) -> Way {
        match self {
            Self::MacApp { homebrew: true, .. } => {
                // The tap refreshes only once a day on its own, too late right after a release.
                Way::Command("brew update && brew upgrade --cask better-kumo-desktop")
            }
            Self::MacApp { .. } => Way::InApp,
            Self::WindowsSetup if std::env::consts::ARCH == "x86_64" => Way::InApp,
            Self::Apt => Way::Command(
                "sudo apt update && sudo apt install --only-upgrade better-kumo-desktop",
            ),
            Self::WindowsSetup | Self::Folder => Way::Download,
            Self::Source => Way::Never,
        }
    }

    fn asset(&self, version: &str) -> Option<String> {
        match self {
            Self::MacApp { .. } => Some(format!(
                "Better-Kumo-Desktop-macOS-{}-{version}.zip",
                mac_arch()
            )),
            Self::WindowsSetup => Some(format!(
                "Better-Kumo-Desktop-Windows-x64-{version}-Setup.exe"
            )),
            _ => None,
        }
    }

    /// Where the download waits: next to the app, so the swap is a rename on one disk.
    fn staging_parent(&self) -> Option<PathBuf> {
        match self {
            Self::MacApp { bundle, .. } => bundle.parent().map(Path::to_path_buf),
            Self::WindowsSetup => Some(std::env::temp_dir()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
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
    /// Installed (macOS) or handed to Setup (Windows): Kumo quits to finish.
    Restarting(String),
    Failed(String),
}

/// The newest released version, from where `releases/latest` redirects.
pub async fn latest_version(http: reqwest::Client) -> Result<String, String> {
    let response = http
        .get(RELEASES)
        .send()
        .await
        .map_err(|_| "cannot reach GitHub".to_string())?;
    version_in_location(response.url().as_str()).ok_or_else(|| "GitHub has no release yet".into())
}

fn version_in_location(location: &str) -> Option<String> {
    let tag = location
        .trim_end_matches('/')
        .rsplit_once("/releases/tag/")?
        .1;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    parse_version(version).map(|_| version.to_string())
}

fn parse_version(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// Downloads, checks and installs `version`; on success Kumo must quit (and is restarted).
pub async fn install(
    http: reqwest::Client,
    version: String,
    progress: impl Fn(u8) + Send,
) -> Result<(), String> {
    let install = Install::current();
    let asset = install
        .asset(&version)
        .ok_or("there is no update for this computer")?;
    if let Install::MacApp { bundle, .. } = &install
        && bundle.to_string_lossy().contains("/AppTranslocation/")
    {
        return Err("move Kumo to Applications first".into());
    }
    let parent = install.staging_parent().ok_or("cannot find Kumo")?;
    let staging = parent.join(format!("{STAGING}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot write to {}: {e}", parent.display()))?;
    let file = staging.join(&asset);
    let result = async {
        let signature = fetch_text(&http, &format!("{SIGNATURES}/{asset}.minisig")).await?;
        let url = format!("{REPO}/releases/download/v{version}/{asset}");
        download(&http, &url, &file, progress).await?;
        let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
        verify(PUBLIC_KEY, &bytes, &signature, &asset)?;
        drop(bytes);
        let install = install.clone();
        let file = file.clone();
        tokio::task::spawn_blocking(move || put_in_place(&install, &file))
            .await
            .map_err(|e| e.to_string())?
    }
    .await;
    // Setup still runs from its folder; a later start clears it (`clean_up`).
    if !matches!(install, Install::WindowsSetup) || result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = http
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "cannot download the update's signature".to_string())?;
    response.text().await.map_err(|e| e.to_string())
}

async fn download(
    http: &reqwest::Client,
    url: &str,
    file: &Path,
    progress: impl Fn(u8),
) -> Result<(), String> {
    use std::io::Write;
    let mut response = http
        .get(url)
        // The client's 30 s limit is for API calls; a download may take minutes.
        .timeout(Duration::from_secs(30 * 60))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "cannot download the update".to_string())?;
    let total = response.content_length().unwrap_or(0);
    let mut out = std::fs::File::create(file).map_err(|e| e.to_string())?;
    let mut done = 0u64;
    let mut shown = u8::MAX;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        out.write_all(&chunk).map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        let percent = (done * 100).checked_div(total).unwrap_or(0).min(100) as u8;
        if percent != shown {
            shown = percent;
            progress(percent);
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    if total > 0 && done != total {
        return Err("the download was cut off".into());
    }
    Ok(())
}

/// Binding the signed file name prevents substituting another signed version or platform.
fn verify(key: &str, bytes: &[u8], signature: &str, asset: &str) -> Result<(), String> {
    let key = PublicKey::decode(key).map_err(|_| "the release key in this build is damaged")?;
    let signature = Signature::decode(signature).map_err(|_| "the update signature is damaged")?;
    key.verify(bytes, &signature, false)
        .map_err(|_| "the update is not signed by the release key")?;
    let named = signature
        .trusted_comment()
        .split('\t')
        .any(|field| field == format!("file:{asset}"));
    if !named {
        return Err("the update signature is for another file".into());
    }
    Ok(())
}

fn put_in_place(install: &Install, file: &Path) -> Result<(), String> {
    match install {
        Install::MacApp { bundle, homebrew } => {
            let staging = file.parent().ok_or("no staging folder")?;
            let unpacked = staging.join("new");
            run(Command::new("ditto")
                .arg("-x")
                .arg("-k")
                .arg(file)
                .arg(&unpacked))?;
            let new = [BUNDLE, OLD_BUNDLE]
                .iter()
                .map(|name| unpacked.join(name))
                .find(|new| new.join("Contents/MacOS/kumo").is_file())
                .ok_or(format!("the update has no {BUNDLE}"))?;
            let to = renamed(bundle)
                .filter(|_| !homebrew)
                .unwrap_or_else(|| bundle.clone());
            swap_bundle(bundle, &to, &new, &staging.join("old.app"))?;
            if to != *bundle {
                let _ = INSTALLED.set(to.clone());
                #[cfg(target_os = "macos")]
                crate::bundled::repair_start_at_login(&to.join("Contents/MacOS/kumo"));
                crate::local_mcp::app_moved(&to.join("Contents/MacOS/kumo"), false);
            }
            Ok(())
        }
        Install::WindowsSetup => {
            // Setup closes this Kumo (Restart Manager) if it is still running, installs over it
            // and starts the new one (`/relaunch=1`, see kumo.iss).
            let mut setup = Command::new(file);
            setup.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/relaunch=1"]);
            setup
                .spawn()
                .map(drop)
                .map_err(|e| format!("cannot start the installer: {e}"))
        }
        _ => Err("Kumo cannot install updates here".into()),
    }
}

/// Moves `bundle` aside to `old`, then `new` to `to`; puts the old one back on failure.
fn swap_bundle(bundle: &Path, to: &Path, new: &Path, old: &Path) -> Result<(), String> {
    if !bundle.exists() {
        return std::fs::rename(new, to).map_err(|e| e.to_string());
    }
    if let Err(e) = std::fs::rename(bundle, old) {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            return Err(
                "macOS did not let Kumo replace itself: allow it in System Settings → \
                 Privacy & Security → App Management"
                    .into(),
            );
        }
        return Err(format!("cannot replace {}: {e}", bundle.display()));
    }
    if let Err(e) = std::fs::rename(new, to) {
        let _ = std::fs::rename(old, bundle);
        return Err(format!("cannot put the new {BUNDLE} in place: {e}"));
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|e| format!("cannot start {:?}: {e}", command.get_program()))?;
    if !output.status.success() {
        return Err(format!(
            "{:?} failed: {}",
            command.get_program(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// macOS, when the app quits: a `Kumo.app` becomes `Better Kumo Desktop.app`. Not at start,
/// where a relaunch would drop the `kumospace://` Apple Event that opened it. `atexit`, because
/// AppKit's Quit ends the process with `exit` without returning from the event loop.
#[cfg(target_os = "macos")]
pub fn rename_bundle_at_exit() {
    extern "C" fn at_exit() {
        rename_bundle();
    }
    unsafe extern "C" {
        fn atexit(f: extern "C" fn()) -> std::ffi::c_int;
    }
    // SAFETY: registers a plain function; it runs once, on exit.
    unsafe { atexit(at_exit) };
}

#[cfg(target_os = "macos")]
fn rename_bundle() {
    if INSTALLED.get().is_some() {
        return;
    }
    let Install::MacApp {
        bundle,
        homebrew: false,
    } = Install::current()
    else {
        return;
    };
    let Some(renamed) = renamed(&bundle) else {
        return;
    };
    // Another account's Kumo (its own KUMO_DATA_DIR) would lose the path it runs from.
    if another_kumo_runs_from(&bundle) {
        return;
    }
    match std::fs::rename(&bundle, &renamed) {
        Ok(()) => {
            let exe = renamed.join("Contents/MacOS/kumo");
            crate::bundled::repair_start_at_login(&exe);
            crate::local_mcp::app_moved(&exe, true);
        }
        // A quarantined download runs from a read-only copy.
        Err(e) => eprintln!("kumo: cannot rename {}: {e}", bundle.display()),
    }
}

#[cfg(target_os = "macos")]
fn another_kumo_runs_from(bundle: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    let Ok(mut system) = sysinfo::System::new() else {
        return true;
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let me = sysinfo::Pid::from_u32(std::process::id());
    // No list (not even this one): nothing shows that no other Kumo runs.
    if !system.processes().contains_key(&me) {
        return true;
    }
    let kumo = bundle.join("Contents/MacOS/kumo");
    system.processes().iter().any(|(pid, p)| {
        // `bundle` is canonical; another one may have started through a symlink or `/tmp`.
        *pid != me && p.exe().and_then(|e| e.canonicalize().ok()).as_deref() == Some(kumo.as_path())
    })
}

/// Where this run installed an update, when that is not where it runs from.
static INSTALLED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn renamed(bundle: &Path) -> Option<PathBuf> {
    if bundle.file_name()? != OLD_BUNDLE {
        return None;
    }
    let renamed = bundle.with_file_name(BUNDLE);
    (!renamed.exists()).then_some(renamed)
}

/// After a macOS update: starts the new bundle, which waits for this one to quit.
pub fn relaunch() {
    let bundle = match (INSTALLED.get(), Install::current()) {
        (Some(installed), _) => Some(installed.clone()),
        (None, Install::MacApp { bundle, .. }) => Some(bundle),
        _ => None,
    };
    if let Some(bundle) = bundle {
        let _ = Command::new("open")
            .arg("-n")
            .arg(&bundle)
            .args(["--args", "--after-update", &std::process::id().to_string()])
            .spawn();
    }
}

/// Started by the Kumo it replaces: wait for that one to quit before claiming the one-copy lock.
///
/// One that will not quit is killed: holding the lock, it would get this one's arguments and
/// this one would quit too, leaving no Kumo running.
pub fn wait_for_previous(args: &[String]) {
    let Some(pid) = args
        .iter()
        .skip_while(|a| *a != "--after-update")
        .nth(1)
        .and_then(|p| p.parse::<usize>().ok())
    else {
        return;
    };
    let name = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(ToOwned::to_owned))
        .unwrap_or_else(|| "kumo".into());
    let started = std::time::Instant::now();
    let outcome = outlast(sysinfo::Pid::from(pid), &name, QUIT_PATIENCE);
    eprintln!(
        "kumo: after the update, the previous Kumo ({pid}) {outcome:?} in {:.1} s",
        started.elapsed().as_secs_f32()
    );
}

/// `UpdateInstalled` waits for draft saving before starting this one.
const QUIT_PATIENCE: Duration = Duration::from_secs(10);
const KILL_PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
enum Outlasted {
    Quit,
    Killed,
    Stuck,
}

fn outlast(pid: sysinfo::Pid, name: &std::ffi::OsStr, patience: Duration) -> Outlasted {
    let Ok(mut system) = sysinfo::System::new() else {
        return Outlasted::Stuck;
    };
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    let Some(born) = system.process(pid).map(sysinfo::Process::start_time) else {
        return Outlasted::Quit;
    };
    if gone_within(&mut system, pid, born, patience) {
        return Outlasted::Quit;
    }
    let killed = system
        .process(pid)
        .filter(|p| p.name() == name && p.start_time() == born)
        .is_some_and(sysinfo::Process::kill);
    if killed && gone_within(&mut system, pid, born, KILL_PATIENCE) {
        Outlasted::Killed
    } else {
        Outlasted::Stuck
    }
}

/// Whether the process `pid` that started at `born` ends within `wait`; a new process that got
/// its pid does not count.
fn gone_within(system: &mut sysinfo::System, pid: sysinfo::Pid, born: u64, wait: Duration) -> bool {
    let deadline = std::time::Instant::now() + wait;
    loop {
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        // A killed child of this process stays a zombie until reaped.
        let alive = system.process(pid).is_some_and(|p| {
            p.start_time() == born && p.status() != sysinfo::ProcessStatus::Zombie
        });
        if !alive {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Day-old staging folders are abandoned (Setup's on Windows, a failed swap on macOS).
pub fn clean_up() {
    const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);
    let Some(entries) = Install::current()
        .staging_parent()
        .and_then(|p| std::fs::read_dir(p).ok())
    else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if !entry.file_name().to_string_lossy().starts_with(STAGING) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > ABANDONED);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The Mac's own processor, not this build's: an Intel build under Rosetta updates to Apple
/// Silicon.
fn mac_arch() -> &'static str {
    if std::env::consts::ARCH == "aarch64" || runs_under_rosetta() {
        "arm64"
    } else {
        "x64"
    }
}

#[cfg(target_os = "macos")]
fn runs_under_rosetta() -> bool {
    Command::new("sysctl")
        .args(["-in", "sysctl.proc_translated"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
}

#[cfg(not(target_os = "macos"))]
fn runs_under_rosetta() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_github_redirects_to() {
        assert_eq!(
            version_in_location(
                "https://github.com/IgorKravtsov/better-kumo-app/releases/tag/v0.2.29"
            )
            .as_deref(),
            Some("0.2.29")
        );
        assert_eq!(
            version_in_location("https://github.com/IgorKravtsov/better-kumo-app/releases"),
            None
        );
        assert!(is_newer("0.2.10", "0.2.9"));
        assert!(!is_newer("0.2.9", "0.2.9"));
        assert!(!is_newer("junk", "0.2.9"));
    }

    #[test]
    fn tells_how_kumo_was_installed() {
        let root = std::env::temp_dir().join(format!("kumo-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("Applications/Kumo.app/Contents/MacOS/kumo");
        assert_eq!(
            Install::detect(&app, &root),
            Install::MacApp {
                bundle: root.join("Applications/Kumo.app"),
                homebrew: false
            }
        );
        std::fs::create_dir_all(root.join("opt/homebrew/Caskroom/better-kumo-desktop")).unwrap();
        assert_eq!(
            Install::detect(&app, &root).way(),
            Way::Command("brew update && brew upgrade --cask better-kumo-desktop")
        );
        let renamed = root.join("Applications/Better Kumo Desktop.app/Contents/MacOS/kumo");
        assert_eq!(
            Install::detect(&renamed, &root),
            Install::MacApp {
                bundle: root.join("Applications/Better Kumo Desktop.app"),
                homebrew: true
            }
        );
        assert_eq!(
            Install::detect(&root.join("usr/lib/kumo/kumo"), &root),
            Install::Apt
        );
        assert_eq!(
            Install::detect(Path::new("/x/core/target/release/kumo"), &root),
            Install::Source
        );
        let programs = root.join("Programs/Kumo");
        std::fs::create_dir_all(&programs).unwrap();
        assert_eq!(
            Install::detect(&programs.join("Kumo.exe"), &root),
            Install::Folder
        );
        std::fs::write(programs.join("unins000.exe"), "").unwrap();
        assert_eq!(
            Install::detect(&programs.join("Kumo.exe"), &root),
            Install::WindowsSetup
        );
        assert_eq!(
            Install::WindowsSetup.asset("1.2.3").as_deref(),
            Some("Better-Kumo-Desktop-Windows-x64-1.2.3-Setup.exe")
        );
        assert_eq!(Install::Source.way(), Way::Never);
        let _ = std::fs::remove_dir_all(root);
    }

    // Better Kumo's test key and its signature of "hello" (kumo-desktop's tests).
    const TEST_KEY: &str = "untrusted comment: minisign public key 4B4CCD9D5A105E88\nRWSIXhBanc1MSz8ogsvByfpLh3GmdE/9rkn0ivE9Fl6u0sLq/tNh2EIU\n";
    const TEST_SIGNATURE: &str = "untrusted comment: signature from minisign secret key\nRUSIXhBanc1MS6cbqVTzLBR/X2So/OL+AOq/veIoNZKHCAOgwuuXccnutrmo8todz9x2Hn0OKHdSMREZEKd4EZ2zq+hTsudBkgA=\ntrusted comment: timestamp:1795518136\tfile:Better-Kumo-macOS-9.9.9.zip\thashed\ngbaAyfS4Hnzxb4Tki+7XCXsCsqlI61dnE8fWRl8HQNqWSeBn4upt37ZlTJZwIFGv51BaKVRoUmaH1L6TUn/vCQ==\n";

    #[test]
    fn accepts_only_a_signed_file_with_its_own_name() {
        assert!(PublicKey::decode(PUBLIC_KEY).is_ok());
        let name = "Better-Kumo-macOS-9.9.9.zip";
        assert_eq!(verify(TEST_KEY, b"hello", TEST_SIGNATURE, name), Ok(()));
        assert!(verify(TEST_KEY, b"hellO", TEST_SIGNATURE, name).is_err());
        assert!(
            verify(
                TEST_KEY,
                b"hello",
                TEST_SIGNATURE,
                "Better-Kumo-Desktop-macOS-arm64-9.9.9.zip"
            )
            .is_err()
        );
        assert!(verify(PUBLIC_KEY, b"hello", TEST_SIGNATURE, name).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn ends_a_previous_kumo_that_does_not_quit() {
        let mut quick = Command::new("sleep").arg("0.2").spawn().unwrap();
        let pid = sysinfo::Pid::from(quick.id() as usize);
        std::thread::spawn(move || quick.wait());
        assert_eq!(
            outlast(pid, "sleep".as_ref(), Duration::from_secs(5)),
            Outlasted::Quit
        );

        let mut stuck = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = sysinfo::Pid::from(stuck.id() as usize);
        let mut system = sysinfo::System::new().unwrap();
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let born = system.process(pid).unwrap().start_time();
        // A process that started at another time is someone else at a reused pid.
        assert!(gone_within(&mut system, pid, born + 1, Duration::ZERO));
        assert!(!gone_within(&mut system, pid, born, Duration::ZERO));
        assert_eq!(
            outlast(pid, "kumo".as_ref(), Duration::from_millis(300)),
            Outlasted::Stuck
        );
        assert_eq!(
            outlast(pid, "sleep".as_ref(), Duration::from_millis(300)),
            Outlasted::Killed
        );
        assert!(!stuck.wait().unwrap().success());
    }

    #[test]
    fn renames_only_a_kumo_app_with_its_new_name_free() {
        let dir = std::env::temp_dir().join(format!("kumo-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("Kumo.app");
        assert_eq!(renamed(&old), Some(dir.join("Better Kumo Desktop.app")));
        assert_eq!(renamed(&dir.join("Better Kumo Desktop.app")), None);
        std::fs::create_dir_all(dir.join("Better Kumo Desktop.app")).unwrap();
        assert_eq!(renamed(&old), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn swaps_the_app_bundle_and_keeps_the_old_one_aside() {
        let dir = std::env::temp_dir().join(format!("kumo-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bundle, new, old) = (
            dir.join("Kumo.app"),
            dir.join("new.app"),
            dir.join("old.app"),
        );
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("v"), "1").unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("v"), "2").unwrap();
        swap_bundle(&bundle, &bundle, &new, &old).unwrap();
        assert_eq!(std::fs::read_to_string(bundle.join("v")).unwrap(), "2");
        assert_eq!(std::fs::read_to_string(old.join("v")).unwrap(), "1");

        // An update of a `Kumo.app` lands under the new name.
        let _ = std::fs::remove_dir_all(&old);
        let to = dir.join("Better Kumo Desktop.app");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("v"), "3").unwrap();
        swap_bundle(&bundle, &to, &new, &old).unwrap();
        assert!(!bundle.exists());
        assert_eq!(std::fs::read_to_string(to.join("v")).unwrap(), "3");
        assert_eq!(std::fs::read_to_string(old.join("v")).unwrap(), "2");
        let _ = std::fs::remove_dir_all(dir);
    }
}
