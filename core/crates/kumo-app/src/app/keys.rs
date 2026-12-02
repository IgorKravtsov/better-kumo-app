//! The keyboard: walking and the single-key shortcuts.

use web_time::Instant;

use iced::Task;
use iced::keyboard::{self, Key, key::Named};
use kumo_core::ClientOp;
use kumo_core::ws::{Availability, Command, Direction};

use super::{App, MapMenu, Message, Screen};

impl App {
    pub(super) fn on_key(&mut self, event: keyboard::Event) -> Task<Message> {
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
}
