//! Kumo: a native Kumospace desktop client for macOS, Windows and Linux.
//!
//! Protocol, chat sync and office state come from `kumo-core`; this crate is the UI (iced).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod anim;
mod app;
mod backend;
mod bridge;
mod bundled;
mod calls;
#[cfg(feature = "calls")]
mod camera;
mod composer;
mod demo;
mod icons;
mod images;
mod look;
mod memory;
mod notify;
mod paths;
mod pick;
mod settings;
mod sound;
mod theme;
mod themes;
mod ui;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> iced::Result {
    memory::return_freed_memory_at_once();
    let mut app = iced::application(app::App::boot, app::App::update, app::App::view);
    for font in theme::FONTS {
        app = app.font(font);
    }
    app.title(app::App::title)
        .subscription(app::App::subscription)
        .theme(|_: &app::App| theme::theme())
        .default_font(theme::FONT)
        // MSAA costs a 4×-sampled window-sized buffer (~100 MB on a retina screen); avatars and
        // their rings are images with soft edges instead.
        .antialiasing(false)
        .window(window())
        .run()
}

fn window() -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(1440.0, 900.0),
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
