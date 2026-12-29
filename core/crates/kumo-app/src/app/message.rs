//! Everything the app reacts to.

use std::path::PathBuf;

use web_time::Instant;

use iced::keyboard;
use iced::widget::text_editor;
use iced::window;
use kumo_core::chat::Attachment;
use kumo_core::ws::Availability;

use super::{Anchor, MapMenu, PromptChoice, Section};
use crate::backend::Event;
use crate::chat_state::Pane;
use crate::composer;
use crate::images::{Key as ImageKey, Loaded};
use crate::settings::SpaceRef;
use crate::sound::Sound;
use crate::ui::map::MapEvent;

#[derive(Debug, Clone)]
pub enum Message {
    Backend(Event),
    /// The tray, a second launch or a `kumospace://` link (see `desktop`).
    Desktop(crate::desktop::DesktopEvent),
    /// `kumo-cli desktop device-set`: the device list was read; the names are checked against it.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    ControlDevices(
        crate::desktop::ControlCall,
        Option<String>,
        Option<String>,
        (Vec<String>, Vec<String>),
    ),
    /// `kumo-cli desktop settings set … camera_background=picture`: the stored picture was read.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    ControlSettings(
        crate::desktop::ControlCall,
        Vec<kumo_core::desktop::control::KeyValue>,
        Result<std::sync::Arc<image::RgbaImage>, String>,
    ),
    WindowOpened(window::Id),
    CloseRequested(window::Id),
    IdleCheck,
    IdleRead(Option<u64>),
    IdleMinutes(u32),
    NoticeSeconds(u32),
    ChatTextSize(u32),
    EmojiPickerSize(u32),
    /// The system refuses Kumo's notifications (asked on turning them on).
    NotificationsDenied(bool),
    /// Looks for a newer Kumo; `true` when the user asked (a failure is then shown).
    UpdateCheck(bool),
    UpdateChecked {
        clicked: bool,
        before: crate::updater::UpdateState,
        result: Result<String, String>,
    },
    UpdateInstall,
    UpdateProgress(u8),
    UpdateInstalled(Result<(), String>),
    CopyText(String),
    /// Profile, calendar and space administration.
    Account(crate::account::Msg),
    Present(crate::present::Msg),
    Inbox(crate::inbox::Msg),
    /// The invite link typed on the sign-in or spaces screen.
    InviteLink(String),
    GuestName(String),
    JoinInvite,
    InviteResolved(Result<SpaceRef, String>),
    /// Build mode and interactive furniture.
    Build(crate::build::Msg),
    ImageLoaded(ImageKey, Result<Loaded, String>),
    /// A furniture sound's file is kept (its link, then the file). The browser fetches none.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    AudioFetched(String, Result<PathBuf, String>),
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
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    BetterKumoSeen(bool),
    BetterKumoGone,
    ToggleStartAtLogin,
    ToggleMic,
    /// macOS's answer to the microphone prompt asked as `ask` (see `App::mic_asking`).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MicAllowed(u64, bool),
    MicOff,
    VideoTick,
    /// A while after the last camera picture: only redraws (see `App::update`).
    VideoGone,
    /// Mutes (true) or unmutes the Broadcasts.
    BroadcastMute(bool),
    /// "Try again" on a Broadcast that could not be played (its viewer key).
    BroadcastRetry(String),
    BroadcastDrag(crate::ui::broadcast::DragMsg),
    ToggleGallery,
    MicDevice(String),
    SpeakerDevice(String),
    OwnCamera(crate::settings::OwnCamera),
    /// The microphones and speakers, read off the UI thread when Settings opens.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    AudioDevices(Vec<String>, Vec<String>),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Cameras(Vec<String>),
    CameraDevice(String),
    ToggleDeviceMenu(crate::app::DeviceMenu),
    ToggleCamera,
    ToggleScreenShare,
    /// Shares this screen or window (`None`: the system's picker).
    ShareScreen(Option<crate::calls::ShareSource>),
    /// The resolution your screen is shared at, now and from now on.
    ScreenQuality(crate::settings::ScreenQuality),
    CloseSharePicker,
    /// Mutes someone's microphone (census key; members and up).
    MuteParticipant(String),
    /// Settings → Recordings (where Meetings are).
    OpenRelaySettings,
    #[cfg(not(target_arch = "wasm32"))]
    RelayPane(Box<crate::relay_pane::Msg>),
    Look(crate::look::Edit),
    /// The avatar look stopped changing: a slider was let go (`None`), or the edit numbered
    /// so was the last for a moment.
    LookSettled(Option<u64>),
    /// Opens or closes the name font list (Settings → Avatars).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    FontPicker(bool),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    FontQuery(String),
    /// Settings → Chat: choose the quick reaction in this slot, or stop choosing (`None`).
    EditQuickReaction(Option<usize>),
    QuickReactionQuery(String),
    QuickReactionGroup(usize),
    /// Saved at once; closes the picker.
    SetQuickReaction(usize, String),
    ResetQuickReactions,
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
    /// Cmd/Ctrl+Shift+C, in any state: the window pressed in, and whether no field took it.
    ChatKey(iced::window::Id, bool),
    CloseConversation,
    OpenSettings,
    /// Settings, on This computer, scrolled to Updates.
    ShowUpdates,
    CloseSettings,
    /// The layer Escape closes, and whether the press is a key repeat.
    EscapeKey(super::keys::Escape, bool),
    /// A widget's own Escape binding: the same press then closes nothing else.
    ByEscape(Box<Message>),
    /// The setup guide (`onboarding`), in the settings dialog.
    OpenGuide,
    GuideStep(crate::onboarding::Step),
    /// The guide's last Continue: it closes and does not open by itself again.
    FinishGuide,
    /// A page picked in Settings' sidebar.
    SettingsPage(crate::settings_page::Page),
    /// The settings dialog's title (to move it) or an edge (to resize it) pressed, and where.
    SettingsGrab(crate::settings_page::Grip, iced::Point),
    /// The pointer while the dialog is dragged, in window coordinates.
    SettingsDrag(iced::Point),
    /// The drag's end: the button released, the pointer out of the window or the window unfocused.
    SettingsRelease,
    /// A double-click on the title: back to the default size in the middle.
    SettingsResetFrame,
    /// Settings' search changed.
    SettingsQuery(String),
    /// `/` in Settings: the cursor goes to its search.
    FocusSettingsSearch,
    /// A letter typed while Settings is open (to find `others_privacy::SECRET`).
    SettingsTyped(char),
    RebindPeople(bool),
    SetPeopleKey(char),
    ToggleMapMenu(MapMenu),
    Key(keyboard::Event),
    Resized(window::Id, iced::Size),
    /// The main window's mode, read back after it resized or left full screen.
    WindowMode(window::Mode),
    Unfocused(window::Id),
    Focused(window::Id),
    /// Opens or closes the call's pop-out window.
    TogglePip,
    /// Brings the main window to the front (from the pop-out).
    ShowWindow,
    Frame(Instant),
    Tick,
    /// The window is alive (see `hang_watch`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Heartbeat,
    /// The main window's content view (macOS), once it opened.
    MainView(window::Id, Option<usize>),
    /// `KUMO_TRAY_CYCLE`: the window goes to the tray, or comes back from it (a memory test).
    TrayCycle,
    /// A click on a toast: closes it and runs its action.
    DismissToast(u64),
    /// The toast's ×: closes it without its action.
    CloseToast(u64),
    Card(crate::cards::Msg),
    OpenUrl(String),
    /// A chat video, full screen in the system's player (`url` authorized).
    PlayVideo {
        url: String,
        name: String,
        ext: &'static str,
    },
    /// A video downloaded for the system's player, or why not (then it opens in the browser).
    #[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
    VideoFile(Result<std::path::PathBuf, String>, String),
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
    /// The order of the sidebar's direct messages.
    SortSidebar(crate::settings::SidebarSort),
    /// Opens or closes the sidebar's sort menu.
    ToggleSortMenu,
    SetStatus(Availability),
    StatusNote(String),
    /// Enter in the status menu's message: saves it with the current status.
    StatusMenuSave,
    /// A status set from a shortcut (`note`: then the message input opens) or the tray and
    /// phones: it comes back with its own status message.
    QuickStatus {
        availability: Availability,
        note: bool,
    },
    StatusNoteInput(String),
    /// The status message's typing paused: saved if no key came since edit `n`.
    StatusTyped(u64),
    StatusNoteSave,
    /// Sets the shortcut card's message and saves it with that status (its pin, ⌘/Ctrl+S).
    StatusNoteKeep,
    StatusNoteClose,
    /// Index into [`crate::status_note::picks`].
    StatusNotePick(usize),
    /// Shows or hides the status menu's "Save as" choices.
    ToggleSaveAs,
    /// Saves the status menu's message with the status set now (its pin).
    SaveCurrentStatus,
    /// Saves the status menu's message, with this availability or text only.
    SaveStatus(Option<Availability>),
    ApplySavedStatus(usize),
    RemoveSavedStatus(usize),
    ToggleSavedStatuses,
    /// A saved status's handle pressed: dragging starts.
    SavedDragStart(usize),
    /// The drag is over the saved status at this index: the dragged one moves there.
    SavedDragOver(usize),
    SavedDragEnd,
    EditSavedStatus(usize),
    SavedEditInput(String),
    /// The edited saved status's availability (none: text only).
    SavedEditAvailability(Option<Availability>),
    SavedEditSave,
    SavedEditCancel,
    Emote(String),
    /// The pointer entered (`true`) or left your own Gallery tile.
    OwnTileHover(bool),
    /// The pointer entered (`true`) or left the reactions button beside your map avatar.
    OwnReactHover(bool),
    PersonCard(crate::person_card::Msg),
    EmoteQuery(String),
    EmoteGroup(usize),
    /// A click outside the open popover.
    CloseMenus,
    SessionDraft(iced::widget::text_editor::Action),
    SessionStep(crate::undo::Step),
    /// Public Chat (`true`) or Nearby Chat in the conversation pane.
    OpenSession(bool),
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
    /// The Map window (`M`).
    ToggleMiniMap,
    /// Settings → Office: the picture behind the Floor.
    Backdrop(crate::backdrop::Msg),
    /// Settings → Calls: what is behind you on your camera.
    CameraBackground(crate::camera_background::Msg),
    ToggleShortcuts,
    // Chat
    ChatQuery(String),
    OpenChannel(String),
    /// A message from one of Kumo's windows: a conversation's own window handles it with its
    /// conversation (see `App::with_pane`), the others as any message.
    Window(window::Id, Box<Message>),
    /// Opens a conversation in a window of its own (or brings its window forward).
    PopOut(String),
    /// From a conversation's own window: back beside the map, and the window closes.
    DockPopout,
    /// A right click on a conversation in the sidebar opens its menu (`None` closes it).
    RowMenu(Option<String>),
    /// A conversation's unread messages are read, from its right-click menu.
    MarkRead(String),
    MarkedRead(Result<(), String>),
    /// A right click on an attachment in a message opens its menu (`None` closes it).
    AttachmentMenu(Option<String>),
    /// Copy or Download, from an attachment's menu.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Attachment(crate::attachment::Action, crate::attachment::File),
    /// What Copy or Download did.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    AttachmentDone(
        crate::attachment::Action,
        Result<crate::attachment::Done, String>,
    ),
    /// A downloaded file, shown in Finder (a click on its toast).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    RevealFile(std::path::PathBuf),
    /// A conversation's draft is thrown away (its menu in the sidebar).
    DiscardDraft(String),
    /// Typing stopped in a composer: its draft is saved, if this is its latest edit.
    DraftAutosave(u64),
    DirectOpened(Result<String, String>),
    Compose(text_editor::Action),
    /// Cmd/Ctrl+Z or its redo in a one-line field.
    FieldStep(crate::undo::Field, crate::undo::Step),
    ComposeStep(crate::undo::Step),
    /// Picks the n-th `@mention` suggestion.
    MentionPick(usize),
    /// Moves the highlighted suggestion up (-1) or down (+1).
    MentionMove(i32),
    MentionDismiss,
    ToggleEmoji,
    /// A click in the composer's text area, around the field.
    FocusComposer,
    /// The Broadcast window's − (false) or + (true).
    BroadcastZoom(bool),
    /// The next frame of the GIFs on screen.
    GifTick,
    /// The next of the typing dots; forgets typists gone quiet.
    TypingTick,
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
    /// The composer's paperclip: choose files to attach.
    AttachFiles,
    FilesPicked(Result<Vec<PathBuf>, String>),
    FileLoaded(Result<Attachment, String>),
    RemoveFile(usize),
    PreviewSound(Sound),
    /// Settings → Sounds: what a sound plays.
    ChooseSound(Sound, crate::ui::settings::SoundSource),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    SoundFilePicked(Sound, Result<Option<PathBuf>, String>),
    SoundVolume(u8),
    SoundVolumeSet(u8),
    SoundDevice(crate::ui::settings::Speakers),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    SoundDevices(Vec<crate::sound::OutputDevice>),
    /// The speakers list opened: devices plugged in since Settings opened show too.
    ReadSoundDevices,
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
    ThreadDraft(iced::widget::text_editor::Action),
    ThreadStep(crate::undo::Step),
    SendThread,
    React(i64, String),
    /// The pointer entered a message's row.
    Hover(i64),
    /// The pointer left a message's row.
    Unhover(i64),
    /// The pointer entered (`true`) or left a message's hover toolbar.
    ToolbarHover(i64, bool),
    /// Edit a message where it is: start, type, save (Enter), cancel (Escape).
    Edit(i64),
    EditAction(text_editor::Action),
    EditStep(crate::undo::Step),
    SaveEdit,
    CancelEdit,
    Delete(i64),
    /// Asks before deleting a message (it cannot be undone); `Delete` once confirmed.
    AskDelete(i64),
    CancelDelete,
    /// A picture link (authorized when it is a chat file).
    OpenPhoto(String),
    ClosePhoto,
    /// The viewer goes to the conversation's previous (−1) or next (+1) picture or video.
    PhotoStep(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKey {
    Messages,
    Mentions,
    Reactions,
    Nudges,
    FloorEntries,
    SystemNotifications,
    Names,
    RoomNames,
    Calls,
    CloseToTray,
    MonochromeTrayIcon,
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
    SoundRangeMine,
    SoundRecording,
    SoundEffects,
    AmbientSounds,
    Broadcasts,
    StopShareWithView,
    OpenNearbyScreens,
    SharpenScreens,
    MirrorVideos,
    PrivacyAway,
    PrivacyFocusing,
    PrivacyDoors,
    PrivacyOutside,
    PrivacyBroadcastsAway,
    PrivacyBroadcastsFocusing,
}

impl Message {
    /// A widget's own Escape binding: wrapped only for the presses `keys::escape_pressed` sees
    /// too, as only those clear the flag again.
    pub fn by_escape(modifiers: keyboard::Modifiers, msg: Message) -> Message {
        if super::keys::plain_escape(modifiers) {
            Message::ByEscape(Box::new(msg))
        } else {
            msg
        }
    }
}
