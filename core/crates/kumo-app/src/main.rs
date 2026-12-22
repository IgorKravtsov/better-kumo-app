//! Kumo: a native Kumospace desktop client for macOS, Windows and Linux.
//!
//! Protocol, chat sync and office state come from `kumo-core`; this crate is the UI (iced).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// The browser runs one thread: Arcs of non-Send values (JavaScript objects) are fine there.
#![cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]

mod account;
mod ambience;
mod anim;
mod app;
mod attachment;
mod backdrop;
mod backend;
mod bridge;
mod broadcast;
mod build;
#[cfg_attr(target_arch = "wasm32", path = "web_stubs/bundled.rs")]
mod bundled;
mod calls;
#[cfg(feature = "calls")]
mod camera;
mod camera_background;
#[cfg(feature = "calls")]
mod camera_effect;
mod cards;
mod chat_state;
mod composer;
mod control;
mod demo;
mod desktop;
mod drafts;
mod fonts;
mod frame_clock;
mod frame_trace;
mod glide;
#[cfg(not(target_arch = "wasm32"))]
mod hang_watch;
mod icons;
mod idle;
#[cfg(target_os = "macos")]
mod imageio;
mod images;
mod inbox;
#[cfg(not(target_arch = "wasm32"))]
mod local_mcp;
mod look;
#[cfg(target_os = "macos")]
mod macos;
mod meetings;
#[cfg(not(target_arch = "wasm32"))]
mod memory;
mod notify;
mod onboarding;
mod os;
mod others_privacy;
mod paths;
mod person_card;
mod pick;
mod position_log;
mod present;
#[cfg(not(target_arch = "wasm32"))]
mod relay_pane;
mod settings;
mod settings_page;
mod sound;
mod status_note;
mod theme;
mod themes;
mod tray;
mod typing;
mod ui;
mod undo;
#[cfg_attr(target_arch = "wasm32", path = "web_stubs/updater.rs")]
mod updater;
mod video_preview;
#[cfg(target_arch = "wasm32")]
mod web;
mod web_link;
#[cfg(not(target_arch = "wasm32"))]
mod webrtc_log;

/// The app's name where people see it (window title, tray, notifications, Settings). The bundle
/// (scripts/build-kumo-macos.sh) shows the same; files, paths and the binary keep "kumo".
pub const APP_NAME: &str = "Better Kumo Desktop";
/// The name without the stage, for Open/Quit and update messages.
pub const APP_SHORT: &str = "Better Kumo Desktop";

#[cfg(not(target_arch = "wasm32"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(windows)]
    if args.get(1).map(String::as_str) == Some(local_mcp::LAUNCH_ARG) {
        local_mcp::launch_at_login();
        return Ok(());
    }
    memory::return_freed_memory_at_once();
    webrtc_log::install();
    memory::log_gpu_memory();
    hang_watch::start();
    // Started by the Kumo an update replaced: let it quit first.
    updater::wait_for_previous(&args);
    // One Kumo per data folder: a second launch (a `kumospace://` link on Windows and Linux,
    // or simply opening Kumo again) hands its arguments to the running one and quits.
    if let desktop::Instance::Handed = desktop::claim(&paths::data_dir(), &args) {
        return Ok(());
    }
    for link in desktop::links(args) {
        desktop::send(desktop::DesktopEvent::Link(link));
    }
    #[cfg(target_os = "macos")]
    macos::before_launch();
    updater::clean_up();
    #[cfg(target_os = "macos")]
    if let updater::Install::MacApp { bundle, .. } = updater::Install::current() {
        bundled::repair_start_at_login(&bundle.join("Contents/MacOS/kumo"));
    }
    #[cfg(target_os = "macos")]
    updater::rename_bundle_at_exit();
    local_mcp::start();
    run()
}

/// The browser build: `index.html` loads the wasm and calls this. Every tab is its own Kumo
/// (no single instance), and the page itself is the update.
#[cfg(target_arch = "wasm32")]
fn main() -> iced::Result {
    console_error_panic_hook::set_once();
    web::clipboard();
    run()
}

fn ui_scale() -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("KUMO_UI_SCALE")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|s: &f32| *s > 0.1)
            .unwrap_or(1.0)
    })
}

fn run() -> iced::Result {
    // A daemon: the main window, and the call's pop-out window beside it.
    let mut app = iced::daemon(app::App::boot, app::App::update, app::App::view);
    for font in theme::FONTS {
        app = app.font(font);
    }
    app.title(app::App::title)
        .subscription(app::App::subscription)
        .theme(|_: &app::App, _| theme::theme())
        .default_font(theme::FONT)
        // `KUMO_UI_SCALE=0.5` on a Retina screen draws as a display without Retina scaling
        // does, for checking how small text looks there.
        .scale_factor(|_: &app::App, _| ui_scale())
        // MSAA costs a 4×-sampled window-sized buffer (~100 MB on a retina screen); avatars and
        // their rings are images with soft edges instead.
        .antialiasing(false)
        .run()
}

/// The update now running changed nothing on screen: no redraw for it (see `app::Tick`).
pub fn quiet() {
    #[cfg(not(target_arch = "wasm32"))]
    iced_winit::quiet::mark();
}

/// The main window (`App::boot` opens it).
pub fn window() -> iced::window::Settings {
    iced::window::Settings {
        // `KUMO_WINDOW=<w>x<h>`: another size, to measure what the window's size costs.
        size: crate::os::env("KUMO_WINDOW")
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some(iced::Size::new(w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or(iced::Size::new(1440.0, 900.0)),
        // Closing the window hides it in the tray (or quits, per Settings): `App::update`.
        exit_on_close_request: false,
        // macOS takes the Dock icon from the app bundle; Windows and Linux show this one.
        #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
        icon: image::load_from_memory(include_bytes!(
            "../../../../packaging/kumo/linux/kumo-256.png"
        ))
        .ok()
        .and_then(|png| {
            let png = png.into_rgba8();
            let (w, h) = png.dimensions();
            iced::window::icon::from_rgba(png.into_raw(), w, h).ok()
        }),
        // Wayland matches the window to kumo.desktop by this id (X11 by its WM class).
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "kumo".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}
