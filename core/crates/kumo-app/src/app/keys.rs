//! The keyboard: walking and the single-key shortcuts.

use web_time::Instant;

use iced::Task;
use iced::keyboard::{self, Key, key::Named};
use kumo_core::ClientOp;
use kumo_core::ws::{Availability, Command, Direction};

use super::{App, Main, MapMenu, Message, Screen};

impl App {
    pub(super) fn on_key(&mut self, event: keyboard::Event) -> Task<Message> {
        // A conversation's window: no walking or shortcuts there; Escape closes its pickers
        // (or the picture over it).
        if let Some(id) = self.active_popout
            && self.focused
        {
            if let keyboard::Event::KeyPressed { key, modifiers, .. } = &event
                && !modifiers.command()
                && !modifiers.alt()
                && matches!(&self.screen, Screen::Main(m) if m.photo_window == Some(id))
                && let Some(by) = photo_step(key)
            {
                return self.update(Message::PhotoStep(by));
            }
            if let keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            } = event
            {
                if matches!(&self.screen, Screen::Main(m) if m.photo_window == Some(id)) {
                    return self.update(Message::ClosePhoto);
                }
                self.with_pane(id, |app| {
                    if let Screen::Main(m) = &mut app.screen {
                        let c = &mut m.chat;
                        c.reaction_picker = None;
                        c.composer.emoji_open = false;
                        c.composer.gifs.open = false;
                        c.delete_confirm = None;
                        c.edit = None;
                        if let Some((line, at, _)) = c.composer.mention_query() {
                            c.composer.dismissed = Some((line, at));
                        }
                    }
                });
            }
            return Task::none();
        }
        let free = matches!(&self.screen, Screen::Main(m) if !m.settings_dialog.value() && m.password.is_none() && (m.photo_open.is_none() || m.photo_window.is_some()) && m.chat.delete_confirm.is_none());
        if free
            && let keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                repeat,
                ..
            } = &event
            && let Screen::Main(m) = &self.screen
            && m.build.on
            && let Some(msg) = build_key(
                m,
                self.settings.keyboard_shortcuts,
                key,
                *physical_key,
                *modifiers,
            )
        {
            // Held keys do not repeat (each step is a request), nor fall through to walking.
            if *repeat {
                return Task::none();
            }
            // Up, Down and Cmd/Ctrl+letters reach here from a focused field too.
            return crate::ui::undoable::any_focused().then(move |typing| {
                if typing {
                    Task::none()
                } else {
                    Task::done(Message::Build(msg.clone()))
                }
            });
        }
        if free
            && self.settings.keyboard_shortcuts
            && let keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                repeat,
                ..
            } = &event
            && !modifiers.command()
            && !modifiers.alt()
        {
            if matches!(&self.screen, Screen::Main(m) if people_key(m, self.settings.people_key, key, *physical_key))
            {
                // Held down, it would flicker the panel or fall through to the letter's shortcut.
                return if *repeat {
                    Task::none()
                } else {
                    self.update(crate::present::Msg::People.into())
                };
            }
            // By the key's place too, so the letters work in a Cyrillic layout.
            if let Some(msg) = shortcut(key).or_else(|| {
                key.to_latin(*physical_key)
                    .and_then(|c| shortcut(&Key::Character(c.to_string().into())))
            }) {
                // Held down, a toggle would flicker; only the zoom repeats.
                if *repeat && !matches!(msg, Message::ZoomBy(_)) {
                    return Task::none();
                }
                // Only the key: the Chat button leaves the keys to walking.
                if matches!(msg, Message::ToggleChat) {
                    return self.chat_key(true);
                }
                return self.update(msg);
            }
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
                // Nothing under the picture reacts: a walk would happen unseen.
                if m.photo_open.is_some() && m.photo_window.is_none() {
                    return match photo_step(&key) {
                        Some(by) => self.update(Message::PhotoStep(by)),
                        None => Task::none(),
                    };
                }
                if let Some(id) = m.chat.delete_confirm {
                    if key == Key::Named(Named::Enter) && !modifiers.shift() {
                        return self.update(Message::Delete(id));
                    }
                    return Task::none();
                }
                // Over the window or the screen: the arrows go from one presentation to another.
                if m.share_fills() {
                    return match key.as_ref() {
                        Key::Named(Named::ArrowRight) => {
                            self.update(crate::present::Msg::Switch(true).into())
                        }
                        Key::Named(Named::ArrowLeft) => {
                            self.update(crate::present::Msg::Switch(false).into())
                        }
                        _ => Task::none(),
                    };
                }
                if let Some(d) = direction(&key)
                    && m.keys_down.insert(d)
                {
                    m.moved_by_user();
                    m.follow();
                    m.walk_target = None;
                    m.close_card();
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

    /// `focus`: false when a field had the press, whose cursor stays, or another window did
    /// (a conversation's, the call's): it keeps the keyboard.
    pub(super) fn chat_key(&mut self, focus: bool) -> Task<Message> {
        let task = self.update(Message::ToggleChat);
        if focus
            && let Screen::Main(m) = &self.screen
            && let Some(id) = m.chat_field()
        {
            return Task::batch([task, iced::widget::operation::focus(id)]);
        }
        task
    }
}

/// Checked before `shortcut()`: while a presentation fills, its letter beats that letter's
/// shortcut, which acts on what the presentation hides.
fn people_key(
    m: &super::state::Main,
    people_key: char,
    key: &Key,
    physical_key: keyboard::key::Physical,
) -> bool {
    m.share_fills()
        && key
            .to_latin(physical_key)
            .is_some_and(|c| c.eq_ignore_ascii_case(&people_key))
}

/// While Settings → Office waits for People's key: a letter no field took, so typing in the
/// search never rebinds it.
pub(super) fn people_key_typed(
    event: iced::Event,
    status: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) if status == iced::event::Status::Ignored
            && !modifiers.command()
            && !modifiers.control()
            && !modifiers.alt() =>
        {
            key.to_latin(physical_key)
                .filter(char::is_ascii_alphabetic)
                .map(Message::SetPeopleKey)
        }
        _ => None,
    }
}

/// Topmost first, in the order `ui::shell_layers` draws the layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Escape {
    Photo,
    Delete,
    Password,
    Shortcuts,
    Crop,
    QuickReaction,
    Rebind,
    ThemeEditor,
    Settings,
    PresentScreen,
    PresentChat,
    RowMenu,
    AttachmentMenu,
    SavedEdit,
    StatusNote,
    Rest,
}

impl Escape {
    /// Computed when subscriptions are built, before any widget sees the key; `None` defers to
    /// a widget that handles Escape itself (the font popup).
    pub(super) fn of(
        m: &super::state::Main,
        font_picker: bool,
        quick_reaction: bool,
        rebinding: bool,
        theme_editor: bool,
    ) -> Option<Self> {
        // A context menu floats over everything; its popup also closes it on this press, and the
        // target of its own keeps the press from reaching what is under it.
        Some(if m.row_menu.is_some() {
            Self::RowMenu
        } else if m.attachment_menu.is_some() {
            Self::AttachmentMenu
        } else if m.photo_open.is_some() && m.photo_window.is_none() {
            Self::Photo
        } else if m.chat.delete_confirm.is_some() {
            Self::Delete
        } else if m.password.is_some() {
            Self::Password
        } else if m.shortcuts_open {
            Self::Shortcuts
        } else if m.account.crop.is_some() {
            Self::Crop
        } else if m.settings_dialog.value() {
            if font_picker {
                return None;
            }
            if quick_reaction {
                Self::QuickReaction
            } else if rebinding {
                Self::Rebind
            } else if theme_editor {
                Self::ThemeEditor
            } else {
                Self::Settings
            }
        } else if m.gallery && m.present.place.full_screen {
            Self::PresentScreen
        } else if m.share_fills() {
            if m.present.place.chat {
                Self::PresentChat
            } else {
                Self::Rest
            }
        } else if m.saved_edit.is_some() {
            Self::SavedEdit
        } else if m.status_note.is_some() {
            Self::StatusNote
        } else {
            Self::Rest
        })
    }

    /// Drawn over everything else, so a binding of a field under it would act unseen.
    fn covers(self) -> bool {
        matches!(
            self,
            Self::Photo
                | Self::Delete
                | Self::Password
                | Self::Shortcuts
                | Self::Crop
                | Self::QuickReaction
                | Self::Rebind
                | Self::ThemeEditor
                | Self::Settings
        )
    }

    fn message(self) -> Option<Message> {
        use crate::present::{Msg, ViewMode};
        Some(match self {
            Self::Crop => Message::Account(crate::account::Msg::CropCancel),
            Self::QuickReaction => Message::EditQuickReaction(None),
            Self::Rebind => Message::RebindPeople(false),
            Self::ThemeEditor => Message::CancelTheme,
            Self::Settings => Message::CloseSettings,
            Self::Photo => Message::ClosePhoto,
            Self::Password => Message::CancelPassword,
            Self::Delete => Message::CancelDelete,
            Self::Shortcuts => Message::ToggleShortcuts,
            Self::PresentScreen => Msg::Mode(ViewMode::App).into(),
            Self::PresentChat => Msg::Chat.into(),
            Self::RowMenu => Message::RowMenu(None),
            Self::AttachmentMenu => Message::AttachmentMenu(None),
            Self::SavedEdit => Message::SavedEditCancel,
            Self::StatusNote => Message::StatusNoteClose,
            Self::Rest => return None,
        })
    }
}

/// Any status: a focused field captures Escape only to unfocus itself, which would cost a
/// second press. Yields whether the press is a key repeat.
pub(super) fn escape_pressed(
    event: iced::Event,
    _: iced::event::Status,
    _: iced::window::Id,
) -> Option<bool> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            modifiers,
            repeat,
            ..
        }) if plain_escape(modifiers) => Some(repeat),
        _ => None,
    }
}

pub(super) fn plain_escape(modifiers: keyboard::Modifiers) -> bool {
    !modifiers.command() && !modifiers.alt()
}

impl App {
    pub(super) fn escape_target(&self) -> Option<Escape> {
        let Screen::Main(m) = &self.screen else {
            return None;
        };
        // A conversation's own window has its Escape in `on_key`.
        if self.active_popout.is_some() && self.focused {
            return None;
        }
        // A draft the editor holds while another page or a search is shown is not on screen.
        let editing_theme = self.theme_editor.is_some()
            && m.settings_page == crate::settings_page::Page::Appearance
            && m.settings_query.is_empty();
        Escape::of(
            m,
            self.font_picker.is_some(),
            self.quick_reaction_edit.is_some(),
            self.rebinding_people,
            editing_theme,
        )
    }

    /// A widget's own Escape binding, applied before the same press's [`Escape`]. Under a
    /// layer it would act unseen (cancelling a hidden draft), so it is dropped there.
    pub(super) fn by_escape(&mut self, msg: Message) -> Task<Message> {
        if self.active_popout.is_some() && self.focused {
            return self.update(msg);
        }
        // With no target there is no subscription to clear the flag with this press.
        if self.escape_target().is_none_or(Escape::covers) {
            return Task::none();
        }
        self.escape_taken = true;
        self.update(msg)
    }

    pub(super) fn on_escape(&mut self, target: Escape, repeat: bool) -> Task<Message> {
        // Repeats come here only to clear a flag a binding set on them; held down, Escape would
        // otherwise close one layer after another.
        if std::mem::take(&mut self.escape_taken) || repeat {
            return Task::none();
        }
        // A name typed in Recordings is put back first, as on the Relay's page; only while it is
        // on screen (a search draws its results instead).
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(target, Escape::Settings)
            && self.recordings_shown()
            && matches!(&self.screen, Screen::Main(m) if m.settings_query.trim().is_empty())
            && self.relay_pane.editing_name()
        {
            return self.on_relay_pane(crate::relay_pane::Msg::RevertName);
        }
        if let Some(msg) = target.message() {
            return self.update(msg);
        }
        if let Screen::Main(m) = &mut self.screen {
            m.escape_rest();
        }
        self.sync_full_screen()
    }
}

impl super::state::Main {
    pub(super) fn escape_rest(&mut self) {
        let m = self;
        // Your own picker and the notifications close alone, leaving the Gallery open.
        if matches!(
            m.map_menu,
            Some(super::state::MapMenu::OwnReactions | super::state::MapMenu::Notifications)
        ) {
            m.map_menu = None;
            return;
        }
        // A share in the Gallery is closed by its own button: Escape keeps it.
        let gallery = m.gallery && m.present.viewing.is_none();
        let open = m.selected_person.is_some()
            || m.shown.is_some()
            || gallery
            || m.map_card.is_some()
            || m.map_popover_open()
            || m.status_open()
            || m.sort_menu
            || m.build.sound.is_some()
            || m.chat.reaction_picker.is_some()
            || m.chat.composer.emoji_open
            || m.chat.composer.gifs.open;
        if open {
            m.selected_person = None;
            m.shown = None;
            if gallery {
                m.gallery = false;
                m.gallery_auto = false;
            }
            m.close_card();
            m.close_menus(Instant::now());
            m.chat.reaction_picker = None;
            m.chat.composer.emoji_open = false;
            m.chat.composer.gifs.open = false;
        } else if m.build.tool.is_some() {
            m.build.tool = None;
        } else if m.build.on {
            m.build.selected = None;
            m.build.selected_zone = None;
        }
    }
}

/// Cmd+, (Ctrl+, elsewhere) opens Settings from anywhere, a text field with the keyboard
/// included, as in every Mac app; by the key's place, whatever the layout.
pub(super) fn settings_shortcut(
    event: iced::Event,
    status: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) if opens_settings(&key, physical_key, modifiers) => Some(Message::OpenSettings),
        // `/` (not typed into a field) puts the cursor in Settings' search while it is open.
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if status == iced::event::Status::Ignored
                && modifiers.is_empty()
                && key == Key::Character("/".into()) =>
        {
            Some(Message::FocusSettingsSearch)
        }
        _ => None,
    }
}

/// Any status, and none of `on_key`'s gates: a focused field, a dialog or the single-key
/// setting cannot stop it.
pub(super) fn chat_shortcut(
    event: iced::Event,
    status: iced::event::Status,
    window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            repeat: false,
            ..
        }) if toggles_chat(&key, physical_key, modifiers) => Some(Message::ChatKey(
            window,
            status == iced::event::Status::Ignored,
        )),
        _ => None,
    }
}

fn toggles_chat(
    key: &Key,
    physical_key: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
) -> bool {
    modifiers.command()
        && modifiers.shift()
        && !modifiers.alt()
        && key
            .to_latin(physical_key)
            .is_some_and(|c| c.eq_ignore_ascii_case(&'c'))
}

/// A letter typed while Settings is open, in a text field or not; `to_latin` so a Cyrillic
/// layout types the secret too.
pub(super) fn settings_typed(
    event: iced::Event,
    _: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) if !modifiers.command() && !modifiers.control() && !modifiers.alt() => key
            .to_latin(physical_key)
            .filter(char::is_ascii_alphabetic)
            .map(Message::SettingsTyped),
        _ => None,
    }
}

fn opens_settings(
    key: &Key,
    physical_key: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
) -> bool {
    modifiers.command()
        && !modifiers.shift()
        && !modifiers.alt()
        && (key.to_latin(physical_key) == Some(',')
            || physical_key == keyboard::key::Physical::Code(keyboard::key::Code::Comma))
}

/// Whatever the event status: the focused text field sees the press too.
pub(super) fn status_pick(
    event: iced::Event,
    _: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    let iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        repeat: false,
        ..
    }) = event
    else {
        return None;
    };
    if modifiers != keyboard::Modifiers::COMMAND {
        return None;
    }
    if key.to_latin(physical_key) == Some('s') {
        return Some(Message::StatusNoteKeep);
    }
    pick_digit(&key, physical_key).map(|d| Message::StatusNotePick(d - 1))
}

/// 1…9 by the character, else by the key's place (a layout whose digit row types others).
fn pick_digit(key: &Key, physical_key: keyboard::key::Physical) -> Option<usize> {
    use keyboard::key::{Code, Physical};
    let typed = match key.as_ref() {
        Key::Character(c) => c.parse::<usize>().ok(),
        _ => None,
    };
    let placed = match physical_key {
        Physical::Code(code) => [
            Code::Digit1,
            Code::Digit2,
            Code::Digit3,
            Code::Digit4,
            Code::Digit5,
            Code::Digit6,
            Code::Digit7,
            Code::Digit8,
            Code::Digit9,
        ]
        .iter()
        .position(|c| *c == code)
        .map(|i| i + 1),
        Physical::Unidentified(_) => None,
    };
    typed.filter(|d| (1..=9).contains(d)).or(placed)
}

/// Before the shortcuts and walking: with furniture selected the arrows move it instead of
/// walking.
fn build_key(
    m: &Main,
    shortcuts: bool,
    key: &Key,
    physical: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
) -> Option<crate::build::Msg> {
    use crate::build::{Msg, Tool};
    let b = &m.build;
    // Something covers the map, or the arrows belong to a presentation.
    if b.sound.is_some()
        || m.shown.is_some()
        || m.gallery
        || m.shortcuts_open
        || m.guide.is_some()
        || m.share_fills()
    {
        return None;
    }
    let selected = b.selected.is_some() && b.tool.is_none();
    let letter = match key.as_ref() {
        Key::Character(_) => key.to_latin(physical),
        _ => None,
    };
    if modifiers.command() {
        return (selected && matches!(letter, Some('d' | 'D'))).then_some(Msg::Duplicate);
    }
    if modifiers.alt() || modifiers.control() {
        return None;
    }
    if matches!(letter, Some('r' | 'R')) {
        let turns = matches!(b.tool, Some(Tool::Place { .. } | Tool::Room { .. })) || selected;
        return (shortcuts && turns).then_some(Msg::RotateKey);
    }
    if !selected {
        return None;
    }
    let step = if modifiers.shift() { 20.0 } else { 4.0 };
    match key.as_ref() {
        Key::Named(Named::Delete | Named::Backspace) => Some(Msg::Delete),
        Key::Named(Named::ArrowUp) => Some(Msg::Nudge(0.0, -step)),
        Key::Named(Named::ArrowDown) => Some(Msg::Nudge(0.0, step)),
        Key::Named(Named::ArrowLeft) => Some(Msg::Nudge(-step, 0.0)),
        Key::Named(Named::ArrowRight) => Some(Msg::Nudge(step, 0.0)),
        _ => None,
    }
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
        "g" => Message::ToggleGallery,
        "?" | "/" => Message::ToggleShortcuts,
        "1" => Message::ToggleCamera,
        "2" => Message::ToggleMic,
        "3" => quick_status(Availability::Available),
        "4" => quick_status(Availability::Away),
        "5" => quick_status(Availability::Focusing),
        ":" => Message::ToggleMapMenu(MapMenu::Reactions),
        "+" | "=" => Message::ZoomBy(1.25),
        "-" => Message::ZoomBy(1.0 / 1.25),
        _ => return None,
    })
}

/// The viewer's arrows: −1 to the previous picture or video, +1 to the next.
fn photo_step(key: &Key) -> Option<i32> {
    match key.as_ref() {
        Key::Named(Named::ArrowLeft | Named::ArrowUp) => Some(-1),
        Key::Named(Named::ArrowRight | Named::ArrowDown) => Some(1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_status_is_picked_by_its_number_or_its_place() {
        use keyboard::Modifiers;
        use keyboard::key::{Code, Physical};
        let press = |key: Key, code, modifiers, repeat| {
            status_pick(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: Physical::Code(code),
                    location: keyboard::Location::Standard,
                    modifiers,
                    text: None,
                    repeat,
                }),
                iced::event::Status::Captured,
                iced::window::Id::unique(),
            )
        };
        let digit = |c: &str| Key::Character(c.into());
        let cmd = Modifiers::COMMAND;
        let codes = [
            Code::Digit1,
            Code::Digit2,
            Code::Digit3,
            Code::Digit4,
            Code::Digit5,
            Code::Digit6,
            Code::Digit7,
            Code::Digit8,
            Code::Digit9,
        ];
        for (i, code) in codes.into_iter().enumerate() {
            let typed = (i + 1).to_string();
            assert!(
                matches!(press(digit(&typed), code, cmd, false), Some(Message::StatusNotePick(k)) if k == i),
                "{typed}"
            );
        }
        // A French layout's digit row types "&" unshifted.
        assert!(matches!(
            press(digit("&"), Code::Digit1, cmd, false),
            Some(Message::StatusNotePick(0))
        ));
        assert!(press(digit("0"), Code::Digit0, cmd, false).is_none());
        assert!(press(digit("1"), Code::Digit1, cmd, true).is_none(), "held");
        for other in [
            Modifiers::empty(),
            cmd | Modifiers::SHIFT,
            cmd | Modifiers::ALT,
            Modifiers::CTRL | Modifiers::LOGO,
        ] {
            assert!(
                press(digit("1"), Code::Digit1, other, false).is_none(),
                "{other:?}"
            );
        }
        assert!(press(Key::Named(Named::Enter), Code::Enter, cmd, false).is_none());
    }

    #[test]
    fn cmd_s_keeps_the_status_note() {
        use keyboard::Modifiers;
        use keyboard::key::{Code, Physical};
        let press = |key: &str, code, modifiers| {
            let key = Key::Character(key.into());
            status_pick(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: Physical::Code(code),
                    location: keyboard::Location::Standard,
                    modifiers,
                    text: None,
                    repeat: false,
                }),
                iced::event::Status::Captured,
                iced::window::Id::unique(),
            )
        };
        let cmd = Modifiers::COMMAND;
        for s in ["s", "ы"] {
            assert!(
                matches!(press(s, Code::KeyS, cmd), Some(Message::StatusNoteKeep)),
                "{s}"
            );
        }
        // Dvorak types "o" on the S key: ⌘O is not ⌘S.
        assert!(press("o", Code::KeyS, cmd).is_none());
        assert!(press("s", Code::KeyS, cmd | Modifiers::SHIFT).is_none());
    }

    #[test]
    fn cmd_shift_c_is_the_chat_key() {
        use keyboard::Modifiers;
        use keyboard::key::{Code, Physical};
        let press = |key: &str, code, modifiers, repeat, status| {
            let key = Key::Character(key.into());
            chat_shortcut(
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: key.clone(),
                    modified_key: key,
                    physical_key: Physical::Code(code),
                    location: keyboard::Location::Standard,
                    modifiers,
                    text: None,
                    repeat,
                }),
                status,
                iced::window::Id::unique(),
            )
        };
        use iced::event::Status::{Captured, Ignored};
        let both = Modifiers::COMMAND | Modifiers::SHIFT;
        for (s, status, focus) in [
            ("c", Captured, false),
            ("C", Ignored, true),
            ("с", Ignored, true),
        ] {
            assert!(
                matches!(
                    press(s, Code::KeyC, both, false, status),
                    Some(Message::ChatKey(_, f)) if f == focus
                ),
                "{s}"
            );
        }
        // Dvorak types "j" on the C key.
        assert!(press("j", Code::KeyC, both, false, Captured).is_none());
        assert!(press("c", Code::KeyC, Modifiers::COMMAND, false, Captured).is_none());
        assert!(press("c", Code::KeyC, both | Modifiers::ALT, false, Captured).is_none());
        assert!(press("c", Code::KeyC, both, true, Captured).is_none());
    }

    #[test]
    fn shortcuts_match_the_official_keys() {
        // The shortcuts dialog puts Cmd/Ctrl+1…9 after this row.
        assert!(crate::ui::office::SHORTCUTS.iter().any(|&(k, _)| k == "5"));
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
        assert!(matches!(shortcut(&key("1")), Some(Message::ToggleCamera)));
        assert!(matches!(shortcut(&key("2")), Some(Message::ToggleMic)));
        assert!(shortcut(&key("w")).is_none(), "WASD walks");
        assert!(shortcut(&Key::Named(Named::Enter)).is_none());
    }

    #[test]
    fn build_keys_act_on_the_selection_and_the_item_in_hand() {
        use crate::build::{Msg, Tool};
        use keyboard::Modifiers;
        use keyboard::key::{Code, Physical};
        let key = |m: &super::super::state::Main, k: Key, code, mods| {
            build_key(m, true, &k, Physical::Code(code), mods)
        };
        let r = || Key::Character("r".into());
        let up = || Key::Named(Named::ArrowUp);
        let none = Modifiers::empty();
        let mut m = main();
        m.build.on = true;
        assert!(key(&m, r(), Code::KeyR, none).is_none(), "nothing to turn");
        assert!(
            key(&m, up(), Code::ArrowUp, none).is_none(),
            "the arrows walk"
        );

        m.build.selected = Some("chair".into());
        assert!(matches!(
            key(&m, r(), Code::KeyR, none),
            Some(Msg::RotateKey)
        ));
        assert!(matches!(
            key(&m, up(), Code::ArrowUp, Modifiers::SHIFT),
            Some(Msg::Nudge(x, y)) if x == 0.0 && y == -20.0
        ));
        assert!(matches!(
            key(&m, Key::Named(Named::Backspace), Code::Backspace, none),
            Some(Msg::Delete)
        ));
        assert!(matches!(
            key(
                &m,
                Key::Character("d".into()),
                Code::KeyD,
                Modifiers::COMMAND
            ),
            Some(Msg::Duplicate)
        ));
        // In a Cyrillic layout R is "к" on the same key.
        assert!(matches!(
            key(&m, Key::Character("к".into()), Code::KeyR, none),
            Some(Msg::RotateKey)
        ));
        assert!(
            build_key(&m, false, &r(), Physical::Code(Code::KeyR), none).is_none(),
            "single-key shortcuts turned off"
        );

        m.build.tool = Some(Tool::Wall { stock: "w".into() });
        assert!(
            key(&m, r(), Code::KeyR, none).is_none(),
            "a wall does not turn"
        );
        assert!(
            key(&m, up(), Code::ArrowUp, none).is_none(),
            "with a tool in hand the arrows walk"
        );
        m.build.tool = None;
        m.build.sound = Some((
            "chair".into(),
            kumo_core::space::furniture::SoundSettings {
                action: "none".into(),
                audio_range: "nearby".into(),
            },
        ));
        assert!(
            key(&m, Key::Named(Named::Delete), Code::Delete, none).is_none(),
            "nothing behind the sound settings"
        );
    }

    fn main() -> super::super::state::Main {
        super::super::state::Main::new(
            crate::settings::SpaceRef {
                name: "acme".into(),
                uid: "u1".into(),
                display_name: "Acme".into(),
                guest: None,
            },
            0.5,
            None,
        )
    }

    #[test]
    fn people_key_works_only_over_a_presentation_that_fills() {
        use crate::present::Viewing;
        use keyboard::key::{Code, Physical};
        let people = |m: &_, k: &str, place: Code, bound: char| {
            people_key(m, bound, &Key::Character(k.into()), Physical::Code(place))
        };
        let mut m = main();
        assert!(!people(&m, "p", Code::KeyP, 'p'), "nothing shared");
        m.present.viewing = Some(Viewing {
            presenter: "amy".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        });
        m.gallery = true;
        assert!(people(&m, "p", Code::KeyP, 'p'));
        assert!(people(&m, "P", Code::KeyP, 'p'), "Shift or Caps Lock");
        assert!(people(&m, "з", Code::KeyP, 'p'), "the Russian layout");
        assert!(!people(&m, "m", Code::KeyM, 'p'));
        assert!(people(&m, "m", Code::KeyM, 'm'), "bound to M");
        m.gallery = false;
        assert!(
            !people(&m, "p", Code::KeyP, 'p'),
            "a window has its own button"
        );
    }

    #[test]
    fn escape_closes_the_topmost_first() {
        use super::super::state::PasswordPrompt;
        let mut m = main();
        let of = |m: &_| Escape::of(m, false, false, false, false);
        assert_eq!(of(&m), Some(Escape::Rest));
        m.status_note = Some(crate::status_note::StatusNote {
            availability: Availability::Away,
            draft: String::new(),
        });
        assert_eq!(of(&m), Some(Escape::StatusNote));
        m.saved_edit = Some(crate::status_note::SavedEdit::new(
            0,
            &crate::status_note::SavedStatus {
                message: "Lunch".into(),
                availability: None,
            },
        ));
        assert_eq!(of(&m), Some(Escape::SavedEdit));
        m.settings_dialog.go_mut(true, Instant::now());
        assert_eq!(of(&m), Some(Escape::Settings));
        assert_eq!(
            Escape::of(&m, false, false, false, true),
            Some(Escape::ThemeEditor)
        );
        assert_eq!(
            Escape::of(&m, false, true, false, false),
            Some(Escape::QuickReaction)
        );
        assert_eq!(
            Escape::of(&m, false, false, true, false),
            Some(Escape::Rebind)
        );
        // The font list's popup closes itself; Settings waits for the next press.
        assert_eq!(Escape::of(&m, true, false, false, false), None);
        m.account.crop = Some(crate::account::Crop::new(std::sync::Arc::new(
            image::RgbaImage::new(4, 4),
        )));
        assert_eq!(of(&m), Some(Escape::Crop));
        // Cmd+, can open Settings under these: the dialog on top goes first.
        m.shortcuts_open = true;
        assert_eq!(of(&m), Some(Escape::Shortcuts));
        m.password = Some(PasswordPrompt {
            floor: "f".into(),
            draft: String::new(),
            wrong: false,
        });
        assert_eq!(of(&m), Some(Escape::Password));
        m.chat.delete_confirm = Some(1);
        assert_eq!(of(&m), Some(Escape::Delete));
        m.photo_open = Some("u".into());
        assert_eq!(of(&m), Some(Escape::Photo));
        // A context menu floats over all of these.
        m.attachment_menu = Some("a".into());
        assert_eq!(of(&m), Some(Escape::AttachmentMenu));
        m.row_menu = Some("c".into());
        assert_eq!(of(&m), Some(Escape::RowMenu));
    }

    #[test]
    fn only_dialogs_hide_the_fields_under_them() {
        use Escape::*;
        for e in [
            Photo,
            Delete,
            Password,
            Shortcuts,
            Crop,
            QuickReaction,
            Rebind,
            ThemeEditor,
            Settings,
        ] {
            assert!(e.covers(), "{e:?}");
        }
        // The chat over a presentation, and the status menu, keep their fields' own Escape.
        for e in [
            PresentScreen,
            PresentChat,
            RowMenu,
            AttachmentMenu,
            SavedEdit,
            StatusNote,
            Rest,
        ] {
            assert!(!e.covers(), "{e:?}");
        }
    }

    #[test]
    fn escape_closes_popovers_then_the_tool_then_the_selection() {
        let mut m = main();
        m.build.on = true;
        m.build.tool = Some(crate::build::Tool::Room {
            template: "t".into(),
            orientation: 0,
        });
        m.build.selected = Some("chair".into());
        m.gallery = true;
        m.chat.composer.emoji_open = true;
        m.escape_rest();
        assert!(!m.gallery && !m.chat.composer.emoji_open);
        assert!(m.build.tool.is_some());
        m.escape_rest();
        assert!(m.build.tool.is_none() && m.build.selected.is_some());
        m.escape_rest();
        assert!(m.build.selected.is_none());
    }

    #[test]
    fn escape_leaves_full_screen_first_and_keeps_a_gallery_holding_a_share() {
        let mut m = main();
        m.gallery = true;
        m.present.place.full_screen = true;
        assert!(matches!(
            Escape::of(&m, false, false, false, false),
            Some(Escape::PresentScreen)
        ));
        m.present.place.full_screen = false;
        m.present.viewing = Some(crate::present::Viewing {
            presenter: "amy".into(),
            frame: None,
            pointer_on: false,
            drawing: false,
            hover: None,
            gone_since: None,
        });
        assert!(matches!(
            Escape::of(&m, false, false, false, false),
            Some(Escape::Rest)
        ));
        m.escape_rest();
        assert!(m.gallery, "the share's own button closes it");
    }

    #[test]
    fn escape_closes_your_own_picker_alone() {
        let mut m = main();
        m.gallery = true;
        m.map_menu = Some(super::super::state::MapMenu::OwnReactions);
        m.escape_rest();
        assert_eq!(m.map_menu, None);
        assert!(m.gallery, "the Gallery stays");
        m.escape_rest();
        assert!(!m.gallery);
    }

    #[test]
    fn command_comma_opens_settings_on_any_layout() {
        use keyboard::key::{Code, Physical};
        let comma = Physical::Code(Code::Comma);
        let cmd = keyboard::Modifiers::COMMAND;
        assert!(opens_settings(&Key::Character(",".into()), comma, cmd));
        // The Russian layout's key in the same place.
        assert!(opens_settings(&Key::Character("б".into()), comma, cmd));
        assert!(!opens_settings(
            &Key::Character(",".into()),
            comma,
            keyboard::Modifiers::empty()
        ));
        assert!(!opens_settings(
            &Key::Character("<".into()),
            comma,
            cmd | keyboard::Modifiers::SHIFT
        ));
    }
}
