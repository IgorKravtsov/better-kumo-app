#![cfg_attr(windows, windows_subsystem = "windows")]

mod actions;
mod icon;
mod kumospace;
mod launch_agents;
mod relay;
mod settings;
mod supervisor;
mod updater;
mod view;
mod windows;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, WindowsEnableMode};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::WindowId;
use tokio::sync::watch;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};

use actions::{Action, Link, Section, Setting};
use kumo_core::desktop::{AgentAccess, AutoUpdate};
use kumo_relay::Relay;
use kumo_relay::diagnostics::log_path;
use kumospace::{DesktopAppState, Kumospace};
use relay::ConfiguredRelay;
use supervisor::{Shared, Status, Supervisor};
use updater::{UpdateState, Updater};
use view::{Gatherer, SettingsView};
use windows::{Kind, UserEvent, Windows};

const APP_NAME: &str = "Better Kumo";

struct Items {
    kumospace: MenuItem,
    relay: MenuItem,
    meetings: MenuItem,
    version: MenuItem,
    open_kumospace: MenuItem,
    restart: MenuItem,
    record_now: MenuItem,
    pause_recording: MenuItem,
    pause_transcription: MenuItem,
    mcp_outdated: MenuItem,
    settings: MenuItem,
    guide: MenuItem,
    log: MenuItem,
    report: MenuItem,
    update: MenuItem,
    update_in_terminal: MenuItem,
    quit: MenuItem,
}

fn place(menu: &Menu, item: &MenuItem, anchor: &MenuId, before: bool, shown: bool) {
    let entries = menu.items();
    let at = |id: &MenuId| entries.iter().position(|e| e.id() == id);
    match (shown, at(item.id())) {
        (true, None) => {
            if let Some(anchor) = at(anchor) {
                let _ = menu.insert(item, if before { anchor } else { anchor + 1 });
            }
        }
        (false, Some(_)) => {
            let _ = menu.remove(item);
        }
        _ => {}
    }
}

/// Runs after the previous instance has quit, so it never moves a log that process still writes.
fn keep_logs_small() {
    // A log missing after a move whose reopen failed (a full disk) is reopened on a later pass.
    let check = || {
        let logs = kumo_relay::Config::load(&kumo_relay::config::default_config_path())
            .ok()
            .and_then(|c| c.logs.validated().ok())
            .unwrap_or_default();
        let path = log_path();
        kumo_relay::diagnostics::rotate(&path, &logs, std::time::SystemTime::now())
            || !path.exists()
    };
    // Also retried while a reopen failed, whatever the file is doing meanwhile.
    let mut pending = check() && !redirect_logs();
    std::thread::spawn(move || {
        use std::io::Write;
        let mut ticks = 0u32;
        loop {
            if ticks.is_multiple_of(6) {
                // Not eprintln!: it panics when the disk is full, which would end this thread.
                let stamp = jiff::Zoned::now().strftime("%Y-%m-%d %H:%M %Z");
                let _ = writeln!(std::io::stderr(), "--- {stamp} ---");
            }
            std::thread::sleep(Duration::from_secs(10 * 60));
            ticks += 1;
            if check() || pending {
                pending = !redirect_logs();
            }
        }
    });
}

fn open_log() -> Option<std::fs::File> {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
}

/// False when stdout or stderr could not be pointed at the log; the caller tries again later.
#[cfg(unix)]
fn redirect_logs() -> bool {
    use std::os::fd::AsRawFd;
    let Some(file) = open_log() else {
        return false;
    };
    // stdout and stderr get their own copies, and the old ones close: a reopen leaks nothing.
    let err = unsafe { libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) };
    let out = unsafe { libc::dup2(file.as_raw_fd(), libc::STDOUT_FILENO) };
    err >= 0 && out >= 0
}

/// Windows has no dup2: the standard handles are set to the new file, and the file opened the
/// time before is closed, so a rotated or pruned log does not stay open until the app quits.
/// Rust writes look the handle up on every write under the stdout/stderr locks, so with both
/// locks held no write can still be using the old one.
#[cfg(windows)]
fn redirect_logs() -> bool {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    use std::sync::Mutex;
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    static OPEN: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let Some(file) = open_log() else {
        return false;
    };
    let mut out = std::io::stdout().lock();
    let _err = std::io::stderr().lock();
    let _ = out.flush();
    let handle = file.as_raw_handle();
    let set = unsafe {
        SetStdHandle(STD_ERROR_HANDLE, handle) != 0 && SetStdHandle(STD_OUTPUT_HANDLE, handle) != 0
    };
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if set {
        // Drops the previous file, closing its handle; nothing points at it any more.
        *open = Some(file);
    } else if let Some(previous) = open.as_ref() {
        // Back to the previous file, so the new handle can close with `file`.
        let previous = previous.as_raw_handle();
        unsafe {
            SetStdHandle(STD_ERROR_HANDLE, previous);
            SetStdHandle(STD_OUTPUT_HANDLE, previous);
        }
    } else {
        // Nothing to go back to: keep the file open rather than leave a handle that closed.
        *open = Some(file);
    }
    set
}

#[cfg(not(any(unix, windows)))]
fn redirect_logs() -> bool {
    true
}

fn autostart() -> Option<AutoLaunch> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    // auto-launch writes the Windows Run value as a command line without quoting the path.
    let exe = if cfg!(windows) {
        format!("\"{exe}\"")
    } else {
        exe.into_owned()
    };
    AutoLaunchBuilder::new()
        .set_app_name("better-kumo")
        .set_app_path(&exe)
        // HKCU like the installer's entry; the default tries HKLM first when elevated.
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()
        .ok()
}

/// The switches the app owns, shared by its windows and the Settings page in a browser.
struct Switches {
    keep_open: Arc<AtomicBool>,
    /// Cached: asking the system on every refresh can be slow.
    login: AtomicBool,
    settings_path: std::path::PathBuf,
    /// Saving and the live value change together, so two calls cannot leave them disagreeing.
    keep_open_write: Mutex<()>,
}

impl Switches {
    fn login(&self) -> bool {
        self.login.load(Ordering::Relaxed)
    }
}

impl kumo_relay::DesktopSwitches for Switches {
    fn start_at_login(&self) -> bool {
        let on = autostart()
            .and_then(|a| a.is_enabled().ok())
            .unwrap_or(self.login());
        self.login.store(on, Ordering::Relaxed);
        on
    }

    fn set_start_at_login(&self, on: bool) -> anyhow::Result<()> {
        let auto = autostart().ok_or_else(|| anyhow::anyhow!("not available on this system"))?;
        let result = if on { auto.enable() } else { auto.disable() };
        self.login
            .store(auto.is_enabled().unwrap_or(self.login()), Ordering::Relaxed);
        Ok(result?)
    }

    fn keep_kumospace_open(&self) -> bool {
        self.keep_open.load(Ordering::Relaxed)
    }

    fn set_keep_kumospace_open(&self, on: bool) -> anyhow::Result<()> {
        let _write = self
            .keep_open_write
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        settings::set_keep_kumospace_open(&self.settings_path, on)?;
        self.keep_open.store(on, Ordering::Relaxed);
        Ok(())
    }
}

fn build_menu(updater: &Updater) -> (Menu, Items) {
    let items = Items {
        // Enabled, because macOS greys out the text of disabled items.
        kumospace: MenuItem::new("Kumospace: starting…", true, None),
        relay: MenuItem::new("Phone control: starting…", true, None),
        meetings: MenuItem::new("Meetings: starting…", true, None),
        version: MenuItem::new(
            format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION")),
            true,
            None,
        ),
        open_kumospace: MenuItem::new("Open Kumospace", true, None),
        restart: MenuItem::new("Restart Kumospace for phone control", true, None),
        record_now: MenuItem::new("Start recording now", false, None),
        pause_recording: MenuItem::new("Pause recording", false, None),
        pause_transcription: MenuItem::new("Pause transcription", false, None),
        mcp_outdated: MenuItem::new("", true, None),
        settings: MenuItem::new("Settings…", true, None),
        guide: MenuItem::new("Setup guide…", true, None),
        log: MenuItem::new("Open log", true, None),
        report: MenuItem::new("Report a problem…", true, None),
        update: MenuItem::new("Check for updates", true, None),
        update_in_terminal: MenuItem::new(
            // muda reads a single `&` as a mnemonic marker, which would show `&&` as `&`.
            format!(
                "Update in Terminal: {}",
                updater
                    .install
                    .terminal_command()
                    .unwrap_or_default()
                    .replace('&', "&&")
            ),
            true,
            None,
        ),
        quit: MenuItem::new(format!("Quit {APP_NAME}"), true, None),
    };
    let help = Submenu::with_items("Help", true, &[&items.guide, &items.report, &items.log])
        .expect("help submenu");
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &items.kumospace,
        &items.relay,
        &items.meetings,
        &PredefinedMenuItem::separator(),
        &items.open_kumospace,
        &items.record_now,
        &items.pause_recording,
        &items.pause_transcription,
        &PredefinedMenuItem::separator(),
        &items.settings,
        &help,
        &PredefinedMenuItem::separator(),
        &items.version,
        &items.update,
        &items.quit,
    ]);
    (menu, items)
}

fn refresh(menu: &Menu, items: &Items, status: &Status<Arc<Relay>>, keep_open: bool) {
    let kumospace = match status.desktop_app {
        DesktopAppState::NotInstalled => "Kumospace: not installed",
        DesktopAppState::NotRunning if keep_open => "Kumospace: starting…",
        DesktopAppState::NotRunning => "Kumospace: closed",
        DesktopAppState::RunningWithoutPort { .. } => "Kumospace: opened without phone control",
        DesktopAppState::Running => "Kumospace: running",
    };
    items.kumospace.set_text(kumospace);
    place(
        menu,
        &items.restart,
        items.open_kumospace.id(),
        false,
        matches!(
            status.desktop_app,
            DesktopAppState::RunningWithoutPort { .. }
        ),
    );
    let relay = match (&status.relay, &status.problem) {
        (Some(relay), _) => {
            let relay = relay.status();
            let desktop = if relay.phone_in_call {
                "phone is in the call"
            } else if relay.desktop_connected {
                "desktop connected"
            } else {
                "waiting for desktop"
            };
            let phones = match relay.phones {
                0 => String::new(),
                1 => " · 1 phone".into(),
                n => format!(" · {n} phones"),
            };
            format!("Phone control: {desktop}{phones}")
        }
        (None, Some(problem)) => {
            let short: String = problem.chars().take(60).collect();
            format!("Problem: {short}")
        }
        (None, None) => "Phone control: starting…".into(),
    };
    items.relay.set_text(relay);

    let meetings = status.relay.as_ref().and_then(|r| r.meetings());
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    items.meetings.set_text(match &meetings {
        Some(m) => m.summary(now_ms),
        None => "Meetings: need the desktop app".into(),
    });
    let ready = meetings.as_ref().is_some_and(|m| m.module.is_ready());
    let recording = status.relay.as_ref().is_some_and(|r| r.meeting_recording());
    let paused = status.relay.as_ref().is_some_and(|r| r.meeting_paused());
    items.record_now.set_enabled(ready);
    items.record_now.set_text(if recording || paused {
        "Stop recording"
    } else {
        "Start recording now"
    });
    items
        .pause_recording
        .set_enabled(ready && (recording || paused));
    items.pause_recording.set_text(if paused {
        "Continue recording"
    } else {
        "Pause recording"
    });
    let transcription_paused = status
        .relay
        .as_ref()
        .is_some_and(|r| r.transcription_paused());
    items.pause_transcription.set_enabled(ready);
    items.pause_transcription.set_text(if transcription_paused {
        "Resume transcription"
    } else {
        "Pause transcription"
    });
}

/// An AI agent, or a standalone `kumo-mcp serve-http`, keeps an old kumo-mcp running after an
/// update until it restarts.
fn refresh_mcp(menu: &Menu, items: &Items, status: &Status<Arc<Relay>>) {
    let stale = status.relay.as_ref().and_then(|r| r.stale_mcp());
    if let Some(stale) = &stale {
        let version = if stale.version.is_empty() {
            String::new()
        } else {
            format!(" {}", stale.version)
        };
        items.mcp_outdated.set_text(format!(
            "⚠ kumo-mcp{version} is out of date · restart agent or server"
        ));
    }
    place(
        menu,
        &items.mcp_outdated,
        items.settings.id(),
        true,
        stale.is_some(),
    );
}

fn refresh_update(
    menu: &Menu,
    items: &Items,
    updater: &Updater,
    state: &UpdateState,
    deferred: bool,
) {
    let (text, enabled) = match state {
        UpdateState::Installed(_) if deferred => (
            "Update ready · restarts after the meeting, or now".into(),
            true,
        ),
        UpdateState::Unknown => ("Check for updates".into(), true),
        UpdateState::Checking => ("Checking for updates…".into(), false),
        UpdateState::UpToDate => ("Up to date · check again".into(), true),
        UpdateState::Available(v) if updater.install.downloads_only(v) => {
            (format!("Version {v} is out · open downloads"), true)
        }
        UpdateState::Available(v) => (format!("Update to {v} and restart"), true),
        UpdateState::Downloading { version, percent } => {
            (format!("Downloading {version}… {percent}%"), false)
        }
        UpdateState::Installing(v) => (format!("Installing {v}…"), false),
        UpdateState::Installed(_) => ("Restarting…".into(), false),
        UpdateState::InTerminal { .. } => {
            ("Updating in Terminal… · click if it stopped".into(), true)
        }
        UpdateState::Failed { error, .. } => {
            let short: String = error.chars().take(50).collect();
            (format!("Update failed: {short} · try again"), true)
        }
    };
    items.update.set_text(text);
    items.update.set_enabled(enabled);

    let in_terminal = state.offered().is_some() && updater.install.terminal_command().is_some();
    place(
        menu,
        &items.update_in_terminal,
        items.update.id(),
        false,
        in_terminal,
    );
}

struct WindowContext<'a> {
    windows: &'a mut Windows,
    gatherer: &'a mut Gatherer,
    target: &'a EventLoopWindowTarget<UserEvent>,
    proxy: &'a EventLoopProxy<UserEvent>,
    status: &'a Status<Arc<Relay>>,
    runtime: &'a tokio::runtime::Runtime,
    settings_path: &'a std::path::Path,
    in_office: bool,
}

/// The Settings window loads `http://127.0.0.1:<port>/settings`; a Relay bound to another address
/// does not serve it there, and something else might.
fn relay_key(relay: &Arc<Relay>) -> usize {
    Arc::as_ptr(relay) as usize
}

fn office_of(cell: &Mutex<(usize, bool)>, status: &Status<Arc<Relay>>) -> bool {
    let checked = cell.lock().map(|c| *c).unwrap_or_default();
    status
        .relay
        .as_ref()
        .is_some_and(|r| relay_key(r) == checked.0 && checked.1)
}

fn settings_on_loopback(relay: &Relay) -> bool {
    relay
        .config()
        .and_then(|c| c.bind_address().parse::<std::net::SocketAddr>().ok())
        .is_some_and(|a| {
            a.ip() == std::net::Ipv4Addr::LOCALHOST || a.ip() == std::net::Ipv4Addr::UNSPECIFIED
        })
}

impl WindowContext<'_> {
    fn show(&mut self, kind: Kind, section: Option<Section>) {
        // Settings is a Relay page, so before the Relay runs only the guide can open.
        let kind = match &self.status.relay {
            Some(relay) if kind == Kind::Settings && !settings_on_loopback(relay) => {
                eprintln!(
                    "window: relay.toml's `listen` is not on this computer; no Settings window"
                );
                Kind::Guide
            }
            None => Kind::Guide,
            Some(_) => kind,
        };
        let anchor = section.map(Section::anchor);
        let port = self.status.port;
        if let Err(e) = self
            .windows
            .show(kind, port, anchor, self.target, self.proxy)
        {
            eprintln!("window: {e:#}");
            // No system WebView (WebView2 missing on an older Windows 10): Settings still works in
            // the browser, as before the windows existed.
            if kind == Kind::Settings {
                let anchor = anchor.map(|a| format!("#{a}")).unwrap_or_default();
                let _ = open::that(format!("http://127.0.0.1:{port}/settings{anchor}"));
            } else {
                let _ = open::that(
                    "https://github.com/IgorKravtsov/better-kumo-app/blob/main/docs/install.md#61-install-better-kumo",
                );
            }
        }
        self.gatherer.refresh_soon();
    }

    fn guide_done(&self) {
        if let Err(e) = settings::set_setup_guide_done(self.settings_path) {
            eprintln!("settings: {e:#}");
        }
    }

    fn closed(&mut self, id: WindowId) {
        // Closing the guide once Kumospace is connected counts as done: the rest is optional.
        let connected = self.in_office
            && self
                .status
                .relay
                .as_ref()
                .is_some_and(|r| r.status().desktop_connected);
        if self.windows.kind(id) == Some(Kind::Guide) && connected {
            self.guide_done();
        }
        self.windows.close(id, self.target);
    }
}

fn apply(action: Action, from: WindowId, cx: &mut WindowContext, switches: &Switches) {
    let relay = cx.status.relay.clone();
    match action {
        Action::Ready => {
            cx.windows.loaded(from);
            cx.gatherer.refresh_soon();
        }
        Action::Drag => cx.windows.drag(from),
        Action::Zoom => cx.windows.zoom(from),
        Action::Finish => cx.closed(from),
        Action::Open { link } => {
            let target = match link {
                Link::Log => Some(log_path()),
                Link::MeetingsFolder => relay.as_ref().and_then(|r| r.meetings_folder()),
                _ => None,
            };
            match (link.url(), target) {
                (Some(url), _) => {
                    let _ = open::that(url);
                }
                (None, Some(path)) => {
                    // The folder setting takes any path: never open a file that sits there.
                    if link == Link::MeetingsFolder
                        && (std::fs::create_dir_all(&path).is_err() || !path.is_dir())
                    {
                        eprintln!("meetings: {} is not a folder", path.display());
                    } else {
                        let _ = open::that(path);
                    }
                }
                (None, None) => {}
            }
        }
        Action::OpenKumospace => {
            if let Err(e) = kumospace::launch() {
                eprintln!("kumospace: launch failed: {e:#}");
            }
        }
        Action::RestartKumospace => {
            std::thread::spawn(|| {
                if let Err(e) = kumospace::restart_with_port() {
                    eprintln!("kumospace: restart failed: {e:#}");
                }
            });
        }
        Action::InstallMeetings => {
            if let Some(relay) = &relay
                && let Err(e) = relay.install_meetings_module()
            {
                eprintln!("meetings: {e:#}");
            }
        }
        Action::ShowPairing => {
            if let Some(relay) = relay
                && let Some(config) = relay.config().cloned()
            {
                cx.runtime
                    .spawn(async move { relay.open_for_pairing(&config).await });
            }
            cx.gatherer.refresh_soon();
        }
        Action::Set { setting, on } => {
            set(setting, on, relay.as_deref(), switches);
            // The page flipped its switch already; the state it gets back shows what really happened.
            cx.windows.resend_all();
            cx.gatherer.refresh_soon();
        }
        Action::OpenSettings { section } => cx.show(Kind::Settings, section),
        Action::OpenGuide => cx.show(Kind::Guide, None),
    }
}

fn set(setting: Setting, on: bool, relay: Option<&Relay>, switches: &Switches) {
    use kumo_relay::DesktopSwitches;
    match setting {
        Setting::Agents => {
            let path = AgentAccess::default_path();
            if let Err(e) = (AgentAccess { enabled: on }).save(&path) {
                eprintln!("agents setting: {e}");
            }
        }
        Setting::StartAtLogin => {
            if let Err(e) = switches.set_start_at_login(on) {
                eprintln!("autostart: {e:#}");
            }
        }
        Setting::KeepKumospaceOpen => {
            if let Err(e) = switches.set_keep_kumospace_open(on) {
                eprintln!("settings: {e:#}");
            }
        }
        Setting::AutoUpdate => {
            let path = AutoUpdate::default_path();
            if let Err(e) = (AutoUpdate { enabled: on }).save(&path) {
                eprintln!("auto-update setting: {e}");
            }
        }
        Setting::MeetingsAutoStart => {
            if let Some(relay) = relay
                && let Err(e) = relay.set_meetings_auto_start(on)
            {
                eprintln!("meetings: {e:#}");
            }
        }
    }
}

fn main() {
    let foreground = std::env::args().any(|a| a == "--foreground");
    if foreground {
        eprintln!("{APP_NAME}: logging to the terminal");
    } else {
        redirect_logs();
    }
    eprintln!("{APP_NAME} {} starting", env!("CARGO_PKG_VERSION"));
    updater::wait_for_previous();
    if !foreground {
        keep_logs_small();
    }
    launch_agents::restart_stale();
    updater::clean_up();

    let settings_path = settings::path();
    // Signed in, as `ConfiguredRelay::configured_port` requires: a relay.toml alone may be left by a
    // first run that stopped before sign-in.
    let configured = kumo_relay::Config::load(&kumo_relay::config::default_config_path())
        .is_ok_and(|c| kumo_relay::is_signed_in(&c));
    let guide_at_start = settings::guide_at_start(&settings_path, configured).unwrap_or_else(|e| {
        eprintln!("settings: {e:#}");
        false
    });
    let keep_open = Arc::new(AtomicBool::new(settings::keep_kumospace_open(
        &settings_path,
    )));
    let switches = Arc::new(Switches {
        keep_open: keep_open.clone(),
        login: AtomicBool::new(
            autostart()
                .and_then(|a| a.is_enabled().ok())
                .unwrap_or(false),
        ),
        settings_path: settings_path.clone(),
        keep_open_write: Mutex::new(()),
    });
    let status: Shared<Arc<Relay>> = Arc::new(Mutex::new(Status::default()));
    let (stop_tx, stop_rx) = watch::channel(false);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.spawn(
        Supervisor {
            status: status.clone(),
            shutdown: stop_rx,
            app: Kumospace,
            relays: ConfiguredRelay::new(),
            keep_open: keep_open.clone(),
        }
        .run(),
    );
    let updater = Updater::new();
    runtime.spawn(updater.clone().run());
    let terminated = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        // The terminal update stops the app with SIGTERM; quit as from the menu, not abruptly.
        let terminated = terminated.clone();
        runtime.spawn(async move {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
                sigterm.recv().await;
                terminated.store(true, Ordering::Relaxed);
            }
        });
    }

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let mut windows = Windows::new(settings_path.clone());
    let mut gatherer = Gatherer::new();
    let mut last_view: Option<Instant> = None;
    let mut open_windows = (false, false);
    // The Relay a Settings window was opened for; a page of another instance is not trusted.
    let mut settings_relay: Option<usize> = None;
    // The Relay instance the last office check was for, and its answer: a late answer about an
    // instance that has since been replaced must not count for the new one.
    let in_office: Arc<Mutex<(usize, bool)>> = Arc::new(Mutex::new((0, false)));
    let checking_office = Arc::new(AtomicBool::new(false));
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let mut tray: Option<TrayIcon> = None;
    let mut items: Option<Items> = None;
    let mut tray_menu: Option<Menu> = None;
    let mut auto_installing = false;
    let mut auto_tried: Option<String> = None;
    let mut quitting: Option<Instant> = None;
    let menu_events = MenuEvent::receiver();

    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(500));
        match &event {
            // Quit from the Dock ends the app without closing its windows first.
            Event::LoopDestroyed => windows.remember_sizes(),
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(_) | WindowEvent::Moved(_),
                ..
            } => windows.track_frame(*window_id),
            _ => {}
        }
        if let Event::NewEvents(StartCause::Init) = event {
            let (menu, built) = build_menu(&updater);
            tray_menu = Some(menu.clone());
            let builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(APP_NAME);
            #[cfg(target_os = "macos")]
            let builder = builder.with_icon_templated(icon::tray());
            #[cfg(not(target_os = "macos"))]
            let builder = builder.with_icon(icon::tray());
            tray = builder.build().ok();
            items = Some(built);
            if guide_at_start {
                let snapshot = status.lock().map(|s| s.clone()).unwrap_or_default();
                if let Err(e) = windows.show(Kind::Guide, snapshot.port, None, target, &proxy) {
                    eprintln!("window: {e:#}");
                }
            }
        }

        if quitting.is_none() && terminated.load(Ordering::Relaxed) {
            windows.remember_sizes();
            let _ = stop_tx.send(true);
            quitting = Some(Instant::now());
        }
        if let Some(started) = quitting {
            let stopped = status.lock().map(|s| s.relay.is_none()).unwrap_or(true);
            // Exiting between the two renames of the app swap would leave no app in place.
            let installing = updater.install.installs_by_itself()
                && matches!(updater.state(), UpdateState::Installing(_))
                && started.elapsed() < Duration::from_secs(120);
            let restarting =
                launch_agents::close_and_busy() && started.elapsed() < Duration::from_secs(30);
            if !installing && !restarting && (stopped || started.elapsed() > Duration::from_secs(4))
            {
                tray.take();
                *control_flow = ControlFlow::Exit;
            }
            return;
        }

        let Some(items) = items.as_ref() else { return };
        let snapshot = status.lock().map(|s| s.clone()).unwrap_or_default();
        if let Some(menu) = &tray_menu {
            refresh(menu, items, &snapshot, keep_open.load(Ordering::Relaxed));
            refresh_mcp(menu, items, &snapshot);
        }

        let mut cx = WindowContext {
            windows: &mut windows,
            gatherer: &mut gatherer,
            target,
            proxy: &proxy,
            status: &snapshot,
            runtime: &runtime,
            settings_path: &settings_path,
            in_office: office_of(&in_office, &snapshot),
        };
        match event {
            Event::UserEvent(UserEvent::Message { window, text }) => match Action::parse(&text) {
                Some(action) => apply(action, window, &mut cx, &switches),
                None => eprintln!("window: ignored a message it does not know"),
            },
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => cx.closed(window_id),
            _ => {}
        }
        let relay_id = snapshot.relay.as_ref().map(relay_key);
        if windows.has(Kind::Settings) {
            if settings_relay.is_some_and(|opened| Some(opened) != relay_id) {
                windows.close_kind(Kind::Settings, target);
            }
        } else {
            settings_relay = relay_id;
        }
        let open_now = (windows.has(Kind::Guide), windows.has(Kind::Settings));
        if open_now.0 && !open_windows.0 || open_now.1 && !open_windows.1 {
            // Start at login can change outside the app; read it again when a window opens.
            kumo_relay::DesktopSwitches::start_at_login(&*switches);
        }
        open_windows = open_now;
        if !windows.is_empty()
            && last_view.is_none_or(|t| t.elapsed() >= Duration::from_millis(900))
        {
            last_view = Some(Instant::now());
            match &snapshot.relay {
                Some(relay) if !checking_office.swap(true, Ordering::SeqCst) => {
                    let (relay, office, checking) =
                        (relay.clone(), in_office.clone(), checking_office.clone());
                    runtime.spawn(async move {
                        let answer = relay.desktop_in_office().await;
                        if let Ok(mut office) = office.lock() {
                            *office = (relay_key(&relay), answer);
                        }
                        checking.store(false, Ordering::SeqCst);
                    });
                }
                _ => {}
            }
            let view = gatherer.view(
                &snapshot,
                office_of(&in_office, &snapshot),
                windows.has(Kind::Guide),
                AgentAccess::load(&AgentAccess::default_path()).enabled,
                SettingsView {
                    start_at_login: switches.login(),
                    keep_kumospace_open: keep_open.load(Ordering::Relaxed),
                    auto_update: updater
                        .install
                        .installs_by_itself()
                        .then(|| AutoUpdate::load(&AutoUpdate::default_path()).enabled),
                },
            );
            // Settings has its own pairing route; the codes, which hold the secret, go only to the guide.
            let mut for_settings = view.clone();
            for_settings.phone.codes.clear();
            match (
                serde_json::to_string(&view),
                serde_json::to_string(&for_settings),
            ) {
                (Ok(guide), Ok(settings)) => windows.send(&guide, &settings),
                (Err(e), _) | (_, Err(e)) => eprintln!("window: {e}"),
            }
        }
        // After a terminal attempt only a click installs: brew may still be swapping the bundle.
        if let UpdateState::InTerminal { version, .. } = updater.state() {
            updater.notice_terminal_done();
            if !matches!(updater.state(), UpdateState::InTerminal { .. }) {
                auto_tried = Some(version);
            }
        }
        let update = updater.state();
        let supported = updater.install.installs_by_itself();
        if let Some(relay) = &snapshot.relay {
            relay.set_auto_update_support(supported);
            relay.set_desktop_switches(switches.clone());
        }
        let auto = supported && AutoUpdate::load(&AutoUpdate::default_path()).enabled;
        let busy = snapshot
            .relay
            .as_ref()
            .is_some_and(|relay| relay.busy_for_update());
        // One automatic try per version: a failure after the download would only repeat.
        if let UpdateState::Available(version) = &update
            && auto
            && !busy
            && auto_tried.as_deref() != Some(version.as_str())
        {
            auto_tried = Some(version.clone());
            auto_installing = true;
            let (updater, version) = (updater.clone(), version.clone());
            runtime.spawn(async move { updater.install(version).await });
        }
        let deferred = auto_installing && busy && matches!(update, UpdateState::Installed(_));
        if let Some(menu) = &tray_menu {
            refresh_update(menu, items, &updater, &update, deferred);
        }
        if !deferred && let UpdateState::Installed(relaunch) = &update {
            // Before the new version starts and reads them.
            windows.remember_sizes();
            match relaunch.spawn() {
                Ok(()) => {
                    let _ = stop_tx.send(true);
                    quitting = Some(Instant::now());
                    return;
                }
                Err(e) => updater.fail(format!("cannot start the new version: {e}")),
            }
        }

        while let Ok(event) = menu_events.try_recv() {
            let id = event.id;
            let mut cx = WindowContext {
                windows: &mut windows,
                gatherer: &mut gatherer,
                target,
                proxy: &proxy,
                status: &snapshot,
                runtime: &runtime,
                settings_path: &settings_path,
                in_office: office_of(&in_office, &snapshot),
            };
            if id == items.guide.id() {
                cx.show(Kind::Guide, None);
            } else if id == items.relay.id() {
                cx.show(Kind::Settings, Some(Section::Phones));
            } else if id == items.meetings.id() {
                cx.show(Kind::Settings, Some(Section::Meetings));
            } else if id == items.version.id() {
                if let Err(e) = open::that_detached(concat!(
                    "https://github.com/IgorKravtsov/better-kumo-app/releases/tag/v",
                    env!("CARGO_PKG_VERSION")
                )) {
                    eprintln!("release notes: cannot open the browser: {e}");
                }
            } else if id == items.open_kumospace.id() || id == items.kumospace.id() {
                if snapshot.desktop_app == DesktopAppState::NotInstalled {
                    if let Err(e) = open::that_detached("https://www.kumospace.com/download") {
                        eprintln!("kumospace: cannot open the download page: {e}");
                    }
                } else if snapshot.desktop_app == DesktopAppState::NotRunning {
                    let _ = kumospace::launch();
                } else if cfg!(target_os = "macos") && !kumospace::restarting() {
                    let _ = std::process::Command::new("open")
                        .args(["-a", "Kumospace"])
                        .spawn();
                }
            } else if id == items.restart.id() {
                std::thread::spawn(|| {
                    if let Err(e) = kumospace::restart_with_port() {
                        eprintln!("kumospace: restart failed: {e:#}");
                    }
                });
            } else if id == items.record_now.id() {
                if let Some(relay) = &snapshot.relay {
                    if relay.meeting_recording() || relay.meeting_paused() {
                        relay.stop_meeting_now();
                    } else if let Err(e) = relay.start_meeting_now() {
                        eprintln!("meetings: {e:#}");
                    }
                }
            } else if id == items.pause_recording.id() {
                if let Some(relay) = &snapshot.relay {
                    let done = if relay.meeting_paused() {
                        relay.resume_meeting_recording()
                    } else {
                        relay.pause_meeting_recording()
                    };
                    if let Err(e) = done {
                        eprintln!("meetings: {e:#}");
                    }
                }
            } else if id == items.pause_transcription.id() {
                if let Some(relay) = &snapshot.relay {
                    let done = if relay.transcription_paused() {
                        relay.resume_transcription()
                    } else {
                        relay.pause_transcription()
                    };
                    if let Err(e) = done {
                        eprintln!("meetings: {e:#}");
                    }
                }
            } else if id == items.settings.id() {
                cx.show(Kind::Settings, None);
            } else if id == items.mcp_outdated.id() {
                cx.show(Kind::Settings, Some(Section::Agents));
            } else if id == items.log.id() {
                let _ = open::that(log_path());
            } else if id == items.report.id() {
                // The form in Settings: the log goes only after it was shown and switched on.
                cx.show(Kind::Settings, Some(Section::Report));
            } else if id == items.update.id() {
                match update.offered() {
                    _ if matches!(update, UpdateState::Installed(_)) => auto_installing = false,
                    _ if let UpdateState::InTerminal { version, .. } = &update => {
                        auto_tried = Some(version.clone());
                        updater.leave_terminal()
                    }
                    Some(version) if updater.install.downloads_only(version) => {
                        let _ = open::that(
                            "https://github.com/IgorKravtsov/better-kumo-app/releases/latest",
                        );
                    }
                    Some(version) => {
                        auto_installing = false;
                        let (updater, version) = (updater.clone(), version.to_string());
                        runtime.spawn(async move { updater.install(version).await });
                    }
                    None => {
                        let updater = updater.clone();
                        runtime.spawn(async move { updater.check(true).await });
                    }
                }
            } else if id == items.update_in_terminal.id() {
                if let Some(version) = update.offered() {
                    updater.update_in_terminal(version.into());
                }
            } else if id == items.quit.id() {
                cx.windows.remember_sizes();
                let _ = stop_tx.send(true);
                quitting = Some(Instant::now());
            }
        }
    });
}
