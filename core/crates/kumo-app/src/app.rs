//! The application: state, messages, `update` and `subscription`. Views live in `ui::*`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

use iced::animation::Animation;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::canvas::Cache;
use iced::widget::text_editor;
use iced::{Element, Point, Size, Subscription, Task, window};
use kumo_core::ClientOp;
use kumo_core::chat::{
    Attachment, ChannelCategory, ChannelRow, ChatEvent, ConnectionState, MessageRow,
    OutgoingMessage,
};
use kumo_core::space::{SessionChat, SpaceState, SpaceUpdate};
use kumo_core::ws::{
    Availability, Command, Direction, DoorData, JoinData, Position, SessionChatData,
    UserStatusChange,
};

use crate::anim;
use crate::backend::{self, Backend, Event};
use crate::chat_state::{Pane, ReactionPicker, ThreadChange, ThreadMode};
use crate::composer::{self, Candidate, Composer};
use crate::images::{Images, Key as ImageKey, Loaded, Shape};
use crate::settings::{Settings, SpaceRef};
use crate::sound::{self, Sound};
use crate::ui;
use crate::ui::map::{Camera, MapEvent};

const MESSAGE_PAGE: u32 = 120;
/// The ring drawn where you click to walk.
pub const RIPPLE: Duration = Duration::from_millis(400);
/// `KUMO_WALK_LOG`: prints when a walk was sent and each move the server makes of you (the
/// step timing `glide` is built on), read once.
fn walk_log() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("KUMO_WALK_LOG").is_some());
    *ON
}

/// `KUMO_START_FLOOR=<Floor name>`: enter that Floor instead of the home spot (for test copies
/// of Kumo kept away from colleagues).
fn start_floor() -> Option<String> {
    std::env::var("KUMO_START_FLOOR")
        .ok()
        .filter(|s| !s.trim().is_empty())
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

/// The longest a Floor waits for its pictures before it shows anyway.
const FLOOR_WAIT: Duration = Duration::from_secs(4);
const TOAST_TTL: Duration = Duration::from_secs(6);
/// How fast the camera glides to a goal (per second).
const CAMERA_EASE: f32 = 12.0;

pub struct App {
    pub backend: Arc<Backend>,
    pub settings: Settings,
    pub images: Images,
    pub screen: Screen,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    /// Message cards at the top right (see `cards`).
    pub cards: crate::cards::Cards,
    focused: bool,
    /// The system's appearance, for the "system" theme.
    system_dark: bool,
    /// A theme being made or edited; the app shows it live while it is open.
    pub theme_editor: Option<ThemeDraft>,
    /// Better Kumo is running: Kumo asks before starting its own copy of the Relay.
    pub better_kumo_conflict: bool,
    /// Kumo's Relay stopped (or never started) because Better Kumo runs; it starts once
    /// Better Kumo quits.
    relay_yielded: bool,
    pub start_at_login: bool,
    /// The Floor's call as the call machine sees it (see `calls`).
    pub call: kumo_core::call::CallView,
    /// Microphones and speakers, read when Settings opens with calls on.
    pub audio_devices: (Vec<String>, Vec<String>),
    /// Census keys of the people speaking in the call.
    pub speaking: Vec<String>,
    /// Census keys of the people in the call with their microphone off (yours included).
    pub mic_off: Vec<String>,
    /// The connection quality last told to the office (`setNetworkThreshold`).
    network_sent: Option<kumo_core::call::NetworkQuality>,
    /// Kumo's window, once open: the tray and links show it.
    window: Option<window::Id>,
    /// The call's pop-out window (the official app's Picture-in-Picture), while open.
    pub pip: Option<window::Id>,
    /// The main window's width, for panel widths that leave the map some room.
    pub window_width: Option<f32>,
    /// Made once the window is open (macOS wants the event loop running).
    tray: Option<crate::tray::Tray>,
    /// Kumo set Away because nobody was at the computer (see `idle`).
    idle_away: bool,
    pub update: crate::updater::UpdateState,
    /// How this copy of Kumo gets a newer version.
    pub update_way: crate::updater::Way,
}

/// The four colours of a theme under edit, as typed (hex).
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeDraft {
    /// The custom theme being edited; `None` for a new one.
    pub id: Option<String>,
    pub name: String,
    pub dark: bool,
    /// Background, panels, text, accent.
    pub colors: [String; 4],
}

impl ThemeDraft {
    pub const SLOTS: [&'static str; 4] = ["Background", "Panels", "Text", "Accent"];

    pub fn from_tokens(id: Option<String>, name: String, tokens: &crate::theme::Tokens) -> Self {
        let b = tokens.base();
        Self {
            id,
            name,
            dark: b.dark,
            colors: [b.background, b.surface, b.text, b.accent].map(crate::themes::to_hex),
        }
    }

    pub fn base(&self) -> Option<crate::theme::Base> {
        let c = |i: usize| crate::themes::parse_hex(&self.colors[i]);
        Some(crate::theme::Base {
            dark: self.dark,
            background: c(0)?,
            surface: c(1)?,
            text: c(2)?,
            accent: c(3)?,
        })
    }
}

pub enum Screen {
    Loading,
    SignIn(SignIn),
    Spaces(Spaces),
    Main(Box<Main>),
}

#[derive(Default)]
pub struct SignIn {
    pub email: String,
    pub password: String,
    pub link: String,
    /// "Join as a guest": an invite link and the name to show.
    pub invite: String,
    pub guest_name: String,
    pub busy: bool,
    pub error: Option<String>,
    pub can_import: bool,
}

#[derive(Default)]
pub struct Spaces {
    pub list: Vec<SpaceRef>,
    pub loading: bool,
    pub error: Option<String>,
    /// "Join with an invite link".
    pub invite: String,
    /// Right after sign-in, the saved, only or default space opens without asking.
    pub auto: bool,
}

/// Where the status menu opens from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Sidebar,
    Dock,
}

/// Small menus of the map's floating controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMenu {
    Floors,
    Reactions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideTab {
    People,
    Talk,
}

#[derive(Debug, Clone)]
pub struct SessionLine {
    pub chat: SessionChat,
    pub sender: String,
    pub text: String,
    pub at: i64,
    pub mine: bool,
}

/// Something someone asks of you on the Floor, shown until you answer or dismiss it.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub id: u64,
    pub kind: PromptKind,
    /// The asker's census key and Firebase uid (for "Message").
    pub person: String,
    pub uid: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    /// Someone knocked on a Door: the Zone and wall segment when the frame names them.
    Knock {
        zone: Option<String>,
        wall: Option<String>,
    },
    /// Someone asks you to follow them.
    Follow,
    /// A meeting of your calendar is about to start (`person` is the event id, `name` its
    /// title): "Go to Room", "Go to" or "Join Meeting".
    Meeting {
        line: String,
        target: Option<kumo_core::calendar::MeetingTarget>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptChoice {
    Accept,
    Message,
    Dismiss,
}

/// `ROOM_PASSWORD_REQUIRED`: the Floor asks for a password.
#[derive(Debug, Clone, PartialEq)]
pub struct PasswordPrompt {
    pub floor: String,
    pub draft: String,
    pub wrong: bool,
}

/// A `join` on its way: what to send once the Floor is entered, and what to repeat with a
/// password.
#[derive(Debug, Clone, PartialEq)]
struct PendingJoin {
    floor: String,
    destination: Option<Position>,
    then: Option<ClientOp>,
}

pub struct Toast {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub at: Instant,
    /// Slides and fades in; out again before it is removed.
    pub anim: Animation<bool>,
}

/// Collapsible groups of the sidebar's conversation list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Channels,
    Direct,
}

pub use crate::chat_state::Thread;

pub struct Main {
    pub space: SpaceRef,
    /// The chat column (sidebar and conversation); the official app's Chat button.
    pub chat_panel: Animation<bool>,
    /// The open conversation, docked next to the map.
    pub conversation: Animation<bool>,
    pub settings_dialog: Animation<bool>,
    pub status_anchor: Anchor,
    pub map_menu: Option<MapMenu>,
    /// The reactions menu's emoji search and group (see `ui::reactions`).
    pub emote_query: String,
    pub emote_group: usize,
    // Office
    pub office: SpaceState,
    pub camera: Camera,
    pub follow_me: bool,
    pub floor_cache: Cache,
    pub overhead_cache: Cache,
    /// Camera pictures in avatars, by census key (see `calls::video_frames`).
    pub videos: HashMap<String, iced::widget::image::Handle>,
    /// The Broadcast window (see `crate::broadcast`).
    pub broadcast: crate::broadcast::Overlay,
    /// Its newest picture and the engine peer it came from.
    pub broadcast_frame: Option<(iced::widget::image::Handle, String)>,
    pub positions: HashMap<String, Point>,
    /// How each avatar gets from one server position to the next (see `glide`).
    glides: crate::glide::Glides,
    /// The Floor is drawn once its pictures are in (or after [`FLOOR_WAIT`]), never as bare
    /// floor with the walls and furniture popping in.
    pub floor_ready: bool,
    floor_since: Instant,
    /// `KUMO_WALK_LOG`: when the last walk was sent and when the server last moved you.
    pub walk_sent: Option<Instant>,
    pub walk_moved: Option<Instant>,
    last_frame: Option<Instant>,
    pub selected_person: Option<String>,
    pub walk_target: Option<(Point, Instant)>,
    /// A `join` was sent on this connection: the web protocol sends no Floor until the
    /// client enters one.
    entered: bool,
    /// The Floor to go back to after a reconnect.
    last_floor: Option<String>,
    keys_down: HashSet<Direction>,
    pub side: SideTab,
    pub people_query: String,
    pub session: Vec<SessionLine>,
    pub session_draft: String,
    pub session_public: bool,
    pub status_message: String,
    pub status_menu: Animation<bool>,
    /// The status message input a status shortcut opens (`status_note`).
    pub status_note: Option<crate::status_note::StatusNote>,
    pub people_panel: Animation<bool>,
    pub thread_panel: Animation<bool>,
    pub collapsed: HashSet<Section>,
    /// Where the camera glides to after a button press (zoom, center on me).
    pub camera_goal: Option<Camera>,
    // Chat
    pub self_id: String,
    pub connection: ConnectionState,
    pub channels: Vec<ChannelRow>,
    pub chat_query: String,
    pub open: Option<String>,
    pub messages: Vec<MessageRow>,
    /// The conversation is scrolled away from its newest messages (their GIFs stand still).
    pub reading_older: bool,
    pub message_limit: u32,
    pub loading_older: bool,
    pub composer: Composer,
    /// Files are being dragged over the window.
    pub drop_hover: bool,
    pub editing: Option<i64>,
    pub hovered_message: Option<i64>,
    pub thread: Option<Thread>,
    /// The panel whose edge is being dragged.
    pub resizing: Option<Pane>,
    pub reaction_picker: Option<ReactionPicker>,
    pub typing: HashMap<String, Vec<String>>,
    // Floor extras
    pub prompts: Vec<Prompt>,
    /// The call's gallery over the map (the dock's Gallery).
    pub gallery: bool,
    /// Present's picker is open, with the screens and windows to choose from.
    pub share_picker: Option<Vec<crate::calls::ShareSource>>,
    next_prompt: u64,
    pub password: Option<PasswordPrompt>,
    pending_join: Option<PendingJoin>,
    pub shortcuts_open: bool,
    /// Profile, photo, calendar and space administration (see `account`).
    pub account: crate::account::Account,
    /// Build mode (see `build`).
    pub build: crate::build::Build,
    /// The furniture whose picture, text or link is showing.
    pub shown: Option<crate::build::Shown>,
    /// Pinned people, presentations with pointers, recordings (see `present`).
    pub present: crate::present::Present,
    /// The room an invite link leads to, walked into once its Floor is entered.
    invite_zone: Option<String>,
}

impl Main {
    fn new(space: SpaceRef, zoom: f32) -> Self {
        Self {
            space,
            chat_panel: anim::toggle(true, anim::PANEL),
            conversation: anim::toggle(false, anim::PANEL),
            settings_dialog: anim::toggle(false, anim::QUICK),
            status_anchor: Anchor::Sidebar,
            map_menu: None,
            emote_query: String::new(),
            emote_group: 0,
            office: SpaceState::default(),
            camera: Camera {
                zoom,
                ..Camera::default()
            },
            follow_me: true,
            floor_cache: Cache::new(),
            overhead_cache: Cache::new(),
            videos: HashMap::new(),
            broadcast: Default::default(),
            broadcast_frame: None,
            positions: HashMap::new(),
            glides: Default::default(),
            floor_ready: false,
            floor_since: Instant::now(),
            walk_sent: None,
            walk_moved: None,
            last_frame: None,
            selected_person: None,
            walk_target: None,
            entered: false,
            last_floor: None,
            keys_down: HashSet::new(),
            side: SideTab::People,
            people_query: String::new(),
            session: Vec::new(),
            session_draft: String::new(),
            session_public: false,
            status_message: String::new(),
            status_menu: anim::toggle(false, anim::QUICK),
            status_note: None,
            people_panel: anim::toggle(false, anim::PANEL),
            thread_panel: anim::toggle(false, anim::PANEL),
            collapsed: HashSet::new(),
            camera_goal: None,
            self_id: String::new(),
            connection: ConnectionState::Offline,
            channels: Vec::new(),
            chat_query: String::new(),
            open: None,
            messages: Vec::new(),
            message_limit: MESSAGE_PAGE,
            loading_older: false,
            composer: Composer::default(),
            drop_hover: false,
            editing: None,
            hovered_message: None,
            reading_older: false,
            thread: None,
            resizing: None,
            reaction_picker: None,
            typing: HashMap::new(),
            prompts: Vec::new(),
            gallery: false,
            share_picker: None,
            next_prompt: 0,
            password: None,
            pending_join: None,
            shortcuts_open: false,
            account: crate::account::Account::default(),
            build: crate::build::Build::default(),
            shown: None,
            present: crate::present::Present::default(),
            invite_zone: None,
        }
    }

    pub(crate) fn push_prompt(&mut self, kind: PromptKind, person: String, name: String) {
        // One prompt per person and kind: a second knock replaces the first.
        self.prompts.retain(|p| {
            !(p.person == person
                && std::mem::discriminant(&p.kind) == std::mem::discriminant(&kind))
        });
        self.next_prompt += 1;
        let uid = self
            .office
            .person(&person)
            .map(|p| p.uid.clone())
            .unwrap_or_default();
        self.prompts.push(Prompt {
            id: self.next_prompt,
            kind,
            person,
            uid,
            name,
        });
        if self.prompts.len() > 3 {
            self.prompts.remove(0);
        }
    }

    /// Enters a Floor, then sends `then` (a walk) once there. A password Floor answers with
    /// `ROOM_PASSWORD_REQUIRED`, and the prompt repeats this join with the password.
    pub(crate) fn join_floor(
        &mut self,
        backend: &Backend,
        floor: String,
        destination: Option<Position>,
        then: Option<ClientOp>,
    ) {
        backend.send(ClientOp::Join(JoinData {
            room_name: Some(floor.clone()),
            destination,
            ..JoinData::default()
        }));
        self.pending_join = Some(PendingJoin {
            floor,
            destination,
            then,
        });
    }

    /// The Door op for a click on a Door: open a closed one (from outside the room that
    /// knocks), close an open one, as the web client does.
    fn door_op(&self, zone_id: &str, wall_id: &str) -> Option<(ClientOp, bool)> {
        let map = &self.office.map;
        let zone = map.zones.get(zone_id)?;
        let data = DoorData {
            room_id: map.current_floor_id()?.to_string(),
            zone_id: zone_id.to_string(),
            wall_segment_id: wall_id.to_string(),
        };
        let inside = map.me().and_then(|a| a.zone_id.as_deref()) == Some(zone_id);
        Some(if zone.open {
            (ClientOp::CloseDoor(data), false)
        } else {
            (ClientOp::OpenDoor(data), !inside)
        })
    }

    pub fn redraw_map(&self) {
        self.floor_cache.clear();
        self.overhead_cache.clear();
    }

    fn avatars_moving(&self) -> bool {
        self.office.map.avatars_here().any(|a| {
            self.positions
                .get(&a.id)
                .is_some_and(|p| p.distance(Point::new(a.x as f32, a.y as f32)) > 0.5)
        })
    }

    fn animating(&self, now: Instant) -> bool {
        self.avatars_moving()
            || self
                .walk_target
                .is_some_and(|(_, at)| at.elapsed() < RIPPLE)
            // The wait for a Floor's pictures is at most FLOOR_WAIT; with no Floor yet there is
            // nothing to time.
            || (!self.floor_ready && self.office.map.current_floor().is_some())
            || self.camera_goal.is_some()
            || self.status_menu.is_animating(now)
            || self.chat_panel.is_animating(now)
            || self.conversation.is_animating(now)
            || self.settings_dialog.is_animating(now)
            || self.people_panel.is_animating(now)
            || self.thread_panel.is_animating(now)
    }

    pub fn status_open(&self) -> bool {
        self.status_menu.value()
    }

    /// A popover of the map is open: the status menu over the dock, the floors list, the
    /// reactions menu or the screen-share picker. A click anywhere else closes it.
    pub fn map_popover_open(&self) -> bool {
        self.map_menu.is_some()
            || (self.status_open() && self.status_anchor == Anchor::Dock)
            || self.share_picker.is_some()
            || self.present.menu.is_some()
            || self.status_note.is_some()
    }

    /// Closes every popover (a click outside, or Escape).
    pub fn close_menus(&mut self, now: Instant) {
        if self.status_open() {
            self.status_menu.go_mut(false, now);
        }
        self.map_menu = None;
        self.share_picker = None;
        self.present.menu = None;
        self.status_note = None;
    }

    pub fn unread_total(&self) -> u64 {
        self.channels.iter().map(|c| c.unread).sum()
    }

    pub fn open_channel(&self) -> Option<&ChannelRow> {
        let url = self.open.as_deref()?;
        self.channels.iter().find(|c| c.url == url)
    }

    /// Who the `@mention` being typed can complete to: the conversation's members, then the
    /// rest of the space.
    pub fn suggestions(&self, backend: &Backend) -> Vec<Candidate> {
        let Some((.., query)) = self.composer.mention_query() else {
            return Vec::new();
        };
        let channel = self.open_channel();
        let members = channel.map(|c| c.members.as_slice()).unwrap_or_default();
        let directory = if query.is_empty() {
            Vec::new()
        } else {
            backend
                .chat()
                .map(|e| {
                    e.directory_snapshot()
                        .into_values()
                        .map(|u| (u.user_id, u.name, u.avatar_url))
                        .collect()
                })
                .unwrap_or_default()
        };
        let in_channel = channel.is_some_and(|c| c.category() == ChannelCategory::Channel);
        composer::candidates(members, directory, &self.self_id, &query, in_channel)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Backend(Event),
    /// The tray, a second launch or a `kumospace://` link (see `desktop`).
    Desktop(crate::desktop::DesktopEvent),
    WindowOpened(window::Id),
    CloseRequested(window::Id),
    IdleCheck,
    IdleRead(Option<u64>),
    IdleMinutes(u32),
    /// Looks for a newer Kumo; `true` when the user asked (a failure is then shown).
    UpdateCheck(bool),
    UpdateChecked(bool, Result<String, String>),
    UpdateInstall,
    UpdateProgress(u8),
    UpdateInstalled(Result<(), String>),
    CopyText(String),
    /// Profile, calendar and space administration.
    Account(crate::account::Msg),
    Present(crate::present::Msg),
    /// The invite link typed on the sign-in or spaces screen.
    InviteLink(String),
    GuestName(String),
    JoinInvite,
    InviteResolved(Result<SpaceRef, String>),
    /// Build mode and interactive furniture.
    Build(crate::build::Msg),
    ImageLoaded(ImageKey, Result<Loaded, String>),
    // Sign-in
    Email(String),
    Password(String),
    Link(String),
    SignInWithPassword,
    SignInWithLink,
    ImportSession,
    OpenBrowserSignIn,
    SignedIn(Result<(), String>),
    SpacesLoaded(Result<(Vec<SpaceRef>, Option<String>), String>),
    PickSpace(SpaceRef),
    SwitchSpace,
    SignOut,
    SignedOut,
    // Shell
    SelectTheme(String),
    QuitBetterKumo,
    KeepBetterKumo,
    /// Every few seconds: has the Better Kumo tray app started or quit?
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    BetterKumoCheck,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    BetterKumoSeen(bool),
    BetterKumoGone,
    ToggleStartAtLogin,
    ToggleMic,
    VideoTick,
    /// Mutes (true) or unmutes the Broadcasts.
    BroadcastMute(bool),
    /// "Try again" on a Broadcast that could not be played (its viewer key).
    BroadcastRetry(String),
    BroadcastDrag(crate::ui::broadcast::DragMsg),
    ToggleGallery,
    MicDevice(String),
    SpeakerDevice(String),
    ToggleCamera,
    ToggleScreenShare,
    /// Shares this screen or window (`None`: the system's picker).
    ShareScreen(Option<crate::calls::ShareSource>),
    CloseSharePicker,
    /// Your sound off or on (`deafenSelf`).
    ToggleSound,
    /// Mutes someone's microphone (census key; members and up).
    MuteParticipant(String),
    /// Opens one of the Relay's pages (Settings, pairing) in the browser.
    OpenRelayPage(&'static str),
    Look(crate::look::Edit),
    NewTheme,
    EditTheme(String),
    DeleteTheme(String),
    DraftName(String),
    DraftDark(bool),
    DraftColor(usize, String),
    SaveTheme,
    CancelTheme,
    SystemTheme(iced::theme::Mode),
    ToggleChat,
    CloseConversation,
    OpenSettings,
    CloseSettings,
    ToggleMapMenu(MapMenu),
    Key(keyboard::Event),
    Resized(window::Id, f32),
    Unfocused(window::Id),
    Focused(window::Id),
    /// Opens or closes the call's pop-out window.
    TogglePip,
    /// Brings the main window to the front (from the pop-out).
    ShowWindow,
    Frame(Instant),
    Tick,
    DismissToast(u64),
    Card(crate::cards::Msg),
    OpenUrl(String),
    ToggleSetting(SettingKey),
    // Office
    Map(MapEvent),
    ZoomBy(f32),
    CenterOnMe,
    ChangeFloor(String),
    SelectPerson(Option<String>),
    PeopleQuery(String),
    GoTo(String),
    Follow(String),
    Nudge(String),
    OpenDirect(String),
    ToggleStatus(Anchor),
    TogglePeople,
    ToggleSection(Section),
    SetStatus(Availability),
    StatusNote(String),
    /// Enter in the status menu's message: saves it with the current status.
    StatusMenuSave,
    /// A status set from a shortcut (`note`: then the message input opens) or the tray and
    /// phones: the status message is kept.
    QuickStatus {
        availability: Availability,
        note: bool,
    },
    StatusNoteInput(String),
    StatusNoteSave,
    StatusNoteClose,
    Emote(String),
    EmoteQuery(String),
    EmoteGroup(usize),
    /// A click outside the open popover.
    CloseMenus,
    Side(SideTab),
    SessionDraft(String),
    SessionPublic(bool),
    SessionSend,
    // Floor extras
    ToggleDoor(String, String),
    ToggleMyDoor,
    ToggleHand,
    RequestFollow(String),
    StopFollowing(String),
    RemoveFollower(String),
    Prompt(u64, PromptChoice),
    PasswordDraft(String),
    SubmitPassword,
    CancelPassword,
    GoHome,
    FindPeople,
    ToggleMiniMap,
    MiniMapJump(Point),
    ToggleShortcuts,
    // Chat
    ChatQuery(String),
    OpenChannel(String),
    DirectOpened(Result<String, String>),
    Compose(text_editor::Action),
    /// Picks the n-th `@mention` suggestion.
    MentionPick(usize),
    /// Moves the highlighted suggestion up (-1) or down (+1).
    MentionMove(i32),
    MentionDismiss,
    ToggleEmoji,
    /// The Broadcast window's − (false) or + (true).
    BroadcastZoom(bool),
    /// The next frame of the GIFs on screen.
    GifTick,
    ToggleGifs,
    GifQuery(String),
    /// A page of the GIF picker: the search it answers (stale ones are dropped), and where it
    /// starts.
    GifsFound(u64, u32, Result<kumo_core::chat::gifs::GifPage, String>),
    /// The picker's list scrolled to `y`; `near_end` asks for the next page.
    GifsScrolled {
        y: f32,
        near_end: bool,
    },
    /// The conversation (or the thread) scrolled to or away from its newest messages.
    ChatScrolled {
        thread: bool,
        older: bool,
    },
    SendGif(usize),
    EmojiQuery(String),
    EmojiGroup(usize),
    InsertEmoji(String),
    /// Cmd/Ctrl+V in the composer: files and pictures are attached, text is pasted.
    Paste,
    Pasted(composer::Clip),
    PasteText(Option<String>),
    FileHovered,
    FilesHoveredLeft,
    FileDropped(PathBuf),
    FileLoaded(Result<Attachment, String>),
    RemoveFile(usize),
    PreviewSound(Sound),
    /// Settings → Sounds: what a sound plays.
    ChooseSound(Sound, crate::ui::settings::SoundSource),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    SoundFilePicked(Sound, Result<Option<PathBuf>, String>),
    SoundVolume(u8),
    SoundVolumeSet(u8),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    SoundsFetched,
    Send,
    ChatDone(Result<(), String>),
    LoadOlder,
    OlderLoaded(Result<(), String>),
    /// Expands the thread under its message, or collapses it.
    OpenThread(i64),
    /// Opens the thread in the side panel.
    OpenThreadPanel(i64),
    CloseThread,
    /// Dragging a panel's edge: pressed, moved (window coordinates), released.
    ResizeStart(Pane),
    ResizeMove(iced::Point),
    ResizeEnd,
    /// The reaction picker for a message: opened (or closed), searched, a tab chosen.
    ToggleReactionPicker(i64),
    ReactionQuery(String),
    ReactionGroup(usize),
    ThreadDraft(String),
    SendThread,
    React(i64, String),
    Hover(Option<i64>),
    Edit(i64),
    CancelEdit,
    Delete(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKey {
    Messages,
    Mentions,
    Nudges,
    FloorEntries,
    Names,
    RoomNames,
    Calls,
    CloseToTray,
    DoubleClickWalk,
    Shortcuts,
    MiniMap,
    PlaceCard,
    Sounds,
    SoundDirect,
    SoundMentions,
    SoundFloorChat,
    SoundNudges,
    SoundKnocks,
    SoundEnter,
    SoundDoors,
    SoundRange,
    SoundRecording,
    Broadcasts,
}

/// The call's speakers and the people in it with their microphone off, by census key.
fn call_marks(call: &kumo_core::call::CallView) -> (Vec<String>, Vec<String>) {
    if call.phase != kumo_core::call::CallPhase::Joined {
        return Default::default();
    }
    let keys = |keep: fn(&kumo_core::call::CallTile) -> bool| {
        call.tiles
            .iter()
            .filter(|t| keep(t))
            .map(|t| t.key.clone())
            .collect()
    };
    (keys(|t| t.speaking), call.muted.clone())
}

fn office_image_keys(m: &Main) -> Vec<ImageKey> {
    let mut keys = ui::map::wanted_images(&m.office.map);
    keys.extend(m.build.wanted_images());
    keys.extend(
        m.office
            .people
            .values()
            .map(|p| ui::map::avatar_key(&p.avatar_url)),
    );
    keys
}

impl App {
    pub fn boot() -> (Self, Task<Message>) {
        let data_dir = crate::paths::data_dir();
        let backend = Backend::new(data_dir.clone()).expect("start the network runtime");
        let settings = Settings::load(&data_dir);
        let images = Images::new(backend.http.clone(), crate::paths::image_cache_dir());
        let mut app = Self {
            backend,
            settings,
            images,
            screen: Screen::Loading,
            toasts: Vec::new(),
            next_toast: 0,
            cards: crate::cards::Cards::default(),
            focused: true,
            system_dark: true,
            theme_editor: None,
            better_kumo_conflict: false,
            relay_yielded: false,
            start_at_login: crate::bundled::start_at_login(),
            call: Default::default(),
            audio_devices: Default::default(),
            speaking: Vec::new(),
            mic_off: Vec::new(),
            network_sent: None,
            window: None,
            pip: None,
            window_width: None,
            tray: None,
            idle_away: false,
            update: Default::default(),
            update_way: crate::updater::Install::current().way(),
        };
        app.apply_theme();
        crate::look::set(&app.settings.avatar);
        let task = app.after_sign_in();
        let (_, open) = window::open(crate::window());
        let first_check = Task::perform(crate::os::sleep(crate::updater::FIRST_CHECK), |_| {
            Message::UpdateCheck(false)
        });
        let sounds = app.fetch_sounds();
        (
            app,
            Task::batch([
                open.map(Message::WindowOpened),
                task,
                iced::system::theme().map(Message::SystemTheme),
                first_check,
                sounds,
            ]),
        )
    }

    fn apply_theme(&self) {
        let tokens = match self.theme_editor.as_ref().and_then(ThemeDraft::base) {
            Some(base) => crate::theme::Tokens::derive(base),
            None => crate::themes::resolve(
                &self.settings.theme,
                &self.settings.custom_themes,
                self.system_dark,
            ),
        };
        crate::theme::set_tokens(tokens);
        if let Screen::Main(m) = &self.screen {
            // Labels on the map are drawn in theme colours.
            m.redraw_map();
        }
    }

    pub fn title(&self, id: window::Id) -> String {
        if Some(id) == self.pip {
            return "Kumo · Call".into();
        }
        match &self.screen {
            Screen::Main(m) => {
                let unread = m.unread_total();
                if unread > 0 {
                    format!("Kumo · {} ({unread})", m.space.display_name)
                } else {
                    format!("Kumo · {}", m.space.display_name)
                }
            }
            _ => "Kumo".into(),
        }
    }

    pub fn view(&self, id: window::Id) -> Element<'_, Message> {
        if Some(id) == self.pip {
            return ui::call_bar::view(self);
        }
        ui::view(self)
    }

    /// Opens or closes the call's pop-out window: small, above other windows, in the top
    /// right corner of the screen.
    fn toggle_pip(&mut self) -> Task<Message> {
        if let Some(id) = self.pip.take() {
            return window::close(id);
        }
        let (id, open) = window::open(window::Settings {
            size: iced::Size::new(300.0, 260.0),
            min_size: Some(iced::Size::new(220.0, 160.0)),
            position: window::Position::SpecificWith(|window, screen| {
                iced::Point::new(screen.width - window.width - 24.0, 48.0)
            }),
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            ..crate::window()
        });
        self.pip = Some(id);
        open.discard()
    }

    /// The pop-out closes once you are out of the call.
    fn close_pip_after_call(&mut self) -> Task<Message> {
        if self.pip.is_some() && self.call.phase != kumo_core::call::CallPhase::Joined {
            return self.toggle_pip();
        }
        Task::none()
    }

    /// Where to go once a session exists (or doesn't).
    fn after_sign_in(&mut self) -> Task<Message> {
        if let Some(dir) = crate::demo::dir() {
            let space = SpaceRef {
                name: "demo".into(),
                uid: "demo".into(),
                display_name: "Demo floor".into(),
                guest: None,
            };
            let mut office = crate::demo::load(&dir);
            if crate::os::env("KUMO_DEMO_SHOW").is_some_and(|s| s.contains("extras")) {
                crate::demo::call_extras(&mut office);
            }
            self.backend.start_demo(office);
            let mut main = Main::new(space, self.settings.zoom);
            main.self_id = crate::demo::SELF_ID.into();
            main.channels = crate::demo::channels();
            if let Some(url) = crate::os::env("KUMO_DEMO_OPEN") {
                main.conversation = anim::toggle(true, anim::PANEL);
                main.messages = crate::demo::messages(&url);
                main.open = Some(url);
            }
            // Opens panels at start, for screenshots of the demo.
            let show = crate::os::env("KUMO_DEMO_SHOW").unwrap_or_default();
            let now = Instant::now();
            if show.contains("settings") {
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("status") {
                main.status_menu.go_mut(true, now);
            }
            if show.contains("quickstatus") {
                main.status_note = Some(crate::status_note::StatusNote {
                    availability: kumo_core::ws::Availability::Away,
                    draft: "Lunch, back at 2".into(),
                });
            }
            if show.contains("recordmenu") {
                main.present.menu = Some(crate::present::DockMenu::Record);
                main.present.local = Some(crate::present::LocalRecording {
                    phase: crate::present::LocalPhase::Recording {
                        since_ms: kumo_core::http::now_ms() as i64 - 95_000,
                    },
                    auto_start: true,
                    transcribing: 1,
                    model_download: None,
                    problem: None,
                });
            }
            if show.contains("joinoffer") {
                main.present.menu = Some(crate::present::DockMenu::JoinToPresent);
            }
            // `thread`: in the side panel; `inline`: under its message.
            for (word, mode) in [
                ("thread", ThreadMode::Panel),
                ("inline", ThreadMode::Inline),
            ] {
                if show.contains(word)
                    && let Some(parent) = main.messages.iter().find(|m| m.reply_count > 0)
                {
                    let mut t = Thread::new(parent.id, mode);
                    t.messages = crate::demo::replies(&parent.channel_url, parent.id);
                    main.thread = Some(t);
                    if mode == ThreadMode::Panel {
                        main.thread_panel.go_mut(true, now);
                    }
                }
            }
            if show.contains("react")
                && let Some(last) = main.messages.last()
            {
                main.hovered_message = Some(last.id);
                main.reaction_picker = Some(ReactionPicker {
                    message_id: last.id,
                    ..Default::default()
                });
            }
            if show.contains("emoji") {
                main.composer.emoji_open = true;
            }
            if show.contains("mention") {
                main.composer.paste("Thanks @");
            }
            if show.contains("attach") {
                main.composer.attach([Attachment {
                    name: "Quarterly report.pdf".into(),
                    mime_type: "application/pdf".into(),
                    data: vec![0; 180_000],
                }]);
            }
            if show.contains("editor") {
                self.theme_editor = Some(ThemeDraft {
                    id: None,
                    name: "Lagoon".into(),
                    dark: true,
                    colors: ["#06141b", "#0b1f29", "#e2f1f5", "#2dd4bf"].map(String::from),
                });
                self.apply_theme();
            }
            if show.contains("minimap") {
                self.settings.show_minimap = true;
            }
            main.shortcuts_open = show.contains("shortcuts");
            if show.contains("reactions") {
                main.map_menu = Some(MapMenu::Reactions);
            }
            if show.contains("whereabouts") {
                self.settings.show_place = true;
            }
            if show.contains("password") {
                main.password = Some(PasswordPrompt {
                    floor: String::new(),
                    draft: String::new(),
                    wrong: show.contains("wrong"),
                });
            }
            // Prompts from the first people on the demo Floor.
            main.office = self.backend.space_snapshot().unwrap_or_default();
            let others: Vec<(String, String)> = main
                .office
                .map
                .avatars
                .values()
                .filter(|a| !a.is_self && !a.name.is_empty())
                .map(|a| (a.id.clone(), a.name.clone()))
                .take(2)
                .collect();
            if show.contains("knock")
                && let Some((id, name)) = others.first()
            {
                let kind = PromptKind::Knock {
                    zone: None,
                    wall: None,
                };
                main.push_prompt(kind, id.clone(), name.clone());
            }
            if show.contains("follow")
                && let Some((id, name)) = others.last()
            {
                main.push_prompt(PromptKind::Follow, id.clone(), name.clone());
            }
            main.account.open(&main.office, None);
            crate::build::demo_show(&mut main, &show);
            if show.contains("people") {
                main.people_panel.go_mut(true, now);
                main.selected_person = others.last().map(|(id, _)| id.clone());
            }
            if show.contains("crop") {
                let img = image::RgbaImage::from_fn(900, 600, |x, y| {
                    image::Rgba([(x / 4) as u8, (y / 3) as u8, 160, 255])
                });
                main.account.crop = Some(crate::account::Crop::new(std::sync::Arc::new(img)));
                main.settings_dialog.go_mut(true, now);
            }
            // Settings scrolled to Avatars, to This computer (tray, idle, updates), or to
            // `KUMO_DEMO_SCROLL=<px>`, for screenshots of its lower sections.
            let scroll = crate::os::env("KUMO_DEMO_SCROLL")
                .and_then(|v| v.parse::<f32>().ok())
                .or(if show.contains("avatars") {
                    Some(2000.0)
                } else if show.contains("desktop") {
                    Some(2960.0)
                } else {
                    None
                });
            if scroll.is_some() {
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("gallery") {
                // A made-up call with the demo's people in earshot.
                use kumo_core::call::{CallPhase, CallTile, CallView};
                let tiles = main
                    .office
                    .map
                    .in_earshot()
                    .into_iter()
                    .chain(main.office.map.me())
                    .enumerate()
                    .map(|(i, a)| CallTile {
                        key: a.id.clone(),
                        participant_id: Some(a.id.clone()),
                        name: a.name.clone(),
                        avatar: a.avatar_url.clone(),
                        presence: kumo_core::desktop::Presence::Offline,
                        is_local: a.is_self,
                        in_call: true,
                        mic_on: i % 2 == 0,
                        has_camera: false,
                        has_screen: false,
                        speaking: i == 0,
                    })
                    .collect();
                self.call = CallView {
                    phase: CallPhase::Joined,
                    tiles,
                    ..CallView::idle()
                };
                self.mark_call_tiles();
                self.settings.join_calls = true;
                main.gallery = true;
            }
            if show.contains("pinned")
                && let Some(t) = self.call.tiles.iter().find(|t| !t.is_local)
            {
                main.present.pinned.push(t.key.clone());
            }
            if show.contains("present") {
                crate::demo::presentation(&mut main, &mut self.call);
            }
            if show.contains("recording") {
                main.present.recording = Some(crate::present::MyRecording {
                    instance_id: "demo".into(),
                    recording_id: Some("demo-rec".into()),
                    since: now - Duration::from_secs(83),
                });
            }
            if show.contains("recordings") {
                main.present.recordings_open = true;
                main.present.recordings = Some(Ok(crate::demo::recordings()));
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("share") {
                main.share_picker = Some(vec![
                    crate::calls::ShareSource {
                        window: false,
                        id: 1,
                        title: "Screen 1".into(),
                    },
                    crate::calls::ShareSource {
                        window: true,
                        id: 2,
                        title: "Notes — Weekly plan".into(),
                    },
                ]);
            }
            self.screen = Screen::Main(Box::new(main));
            let mut calendar = Task::done(Message::Account(crate::account::Msg::CalendarTick));
            if show.contains("cards") {
                // Messages arrive one by one; `cards-hold` keeps the cards for screenshots and
                // `cards-reply` opens Reply on the newest.
                let events = crate::demo::incoming();
                let n = events.len() as u64;
                let mut tasks = vec![calendar];
                for (i, event) in events.into_iter().enumerate() {
                    let at = Duration::from_millis(2000 + 700 * i as u64);
                    tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                        Message::Backend(event)
                    }));
                }
                let at = Duration::from_millis(2000 + 700 * n);
                if show.contains("cards-hold") || show.contains("cards-reply") {
                    for id in 1..=n {
                        tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                            Message::Card(crate::cards::Msg::Hover(id, true))
                        }));
                    }
                }
                if show.contains("cards-reply") {
                    tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                        Message::Card(crate::cards::Msg::Reply(n))
                    }));
                }
                calendar = Task::batch(tasks);
            }
            if let Some(y) = scroll {
                return Task::batch([
                    calendar,
                    iced::widget::operation::scroll_to(
                        ui::settings::SETTINGS_SCROLL,
                        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                    ),
                ]);
            }
            if show.contains("pip") {
                return Task::batch([calendar, self.toggle_pip()]);
            }
            return calendar;
        }
        if self.backend.session().is_some_and(|s| s.is_anonymous()) {
            // A guest's session is for one visit through an invite link.
            self.settings.space = None;
            self.settings.save(&self.backend.data_dir);
            return Task::perform(self.backend.sign_out(), |_| Message::SignedOut);
        }
        if self.backend.session().is_none() {
            self.screen = Screen::SignIn(SignIn {
                can_import: Backend::importable_session().is_some(),
                ..SignIn::default()
            });
            return Task::none();
        }
        if let Some(space) = self.settings.space.clone() {
            return self.enter(space);
        }
        self.screen = Screen::Spaces(Spaces {
            loading: true,
            auto: true,
            ..Spaces::default()
        });
        Task::perform(self.backend.spaces(), Message::SpacesLoaded)
    }

    fn enter(&mut self, space: SpaceRef) -> Task<Message> {
        if let Err(e) = self.backend.start(&space) {
            self.screen = Screen::Spaces(Spaces {
                error: Some(e),
                ..Spaces::default()
            });
            return Task::none();
        }
        let guest = space.guest.clone();
        if guest.is_none() {
            self.settings.space = Some(space.clone());
            self.settings.save(&self.backend.data_dir);
        }
        let mut main = Main::new(space, self.settings.zoom);
        if let Some(g) = guest {
            main.last_floor = g.floor_id;
            main.invite_zone = g.zone_id;
        }
        main.self_id = self.backend.session().map(|s| s.uid).unwrap_or_default();
        main.channels = self
            .backend
            .with_chat(|c| c.channels().unwrap_or_default())
            .unwrap_or_default();
        self.screen = Screen::Main(Box::new(main));
        if crate::bundled::better_kumo_running() {
            self.better_kumo_conflict = !self.settings.keep_better_kumo;
            self.relay_yielded = true;
        } else {
            self.relay_yielded = false;
            self.start_bundled();
        }
        self.want_chat_images()
    }

    /// Both apps cannot hold the Relay's port and relay.toml: while Better Kumo runs, it keeps
    /// them and Kumo's Relay waits; once it quits, Kumo's starts again. Better Kumo retries its
    /// Relay by itself, so it takes over within seconds when it starts after Kumo.
    #[cfg(not(target_arch = "wasm32"))]
    fn check_better_kumo(&mut self) -> Task<Message> {
        // A process list read: off the UI thread.
        Task::perform(
            crate::os::blocking(crate::bundled::better_kumo_running),
            |running| Message::BetterKumoSeen(running.unwrap_or(false)),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn better_kumo_seen(&mut self, running: bool) {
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
    fn check_better_kumo(&mut self) -> Task<Message> {
        Task::none()
    }

    /// Better Kumo's Relay in this process, for the space that is open. Not for a guest visit:
    /// the Relay's phones belong to the user's own space.
    fn start_bundled(&self) {
        if let Screen::Main(m) = &self.screen
            && m.space.guest.is_none()
        {
            self.backend.start_relay(&m.space);
        }
    }

    pub(crate) fn toast(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.next_toast += 1;
        let now = Instant::now();
        self.toasts.push(Toast {
            id: self.next_toast,
            title: title.into(),
            body: body.into(),
            at: now,
            anim: anim::toggle(false, anim::QUICK).go(true, now),
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub(crate) fn notify(&mut self, title: String, body: String, toast: bool) {
        if !self.focused {
            crate::notify::show(&title, &body);
        } else if toast {
            self.toast(title, body);
        }
    }

    /// Someone wrote to you: a card at the top right while Kumo is in front, a system
    /// notification (a click opens the conversation) while it is not.
    fn message_card(&mut self, msg: &kumo_core::chat::IncomingMessage) -> Task<Message> {
        use kumo_core::chat::ChannelCategory;
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let row = self
            .backend
            .with_chat(|c| c.store().message(&msg.channel_url, msg.message_id).ok())
            .flatten()
            .flatten();
        let channel = m.channels.iter().find(|c| c.url == msg.channel_url);
        let member = |id: &str| {
            channel
                .and_then(|c| c.members.iter().find(|x| x.user_id == id))
                .filter(|x| !x.nickname.trim().is_empty())
        };
        let name_of = |id: &str| {
            member(id)
                .map(|x| x.nickname.clone())
                .or_else(|| m.office.person(id).map(|p| p.name.clone()))
        };
        let text = row.as_ref().map_or(msg.text.as_str(), |r| r.text.as_str());
        let file = row.as_ref().filter(|r| r.kind == "FILE");
        let preview = crate::cards::preview(text, file, name_of);
        let direct = msg.category == ChannelCategory::Direct;
        if !self.focused && !self.backend.is_demo() {
            let title = if direct {
                msg.sender_name.clone()
            } else {
                format!("{} in {}", msg.sender_name, msg.channel_title)
            };
            crate::notify::show_conversation(&title, &preview, &msg.channel_url);
            return Task::none();
        }
        let avatar_url = [
            row.as_ref().map(|r| r.sender_avatar.clone()),
            member(&msg.sender_id).map(|x| x.profile_url.clone()),
            m.office
                .person(&msg.sender_id)
                .map(|p| p.avatar_url.clone()),
        ]
        .into_iter()
        .flatten()
        .find(|u| !u.is_empty())
        .unwrap_or_default();
        let sender_name = if msg.sender_name.trim().is_empty() {
            name_of(&msg.sender_id).unwrap_or_else(|| "Someone".into())
        } else {
            msg.sender_name.clone()
        };
        let place = (!direct).then(|| match msg.category {
            ChannelCategory::Channel => format!("#{}", msg.channel_title),
            _ => msg.channel_title.clone(),
        });
        self.show_card(crate::cards::Note {
            target: crate::cards::Target::Chat {
                channel_url: msg.channel_url.clone(),
                parent_id: msg.parent_id,
            },
            sender_id: msg.sender_id.clone(),
            sender_name,
            avatar_url,
            place,
            preview,
        })
    }

    fn show_card(&mut self, note: crate::cards::Note) -> Task<Message> {
        self.cards.push(note, Instant::now());
        self.want_chat_images()
    }

    fn on_card(&mut self, msg: crate::cards::Msg) -> Task<Message> {
        use crate::cards::{Msg, Reply, Target};
        let now = Instant::now();
        match msg {
            Msg::Dismiss(id) | Msg::Cancel(id) => self.cards.dismiss(id, now),
            Msg::Hover(id, on) => self.cards.hover(id, on, now),
            Msg::Edit(id, action) => self.cards.edit_reply(id, action),
            Msg::Reply(id) => {
                if self.cards.start_reply(id) {
                    return iced::widget::operation::focus(ui::cards::reply_id(id));
                }
            }
            Msg::Open(id) => {
                let Some(target) = self.cards.get(id).map(|c| c.note.target.clone()) else {
                    return Task::none();
                };
                self.cards.dismiss(id, now);
                match target {
                    Target::Chat {
                        channel_url,
                        parent_id,
                    } => {
                        let open = self.update_main(Message::OpenChannel(channel_url));
                        return match parent_id {
                            Some(p) => {
                                // In the side panel: its parent may be older than the loaded page,
                                // where an inline thread would have no row to sit under.
                                Task::batch([open, self.update_main(Message::OpenThreadPanel(p))])
                            }
                            None => open,
                        };
                    }
                    Target::Floor { chat, .. } => {
                        if let Screen::Main(m) = &mut self.screen {
                            m.side = SideTab::Talk;
                            if !m.people_panel.value() {
                                m.people_panel.go_mut(true, now);
                            }
                            if chat != SessionChat::Private {
                                m.session_public = chat == SessionChat::Public;
                            }
                        }
                    }
                }
            }
            Msg::GoTo(id) => {
                let Some(sender) = self.cards.get(id).map(|c| c.note.sender_id.clone()) else {
                    return Task::none();
                };
                self.cards.dismiss(id, now);
                return self.update_main(Message::GoTo(sender));
            }
            Msg::Send(id) => match self.cards.submit(id, now) {
                Some(Reply {
                    target:
                        Target::Chat {
                            channel_url,
                            parent_id,
                        },
                    text,
                }) => {
                    let Some(engine) = self.backend.chat() else {
                        self.toast("Reply not sent", "Chat is not connected.");
                        return Task::none();
                    };
                    return Task::perform(
                        self.backend.run(async move {
                            engine
                                .send(OutgoingMessage {
                                    channel_url,
                                    text,
                                    files: Vec::new(),
                                    parent_id,
                                })
                                .await
                                .map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    );
                }
                Some(Reply {
                    target:
                        Target::Floor {
                            chat,
                            space,
                            floor,
                            sender,
                        },
                    text,
                }) => {
                    let Screen::Main(m) = &mut self.screen else {
                        return Task::none();
                    };
                    // Floor chat reaches whoever is around you now: only from where the message
                    // came, and for Nearby only while its sender is still in earshot.
                    let same_place = m.space.name == space
                        && m.office.map.current_floor_id().map(str::to_owned) == floor;
                    let sender_near = chat != SessionChat::Nearby
                        || m.office.map.in_earshot().iter().any(|a| a.id == sender);
                    if !same_place || !sender_near {
                        // Kept under anything already typed there, not over it.
                        if m.session_draft.trim().is_empty() {
                            m.session_draft = text;
                        } else {
                            m.session_draft = format!("{}\n{text}", m.session_draft.trim_end());
                        }
                        m.session_public = chat == SessionChat::Public;
                        m.side = SideTab::Talk;
                        self.toast(
                            "Reply not sent",
                            "You are not where the message reached you anymore: your reply is in the Floor chat to check before sending.",
                        );
                        return Task::none();
                    }
                    // The Floor chat's own send, with the reply as its text; the draft and
                    // Public/Nearby choice you had stay.
                    let draft = std::mem::replace(&mut m.session_draft, text);
                    let public =
                        std::mem::replace(&mut m.session_public, chat == SessionChat::Public);
                    let task = self.update_main(Message::SessionSend);
                    if let Screen::Main(m) = &mut self.screen {
                        m.session_draft = draft;
                        m.session_public = public;
                    }
                    return task;
                }
                None => {}
            },
        }
        Task::none()
    }

    /// Plays an alert sound if sounds are on and this kind is wanted.
    pub(crate) fn chime(&self, sound: Sound, wanted: bool) {
        // As the web client: no sounds while your sound is off.
        if self.settings.sounds && wanted && !self.deafened() {
            self.play_sound(sound);
        }
    }

    fn play_sound(&self, sound: Sound) {
        sound::play(
            sound,
            &self.settings.sound_choice(sound),
            f32::from(self.settings.sound_volume) / 100.0,
            &self.sounds_dir(),
        );
    }

    /// Who else you hear in the call, among those available (the official app rings only for
    /// them).
    fn others_in_call(&self) -> HashSet<String> {
        self.call
            .tiles
            .iter()
            .filter(|t| {
                !t.is_local && t.in_call && t.presence == kumo_core::desktop::Presence::Available
            })
            .map(|t| t.key.clone())
            .collect()
    }

    /// Fetches the official app's sounds that are not kept yet (once; then they are on disk).
    #[cfg(not(target_arch = "wasm32"))]
    fn fetch_sounds(&self) -> Task<Message> {
        let fetch = sound::fetch_official(self.backend.http.clone(), self.sounds_dir());
        Task::perform(
            self.backend.run(async move {
                fetch.await;
                Ok(())
            }),
            |_: Result<(), String>| Message::SoundsFetched,
        )
    }

    /// The browser plays them straight from Kumospace.
    #[cfg(target_arch = "wasm32")]
    fn fetch_sounds(&self) -> Task<Message> {
        Task::none()
    }

    /// Shows the Floor once every picture it draws is in (or failed), or after [`FLOOR_WAIT`].
    fn check_floor_ready(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if m.floor_ready || m.office.map.current_floor().is_none() {
            return;
        }
        let loaded = ui::map::wanted_images(&m.office.map)
            .iter()
            .all(|k| k.url.is_empty() || self.images.settled(k));
        if loaded || m.floor_since.elapsed() >= FLOOR_WAIT {
            m.floor_ready = true;
            m.redraw_map();
        }
    }

    fn sounds_dir(&self) -> PathBuf {
        self.backend.data_dir.join("sounds")
    }

    fn set_sound_choice(&mut self, sound: Sound, choice: sound::SoundChoice) {
        if choice == sound::SoundChoice::default() {
            self.settings.sound_choices.remove(sound.id());
        } else {
            self.settings
                .sound_choices
                .insert(sound.id().to_string(), choice);
        }
        self.settings.save(&self.backend.data_dir);
        self.play_sound(sound);
    }

    fn deafened(&self) -> bool {
        matches!(&self.screen, Screen::Main(m) if m.office.map.me().is_some_and(|a| a.deafened))
    }

    /// After the office or the call changed: whom to hear, and the connection to report.
    fn sync_call(&mut self) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        let presenters = m.broadcast.voiced_presenters();
        self.backend
            .calls
            .set_audio_rules(&self.call, self.deafened(), &presenters);
        // Broadcasts play at `soundEnabled ? volume : 0`, as in the web client.
        self.backend
            .calls
            .set_broadcast_muted(m.broadcast.audio_muted(self.deafened()));
        if !m.office.connected {
            // A new connection starts without it, as the web client resends it once ready.
            self.network_sent = None;
        }
        if let Some(q) = self.call.network
            && self.network_sent != Some(q)
            && m.office.connected
        {
            self.network_sent = Some(q);
            self.backend
                .send(ClientOp::SetNetworkThreshold(q.wire().to_string()));
        }
    }

    pub(crate) fn load_images(&mut self, keys: Vec<ImageKey>) -> Task<Message> {
        let missing = self.images.missing(keys);
        Task::batch(missing.into_iter().map(|key| {
            let loader = self.images.loader();
            let k = key.clone();
            Task::perform(loader.load(key), move |r| {
                Message::ImageLoaded(k.clone(), r)
            })
        }))
    }

    fn want_office_images(&mut self) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let keys = office_image_keys(m);
        self.load_images(keys)
    }

    fn want_chat_images(&mut self) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        // The office's too: the Floor is drawn from a cache that does not mark its sprites as
        // used, so a chat-only request could evict sprites that are on screen.
        let mut keys: Vec<ImageKey> = office_image_keys(m);
        for card in &self.cards.list {
            keys.push(ui::map::avatar_key(&card.note.avatar_url));
        }
        for c in &m.channels {
            for member in c.members.iter().filter(|x| x.user_id != m.self_id).take(1) {
                keys.push(ui::map::avatar_key(&member.profile_url));
            }
        }
        if !m.composer.gifs.open {
            self.images.drop_shape(ui::chat::GIF_PREVIEW);
        }
        if m.composer.gifs.open {
            keys.extend(m.composer.gifs.found.iter().map(|g| ImageKey {
                url: g.preview_url.clone(),
                shape: ui::chat::GIF_PREVIEW,
            }));
        }
        let rows = m
            .messages
            .iter()
            .chain(m.thread.iter().flat_map(|t| t.messages.iter()));
        for msg in rows {
            keys.push(ui::map::avatar_key(&msg.sender_avatar));
            if let Some(url) = ui::chat::image_url(msg) {
                keys.push(ImageKey {
                    url: self
                        .backend
                        .chat()
                        .map(|c| c.authorized_file_url(&url))
                        .unwrap_or(url),
                    shape: ui::chat::PHOTO,
                });
            }
            if crate::video_preview::SUPPORTED
                && let Some(url) = crate::video_preview::video_url(msg)
            {
                keys.push(ImageKey {
                    url: self
                        .backend
                        .chat()
                        .map(|c| c.authorized_file_url(&url))
                        .unwrap_or(url),
                    shape: crate::video_preview::FRAME,
                });
            }
            for url in kumo_core::chat::markdown::parse(&msg.text).images {
                keys.push(ImageKey {
                    url,
                    shape: ui::chat::PHOTO,
                });
            }
        }
        self.load_images(keys)
    }

    fn reload_messages(&mut self) {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let Some(url) = m.open.clone() else { return };
        let limit = m.message_limit;
        m.messages = match backend.with_chat(|c| c.messages(&url, limit).unwrap_or_default()) {
            Some(rows) => rows,
            None if crate::demo::dir().is_some() => crate::demo::messages(&url),
            None => Vec::new(),
        };
        if let Some(t) = &mut m.thread {
            t.messages = backend
                .with_chat(|c| c.thread(&url, t.parent_id).unwrap_or_default())
                .unwrap_or_default();
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        self.sync_tray();
        task
    }

    /// The tray follows the unread count and your status.
    fn sync_tray(&mut self) {
        let Some(tray) = &mut self.tray else { return };
        let state = match &self.screen {
            Screen::Main(m) => crate::tray::TrayState {
                unread: m.unread_total(),
                availability: m.office.me().and_then(|p| {
                    Availability::ALL
                        .into_iter()
                        .find(|a| a.as_str() == p.availability)
                }),
            },
            _ => Default::default(),
        };
        tray.set(&state);
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if let Message::SetStatus(_)
        | Message::QuickStatus { .. }
        | Message::StatusNoteSave
        | Message::StatusMenuSave = message
        {
            // The user's own choice; idle detection no longer owns the status.
            self.idle_away = false;
        }
        match message {
            Message::Backend(event) => {
                let task = self.on_backend(event);
                self.sync_broadcasts();
                self.sync_call();
                return Task::batch([task, self.close_pip_after_call()]);
            }
            Message::Desktop(event) => return self.on_desktop(event),
            Message::WindowOpened(id) => {
                self.window = Some(id);
                if self.tray.is_none() {
                    self.tray = crate::tray::Tray::new();
                }
                #[cfg(target_os = "macos")]
                crate::macos::after_launch();
                let size = window::size(id).map(move |s| Message::Resized(id, s.width));
                #[cfg(not(target_arch = "wasm32"))]
                return Task::batch([size, crate::demo::screenshot(id)]);
                #[cfg(target_arch = "wasm32")]
                return size;
            }
            Message::IdleCheck => {
                return Task::perform(crate::idle::idle_seconds(), Message::IdleRead);
            }
            Message::IdleRead(seconds) => return self.on_idle(seconds),
            Message::UpdateCheck(clicked) => {
                use crate::updater::UpdateState as U;
                let busy = matches!(
                    self.update,
                    U::Checking | U::Downloading { .. } | U::Restarting(_)
                );
                if busy || self.update_way == crate::updater::Way::Never {
                    return Task::none();
                }
                self.update = U::Checking;
                let fut = self
                    .backend
                    .run(crate::updater::latest_version(self.backend.http.clone()));
                return Task::perform(fut, move |r| Message::UpdateChecked(clicked, r));
            }
            Message::UpdateChecked(clicked, result) => {
                use crate::updater::{UpdateState as U, VERSION, is_newer};
                let before = std::mem::take(&mut self.update);
                self.update = match result {
                    Ok(latest) if is_newer(&latest, VERSION) => {
                        if before != U::Available(latest.clone()) && !clicked {
                            self.toast(
                                format!("Kumo {latest} is available"),
                                "Settings → This computer → Updates.",
                            );
                        }
                        U::Available(latest)
                    }
                    Ok(_) => U::UpToDate,
                    Err(e) if clicked => U::Failed(e),
                    // A failed background check keeps what was known.
                    Err(_) => before,
                };
            }
            Message::UpdateInstall => {
                use crate::updater::UpdateState as U;
                let U::Available(version) = &self.update else {
                    return Task::none();
                };
                let version = version.clone();
                self.update = U::Downloading {
                    version: version.clone(),
                    percent: 0,
                };
                let (tx, rx) = iced::futures::channel::mpsc::unbounded();
                let fut = self.backend.run(crate::updater::install(
                    self.backend.http.clone(),
                    version,
                    move |p| {
                        let _ = tx.unbounded_send(p);
                    },
                ));
                return Task::batch([
                    Task::run(rx, Message::UpdateProgress),
                    Task::perform(fut, Message::UpdateInstalled),
                ]);
            }
            Message::UpdateProgress(p) => {
                if let crate::updater::UpdateState::Downloading { percent, .. } = &mut self.update {
                    *percent = p;
                }
            }
            Message::UpdateInstalled(result) => {
                use crate::updater::UpdateState as U;
                let version = match &self.update {
                    U::Downloading { version, .. } => version.clone(),
                    _ => String::new(),
                };
                match result {
                    Ok(()) => {
                        eprintln!("kumo: update {version} installed, restarting");
                        self.update = U::Restarting(version);
                        // macOS starts the new app here; on Windows Setup starts it.
                        crate::updater::relaunch();
                        return iced::exit();
                    }
                    Err(e) => {
                        eprintln!("kumo: update {version} failed: {e}");
                        self.update = U::Failed(e);
                    }
                }
            }
            Message::CopyText(text) => {
                self.toast("Copied", text.clone());
                return iced::clipboard::write(text);
            }
            Message::IdleMinutes(minutes) => {
                self.settings.away_when_idle_minutes = minutes;
                self.settings.save(&self.backend.data_dir);
            }
            Message::CloseRequested(id) if Some(id) == self.pip => return self.toggle_pip(),
            Message::CloseRequested(id) => {
                if self.settings.close_to_tray && crate::tray::available() {
                    return window::set_mode(id, window::Mode::Hidden);
                }
                return iced::exit();
            }
            Message::Account(msg) => return self.update_account(msg),
            Message::Present(msg) => return self.update_present(msg),
            Message::InviteLink(s) => match &mut self.screen {
                Screen::SignIn(f) => f.invite = s,
                Screen::Spaces(f) => f.invite = s,
                _ => {}
            },
            Message::GuestName(s) => self.sign_in(|f| f.guest_name = s),
            Message::JoinInvite => {
                let (link, name) = match &mut self.screen {
                    Screen::SignIn(f) => {
                        f.busy = true;
                        f.error = None;
                        (f.invite.clone(), f.guest_name.clone())
                    }
                    Screen::Spaces(f) => {
                        f.loading = true;
                        f.error = None;
                        (f.invite.clone(), String::new())
                    }
                    _ => return Task::none(),
                };
                return Task::perform(
                    self.backend.resolve_invite(link, name),
                    Message::InviteResolved,
                );
            }
            Message::InviteResolved(Ok(space)) => return self.enter(space),
            Message::InviteResolved(Err(e)) => match &mut self.screen {
                Screen::SignIn(f) => {
                    f.busy = false;
                    f.error = Some(e);
                }
                Screen::Spaces(f) => {
                    f.loading = false;
                    f.error = Some(e);
                }
                _ => {}
            },
            Message::Build(msg) => {
                let task = self.update_build(msg);
                return Task::batch([task, self.want_office_images()]);
            }
            Message::ImageLoaded(key, result) => {
                let sprite = matches!(key.shape, Shape::Fit { .. });
                self.images.finish(key, result);
                self.check_floor_ready();
                if let Screen::Main(m) = &self.screen
                    && sprite
                {
                    m.redraw_map();
                }
            }
            Message::Email(s) => self.sign_in(|f| f.email = s),
            Message::Password(s) => self.sign_in(|f| f.password = s),
            Message::Link(s) => self.sign_in(|f| f.link = s),
            Message::SignInWithPassword => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    let fut = self
                        .backend
                        .sign_in_with_password(f.email.clone(), f.password.clone());
                    return Task::perform(fut, Message::SignedIn);
                }
            }
            Message::SignInWithLink => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    let fut = self.backend.sign_in_with_link(f.link.clone());
                    return Task::perform(fut, Message::SignedIn);
                }
            }
            Message::ImportSession => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    return Task::perform(self.backend.import_session(), Message::SignedIn);
                }
            }
            Message::OpenBrowserSignIn => {
                crate::os::open_url(backend::BROWSER_LOGIN_URL);
            }
            Message::SignedIn(Ok(())) => return self.after_sign_in(),
            Message::SignedIn(Err(e)) => self.sign_in(|f| {
                f.busy = false;
                f.error = Some(e);
            }),
            Message::SpacesLoaded(result) => {
                let auto = matches!(&self.screen, Screen::Spaces(s) if s.auto);
                match result {
                    Ok((list, default)) => {
                        let saved = self.settings.space.clone();
                        let pick = saved
                            .and_then(|s| list.iter().find(|l| l.name == s.name).cloned())
                            .or_else(|| (list.len() == 1).then(|| list[0].clone()))
                            .or_else(|| {
                                default.and_then(|d| list.iter().find(|l| l.name == d).cloned())
                            });
                        if auto && let Some(space) = pick {
                            return self.enter(space);
                        }
                        self.screen = Screen::Spaces(Spaces {
                            list,
                            ..Spaces::default()
                        });
                    }
                    Err(e) => {
                        self.screen = Screen::Spaces(Spaces {
                            error: Some(e),
                            ..Spaces::default()
                        })
                    }
                }
            }
            Message::PickSpace(space) => return self.enter(space),
            Message::SwitchSpace => {
                self.backend.stop();
                self.screen = Screen::Spaces(Spaces {
                    loading: true,
                    ..Spaces::default()
                });
                return Task::perform(self.backend.spaces(), Message::SpacesLoaded);
            }
            Message::SignOut => {
                self.settings.space = None;
                self.settings.save(&self.backend.data_dir);
                return Task::perform(self.backend.sign_out(), |_| Message::SignedOut);
            }
            Message::SignedOut => {
                self.cards.clear();
                self.screen = Screen::SignIn(SignIn {
                    can_import: Backend::importable_session().is_some(),
                    ..SignIn::default()
                });
            }
            Message::Look(change) => {
                let before = crate::look::get().corner_pct();
                self.settings.avatar.apply(change);
                crate::look::set(&self.settings.avatar);
                self.settings.save(&self.backend.data_dir);
                let corner = crate::look::get().corner_pct();
                if let Screen::Main(m) = &self.screen {
                    m.redraw_map();
                }
                if corner != before {
                    // Avatar textures are pre-masked: drop the old corner, load the new one
                    // (from the disk cache).
                    self.images.keep_avatars(corner);
                    return Task::batch([self.want_office_images(), self.want_chat_images()]);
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
            Message::BetterKumoCheck => return self.check_better_kumo(),
            #[cfg(not(target_arch = "wasm32"))]
            Message::BetterKumoSeen(running) => self.better_kumo_seen(running),
            #[cfg(target_arch = "wasm32")]
            Message::BetterKumoSeen(_) => {}
            Message::ToggleMic | Message::ToggleCamera if !crate::calls::AVAILABLE => {
                self.toast("Calls", crate::calls::UNAVAILABLE);
            }
            Message::ToggleMic => self.backend.calls.set_mic(!self.call.mic_on),
            Message::VideoTick => {
                self.update_videos();
                self.update_presentation_frame();
                self.update_broadcast_frame();
            }
            Message::BroadcastMute(muted) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.muted = muted;
                }
                self.sync_call();
            }
            Message::BroadcastRetry(key) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.retry(&key);
                }
                self.backend.calls.forget_broadcast(&key);
                self.sync_broadcasts();
            }
            Message::BroadcastDrag(d) => {
                use crate::ui::broadcast::DragMsg;
                if let Screen::Main(m) = &mut self.screen {
                    match d {
                        DragMsg::Start => m.broadcast.drag_start(),
                        DragMsg::Resize => m.broadcast.resize_start(),
                        DragMsg::Move(p) => m.broadcast.drag_to((p.x, p.y)),
                        DragMsg::End => m.broadcast.drag_end(),
                    }
                }
            }
            Message::BroadcastZoom(grow) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.zoom(grow);
                }
            }
            // Redraws (each GIF picks its frame from the clock), and loads the frames of a
            // stopped GIF drawn moving again.
            Message::GifTick => {
                if self.images.take_reload() {
                    return self.want_chat_images();
                }
            }
            Message::ToggleGallery => {
                if let Screen::Main(m) = &mut self.screen {
                    m.gallery = !m.gallery;
                }
            }
            Message::MicDevice(name) => {
                self.backend
                    .calls
                    .use_devices(&self.backend, Some(&name), None);
                self.settings.mic_device = Some(name);
                self.settings.save(&self.backend.data_dir);
            }
            Message::SpeakerDevice(name) => {
                self.backend
                    .calls
                    .use_devices(&self.backend, None, Some(&name));
                self.settings.speaker_device = Some(name);
                self.settings.save(&self.backend.data_dir);
            }
            Message::ToggleCamera => {
                let on = !self.backend.calls.camera_on();
                self.backend.calls.set_camera(&self.backend, on);
            }
            Message::ToggleScreenShare => {
                if self.backend.calls.sharing_screen() {
                    self.backend.calls.set_screen_share(false);
                    self.announce_presenting(false);
                } else if let Screen::Main(m) = &mut self.screen {
                    m.share_picker = match m.share_picker {
                        Some(_) => None,
                        None => Some(self.backend.calls.share_sources(&self.backend)),
                    };
                }
            }
            Message::ShareScreen(source) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.share_picker = None;
                }
                self.backend.calls.share(&self.backend, source);
                self.announce_presenting(true);
            }
            Message::CloseSharePicker => {
                if let Screen::Main(m) = &mut self.screen {
                    m.share_picker = None;
                }
            }
            Message::ToggleSound => {
                if let Screen::Main(m) = &self.screen
                    && let Some(me) = m.office.map.me()
                {
                    // The web client sends the sound's current state: on means "deafen me".
                    self.backend.send(ClientOp::DeafenSelf {
                        is_deafened: !me.deafened,
                    });
                }
            }
            Message::MuteParticipant(key) => {
                self.backend
                    .send(ClientOp::MuteParticipant { muted_id: key });
            }
            Message::ToggleStartAtLogin => {
                let on = !self.start_at_login;
                match crate::bundled::set_start_at_login(on) {
                    Ok(()) => self.start_at_login = on,
                    Err(e) => self.toast("Start at login", e),
                }
            }
            Message::OpenRelayPage(fragment) => match self.backend.bundled.settings_url() {
                Some(url) => {
                    crate::os::open_url(format!("{url}{fragment}"));
                }
                None => self.toast(
                    "Phones and agents are not running",
                    "Close Better Kumo, or see Settings for the reason.",
                ),
            },
            Message::SelectTheme(id) => {
                self.settings.theme = id;
                self.settings.save(&self.backend.data_dir);
                self.apply_theme();
            }
            Message::NewTheme => {
                let n = self.settings.custom_themes.len() + 1;
                self.theme_editor = Some(ThemeDraft::from_tokens(
                    None,
                    format!("My theme {n}"),
                    &crate::theme::t(),
                ));
                self.apply_theme();
            }
            Message::EditTheme(id) => {
                if let Some(c) = self.settings.custom_themes.iter().find(|c| c.id == id) {
                    self.theme_editor = Some(ThemeDraft {
                        id: Some(c.id.clone()),
                        name: c.name.clone(),
                        dark: c.dark,
                        colors: [
                            c.background.clone(),
                            c.surface.clone(),
                            c.text.clone(),
                            c.accent.clone(),
                        ],
                    });
                    self.apply_theme();
                }
            }
            Message::DeleteTheme(id) => {
                self.settings.custom_themes.retain(|c| c.id != id);
                if self.settings.theme == id {
                    self.settings.theme = crate::themes::SYSTEM.into();
                }
                self.settings.save(&self.backend.data_dir);
                self.apply_theme();
            }
            Message::DraftName(name) => {
                if let Some(d) = &mut self.theme_editor {
                    d.name = name;
                }
            }
            Message::DraftDark(dark) => {
                if let Some(d) = &mut self.theme_editor {
                    // Switching light/dark starts from that side's defaults, keeping the accent.
                    let accent = d.colors[3].clone();
                    let base = if dark {
                        crate::theme::DARK
                    } else {
                        crate::theme::LIGHT
                    };
                    *d = ThemeDraft::from_tokens(d.id.clone(), d.name.clone(), &base);
                    d.colors[3] = accent;
                }
                self.apply_theme();
            }
            Message::DraftColor(slot, value) => {
                if let Some(d) = &mut self.theme_editor
                    && slot < 4
                {
                    d.colors[slot] = value;
                }
                self.apply_theme();
            }
            Message::SaveTheme => {
                if let Some(d) = self.theme_editor.take()
                    && let Some(base) = d.base()
                {
                    let id =
                        d.id.unwrap_or_else(|| crate::themes::new_id(&self.settings.custom_themes));
                    let name = if d.name.trim().is_empty() {
                        "My theme".to_string()
                    } else {
                        d.name.trim().to_string()
                    };
                    let theme = crate::themes::CustomTheme::from_base(id.clone(), name, base);
                    match self.settings.custom_themes.iter_mut().find(|c| c.id == id) {
                        Some(existing) => *existing = theme,
                        None => self.settings.custom_themes.push(theme),
                    }
                    self.settings.theme = id;
                    self.settings.save(&self.backend.data_dir);
                }
                self.apply_theme();
            }
            Message::CancelTheme => {
                self.theme_editor = None;
                self.apply_theme();
            }
            Message::SystemTheme(mode) => {
                self.system_dark = !matches!(mode, iced::theme::Mode::Light);
                self.apply_theme();
            }
            Message::Key(event) => return self.on_key(event),
            Message::Resized(id, width) => {
                if Some(id) == self.window {
                    self.window_width = Some(width);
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
            Message::TogglePip => return self.toggle_pip(),
            Message::ShowWindow => return self.show_window(),
            Message::Frame(now) => {
                self.check_floor_ready();
                self.on_frame(now);
            }
            Message::Tick => {
                let now = Instant::now();
                for t in &mut self.toasts {
                    if t.anim.value() && now - t.at >= TOAST_TTL {
                        t.anim.go_mut(false, now);
                    }
                }
                self.cards.tick(now);
                self.cards.sweep(now);
                if let Screen::Main(m) = &mut self.screen
                    && m.walk_target
                        .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(15))
                {
                    m.walk_target = None;
                }
            }
            Message::Card(msg) => return self.on_card(msg),
            Message::DismissToast(id) => {
                let now = Instant::now();
                if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
                    t.anim.go_mut(false, now);
                }
            }
            Message::OpenUrl(url) => {
                crate::web_link::open(&url);
            }
            Message::ToggleSetting(key) => {
                let s = &mut self.settings;
                let flag = match key {
                    SettingKey::Messages => &mut s.notify_messages,
                    SettingKey::Mentions => &mut s.notify_mentions,
                    SettingKey::Nudges => &mut s.notify_nudges,
                    SettingKey::FloorEntries => &mut s.notify_floor_entries,
                    SettingKey::Names => &mut s.show_names,
                    SettingKey::RoomNames => &mut s.show_rooms,
                    SettingKey::Calls => &mut s.join_calls,
                    SettingKey::CloseToTray => &mut s.close_to_tray,
                    SettingKey::DoubleClickWalk => &mut s.double_click_to_walk,
                    SettingKey::Shortcuts => &mut s.keyboard_shortcuts,
                    SettingKey::MiniMap => &mut s.show_minimap,
                    SettingKey::PlaceCard => &mut s.show_place,
                    SettingKey::Sounds => &mut s.sounds,
                    SettingKey::SoundDirect => &mut s.sound_direct,
                    SettingKey::SoundMentions => &mut s.sound_mentions,
                    SettingKey::SoundFloorChat => &mut s.sound_floor_chat,
                    SettingKey::SoundNudges => &mut s.sound_nudges,
                    SettingKey::SoundKnocks => &mut s.sound_knocks,
                    SettingKey::SoundEnter => &mut s.sound_enter,
                    SettingKey::SoundDoors => &mut s.sound_doors,
                    SettingKey::SoundRange => &mut s.sound_range,
                    SettingKey::SoundRecording => &mut s.sound_recording,
                    SettingKey::Broadcasts => &mut s.watch_broadcasts,
                };
                *flag = !*flag;
                s.save(&self.backend.data_dir);
                if key == SettingKey::Broadcasts {
                    self.sync_broadcasts();
                }
                if key == SettingKey::Calls {
                    if self.settings.join_calls {
                        self.join_call_when_ready();
                    } else {
                        self.backend.calls.leave();
                        self.call = Default::default();
                    }
                    self.sync_broadcasts();
                    self.sync_call();
                }
            }
            Message::PreviewSound(s) => self.play_sound(s),
            Message::ChooseSound(sound, source) => {
                use crate::ui::settings::SoundSource;
                let choice = match source {
                    SoundSource::Kumospace => sound::SoundChoice::Kumospace,
                    SoundSource::Kumo => sound::SoundChoice::Kumo,
                    #[cfg(not(target_arch = "wasm32"))]
                    SoundSource::File => {
                        return Task::perform(
                            async {
                                crate::os::blocking(crate::pick::audio)
                                    .await
                                    .and_then(|r| r)
                            },
                            move |r| Message::SoundFilePicked(sound, r),
                        );
                    }
                    #[cfg(target_arch = "wasm32")]
                    SoundSource::File => return Task::none(),
                };
                self.set_sound_choice(sound, choice);
            }
            Message::SoundFilePicked(sound, picked) => match picked {
                Ok(Some(path)) => self.set_sound_choice(sound, sound::SoundChoice::File(path)),
                Ok(None) => {}
                Err(e) => self.toast("Could not choose a sound", e),
            },
            Message::SoundsFetched => {}
            Message::SoundVolume(v) => {
                // Saved once the slider rests, not at every step of a drag.
                self.settings.sound_volume = v.min(100);
                let v = self.settings.sound_volume;
                return Task::perform(crate::os::sleep(Duration::from_millis(400)), move |_| {
                    Message::SoundVolumeSet(v)
                });
            }
            Message::SoundVolumeSet(v) if v == self.settings.sound_volume => {
                self.settings.save(&self.backend.data_dir);
            }
            Message::SoundVolumeSet(_) => {}
            message => return self.update_main(message),
        }
        Task::none()
    }

    fn on_desktop(&mut self, event: crate::desktop::DesktopEvent) -> Task<Message> {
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
        let step = crate::idle::step(
            seconds,
            self.settings.away_when_idle_minutes,
            availability,
            self.idle_away || me.idle,
        );
        let (availability, set_by) = match step {
            Some(Step::GoAway) => (Availability::Away, Some("idle".to_string())),
            Some(Step::ComeBack) => (Availability::Available, None),
            None => return Task::none(),
        };
        self.idle_away = step == Some(Step::GoAway);
        self.backend.send(ClientOp::SetUserStatus(UserStatusChange {
            availability,
            // The status message stays.
            message: me.status_message.clone(),
            set_by,
        }));
        Task::none()
    }

    /// Brings the window back from the tray, the Dock or behind other windows.
    fn show_window(&self) -> Task<Message> {
        let Some(id) = self.window else {
            return Task::none();
        };
        Task::batch([
            window::set_mode(id, window::Mode::Windowed),
            window::minimize(id, false),
            window::gain_focus(id),
        ])
    }

    /// Watches the Broadcasts there are now (see `crate::broadcast`), and no others.
    fn sync_broadcasts(&mut self) {
        let allowed = crate::calls::AVAILABLE && self.settings.watch_broadcasts;
        let wanted = match &mut self.screen {
            Screen::Main(m) => {
                let wanted = m.broadcast.update(&m.office, allowed, Instant::now());
                if let Some(at) = m.broadcast.wake_at() {
                    self.backend.calls.wake_broadcasts_at(&self.backend, at);
                }
                let Some(wanted) = wanted else {
                    return;
                };
                if !m.broadcast.visible() {
                    m.broadcast_frame = None;
                }
                wanted
            }
            _ => Vec::new(),
        };
        self.backend.calls.sync_broadcasts(&self.backend, &wanted);
    }

    /// The Broadcast window's newest picture.
    fn update_broadcast_frame(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let Some(peer) = m.broadcast.shown().and_then(|s| s.video_peer) else {
            return;
        };
        if let Some((w, h, px)) = self
            .backend
            .calls
            // Sharp at the window's size on a Retina screen.
            .broadcast_frame(&peer, (m.broadcast.width * 2.0) as u32)
        {
            m.broadcast_frame = Some((iced::widget::image::Handle::from_rgba(w, h, px), peer));
        }
    }

    /// Who is speaking and whose microphone is off, for the map.
    fn mark_call_tiles(&mut self) {
        let (speaking, mic_off) = call_marks(&self.call);
        self.speaking = speaking;
        self.mic_off = mic_off;
    }

    fn wants_video(&self) -> bool {
        if matches!(&self.screen, Screen::Main(m) if m.broadcast.shown().is_some_and(|s| s.video_peer.is_some()))
        {
            return true;
        }
        let viewing = matches!(&self.screen, Screen::Main(m) if m.present.viewing.is_some());
        self.call.phase == kumo_core::call::CallPhase::Joined
            && (viewing
                || self.backend.calls.camera_on()
                || self.call.tiles.iter().any(|t| t.has_camera))
    }

    fn update_videos(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let me = m.office.map.self_id.clone();
        for (key, side, pixels) in self.backend.calls.video_frames(&self.call, me.as_deref()) {
            m.videos.insert(
                key,
                iced::widget::image::Handle::from_rgba(side, side, pixels),
            );
        }
        let camera_on = self.backend.calls.camera_on();
        let call = &self.call;
        m.videos.retain(|key, _| {
            (camera_on && me.as_deref() == Some(key.as_str()))
                || call.tiles.iter().any(|t| t.has_camera && &t.key == key)
        });
    }

    /// In the Floor's call, as the official app is, once the office has given its credentials
    /// and the user has turned calls on.
    fn join_call_when_ready(&mut self) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        if self.settings.join_calls
            && crate::calls::AVAILABLE
            && m.office.call.is_some()
            && !self.backend.calls.active()
            && !self.backend.calls.handed_off()
        {
            self.backend.calls.start(&self.backend);
            self.backend.calls.use_devices(
                &self.backend,
                self.settings.mic_device.as_deref(),
                self.settings.speaker_device.as_deref(),
            );
        }
    }

    fn attach_errors(&mut self, errors: Vec<String>, left_out: usize) {
        if left_out > 0 {
            self.toast(
                format!(
                    "{left_out} file{} not attached",
                    if left_out == 1 { "" } else { "s" }
                ),
                format!(
                    "A message takes up to {} files.",
                    kumo_core::chat::MAX_ATTACHMENTS
                ),
            );
        }
        for e in errors {
            self.toast("Could not attach the file", e);
        }
    }

    fn sign_in(&mut self, f: impl FnOnce(&mut SignIn)) {
        if let Screen::SignIn(form) = &mut self.screen {
            f(form);
        }
    }

    fn on_backend(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::SpaceChanged => {
                let Some(snapshot) = self.backend.space_snapshot() else {
                    return Task::none();
                };
                let Screen::Main(m) = &mut self.screen else {
                    return Task::none();
                };
                let floor_changed =
                    m.office.map.current_floor_id() != snapshot.map.current_floor_id();
                let layout_changed = floor_changed
                    || !std::sync::Arc::ptr_eq(&m.office.map.zones, &snapshot.map.zones)
                    || !std::sync::Arc::ptr_eq(&m.office.map.furniture, &snapshot.map.furniture)
                    || !std::sync::Arc::ptr_eq(&m.office.map.floors, &snapshot.map.floors);
                let was_ready = m.office.connected && m.office.me().is_some();
                if walk_log()
                    && let (Some(before), Some(me)) = (m.office.map.me(), snapshot.map.me())
                    && (me.x, me.y) != (before.x, before.y)
                {
                    let since_walk = m.walk_sent.map(|sent| sent.elapsed());
                    eprintln!(
                        "walk: server moved me {:.0} px, {:?} after the last move, {:?} after the click",
                        ((me.x - before.x).powi(2) + (me.y - before.y).powi(2)).sqrt(),
                        m.walk_moved.map(|t| t.elapsed()),
                        since_walk,
                    );
                    m.walk_moved = Some(Instant::now());
                    m.walk_sent = None;
                }
                m.office = snapshot;
                let ready = m.office.connected && m.office.me().is_some();
                if !m.office.connected {
                    m.account.calendar.forget_sent();
                }
                let calendar_now = ready && !was_ready;
                if !m.office.connected {
                    m.entered = false;
                } else if let Some(floor) = m.office.map.current_floor_id() {
                    m.entered = true;
                    m.last_floor = Some(floor.to_string());
                    if let Some(zone_id) = m.invite_zone.take() {
                        self.backend.send(ClientOp::Command(
                            kumo_core::ws::Command::NavigateToZone { zone_id },
                        ));
                    }
                } else if !m.entered && !m.office.map.floors.is_empty() {
                    // Enter the office as the web client does: the last Floor after a
                    // reconnect, else the home spot, else the first Floor.
                    let uid = m.office.self_uid.clone().unwrap_or_default();
                    let start = start_floor().and_then(|name| {
                        m.office
                            .map
                            .floors
                            .iter()
                            .find(|f| f.name.eq_ignore_ascii_case(&name))
                            .map(|f| f.id.clone())
                    });
                    // Only for the first entry: a reconnect keeps the Floor you walked to.
                    let target = match (&m.last_floor, start) {
                        (None, Some(f)) => Some((f, None)),
                        (Some(f), _) if m.office.map.floors.iter().any(|x| &x.id == f) => {
                            Some((f.clone(), None))
                        }
                        _ => m.office.map.entry_point(&uid),
                    };
                    if let Some((floor, spot)) = target {
                        m.entered = true;
                        self.backend.send(ClientOp::Join(JoinData {
                            room_name: Some(floor),
                            destination: spot.and_then(|(x, y)| Position::new(x, y).ok()),
                            ..JoinData::default()
                        }));
                    }
                }
                // New people appear where they are; known ones glide (see `on_frame`).
                let here: HashSet<&str> =
                    m.office.map.avatars_here().map(|a| a.id.as_str()).collect();
                m.positions.retain(|id, _| here.contains(id.as_str()));
                m.glides.retain(|id| here.contains(id));
                for a in m.office.map.avatars_here() {
                    m.positions
                        .entry(a.id.clone())
                        .or_insert(Point::new(a.x as f32, a.y as f32));
                }
                if floor_changed {
                    m.positions.clear();
                    m.glides.clear();
                    m.floor_ready = false;
                    m.floor_since = Instant::now();
                    m.walk_target = None;
                    m.follow_me = true;
                }
                if let Some(pending) = &m.pending_join
                    && m.office.map.current_floor_id() == Some(pending.floor.as_str())
                {
                    // Arrived: now walk (Go to someone on another Floor).
                    if let Some(op) = m.pending_join.take().and_then(|p| p.then) {
                        self.backend.send(op);
                    }
                    if m.password
                        .as_ref()
                        .is_some_and(|p| m.office.map.current_floor_id() == Some(p.floor.as_str()))
                    {
                        m.password = None;
                    }
                }
                if let Some(me) = m.office.map.me()
                    && let Some((target, _)) = m.walk_target
                    && Point::new(me.x as f32, me.y as f32).distance(target) < 60.0
                {
                    m.walk_target = None;
                }
                if m.follow_me
                    && let Some(me) = m.office.map.me()
                    && floor_changed
                {
                    m.camera.center = Point::new(me.x as f32, me.y as f32);
                }
                if layout_changed {
                    m.redraw_map();
                }
                self.join_call_when_ready();
                let images = self.want_office_images();
                if calendar_now {
                    return Task::batch([
                        images,
                        Task::done(Message::Account(crate::account::Msg::CalendarTick)),
                    ]);
                }
                return images;
            }
            Event::CallChanged => {
                let before: HashSet<String> = self.others_in_call();
                self.call = self.backend.calls.view();
                // As the official app: someone entering or leaving your earshot rings while
                // Kumo is in the background.
                if !self.focused && self.call.phase == kumo_core::call::CallPhase::Joined {
                    let now = self.others_in_call();
                    if now.difference(&before).next().is_some() {
                        self.chime(Sound::RangeEnter, self.settings.sound_range);
                    } else if before.difference(&now).next().is_some() {
                        self.chime(Sound::RangeLeave, self.settings.sound_range);
                    }
                }
                self.mark_call_tiles();
                self.update_videos();
            }
            Event::CallProblem(problem) => {
                self.notify("Camera".into(), problem, false);
                self.call = self.backend.calls.view();
            }
            Event::Space(SpaceUpdate::OpenApp { furniture_id }) => {
                return self.app_pushed(furniture_id);
            }
            Event::Space(SpaceUpdate::Cursors(updates)) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.present.pointers.apply(updates, Instant::now());
                }
            }
            Event::Space(SpaceUpdate::Stamp(stamp)) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.present.pointers.stamp(stamp, Instant::now());
                }
            }
            Event::Recording(news) => return self.on_recording(news),
            Event::Broadcast {
                key,
                generation,
                event,
            } => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.on_event(&key, generation, event);
                }
            }
            Event::Space(update) => self.on_space(update),
            Event::Chat(event) => return self.on_chat(event),
        }
        Task::none()
    }

    fn on_space(&mut self, update: SpaceUpdate) {
        match update {
            SpaceUpdate::Sound { data, sender_name } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                match data["notificationType"].as_str() {
                    Some("nudge") => self.chime(Sound::Nudge, self.settings.sound_nudges),
                    Some("doorKnock") => self.chime(Sound::Knock, self.settings.sound_knocks),
                    Some("doorOpen") => self.chime(Sound::DoorOpen, self.settings.sound_doors),
                    Some("doorClose") => self.chime(Sound::DoorClose, self.settings.sound_doors),
                    _ => {}
                }
                match data["notificationType"].as_str() {
                    Some("nudge") if self.settings.notify_nudges => {
                        self.notify(format!("{who} nudged you"), String::new(), true);
                        if self.focused {
                            crate::notify::show(&format!("{who} nudged you"), "");
                        }
                    }
                    Some("doorKnock") => {
                        if let Screen::Main(m) = &mut self.screen {
                            let person = kumo_core::space::session::sender_ids(&data)
                                .next()
                                .unwrap_or_default()
                                .to_string();
                            let text = |k: &str| data[k].as_str().map(String::from);
                            let kind = PromptKind::Knock {
                                zone: text("zoneId"),
                                wall: text("wallSegmentId"),
                            };
                            m.push_prompt(kind, person, who.clone());
                        }
                        if self.settings.notify_nudges {
                            self.notify(format!("{who} knocked on the Door"), String::new(), false);
                        }
                    }
                    _ => {}
                }
            }
            SpaceUpdate::FollowRequest {
                requester_id,
                sender_name,
            } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                if let Screen::Main(m) = &mut self.screen {
                    m.push_prompt(PromptKind::Follow, requester_id, who.clone());
                }
                self.notify(
                    format!("{who} requested you to follow"),
                    String::new(),
                    false,
                );
            }
            SpaceUpdate::SessionMessage {
                chat,
                sender_id,
                sender_name,
                text,
            } => {
                let sender = sender_name.unwrap_or_else(|| "Someone".into());
                self.chime(Sound::Message, self.settings.sound_floor_chat);
                if let Screen::Main(m) = &mut self.screen {
                    m.session.push(SessionLine {
                        chat,
                        sender: sender.clone(),
                        text: text.clone(),
                        at: kumo_core::http::now_ms() as i64,
                        mine: false,
                    });
                    if m.session.len() > 500 {
                        m.session.drain(..100);
                    }
                }
                let title = match chat {
                    SessionChat::Public => format!("{sender} in Public Chat"),
                    SessionChat::Nearby => format!("{sender} nearby"),
                    SessionChat::Private => format!("{sender} (private)"),
                };
                if self.focused || self.backend.is_demo() {
                    let (avatar_url, space, floor) = match &self.screen {
                        Screen::Main(m) => (
                            m.office
                                .person(&sender_id)
                                .map(|p| p.avatar_url.clone())
                                .unwrap_or_default(),
                            m.space.name.clone(),
                            m.office.map.current_floor_id().map(str::to_owned),
                        ),
                        _ => Default::default(),
                    };
                    let place = match chat {
                        SessionChat::Public => "Public Chat",
                        SessionChat::Nearby => "Nearby",
                        SessionChat::Private => "Private",
                    };
                    // Office avatars are loaded already.
                    let note = crate::cards::Note {
                        target: crate::cards::Target::Floor {
                            chat,
                            space,
                            floor,
                            sender: sender_id.clone(),
                        },
                        sender_id,
                        sender_name: sender,
                        avatar_url,
                        place: Some(place.into()),
                        preview: crate::cards::preview(&text, None, |_| None),
                    };
                    self.cards.push(note, Instant::now());
                } else {
                    crate::notify::show(&title, &text);
                }
            }
            SpaceUpdate::FloorEntry { message } => {
                // As in the official app: no chime on a busy Floor.
                let few = matches!(&self.screen, Screen::Main(m) if m.office.map.avatars_here().count() < 30);
                self.chime(Sound::Enter, self.settings.sound_enter && few);
                if self.settings.notify_floor_entries {
                    self.notify(message, String::new(), true);
                }
            }
            SpaceUpdate::Broadcast {
                kind, sender_name, ..
            } => {
                let who = sender_name.unwrap_or_else(|| "Someone".into());
                let what = match kind {
                    kumo_core::space::BroadcastKind::Screen => "is presenting",
                    kumo_core::space::BroadcastKind::Camera => "is broadcasting",
                };
                let body = if !crate::calls::AVAILABLE {
                    "Watch it in the Kumospace app."
                } else if self.settings.watch_broadcasts {
                    "Kumo shows it over the map."
                } else {
                    "Turn on Watch Broadcasts in Settings to see it here."
                };
                self.notify(format!("{who} {what}"), body.into(), true);
            }
            SpaceUpdate::AccessRequest { name, .. } => {
                let admin = matches!(&self.screen, Screen::Main(m) if kumo_core::admin::is_admin(m.office.my_role()));
                if admin {
                    self.chime(Sound::Knock, self.settings.sound_knocks);
                    self.notify(
                        format!("{name} is asking to join"),
                        "Let them in from People.".into(),
                        true,
                    );
                }
            }
            SpaceUpdate::Notice(text) => self.toast(text, ""),
            SpaceUpdate::HostMuted => {
                // The web client turns the microphone off without a word; Kumo says why.
                self.backend.calls.set_mic(false);
                let room = match &self.screen {
                    Screen::Main(m) => m.office.map.me().and_then(|me| {
                        let zone = m.office.map.zones.get(me.zone_id.as_ref()?)?;
                        zone.mute_on_enter.then(|| zone.name.clone())
                    }),
                    _ => None,
                };
                match room {
                    Some(name) => self.toast(
                        "You were muted",
                        format!("{name} mutes people as they enter. Turn your mic on when you want to talk."),
                    ),
                    None => self.toast("You were muted", "A host turned your microphone off."),
                }
            }
            SpaceUpdate::Error { code, message } => {
                let password = matches!(
                    code.as_str(),
                    "ROOM_PASSWORD_REQUIRED" | "ROOM_PASSWORD_INCORRECT"
                );
                if password
                    && let Screen::Main(m) = &mut self.screen
                    && let Some(floor) = m.pending_join.as_ref().map(|p| p.floor.clone())
                {
                    m.password = Some(PasswordPrompt {
                        floor,
                        draft: String::new(),
                        wrong: code == "ROOM_PASSWORD_INCORRECT",
                    });
                    return;
                }
                let body = if message.is_empty() { code } else { message };
                self.toast("Kumospace", body);
            }
            _ => {}
        }
    }

    fn on_chat(&mut self, event: ChatEvent) -> Task<Message> {
        match event {
            ChatEvent::ChannelsChanged => {
                let channels = self.backend.with_chat(|c| c.channels().unwrap_or_default());
                if let (Screen::Main(m), Some(channels)) = (&mut self.screen, channels) {
                    m.channels = channels;
                    if m.self_id.is_empty()
                        && let Some(id) = self.backend.with_chat(|c| c.self_id())
                    {
                        m.self_id = id;
                    }
                }
                return self.want_chat_images();
            }
            ChatEvent::MessagesChanged { channel_url } => {
                let is_open = matches!(&self.screen, Screen::Main(m) if m.open.as_deref() == Some(channel_url.as_str()));
                if is_open {
                    self.reload_messages();
                    return self.want_chat_images();
                }
            }
            ChatEvent::Typing {
                channel_url,
                user_names,
            } => {
                if let Screen::Main(m) = &mut self.screen {
                    m.typing.insert(channel_url, user_names);
                }
            }
            ChatEvent::Connection(state) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.connection = state;
                }
            }
            ChatEvent::Incoming(msg) => {
                let watching = self.focused
                    && matches!(&self.screen, Screen::Main(m) if m.chat_panel.value() && m.conversation.value() && m.open.as_deref() == Some(msg.channel_url.as_str()));
                let direct = matches!(
                    msg.category,
                    kumo_core::chat::ChannelCategory::Direct
                        | kumo_core::chat::ChannelCategory::Group
                );
                let wanted = (direct && self.settings.notify_messages)
                    || (msg.mentions_me && self.settings.notify_mentions);
                if !watching {
                    if msg.mentions_me {
                        self.chime(Sound::Mention, self.settings.sound_mentions);
                    } else {
                        self.chime(Sound::Message, direct && self.settings.sound_direct);
                    }
                }
                if wanted && !watching {
                    return self.message_card(&msg);
                }
            }
            ChatEvent::Error(_) => {}
        }
        Task::none()
    }

    fn on_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let free = matches!(&self.screen, Screen::Main(m) if !m.settings_dialog.value() && m.password.is_none());
        if free
            && self.settings.keyboard_shortcuts
            && let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
            && !modifiers.command()
            && !modifiers.alt()
            && let Some(msg) = shortcut(key)
        {
            return self.update(msg);
        }
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let direction = |key: &Key| match key.as_ref() {
            Key::Named(Named::ArrowUp) | Key::Character("w" | "W" | "ц" | "Ц") => {
                Some(Direction::North)
            }
            Key::Named(Named::ArrowDown) | Key::Character("s" | "S" | "ы" | "і" | "Ы" | "І") => {
                Some(Direction::South)
            }
            Key::Named(Named::ArrowLeft) | Key::Character("a" | "A" | "ф" | "Ф") => {
                Some(Direction::West)
            }
            Key::Named(Named::ArrowRight) | Key::Character("d" | "D" | "в" | "В") => {
                Some(Direction::East)
            }
            _ => None,
        };
        match event {
            keyboard::Event::KeyPressed { key, modifiers, .. } if !m.settings_dialog.value() => {
                if modifiers.command() || modifiers.alt() {
                    return Task::none();
                }
                if key == Key::Named(Named::Escape) {
                    m.selected_person = None;
                    m.shown = None;
                    m.shortcuts_open = false;
                    m.close_menus(Instant::now());
                    return Task::none();
                }
                if let Some(d) = direction(&key)
                    && m.keys_down.insert(d)
                {
                    m.follow_me = true;
                    m.walk_target = None;
                    self.backend.send(ClientOp::Command(Command::walk(d, true)));
                }
            }
            keyboard::Event::KeyReleased { key, .. } => {
                if let Some(d) = direction(&key)
                    && m.keys_down.remove(&d)
                {
                    self.backend
                        .send(ClientOp::Command(Command::walk(d, false)));
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn on_frame(&mut self, now: Instant) {
        self.toasts
            .retain(|t| t.anim.value() || t.anim.is_animating(now));
        self.cards.sweep(now);
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if !m.thread_panel.value()
            && !m.thread_panel.is_animating(now)
            && m.thread
                .as_ref()
                .is_some_and(|t| t.mode == ThreadMode::Panel)
        {
            m.thread = None;
        }
        if !m.conversation.value()
            && !m.conversation.is_animating(now)
            && let Some(url) = m.open.take()
        {
            self.backend.with_chat(|c| c.close(&url));
        }
        let dt = m
            .last_frame
            .map_or(1.0 / 60.0, |t| (now - t).as_secs_f32().min(0.1));
        m.last_frame = Some(now);
        for a in m.office.map.avatars_here() {
            let target = Point::new(a.x as f32, a.y as f32);
            let shown = m.glides.at(&a.id, target, now);
            m.positions.insert(a.id.clone(), shown);
        }
        if let Some(goal) = m.camera_goal {
            // Ease toward the goal; a fresh goal (another click) just retargets.
            let k = 1.0 - (-CAMERA_EASE * dt).exp();
            let zoom = m.camera.zoom + (goal.zoom - m.camera.zoom) * k;
            let center = m.camera.center + (goal.center - m.camera.center) * k;
            let done = (zoom - goal.zoom).abs() < 0.0005 && center.distance(goal.center) < 0.5;
            m.camera = if done { goal } else { Camera { center, zoom } };
            if done {
                m.camera_goal = None;
            }
            m.redraw_map();
        }
        if m.follow_me
            && let Some(me) = m.office.map.me()
            && let Some(p) = m.positions.get(&me.id).copied()
            && p != m.camera.center
        {
            match &mut m.camera_goal {
                Some(goal) => goal.center = p,
                None => m.camera.center = p,
            }
            m.redraw_map();
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let now = Instant::now();
        let mut subs = vec![
            Subscription::run(backend::events).map(Message::Backend),
            Subscription::run(crate::desktop::events).map(Message::Desktop),
            window::close_requests().map(Message::CloseRequested),
            iced::system::theme_changes().map(Message::SystemTheme),
            iced::event::listen_with(|event, _status, id| match event {
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Unfocused(id)),
                iced::Event::Window(window::Event::Focused) => Some(Message::Focused(id)),
                iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size.width))
                }
                iced::Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHovered),
                iced::Event::Window(window::Event::FilesHoveredLeft) => {
                    Some(Message::FilesHoveredLeft)
                }
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Message::FileDropped(path))
                }
                _ => None,
            }),
        ];
        if let Screen::Main(m) = &self.screen {
            subs.push(keyboard::listen().map(Message::Key));
            if m.animating(now) || m.last_frame.is_none() {
                subs.push(window::frames().map(Message::Frame));
            }
            // The calendar: fetched every 5 minutes, the current meeting checked every minute.
            subs.push(
                iced::time::every(Duration::from_secs(kumo_core::calendar::CURRENT_EVENT_SECS))
                    .map(|_| Message::Account(crate::account::Msg::CalendarTick)),
            );
            // Better Kumo starting or quitting moves the phones and agents (see
            // `check_better_kumo`).
            #[cfg(not(target_arch = "wasm32"))]
            if m.space.guest.is_none() {
                subs.push(
                    iced::time::every(Duration::from_secs(5)).map(|_| Message::BetterKumoCheck),
                );
            }
            // GIFs' usual 25 fps, while the window has focus and a moving GIF was drawn lately.
            if self.focused && self.images.animating(now) {
                subs.push(iced::time::every(Duration::from_millis(40)).map(|_| Message::GifTick));
            }
            if self.wants_video() {
                // About 15 pictures a second: enough for faces in avatar circles.
                subs.push(iced::time::every(Duration::from_millis(66)).map(|_| Message::VideoTick));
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
            if m.broadcast.dragging() {
                subs.push(iced::event::listen_with(crate::ui::broadcast::drag_events));
            }
            if m.resizing.is_some() {
                subs.push(iced::event::listen_with(resize_end_events));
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
            // Escape closes the status message input even while it has the keyboard.
            if m.status_note.is_some() {
                subs.push(iced::event::listen_with(|event, _, _| match event {
                    iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key: Key::Named(Named::Escape),
                        ..
                    }) => Some(Message::StatusNoteClose),
                    _ => None,
                }));
            }
            if m.present.ticking() {
                subs.push(
                    iced::time::every(crate::present::TICK)
                        .map(|_| Message::Present(crate::present::Msg::PointerTick)),
                );
            }
            if !self.toasts.is_empty()
                || !self.cards.is_empty()
                || m.walk_target.is_some()
                || m.present.recording.is_some()
            {
                subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
            }
        } else if !self.toasts.is_empty() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
        }
        if self.toasts.iter().any(|t| t.anim.is_animating(now)) || self.cards.animating(now) {
            subs.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(subs)
    }

    fn update_main(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::Map(event) => match event {
                MapEvent::Zoom {
                    factor,
                    anchor,
                    size,
                } => {
                    m.camera.zoom_at(size, anchor, factor);
                    self.settings.zoom = m.camera.zoom;
                    m.redraw_map();
                }
                MapEvent::Pan(delta) => {
                    m.follow_me = false;
                    m.camera.center -= delta * (1.0 / m.camera.zoom);
                    m.redraw_map();
                }
                MapEvent::Walk(p) => {
                    if let Ok(pos) = Position::new(f64::from(p.x).round(), f64::from(p.y).round()) {
                        backend.send(ClientOp::Command(Command::Destination(pos)));
                        if walk_log() {
                            eprintln!("walk: destination sent");
                            m.walk_sent = Some(Instant::now());
                        }
                        m.walk_target = Some((p, Instant::now()));
                        m.follow_me = true;
                    }
                }
                MapEvent::Door { zone, wall } => {
                    return self.update_main(Message::ToggleDoor(zone, wall));
                }
                MapEvent::Furniture(id) => {
                    return self.update(Message::Build(crate::build::Msg::Interact(id)));
                }
                MapEvent::Build(action) => {
                    return self.update(Message::Build(crate::build::Msg::Map(action)));
                }
                MapEvent::Person(id) => {
                    m.selected_person = Some(id);
                    m.side = SideTab::People;
                    if !m.people_panel.value() {
                        m.people_panel.go_mut(true, Instant::now());
                    }
                }
            },
            Message::ZoomBy(factor) => {
                let mut goal = m.camera_goal.unwrap_or(m.camera);
                goal.zoom_at(Size::new(1.0, 1.0), Point::new(0.5, 0.5), factor);
                m.camera_goal = Some(goal);
                self.settings.zoom = goal.zoom;
                self.settings.save(&backend.data_dir);
            }
            Message::CenterOnMe => {
                m.follow_me = true;
                if let Some(me) = m.office.map.me() {
                    let mut goal = m.camera_goal.unwrap_or(m.camera);
                    goal.center = Point::new(me.x as f32, me.y as f32);
                    m.camera_goal = Some(goal);
                }
            }
            Message::TogglePeople => {
                let open = !m.people_panel.value();
                m.people_panel.go_mut(open, Instant::now());
            }
            Message::ToggleSection(section) if !m.collapsed.remove(&section) => {
                m.collapsed.insert(section);
            }
            Message::ChangeFloor(floor_id) => {
                m.map_menu = None;
                m.join_floor(&backend, floor_id, None, None);
            }
            Message::SelectPerson(id) => m.selected_person = id,
            Message::PeopleQuery(q) => m.people_query = q,
            Message::GoTo(id) => {
                let my_floor = m.office.map.current_floor_id().map(str::to_owned);
                if let Some(mut ops) = m.office.join_person_op(&id, my_floor.as_deref()) {
                    m.follow_me = true;
                    let walk = ops.pop();
                    match ops.pop() {
                        // Another Floor: enter it, then walk once there.
                        Some(ClientOp::Join(JoinData {
                            room_name: Some(floor),
                            ..
                        })) => m.join_floor(&backend, floor, None, walk),
                        _ => walk.into_iter().for_each(|op| backend.send(op)),
                    }
                }
            }
            Message::Follow(id) => {
                backend.send(ClientOp::Command(Command::FollowUser { user_id: id }));
                m.follow_me = true;
            }
            Message::RequestFollow(id) => {
                let name = m.office.person(&id).map(|p| p.name.clone());
                backend.send(ClientOp::RequestFollow { user_id: id });
                self.toast(
                    format!("Asked {} to follow you", name.unwrap_or_default()),
                    "",
                );
            }
            Message::StopFollowing(id) => {
                backend.send(ClientOp::Command(Command::StopFollowing { user_id: id }));
            }
            Message::RemoveFollower(id) => {
                backend.send(ClientOp::Command(Command::RemoveFollower { user_id: id }));
            }
            Message::ToggleDoor(zone, wall) => {
                if let Some((op, knock)) = m.door_op(&zone, &wall) {
                    backend.send(op);
                    if knock {
                        self.toast("You knocked on the Door", "");
                    }
                }
            }
            Message::ToggleMyDoor => {
                let door = m
                    .office
                    .map
                    .my_door()
                    .map(|(z, w)| (z.id.clone(), w.id.clone()));
                if let Some((zone, wall)) = door {
                    return self.update_main(Message::ToggleDoor(zone, wall));
                }
            }
            // The hand shows as the server echoes it: a flip in this copy of the office would be
            // replaced by the next snapshot from the backend and flicker back until then.
            Message::ToggleHand => {
                if let Some(me) = m.office.map.me() {
                    backend.send(ClientOp::SetHandRaised {
                        is_hand_raised: !me.hand_raised,
                    });
                }
            }
            Message::Prompt(id, choice) => {
                let Some(i) = m.prompts.iter().position(|p| p.id == id) else {
                    return Task::none();
                };
                let prompt = m.prompts.remove(i);
                match (choice, &prompt.kind) {
                    (PromptChoice::Accept, PromptKind::Follow) => {
                        backend.send(ClientOp::Command(Command::FollowUser {
                            user_id: prompt.person,
                        }));
                        m.follow_me = true;
                    }
                    (PromptChoice::Accept, PromptKind::Knock { zone, wall }) => {
                        if let Some((op, _)) = knocked_door(m, zone.as_deref(), wall.as_deref())
                            .and_then(|(z, w)| m.door_op(&z, &w))
                            .filter(|(op, _)| matches!(op, ClientOp::OpenDoor(_)))
                        {
                            backend.send(op);
                        }
                    }
                    (PromptChoice::Accept, PromptKind::Meeting { target, .. }) => {
                        if let Some(target) = target.clone() {
                            self.go_to_meeting(target);
                        }
                    }
                    (PromptChoice::Message, _) if !prompt.uid.is_empty() => {
                        return self.update_main(Message::OpenDirect(prompt.uid));
                    }
                    _ => {}
                }
            }
            Message::PasswordDraft(s) => {
                if let Some(p) = &mut m.password {
                    p.draft = s;
                }
            }
            Message::SubmitPassword => {
                let Some(p) = m.password.as_mut() else {
                    return Task::none();
                };
                if p.draft.is_empty() || p.floor.is_empty() {
                    return Task::none();
                }
                p.wrong = false;
                let pending = m.pending_join.clone();
                backend.send(ClientOp::Join(JoinData {
                    room_name: Some(p.floor.clone()),
                    destination: pending.as_ref().and_then(|j| j.destination),
                    password: Some(std::mem::take(&mut p.draft)),
                    ..JoinData::default()
                }));
            }
            Message::CancelPassword => {
                m.password = None;
                m.pending_join = None;
            }
            Message::GoHome => {
                let uid = m.office.self_uid.clone().unwrap_or_default();
                let home = m.office.map.spawn_homes.get(&uid).cloned();
                match home {
                    Some(h) => {
                        let spot = Position::new(h.x, h.y).ok();
                        m.follow_me = true;
                        if m.office.map.current_floor_id() == Some(h.floor_id.as_str()) {
                            if let Some(p) = spot {
                                backend.send(ClientOp::Command(Command::Destination(p)));
                            }
                        } else {
                            m.join_floor(&backend, h.floor_id, spot, None);
                        }
                    }
                    None => self.toast("No Home set", "Set one in the Kumospace app."),
                }
            }
            Message::FindPeople => {
                m.side = SideTab::People;
                if !m.people_panel.value() {
                    m.people_panel.go_mut(true, Instant::now());
                }
            }
            Message::ToggleMiniMap => {
                self.settings.show_minimap = !self.settings.show_minimap;
                self.settings.save(&backend.data_dir);
            }
            Message::MiniMapJump(world) => {
                m.follow_me = false;
                let mut goal = m.camera_goal.unwrap_or(m.camera);
                goal.center = world;
                m.camera_goal = Some(goal);
            }
            Message::ToggleShortcuts => m.shortcuts_open = !m.shortcuts_open,
            Message::Nudge(id) => {
                backend.send(ClientOp::Nudge {
                    user_id: id.clone(),
                });
                let name = m
                    .office
                    .person(&id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.toast(format!("You nudged {name}"), "");
            }
            Message::OpenDirect(uid) => {
                let Some(engine) = backend.chat() else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine.open_direct(&uid).await.map_err(|e| e.to_string())
                    }),
                    Message::DirectOpened,
                );
            }
            Message::DirectOpened(Ok(url)) => {
                return self.update_main(Message::OpenChannel(url));
            }
            Message::DirectOpened(Err(e)) => self.toast("Could not open the conversation", e),
            Message::ToggleStatus(anchor) => {
                let open = !m.status_open() || m.status_anchor != anchor;
                if open && !m.status_open() {
                    // The message to edit starts as the one set now.
                    m.status_message = m
                        .office
                        .me()
                        .map(|p| p.status_message.clone())
                        .unwrap_or_default();
                }
                m.status_anchor = anchor;
                m.map_menu = None;
                m.status_menu.go_mut(open, Instant::now());
            }
            Message::ToggleChat => {
                let open = !m.chat_panel.value();
                m.chat_panel.go_mut(open, Instant::now());
            }
            Message::CloseConversation => {
                m.conversation.go_mut(false, Instant::now());
                m.thread_panel.go_mut(false, Instant::now());
            }
            Message::OpenSettings => {
                if self.settings.join_calls && crate::calls::AVAILABLE {
                    self.audio_devices = self.backend.calls.devices(&self.backend);
                }
                m.status_menu.go_mut(false, Instant::now());
                m.settings_dialog.go_mut(true, Instant::now());
                let name = backend.session().and_then(|s| s.display_name);
                m.account.open(&m.office, name.as_deref());
            }
            Message::CloseSettings => {
                m.settings_dialog.go_mut(false, Instant::now());
                // Closing the dialog drops an unsaved theme and puts the chosen one back.
                if self.theme_editor.take().is_some() {
                    crate::theme::set_tokens(crate::themes::resolve(
                        &self.settings.theme,
                        &self.settings.custom_themes,
                        self.system_dark,
                    ));
                    m.redraw_map();
                }
            }
            Message::ToggleMapMenu(menu) => {
                m.map_menu = if m.map_menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                if m.map_menu == Some(MapMenu::Reactions) {
                    m.emote_query.clear();
                }
            }
            Message::StatusNote(s) => m.status_message = s,
            Message::SetStatus(availability) => {
                backend.send(ClientOp::SetUserStatus(crate::status_note::user_change(
                    availability,
                    &m.status_message,
                )));
                m.status_menu.go_mut(false, Instant::now());
            }
            Message::StatusMenuSave => {
                let current = m.office.me().map(|p| p.availability.clone());
                let availability =
                    crate::status_note::availability(current.as_deref().unwrap_or(""));
                return self.update_main(Message::SetStatus(availability));
            }
            Message::QuickStatus { availability, note } => {
                let current = m
                    .office
                    .me()
                    .map(|p| p.status_message.clone())
                    .unwrap_or_default();
                let (change, open) = crate::status_note::shortcut(availability, &current);
                backend.send(ClientOp::SetUserStatus(change));
                if note {
                    m.status_menu.go_mut(false, Instant::now());
                    m.status_note = Some(open);
                    return iced::widget::operation::focus(crate::status_note::INPUT);
                }
            }
            Message::StatusNoteInput(s) => {
                if let Some(n) = m.status_note.as_mut() {
                    n.draft = s;
                }
            }
            Message::StatusNoteSave => {
                if let Some(n) = m.status_note.take() {
                    backend.send(ClientOp::SetUserStatus(n.change()));
                }
            }
            Message::StatusNoteClose => m.status_note = None,
            Message::Emote(emoji) => backend.send(ClientOp::Emote { emoji }),
            Message::EmoteQuery(q) => m.emote_query = q,
            Message::EmoteGroup(i) => {
                m.emote_group = i;
                m.emote_query.clear();
            }
            Message::CloseMenus => m.close_menus(Instant::now()),
            Message::Side(side) => m.side = side,
            Message::SessionDraft(s) => m.session_draft = s,
            Message::SessionPublic(public) => m.session_public = public,
            Message::SessionSend => {
                let text = m.session_draft.trim().to_string();
                if text.is_empty() {
                    return Task::none();
                }
                let map = &m.office.map;
                let mut participants: Vec<String> = map
                    .in_earshot()
                    .iter()
                    .map(|a| crate::bridge::uid_of(&m.office, a))
                    .filter(|u| !u.is_empty())
                    .collect();
                participants.sort();
                participants.dedup();
                let (range, zone_id, chat) = if m.session_public {
                    ("space", None, SessionChat::Public)
                } else {
                    (
                        "nearby",
                        map.me().and_then(|me| me.zone_id.clone()),
                        SessionChat::Nearby,
                    )
                };
                backend.send(ClientOp::Chat(SessionChatData {
                    message: text.clone(),
                    range: range.into(),
                    participant_ids: if m.session_public {
                        Vec::new()
                    } else {
                        participants
                    },
                    zone_id,
                }));
                m.session.push(SessionLine {
                    chat,
                    sender: "You".into(),
                    text,
                    at: kumo_core::http::now_ms() as i64,
                    mine: true,
                });
                m.session_draft.clear();
            }
            Message::ChatQuery(q) => m.chat_query = q,
            Message::OpenChannel(url) => {
                self.cards.seen(
                    &crate::cards::Target::Chat {
                        channel_url: url.clone(),
                        parent_id: None,
                    },
                    Instant::now(),
                );
                if let Some(old) = m.open.replace(url.clone()) {
                    backend.with_chat(|c| c.close(&old));
                }
                let now = Instant::now();
                m.conversation.go_mut(true, now);
                if !m.chat_panel.value() {
                    m.chat_panel.go_mut(true, now);
                }
                m.thread = None;
                m.thread_panel = anim::toggle(false, anim::PANEL);
                m.reaction_picker = None;
                m.editing = None;
                m.composer.clear();
                m.reading_older = false;
                m.message_limit = MESSAGE_PAGE;
                backend.with_chat(|c| c.open(&url));
                self.reload_messages();
                return Task::batch([self.want_chat_images(), ui::chat::to_newest()]);
            }
            Message::Compose(action) => {
                let edit = action.is_edit();
                m.composer.editor.perform(action);
                if !edit {
                    return Task::none();
                }
                m.composer.highlight = 0;
                let typing = !m.composer.text().trim().is_empty();
                if let Some(url) = m.open.clone()
                    && let Some(engine) = backend.chat()
                {
                    return Task::perform(
                        backend.run(async move {
                            engine.set_typing(&url, typing).await;
                            Ok(())
                        }),
                        |_: Result<(), String>| Message::Tick,
                    );
                }
            }
            Message::MentionPick(index) => {
                let found = m.suggestions(&backend);
                if let Some(c) = found.get(index).or(found.first()) {
                    m.composer.complete(c);
                }
            }
            Message::MentionMove(delta) => {
                let n = m.suggestions(&backend).len();
                if n > 0 {
                    let h = m.composer.highlight as i32 + delta;
                    m.composer.highlight = h.rem_euclid(n as i32) as usize;
                }
            }
            Message::MentionDismiss => {
                if let Some((line, at, _)) = m.composer.mention_query() {
                    m.composer.dismissed = Some((line, at));
                }
            }
            Message::ToggleGifs => {
                let g = &mut m.composer.gifs;
                g.open = !g.open;
                g.scroll_y = 0.0;
                m.composer.emoji_open = false;
                if g.open && g.found.is_empty() && !g.loading {
                    return search_gifs(&backend, g, 0, false);
                }
                if !g.open {
                    return iced::widget::operation::focus(ui::chat::COMPOSER);
                }
            }
            Message::GifQuery(q) => {
                let g = &mut m.composer.gifs;
                g.query = q;
                return search_gifs(&backend, g, 0, true);
            }
            Message::ChatScrolled { thread, older } => match &mut m.thread {
                Some(t) if thread => t.reading_older = older,
                _ if !thread => m.reading_older = older,
                _ => {}
            },
            Message::GifsScrolled { y, near_end } => {
                let g = &mut m.composer.gifs;
                g.scroll_y = y;
                if near_end && !g.loading && !g.reached_end {
                    let offset = g.next_offset;
                    return search_gifs(&backend, g, offset, false);
                }
            }
            Message::GifsFound(search, offset, result) => {
                let g = &mut m.composer.gifs;
                if !g.is_latest(search) {
                    return Task::none();
                }
                g.loading = false;
                match result {
                    Ok(page) => {
                        if offset == 0 {
                            g.found = page.gifs;
                        } else {
                            g.found.extend(page.gifs);
                        }
                        g.next_offset = page.next_offset;
                        g.reached_end = page.reached_end;
                        g.error = None;
                    }
                    Err(e) => g.error = Some(e),
                }
                return self.want_chat_images();
            }
            Message::SendGif(i) => {
                let Some(gif) = m.composer.gifs.found.get(i) else {
                    return Task::none();
                };
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                // On its own, as the official composer sends it: the GIF as a Markdown image.
                let text = gif.markdown();
                m.composer.gifs.open = false;
                return Task::batch([
                    Task::perform(
                        backend.run(async move {
                            engine
                                .send(OutgoingMessage {
                                    channel_url: url,
                                    text,
                                    files: Vec::new(),
                                    parent_id: None,
                                })
                                .await
                                .map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    ),
                    ui::chat::to_newest(),
                    iced::widget::operation::focus(ui::chat::COMPOSER),
                ]);
            }
            Message::ToggleEmoji => {
                m.composer.gifs.open = false;
                m.composer.emoji_open = !m.composer.emoji_open;
                m.composer.emoji_query.clear();
                if !m.composer.emoji_open {
                    return iced::widget::operation::focus(ui::chat::COMPOSER);
                }
            }
            Message::EmojiQuery(q) => m.composer.emoji_query = q,
            Message::EmojiGroup(g) => {
                m.composer.emoji_group = g;
                m.composer.emoji_query.clear();
            }
            Message::InsertEmoji(e) => {
                m.composer.paste(&e);
                m.composer.emoji_open = false;
                return iced::widget::operation::focus(ui::chat::COMPOSER);
            }
            Message::Paste => {
                return Task::perform(
                    async {
                        crate::os::blocking(composer::read_clipboard)
                            .await
                            .unwrap_or(composer::Clip::Unavailable)
                    },
                    Message::Pasted,
                );
            }
            Message::Pasted(clip) => match clip {
                composer::Clip::Text(text) => m.composer.paste(&text),
                composer::Clip::Files(files) => {
                    let mut errors = Vec::new();
                    let ok: Vec<Attachment> = files
                        .into_iter()
                        .filter_map(|f| f.map_err(|e| errors.push(e)).ok())
                        .collect();
                    let left_out = m.composer.attach(ok);
                    self.attach_errors(errors, left_out);
                }
                composer::Clip::Empty => {}
                // arboard has no clipboard here (Wayland without X): iced's has text.
                composer::Clip::Unavailable => {
                    return iced::clipboard::read().map(Message::PasteText);
                }
            },
            Message::PasteText(Some(text)) => m.composer.paste(&text),
            Message::PasteText(None) => {}
            Message::FileHovered => m.drop_hover = true,
            Message::FilesHoveredLeft => m.drop_hover = false,
            Message::FileDropped(path) if m.settings_dialog.value() => {
                m.drop_hover = false;
                return crate::account::dropped_photo(path);
            }
            Message::FileDropped(path) => {
                m.drop_hover = false;
                let frozen = m.open_channel().is_some_and(|c| c.frozen);
                if m.open.is_none() || !m.conversation.value() || frozen {
                    self.toast("Open a conversation to attach files", "");
                    return Task::none();
                }
                return Task::perform(
                    async move {
                        crate::os::blocking(move || composer::load_file(&path))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    Message::FileLoaded,
                );
            }
            Message::FileLoaded(Ok(file)) => {
                let left_out = m.composer.attach([file]);
                self.attach_errors(Vec::new(), left_out);
            }
            Message::FileLoaded(Err(e)) => self.attach_errors(vec![e], 0),
            Message::RemoveFile(i) if i < m.composer.files.len() => {
                m.composer.files.remove(i);
            }
            Message::Send => {
                let text = m.composer.wire_text();
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.composer.is_empty() {
                    return Task::none();
                }
                let editing = m.editing.take();
                if editing.is_some() && text.is_empty() {
                    m.editing = editing;
                    return Task::none();
                }
                let files = std::mem::take(&mut m.composer.files);
                m.composer.clear();
                return Task::batch([
                    Task::perform(
                        backend.run(async move {
                            let r = match editing {
                                Some(id) => engine.edit_message(&url, id, &text).await,
                                None => {
                                    engine
                                        .send(OutgoingMessage {
                                            channel_url: url.clone(),
                                            text,
                                            files,
                                            parent_id: None,
                                        })
                                        .await
                                }
                            };
                            engine.set_typing(&url, false).await;
                            r.map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    ),
                    ui::chat::to_newest(),
                ]);
            }
            Message::ChatDone(Err(e)) => self.toast("Message not sent", e),
            Message::ChatDone(Ok(())) => {}
            Message::LoadOlder => {
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.loading_older {
                    return Task::none();
                }
                m.loading_older = true;
                let oldest = m.messages.first().map_or(i64::MAX, |r| r.created_at);
                return Task::perform(
                    backend.run(async move {
                        engine
                            .load_page(&url, oldest)
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    }),
                    Message::OlderLoaded,
                );
            }
            Message::OlderLoaded(result) => {
                m.loading_older = false;
                m.message_limit += MESSAGE_PAGE;
                if let Err(e) = result {
                    self.toast("Could not load older messages", e);
                }
                self.reload_messages();
                return self.want_chat_images();
            }
            Message::OpenThread(parent_id) | Message::OpenThreadPanel(parent_id) => {
                let Some(url) = m.open.clone() else {
                    return Task::none();
                };
                let panel = matches!(message, Message::OpenThreadPanel(_));
                let change = if panel {
                    crate::chat_state::open_panel(&mut m.thread, parent_id)
                } else {
                    crate::chat_state::toggle_inline(&mut m.thread, parent_id)
                };
                if panel {
                    m.thread_panel.go_mut(true, Instant::now());
                } else {
                    // Inline, the panel goes at once: the thread is under its message now.
                    m.thread_panel = anim::toggle(false, anim::PANEL);
                }
                if change == ThreadChange::Collapsed {
                    return Task::none();
                }
                let focus = iced::widget::operation::focus(ui::chat::THREAD_REPLY);
                if change == ThreadChange::Moved {
                    return focus;
                }
                if let Some(t) = &mut m.thread {
                    t.messages = backend
                        .with_chat(|c| c.thread(&url, parent_id).unwrap_or_default())
                        .unwrap_or_default();
                    if t.messages.is_empty() && crate::demo::dir().is_some() {
                        t.messages = crate::demo::replies(&url, parent_id);
                    }
                }
                if let Some(engine) = backend.chat() {
                    return Task::batch([
                        focus,
                        Task::perform(
                            backend.run(async move {
                                engine
                                    .load_thread(&url, parent_id)
                                    .await
                                    .map_err(|e| e.to_string())
                            }),
                            Message::ChatDone,
                        ),
                    ]);
                }
                return focus;
            }
            Message::CloseThread => {
                if m.thread
                    .as_ref()
                    .is_some_and(|t| t.mode == ThreadMode::Inline)
                {
                    m.thread = None;
                } else {
                    m.thread_panel.go_mut(false, Instant::now());
                }
            }
            Message::ResizeStart(pane) => m.resizing = Some(pane),
            Message::ResizeMove(p) => {
                // The conversation starts right of the sidebar, the thread panel right of it.
                let conversation = crate::theme::SIDEBAR_WIDTH + 1.0;
                match m.resizing {
                    Some(Pane::Conversation) => {
                        self.settings.chat_width = crate::chat_state::width_at(p.x, conversation);
                    }
                    Some(Pane::Thread) => {
                        let (drawn, _) = crate::chat_state::drawn_widths(
                            self.settings.chat_width,
                            self.settings.thread_width,
                            m.open.is_some(),
                            true,
                            self.window_width,
                        );
                        let left = conversation
                            + if drawn > 0.0 {
                                drawn + crate::chat_state::HANDLE
                            } else {
                                0.0
                            };
                        self.settings.thread_width = crate::chat_state::width_at(p.x, left);
                    }
                    None => {}
                }
            }
            Message::ResizeEnd => {
                if m.resizing.take().is_some() {
                    self.settings.save(&self.backend.data_dir);
                }
            }
            Message::ToggleReactionPicker(id) => {
                ReactionPicker::toggle(&mut m.reaction_picker, id);
                if m.reaction_picker.is_some() {
                    m.composer.emoji_open = false;
                    m.composer.gifs.open = false;
                }
            }
            Message::ReactionQuery(q) => {
                if let Some(p) = &mut m.reaction_picker {
                    p.query = q;
                }
            }
            Message::ReactionGroup(g) => {
                if let Some(p) = &mut m.reaction_picker {
                    p.group = g;
                    p.query.clear();
                }
            }
            Message::ThreadDraft(s) => {
                if let Some(t) = &mut m.thread {
                    t.draft = s;
                }
            }
            Message::SendThread => {
                let (Some(url), Some(engine), Some(t)) =
                    (m.open.clone(), backend.chat(), m.thread.as_mut())
                else {
                    return Task::none();
                };
                let text = t.draft.trim().to_string();
                if text.is_empty() {
                    return Task::none();
                }
                t.draft.clear();
                let parent = t.parent_id;
                return Task::perform(
                    backend.run(async move {
                        engine
                            .send_text(&url, &text, Some(parent))
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            Message::React(id, key) => {
                m.reaction_picker = None;
                // A reaction added (not taken back) goes first in "Recently used".
                let mine = m
                    .messages
                    .iter()
                    .chain(m.thread.iter().flat_map(|t| t.messages.iter()))
                    .find(|r| r.id == id)
                    .is_some_and(|r| {
                        r.reactions
                            .iter()
                            .any(|x| x.key == key && x.user_ids.contains(&m.self_id))
                    });
                if !mine {
                    let recent = std::mem::take(&mut self.settings.recent_reactions);
                    self.settings.recent_reactions = kumo_core::chat::emoji::remember(recent, &key);
                    self.settings.save(&self.backend.data_dir);
                }
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine
                            .toggle_reaction(&url, id, &key)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            Message::Hover(id) => m.hovered_message = id,
            Message::Edit(id) => {
                if let Some(row) = m.messages.iter().find(|r| r.id == id) {
                    let engine = backend.chat();
                    m.composer.load(&row.text, |uid| {
                        engine.as_ref().and_then(|e| e.user_name(uid))
                    });
                    m.editing = Some(id);
                    return iced::widget::operation::focus(ui::chat::COMPOSER);
                }
            }
            Message::CancelEdit => {
                m.editing = None;
                m.composer.clear();
            }
            Message::Delete(id) => {
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine
                            .delete_message(&url, id)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            _ => {}
        }
        Task::none()
    }
}

/// The Door a knock was on: the frame's, else the room I am in (a knock prompt offers
/// "Open Door" only for my own room, as the web client does).
fn knocked_door(m: &Main, zone: Option<&str>, wall: Option<&str>) -> Option<(String, String)> {
    let map = &m.office.map;
    let mine = map.me()?.zone_id.clone()?;
    if zone.is_some_and(|z| z != mine) {
        return None;
    }
    let room = map.zones.get(&mine)?;
    let wall = wall
        .filter(|w| room.walls.iter().any(|x| x.door && x.id == *w))
        .map(String::from)
        .or_else(|| room.door().map(|w| w.id.clone()))?;
    Some((mine, wall))
}

/// A status shortcut: the status now, then its message input.
fn quick_status(availability: Availability) -> Message {
    Message::QuickStatus {
        availability,
        note: true,
    }
}

/// The official app's single-key shortcuts (`SpacePage`, 2026-12-01), for what Kumo has.
pub fn shortcut(key: &Key) -> Option<Message> {
    let Key::Character(c) = key.as_ref() else {
        return None;
    };
    Some(match c.to_lowercase().as_str() {
        "o" => Message::ToggleMyDoor,
        "e" => Message::Build(crate::build::Msg::Toggle),
        "z" => Message::Build(crate::build::Msg::Undo),
        "y" => Message::Build(crate::build::Msg::Redo),
        "h" => Message::GoHome,
        "m" => Message::ToggleMiniMap,
        "c" => Message::ToggleChat,
        "f" => Message::FindPeople,
        "?" | "/" => Message::ToggleShortcuts,
        "3" => quick_status(Availability::Available),
        "4" => quick_status(Availability::Away),
        "5" => quick_status(Availability::Focusing),
        ":" => Message::ToggleMapMenu(MapMenu::Reactions),
        "+" | "=" => Message::ZoomBy(1.25),
        "-" => Message::ZoomBy(1.0 / 1.25),
        _ => return None,
    })
}

/// Asks Giphy for a page of GIFs: trending with no query. `wait` gives typing a moment to stop
/// first, so a word typed letter by letter is one search.
fn search_gifs(
    backend: &Arc<Backend>,
    g: &mut composer::GifPicker,
    offset: u32,
    wait: bool,
) -> Task<Message> {
    let search = g.next_search();
    g.loading = true;
    let latest = g.latest.clone();
    let giphy = backend.giphy.clone();
    let query = g.query.clone();
    Task::perform(
        backend.run(async move {
            if wait {
                kumo_core::platform::time::sleep(Duration::from_millis(300)).await;
                if latest.load(std::sync::atomic::Ordering::SeqCst) != search {
                    return Err(String::new());
                }
            }
            giphy
                .search(&query, offset)
                .await
                .map_err(|e| e.to_string())
        }),
        move |r| Message::GifsFound(search, offset, r),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_outside_or_escape_closes_every_popover() {
        let space = SpaceRef {
            name: "acme".into(),
            uid: "u1".into(),
            display_name: "Acme".into(),
            guest: None,
        };
        let mut m = Main::new(space, 0.5);
        assert!(!m.map_popover_open());
        let now = Instant::now();
        for open in [
            |m: &mut Main, _| m.map_menu = Some(MapMenu::Reactions),
            |m: &mut Main, _| m.map_menu = Some(MapMenu::Floors),
            |m: &mut Main, _| m.share_picker = Some(Vec::new()),
            |m: &mut Main, now| {
                m.status_anchor = Anchor::Dock;
                m.status_menu.go_mut(true, now);
            },
        ] as [fn(&mut Main, Instant); 4]
        {
            open(&mut m, now);
            assert!(m.map_popover_open());
            m.close_menus(now);
            assert!(!m.map_popover_open() && !m.status_open());
        }
        // The sidebar's status menu has its own scrim; closing it is the same call.
        m.status_anchor = Anchor::Sidebar;
        m.status_menu.go_mut(true, now);
        assert!(!m.map_popover_open());
        m.close_menus(now);
        assert!(!m.status_open());
    }

    #[test]
    fn mic_badges_only_for_people_in_the_call() {
        use kumo_core::call::{CallPhase, CallTile, CallView};
        let tile = |key: &str, in_call: bool, mic_on: bool, speaking: bool| CallTile {
            key: key.into(),
            participant_id: None,
            name: key.into(),
            avatar: String::new(),
            presence: kumo_core::desktop::Presence::Offline,
            is_local: key == "me",
            in_call,
            mic_on,
            has_camera: false,
            has_screen: false,
            speaking,
        };
        let mut call = CallView {
            phase: CallPhase::Joined,
            tiles: vec![
                tile("me", true, false, false),
                tile("amy", true, true, true),
                tile("bob", true, false, false),
                tile("cat", false, false, false),
            ],
            // Everyone muted in the call, also "dan" far away whom you don't hear.
            muted: vec!["me".into(), "bob".into(), "dan".into()],
            ..CallView::idle()
        };
        let (speaking, mic_off) = call_marks(&call);
        assert_eq!(speaking, vec!["amy".to_string()]);
        assert_eq!(mic_off, vec!["me", "bob", "dan"]);
        call.phase = CallPhase::Joining;
        assert_eq!(call_marks(&call), (vec![], vec![]));
    }

    #[test]
    fn shortcuts_match_the_official_keys() {
        let key = |c: &str| Key::Character(c.into());
        assert!(matches!(shortcut(&key("o")), Some(Message::ToggleMyDoor)));
        assert!(matches!(shortcut(&key("H")), Some(Message::GoHome)));
        assert!(matches!(
            shortcut(&key("?")),
            Some(Message::ToggleShortcuts)
        ));
        assert!(matches!(
            shortcut(&key("4")),
            Some(Message::QuickStatus {
                availability: Availability::Away,
                note: true
            })
        ));
        assert!(shortcut(&key("w")).is_none(), "WASD walks");
        assert!(shortcut(&Key::Named(Named::Enter)).is_none());
    }
}
