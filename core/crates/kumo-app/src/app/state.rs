//! What the app holds: the screens, the open space (`Main`) and its pieces.

use std::collections::{HashMap, HashSet};

use web_time::Instant;

use iced::Point;
use iced::animation::Animation;
use iced::widget::canvas::Cache;
use kumo_core::ClientOp;
use kumo_core::chat::{ChannelCategory, ChannelRow, ConnectionState};
use kumo_core::space::{SessionChat, SpaceState};
use kumo_core::ws::{Direction, DoorData, JoinData, Position};

use super::RIPPLE;
use crate::anim;
use crate::backend::Backend;
use crate::chat_state::{ChatPane, Pane, Popout};
use crate::composer::{self, Candidate};
use crate::settings::SpaceRef;
use crate::ui::map::Camera;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMenu {
    Camera,
    Mic,
}

/// Small menus of the map's floating controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMenu {
    Floors,
    Notifications,
    Reactions,
    /// The reactions menu opened from your own Gallery tile or map avatar, drawn beside it.
    OwnReactions,
}

#[derive(Debug, Clone)]
pub struct SessionLine {
    /// Unique for the run: the pane keys its rows by it, so a text selection stays on its line.
    pub id: u64,
    pub chat: SessionChat,
    pub sender: String,
    pub text: String,
    pub at: i64,
    pub mine: bool,
}

impl SessionLine {
    pub fn new(chat: SessionChat, sender: String, text: String, mine: bool) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            chat,
            sender,
            text,
            at: kumo_core::platform::now_ms() as i64,
            mine,
        }
    }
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
pub(super) struct PendingJoin {
    pub(super) floor: String,
    pub(super) destination: Option<Position>,
    pub(super) then: Option<ClientOp>,
}

pub struct Toast {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub at: Instant,
    /// Slides and fades in; out again before it is removed.
    pub anim: Animation<bool>,
    /// Run when the toast is clicked.
    pub action: Option<super::Message>,
    /// News from others or the system: stays as `Settings::notice_seconds` says. Otherwise a
    /// confirmation of your own action, which always leaves after a few seconds.
    pub lasting: bool,
    /// Its entry in the notification center, read once the toast is clicked or closed.
    pub entry: Option<u64>,
}

/// Collapsible groups of the sidebar's conversation list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    Channels,
    Direct,
    /// Group messages (more than one other person), after the direct ones.
    Groups,
    /// Direct messages with people online now, inside `Direct`.
    Online,
    Offline,
}

pub use crate::chat_state::Thread;

/// The bar across the top while you are away or focusing (the official app's status banner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusBanner {
    /// Away; else focusing.
    pub away: bool,
    /// Since when (ms since the epoch), when known.
    pub since: Option<i64>,
}

impl StatusBanner {
    /// The banner for an availability: none while available (or offline).
    pub fn of(availability: &str, since: Option<i64>) -> Option<Self> {
        match availability {
            "away" => Some(Self { away: true, since }),
            "focusing" => Some(Self { away: false, since }),
            _ => None,
        }
    }
}

/// A way back to where you stood after a stray reconnect.
#[derive(Debug, Clone, Copy)]
pub(super) struct Returning {
    /// When the last try was sent.
    pub since: Instant,
    /// Ways back sent on this connection.
    pub tries: u8,
    /// A `join` to another Floor: a refused one (a password, an error) is not sent again.
    pub join: bool,
    /// This connection stopped trying; the spot is still kept.
    pub gave_up: bool,
    /// Connections that stopped trying since the way back started: the spot is not kept forever.
    pub gave_up_connections: u8,
}

pub struct Main {
    pub space: SpaceRef,
    /// The chat column (sidebar and conversation); the official app's Chat button.
    pub chat_panel: Animation<bool>,
    /// The open conversation, docked next to the map.
    pub conversation: Animation<bool>,
    pub settings_dialog: Animation<bool>,
    /// Settings' page, picked in its sidebar.
    pub settings_page: crate::settings_page::Page,
    pub settings_grab: Option<crate::settings_page::Drag>,
    /// Settings' search.
    pub settings_query: String,
    /// The last letters typed in Settings (see `others_privacy::SECRET`).
    pub secret_typed: crate::others_privacy::Typed,
    /// The setup guide, drawn in the settings dialog instead of Settings' pages while set.
    pub guide: Option<crate::onboarding::Guide>,
    pub status_anchor: Anchor,
    pub map_menu: Option<MapMenu>,
    /// The reactions menu's emoji search and group (see `ui::reactions`).
    pub emote_query: String,
    pub emote_group: usize,
    /// The pointer is over your own Gallery tile, which then offers a reactions button.
    pub own_tile_hovered: bool,
    /// The pointer is over your own avatar on the map, which then offers a reactions button.
    pub own_avatar_hovered: bool,
    /// The pointer is over the map's reactions button or the strip that leads to it from your avatar.
    pub own_react_hovered: bool,
    // Office
    pub office: SpaceState,
    pub camera: Camera,
    pub follow_me: bool,
    pub floor_cache: Cache,
    pub overhead_cache: Cache,
    /// The Map window's Floor, drawn again only when the Floor or its pictures change (see
    /// [`Main::redraw_overview`]), not as the camera moves.
    pub overview_floor: Cache,
    pub overview_overhead: Cache,
    /// The map's size on screen as last laid out, for the camera's limits.
    pub map_view: std::cell::Cell<iced::Size>,
    /// The zoom's [`gif_divisor`](crate::ui::map::gif_divisor) the Floor's GIFs were last
    /// asked for at.
    pub(super) gif_divisor: u32,
    /// Camera pictures in avatars, by census key (see `calls::video_frames`).
    pub videos: HashMap<String, iced::widget::image::Handle>,
    /// The Broadcast window (see `crate::broadcast`).
    pub broadcast: crate::broadcast::Overlay,
    /// Its newest picture, the engine peer it came from and the width it was asked at.
    pub broadcast_frame: Option<(iced::widget::image::Handle, String, u32)>,
    pub positions: HashMap<String, Point>,
    /// How each avatar gets from one server position to the next (see `glide`).
    pub(super) glides: crate::glide::Glides,
    /// The Floor is drawn once its pictures are in (or after [`FLOOR_WAIT`](super::FLOOR_WAIT)), never as bare
    /// floor with the walls and furniture popping in.
    pub floor_ready: bool,
    pub(super) floor_since: Instant,
    /// `KUMO_WALK_LOG`: when the last walk was sent and when the server last moved you.
    pub walk_sent: Option<Instant>,
    pub walk_moved: Option<Instant>,
    /// When you last moved, changed Floor or joined the call (see `earshot_sound`).
    pub moved_at: Option<Instant>,
    pub(super) last_frame: Option<Instant>,
    pub selected_person: Option<String>,
    pub map_card: Option<String>,
    /// The Gallery's tile order and pins after the last update; `None` when it is not on screen.
    gallery_layout: Option<u64>,
    pub card_hover: CardHover,
    pub chat_card: crate::person_card::ChatCard,
    pub walk_target: Option<(Point, Instant)>,
    /// When someone took the drink or food in their hand, by census key: it fades in over
    /// [`DRINK_APPEAR`](crate::ui::map::DRINK_APPEAR).
    pub sips: HashMap<String, Instant>,
    /// The `SpaceState::connection` Kumo has entered (or sent its `join` on): the server sends
    /// no Floor until then.
    pub(super) entered: Option<u64>,
    /// The connection whose placement was checked against `last_spot`: the entry `join` goes
    /// out before the server's placement arrives, so `entered` cannot tell.
    pub(super) placed: Option<u64>,
    /// A stray reconnect is being taken back to `last_floor` and `last_spot`: until you arrive
    /// or move yourself, the stray spot never becomes yours.
    pub(super) returning: Option<Returning>,
    /// The connection whose start went to `position.log`, and whether it was connected.
    pub(super) logged: (u64, bool),
    /// When this connection first placed you.
    pub(super) placed_at: Instant,
    /// When you last moved yourself (see [`Main::moved_by_user`]).
    pub(super) user_moved_at: Option<Instant>,
    /// `Backend::remote_moves` as last seen.
    pub(super) remote_moves: u64,
    /// The Floor to go back to after a reconnect.
    pub(super) last_floor: Option<String>,
    /// Kept here because a reconnect resets the office snapshot.
    pub(super) last_spot: Option<(f64, f64)>,
    pub(super) keys_down: HashSet<Direction>,
    pub people_query: String,
    pub session: Vec<SessionLine>,
    /// Nearby's, Public's: two chats in the sidebar, so a line is not sent to the wrong one.
    pub session_drafts: [crate::composer::Draft; 2],
    pub session_public: bool,
    /// The conversation pane shows the Floor's chat, not `chat.open`.
    pub session_open: bool,
    /// Lines not seen yet: Nearby, Public, private (see `Main::session_unread_of`).
    pub session_unread: [u64; 3],
    pub status_message: String,
    pub status_menu: Animation<bool>,
    /// The sidebar's sort menu (beside "Direct messages") is open.
    pub sort_menu: bool,
    /// The picture link open in the viewer (authorized when it is a chat file).
    pub photo_open: Option<String>,
    /// The conversation window the viewer is open in (none: the main window).
    pub photo_window: Option<iced::window::Id>,
    /// The status message input a status shortcut opens (`status_note`).
    pub status_note: Option<crate::status_note::StatusNote>,
    /// Edits to a status message so far; the last one is saved once typing pauses.
    pub status_edits: u64,
    /// The message each availability had when you last left it.
    pub status_messages: crate::status_note::PerStatus,
    /// The status menu's "Save as" choices are showing.
    pub status_saving: bool,
    /// The saved status being dragged by its handle (its index now).
    pub saved_drag: Option<usize>,
    /// The saved status being renamed in its place.
    pub saved_edit: Option<crate::status_note::SavedEdit>,
    /// Your status banner: shown while `banner_open`, and kept as it was while it slides
    /// away after you return.
    pub status_banner: Option<StatusBanner>,
    pub banner_open: bool,
    pub people_panel: Animation<bool>,
    /// Where the camera glides to after a button press (zoom, center on me).
    pub camera_goal: Option<Camera>,
    // Chat
    pub self_id: String,
    pub connection: ConnectionState,
    /// The newest message a card was shown for (or that came in live), by conversation: once
    /// back online, a conversation with unread messages gets a card unless its newest is here.
    pub carded: std::collections::HashMap<String, i64>,
    /// Reactions told lately, by conversation, message and who reacted.
    pub reacted: HashMap<(String, i64, String), Instant>,
    pub channels: Vec<ChannelRow>,
    pub chat_query: String,
    /// The undo history of `chat_query`.
    pub fields: crate::undo::Fields,
    /// The open conversation docked beside the map. A conversation popped out into a window of
    /// its own has its own [`ChatPane`] in [`Main::popouts`]; while a message of that window is
    /// handled, the two are swapped (see `App::with_pane`).
    pub chat: ChatPane,
    /// Conversations in windows of their own.
    pub popouts: Vec<Popout>,
    /// Unsent messages of the conversations not open (see `drafts`).
    pub drafts: crate::drafts::Drafts,
    /// The notification center's entries (see `inbox`).
    pub inbox: crate::inbox::Inbox,
    /// The conversation whose menu (right click in the sidebar) is open.
    pub row_menu: Option<String>,
    /// The chat attachment whose menu (right click) is open (see `ui::chat::menu_key`).
    pub attachment_menu: Option<String>,
    /// The panel whose edge is being dragged.
    pub resizing: Option<Pane>,
    pub typing: crate::typing::Typing,
    // Floor extras
    pub prompts: Vec<Prompt>,
    /// The Gallery over the map: the call's cameras, or the share watched with the cameras beside it.
    pub gallery: bool,
    /// Gallery opened by itself for a share, and you have not touched it since.
    pub gallery_auto: bool,
    /// Present's picker is open, with the screens and windows to choose from.
    pub share_picker: Option<Vec<crate::calls::ShareSource>>,
    pub device_menu: Option<DeviceMenu>,
    /// A share was started and waits for its first picture (macOS asks which screen first):
    /// only then are you presenting, and your own screen opens.
    pub share_waiting: bool,
    next_prompt: u64,
    pub password: Option<PasswordPrompt>,
    pub(super) pending_join: Option<PendingJoin>,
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
    pub(super) invite_zone: Option<String>,
}

impl Main {
    /// `drafts`: the folder this space's unsent messages are kept in (none: in memory only).
    pub(super) fn new(space: SpaceRef, zoom: f32, drafts: Option<std::path::PathBuf>) -> Self {
        Self {
            space,
            chat_panel: anim::toggle(false, anim::PANEL),
            conversation: anim::toggle(false, anim::PANEL),
            settings_dialog: anim::toggle(false, anim::QUICK),
            settings_page: crate::settings_page::Page::default(),
            settings_grab: None,
            settings_query: String::new(),
            secret_typed: Default::default(),
            guide: None,
            status_anchor: Anchor::Sidebar,
            map_menu: None,
            emote_query: String::new(),
            emote_group: 0,
            own_tile_hovered: false,
            own_avatar_hovered: false,
            own_react_hovered: false,
            office: SpaceState::default(),
            camera: Camera {
                zoom,
                ..Camera::default()
            },
            follow_me: true,
            floor_cache: Cache::new(),
            overhead_cache: Cache::new(),
            overview_floor: Cache::new(),
            overview_overhead: Cache::new(),
            map_view: Default::default(),
            gif_divisor: 0,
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
            map_card: None,
            gallery_layout: None,
            card_hover: CardHover::default(),
            chat_card: Default::default(),
            walk_target: None,
            moved_at: None,
            sips: HashMap::new(),
            entered: None,
            placed: None,
            returning: None,
            logged: (0, false),
            placed_at: Instant::now(),
            user_moved_at: None,
            remote_moves: 0,
            last_floor: None,
            last_spot: None,
            keys_down: HashSet::new(),
            people_query: String::new(),
            session: Vec::new(),
            session_drafts: Default::default(),
            session_public: false,
            session_open: false,
            session_unread: [0; 3],
            status_message: String::new(),
            status_menu: anim::toggle(false, anim::QUICK),
            sort_menu: false,
            photo_open: None,
            photo_window: None,
            status_note: None,
            status_edits: 0,
            status_messages: Default::default(),
            status_saving: false,
            saved_drag: None,
            saved_edit: None,
            people_panel: anim::toggle(false, anim::PANEL),
            camera_goal: None,
            self_id: String::new(),
            connection: ConnectionState::Offline,
            carded: Default::default(),
            reacted: HashMap::new(),
            channels: Vec::new(),
            chat_query: String::new(),
            fields: crate::undo::Fields::default(),
            chat: ChatPane::default(),
            popouts: Vec::new(),
            drafts: crate::drafts::Drafts::load(drafts),
            inbox: crate::inbox::Inbox::default(),
            row_menu: None,
            attachment_menu: None,
            status_banner: None,
            banner_open: false,
            resizing: None,
            typing: crate::typing::Typing::default(),
            prompts: Vec::new(),
            gallery: false,
            gallery_auto: false,
            share_picker: None,
            device_menu: None,
            share_waiting: false,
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
        self.returning = None;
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
    pub(super) fn door_op(&self, zone_id: &str, wall_id: &str) -> Option<(ClientOp, bool)> {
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

    /// The Floor or its pictures changed: the Map window draws it again, and so does the map.
    pub fn redraw_floor(&self) {
        self.redraw_map();
        self.overview_floor.clear();
        self.overview_overhead.clear();
    }

    /// A pan or zoom by the user: stop following you until something asks to again (walking
    /// with the keys, Center on me, Go to, …); the camera never comes back by itself.
    pub fn free_camera(&mut self) {
        self.follow_me = false;
    }

    fn floor_size(&self) -> Option<iced::Size> {
        let floor = self.office.map.current_floor()?;
        Some(iced::Size::new(floor.width as f32, floor.height as f32))
    }

    /// You moved yourself: where you end up is yours, not a stray spot to walk back from.
    pub fn moved_by_user(&mut self) {
        self.returning = None;
        self.user_moved_at = Some(Instant::now());
    }

    /// Follow you again; from a camera the user moved, glide back rather than jump.
    pub fn follow(&mut self) {
        if self.follow_me {
            return;
        }
        self.follow_me = true;
        if let Some(me) = self.office.map.me() {
            let goal = self.camera_goal.unwrap_or(self.camera);
            let center = Point::new(me.x as f32, me.y as f32);
            self.camera_goal = Some(self.clamped(Camera { center, ..goal }));
        }
    }

    /// `cam` within the map's limits (see [`crate::ui::floor_map::clamp`]): a Floor smaller
    /// than the view stays in the middle while the camera follows you.
    pub fn clamped(&self, cam: Camera) -> Camera {
        match self.floor_size() {
            Some(floor) => {
                crate::ui::floor_map::clamp(cam, self.map_view.get(), floor, self.follow_me)
            }
            None => cam,
        }
    }

    pub fn zoomed_at(&self, size: iced::Size, anchor: Point, factor: f32) -> Camera {
        match self.floor_size() {
            Some(floor) => crate::ui::floor_map::zoom_at(self.camera, size, floor, anchor, factor),
            None => {
                let mut camera = self.camera;
                camera.zoom_at(size, anchor, factor);
                camera
            }
        }
    }

    fn avatars_moving(&self) -> bool {
        self.office.map.avatars_here().any(|a| {
            self.positions
                .get(&a.id)
                .is_some_and(|p| p.distance(Point::new(a.x as f32, a.y as f32)) > 0.5)
        })
    }

    pub(super) fn animating(&self, now: Instant) -> bool {
        self.avatars_moving()
            || self
                .walk_target
                .is_some_and(|(_, at)| at.elapsed() < RIPPLE)
            || self
                .sips
                .values()
                .any(|at| now.saturating_duration_since(*at) < crate::ui::map::DRINK_APPEAR)
            // The wait for a Floor's pictures is at most FLOOR_WAIT; with no Floor yet there is
            // nothing to time.
            || (!self.floor_ready && self.office.map.current_floor().is_some())
            || self.camera_goal.is_some()
            || self.status_menu.is_animating(now)
            || self.chat_panel.is_animating(now)
            || self.conversation.is_animating(now)
            || self.settings_dialog.is_animating(now)
            || self.people_panel.is_animating(now)
            || self.chat.thread_panel.is_animating(now)
    }

    /// A dialog covers the office: everything under it is inert.
    pub fn modal_open(&self) -> bool {
        self.settings_dialog.value()
            || self.password.is_some()
            || self.shortcuts_open
            || self.account.crop.is_some()
            || (self.photo_open.is_some() && self.photo_window.is_none())
    }

    /// Something covers a conversation: its delete dialog, and in the main window its dialogs,
    /// in a conversation's own window only what opened there.
    pub fn pane_covered(&self, pane: &ChatPane) -> bool {
        pane.delete_confirm.is_some()
            || match pane.window {
                Some(id) => self.photo_open.is_some() && self.photo_window == Some(id),
                None => self.modal_open(),
            }
    }

    pub fn status_open(&self) -> bool {
        self.status_menu.value()
    }

    /// A popover of the map is open; a click anywhere else closes it.
    pub fn map_popover_open(&self) -> bool {
        self.map_menu.is_some()
            || (self.status_open() && self.status_anchor == Anchor::Dock)
            || self.share_picker.is_some()
            || self.device_menu.is_some()
            || self.present.menu.is_some()
            || self.status_note.is_some()
    }

    /// Closes the status menu with its Save as choices, rename and drag, which would otherwise
    /// outlive it (a later Escape only ending an unseen rename).
    pub fn close_status_menu(&mut self, now: Instant) {
        if self.status_open() {
            self.status_menu.go_mut(false, now);
        }
        self.status_saving = false;
        self.saved_drag = None;
        self.saved_edit = None;
    }

    /// Closes the menus and map popovers (a click outside, or Escape); not the chat's pickers.
    pub fn close_menus(&mut self, now: Instant) {
        self.close_status_menu(now);
        self.map_menu = None;
        self.sort_menu = false;
        self.row_menu = None;
        self.attachment_menu = None;
        self.chat.delete_confirm = None;
        self.build.sound = None;
        self.share_picker = None;
        self.device_menu = None;
        self.present.menu = None;
        self.status_note = None;
    }

    pub fn unread_total(&self) -> u64 {
        self.channels.iter().map(|c| c.unread).sum()
    }

    pub fn open_channel(&self) -> Option<&ChannelRow> {
        self.channel_of(&self.chat)
    }

    /// The conversation a pane shows.
    pub fn channel_of(&self, pane: &ChatPane) -> Option<&ChannelRow> {
        let url = pane.open.as_deref()?;
        self.channels.iter().find(|c| c.url == url)
    }

    /// Who the `@mention` being typed can complete to: the conversation's members, then the
    /// rest of the space.
    pub fn suggestions(&self, pane: &ChatPane, backend: &Backend) -> Vec<Candidate> {
        let Some((.., query)) = pane.composer.mention_query() else {
            return Vec::new();
        };
        let channel = self.channel_of(pane);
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

/// A person's card shows after the pointer rests on them for [`CardHover::REST`], as in the
/// Kumospace app, and goes [`CardHover::GRACE`] after the pointer left both them and the card.
/// The chat's card ([`crate::person_card::ChatCard`]) keeps the same timing in its own copy.
#[derive(Debug, Default)]
pub struct CardHover {
    pub on: Option<(String, Instant)>,
    /// The shown card came from resting, not a click.
    pub opened: bool,
    /// Cleared by the card's `on_exit`, which never comes when the card goes away under the
    /// pointer: every way of closing it resets this ([`Main::close_card`]).
    pub over_card: bool,
    pub left: Option<Instant>,
}

impl CardHover {
    pub const REST: std::time::Duration = std::time::Duration::from_millis(700);
    pub const GRACE: std::time::Duration = std::time::Duration::from_millis(350);

    /// The map moved under the pointer: the person may no longer be there. A card opened by
    /// resting starts to go; the canvas reports who is under the pointer at its next move,
    /// which keeps it if they still are.
    pub fn moved(&mut self) {
        self.on = None;
        if self.opened && !self.over_card {
            self.left = Some(Instant::now());
        }
    }
}

impl Main {
    pub fn close_card(&mut self) {
        self.map_card = None;
        self.card_hover = CardHover::default();
    }

    pub fn hover(&mut self, person: Option<String>) {
        let h = &mut self.card_hover;
        if person.is_some() && h.on.as_ref().map(|(id, _)| id) == person.as_ref() {
            // Still resting on them: the rest keeps its start.
            return;
        }
        match person {
            Some(id) => {
                if self.map_card.as_ref() == Some(&id) {
                    h.left = None;
                } else if h.opened && !h.over_card {
                    h.left = Some(Instant::now());
                }
                h.on = Some((id, Instant::now()));
            }
            None => {
                h.on = None;
                if h.opened && self.map_card.is_some() && !h.over_card {
                    h.left = Some(Instant::now());
                }
            }
        }
    }

    /// A share that starts in your earshot opens by itself: so set (`setting`), or in Gallery,
    /// where you already watch the call (the setting is about the map).
    pub fn opens_started_shares(&self, setting: bool) -> bool {
        setting || self.gallery
    }

    /// The view of `gone`'s share closed. When that share ended while another goes on near you,
    /// Gallery gives that one (a handoff must not drop you on the map, nor on the faces); else a
    /// Gallery that opened by itself closes with it. Your own share's end hands off nothing.
    pub fn share_view_closed<'a>(
        &mut self,
        gone: &str,
        call: &'a kumo_core::call::CallView,
    ) -> Option<&'a str> {
        if !self.gallery {
            return None;
        }
        let mine = self.office.map.self_id.as_deref() == Some(gone);
        let ended = !call.tiles.iter().any(|t| t.key == gone && t.has_screen)
            && !call.beyond.iter().any(|b| b.key == gone && b.has_screen);
        let joined = call.phase == kumo_core::call::CallPhase::Joined;
        let next = (ended && joined && !mine)
            .then(|| {
                call.tiles
                    .iter()
                    .filter(|t| t.has_screen && t.in_call && !t.is_local && t.key != gone)
                    .map(|t| t.key.as_str())
                    .min()
            })
            .flatten();
        if next.is_none() && self.gallery_auto {
            self.gallery = false;
            self.gallery_auto = false;
        }
        next
    }

    /// The pointer left `id`; one move onto another tile can report that after the new enter.
    pub fn unhover(&mut self, id: &str) {
        if self.card_hover.on.as_ref().is_some_and(|(on, _)| on == id) {
            self.hover(None);
        }
    }

    /// A tile's `mouse_area` tracks hover by its place in the tree, not by person, and sends
    /// no `on_exit` when it goes away: the Gallery coming or going or its person leaving the
    /// call closes the card, and a reflow (a pin, someone joining) treats the pointer as moved.
    ///
    /// The same goes for your own tile's and avatar's reactions button.
    pub fn sync_gallery_card(&mut self, call: &kumo_core::call::CallView) {
        let layout = self.gallery_layout_of(call);
        let before = std::mem::replace(&mut self.gallery_layout, layout);
        let in_call = |key: &String| call.tiles.iter().any(|t| t.in_call && t.key == *key);
        let hovered = self.card_hover.on.as_ref().map(|(k, _)| k);
        let gone = layout.is_some()
            && (self.map_card.as_ref().is_some_and(|k| !in_call(k))
                || hovered.is_some_and(|k| !in_call(k)));
        if before.is_some() != layout.is_some() || gone {
            self.close_card();
        } else if before != layout {
            self.card_hover.moved();
        }
        // On a reflow that keeps your tile in place this hides the button until the pointer
        // comes back; a moved tile would otherwise keep it with no pointer on it.
        if before != layout || self.build.on {
            self.own_tile_hovered = false;
            self.forget_own_hover();
        }
        if (before.is_some() != layout.is_some() || self.build.on)
            && self.map_menu == Some(MapMenu::OwnReactions)
        {
            self.map_menu = None;
        }
    }

    /// For when your avatar or its reactions button leaves from under the pointer without the
    /// canvas or the button's `mouse_area` saying so.
    pub fn forget_own_hover(&mut self) {
        self.own_avatar_hovered = false;
        self.own_react_hovered = false;
    }

    fn gallery_layout_of(&self, call: &kumo_core::call::CallView) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        if !self.gallery || call.phase != kumo_core::call::CallPhase::Joined || self.share_fills() {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let in_call = call.tiles.iter().filter(|t| t.in_call);
        for t in self.present.order(in_call, |t| t.key.as_str()) {
            (&t.key, self.present.is_pinned(&t.key)).hash(&mut h);
        }
        Some(h.finish())
    }

    /// The person under the pointer may get their card by resting there.
    pub fn card_may_open(&self) -> bool {
        let h = &self.card_hover;
        h.on.as_ref().is_some_and(|(id, _)| {
            self.map_card.as_ref() != Some(id)
                && (self.map_card.is_none() || h.opened)
                && !self.settings_dialog.value()
                // Your reactions picker sits where a card opens: none opens over it.
                && self.map_menu != Some(MapMenu::OwnReactions)
        })
    }

    /// The tick runs only while this holds: a card may open, or one may close.
    pub fn card_waiting(&self) -> bool {
        self.card_hover.left.is_some() || self.card_may_open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(key: &str) -> kumo_core::call::CallTile {
        kumo_core::call::CallTile {
            key: key.into(),
            participant_id: None,
            name: key.into(),
            avatar: String::new(),
            presence: kumo_core::desktop::Presence::Offline,
            is_local: false,
            in_call: true,
            mic_on: false,
            has_camera: false,
            has_screen: false,
            speaking: false,
        }
    }

    fn acme() -> Main {
        let space = SpaceRef {
            name: "acme".into(),
            uid: "u1".into(),
            display_name: "Acme".into(),
            guest: None,
        };
        Main::new(space, 0.5, None)
    }

    #[test]
    fn the_chat_field_is_the_shown_conversations() {
        let now = Instant::now();
        let mut m = acme();
        m.toggle_chat(now);
        assert_eq!(m.chat_field(), None, "no conversation: the sidebar alone");
        m.chat.open = Some("c".into());
        m.conversation.go_mut(true, now);
        assert_eq!(m.chat_field(), Some(m.chat.ids.composer.clone()));
        m.chat.edit = Some(crate::composer::InlineEdit::new(1, "x", |_| None));
        assert_eq!(m.chat_field(), Some(m.chat.ids.edit.clone()), "the edit");
        m.chat.edit = None;
        m.shortcuts_open = true;
        assert_eq!(m.chat_field(), None, "not under a dialog");
        m.shortcuts_open = false;
        m.chat.delete_confirm = Some(1);
        assert_eq!(m.chat_field(), None, "nor under the delete dialog");
        m.chat.delete_confirm = None;
        m.toggle_chat(now);
        assert_eq!(m.chat_field(), None, "closed");
    }

    #[test]
    fn the_chat_key_opens_the_chat_over_a_share_that_fills() {
        use crate::present::{ViewMode, Viewing};
        let now = Instant::now();
        let mut m = acme();
        m.toggle_chat(now);
        assert!(m.chat_panel.value(), "no share: the office's chat");
        m.toggle_chat(now);
        m.present.viewing = Some(Viewing {
            presenter: "p".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        });
        m.chat.open = Some("c".into());
        m.conversation.go_mut(true, now);
        m.gallery = true;
        for full in [false, true] {
            m.present.place.full_screen = full;
            let mode = m.view_mode();
            m.toggle_chat(now);
            assert!(m.present.place.chat, "{mode:?}: the chat over the share");
            assert!(!m.chat_panel.value(), "{mode:?}: the hidden one stays shut");
            assert_eq!(
                m.chat_field(),
                Some(m.chat.ids.composer.clone()),
                "{mode:?}"
            );
            m.toggle_chat(now);
            assert!(!m.present.place.chat, "{mode:?}: and closes again");
            assert_eq!(m.chat_field(), None, "{mode:?}: closed");
        }
        m.gallery = false;
        assert_eq!(m.view_mode(), ViewMode::Window);
        m.toggle_chat(now);
        assert!(
            m.chat_panel.value(),
            "a share in a window: the office's chat"
        );
        assert!(!m.present.place.chat);
        m.toggle_chat(now);
        // The Gallery outlives the share: with none, its cameras and the office's chat.
        m.present.viewing = None;
        m.gallery = true;
        m.toggle_chat(now);
        assert!(m.chat_panel.value(), "share ended: the office's chat");
        assert!(!m.present.place.chat);
    }

    #[test]
    fn a_conversation_opened_over_a_share_that_fills_shows_the_chat_over_it() {
        use crate::present::Viewing;
        let now = Instant::now();
        let mut m = acme();
        m.gallery = true;
        m.present.viewing = Some(Viewing {
            presenter: "amy".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        });
        m.chat.open = Some("c".into());
        m.show_conversation(now);
        assert!(
            m.present.place.chat,
            "the person card's Message, over the share"
        );
        assert_eq!(m.chat_field(), Some(m.chat.ids.composer.clone()));
        m.present.place.chat = false;
        m.gallery = false;
        m.show_conversation(now);
        assert!(
            !m.present.place.chat,
            "a share in a window: the office's chat"
        );
        assert!(m.chat_panel.value());
    }

    #[test]
    fn a_floor_chat_counts_what_came_in_while_it_was_not_on_screen() {
        use kumo_core::space::SessionChat::{Nearby, Private, Public};
        let now = Instant::now();
        let mut m = acme();
        m.session_open = true;
        m.conversation.go_mut(true, now);
        assert!(
            !m.session_line_arrived(Nearby, true),
            "the chat column is shut"
        );
        m.toggle_chat(now);
        assert_eq!(m.session_unread_of(false), 1);
        m.sync_session_seen(true);
        assert_eq!(m.session_unread_of(false), 0, "shown again: seen");

        assert!(m.session_line_arrived(Nearby, true), "on screen");
        assert!(
            !m.session_line_arrived(Public, true),
            "Nearby is the one open"
        );
        assert!(
            !m.session_line_arrived(Nearby, false),
            "the window is in the back"
        );
        m.shortcuts_open = true;
        assert!(!m.session_line_arrived(Nearby, true), "under a dialog");
        m.sync_session_seen(true);
        assert_eq!(m.session_unread_of(false), 2, "still under the dialog");
        m.shortcuts_open = false;
        m.sync_session_seen(false);
        assert_eq!(m.session_unread_of(false), 2, "nor while in the back");
        m.sync_session_seen(true);
        assert_eq!(m.session_unread_of(false), 0);
        assert_eq!(m.session_unread_of(true), 1);

        m.toggle_chat(now);
        m.session_line_arrived(Private, true);
        assert_eq!(
            m.session_unread_of(false),
            1,
            "a private line counts under Nearby"
        );
        m.session_public = true;
        m.toggle_chat(now);
        m.sync_session_seen(true);
        assert_eq!(m.session_unread, [0; 3], "and is seen in Public Chat too");
        assert!(
            m.session_line_arrived(Private, true),
            "shown in Public Chat"
        );
    }

    #[test]
    fn leaving_a_gallery_tile_late_keeps_the_hover_on_the_next_one() {
        let mut m = acme();
        m.hover(Some("b".into()));
        let since = m.card_hover.on.as_ref().map(|(_, at)| *at);
        m.hover(Some("b".into()));
        assert_eq!(
            m.card_hover.on.as_ref().map(|(_, at)| *at),
            since,
            "a move keeps the rest"
        );
        m.hover(Some("a".into()));
        m.unhover("b");
        assert_eq!(
            m.card_hover.on.as_ref().map(|(id, _)| id.as_str()),
            Some("a")
        );
    }

    #[test]
    fn a_gallery_a_share_opened_closes_with_it_unless_it_is_yours() {
        let sharing = |keys: &[&str]| kumo_core::call::CallView {
            phase: kumo_core::call::CallPhase::Joined,
            tiles: keys
                .iter()
                .map(|k| kumo_core::call::CallTile {
                    has_screen: true,
                    ..tile(k)
                })
                .collect(),
            ..kumo_core::call::CallView::idle()
        };
        let mut m = acme();
        m.gallery_for_share("a");
        assert!(m.gallery && m.gallery_auto);
        assert_eq!(m.share_view_closed("a", &sharing(&[])), None);
        assert!(!m.gallery && !m.gallery_auto, "the share ended");

        m.gallery_for_share("a");
        assert_eq!(m.share_view_closed("a", &sharing(&["a"])), None);
        assert!(!m.gallery, "closed by hand: back to the map");

        m.gallery_for_share("a");
        assert_eq!(
            m.share_view_closed("a", &sharing(&["c", "b"])),
            Some("b"),
            "a handoff gives the next share"
        );
        assert!(m.gallery && m.gallery_auto);

        let mut call = sharing(&["b", "c"]);
        call.tiles[0].is_local = true;
        call.tiles[1].in_call = false;
        assert_eq!(
            m.share_view_closed("a", &call),
            None,
            "yours or out of the call"
        );
        m.gallery_for_share("a");
        let mut call = sharing(&["b"]);
        call.phase = kumo_core::call::CallPhase::Idle;
        assert_eq!(m.share_view_closed("a", &call), None, "out of the call");
        m.gallery_for_share("a");
        let mut call = sharing(&["b"]);
        call.beyond.push(kumo_core::call::FarMedia {
            key: "a".into(),
            participant_id: String::new(),
            has_camera: false,
            has_screen: true,
        });
        assert_eq!(
            m.share_view_closed("a", &call),
            None,
            "a still shares, far off"
        );
        assert!(!m.gallery);

        m.gallery_for_share("a");
        m.escape_rest();
        assert!(!m.gallery && !m.gallery_auto);

        m.gallery = true;
        m.gallery_for_share("a");
        assert!(!m.gallery_auto, "opened by you");
        assert_eq!(m.share_view_closed("a", &sharing(&[])), None);
        assert!(m.gallery, "and it stays");
        assert_eq!(
            m.share_view_closed("a", &sharing(&["b"])),
            Some("b"),
            "with the next share"
        );
        assert_eq!(
            m.share_view_closed("b", &sharing(&["b"])),
            None,
            "closed by hand"
        );
        assert!(m.gallery);
        m.office.map.self_id = Some("me".into());
        assert_eq!(
            m.share_view_closed("me", &sharing(&["b"])),
            None,
            "your own share stopped"
        );
        assert!(m.gallery, "in your Gallery");

        m.gallery = false;
        m.gallery_for_share("me");
        assert!(m.gallery && m.gallery_auto, "your own share from the map");
        assert_eq!(m.share_view_closed("me", &sharing(&["b"])), None);
        assert!(!m.gallery && !m.gallery_auto, "back to the map");
    }

    #[test]
    fn a_share_is_watched_in_the_gallery_or_in_its_window_over_the_map() {
        use crate::present::{ViewMode, Viewing};
        let watch = |m: &mut Main, key: &str| {
            m.gallery_for_share(key);
            m.present.viewing = Some(Viewing {
                presenter: key.into(),
                frame: None,
                pointer_on: false,
                drawing: false,
                hover: None,
                gone_since: None,
            });
        };
        let mut m = acme();
        watch(&mut m, "a");
        assert!(
            m.gallery && m.gallery_auto,
            "from the map: the Gallery opens for it"
        );
        assert!(m.share_fills() && !m.faces_shown());
        assert_eq!(m.view_mode(), ViewMode::App);

        assert_eq!(m.choose_view_mode(ViewMode::Window), None);
        assert!(!m.gallery && !m.share_fills(), "its window over the map");
        assert_eq!(m.view_mode(), ViewMode::Window);
        m.present.viewing = None;
        watch(&mut m, "b");
        assert!(!m.gallery, "the next one too, as you last chose");

        assert_eq!(m.choose_view_mode(ViewMode::Screen), Some(true));
        assert!(m.gallery && m.gallery_auto && m.share_fills());
        assert_eq!(m.view_mode(), ViewMode::Screen);
        assert_eq!(m.choose_view_mode(ViewMode::App), Some(false));
        assert_eq!(m.choose_view_mode(ViewMode::App), None, "already so");
        watch(&mut m, "c");
        assert!(
            !m.gallery_auto,
            "another share chosen: the Gallery is yours"
        );

        let mut m = acme();
        assert_eq!(
            m.choose_view_mode(ViewMode::Screen),
            None,
            "no share, no Gallery: nothing to fill the screen with"
        );
        m.gallery = true;
        assert!(m.faces_shown());
        assert_eq!(
            m.choose_view_mode(ViewMode::Screen),
            Some(true),
            "the Gallery's cameras full screen"
        );
        assert_eq!(m.choose_view_mode(ViewMode::Window), None);
        assert!(m.gallery, "no share to put in a window");
        watch(&mut m, "a");
        assert!(
            !m.gallery_auto,
            "opened in your Gallery: it stays when the share goes"
        );
        assert_eq!(m.view_mode(), ViewMode::Screen, "still full screen");
    }

    #[test]
    fn the_docks_gallery_moves_the_share_watched_in_and_out_of_it() {
        let mut m = acme();
        assert!(m.toggle_gallery(), "opened with no share: one nearby comes");
        assert!(m.gallery && !m.gallery_auto);
        assert!(!m.toggle_gallery());
        m.gallery_for_share("a");
        m.present.viewing = Some(crate::present::Viewing {
            presenter: "a".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        });
        assert!(m.gallery_auto);
        assert!(!m.toggle_gallery());
        assert!(
            !m.gallery && m.present.place.window,
            "into its window, and the next"
        );
        assert!(!m.toggle_gallery());
        assert!(m.share_fills() && !m.gallery_auto && !m.present.place.window);
    }

    #[test]
    fn a_share_starting_nearby_opens_in_gallery_whatever_the_setting() {
        let mut m = acme();
        assert!(!m.opens_started_shares(false), "the map: as set");
        assert!(m.opens_started_shares(true));
        m.gallery = true;
        assert!(m.opens_started_shares(false), "Gallery: always");
    }

    #[test]
    fn your_reactions_button_and_picker_go_when_the_gallery_comes_or_goes() {
        let call = kumo_core::call::CallView {
            phase: kumo_core::call::CallPhase::Joined,
            tiles: vec![tile("a"), tile("b")],
            ..kumo_core::call::CallView::idle()
        };
        let mut m = acme();
        m.sync_gallery_card(&call);
        m.own_avatar_hovered = true;
        m.own_react_hovered = true;
        m.map_menu = Some(MapMenu::OwnReactions);
        m.sync_gallery_card(&call);
        assert!(
            m.own_avatar_hovered && m.own_react_hovered,
            "nothing changed"
        );
        m.gallery = true;
        m.sync_gallery_card(&call);
        assert!(!m.own_avatar_hovered && !m.own_react_hovered);
        assert_eq!(m.map_menu, None, "the map's picker went with the map");
        m.own_tile_hovered = true;
        m.map_menu = Some(MapMenu::OwnReactions);
        m.present.pinned.push("b".into());
        m.sync_gallery_card(&call);
        assert!(!m.own_tile_hovered, "the tiles moved under the pointer");
        assert_eq!(
            m.map_menu,
            Some(MapMenu::OwnReactions),
            "the picker follows the tile"
        );
    }

    #[test]
    fn the_card_closes_when_the_gallery_comes_goes_or_loses_its_person() {
        let mut call = kumo_core::call::CallView {
            phase: kumo_core::call::CallPhase::Joined,
            tiles: vec![tile("a"), tile("b")],
            ..kumo_core::call::CallView::idle()
        };
        let mut m = acme();
        m.map_card = Some("a".into());
        m.sync_gallery_card(&call);
        assert_eq!(m.map_card.as_deref(), Some("a"), "the map, unchanged");
        m.gallery = true;
        m.sync_gallery_card(&call);
        assert_eq!(m.map_card, None, "the Gallery came");
        m.map_card = Some("a".into());
        m.sync_gallery_card(&call);
        assert_eq!(m.map_card.as_deref(), Some("a"), "a is in the call");
        call.tiles.retain(|t| t.key != "a");
        m.sync_gallery_card(&call);
        assert_eq!(m.map_card, None, "a left the call");
        m.hover(Some("b".into()));
        m.map_card = Some("b".into());
        m.card_hover.opened = true;
        m.present.pinned.push("b".into());
        m.sync_gallery_card(&call);
        assert!(
            m.card_hover.on.is_none(),
            "b's tile moved from under the pointer"
        );
        assert!(m.card_hover.left.is_some(), "so its card starts to go");
        m.hover(Some("b".into()));
        call.phase = kumo_core::call::CallPhase::Idle;
        m.sync_gallery_card(&call);
        assert!(
            m.card_hover.on.is_none(),
            "the call ended under the Gallery"
        );
    }

    #[test]
    fn a_click_outside_or_escape_closes_every_popover() {
        let space = SpaceRef {
            name: "acme".into(),
            uid: "u1".into(),
            display_name: "Acme".into(),
            guest: None,
        };
        let mut m = Main::new(space, 0.5, None);
        assert!(!m.map_popover_open());
        let now = Instant::now();
        for open in [
            |m: &mut Main, _| m.map_menu = Some(MapMenu::Reactions),
            |m: &mut Main, _| m.map_menu = Some(MapMenu::Floors),
            |m: &mut Main, _| m.map_menu = Some(MapMenu::OwnReactions),
            |m: &mut Main, _| m.map_menu = Some(MapMenu::Notifications),
            |m: &mut Main, _| m.share_picker = Some(Vec::new()),
            |m: &mut Main, now| {
                m.status_anchor = Anchor::Dock;
                m.status_menu.go_mut(true, now);
            },
        ] as [fn(&mut Main, Instant); 6]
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
}
