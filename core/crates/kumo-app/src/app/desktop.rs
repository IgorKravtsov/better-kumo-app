//! The window, the tray and links, idle detection and Better Kumo.

use std::time::Duration;

use iced::{Task, window};
use kumo_core::ClientOp;
use kumo_core::ws::{Availability, Command, UserStatusChange};

use super::{App, Message, Screen};
use crate::ui::map::MapEvent;

impl App {
    /// Both apps cannot hold the Relay's port and relay.toml: while Better Kumo runs, it keeps
    /// them and Kumo's Relay waits; once it quits, Kumo's starts again. Better Kumo retries its
    /// Relay by itself, so it takes over within seconds when it starts after Kumo.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn check_better_kumo(&mut self) -> Task<Message> {
        // A process list read: off the UI thread.
        Task::perform(
            crate::os::blocking(crate::bundled::better_kumo_running),
            |running| Message::BetterKumoSeen(running.unwrap_or(false)),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn better_kumo_seen(&mut self, running: bool) {
        self.better_kumo_running = running;
        if !matches!(&self.screen, Screen::Main(m) if m.space.guest.is_none()) {
            return;
        }
        if running && !self.relay_yielded {
            self.relay_yielded = true;
            self.backend.stop_relay();
            self.toast(
                "Better Kumo is running",
                "Phones and AI agents go through it while it runs; Kumo takes them back when it quits.",
            );
        } else if !running && self.relay_yielded {
            self.relay_yielded = false;
            self.better_kumo_conflict = false;
            self.start_bundled();
            self.toast(
                "Better Kumo quit",
                "Phones and AI agents go through Kumo again.",
            );
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn check_better_kumo(&mut self) -> Task<Message> {
        Task::none()
    }

    /// Better Kumo's Relay in this process, for the space that is open. Not for a guest visit:
    /// the Relay's phones belong to the user's own space.
    pub(super) fn start_bundled(&self) {
        if let Screen::Main(m) = &self.screen
            && m.space.guest.is_none()
        {
            self.backend.start_relay(&m.space);
        }
    }

    pub(super) fn on_desktop(&mut self, event: crate::desktop::DesktopEvent) -> Task<Message> {
        use crate::desktop::{DesktopEvent, LinkAction};
        match event {
            DesktopEvent::Show => return self.show_window(),
            DesktopEvent::Quit => return iced::exit(),
            DesktopEvent::Pinch(magnification) => {
                // Only while the cursor is over the map, zooming around it.
                if let Screen::Main(m) = &self.screen
                    && !m.settings_dialog.value()
                    && let Some((anchor, size)) = crate::ui::map::pointer()
                {
                    crate::ui::map::rehover();
                    return self.update_main(Message::Map(MapEvent::Zoom {
                        factor: (1.0 + magnification).clamp(0.5, 2.0),
                        anchor,
                        size,
                    }));
                }
            }
            DesktopEvent::SetStatus(availability) => {
                if matches!(self.screen, Screen::Main(_)) {
                    return self.handle(Message::QuickStatus {
                        availability,
                        note: false,
                    });
                }
            }
            DesktopEvent::Link(link) => match crate::desktop::link_action(&link) {
                LinkAction::SignIn => {
                    // Never the link itself: it carries a sign-in token.
                    eprintln!("kumo: sign-in link received");
                    if crate::demo::dir().is_some() {
                        // Demo mode never signs in: the link only proves the hand-off works.
                        self.toast("Sign-in link received", "Demo mode: not signing in.");
                    } else if let Screen::SignIn(f) = &mut self.screen {
                        f.link = link;
                        return self.update(Message::SignInWithLink);
                    } else {
                        self.toast(
                            "Already signed in",
                            "Sign out first to use another account.",
                        );
                    }
                }
                LinkAction::OpenChannel(url) => {
                    if matches!(self.screen, Screen::Main(_)) {
                        return self.update_main(Message::OpenChannel(url));
                    }
                }
                LinkAction::Show => {}
            },
        }
        Task::none()
    }

    fn on_idle(&mut self, seconds: Option<u64>) -> Task<Message> {
        use crate::idle::Step;
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let Some(me) = m.office.me() else {
            return Task::none();
        };
        let availability = Availability::ALL
            .into_iter()
            .find(|a| a.as_str() == me.availability);
        let step = self.idle.step(
            seconds,
            self.settings.away_when_idle_minutes,
            availability,
            me.idle,
        );
        let (availability, set_by) = match step {
            Some(Step::GoAway) => (Availability::Away, Some("idle".to_string())),
            Some(Step::ComeBack) => (Availability::Available, None),
            None => return Task::none(),
        };
        self.backend.send(ClientOp::SetUserStatus(UserStatusChange {
            availability,
            // The status message stays.
            message: me.status_message.clone(),
            set_by,
        }));
        Task::none()
    }

    /// Brings the window back from the tray, the Dock or behind other windows.
    pub(super) fn show_window(&mut self) -> Task<Message> {
        let Some(id) = self.window else {
            // Closed to the tray: a new one, as big as it was.
            if self.window_opening {
                return Task::none();
            }
            self.window_opening = true;
            #[cfg(target_os = "macos")]
            crate::macos::activate();
            let mut settings = crate::window();
            if let Some(size) = self.window_size {
                settings.size = size;
            }
            let (_, open) = window::open(settings);
            return open.map(Message::WindowOpened);
        };
        #[cfg(target_os = "macos")]
        crate::macos::activate();
        Task::batch([
            window::set_mode(id, window::Mode::Windowed),
            window::minimize(id, false),
            window::gain_focus(id),
        ])
    }

    pub(super) fn on_desktop_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id) => {
                self.window = Some(id);
                self.window_opening = false;
                if self.tray.is_none() {
                    self.tray = crate::tray::Tray::new();
                }
                #[cfg(target_os = "macos")]
                crate::macos::after_launch();
                let size = window::size(id).map(move |s| Message::Resized(id, s));
                #[cfg(not(target_arch = "wasm32"))]
                return Task::batch([size, crate::demo::screenshot(id)]);
                #[cfg(target_arch = "wasm32")]
                return size;
            }
            Message::IdleCheck => {
                return Task::perform(crate::idle::idle_seconds(), Message::IdleRead);
            }
            Message::IdleRead(seconds) => return self.on_idle(seconds),
            Message::CopyText(text) => {
                // A long message is told by its start.
                let shown = crate::ui::map::ellipsize(text.lines().next().unwrap_or(""), 80);
                self.toast("Copied", shown.into_owned());
                return iced::clipboard::write(text);
            }
            Message::IdleMinutes(minutes) => {
                self.settings.away_when_idle_minutes = minutes;
                self.settings.save(&self.backend.data_dir);
            }
            Message::CloseRequested(id) if Some(id) == self.pip => return self.toggle_pip(),
            Message::CloseRequested(id) => {
                if self.settings.close_to_tray && crate::tray::available() {
                    // Closed, not hidden: a hidden window kept its renderer's GPU memory (image
                    // atlas, buffers, drawables: some 100 MB) the whole time in the tray. Kumo
                    // runs on without windows (`iced::daemon`); `show_window` opens it again.
                    // wgpu's Metal layer outlives its window, with the last frame drawn and the
                    // drawable pool: the window is first made invisible and shrunk to 16 px so
                    // that last frame is a small one, then its drawables are let go (measured
                    // with `KUMO_TRAY_CYCLE`: a 20 MB drawable stayed per close before, 16 KB now).
                    self.window = None;
                    #[cfg(target_os = "macos")]
                    {
                        let on_view = |f: fn(*mut std::ffi::c_void)| {
                            window::run(id, move |w| {
                                use iced::window::raw_window_handle::RawWindowHandle;
                                if let Ok(handle) = w.window_handle()
                                    && let RawWindowHandle::AppKit(appkit) = handle.as_raw()
                                {
                                    f(appkit.ns_view.as_ptr());
                                }
                            })
                            .discard()
                        };
                        return on_view(crate::macos::make_invisible)
                            .chain(window::resize(id, iced::Size::new(16.0, 16.0)))
                            .chain(
                                Task::perform(crate::os::sleep(Duration::from_millis(300)), |_| ())
                                    .discard(),
                            )
                            .chain(on_view(crate::macos::release_drawables))
                            .chain(window::close(id));
                    }
                    #[cfg(not(target_os = "macos"))]
                    return window::close(id);
                }
                return iced::exit();
            }
            Message::QuitBetterKumo => {
                crate::bundled::quit_better_kumo();
                self.better_kumo_conflict = false;
                // Give it a moment to let go of the Relay's port.
                return Task::perform(crate::os::sleep(Duration::from_millis(1500)), |_| {
                    Message::BetterKumoGone
                });
            }
            // Unless the 5 s check saw it quit first and took over already.
            Message::BetterKumoGone if self.relay_yielded => {
                if crate::bundled::better_kumo_running() {
                    self.toast(
                        "Better Kumo is still running",
                        "Quit it from its menu; Kumo takes the phones over once it is gone.",
                    );
                } else {
                    self.relay_yielded = false;
                    self.start_bundled();
                    self.toast(
                        "Better Kumo closed",
                        "Phones and AI agents now go through Kumo.",
                    );
                }
            }
            Message::BetterKumoGone => {}
            Message::KeepBetterKumo => {
                self.better_kumo_conflict = false;
                self.settings.keep_better_kumo = true;
                self.settings.save(&self.backend.data_dir);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Message::BetterKumoSeen(running) => self.better_kumo_seen(running),
            #[cfg(target_arch = "wasm32")]
            Message::BetterKumoSeen(_) => {}
            Message::ToggleStartAtLogin => {
                let on = !self.start_at_login;
                match crate::bundled::set_start_at_login(on) {
                    Ok(()) => self.start_at_login = on,
                    Err(e) => self.toast("Start at login", e),
                }
            }
            Message::Resized(id, size) => {
                if Some(id) == self.window {
                    self.window_width = Some(size.width);
                    self.window_size = Some(size);
                }
            }
            Message::Unfocused(id) | Message::Focused(id) if Some(id) == self.pip => {}
            Message::Unfocused(_) => {
                self.focused = false;
                if let Screen::Main(m) = &mut self.screen
                    && !m.keys_down.is_empty()
                {
                    m.keys_down.clear();
                    self.backend.send(ClientOp::Command(Command::Cancel));
                }
            }
            Message::Focused(_) => self.focused = true,
            Message::OpenUrl(url) => {
                crate::web_link::open(&url);
            }
            _ => {}
        }
        Task::none()
    }
}
