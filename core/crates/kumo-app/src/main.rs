//! Kumo: a native Kumospace desktop client for macOS, Windows and Linux.
//!
//! Protocol, chat sync and office state come from `kumo-core`; this crate is the UI (iced).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod anim;
mod app;
mod backend;
mod bridge;
mod build;
mod bundled;
mod calls;
#[cfg(feature = "calls")]
mod camera;
mod composer;
mod demo;
mod desktop;
mod icons;
mod idle;
mod images;
mod look;
#[cfg(target_os = "macos")]
mod macos;
mod meetings;
mod memory;
mod notify;
mod paths;
mod pick;
mod present;
mod settings;
mod sound;
mod theme;
mod themes;
mod tray;
mod ui;
mod updater;
mod web_link;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> iced::Result {
    memory::return_freed_memory_at_once();
    let args: Vec<String> = std::env::args().collect();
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
    // A daemon: the main window, and the call's pop-out window beside it.
    let mut app = iced::daemon(app::App::boot, app::App::update, app::App::view);
    for font in theme::FONTS {
        app = app.font(font);
    }
    app.title(app::App::title)
        .subscription(app::App::subscription)
        .theme(|_: &app::App, _| theme::theme())
        .default_font(theme::FONT)
        // MSAA costs a 4×-sampled window-sized buffer (~100 MB on a retina screen); avatars and
        // their rings are images with soft edges instead.
        .antialiasing(false)
        .run()
}

/// The main window (`App::boot` opens it).
pub fn window() -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(1440.0, 900.0),
        // Closing the window hides it in the tray (or quits, per Settings): `App::update`.
        exit_on_close_request: false,
        // macOS takes the Dock icon from the app bundle; Windows and Linux show this one.
        #[cfg(not(target_os = "macos"))]
        icon: iced::window::icon::from_file_data(
            include_bytes!("../../../../packaging/kumo/linux/kumo-256.png"),
            None,
        )
        .ok(),
        // Wayland matches the window to kumo.desktop by this id (X11 by its WM class).
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "kumo".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}
