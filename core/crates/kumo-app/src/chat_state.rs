//! The chat view's own state: the conversation's and the thread panel's widths, the open thread
//! (inline under its message, or in the side panel) and the reaction picker.

use kumo_core::chat::MessageRow;
use kumo_core::chat::emoji;

/// The conversation and the thread panel: dragging their right edge resizes them.
pub const DEFAULT_WIDTH: f32 = 440.0;
pub const MIN_WIDTH: f32 = 320.0;
pub const MAX_WIDTH: f32 = 960.0;
/// The drag handle on a panel's right edge, its hairline included.
pub const HANDLE: f32 = 5.0;

/// A saved width within the limits; a broken one (NaN, from a hand-edited file) is the default.
pub fn clamp_width(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(MIN_WIDTH, MAX_WIDTH)
    } else {
        DEFAULT_WIDTH
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Conversation,
    Thread,
}

/// The width a panel whose left edge is at `left` gets with the pointer at `x` (the pointer
/// holds the middle of the handle).
pub fn width_at(x: f32, left: f32) -> f32 {
    clamp_width(x - left - HANDLE / 2.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadMode {
    /// Replies listed under the message in the conversation, with a reply box.
    Inline,
    /// The thread in its own panel beside the conversation (for long threads).
    Panel,
}

pub struct Thread {
    pub parent_id: i64,
    pub messages: Vec<MessageRow>,
    pub draft: String,
    pub mode: ThreadMode,
    /// Scrolled away from its newest replies (their GIFs stand still).
    pub reading_older: bool,
}

impl Thread {
    pub fn new(parent_id: i64, mode: ThreadMode) -> Self {
        Self {
            parent_id,
            messages: Vec::new(),
            draft: String::new(),
            mode,
            reading_older: false,
        }
    }

    pub fn is_inline(&self, parent_id: i64) -> bool {
        self.parent_id == parent_id && self.mode == ThreadMode::Inline
    }
}

/// What opening a thread did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadChange {
    /// Its replies are to be loaded.
    Opened,
    /// Between inline and the panel; its replies are kept.
    Moved,
    Collapsed,
}

/// "Reply in thread" or a message's reply count: expands the thread under the message, or
/// collapses it when it already is.
pub fn toggle_inline(slot: &mut Option<Thread>, parent_id: i64) -> ThreadChange {
    match slot {
        Some(t) if t.is_inline(parent_id) => {
            *slot = None;
            ThreadChange::Collapsed
        }
        Some(t) if t.parent_id == parent_id => {
            t.mode = ThreadMode::Inline;
            // The other list's scroll position means nothing here.
            t.reading_older = false;
            ThreadChange::Moved
        }
        _ => {
            *slot = Some(Thread::new(parent_id, ThreadMode::Inline));
            ThreadChange::Opened
        }
    }
}

pub fn open_panel(slot: &mut Option<Thread>, parent_id: i64) -> ThreadChange {
    match slot {
        Some(t) if t.parent_id == parent_id => {
            t.mode = ThreadMode::Panel;
            // The other list's scroll position means nothing here.
            t.reading_older = false;
            ThreadChange::Moved
        }
        _ => {
            *slot = Some(Thread::new(parent_id, ThreadMode::Panel));
            ThreadChange::Opened
        }
    }
}

/// React with any emoji: a searchable picker for one message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReactionPicker {
    pub message_id: i64,
    pub query: String,
    /// The tab: 0 is "Recent" when there are recent reactions, then the emoji groups.
    pub group: usize,
}

/// Emoji shown at most in a search.
pub const SEARCH_LIMIT: usize = 80;

impl ReactionPicker {
    /// Opens the picker for `message_id`, or closes it when it is already open for it.
    pub fn toggle(slot: &mut Option<Self>, message_id: i64) {
        if slot.as_ref().is_some_and(|p| p.message_id == message_id) {
            *slot = None;
        } else {
            *slot = Some(Self {
                message_id,
                ..Self::default()
            });
        }
    }

    /// The tabs: "Recent" first when there are recent reactions, then the emoji groups.
    /// Each tab's name and the emoji its button shows.
    pub fn tabs(recent: &[String], groups: &[emoji::EmojiGroup]) -> Vec<(&'static str, String)> {
        let mut tabs = Vec::new();
        if let Some(first) = recent.first() {
            tabs.push(("Recently used", first.clone()));
        }
        tabs.extend(
            groups
                .iter()
                .map(|g| (g.name, g.emojis.first().copied().unwrap_or("·").to_string())),
        );
        tabs
    }

    /// The emoji on show: the search's, else the chosen tab's.
    pub fn emojis(&self, recent: &[String], groups: &[emoji::EmojiGroup]) -> Vec<String> {
        if !self.query.trim().is_empty() {
            return emoji::search(&self.query, SEARCH_LIMIT)
                .into_iter()
                .map(str::to_string)
                .collect();
        }
        let tab = self.group;
        if !recent.is_empty() {
            if tab == 0 {
                return recent.to_vec();
            }
            return group_emojis(groups, tab - 1);
        }
        group_emojis(groups, tab)
    }
}

fn group_emojis(groups: &[emoji::EmojiGroup], i: usize) -> Vec<String> {
    groups
        .get(i.min(groups.len().saturating_sub(1)))
        .map(|g| g.emojis.iter().map(|e| e.to_string()).collect())
        .unwrap_or_default()
}

/// The conversation's and the thread panel's widths (0 for one not shown) in `room`, handles
/// included: the thread gives way first, then the conversation, each down to [`MIN_WIDTH`];
/// below that both share what is left, never narrower than [`NARROWEST`].
pub fn fit_panels(chat: f32, thread: f32, room: f32) -> (f32, f32) {
    let handles = [chat, thread].iter().filter(|w| **w > 0.0).count() as f32 * HANDLE;
    let room = (room - handles).max(0.0);
    if chat + thread <= room {
        return (chat, thread);
    }
    let thread = if thread > 0.0 {
        (room - chat).max(MIN_WIDTH.min(thread))
    } else {
        0.0
    };
    let chat = if chat > 0.0 {
        (room - thread).max(MIN_WIDTH.min(chat))
    } else {
        0.0
    };
    if chat + thread <= room {
        return (chat, thread);
    }
    let scale = room / (chat + thread);
    let narrow = |w: f32| {
        if w > 0.0 {
            (w * scale).max(NARROWEST)
        } else {
            0.0
        }
    };
    (narrow(chat), narrow(thread))
}

/// What a panel leaves the map, at least.
pub const MAP_ROOM: f32 = 160.0;

/// The widths drawn for the conversation and the thread panel (0 when not shown) from the saved
/// ones and the window's width: the one rule for drawing and for dragging their edges.
pub fn drawn_widths(
    chat: f32,
    thread: f32,
    conversation_open: bool,
    thread_panel: bool,
    window: Option<f32>,
) -> (f32, f32) {
    let room = window.map_or(f32::INFINITY, |w| {
        w - crate::theme::SIDEBAR_WIDTH - 1.0 - MAP_ROOM
    });
    fit_panels(
        if conversation_open {
            clamp_width(chat)
        } else {
            0.0
        },
        if thread_panel {
            clamp_width(thread)
        } else {
            0.0
        },
        room,
    )
}

/// The narrowest a panel is drawn when the window leaves no room for two at [`MIN_WIDTH`].
pub const NARROWEST: f32 = 120.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_fit_the_room_the_window_leaves() {
        // Both shown at their widest in a 1280 window: 1280 - 266 sidebar - 160 map = 854.
        let (c, t) = fit_panels(960.0, 960.0, 854.0);
        assert!(c + t + 2.0 * HANDLE <= 854.0 + 0.01, "{c} {t}");
        assert!(c >= MIN_WIDTH && t >= MIN_WIDTH);
        // Defaults fit as they are.
        assert_eq!(fit_panels(440.0, 440.0, 2000.0), (440.0, 440.0));
        // Only the conversation.
        let (c, t) = fit_panels(960.0, 0.0, 500.0);
        assert_eq!(t, 0.0);
        assert!(c + HANDLE <= 500.0 + 0.01);
        // A narrow window: both share it.
        let (c, t) = fit_panels(440.0, 440.0, 400.0);
        assert!(c + t + 2.0 * HANDLE <= 400.0 + 0.01, "{c} {t}");
        assert!(c >= NARROWEST && t >= NARROWEST);
    }

    #[test]
    fn widths_are_clamped() {
        assert_eq!(clamp_width(100.0), MIN_WIDTH);
        assert_eq!(clamp_width(5000.0), MAX_WIDTH);
        assert_eq!(clamp_width(500.0), 500.0);
        assert_eq!(clamp_width(f32::NAN), DEFAULT_WIDTH);
        assert_eq!(clamp_width(f32::INFINITY), DEFAULT_WIDTH);
        // The panel starts at 265: the pointer at 765 gives it 500 minus half the handle.
        assert_eq!(width_at(765.0, 265.0), 500.0 - HANDLE / 2.0);
        assert_eq!(width_at(0.0, 265.0), MIN_WIDTH);
    }

    #[test]
    fn inline_threads_expand_and_collapse() {
        let mut slot = None;
        assert_eq!(toggle_inline(&mut slot, 7), ThreadChange::Opened);
        assert!(slot.as_ref().unwrap().is_inline(7));
        // Another message's thread replaces it.
        assert_eq!(toggle_inline(&mut slot, 9), ThreadChange::Opened);
        assert!(slot.as_ref().unwrap().is_inline(9));
        assert_eq!(toggle_inline(&mut slot, 9), ThreadChange::Collapsed);
        assert!(slot.is_none());
    }

    #[test]
    fn threads_move_between_inline_and_the_panel() {
        let mut slot = None;
        toggle_inline(&mut slot, 7);
        slot.as_mut().unwrap().draft = "half a reply".into();
        assert_eq!(open_panel(&mut slot, 7), ThreadChange::Moved);
        let t = slot.as_ref().unwrap();
        assert_eq!(t.mode, ThreadMode::Panel);
        assert_eq!(t.draft, "half a reply", "the draft moves with it");
        // From the panel back inline: moved, not collapsed.
        assert_eq!(toggle_inline(&mut slot, 7), ThreadChange::Moved);
        assert!(slot.as_ref().unwrap().is_inline(7));
        assert_eq!(open_panel(&mut slot, 8), ThreadChange::Opened);
        assert_eq!(slot.as_ref().unwrap().parent_id, 8);
    }

    #[test]
    fn reaction_picker_toggles_and_searches() {
        let mut slot = None;
        ReactionPicker::toggle(&mut slot, 3);
        assert_eq!(slot.as_ref().unwrap().message_id, 3);
        ReactionPicker::toggle(&mut slot, 4);
        assert_eq!(
            slot.as_ref().unwrap().message_id,
            4,
            "another message moves it"
        );
        ReactionPicker::toggle(&mut slot, 4);
        assert!(slot.is_none());

        let groups = emoji::groups();
        let mut p = ReactionPicker {
            message_id: 1,
            ..Default::default()
        };
        assert_eq!(p.emojis(&[], &groups)[0], groups[0].emojis[0]);
        let recent = vec!["🦀".to_string(), "👍".to_string()];
        assert_eq!(p.emojis(&recent, &groups), recent);
        assert_eq!(
            ReactionPicker::tabs(&recent, &groups).len(),
            groups.len() + 1
        );
        p.group = 1;
        assert_eq!(p.emojis(&recent, &groups)[0], groups[0].emojis[0]);
        p.query = "thumbs up".into();
        assert!(p.emojis(&recent, &groups).contains(&"👍".to_string()));
        p.query = "zzzznothing".into();
        assert!(p.emojis(&recent, &groups).is_empty());
    }
}
