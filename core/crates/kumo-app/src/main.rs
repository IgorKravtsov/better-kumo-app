//! Kumo: a native Kumospace desktop client for macOS, Windows and Linux.
//!
//! Protocol, chat sync and office state come from `kumo-core`; this crate is the UI (iced).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod anim;
mod app;
mod backend;
mod bridge;
mod bundled;
mod demo;
mod icons;
mod images;
mod look;
mod memory;
mod notify;
mod paths;
mod settings;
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
        .window_size((1440.0, 900.0))
        .run()
}
