//! The status message typed right after a status shortcut (`3`, `4`, `5`): the status changes
//! at once with its message kept, then a small input opens with the keyboard in it. Enter
//! saves the message with that status (`setUserStatus {availability, message}`), Escape closes
//! it and changes nothing more.

use kumo_core::ws::{Availability, UserStatusChange};

/// The input's widget id, for focus.
pub const INPUT: &str = "status-note";

/// The open input: the status just chosen and the message being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusNote {
    pub availability: Availability,
    pub draft: String,
}

impl StatusNote {
    /// What Enter sends.
    pub fn change(&self) -> UserStatusChange {
        user_change(self.availability, &self.draft)
    }
}

/// The user's own status change (never `setBy: idle`), the message trimmed.
pub fn user_change(availability: Availability, message: &str) -> UserStatusChange {
    UserStatusChange {
        availability,
        message: message.trim().to_string(),
        set_by: None,
    }
}

/// A status shortcut: the change sent now (the current message kept) and the input opened with
/// that message to edit.
pub fn shortcut(availability: Availability, current: &str) -> (UserStatusChange, StatusNote) {
    (
        user_change(availability, current),
        StatusNote {
            availability,
            draft: current.to_string(),
        },
    )
}

/// The availability in the census (`"away"`), Available when unknown.
pub fn availability(census: &str) -> Availability {
    Availability::try_from(census.to_string()).unwrap_or(Availability::Available)
}

/// A status message on one line for a compact place (the map, the people list): spaces and
/// line breaks collapsed, cut with an ellipsis after `max_chars`; `None` when empty.
pub fn short(message: &str, max_chars: usize) -> Option<String> {
    let line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || max_chars == 0 {
        return None;
    }
    if line.chars().count() <= max_chars {
        return Some(line);
    }
    let cut: String = line.chars().take(max_chars.saturating_sub(1)).collect();
    Some(format!("{}…", cut.trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_messages_to_one_line() {
        assert_eq!(short("  ", 10), None);
        assert_eq!(short("lunch", 10).as_deref(), Some("lunch"));
        assert_eq!(short("back\n at  2", 20).as_deref(), Some("back at 2"));
        assert_eq!(
            short("working on the quarterly report", 12).as_deref(),
            Some("working on…")
        );
        assert_eq!(short("ünïcødé ✓✓✓", 8).as_deref(), Some("ünïcødé…"));
        assert_eq!(short("abc", 0), None);
    }

    #[test]
    fn a_shortcut_keeps_the_message_then_enter_saves_the_typed_one() {
        let (now, note) = shortcut(Availability::Away, "lunch");
        assert_eq!(now.availability, Availability::Away);
        assert_eq!(now.message, "lunch", "the message stays until Enter");
        assert_eq!(now.set_by, None);
        assert_eq!(note.draft, "lunch");
        let typed = StatusNote {
            draft: "  back at 2  ".into(),
            ..note
        };
        let saved = typed.change();
        assert_eq!(saved.availability, Availability::Away);
        assert_eq!(saved.message, "back at 2");
    }

    #[test]
    fn an_empty_draft_clears_the_message() {
        let (_, note) = shortcut(Availability::Focusing, "");
        let saved = StatusNote {
            draft: "   ".into(),
            ..note
        }
        .change();
        assert_eq!(saved.message, "");
        assert_eq!(saved.availability, Availability::Focusing);
    }

    #[test]
    fn reads_the_census_availability() {
        assert_eq!(availability("away"), Availability::Away);
        assert_eq!(availability("focusing"), Availability::Focusing);
        assert_eq!(availability(""), Availability::Available);
    }
}
