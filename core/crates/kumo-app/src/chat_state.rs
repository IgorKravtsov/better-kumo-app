//! The chat view's own state: the conversation's and the thread panel's widths, the open thread
//! (inline under its message, or in the side panel) and the reaction picker.

use iced::animation::Animation;
use kumo_core::chat::MessageRow;
use kumo_core::chat::emoji;

use crate::anim;
use crate::composer::{Composer, InlineEdit};

/// Messages read into a conversation at a time.
pub const MESSAGE_PAGE: u32 = 120;

/// One open conversation: the one docked beside the map, or one in a window of its own.
pub struct ChatPane {
    /// Its own window; `None` beside the map.
    pub window: Option<iced::window::Id>,
    /// Its widgets' ids: iced runs an operation (focus, scroll) on every window, so each
    /// conversation needs ids of its own.
    pub ids: PaneIds,
    pub open: Option<String>,
    pub messages: Vec<MessageRow>,
    /// The conversation is scrolled away from its newest messages (their GIFs stand still).
    pub reading_older: bool,
    pub message_limit: u32,
    pub loading_older: bool,
    pub composer: Composer,
    /// Files are being dragged over the window.
    pub drop_hover: bool,
    pub hovered_message: Option<i64>,
    /// The message whose hover toolbar is under the pointer (the row under it then sees the
    /// pointer leave).
    pub toolbar_hover: Option<i64>,
    pub thread: Option<Thread>,
    pub thread_panel: Animation<bool>,
    pub reaction_picker: Option<ReactionPicker>,
    /// The message being edited in its own place in the conversation.
    pub edit: Option<InlineEdit>,
    /// The message whose deletion waits for a yes.
    pub delete_confirm: Option<i64>,
    /// Edits to the composer so far: its draft is saved once typing pauses (see `drafts`).
    pub draft_edits: u64,
    pub fields: crate::undo::Fields,
}

impl Default for ChatPane {
    fn default() -> Self {
        Self {
            window: None,
            ids: PaneIds::default(),
            open: None,
            messages: Vec::new(),
            reading_older: false,
            message_limit: MESSAGE_PAGE,
            loading_older: false,
            composer: Composer::default(),
            fields: crate::undo::Fields::default(),
            drop_hover: false,
            hovered_message: None,
            toolbar_hover: None,
            thread: None,
            thread_panel: anim::toggle(false, anim::PANEL),
            reaction_picker: None,
            edit: None,
            delete_confirm: None,
            draft_edits: 0,
        }
    }
}

impl ChatPane {
    pub fn hover_row(&mut self, id: i64) {
        self.hovered_message = Some(id);
        self.toolbar_hover = None;
    }

    /// The toolbar is an overlay, so its enter arrives before the row's exit: that exit must
    /// not unhover.
    pub fn leave_row(&mut self, id: i64) {
        if self.hovered_message == Some(id) && self.toolbar_hover != Some(id) {
            self.hovered_message = None;
        }
    }

    pub fn hover_toolbar(&mut self, id: i64, over: bool) {
        if over {
            self.hovered_message = Some(id);
            self.toolbar_hover = Some(id);
        } else if self.toolbar_hover == Some(id) {
            self.unhover();
        }
    }

    /// No message is hovered: the toolbar went away under the pointer, which sends no exit.
    pub fn unhover(&mut self) {
        self.hovered_message = None;
        self.toolbar_hover = None;
    }
}

#[derive(Debug, Clone)]
pub struct PaneIds {
    pub messages: iced::widget::Id,
    pub composer: iced::widget::Id,
    pub thread_reply: iced::widget::Id,
    pub edit: iced::widget::Id,
}

impl Default for PaneIds {
    fn default() -> Self {
        Self {
            messages: iced::widget::Id::unique(),
            composer: iced::widget::Id::unique(),
            thread_reply: iced::widget::Id::unique(),
            edit: iced::widget::Id::unique(),
        }
    }
}

/// Conversations can be popped out into windows of their own (not in the browser).
pub const POPOUTS: bool = !cfg!(target_arch = "wasm32");

/// A conversation popped out into a window of its own.
pub struct Popout {
    pub id: iced::window::Id,
    pub pane: ChatPane,
}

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

/// The sidebar (conversations): dragging its right edge resizes it too.
pub const SIDEBAR_MIN: f32 = 200.0;
pub const SIDEBAR_MAX: f32 = 480.0;

/// A saved sidebar width within its limits; a broken one is the default.
pub fn clamp_sidebar(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    } else {
        crate::theme::SIDEBAR_WIDTH
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Sidebar,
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
    pub draft: crate::composer::Draft,
    pub mode: ThreadMode,
    /// Scrolled away from its newest replies (their GIFs stand still).
    pub reading_older: bool,
}

impl Thread {
    pub fn new(parent_id: i64, mode: ThreadMode) -> Self {
        Self {
            parent_id,
            messages: Vec::new(),
            draft: Default::default(),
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

/// An emoji picker's measures at Settings → Chat's emoji size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmojiGrid {
    pub glyph: f32,
    pub cell: f32,
    /// Fewer as cells grow, so the grid stays as wide as at the default.
    pub columns: usize,
    /// Capped so the popover, bottom-aligned over the messages, keeps its search field in
    /// short windows.
    pub height: f32,
}

/// Between cells in a picker's grid.
const GRID_GAP: f32 = 2.0;

impl EmojiGrid {
    /// The composer's, reaction and quick-reaction pickers.
    pub fn chat(size: f32) -> Self {
        Self::scaled(size, 20.0, 30.0, 10, 200.0)
    }

    /// The map's React menu: a little smaller.
    pub fn map(size: f32) -> Self {
        Self::scaled(size, 18.0, 28.0, 9, 180.0)
    }

    fn scaled(size: f32, glyph: f32, cell: f32, columns: usize, height: f32) -> Self {
        let k = size / crate::settings::DEFAULT_EMOJI_PICKER_SIZE as f32;
        let width = columns as f32 * (cell + GRID_GAP);
        let scaled_cell = (cell * k).round();
        Self {
            glyph: (glyph * k).round(),
            cell: scaled_cell,
            columns: ((width / (scaled_cell + GRID_GAP)).floor() as usize).max(4),
            height: (height * k).min(height * 1.4),
        }
    }

    /// The grid's widest: as many columns as fit the default picker's width.
    pub fn width(&self) -> f32 {
        self.columns as f32 * (self.cell + GRID_GAP)
    }
}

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
}

/// The emoji a picker shows: the search's, else tab `tab`'s (see [`ReactionPicker::tabs`]).
pub fn shown_emojis(
    query: &str,
    tab: usize,
    recent: &[String],
    groups: &[emoji::EmojiGroup],
) -> Vec<String> {
    if !query.trim().is_empty() {
        return emoji::search(query, SEARCH_LIMIT)
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    if !recent.is_empty() {
        if tab == 0 {
            return recent.to_vec();
        }
        return group_emojis(groups, tab - 1);
    }
    group_emojis(groups, tab)
}

/// Settings → Chat: the quick reaction being chosen, and its picker's search and tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuickReactionEdit {
    pub slot: usize,
    pub query: String,
    pub group: usize,
}

impl QuickReactionEdit {
    /// Opens the picker for `slot` with a fresh search, or closes it when it is open for it.
    pub fn toggle(edit: &mut Option<Self>, slot: Option<usize>) {
        let same = slot.is_some() && edit.as_ref().map(|e| e.slot) == slot;
        *edit = slot.filter(|_| !same).map(|slot| Self {
            slot,
            ..Self::default()
        });
    }
}

fn group_emojis(groups: &[emoji::EmojiGroup], i: usize) -> Vec<String> {
    groups
        .get(i.min(groups.len().saturating_sub(1)))
        .map(|g| g.emojis.iter().map(|e| e.to_string()).collect())
        .unwrap_or_default()
}

/// The conversation's and the thread panel's widths (0 for one not shown or that does not fit) in
/// `room`, handles included. The conversation is kept before the thread panel.
pub fn fit_panels(chat: f32, thread: f32, room: f32) -> (f32, f32) {
    let handle = |w: f32| if w > 0.0 { HANDLE } else { 0.0 };
    let free = (room - handle(chat) - handle(thread)).max(0.0);
    if chat + thread <= free {
        return (chat, thread);
    }
    let thread = if thread > 0.0 {
        (free - chat).max(MIN_WIDTH.min(thread))
    } else {
        0.0
    };
    let chat = if chat > 0.0 {
        (free - thread).max(MIN_WIDTH.min(chat))
    } else {
        0.0
    };
    if chat + thread <= free {
        return (chat, thread);
    }
    if chat > 0.0 && thread > 0.0 && free >= 2.0 * NARROWEST {
        let scale = free / (chat + thread);
        return (
            (chat * scale).max(NARROWEST),
            (thread * scale).max(NARROWEST),
        );
    }
    // No room for two: the thread panel waits, the conversation takes what there is.
    let only = (room - handle(chat)).max(0.0);
    if chat > 0.0 {
        (chat.min(only), 0.0)
    } else {
        (0.0, thread.min((room - handle(thread)).max(0.0)))
    }
}

pub const MAP_ROOM: f32 = 160.0;

/// One rule for drawing the panels and for dragging their edges.
pub fn drawn_widths(
    sidebar: f32,
    chat: f32,
    thread: f32,
    conversation_open: bool,
    thread_panel: bool,
    window: Option<f32>,
) -> (f32, f32) {
    let room = window.map_or(f32::INFINITY, |w| w - sidebar - HANDLE - MAP_ROOM);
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

pub const NARROWEST: f32 = 120.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_grids_keep_their_default_look_and_width() {
        assert_eq!(
            EmojiGrid::chat(20.0),
            EmojiGrid {
                glyph: 20.0,
                cell: 30.0,
                columns: 10,
                height: 200.0
            }
        );
        assert_eq!(EmojiGrid::map(20.0).columns, 9);
        for size in crate::settings::EMOJI_PICKER_SIZES {
            for (grid, default) in [
                (EmojiGrid::chat(size as f32), EmojiGrid::chat(20.0)),
                (EmojiGrid::map(size as f32), EmojiGrid::map(20.0)),
            ] {
                assert!(grid.width() <= default.width(), "{size}: {grid:?}");
                assert!(grid.glyph >= default.glyph);
                assert!(grid.height <= default.height * 1.4);
            }
        }
    }

    #[test]
    fn the_hover_toolbar_stays_only_under_the_pointer() {
        let mut m = ChatPane::default();
        // The toolbar's events come before its row's within one pointer move.
        m.hover_row(1);
        m.hover_toolbar(1, true);
        m.leave_row(1);
        assert_eq!(m.hovered_message, Some(1), "row onto its toolbar");
        m.hover_toolbar(1, false);
        m.hover_row(1);
        assert_eq!(m.hovered_message, Some(1), "toolbar back onto its row");
        m.hover_toolbar(1, true);
        m.leave_row(1);
        m.hover_toolbar(1, false);
        m.hover_row(2);
        assert_eq!(m.hovered_message, Some(2), "toolbar onto the row above");
        m.hover_toolbar(2, true);
        m.leave_row(2);
        m.hover_toolbar(2, false);
        assert_eq!(m.hovered_message, None, "toolbar off every row");
        m.hover_row(3);
        m.leave_row(3);
        assert_eq!(m.hovered_message, None, "row off every row");
        m.hover_row(3);
        m.hover_row(4);
        m.leave_row(3);
        assert_eq!(m.hovered_message, Some(4), "row onto the one above");
        m.leave_row(4);
        m.hover_row(5);
        assert_eq!(m.hovered_message, Some(5), "row onto the one below");
        // The toolbar went away under the pointer (Edit): its row still unhovers later.
        m.hover_toolbar(5, true);
        m.unhover();
        m.hover_row(5);
        m.leave_row(5);
        assert_eq!(m.hovered_message, None, "after the toolbar went away");
    }

    #[test]
    fn panels_fit_the_room_the_window_leaves() {
        let fits = |(c, t): (f32, f32), room: f32| {
            let handles = [c, t].iter().filter(|w| **w > 0.0).count() as f32 * HANDLE;
            assert!(c + t + handles <= room + 0.01, "{c} {t} in {room}");
        };
        let (c, t) = fit_panels(960.0, 960.0, 854.0);
        fits((c, t), 854.0);
        assert!(c >= MIN_WIDTH && t >= MIN_WIDTH);
        assert_eq!(fit_panels(440.0, 440.0, 2000.0), (440.0, 440.0));
        let (c, t) = fit_panels(960.0, 0.0, 500.0);
        assert_eq!(t, 0.0);
        fits((c, t), 500.0);
        let (c, t) = fit_panels(440.0, 440.0, 400.0);
        fits((c, t), 400.0);
        assert!(c >= NARROWEST && t >= NARROWEST);
        // A 500 px window: no room for two, the conversation alone fits the window.
        let window = 500.0;
        let (c, t) = drawn_widths(
            crate::theme::SIDEBAR_WIDTH,
            440.0,
            440.0,
            true,
            true,
            Some(window),
        );
        assert_eq!(t, 0.0);
        assert!(
            crate::theme::SIDEBAR_WIDTH + HANDLE + c + HANDLE <= window,
            "{c}"
        );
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
        slot.as_mut().unwrap().draft.set("half a reply");
        assert_eq!(open_panel(&mut slot, 7), ThreadChange::Moved);
        let t = slot.as_ref().unwrap();
        assert_eq!(t.mode, ThreadMode::Panel);
        assert_eq!(t.draft.text(), "half a reply", "the draft moves with it");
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
        assert_eq!(
            shown_emojis(&p.query, p.group, &[], &groups)[0],
            groups[0].emojis[0]
        );
        let recent = vec!["🦀".to_string(), "👍".to_string()];
        assert_eq!(shown_emojis(&p.query, p.group, &recent, &groups), recent);
        assert_eq!(
            ReactionPicker::tabs(&recent, &groups).len(),
            groups.len() + 1
        );
        p.group = 1;
        assert_eq!(
            shown_emojis(&p.query, p.group, &recent, &groups)[0],
            groups[0].emojis[0]
        );
        p.query = "thumbs up".into();
        assert!(shown_emojis(&p.query, p.group, &recent, &groups).contains(&"👍".to_string()));
        p.query = "zzzznothing".into();
        assert!(shown_emojis(&p.query, p.group, &recent, &groups).is_empty());
    }

    #[test]
    fn quick_reaction_edit_toggles_per_slot_with_a_fresh_search() {
        let mut edit = None;
        QuickReactionEdit::toggle(&mut edit, Some(1));
        assert_eq!(edit.as_ref().map(|e| e.slot), Some(1));
        edit.as_mut().unwrap().query = "cat".into();
        QuickReactionEdit::toggle(&mut edit, Some(2));
        assert_eq!(
            edit,
            Some(QuickReactionEdit {
                slot: 2,
                ..Default::default()
            })
        );
        QuickReactionEdit::toggle(&mut edit, Some(2));
        assert_eq!(edit, None);
        QuickReactionEdit::toggle(&mut edit, None);
        assert_eq!(edit, None);
    }
}
