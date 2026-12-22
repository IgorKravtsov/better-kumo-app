//! Status messages: the shortcut's message input, each status's own message ([`PerStatus`]) and
//! saved statuses ([`SavedStatus`]).

use std::collections::HashMap;

use kumo_core::ws::{Availability, UserStatusChange};
use serde::{Deserialize, Serialize};

pub const INPUT: &str = "status-note";

/// The open input: the status just chosen and the message being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusNote {
    pub availability: Availability,
    pub draft: String,
}

impl StatusNote {
    pub fn change(&self) -> UserStatusChange {
        user_change(self.availability, &self.draft)
    }

    /// The change the card's `k`th saved status makes, if there is one.
    pub fn pick(&self, saved: &[SavedStatus], k: usize) -> Option<UserStatusChange> {
        picks(saved, self.availability)
            .nth(k)
            .map(|s| user_change(self.availability, &s.message))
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

/// A status shortcut: the change sent now (with `current`, the message that status comes back
/// with, see [`PerStatus`]) and the input opened with that message to edit.
pub fn shortcut(availability: Availability, current: &str) -> (UserStatusChange, StatusNote) {
    (
        user_change(availability, current),
        StatusNote {
            availability,
            draft: current.to_string(),
        },
    )
}

/// Each availability keeps its own status message, as in the official app: Away "lunch" →
/// Focusing (Focusing's own message, or none) → Away brings "lunch" back. Kept while Kumo runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PerStatus(HashMap<Availability, String>);

impl PerStatus {
    /// Going to `to` while `message` belongs to `owner` (see [`owner`]): the message `to` gets,
    /// `message` itself when the status stays.
    pub fn go(&mut self, owner: Availability, message: &str, to: Availability) -> String {
        self.set(owner, message);
        self.get(to).to_string()
    }

    pub fn set(&mut self, availability: Availability, message: &str) {
        self.0.insert(availability, message.trim().to_string());
    }

    pub fn get(&self, availability: Availability) -> &str {
        self.0.get(&availability).map_or("", String::as_str)
    }
}

/// Whose message is set now: an idle Away kept the message of the Available it replaced.
pub fn owner(census: &str, idle: bool) -> Availability {
    if idle {
        Availability::Available
    } else {
        availability(census)
    }
}

/// A status saved to come back to with one click (Settings: `saved_statuses`): a message, and
/// the availability it sets, or none to keep the current one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedStatus {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<Availability>,
}

impl SavedStatus {
    /// The change it makes while `current` is the availability.
    pub fn change(&self, current: Availability) -> UserStatusChange {
        user_change(self.availability.unwrap_or(current), &self.message)
    }

    /// Matches what is set now; a text-only entry matches any availability.
    pub fn is_current(&self, current: Availability, message: &str) -> bool {
        self.message == message.trim() && self.availability.is_none_or(|a| a == current)
    }
}

/// A text-only entry belongs to no shortcut.
pub fn picks(
    saved: &[SavedStatus],
    availability: Availability,
) -> impl Iterator<Item = &SavedStatus> {
    saved
        .iter()
        .filter(move |s| s.availability == Some(availability))
}

/// How many picks have a key (1…9).
pub const PICK_KEYS: usize = 9;

/// The modifier the pick keys go with; none in a browser, whose tabs take Ctrl+1…9 (⌘ on a Mac).
pub const PICK_MODIFIER: Option<&str> = if cfg!(target_arch = "wasm32") {
    None
} else if cfg!(target_os = "macos") {
    Some("⌘")
} else {
    Some("Ctrl+")
};

/// Saves `message` (with `availability`, or text only) at the end of `saved`; false when it is
/// empty or saved already.
pub fn save(
    saved: &mut Vec<SavedStatus>,
    message: &str,
    availability: Option<Availability>,
) -> bool {
    let entry = SavedStatus {
        message: message.trim().to_string(),
        availability,
    };
    if entry.message.is_empty() || saved.contains(&entry) {
        return false;
    }
    saved.push(entry);
    true
}

/// `message` is saved with `availability` already.
pub fn is_saved(saved: &[SavedStatus], message: &str, availability: Availability) -> bool {
    saved.contains(&SavedStatus {
        message: message.trim().to_string(),
        availability: Some(availability),
    })
}

/// False when nothing moved.
pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from == to || from >= items.len() || to >= items.len() {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

/// The saved status being edited in its place: its new message and availability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEdit {
    pub index: usize,
    pub message: String,
    pub availability: Option<Availability>,
}

impl SavedEdit {
    pub fn new(index: usize, saved: &SavedStatus) -> Self {
        Self {
            index,
            message: saved.message.clone(),
            availability: saved.availability,
        }
    }

    fn edited(&self) -> SavedStatus {
        SavedStatus {
            message: self.message.trim().to_string(),
            availability: self.availability,
        }
    }

    /// False when the message is empty, the entry is gone or another entry is the same already.
    pub fn is_valid(&self, saved: &[SavedStatus]) -> bool {
        let edited = self.edited();
        !edited.message.is_empty()
            && self.index < saved.len()
            && !saved
                .iter()
                .enumerate()
                .any(|(i, s)| i != self.index && *s == edited)
    }

    /// Writes the edit into `saved` when [`Self::is_valid`].
    pub fn apply(&self, saved: &mut [SavedStatus]) -> bool {
        if !self.is_valid(saved) {
            return false;
        }
        saved[self.index] = self.edited();
        true
    }
}

/// `saved_statuses` read leniently: an entry that does not parse (a hand edit, `"Away"`) is
/// dropped instead of failing the whole settings file, which would reset every setting.
pub fn lenient_saved<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedStatus>, D::Error> {
    // The whole value is read first: a failed list read can leave serde_json mid-value.
    let serde_json::Value::Array(values) = serde_json::Value::deserialize(d)? else {
        return Ok(Vec::new());
    };
    Ok(values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<SavedStatus>(v).ok())
        .filter(|s| !s.message.trim().is_empty())
        .collect())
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
    fn each_status_brings_back_its_own_message() {
        use Availability::*;
        let mut per = PerStatus::default();
        assert_eq!(
            per.go(Away, " AAAA ", Focusing),
            "",
            "Focusing has none yet"
        );
        assert_eq!(per.go(Focusing, "deep work", Away), "AAAA");
        assert_eq!(per.go(Away, "AAAA", Focusing), "deep work");
        assert_eq!(per.go(Focusing, "", Available), "");
        assert_eq!(per.get(Focusing), "", "a cleared message stays cleared");
        assert_eq!(per.go(Available, "same", Available), "same");
    }

    #[test]
    fn coming_back_from_an_idle_away_keeps_the_message() {
        use Availability::*;
        let mut per = PerStatus::default();
        // Available "coding" went idle: Away with Available's message.
        let from = owner("away", true);
        assert_eq!(from, Available);
        assert_eq!(per.go(from, "coding", Available), "coding");
        assert_eq!(per.get(Away), "", "Away did not get the idle message");
        assert_eq!(owner("away", false), Away);
    }

    #[test]
    fn saved_statuses_set_their_availability_or_keep_the_current_one() {
        use Availability::*;
        let mut saved = Vec::new();
        assert!(save(&mut saved, " Lunch ", Some(Away)));
        assert!(
            save(&mut saved, "Lunch", None),
            "text only is another entry"
        );
        assert!(!save(&mut saved, "Lunch", Some(Away)), "saved already");
        assert!(is_saved(&saved, " Lunch", Away));
        assert!(
            !is_saved(&saved, "Lunch", Focusing),
            "text only is not with a status"
        );
        assert!(!save(&mut saved, "  ", None));
        assert_eq!(saved[0].change(Focusing).availability, Away);
        assert_eq!(saved[0].change(Focusing).message, "Lunch");
        assert_eq!(saved[1].change(Focusing).availability, Focusing);
        assert!(saved[0].is_current(Away, "Lunch"));
        assert!(!saved[0].is_current(Available, "Lunch"));
        assert!(saved[1].is_current(Available, "Lunch "));
    }

    #[test]
    fn a_shortcut_offers_the_statuses_saved_with_it() {
        use Availability::*;
        let mut saved = Vec::new();
        save(&mut saved, "Lunch", Some(Away));
        save(&mut saved, "Deep work", Some(Focusing));
        save(&mut saved, "Anything", None);
        save(&mut saved, "Walk", Some(Away));
        let away: Vec<_> = picks(&saved, Away).map(|s| s.message.as_str()).collect();
        assert_eq!(away, ["Lunch", "Walk"]);
        assert_eq!(
            picks(&saved, Available).count(),
            0,
            "text only is not offered"
        );
        for i in 0..12 {
            save(&mut saved, &format!("f{i}"), Some(Focusing));
        }
        assert_eq!(picks(&saved, Focusing).count(), 13, "past the keys too");
        assert!(move_item(&mut saved, 3, 0));
        let away: Vec<_> = picks(&saved, Away).map(|s| s.message.as_str()).collect();
        assert_eq!(away, ["Walk", "Lunch"], "in the menu's order");
    }

    #[test]
    fn the_card_picks_its_own_saved_statuses() {
        use Availability::*;
        let mut saved = Vec::new();
        save(&mut saved, "Anything", None);
        save(&mut saved, "Deep work", Some(Focusing));
        save(&mut saved, "Lunch", Some(Away));
        save(&mut saved, "Walk", Some(Away));
        let (_, note) = shortcut(Away, "typed");
        let first = note.pick(&saved, 0).unwrap();
        assert_eq!(first.availability, Away);
        assert_eq!(
            first.message, "Lunch",
            "text only and Focusing are not counted"
        );
        assert_eq!(first.set_by, None);
        assert_eq!(note.pick(&saved, 1).unwrap().message, "Walk");
        assert_eq!(note.pick(&saved, 2), None);
        let (_, available) = shortcut(Available, "");
        assert_eq!(available.pick(&saved, 0), None);
    }

    #[test]
    fn saved_statuses_move_and_edit() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        assert!(move_item(&mut v, 0, 2));
        assert_eq!(v, ['b', 'c', 'a', 'd']);
        assert!(move_item(&mut v, 3, 0));
        assert_eq!(v, ['d', 'b', 'c', 'a']);
        assert!(!move_item(&mut v, 1, 1));
        assert!(!move_item(&mut v, 1, 9));

        let mut saved = Vec::new();
        save(&mut saved, "Lunch", Some(Availability::Away));
        let mut edit = SavedEdit::new(0, &saved[0]);
        edit.message = "  Lunch, back at 2 ".into();
        edit.availability = None;
        assert!(edit.apply(&mut saved));
        assert_eq!(saved[0].message, "Lunch, back at 2");
        assert_eq!(saved[0].availability, None);
        edit.message = "   ".into();
        assert!(
            !edit.apply(&mut saved),
            "an empty message keeps the old one"
        );
        assert_eq!(saved[0].message, "Lunch, back at 2");

        save(&mut saved, "Meeting", None);
        let mut dup = SavedEdit::new(1, &saved[1]);
        dup.message = "Lunch, back at 2".into();
        assert!(!dup.apply(&mut saved), "no second identical entry");
        assert_eq!(saved[1].message, "Meeting");
    }

    #[test]
    fn a_bad_saved_entry_is_dropped_not_the_settings() {
        let json = r#"{"sound_volume": 55, "saved_statuses": [
            {"message": "Lunch", "availability": "away"},
            {"message": "Bad", "availability": "Away"},
            {"availability": "away"},
            {"message": "  "},
            {"message": "Text"}
        ]}"#;
        let s: crate::settings::Settings = serde_json::from_str(json).unwrap();
        assert_eq!(s.sound_volume, 55);
        let messages: Vec<_> = s
            .saved_statuses
            .iter()
            .map(|s| s.message.as_str())
            .collect();
        assert_eq!(messages, ["Lunch", "Text"]);
    }

    #[test]
    fn saved_statuses_that_are_not_a_list_keep_the_other_settings() {
        for bad in [r#"{"message": "Lunch"}"#, "null", r#""Lunch""#, "3"] {
            let json = format!(r#"{{"saved_statuses": {bad}, "sound_volume": 55}}"#);
            let s: crate::settings::Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(s.sound_volume, 55, "{bad}");
            assert!(s.saved_statuses.is_empty());
        }
    }

    #[test]
    fn saved_statuses_read_and_write_as_json() {
        let saved = vec![
            SavedStatus {
                message: "Lunch".into(),
                availability: Some(Availability::Away),
            },
            SavedStatus {
                message: "Reviewing PRs".into(),
                availability: None,
            },
        ];
        let json = serde_json::to_string(&saved).unwrap();
        assert_eq!(
            json,
            r#"[{"message":"Lunch","availability":"away"},{"message":"Reviewing PRs"}]"#
        );
        assert_eq!(
            serde_json::from_str::<Vec<SavedStatus>>(&json).unwrap(),
            saved
        );
    }

    #[test]
    fn reads_the_census_availability() {
        assert_eq!(availability("away"), Availability::Away);
        assert_eq!(availability("focusing"), Availability::Focusing);
        assert_eq!(availability(""), Availability::Available);
    }
}
