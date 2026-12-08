//! The keyboard: walking and the single-key shortcuts.

use web_time::Instant;

use iced::Task;
use iced::keyboard::{self, Key, key::Named};
use kumo_core::ClientOp;
use kumo_core::ws::{Availability, Command, Direction};

use super::{App, MapMenu, Message, Screen};

impl App {
    pub(super) fn on_key(&mut self, event: keyboard::Event) -> Task<Message> {
        // A conversation's window: no walking or shortcuts there; Escape closes its pickers
        // (or the picture over it).
        if let Some(id) = self.active_popout
            && self.focused
        {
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
        let free = matches!(&self.screen, Screen::Main(m) if !m.settings_dialog.value() && m.password.is_none() && (m.photo_open.is_none() || m.photo_window.is_some()));
        if free
            && self.settings.keyboard_shortcuts
            && let keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                ..
            } = &event
            && !modifiers.command()
            && !modifiers.alt()
            // By the key's place too, so the letters work in a Cyrillic layout.
            && let Some(msg) = shortcut(key).or_else(|| {
                key.to_latin(*physical_key)
                    .and_then(|c| shortcut(&Key::Character(c.to_string().into())))
            })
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
                // Nothing under the picture reacts: a walk would happen unseen.
                if m.photo_open.is_some() && m.photo_window.is_none() {
                    if key == Key::Named(Named::Escape) {
                        return self.update(Message::ClosePhoto);
                    }
                    return Task::none();
                }
                // Over the window or the screen: the arrows go from one presentation to another;
                // Esc closes the chat over it or leaves full screen.
                if m.present.viewing.is_some() && m.present.place.fills() {
                    use crate::present::{Msg, ViewMode};
                    return match key.as_ref() {
                        Key::Named(Named::Escape) if m.present.place.mode == ViewMode::Screen => {
                            self.update(Msg::Mode(ViewMode::App).into())
                        }
                        Key::Named(Named::Escape) if m.present.place.chat => {
                            self.update(Msg::Chat.into())
                        }
                        Key::Named(Named::ArrowRight) => {
                            self.update(crate::present::Msg::Switch(true).into())
                        }
                        Key::Named(Named::ArrowLeft) => {
                            self.update(crate::present::Msg::Switch(false).into())
                        }
                        _ => Task::none(),
                    };
                }
                if key == Key::Named(Named::Escape) && m.saved_edit.is_some() {
                    m.saved_edit = None;
                    return Task::none();
                }
                if key == Key::Named(Named::Escape) {
                    m.selected_person = None;
                    m.shown = None;
                    m.shortcuts_open = false;
                    m.gallery = false;
                    m.close_card();
                    m.close_menus(Instant::now());
                    m.chat.reaction_picker = None;
                    m.chat.composer.emoji_open = false;
                    m.chat.composer.gifs.open = false;
                    return Task::none();
                }
                if let Some(d) = direction(&key)
                    && m.keys_down.insert(d)
                {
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(matches!(shortcut(&key("1")), Some(Message::ToggleCamera)));
        assert!(matches!(shortcut(&key("2")), Some(Message::ToggleMic)));
        assert!(shortcut(&key("w")).is_none(), "WASD walks");
        assert!(shortcut(&Key::Named(Named::Enter)).is_none());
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
