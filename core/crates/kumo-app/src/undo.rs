//! Undo and redo for iced's `text_editor` and `text_input`, which keep no history of their own.

use std::collections::HashMap;

use iced::keyboard::{Key, Modifiers, key::Physical};
use iced::widget::text_editor::{self, Action, Content, Cursor, Edit, KeyPress};

const DEPTH: usize = 200;
/// Each step holds the whole text, so a long paste must not be kept 200 times.
const BUDGET: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Undo,
    Redo,
}

/// Read by the key's place too, so it works on a layout whose Z types another letter.
pub fn step(key: &KeyPress) -> Option<Step> {
    step_of(&key.key, key.physical_key, key.modifiers)
}

pub fn step_of(key: &Key, physical_key: Physical, m: Modifiers) -> Option<Step> {
    if !m.command() || m.alt() {
        return None;
    }
    match key.to_latin(physical_key)?.to_ascii_lowercase() {
        'z' if m.shift() => Some(Step::Redo),
        'z' => Some(Step::Undo),
        'y' if !cfg!(target_os = "macos") && !m.shift() => Some(Step::Redo),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct State {
    text: String,
    cursor: Cursor,
}

impl State {
    fn of(content: &Content) -> Self {
        Self {
            text: content.text(),
            cursor: content.cursor(),
        }
    }

    fn put(self, content: &mut Content) {
        *content = Content::with_text(&self.text);
        content.move_to(self.cursor);
    }
}

/// What the last edit was, so the next one of the same run joins its step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Whether the last character was a space: the next word starts a new step.
    Typing {
        space: bool,
    },
    Deleting,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<State>,
    redo: Vec<State>,
    run: Option<Run>,
}

impl History {
    pub fn perform(&mut self, content: &mut Content, action: Action) {
        let Action::Edit(edit) = &action else {
            // The wheel scrolls while one types.
            if !matches!(action, Action::Scroll { .. }) {
                self.run = None;
            }
            content.perform(action);
            return;
        };
        let before = State::of(content);
        let selected = before.cursor.selection.is_some();
        let run = match edit {
            Edit::Insert(c) => Some(Run::Typing {
                space: c.is_whitespace(),
            }),
            Edit::Backspace | Edit::Delete if !selected => Some(Run::Deleting),
            _ => None,
        };
        let joins = !selected
            && match (self.run, run) {
                (Some(Run::Typing { space }), Some(Run::Typing { space: now })) => !space || now,
                (Some(Run::Deleting), Some(Run::Deleting)) => true,
                _ => false,
            };
        content.perform(action);
        if content.text() == before.text {
            // Backspace at the start.
            return;
        }
        if !joins {
            push(&mut self.undo, before);
        }
        self.redo.clear();
        self.run = run;
    }

    /// Changes `content` some other way (a paste, a picked mention) as one step.
    pub fn edit(&mut self, content: &mut Content, change: impl FnOnce(&mut Content)) {
        let before = State::of(content);
        change(content);
        if content.text() != before.text {
            push(&mut self.undo, before);
            self.redo.clear();
        }
        self.run = None;
    }

    /// Whether there was a step to take.
    pub fn step(&mut self, content: &mut Content, step: Step) -> bool {
        let (from, to) = match step {
            Step::Undo => (&mut self.undo, &mut self.redo),
            Step::Redo => (&mut self.redo, &mut self.undo),
        };
        let Some(state) = from.pop() else {
            return false;
        };
        push(to, State::of(content));
        state.put(content);
        self.run = None;
        true
    }
}

/// A one-line text field (iced's `text_input`) whose Cmd/Ctrl+Z goes through a [`TextHistory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    ThreadReply,
    EmojiSearch,
    GifSearch,
    ReactionSearch,
    /// The floor chat's message to everyone (`true`) or to the people nearby.
    FloorMessage {
        public: bool,
    },
    ChatSearch,
}

impl Field {
    /// Its value lives on `Main`, not in a conversation's pane (which pop-outs move around).
    pub fn in_main(self) -> bool {
        matches!(self, Self::FloorMessage { .. } | Self::ChatSearch)
    }
}

#[derive(Debug, Default)]
pub struct Fields(HashMap<Field, TextHistory>);

impl Fields {
    pub fn record(&mut self, field: Field, before: &str, after: &str) {
        self.0.entry(field).or_default().record(before, after);
    }

    /// The field now edits something else (another thread, another message's picker), even if
    /// it shows the same text.
    pub fn forget(&mut self, field: Field) {
        self.0.remove(&field);
    }

    /// The text `field` should show after the step, if there is a step to take.
    pub fn step(&mut self, field: Field, current: &str, step: Step) -> Option<String> {
        self.0.get_mut(&field)?.step(current, step)
    }
}

/// A `text_input` gives only its new value, so the edit is told from the difference.
#[derive(Debug, Default)]
pub struct TextHistory {
    undo: Vec<String>,
    redo: Vec<String>,
    /// The value after the last edit kept; a value set another way (sent, cleared) starts the
    /// history over, since its steps no longer lead back to anything shown.
    seen: String,
    /// The last edit's run and the byte where the next edit of that run would be.
    run: Option<(Run, usize)>,
}

impl TextHistory {
    pub fn record(&mut self, before: &str, after: &str) {
        if before == after {
            return;
        }
        if before != self.seen {
            *self = Self::default();
        }
        let change = change(before, after);
        let joins = match (self.run, change) {
            (_, Some(Change { replaced: true, .. })) => false,
            (
                Some((Run::Typing { space }, at)),
                Some(Change {
                    run: Run::Typing { space: now },
                    start,
                    ..
                }),
            ) => at == start && (!space || now),
            // Backspace deletes just before the last deletion, Delete just where it was.
            (
                Some((Run::Deleting, at)),
                Some(Change {
                    run: Run::Deleting,
                    start,
                    end,
                    ..
                }),
            ) => end == at || start == at,
            _ => false,
        };
        if !joins {
            push(&mut self.undo, before.to_string());
        }
        self.redo.clear();
        self.seen = after.to_string();
        self.run = change.map(|c| match c.run {
            Run::Typing { .. } => (c.run, c.end),
            Run::Deleting => (c.run, c.start),
        });
    }

    pub fn step(&mut self, current: &str, step: Step) -> Option<String> {
        if current != self.seen {
            *self = Self::default();
            return None;
        }
        let (from, to) = match step {
            Step::Undo => (&mut self.undo, &mut self.redo),
            Step::Redo => (&mut self.redo, &mut self.undo),
        };
        let value = from.pop()?;
        push(to, current.to_string());
        self.seen = value.clone();
        self.run = None;
        Some(value)
    }
}

/// One character typed (over a selection, maybe) or deleted.
#[derive(Debug, Clone, Copy)]
struct Change {
    run: Run,
    /// Its bytes in the new value (typing) or the old one (deleting).
    start: usize,
    end: usize,
    /// Typed over a selection: a step of its own, which the next characters join.
    replaced: bool,
}

fn change(before: &str, after: &str) -> Option<Change> {
    let prefix = before
        .char_indices()
        .zip(after.chars())
        .find(|((_, a), b)| a != b)
        .map_or(before.len().min(after.len()), |((i, _), _)| i);
    let room = before.len().min(after.len()) - prefix;
    let suffix = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .scan(0, |sum, n| {
            *sum += n;
            (*sum <= room).then_some(*sum)
        })
        .last()
        .unwrap_or(0);
    let removed = &before[prefix..before.len() - suffix];
    let inserted = &after[prefix..after.len() - suffix];
    let one = |s: &str| s.chars().count() == 1;
    if one(inserted) {
        Some(Change {
            run: Run::Typing {
                space: inserted.chars().all(char::is_whitespace),
            },
            start: prefix,
            end: prefix + inserted.len(),
            replaced: !removed.is_empty(),
        })
    } else if inserted.is_empty() && one(removed) {
        Some(Change {
            run: Run::Deleting,
            start: prefix,
            end: prefix + removed.len(),
            replaced: false,
        })
    } else {
        None
    }
}

trait Bytes {
    fn bytes(&self) -> usize;
}

impl Bytes for State {
    fn bytes(&self) -> usize {
        self.text.len()
    }
}

impl Bytes for String {
    fn bytes(&self) -> usize {
        self.len()
    }
}

/// Drops the oldest steps past [`DEPTH`] or [`BUDGET`]; the newest is always kept.
fn push<T: Bytes>(stack: &mut Vec<T>, value: T) {
    stack.push(value);
    let mut over = stack.len().saturating_sub(DEPTH);
    let mut total: usize = stack[over..].iter().map(Bytes::bytes).sum();
    while total > BUDGET && over < stack.len() - 1 {
        total -= stack[over].bytes();
        over += 1;
    }
    stack.drain(..over);
}

pub fn binding<M>(
    key: &KeyPress,
    message: impl FnOnce(Step) -> M,
) -> Option<text_editor::Binding<M>> {
    step(key).map(|s| text_editor::Binding::Custom(message(s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Modifiers, key::Code, key::Physical};
    use iced::widget::text_editor::Motion;

    fn typed(h: &mut History, c: &mut Content, s: &str) {
        for ch in s.chars() {
            let edit = if ch == '\n' {
                Edit::Enter
            } else {
                Edit::Insert(ch)
            };
            h.perform(c, Action::Edit(edit));
        }
    }

    #[test]
    fn typing_is_undone_a_word_at_a_time_and_redone() {
        let mut h = History::default();
        let mut c = Content::new();
        typed(&mut h, &mut c, "hello big world");
        assert!(h.step(&mut c, Step::Undo));
        assert_eq!(c.text(), "hello big ");
        assert!(h.step(&mut c, Step::Undo));
        assert_eq!(c.text(), "hello ");
        assert!(h.step(&mut c, Step::Undo));
        assert_eq!(c.text(), "");
        assert!(!h.step(&mut c, Step::Undo));
        assert!(h.step(&mut c, Step::Redo));
        assert!(h.step(&mut c, Step::Redo));
        assert_eq!(c.text(), "hello big ");
        // The cursor comes back where the text ends, so typing goes on there.
        typed(&mut h, &mut c, "cat");
        assert_eq!(c.text(), "hello big cat");
        assert!(!h.step(&mut c, Step::Redo), "a new edit drops the redo");
    }

    #[test]
    fn deletions_paste_and_moves_are_steps_of_their_own() {
        let mut h = History::default();
        let mut c = Content::new();
        typed(&mut h, &mut c, "abc");
        h.edit(&mut c, |c| {
            c.perform(Action::Edit(Edit::Paste(std::sync::Arc::new("XYZ".into()))))
        });
        for _ in 0..2 {
            h.perform(&mut c, Action::Edit(Edit::Backspace));
        }
        assert_eq!(c.text(), "abcX");
        h.perform(&mut c, Action::Move(Motion::DocumentStart));
        typed(&mut h, &mut c, ">");
        assert_eq!(c.text(), ">abcX");
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "abcX");
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "abcXYZ");
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "abc");
        // Backspace with nothing before the cursor makes no step.
        h.perform(&mut c, Action::Move(Motion::DocumentStart));
        h.perform(&mut c, Action::Edit(Edit::Backspace));
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "");
    }

    #[test]
    fn typing_over_a_selection_is_one_step() {
        let mut h = History::default();
        let mut c = Content::new();
        typed(&mut h, &mut c, "abc");
        h.perform(&mut c, Action::SelectAll);
        typed(&mut h, &mut c, "xyz");
        assert_eq!(c.text(), "xyz");
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "abc");
    }

    #[test]
    fn a_trailing_line_break_comes_back_and_takes_typing() {
        let mut h = History::default();
        let mut c = Content::new();
        typed(&mut h, &mut c, "one\n");
        h.edit(&mut c, |c| {
            c.perform(Action::Edit(Edit::Paste(std::sync::Arc::new("two".into()))))
        });
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "one\n");
        typed(&mut h, &mut c, "x");
        assert_eq!(c.text(), "one\nx");
    }

    #[test]
    fn long_texts_are_kept_within_the_budget() {
        let mut stack = Vec::new();
        for i in 0..5 {
            push(&mut stack, format!("{i}").repeat(BUDGET / 2));
        }
        assert_eq!(stack.len(), 2);
        assert!(stack[1].starts_with('4'));
        push(&mut stack, "x".repeat(BUDGET * 2));
        assert_eq!(stack.len(), 1, "the newest is kept whatever its size");
        let mut small = Vec::new();
        for i in 0..DEPTH + 5 {
            push(&mut small, i.to_string());
        }
        assert_eq!(small.len(), DEPTH);
        assert_eq!(small[0], "5");
    }

    #[test]
    fn lines_come_back_whole() {
        let mut h = History::default();
        let mut c = Content::new();
        typed(&mut h, &mut c, "one\ntwo");
        h.perform(&mut c, Action::SelectAll);
        h.perform(&mut c, Action::Edit(Edit::Backspace));
        assert_eq!(c.text(), "");
        h.step(&mut c, Step::Undo);
        assert_eq!(c.text(), "one\ntwo");
    }

    fn typed_into(h: &mut TextHistory, value: &mut String, s: &str) {
        for ch in s.chars() {
            let next = format!("{value}{ch}");
            h.record(value, &next);
            *value = next;
        }
    }

    #[test]
    fn a_field_is_undone_a_word_at_a_time() {
        let mut h = TextHistory::default();
        let mut v = String::new();
        typed_into(&mut h, &mut v, "привіт big world");
        for back in ["привіт big ", "привіт "] {
            v = h.step(&v, Step::Undo).unwrap();
            assert_eq!(v, back);
        }
        // Two backspaces are one step.
        for _ in 0..2 {
            let mut next = v.clone();
            next.pop();
            h.record(&v, &next);
            v = next;
        }
        assert_eq!(v, "приві");
        v = h.step(&v, Step::Undo).unwrap();
        assert_eq!(v, "привіт ");
        v = h.step(&v, Step::Redo).unwrap();
        assert_eq!(v, "приві");
        v = h.step(&v, Step::Undo).unwrap();
        v = h.step(&v, Step::Undo).unwrap();
        assert_eq!(v, "");
        assert_eq!(h.step(&v, Step::Undo), None);
        // Typing again where the cursor was moved starts its own step.
        typed_into(&mut h, &mut v, "ab");
        h.record("ab", "xab");
        assert_eq!(h.step("xab", Step::Undo).as_deref(), Some("ab"));
        // A paste is a step of its own.
        h.record("ab", "ab pasted");
        assert_eq!(h.step("ab pasted", Step::Undo).as_deref(), Some("ab"));
    }

    #[test]
    fn typing_over_a_selected_value_is_one_step() {
        let mut h = TextHistory::default();
        let mut v = String::new();
        typed_into(&mut h, &mut v, "abc");
        h.record("abc", "x");
        v = "x".into();
        typed_into(&mut h, &mut v, "yz");
        assert_eq!(h.step("xyz", Step::Undo).as_deref(), Some("abc"));
    }

    #[test]
    fn a_value_set_another_way_starts_the_history_over() {
        let mut h = TextHistory::default();
        let mut v = String::new();
        typed_into(&mut h, &mut v, "sent");
        // Sent: the field is cleared without typing, then the same text is pasted again.
        h.record("", "sent");
        assert_eq!(h.step("sent", Step::Undo).as_deref(), Some(""));
        assert_eq!(h.step("", Step::Undo), None);
        h.record("", "x");
        h.record("x", "");
        assert_eq!(h.step("", Step::Undo).as_deref(), Some("x"));
        assert_eq!(h.step("x", Step::Undo).as_deref(), Some(""));
        typed_into(&mut h, &mut String::new(), "n");
        assert_eq!(h.step("n", Step::Undo).as_deref(), Some(""));
    }

    fn press(key: &str, code: Code, modifiers: Modifiers) -> KeyPress {
        KeyPress {
            key: Key::Character(key.into()),
            modified_key: Key::Character(key.into()),
            physical_key: Physical::Code(code),
            modifiers,
            text: None,
            status: text_editor::Status::Focused { is_hovered: false },
        }
    }

    #[test]
    fn command_z_undoes_on_any_layout() {
        let cmd = Modifiers::COMMAND;
        assert_eq!(step(&press("z", Code::KeyZ, cmd)), Some(Step::Undo));
        assert_eq!(step(&press("я", Code::KeyZ, cmd)), Some(Step::Undo));
        assert_eq!(
            step(&press("Z", Code::KeyZ, cmd | Modifiers::SHIFT)),
            Some(Step::Redo)
        );
        assert_eq!(step(&press("z", Code::KeyZ, Modifiers::empty())), None);
        assert_eq!(step(&press("z", Code::KeyZ, cmd | Modifiers::ALT)), None);
        assert_eq!(
            step(&press("y", Code::KeyY, cmd)),
            (!cfg!(target_os = "macos")).then_some(Step::Redo)
        );
    }
}
