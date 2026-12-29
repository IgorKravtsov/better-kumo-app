//! The window, the tray and links, idle detection and Better Kumo.

use std::time::Duration;

use iced::{Task, window};
use kumo_core::ClientOp;
use kumo_core::ws::{Availability, Command, UserStatusChange};

use super::{App, Message, Screen};
use crate::ui::map::MapEvent;

/// An unused window sleeps after this long out of sight; `KUMO_SLEEP_AFTER=<seconds>` for tests.
#[cfg(target_os = "macos")]
fn sleep_after() -> Duration {
    crate::os::env("KUMO_SLEEP_AFTER")
        .and_then(|s| s.parse().ok())
        .map_or(Duration::from_secs(5 * 60), Duration::from_secs)
}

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
            self.notice(
                "Better Kumo is running",
                "Phones and AI agents go through it while it runs; Kumo takes them back when it quits.",
            );
        } else if !running && self.relay_yielded {
            self.relay_yielded = false;
            self.better_kumo_conflict = false;
            self.start_bundled();
            self.notice(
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
            DesktopEvent::Activated if self.slept && self.window.is_none() => {
                return self.show_window();
            }
            DesktopEvent::Activated => {}
            DesktopEvent::FullScreenLeft => {
                if let Some(id) = self.window {
                    return window::mode(id).map(Message::WindowMode);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            DesktopEvent::Control(call) => return self.on_control(call),
            #[cfg(target_arch = "wasm32")]
            DesktopEvent::Control(_) => {}
            DesktopEvent::Quit => {
                self.save_drafts();
                return iced::exit();
            }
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
                LinkAction::OpenChannel { url, parent_id } => {
                    if matches!(self.screen, Screen::Main(_)) {
                        self.focus_when_open = (self.window.is_none()
                            && self.popouts_of(&url).is_empty())
                        .then(|| (url.clone(), parent_id));
                        return self.open_conversation(url, parent_id);
                    }
                }
                LinkAction::Recording(id) => return self.open_recording(id, None),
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

    /// Opens Settings → Recordings on this recording; `link` is the clicked page, downloaded too.
    pub(super) fn open_recording(&mut self, id: String, link: Option<String>) -> Task<Message> {
        use crate::settings_page::Page;
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let was_open = m.settings_dialog.value();
        // Only a click in a pop-out needs it; in the main window it would end full screen.
        let shown = if self.main_focused() {
            Task::none()
        } else {
            self.show_window()
        };
        self.inbox_seen(|a| matches!(a, crate::inbox::Action::Recording { id: r } if *r == id));
        let list = self.update_present(crate::present::Msg::ShowRecording { id, link });
        if was_open {
            return Task::batch([
                shown,
                list,
                self.update_panels(Message::SettingsPage(Page::Recordings)),
            ]);
        }
        // Set before opening: `SettingsPage` and then `OpenSettings` would each read the Relay.
        if let Screen::Main(m) = &mut self.screen {
            m.settings_page = Page::Recordings;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::relay_pane::Tab;
            self.relay_pane.tab = if Page::Recordings.relay() {
                Tab::Relay
            } else {
                Tab::Kumo
            };
        }
        let open = self.update_panels(Message::OpenSettings);
        let top = iced::widget::operation::scroll_to(
            crate::ui::settings::SETTINGS_SCROLL,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
        );
        Task::batch([shown, list, open, top])
    }

    /// Brings the window back from the tray, the Dock or behind other windows.
    pub(super) fn show_window(&mut self) -> Task<Message> {
        self.slept = false;
        // It comes back windowed.
        if let Screen::Main(m) = &mut self.screen {
            m.present.place.full_screen = false;
        }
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

    /// Closes the main window, Kumo running on in the tray. Closed, not hidden: a hidden window
    /// kept its renderer's GPU memory (image atlas, buffers, drawables: some 100 MB) the whole
    /// time. Kumo runs on without windows (`iced::daemon`); `show_window` opens it again.
    pub(super) fn close_window(&mut self, id: window::Id) -> Task<Message> {
        self.window = None;
        // Its `Unfocused` comes after it is no longer `self.window`.
        self.focused = false;
        self.closed_windows.insert(id);
        self.main_view = None;
        self.out_of_sight_since = None;
        self.let_pictures_go();
        // Only the main window's view tells the chat card whether it is still drawn.
        if let Screen::Main(m) = &mut self.screen {
            m.chat_card.close();
        }
        // wgpu's Metal layer outlives its window, with the last frame drawn and the
        // drawable pool: the window is first made invisible and shrunk to 16 px so
        // that last frame is a small one, then its drawables are let go (measured
        // with `KUMO_TRAY_CYCLE`: a 20 MB drawable stayed per close before, 16 KB now).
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
            // A minimized window draws nothing: brought back (invisible) so it draws the
            // small frame.
            on_view(crate::macos::make_invisible)
                .chain(window::minimize(id, false))
                .chain(window::resize(id, iced::Size::new(16.0, 16.0)))
                .chain(
                    Task::perform(crate::os::sleep(Duration::from_millis(300)), |_| ()).discard(),
                )
                .chain(on_view(crate::macos::release_drawables))
                .chain(window::close(id))
        }
        #[cfg(not(target_os = "macos"))]
        window::close(id)
    }

    /// The field of the conversation (or its thread) a notification opened in the main window,
    /// if it is still the one shown there and no dialog covers it.
    fn field_to_focus(&self, url: &str, parent_id: Option<i64>) -> Option<iced::widget::Id> {
        let Screen::Main(m) = &self.screen else {
            return None;
        };
        if m.chat.open.as_deref() != Some(url) || m.pane_covered(&m.chat) {
            return None;
        }
        match parent_id {
            None => Some(m.chat.ids.composer.clone()),
            Some(p) => m
                .chat
                .thread
                .as_ref()
                .is_some_and(|t| t.parent_id == p)
                .then(|| m.chat.ids.thread_reply.clone()),
        }
    }

    /// Puts an unused window to sleep: out of sight (minimized or covered) for
    /// `SLEEP_AFTER`, it is closed as to the tray, its GPU memory freed; it opens again when Kumo
    /// is brought forward (`DesktopEvent::Activated`, the Dock, the tray).
    pub(super) fn sleep_window(&mut self) -> Task<Message> {
        #[cfg(target_os = "macos")]
        if let Some(id) = self.window
            && let Some(view) = self.main_view
        {
            if !crate::macos::out_of_sight(view) {
                self.out_of_sight_since = None;
                return Task::none();
            }
            let since = *self
                .out_of_sight_since
                .get_or_insert_with(web_time::Instant::now);
            if since.elapsed() >= sleep_after() {
                eprintln!(
                    "kumo: window out of sight for {:?}: put to sleep",
                    since.elapsed()
                );
                let task = self.close_window(id);
                self.slept = true;
                return task;
            }
        }
        Task::none()
    }

    pub(super) fn on_desktop_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id) => {
                self.window = Some(id);
                self.window_opening = false;
                if self.tray.is_none() {
                    self.tray = crate::tray::Tray::new(self.settings.monochrome_tray_icon);
                }
                #[cfg(target_os = "macos")]
                crate::macos::after_launch();
                // macOS asks now, not at the first message, whose notification it would drop.
                if self.settings.system_notifications && !self.backend.is_demo() {
                    crate::notify::ask_permission();
                }
                let size = window::size(id).map(move |s| Message::Resized(id, s));
                // Its content view, to see when it is out of sight (`sleep_window`).
                let view = window::run(id, |w| {
                    use iced::window::raw_window_handle::RawWindowHandle;
                    match w.window_handle().map(|h| h.as_raw()) {
                        Ok(RawWindowHandle::AppKit(appkit)) => {
                            Some(appkit.ns_view.as_ptr() as usize)
                        }
                        _ => None,
                    }
                })
                .map(move |v| Message::MainView(id, v));
                // `KUMO_SLEEP_TEST`: minimized 3 s after it opens, to see it put to sleep.
                let minimize = if crate::os::env("KUMO_SLEEP_TEST").is_some() {
                    Task::perform(crate::os::sleep(Duration::from_secs(3)), |_| ())
                        .discard()
                        .chain(window::minimize(id, true))
                } else {
                    Task::none()
                };
                // `KUMO_FULLSCREEN`: full screen at once, to measure what a full-screen window costs.
                let full = if crate::os::env("KUMO_FULLSCREEN").is_some() {
                    window::set_mode(id, window::Mode::Fullscreen)
                } else {
                    Task::none()
                };
                let focus = self
                    .focus_when_open
                    .take()
                    .and_then(|(url, parent_id)| self.field_to_focus(&url, parent_id))
                    .map_or_else(Task::none, iced::widget::operation::focus);
                let size = Task::batch([size, view, minimize, full, focus]);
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
            Message::CloseRequested(id) if self.is_popout(id) => return self.close_popout(id),
            Message::CloseRequested(id) if self.closed_windows.contains(&id) => {}
            Message::CloseRequested(id) => {
                if self.settings.close_to_tray && crate::tray::available() {
                    if let Screen::Main(m) = &mut self.screen
                        && m.photo_window.is_none()
                    {
                        super::chat::close_photo(m, &mut self.images);
                    }
                    self.slept = false;
                    return self.close_window(id);
                }
                self.save_drafts();
                return iced::exit();
            }
            Message::MainView(id, view) => {
                if Some(id) == self.window {
                    self.main_view = view;
                }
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
                    // The browser leaves full screen by itself on Escape; macOS reports
                    // full screen until its animation is over (`DesktopEvent::FullScreenLeft`).
                    #[cfg(not(target_os = "macos"))]
                    return window::mode(id).map(Message::WindowMode);
                }
            }
            Message::WindowMode(mode) => {
                if let Screen::Main(m) = &mut self.screen
                    && mode != window::Mode::Fullscreen
                {
                    m.present.place.full_screen = false;
                }
            }
            Message::Unfocused(id) | Message::Focused(id) if Some(id) == self.pip => {}
            Message::Focused(id) if self.is_popout(id) => {
                self.active_popout = Some(id);
                self.focused = true;
            }
            // Focus may reach the new window before it leaves the old one.
            Message::Unfocused(id) if self.is_popout(id) && self.active_popout == Some(id) => {
                self.active_popout = None;
                self.focused = false;
            }
            Message::Unfocused(id) if self.is_popout(id) => {}
            Message::Unfocused(id) | Message::Focused(id) if self.closed_windows.contains(&id) => {}
            Message::Unfocused(_) => {
                if self.active_popout.is_none() {
                    self.focused = false;
                }
                if let Screen::Main(m) = &mut self.screen
                    && !m.keys_down.is_empty()
                {
                    m.keys_down.clear();
                    self.backend.send(ClientOp::Command(Command::Cancel));
                }
            }
            Message::Focused(_) => {
                self.focused = true;
                self.active_popout = None;
                // Their time starts once they can be seen.
                let now = web_time::Instant::now();
                self.cards.restart(now);
                for t in self.toasts.iter_mut().filter(|t| t.lasting) {
                    t.at = now;
                }
            }
            Message::OpenUrl(url)
                if matches!(self.screen, Screen::Main(_))
                    && let Some(id) = crate::desktop::recording_id(&url) =>
            {
                // Opened now: after the link request the browser would block the tab.
                #[cfg(target_arch = "wasm32")]
                {
                    crate::web_link::open(&url);
                    return self.open_recording(id, None);
                }
                #[cfg(not(target_arch = "wasm32"))]
                return self.open_recording(id, Some(url));
            }
            Message::OpenUrl(url) => {
                crate::web_link::open(&url);
            }
            Message::PlayVideo { url, name, ext } => return self.play_video(url, &name, ext),
            #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
            Message::VideoFile(Ok(path), url) => {
                if open::that_detached(&path).is_err() {
                    crate::web_link::open(&url);
                }
            }
            #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
            Message::VideoFile(Err(_), url) => {
                crate::web_link::open(&url);
            }
            _ => {}
        }
        Task::none()
    }

    /// A chat video in the system's player: AVKit's, full screen, on macOS; elsewhere the
    /// downloaded file in the default player. The browser when neither works.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    fn play_video(&mut self, url: String, name: &str, ext: &'static str) -> Task<Message> {
        #[cfg(target_os = "macos")]
        if crate::images::fetchable(&url) && crate::macos::play_video(&url, name) {
            return Task::none();
        }
        self.play_video_file(url, ext)
    }

    #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
    fn play_video_file(&mut self, url: String, ext: &'static str) -> Task<Message> {
        let file = self.images.loader().video_file(url.clone(), ext);
        Task::perform(file, move |r| Message::VideoFile(r, url.clone()))
    }

    #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
    fn play_video_file(&mut self, url: String, _: &'static str) -> Task<Message> {
        crate::web_link::open(&url);
        Task::none()
    }
}
