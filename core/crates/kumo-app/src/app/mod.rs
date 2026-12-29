//! The application: state, messages, `update` and `subscription`. Views live in `ui::*`.

mod attachments;
mod backdrop;
mod call;
mod camera_background;
mod chat;
mod composer;
// The browser has no local control interface (no listener, no `kumo-cli`).
#[cfg(not(target_arch = "wasm32"))]
mod control;
mod desktop;
mod events;
mod frame;
mod images;
mod inbox;
mod keys;
mod map;
mod message;
mod notices;
mod panels;
mod popout;
mod session;
mod settings;
mod sounds;
mod state;
mod updates;

use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

use iced::keyboard;
use iced::{Element, Subscription, Task, window};
use kumo_core::ws::Availability;

use crate::backend::{self, Backend};
use crate::images::Images;
use crate::settings::Settings;
use crate::ui;

pub use message::{Message, SettingKey};
pub use state::{
    Anchor, CardHover, DeviceMenu, Main, MapMenu, PasswordPrompt, Prompt, PromptChoice, PromptKind,
    Screen, Section, SessionLine, SignIn, Spaces, StatusBanner, ThemeDraft, Thread, Toast,
};

use crate::chat_state::MESSAGE_PAGE;
/// The ring drawn where you click to walk.
pub const RIPPLE: Duration = Duration::from_millis(400);
/// `KUMO_WALK_LOG`: prints when a walk was sent and each move the server makes of you (the
/// step timing `glide` is built on), read once.
fn walk_log() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("KUMO_WALK_LOG").is_some());
    *ON
}

/// A saved status's drag ends wherever the button comes up: its rows see no release outside
/// them.
fn saved_drag_end_events(
    event: iced::Event,
    _: iced::event::Status,
    _: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
        | iced::Event::Mouse(iced::mouse::Event::CursorLeft)
        | iced::Event::Window(window::Event::Unfocused) => Some(Message::SavedDragEnd),
        _ => None,
    }
}

/// A panel drag also ends outside the window, where the drag layer's release never fires.
fn resize_end_events(event: iced::Event, _: iced::event::Status, _: window::Id) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
        | iced::Event::Mouse(iced::mouse::Event::CursorLeft)
        | iced::Event::Window(window::Event::Unfocused) => Some(Message::ResizeEnd),
        _ => None,
    }
}

/// While the settings dialog is dragged: the pointer's moves and the drag's end. A subscription
/// rather than a drag layer's `on_move`, which stops while the pointer is over a toast.
fn settings_drag_events(
    event: iced::Event,
    _: iced::event::Status,
    _: window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::SettingsDrag(position))
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
        | iced::Event::Mouse(iced::mouse::Event::CursorLeft)
        | iced::Event::Window(window::Event::Unfocused) => Some(Message::SettingsRelease),
        _ => None,
    }
}

/// GIFs' usual 25 fps.
const GIF_TICK: Duration = Duration::from_millis(40);

/// The longest a Floor waits for its pictures before it shows anyway.
const FLOOR_WAIT: Duration = Duration::from_secs(4);

pub struct App {
    pub backend: Arc<Backend>,
    pub settings: Settings,
    pub images: Images,
    pub screen: Screen,
    pub toasts: Vec<Toast>,
    /// "Amy joined the Floor": small notices above the Office's call dock.
    pub floor_notices: Vec<Toast>,
    next_toast: u64,
    /// Kumo's windows are left out of screen captures (see `sync_capture_hiding`).
    capture_hidden: bool,
    /// Camera pictures wanted, and drawn large (gallery, picture in picture), after the last
    /// update: when either stops, `VideoGone` follows.
    video_shown: [bool; 2],
    /// The open microphone prompt and the call it was asked in: a late answer must not unmute
    /// after a mute or in another call.
    mic_asking: Option<call::MicAsk>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    mic_asks: u64,
    #[allow(clippy::type_complexity)]
    camera_wish: Option<(
        Option<u64>,
        Option<std::collections::BTreeSet<String>>,
        std::collections::BTreeSet<String>,
        u8,
    )>,
    /// Message cards at the top right (see `cards`).
    pub cards: crate::cards::Cards,
    focused: bool,
    /// The system's appearance, for the "system" theme.
    system_dark: bool,
    /// A theme being made or edited; the app shows it live while it is open.
    pub theme_editor: Option<ThemeDraft>,
    /// See [`Message::ByEscape`].
    escape_taken: bool,
    /// Continuous avatar look edits so far, and whether the last one has not settled yet
    /// (see `settle_look`).
    look_edits: u64,
    look_unsettled: bool,
    /// The name font list is open, with what is typed in its search field.
    pub font_picker: Option<String>,
    /// Settings → Chat: a quick reaction being chosen.
    pub quick_reaction_edit: Option<crate::chat_state::QuickReactionEdit>,
    /// Settings → Office: waiting for People's new key.
    pub rebinding_people: bool,
    /// Better Kumo is running: Kumo asks before starting its own copy of the Relay.
    pub better_kumo_conflict: bool,
    /// Kumo's Relay stopped (or never started) because Better Kumo runs; it starts once
    /// Better Kumo quits.
    relay_yielded: bool,
    pub start_at_login: bool,
    /// The Floor's call (see `calls`), after `privacy_hidden`.
    pub call: kumo_core::call::CallView,
    /// Whose cameras and screens are hidden now (see `others_privacy`).
    pub privacy_hidden: crate::others_privacy::Hidden,
    /// Microphones and speakers, read when Settings opens with calls on.
    pub audio_devices: (Vec<String>, Vec<String>),
    /// Cameras by name, read when Settings or the dock's camera menu opens.
    pub cameras: Vec<String>,
    /// The device menu whose list is still being read.
    pub devices_reading: Option<DeviceMenu>,
    pub sound_devices: Vec<crate::sound::OutputDevice>,
    /// Census keys of the people speaking in the call.
    pub speaking: Vec<String>,
    /// Census keys of the people in the call with their microphone off (yours included).
    pub mic_off: Vec<String>,
    pub presenting: Vec<String>,
    /// Census keys of the people who started a cloud recording running in the call (you
    /// too): a red mark on their avatar and Gallery tile.
    pub recording: Vec<String>,
    pub shares: crate::present::Shares,
    /// The connection quality last told to the office (`setNetworkThreshold`).
    network_sent: Option<kumo_core::call::NetworkQuality>,
    /// Kumo's window, once open: the tray and links show it.
    window: Option<window::Id>,
    /// The call's pop-out window (the official app's Picture-in-Picture), while open.
    pub pip: Option<window::Id>,
    /// The conversation window whose message is being handled (see `popout`).
    pane_window: Option<window::Id>,
    /// The conversation window that has the keyboard, if one has.
    active_popout: Option<window::Id>,
    /// Conversation windows of a space just left, to close (see `leave_main`).
    closing: Vec<window::Id>,
    /// Windows closed by Kumo: their late events are not the main window's.
    closed_windows: std::collections::HashSet<window::Id>,
    /// The main window's width, for panel widths that leave the map some room.
    pub window_width: Option<f32>,
    /// The main window's size, to reopen it as it was and to keep the settings dialog inside it.
    pub window_size: Option<iced::Size>,
    /// A window is being opened again from the tray.
    window_opening: bool,
    /// The main window's content view (macOS), to see when it is out of sight.
    main_view: Option<usize>,
    /// Since when the main window has been out of sight (`sleep_window`).
    out_of_sight_since: Option<Instant>,
    /// Where call pictures were last known in sight (see `sync_pictures_sight`).
    pictures_drawn: call::Sight,
    /// The window was put to sleep (not closed by you): it opens again when Kumo is brought
    /// forward.
    slept: bool,
    /// The conversation (and thread) a notification opened while the main window was closed:
    /// its field is focused once the window is open, as a focus asked for before finds none.
    focus_when_open: Option<(String, Option<i64>)>,
    /// Made once the window is open (macOS wants the event loop running).
    tray: Option<crate::tray::Tray>,
    /// Away while nobody is at the computer (see `idle`).
    idle: crate::idle::Idle,
    pub update: crate::updater::UpdateState,
    /// How this copy of Kumo gets a newer version.
    pub update_way: crate::updater::Way,
    /// Furniture sound effects and the music near you.
    furniture_audio: sounds::FurnitureAudio,
    /// The picture behind the Floor, once loaded (see `backdrop`).
    pub backdrop: Option<crate::backdrop::Picture>,
    /// Counts camera background choices, so a picture that loads late cannot undo a newer one.
    pub camera_background_request: u64,
    /// When the chat's GIFs last stepped (see `GIF_TICK`).
    gif_ticked: Option<Instant>,
    /// Better Kumo was running at the last look (`check_better_kumo`): Settings shows it
    /// without reading the process list on each draw.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub better_kumo_running: bool,
    /// Settings → Phones, → Recordings (meeting recording) and → AI agents (MCP).
    #[cfg(not(target_arch = "wasm32"))]
    pub relay_pane: crate::relay_pane::RelayPane,
}

impl App {
    /// The window has focus: the Floor's GIFs move only then, as the chat's do.
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// The main window has focus: alerts it shows inside are seen, others go to the system.
    pub(crate) fn main_focused(&self) -> bool {
        self.focused && self.active_popout.is_none()
    }

    pub fn boot() -> (Self, Task<Message>) {
        let data_dir = crate::paths::data_dir();
        let backend = Backend::new(data_dir.clone()).expect("start the network runtime");
        let settings = Settings::load(&data_dir);
        crate::sound::set_output(settings.sound_device.as_ref());
        let images = Images::new(backend.http.clone(), crate::paths::image_cache_dir());
        let mut app = Self {
            backend,
            settings,
            images,
            screen: Screen::Loading,
            toasts: Vec::new(),
            floor_notices: Vec::new(),
            next_toast: 0,
            capture_hidden: false,
            video_shown: [false; 2],
            mic_asking: None,
            mic_asks: 0,
            camera_wish: None,
            privacy_hidden: Default::default(),
            cards: crate::cards::Cards::default(),
            focused: true,
            system_dark: true,
            theme_editor: None,
            escape_taken: false,
            look_edits: 0,
            look_unsettled: false,
            font_picker: None,
            quick_reaction_edit: None,
            rebinding_people: false,
            better_kumo_conflict: false,
            relay_yielded: false,
            start_at_login: crate::bundled::start_at_login(),
            call: Default::default(),
            audio_devices: Default::default(),
            cameras: Vec::new(),
            devices_reading: None,
            sound_devices: Vec::new(),
            speaking: Vec::new(),
            mic_off: Vec::new(),
            presenting: Vec::new(),
            recording: Vec::new(),
            shares: Default::default(),
            network_sent: None,
            window: None,
            pip: None,
            pane_window: None,
            active_popout: None,
            closing: Vec::new(),
            closed_windows: Default::default(),
            window_width: None,
            window_size: None,
            window_opening: false,
            main_view: None,
            out_of_sight_since: None,
            pictures_drawn: call::Sight {
                cameras: true,
                main: true,
            },
            slept: false,
            focus_when_open: None,
            tray: None,
            idle: Default::default(),
            update: Default::default(),
            update_way: crate::updater::Install::current().way(),
            furniture_audio: Default::default(),
            backdrop: None,
            camera_background_request: 0,
            gif_ticked: None,
            better_kumo_running: false,
            #[cfg(not(target_arch = "wasm32"))]
            relay_pane: Default::default(),
        };
        app.apply_theme();
        crate::look::set(&app.settings.avatar);
        crate::theme::set_chat_sizes(app.settings.chat_text_size, app.settings.emoji_picker_size);
        app.images
            .set_avatar_corner(crate::look::get().corner_pct());
        let task = app.after_sign_in();
        let (_, open) = window::open(crate::window());
        let first_check = Task::perform(crate::os::sleep(crate::updater::FIRST_CHECK), |_| {
            Message::UpdateCheck(false)
        });
        let sounds = app.fetch_sounds();
        let backdrop = app.load_backdrop();
        let camera_background = app.load_camera_background();
        #[cfg(target_arch = "wasm32")]
        let emoji =
            Task::perform(crate::web::emoji_font(app.backend.http.clone()), |b| b).then(|bytes| {
                match bytes {
                    Some(bytes) => iced::font::load(bytes).discard(),
                    None => Task::none(),
                }
            });
        #[cfg(not(target_arch = "wasm32"))]
        let emoji = Task::none();
        (
            app,
            Task::batch([
                open.map(Message::WindowOpened),
                task,
                iced::system::theme().map(Message::SystemTheme),
                first_check,
                sounds,
                backdrop,
                camera_background,
                emoji,
            ]),
        )
    }

    pub fn title(&self, id: window::Id) -> String {
        if Some(id) == self.pip {
            return format!("{} · Call", crate::APP_SHORT);
        }
        if let Screen::Main(m) = &self.screen
            && let Some(p) = m.popouts.iter().find(|p| p.id == id)
        {
            let title = m.channel_of(&p.pane).map_or("Chat", |c| c.title.as_str());
            return format!("{title} · {}", crate::APP_SHORT);
        }
        match &self.screen {
            Screen::Main(m) => {
                let unread = m.unread_total();
                if unread > 0 {
                    format!("{} · {} ({unread})", crate::APP_NAME, m.space.display_name)
                } else {
                    format!("{} · {}", crate::APP_NAME, m.space.display_name)
                }
            }
            _ => crate::APP_NAME.into(),
        }
    }

    /// Kumo's main window, once open.
    pub(crate) fn main_window(&self) -> Option<window::Id> {
        self.window
    }

    pub fn view(&self, id: window::Id) -> Element<'_, Message> {
        if Some(id) == self.pip {
            return ui::call_bar::view(self);
        }
        if let Screen::Main(m) = &self.screen
            && let Some(p) = m.popouts.iter().find(|p| p.id == id)
        {
            return ui::chat::window(self, m, p).map(move |msg| Message::Window(id, Box::new(msg)));
        }
        if id != self.window.unwrap_or(id) {
            // A conversation window of a space just left closes.
            return iced::widget::Space::new().into();
        }
        crate::frame_trace::time(crate::frame_trace::Span::View, || {
            iced::widget::container(ui::view(self))
                .id(ui::main_root())
                .into()
        })
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        crate::frame_trace::message(&message);
        #[cfg(not(target_arch = "wasm32"))]
        crate::hang_watch::beat();
        // A conversation's window sends the card's buttons wrapped.
        let inner = match &message {
            Message::Window(_, inner) => inner.as_ref(),
            other => other,
        };
        let person_action = matches!(
            inner,
            Message::OpenDirect(_)
                | Message::GoTo(_)
                | Message::Follow(_)
                | Message::StopFollowing(_)
                | Message::RemoveFollower(_)
                | Message::RequestFollow(_)
                | Message::Nudge(_)
                | Message::MuteParticipant(_)
        );
        if let Screen::Main(m) = &mut self.screen {
            if person_action {
                m.close_card();
            }
            // A click on a row opens or closes its conversation past the card's click-outside;
            // the row menu hides the card of its row, which would come back after.
            if person_action
                || matches!(
                    inner,
                    Message::OpenChannel(_)
                        | Message::OpenSession(_)
                        | Message::CloseConversation
                        | Message::RowMenu(Some(_))
                        // They move or swap the tile under the pointer.
                        | Message::Present(
                            crate::present::Msg::TogglePin(_) | crate::present::Msg::View(_)
                        )
                )
            {
                m.chat_card.dismiss();
            }
        }
        let tick = Tick::of(&message);
        let before = tick.map(|t| self.tick_state(t));
        let task = crate::frame_trace::time(crate::frame_trace::Span::Update, || {
            let mut task = self.handle(message);
            if !self.closing.is_empty() {
                let closing = std::mem::take(&mut self.closing);
                task = Task::batch([task, Task::batch(closing.into_iter().map(window::close))]);
            }
            self.sync_tray();
            self.sync_banner();
            self.sync_seen();
            let focused = self.main_focused();
            if let Screen::Main(m) = &mut self.screen
                && let Some(chat) = m.sync_session_seen(focused)
            {
                self.cards.seen_floor(chat, Instant::now());
            }
            self.sync_capture_hiding();
            if let Screen::Main(m) = &mut self.screen {
                m.sync_gallery_card(&self.call);
            }
            task
        });
        if let Some(t) = tick
            && before == Some(self.tick_state(t))
        {
            crate::quiet();
        }
        let wanted = self.wants_video();
        let large = matches!(&self.screen, Screen::Main(m) if m.faces_shown() || m.people_shown())
            || self.pip.is_some();
        let shown = [wanted, wanted && large];
        let before = std::mem::replace(&mut self.video_shown, shown);
        if before.iter().zip(shown).any(|(was, is)| *was && !is) {
            // Drawn once more after iced_wgpu's 2 s atlas hold (`Atlas::shrink`), so it lets the
            // cameras' layers go even in a window that otherwise doesn't redraw.
            let later = Task::perform(crate::os::sleep(Duration::from_secs(3)), |_| {
                Message::VideoGone
            });
            return Task::batch([task, later]);
        }
        task
    }

    /// What a timer's message can change on screen, to tell whether it changed anything (see
    /// [`Tick`]).
    fn tick_state(&self, tick: Tick) -> u64 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let hasher =
            std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default();
        let mut h = hasher.build_hasher();
        let m = match &self.screen {
            Screen::Main(m) => Some(m),
            _ => None,
        };
        match tick {
            Tick::Heartbeat => (self.slept, self.window).hash(&mut h),
            Tick::Idle => {}
            Tick::Hover => {
                m.map(|m| (&m.map_card, m.chat_card.shown())).hash(&mut h);
            }
            Tick::LocalRecording => {
                format!("{:?}", m.map(|m| &m.present.local)).hash(&mut h);
            }
            Tick::Video => {
                if let Some(m) = m {
                    // The cameras in any order.
                    let videos: u64 = m
                        .videos
                        .iter()
                        .map(|(k, v)| hasher.hash_one((k, v.id())))
                        .fold(0, u64::wrapping_add);
                    videos.hash(&mut h);
                    m.broadcast_frame
                        .as_ref()
                        .map(|(f, p, _)| (f.id(), p))
                        .hash(&mut h);
                    m.present
                        .viewing
                        .as_ref()
                        .map(|v| (&v.presenter, v.frame.as_ref().map(|f| f.id)))
                        .hash(&mut h);
                    m.share_waiting.hash(&mut h);
                }
            }
        }
        h.finish()
    }

    /// While you watch your own screen share (in any of its modes), Kumo's windows are left out
    /// of the capture: the screen showing itself showing itself flickered (a hall of mirrors),
    /// in full screen too once the chat was open over it; the others see what is under Kumo.
    fn sync_capture_hiding(&mut self) {
        let hide = match &self.screen {
            Screen::Main(m) => {
                self.backend.calls.sharing_screen()
                    && m.present.viewing.as_ref().map(|v| &v.presenter)
                        == m.office.map.self_id.as_ref()
            }
            _ => false,
        };
        if hide != self.capture_hidden {
            self.capture_hidden = hide;
            #[cfg(target_os = "macos")]
            crate::macos::hide_from_capture(hide);
        }
    }

    /// The tray follows the unread count, your status and the icon setting.
    fn sync_tray(&mut self) {
        let Some(tray) = &mut self.tray else { return };
        let mut state = match &self.screen {
            Screen::Main(m) => crate::tray::TrayState {
                unread: m.unread_total(),
                availability: m.office.me().and_then(|p| {
                    Availability::ALL
                        .into_iter()
                        .find(|a| a.as_str() == p.availability)
                }),
                ..Default::default()
            },
            _ => Default::default(),
        };
        state.monochrome = self.settings.monochrome_tray_icon;
        tray.set(&state);
    }

    /// The status banner follows your availability, wherever it was set (the tray, a
    /// shortcut, idle, another device).
    fn sync_banner(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let now = m
            .office
            .me()
            .and_then(|p| StatusBanner::of(&p.availability, p.availability_since));
        m.banner_open = now.is_some();
        if now.is_some() {
            m.status_banner = now;
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if let Message::VideoGone = message {
            return Task::none();
        }
        if let Message::SetStatus(_)
        | Message::QuickStatus { .. }
        | Message::StatusNoteSave
        | Message::StatusNoteKeep
        | Message::StatusMenuSave
        | Message::ApplySavedStatus(_) = message
        {
            // The user's own choice; idle detection no longer owns the status.
            self.idle.away = false;
        }
        match message {
            Message::Backend(event) => {
                let task = self.on_backend(event);
                self.sync_broadcasts();
                self.sync_call();
                Task::batch([task, self.close_pip_after_call()])
            }
            Message::Desktop(event) => self.on_desktop(event),
            #[cfg(not(target_arch = "wasm32"))]
            Message::ControlDevices(call, mic, speaker, devices) => {
                self.control_devices(call, mic, speaker, devices)
            }
            #[cfg(not(target_arch = "wasm32"))]
            Message::ControlSettings(call, values, picture) => {
                self.control_settings(call, &values, picture)
            }
            #[cfg(target_arch = "wasm32")]
            Message::ControlDevices(..) | Message::ControlSettings(..) => Task::none(),
            msg @ (Message::WindowOpened(..)
            | Message::CloseRequested(..)
            | Message::MainView(..)
            | Message::Resized(..)
            | Message::WindowMode(..)
            | Message::Unfocused(..)
            | Message::Focused(..)
            | Message::IdleCheck
            | Message::IdleRead(..)
            | Message::IdleMinutes(..)
            | Message::CopyText(..)
            | Message::OpenUrl(..)
            | Message::PlayVideo { .. }
            | Message::QuitBetterKumo
            | Message::BetterKumoGone
            | Message::KeepBetterKumo
            | Message::BetterKumoSeen(..)
            | Message::ToggleStartAtLogin) => self.on_desktop_msg(msg),
            #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
            msg @ Message::VideoFile(..) => self.on_desktop_msg(msg),
            Message::OpenRelaySettings => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let open = matches!(&self.screen, Screen::Main(m) if m.settings_dialog.value());
                    if open {
                        return self.update(Message::SettingsPage(
                            crate::settings_page::Page::Recordings,
                        ));
                    }
                    if let Screen::Main(m) = &mut self.screen {
                        m.settings_page = crate::settings_page::Page::Recordings;
                    }
                    // Opening Settings on this tab reads it.
                    self.relay_pane.tab = crate::relay_pane::Tab::Relay;
                }
                let open = self.update(Message::OpenSettings);
                let top = iced::widget::operation::scroll_to(
                    crate::ui::settings::SETTINGS_SCROLL,
                    iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                );
                Task::batch([open, top])
            }
            #[cfg(not(target_arch = "wasm32"))]
            Message::RelayPane(m) => self.on_relay_pane(*m),
            msg @ (Message::UpdateCheck(..)
            | Message::UpdateChecked { .. }
            | Message::UpdateInstall
            | Message::UpdateProgress(..)
            | Message::UpdateInstalled(..)) => self.on_update_msg(msg),
            Message::Account(msg) => self.update_account(msg),
            Message::Present(msg) => self.update_present(msg),
            Message::Inbox(msg) => self.on_inbox(msg),
            msg @ (Message::InviteLink(..)
            | Message::GuestName(..)
            | Message::JoinInvite
            | Message::InviteResolved(..)
            | Message::Email(..)
            | Message::Password(..)
            | Message::Link(..)
            | Message::SignInWithPassword
            | Message::SignInWithLink
            | Message::ImportSession
            | Message::OpenBrowserSignIn
            | Message::SignedIn(..)
            | Message::SpacesLoaded(..)
            | Message::PickSpace(..)
            | Message::SwitchSpace
            | Message::SignOut
            | Message::SignedOut) => {
                let task = self.on_session_msg(msg);
                // Leaving the office (signing out, another space) stops its music.
                Task::batch([task, self.sync_ambience()])
            }
            Message::Build(msg) => {
                let task = self.update_build(msg);
                Task::batch([task, self.want_office_images()])
            }
            Message::ImageLoaded(key, result) => self.image_loaded(key, result),
            Message::AudioFetched(url, result) => self.audio_fetched(url, result),
            Message::TypingTick => {
                if let Screen::Main(m) = &mut self.screen {
                    m.typing.tick(Instant::now());
                }
                Task::none()
            }
            Message::GifTick => {
                self.gif_ticked = Some(Instant::now());
                self.gif_tick()
            }
            msg @ (Message::Look(..)
            | Message::LookSettled(..)
            | Message::FontPicker(..)
            | Message::FontQuery(..)
            | Message::EditQuickReaction(..)
            | Message::QuickReactionQuery(..)
            | Message::QuickReactionGroup(..)
            | Message::SetQuickReaction(..)
            | Message::ResetQuickReactions
            | Message::SelectTheme(..)
            | Message::NewTheme
            | Message::EditTheme(..)
            | Message::DeleteTheme(..)
            | Message::DraftName(..)
            | Message::DraftDark(..)
            | Message::DraftColor(..)
            | Message::SaveTheme
            | Message::CancelTheme
            | Message::SystemTheme(..)
            | Message::ToggleSetting(..)
            | Message::NoticeSeconds(..)
            | Message::ChatTextSize(..)
            | Message::EmojiPickerSize(..)
            | Message::NotificationsDenied(..)) => self.on_settings_msg(msg),
            msg @ (Message::ToggleMic
            | Message::MicAllowed(..)
            | Message::MicOff
            | Message::ToggleCamera
            | Message::VideoTick
            | Message::BroadcastMute(..)
            | Message::BroadcastRetry(..)
            | Message::BroadcastDrag(..)
            | Message::BroadcastZoom(..)
            | Message::ToggleGallery
            | Message::MicDevice(..)
            | Message::SpeakerDevice(..)
            | Message::OwnCamera(..)
            | Message::AudioDevices(..)
            | Message::Cameras(..)
            | Message::CameraDevice(..)
            | Message::ToggleDeviceMenu(..)
            | Message::ToggleScreenShare
            | Message::ShareScreen(..)
            | Message::ScreenQuality(..)
            | Message::CloseSharePicker
            | Message::MuteParticipant(..)) => self.on_call_msg(msg),
            Message::Key(event) => self.on_key(event),
            Message::ChatKey(window, ignored) => {
                self.chat_key(ignored && self.main_window() == Some(window))
            }
            Message::EscapeKey(target, repeat) => self.on_escape(target, repeat),
            Message::ByEscape(msg) => self.by_escape(*msg),
            Message::TogglePip => self.toggle_pip(),
            Message::Window(id, msg) => self.on_window_msg(id, *msg),
            msg @ (Message::AttachmentMenu(..)
            | Message::Attachment(..)
            | Message::AttachmentDone(..)
            | Message::RevealFile(..)) => self.update_attachments(msg),
            Message::PhotoStep(by) => self.step_photo(by),
            Message::PopOut(url) => self.pop_out(url),
            // Only a conversation's window has it (`on_window_msg`).
            Message::DockPopout => Task::none(),
            Message::ShowWindow => self.show_window(),
            Message::Frame(now) => {
                self.check_floor_ready();
                self.on_frame(now);
                // While frames run, the chat's GIFs step with them rather than on a timer of
                // their own between two frames (see `subscription`).
                if self.focused
                    && self.images.animating(now)
                    && self
                        .gif_ticked
                        .is_none_or(|at| now.saturating_duration_since(at) >= GIF_TICK)
                {
                    self.gif_ticked = Some(now);
                    return self.gif_tick();
                }
                Task::none()
            }
            Message::Tick => {
                self.tick();
                Task::none()
            }
            Message::Heartbeat => self.sleep_window(),
            Message::TrayCycle => match self.window {
                Some(id) => {
                    eprintln!("tray-cycle: closed");
                    self.update(Message::CloseRequested(id))
                }
                None => {
                    eprintln!("tray-cycle: opened");
                    self.show_window()
                }
            },
            Message::Card(msg) => self.on_card(msg),
            Message::Backdrop(msg) => self.on_backdrop(msg),
            Message::CameraBackground(msg) => self.on_camera_background(msg),
            Message::DismissToast(id) => match self.dismiss_toast(id) {
                Some(action) => self.update(action),
                None => Task::none(),
            },
            Message::CloseToast(id) => {
                self.dismiss_toast(id);
                Task::none()
            }
            msg @ (Message::PreviewSound(..)
            | Message::ChooseSound(..)
            | Message::SoundFilePicked(..)
            | Message::SoundsFetched
            | Message::SoundVolume(..)
            | Message::SoundVolumeSet(..)
            | Message::SoundDevice(..)
            | Message::SoundDevices(..)
            | Message::ReadSoundDevices) => self.on_sound_msg(msg),
            message => self.update_main(message),
        }
    }

    fn update_main(&mut self, message: Message) -> Task<Message> {
        match message {
            msg @ (Message::Map(..)
            | Message::ZoomBy(..)
            | Message::CenterOnMe
            | Message::ChangeFloor(..)
            | Message::SelectPerson(..)
            | Message::PeopleQuery(..)
            | Message::GoTo(..)
            | Message::Follow(..)
            | Message::RequestFollow(..)
            | Message::StopFollowing(..)
            | Message::RemoveFollower(..)
            | Message::ToggleDoor(..)
            | Message::ToggleMyDoor
            | Message::ToggleHand
            | Message::Prompt(..)
            | Message::PasswordDraft(..)
            | Message::SubmitPassword
            | Message::CancelPassword
            | Message::GoHome
            | Message::FindPeople
            | Message::ToggleMiniMap
            | Message::ToggleShortcuts
            | Message::Nudge(..)) => self.update_map(msg),
            msg @ (Message::TogglePeople
            | Message::ToggleSection(..)
            | Message::SortSidebar(..)
            | Message::ToggleSortMenu
            | Message::RowMenu(..)
            | Message::MarkRead(..)
            | Message::MarkedRead(..)
            | Message::ToggleStatus(..)
            | Message::ToggleChat
            | Message::CloseConversation
            | Message::OpenSettings
            | Message::ShowUpdates
            | Message::CloseSettings
            | Message::OpenGuide
            | Message::GuideStep(..)
            | Message::FinishGuide
            | Message::SettingsPage(..)
            | Message::SettingsGrab(..)
            | Message::SettingsDrag(..)
            | Message::SettingsRelease
            | Message::SettingsResetFrame
            | Message::SettingsQuery(..)
            | Message::FocusSettingsSearch
            | Message::SettingsTyped(..)
            | Message::RebindPeople(..)
            | Message::SetPeopleKey(..)
            | Message::ToggleMapMenu(..)
            | Message::StatusNote(..)
            | Message::SetStatus(..)
            | Message::StatusMenuSave
            | Message::QuickStatus { .. }
            | Message::StatusNoteInput(..)
            | Message::StatusTyped(..)
            | Message::StatusNoteSave
            | Message::StatusNoteKeep
            | Message::StatusNoteClose
            | Message::StatusNotePick(..)
            | Message::ToggleSaveAs
            | Message::SaveCurrentStatus
            | Message::SaveStatus(..)
            | Message::ApplySavedStatus(..)
            | Message::RemoveSavedStatus(..)
            | Message::ToggleSavedStatuses
            | Message::SavedDragStart(..)
            | Message::SavedDragOver(..)
            | Message::SavedDragEnd
            | Message::EditSavedStatus(..)
            | Message::SavedEditInput(..)
            | Message::SavedEditAvailability(..)
            | Message::SavedEditSave
            | Message::SavedEditCancel
            | Message::Emote(..)
            | Message::OwnTileHover(..)
            | Message::OwnReactHover(..)
            | Message::PersonCard(..)
            | Message::EmoteQuery(..)
            | Message::EmoteGroup(..)
            | Message::CloseMenus
            | Message::SessionDraft(..)
            | Message::SessionStep(..)
            | Message::OpenSession(..)
            | Message::SessionSend) => self.update_panels(msg),
            msg @ (Message::OpenDirect(..)
            | Message::DirectOpened(..)
            | Message::ChatQuery(..)
            | Message::OpenChannel(..)
            | Message::ChatScrolled { .. }
            | Message::ChatDone(..)
            | Message::LoadOlder
            | Message::OlderLoaded(..)
            | Message::OpenThread(..)
            | Message::OpenThreadPanel(..)
            | Message::CloseThread
            | Message::ResizeStart(..)
            | Message::ResizeMove(..)
            | Message::ResizeEnd
            | Message::ToggleReactionPicker(..)
            | Message::ReactionQuery(..)
            | Message::ReactionGroup(..)
            | Message::ThreadDraft(..)
            | Message::ThreadStep(..)
            | Message::SendThread
            | Message::React(..)
            | Message::Hover(..)
            | Message::Unhover(..)
            | Message::ToolbarHover(..)
            | Message::Edit(..)
            | Message::EditAction(..)
            | Message::EditStep(..)
            | Message::SaveEdit
            | Message::CancelEdit
            | Message::Delete(..)
            | Message::AskDelete(..)
            | Message::CancelDelete
            | Message::OpenPhoto(..)
            | Message::ClosePhoto) => self.update_chat(msg),
            msg @ (Message::Compose(..)
            | Message::ComposeStep(..)
            | Message::FieldStep(..)
            | Message::MentionPick(..)
            | Message::MentionMove(..)
            | Message::MentionDismiss
            | Message::ToggleGifs
            | Message::GifQuery(..)
            | Message::GifsScrolled { .. }
            | Message::GifsFound(..)
            | Message::SendGif(..)
            | Message::ToggleEmoji
            | Message::FocusComposer
            | Message::EmojiQuery(..)
            | Message::EmojiGroup(..)
            | Message::InsertEmoji(..)
            | Message::Paste
            | Message::Pasted(..)
            | Message::PasteText(..)
            | Message::FileHovered
            | Message::FilesHoveredLeft
            | Message::FileDropped(..)
            | Message::AttachFiles
            | Message::FilesPicked(..)
            | Message::FileLoaded(..)
            | Message::RemoveFile(..)
            | Message::DiscardDraft(..)
            | Message::DraftAutosave(..)
            | Message::Send) => self.update_composer(msg),
            _ => Task::none(),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let now = Instant::now();
        // `KUMO_TRAY_CYCLE=<seconds>`: to the tray and back, over and over, to measure what a
        // closed window leaves behind.
        let tray_cycle = crate::os::env("KUMO_TRAY_CYCLE")
            .and_then(|s| s.parse::<u64>().ok())
            .map(|secs| iced::time::every(Duration::from_secs(secs)).map(|_| Message::TrayCycle));
        let mut subs = vec![
            Subscription::run(backend::events).map(Message::Backend),
            Subscription::run(crate::desktop::events).map(Message::Desktop),
            window::close_requests().map(Message::CloseRequested),
            #[cfg(not(target_arch = "wasm32"))]
            iced::time::every(crate::hang_watch::BEAT).map(|_| Message::Heartbeat),
            iced::system::theme_changes().map(Message::SystemTheme),
            iced::event::listen_with(|event, _status, id| match event {
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Unfocused(id)),
                iced::Event::Window(window::Event::Focused) => Some(Message::Focused(id)),
                iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size))
                }
                // Each to the window the files are over.
                iced::Event::Window(window::Event::FileHovered(_)) => {
                    Some(Message::Window(id, Box::new(Message::FileHovered)))
                }
                iced::Event::Window(window::Event::FilesHoveredLeft) => {
                    Some(Message::Window(id, Box::new(Message::FilesHoveredLeft)))
                }
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Message::Window(id, Box::new(Message::FileDropped(path))))
                }
                _ => None,
            }),
        ];
        subs.extend(tray_cycle);
        if let Screen::Main(m) = &self.screen {
            subs.push(keyboard::listen().map(Message::Key));
            subs.push(iced::event::listen_with(keys::settings_shortcut));
            subs.push(iced::event::listen_with(keys::chat_shortcut));
            if m.settings_dialog.value() {
                subs.push(iced::event::listen_with(keys::settings_typed));
                if self.rebinding_people {
                    subs.push(iced::event::listen_with(keys::people_key_typed));
                }
            }
            let frames = m.animating(now) || m.last_frame.is_none();
            if frames {
                subs.push(window::frames().map(Message::Frame));
            }
            // Behind other windows the dots need not move, but typists gone quiet still go.
            if m.typing.any() {
                let every = if self.focused {
                    crate::typing::DOT_STEP
                } else {
                    crate::typing::STALE / 2
                };
                subs.push(iced::time::every(every).map(|_| Message::TypingTick));
            }
            // The calendar: fetched every 5 minutes, the current meeting checked every minute.
            subs.push(
                iced::time::every(Duration::from_secs(kumo_core::calendar::CURRENT_EVENT_SECS))
                    .map(|_| Message::Account(crate::account::Msg::CalendarTick)),
            );
            // Better Kumo starting or quitting moves the phones and agents (see
            // `better_kumo_seen`).
            #[cfg(not(target_arch = "wasm32"))]
            if m.space.guest.is_none() {
                subs.push(Subscription::run(better_kumo_changes).map(Message::BetterKumoSeen));
            }
            // GIFs' usual 25 fps, while the window has focus and a moving GIF was drawn lately;
            // while frames run, at a frame instead (a timer of their own would draw the window
            // once more between two frames).
            if self.focused && self.images.animating(now) {
                if !frames {
                    subs.push(iced::time::every(GIF_TICK).map(|_| Message::GifTick));
                }
            } else if self.focused && self.images.floor_animating(now) {
                // The Floor redraws its GIFs itself at each frame's own time; this only loads
                // stopped ones again and follows the zoom.
                subs.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::GifTick));
            }
            if self.wants_video() {
                // About 15 pictures a second: enough for faces in avatar circles. In the tray the
                // tick only follows the call (a share ending or going live, cameras to receive).
                let every = if self.window.is_some() || self.pip.is_some() {
                    66
                } else {
                    500
                };
                subs.push(
                    iced::time::every(Duration::from_millis(every)).map(|_| Message::VideoTick),
                );
            }
            if self.update_way != crate::updater::Way::Never {
                subs.push(
                    iced::time::every(crate::updater::CHECK_EVERY)
                        .map(|_| Message::UpdateCheck(false)),
                );
            }
            if self.settings.away_when_idle_minutes > 0 {
                subs.push(iced::time::every(crate::idle::CHECK_EVERY).map(|_| Message::IdleCheck));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.focused
                && m.settings_dialog.value()
                && self.relay_pane.tab == crate::relay_pane::Tab::Relay
            {
                subs.push(
                    iced::time::every(crate::relay_pane::POLL)
                        .map(|_| Message::from(crate::relay_pane::Msg::Poll)),
                );
            }
            if m.card_waiting() || m.chat_card.waiting() {
                subs.push(
                    iced::time::every(Duration::from_millis(100))
                        .map(|_| Message::Map(crate::ui::map::MapEvent::HoverTick)),
                );
            }
            if m.present.place.dragging() {
                subs.push(iced::event::listen_with(crate::ui::present::place_events));
            }
            if m.broadcast.dragging() {
                subs.push(iced::event::listen_with(crate::ui::broadcast::drag_events));
            }
            if m.resizing.is_some() {
                subs.push(iced::event::listen_with(resize_end_events));
            }
            if m.settings_grab.is_some() {
                subs.push(iced::event::listen_with(settings_drag_events));
            }
            // The local recorder (the bundled Relay's meetings): closely while Record's menu
            // is open or it records, else now and then for the dock's Record. The browser has
            // none: its read is always empty there.
            #[cfg(not(target_arch = "wasm32"))]
            if crate::demo::dir().is_none()
                && (m.present.watching_local() || self.backend.bundled.status().is_some())
            {
                subs.push(
                    iced::time::every(Duration::from_secs(if m.present.watching_local() {
                        1
                    } else {
                        5
                    }))
                    .map(|_| Message::Present(crate::present::Msg::LocalTick)),
                );
            }
            let escape_target = self.escape_target();
            // Only while the card is on top: under Settings a pick would change the status unseen.
            if crate::status_note::PICK_MODIFIER.is_some()
                && escape_target == Some(keys::Escape::StatusNote)
            {
                subs.push(iced::event::listen_with(keys::status_pick));
            }
            if m.saved_drag.is_some() {
                subs.push(iced::event::listen_with(saved_drag_end_events));
            }
            // No `by_escape` message may change the target: the re-track would drop this stream
            // with the press still in it (a context menu's dismiss does, and wants it dropped).
            if let Some(target) = escape_target {
                subs.push(
                    iced::event::listen_with(keys::escape_pressed)
                        .with(target)
                        .map(|(target, repeat)| Message::EscapeKey(target, repeat)),
                );
            }
            if m.present.ticking() {
                subs.push(
                    iced::time::every(crate::present::TICK)
                        .map(|_| Message::Present(crate::present::Msg::PointerTick)),
                );
            }
            if self.notices_expire() || m.walk_target.is_some() || m.present.recording.is_some() {
                subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
            }
        } else if self.notices_expire() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
        }
        if self
            .toasts
            .iter()
            .chain(&self.floor_notices)
            .any(|t| t.anim.is_animating(now))
            || self.cards.animating(now)
        {
            subs.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(subs)
    }
}

/// Only changes are told: each message redraws the window.
#[cfg(not(target_arch = "wasm32"))]
fn better_kumo_changes() -> impl iced::futures::Stream<Item = bool> {
    iced::futures::stream::unfold(None, |last: Option<bool>| async move {
        loop {
            if last.is_some() {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            let running = crate::os::blocking(crate::bundled::better_kumo_running)
                .await
                .unwrap_or(false);
            if last != Some(running) {
                return Some((running, Some(running)));
            }
        }
    })
}

/// Timers whose message often changes nothing on screen: then it is marked quiet and the
/// window isn't redrawn for it (`iced_winit::quiet`). A window redrawn every second keeps the
/// GPU driver's pools in use (90 MB on an M4); they go some 12 seconds after it stops.
#[derive(Clone, Copy)]
enum Tick {
    /// Every second: puts the window to sleep when it has been out of sight.
    Heartbeat,
    /// Every 15 seconds: reads how long the computer has been idle; an "away" goes to the
    /// server and comes back as a change of its own.
    Idle,
    /// The local recorder's state, every 1–5 seconds.
    LocalRecording,
    /// About 15 times a second while someone in the call has a camera on.
    Video,
    /// Ten times a second while a person's card may open or close.
    Hover,
}

impl Tick {
    fn of(message: &Message) -> Option<Self> {
        match message {
            Message::Heartbeat => Some(Self::Heartbeat),
            Message::IdleCheck | Message::IdleRead(_) => Some(Self::Idle),
            Message::Present(crate::present::Msg::LocalTick) => Some(Self::LocalRecording),
            Message::VideoTick => Some(Self::Video),
            Message::Map(crate::ui::map::MapEvent::HoverTick) => Some(Self::Hover),
            _ => None,
        }
    }
}
