//! The chat composer's logic, kept apart from the view so it can be tested: the `@mention`
//! being typed, the people it can complete to, picked mentions turned into the wire markup
//! (and back, to edit a message), and files pasted or dropped as attachments.
//!
//! The editor shows a mention as `@Name`, as the official app does; the markup
//! (`@mention(type=user&id=…&name=…)`) is written only when the message is sent.

use std::path::Path;

use iced::widget::text_editor::{self, Action, Edit, Motion};
use kumo_core::chat::markdown::mention_markup;
use kumo_core::chat::{
    Attachment, MAX_ATTACHMENTS, MemberRow, TextSpan, VIDEO_MAX_BYTES, mime_from_name,
    parse_mentions,
};

/// How many people the autocomplete lists.
pub const SUGGESTIONS: usize = 6;
/// The longest `@query` still treated as a mention being typed.
const MAX_QUERY: usize = 40;

/// A mention picked from the autocomplete: `@{name}` in the editor, `markup` on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub name: String,
    pub markup: String,
}

/// Someone (or `@here` / `@channel`) the autocomplete offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// `user`, `here` or `channel`.
    pub kind: String,
    pub user_id: String,
    pub name: String,
    pub avatar: String,
}

impl Candidate {
    pub fn picked(&self) -> Picked {
        Picked {
            name: self.name.clone(),
            markup: mention_markup(&self.kind, &self.user_id, &self.name),
        }
    }
}

/// The open conversation's composer.
#[derive(Default)]
pub struct Composer {
    pub editor: text_editor::Content,
    history: crate::undo::History,
    pub picked: Vec<Picked>,
    pub files: Vec<Attached>,
    /// The highlighted autocomplete row.
    pub highlight: usize,
    /// The autocomplete was dismissed (Escape) for the `@` at this byte of this line.
    pub dismissed: Option<(usize, usize)>,
    pub emoji_open: bool,
    pub emoji_query: String,
    pub emoji_group: usize,
    pub gifs: GifPicker,
}

/// The GIF picker: Giphy's trending GIFs, or a search, as the official composer has it.
#[derive(Default)]
pub struct GifPicker {
    pub open: bool,
    pub query: String,
    pub found: Vec<kumo_core::chat::gifs::Gif>,
    pub next_offset: u32,
    pub reached_end: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// How far its list is scrolled: only the previews in sight move.
    pub scroll_y: f32,
    /// The newest search; a slower answer to an older one is dropped, and a search waits a
    /// moment for typing to stop.
    pub latest: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl GifPicker {
    /// A new search (or the next page of this one); returns its number.
    pub fn next_search(&self) -> u64 {
        self.latest
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    pub fn is_latest(&self, search: u64) -> bool {
        self.latest.load(std::sync::atomic::Ordering::SeqCst) == search
    }
}

impl Composer {
    pub fn text(&self) -> String {
        self.editor.text()
    }

    pub fn is_empty(&self) -> bool {
        self.text().trim().is_empty() && self.files.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self {
            emoji_group: self.emoji_group,
            // A search still on its way is not the latest any more.
            gifs: GifPicker {
                latest: {
                    self.gifs.next_search();
                    self.gifs.latest.clone()
                },
                ..GifPicker::default()
            },
            ..Self::default()
        };
    }

    /// The text to send, with picked mentions as markup.
    pub fn wire_text(&self) -> String {
        encode(self.text().trim(), &self.picked)
    }

    /// The `@query` before the cursor, unless the user dismissed it: (line, byte of `@`, query).
    pub fn mention_query(&self) -> Option<(usize, usize, String)> {
        let cursor = self.editor.cursor();
        if cursor.selection.is_some() {
            return None;
        }
        let line = self.editor.line(cursor.position.line)?;
        let (at, query) = mention_query(&line.text, cursor.position.column)?;
        (self.dismissed != Some((cursor.position.line, at)))
            .then(|| (cursor.position.line, at, query.to_string()))
    }

    /// Replaces the `@query` before the cursor with the candidate's `@Name `.
    pub fn complete(&mut self, candidate: &Candidate) {
        let Some((_, _, query)) = self.mention_query() else {
            return;
        };
        let name = format!("@{} ", candidate.name);
        self.history.edit(&mut self.editor, |editor| {
            for _ in 0..query.chars().count() + 1 {
                editor.perform(Action::Select(Motion::Left));
            }
            editor.perform(Action::Edit(Edit::Paste(std::sync::Arc::new(name))));
        });
        let picked = candidate.picked();
        if !self.picked.contains(&picked) {
            self.picked.push(picked);
        }
        self.highlight = 0;
    }

    /// Inserts text at the cursor (replacing a selection).
    pub fn paste(&mut self, text: &str) {
        let text = std::sync::Arc::new(text.into());
        self.history.edit(&mut self.editor, |editor| {
            editor.perform(Action::Edit(Edit::Paste(text)));
        });
    }

    pub fn perform(&mut self, action: Action) {
        self.history.perform(&mut self.editor, action);
    }

    /// Whether the text changed.
    pub fn step(&mut self, step: crate::undo::Step) -> bool {
        self.history.step(&mut self.editor, step)
    }

    /// For a text put in from elsewhere (a draft).
    pub fn set_text(&mut self, text: &str) {
        self.editor = text_editor::Content::with_text(text);
        self.editor.perform(Action::Move(Motion::DocumentEnd));
        self.history = crate::undo::History::default();
    }

    /// Adds files, keeping at most [`MAX_ATTACHMENTS`]; returns how many did not fit.
    pub fn attach(&mut self, files: impl IntoIterator<Item = Attachment>) -> usize {
        let mut dropped = 0;
        for f in files {
            if self.files.len() < MAX_ATTACHMENTS {
                self.files.push(Attached::new(f));
            } else {
                dropped += 1;
            }
        }
        dropped
    }
}

/// A sent message being edited in its own place in the conversation, as the official app
/// does it: its text with mentions shown as `@Name`.
pub struct InlineEdit {
    pub id: i64,
    pub editor: text_editor::Content,
    history: crate::undo::History,
    picked: Vec<Picked>,
}

impl InlineEdit {
    /// Starts editing message `id`, whose wire text is `text`, with the cursor at its end.
    pub fn new(id: i64, text: &str, name_of: impl Fn(&str) -> Option<String>) -> Self {
        let (shown, picked) = decode(text, name_of);
        let mut editor = text_editor::Content::with_text(&shown);
        editor.perform(Action::Move(Motion::DocumentEnd));
        Self {
            id,
            editor,
            history: crate::undo::History::default(),
            picked,
        }
    }

    pub fn perform(&mut self, action: Action) {
        self.history.perform(&mut self.editor, action);
    }

    pub fn step(&mut self, step: crate::undo::Step) {
        self.history.step(&mut self.editor, step);
    }

    /// The text to save, with the mentions as markup again.
    pub fn wire_text(&self) -> String {
        encode(self.editor.text().trim(), &self.picked)
    }
}

/// A plain message box of several lines with its own undo.
#[derive(Default)]
pub struct Draft {
    editor: text_editor::Content,
    history: crate::undo::History,
}

impl Draft {
    pub fn perform(&mut self, action: Action) {
        self.history.perform(&mut self.editor, action);
    }

    pub fn step(&mut self, step: crate::undo::Step) {
        self.history.step(&mut self.editor, step);
    }

    pub fn editor(&self) -> &text_editor::Content {
        &self.editor
    }

    pub fn text(&self) -> String {
        self.editor.text()
    }

    pub fn is_blank(&self) -> bool {
        self.text().trim().is_empty()
    }

    /// Puts `text` in, with the cursor at its end, as one step to undo.
    pub fn set(&mut self, text: &str) {
        self.history.edit(&mut self.editor, |e| {
            *e = text_editor::Content::with_text(text);
            e.perform(Action::Move(Motion::DocumentEnd));
        });
    }

    /// The text, leaving the box empty with no history.
    pub fn take(&mut self) -> String {
        std::mem::take(self).text()
    }
}

/// Whether a message can be edited: its text, not a file it carries (Sendbird keeps a file
/// message's name in its text, and editing that only renames the file).
pub fn editable(file_url: &str) -> bool {
    file_url.is_empty()
}

/// A message's text worth showing: not a file message's own file name.
pub fn caption<'a>(text: &'a str, file_url: &str, file_name: &str) -> &'a str {
    let t = text.trim();
    if !file_url.is_empty() && (t == file_name.trim() || t.is_empty()) {
        ""
    } else {
        text
    }
}

/// Unsent previews must bypass the persistent image cache.
pub const PENDING: &str = "kumo-pending:";

/// A file attached and not sent yet, with the link its preview is cached and opened by.
#[derive(Debug, Clone)]
pub struct Attached {
    /// Shared with the preview's decode, so a large video is not copied for it.
    pub file: std::sync::Arc<Attachment>,
    pub preview: Option<String>,
}

impl Attached {
    /// The link is a number of its own, not a hash: hashing a large file would stall the UI, and
    /// a hash could be shared.
    pub fn new(file: Attachment) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            preview: has_picture(&file)
                .then(|| format!("{PENDING}{}", NEXT.fetch_add(1, Ordering::Relaxed))),
            file: std::sync::Arc::new(file),
        }
    }

    pub fn into_file(self) -> Attachment {
        std::sync::Arc::unwrap_or_clone(self.file)
    }
}

impl std::ops::Deref for Attached {
    type Target = Attachment;
    fn deref(&self) -> &Attachment {
        &self.file
    }
}

/// The same file, whatever its preview link.
impl PartialEq for Attached {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file
    }
}

impl Eq for Attached {}

impl PartialEq<Attachment> for Attached {
    fn eq(&self, other: &Attachment) -> bool {
        *self.file == *other
    }
}

pub fn is_pending(url: &str) -> bool {
    url.starts_with(PENDING)
}

fn kind(f: &Attachment, kind: &str) -> bool {
    f.mime_type.starts_with(kind) || mime_from_name(&f.name).starts_with(kind)
}

pub fn is_video(f: &Attachment) -> bool {
    kind(f, "video/")
}

fn has_picture(f: &Attachment) -> bool {
    // The picture decoders cannot draw SVG.
    let svg = f.mime_type == "image/svg+xml" || mime_from_name(&f.name) == "image/svg+xml";
    // Typed by its name alone (a PSD or a camera's raw file is sent as octet-stream).
    let picture_name = f.name.rsplit_once('.').is_some_and(|(_, ext)| {
        crate::ui::chat::PICTURE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    });
    ((kind(f, "image/") || picture_name) && !svg)
        || (crate::video_preview::SUPPORTED && is_video(f))
        || (cfg!(target_os = "macos") && kind(f, "application/pdf"))
}

/// The mention being typed at byte `column` of `line`: the byte where its `@` is and the text
/// after it. An `@` counts at the start of a line or after a space or punctuation (not in
/// `ann@example.com`), and the query has no whitespace.
pub fn mention_query(line: &str, column: usize) -> Option<(usize, &str)> {
    let before = line.get(..column.min(line.len()))?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.len() > MAX_QUERY || query.contains(char::is_whitespace) {
        return None;
    }
    let boundary = before[..at]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    boundary.then_some((at, query))
}

/// People to offer for `query`: the conversation's members first, then the rest of the space;
/// names starting with the query (or a word of the name starting with it) before names that
/// merely contain it. `@here` and `@channel` are offered in channels.
pub fn candidates<'a>(
    members: impl IntoIterator<Item = &'a MemberRow>,
    directory: impl IntoIterator<Item = (String, String, String)>,
    self_id: &str,
    query: &str,
    channel: bool,
) -> Vec<Candidate> {
    let q = query.to_lowercase();
    let mut out: Vec<(u8, usize, Candidate)> = Vec::new();
    let mut add = |c: Candidate, order: usize| {
        if c.kind == "user"
            && (c.user_id == self_id
                || c.name.trim().is_empty()
                || out.iter().any(|(.., o)| o.user_id == c.user_id))
        {
            return;
        }
        let name = c.name.to_lowercase();
        let rank = if q.is_empty() || name.starts_with(&q) {
            0
        } else if name.split_whitespace().any(|w| w.starts_with(&q)) {
            1
        } else if name.contains(&q) {
            2
        } else {
            return;
        };
        out.push((rank, order, c));
    };
    let mut order = 0;
    for m in members {
        add(
            Candidate {
                kind: "user".into(),
                user_id: m.user_id.clone(),
                name: m.nickname.clone(),
                avatar: m.profile_url.clone(),
            },
            order,
        );
        order += 1;
    }
    if !q.is_empty() {
        for (user_id, name, avatar) in directory {
            // Everyone else in the space sorts after the members.
            add(
                Candidate {
                    kind: "user".into(),
                    user_id,
                    name,
                    avatar,
                },
                10_000 + order,
            );
            order += 1;
        }
    }
    if channel {
        for kind in ["here", "channel"] {
            if kind.starts_with(&q) {
                out.push((
                    0,
                    usize::MAX,
                    Candidate {
                        kind: kind.into(),
                        user_id: String::new(),
                        name: kind.into(),
                        avatar: String::new(),
                    },
                ));
            }
        }
    }
    out.sort_by_key(|c| (c.0, c.1));
    out.into_iter().take(SUGGESTIONS).map(|(.., c)| c).collect()
}

/// Writes each `@Name` of a picked mention as its markup; longer names first, so `@Ann Lee`
/// wins over `@Ann`.
pub fn encode(text: &str, picked: &[Picked]) -> String {
    let mut by_length: Vec<&Picked> = picked.iter().collect();
    by_length.sort_by_key(|p| std::cmp::Reverse(p.name.len()));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        for p in &by_length {
            if let Some(after) = rest[1..].strip_prefix(p.name.as_str()) {
                out.push_str(&p.markup);
                rest = after;
                continue 'scan;
            }
        }
        out.push('@');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// The editor text for a message (`@Name` for each mention) and the mentions it holds.
pub fn decode(text: &str, name_of: impl Fn(&str) -> Option<String>) -> (String, Vec<Picked>) {
    let mut shown = String::with_capacity(text.len());
    let mut picked: Vec<Picked> = Vec::new();
    let mentions = kumo_core::chat::markdown::mentions(text);
    let mut found = mentions.into_iter();
    for span in parse_mentions(text, name_of) {
        match span {
            TextSpan::Text(t) => shown.push_str(&t),
            TextSpan::Mention { user_id, display } => {
                let kind = found.next().map_or("user".into(), |(_, m)| m.kind);
                let name = display.trim_start_matches('@').to_string();
                shown.push_str(&display);
                let p = Picked {
                    markup: mention_markup(&kind, &user_id, &name),
                    name,
                };
                if !picked.contains(&p) {
                    picked.push(p);
                }
            }
        }
    }
    (shown, picked)
}

/// A file from disk (dropped on the window or copied in the file manager).
pub fn load_file(path: &Path) -> Result<Attachment, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let meta = std::fs::metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{name} is a folder"));
    }
    if meta.len() > VIDEO_MAX_BYTES {
        return Err(format!(
            "{name} is {} MB; files can be up to {} MB",
            meta.len() / 1024 / 1024,
            VIDEO_MAX_BYTES / 1024 / 1024
        ));
    }
    Ok(Attachment {
        mime_type: mime_from_name(&name).to_string(),
        data: std::fs::read(path).map_err(|e| format!("{name}: {e}"))?,
        name,
    })
}

/// What Cmd/Ctrl+V pastes into the composer.
#[derive(Debug, Clone)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Clip {
    /// Files copied in the file manager, or a copied picture (a screenshot) as PNG.
    Files(Vec<Result<Attachment, String>>),
    Text(String),
    Empty,
    /// No clipboard access here (Wayland without X); iced's own clipboard reads the text.
    Unavailable,
}

/// Reads the clipboard: files first, then text (an app that copies text often adds a picture
/// of it too), then a picture. Blocking; run it off the UI thread.
#[cfg(target_arch = "wasm32")]
pub fn read_clipboard() -> Clip {
    Clip::Unavailable
}

/// Reads the clipboard: files first, then text (an app that copies text often adds a picture
/// of it too), then a picture. Blocking; run it off the UI thread.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_clipboard() -> Clip {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return Clip::Unavailable;
    };
    if let Ok(paths) = clipboard.get().file_list()
        && !paths.is_empty()
    {
        return Clip::Files(paths.iter().map(|p| load_file(p)).collect());
    }
    if let Ok(text) = clipboard.get_text()
        && !text.is_empty()
    {
        return Clip::Text(text);
    }
    match clipboard.get_image() {
        Ok(img) => Clip::Files(vec![png(img.width, img.height, img.bytes.into_owned())]),
        Err(_) => Clip::Empty,
    }
}

/// A copied picture (RGBA) as a PNG attachment.
#[cfg(not(target_arch = "wasm32"))]
fn png(width: usize, height: usize, rgba: Vec<u8>) -> Result<Attachment, String> {
    let rgba = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or("the copied picture could not be read")?;
    let mut data = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(
            &mut std::io::Cursor::new(&mut data),
            image::ImageFormat::Png,
        )
        .map_err(|e| e.to_string())?;
    Ok(Attachment {
        name: "Pasted image.png".into(),
        mime_type: "image/png".into(),
        data,
    })
}

/// "12 KB", "3.4 MB".
pub fn size_label(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_keeps_its_lines_and_undoes_a_set() {
        let mut d = Draft::default();
        assert!(d.is_blank());
        d.set("first\nsecond");
        assert_eq!(d.text(), "first\nsecond");
        d.perform(Action::Edit(Edit::Enter));
        d.perform(Action::Edit(Edit::Insert('3')));
        assert_eq!(d.text(), "first\nsecond\n3");
        d.step(crate::undo::Step::Undo);
        assert_eq!(d.text(), "first\nsecond\n");
        d.step(crate::undo::Step::Undo);
        assert_eq!(d.text(), "first\nsecond");
        d.step(crate::undo::Step::Undo);
        assert!(d.is_blank());
        d.set("x");
        assert_eq!(d.take(), "x");
        assert!(d.is_blank());
        d.step(crate::undo::Step::Undo);
        assert!(d.is_blank(), "a sent message leaves nothing to undo");
    }

    #[test]
    fn a_gif_search_on_its_way_is_dropped_after_a_clear() {
        let mut c = Composer::default();
        let search = c.gifs.next_search();
        c.clear();
        assert!(!c.gifs.is_latest(search));
    }

    fn member(id: &str, name: &str) -> MemberRow {
        MemberRow {
            user_id: id.into(),
            nickname: name.into(),
            profile_url: String::new(),
            is_online: false,
        }
    }

    #[test]
    fn finds_the_mention_being_typed() {
        assert_eq!(mention_query("hi @an", 6), Some((3, "an")));
        assert_eq!(mention_query("@", 1), Some((0, "")));
        assert_eq!(mention_query("(@bo", 4), Some((1, "bo")));
        assert_eq!(mention_query("mail ann@example.com", 20), None);
        assert_eq!(mention_query("hi @ann lee", 11), None);
        assert_eq!(mention_query("hi @ann lee", 7), Some((3, "ann")));
        assert_eq!(mention_query("no mention", 10), None);
        assert_eq!(
            mention_query("привіт @Ол", "привіт @Ол".len()),
            Some((13, "Ол"))
        );
    }

    #[test]
    fn ranks_members_before_the_space_and_prefixes_first() {
        let members = [
            member("me", "Me Myself"),
            member("u1", "Lee Ann"),
            member("u2", "Ann Smith"),
        ];
        let directory = vec![
            ("u3".to_string(), "Annabel".to_string(), String::new()),
            ("u2".to_string(), "Ann Smith".to_string(), String::new()),
        ];
        let found = candidates(&members, directory, "me", "ann", false);
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ann Smith", "Annabel", "Lee Ann"]);
        // An empty query lists the members only, without me.
        let all = candidates(&members, Vec::new(), "me", "", true);
        let names: Vec<_> = all.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Lee Ann", "Ann Smith", "here", "channel"]);
        assert!(candidates(&members, Vec::new(), "me", "he", false).is_empty());
    }

    #[test]
    fn picked_mentions_become_markup_and_come_back() {
        let ann = Candidate {
            kind: "user".into(),
            user_id: "u2".into(),
            name: "Ann".into(),
            avatar: String::new(),
        };
        let ann_lee = Candidate {
            user_id: "u3".into(),
            name: "Ann Lee".into(),
            ..ann.clone()
        };
        let here = Candidate {
            kind: "here".into(),
            user_id: String::new(),
            name: "here".into(),
            avatar: String::new(),
        };
        let picked = [ann.picked(), ann_lee.picked(), here.picked()];
        let wire = encode("@Ann Lee and @Ann, @here! mail a@b", &picked);
        assert_eq!(
            wire,
            "@mention(type=user&id=u3&name=Ann%20Lee) and @mention(type=user&id=u2&name=Ann), \
             @mention(type=here)! mail a@b"
        );
        let (shown, back) = decode(&wire, |_| None);
        assert_eq!(shown, "@Ann Lee and @Ann, @here! mail a@b");
        assert_eq!(encode(&shown, &back), wire);
    }

    #[test]
    fn completes_and_sends_through_the_editor() {
        let mut c = Composer::default();
        c.paste("hey @an");
        let (_, _, q) = c.mention_query().unwrap();
        assert_eq!(q, "an");
        c.complete(&Candidate {
            kind: "user".into(),
            user_id: "u2".into(),
            name: "Ann".into(),
            avatar: String::new(),
        });
        c.paste("look");
        assert_eq!(c.text(), "hey @Ann look");
        assert!(c.mention_query().is_none());
        assert_eq!(c.wire_text(), "hey @mention(type=user&id=u2&name=Ann) look");
    }

    #[test]
    fn a_picked_mention_and_a_paste_are_undone_whole() {
        use crate::undo::Step;
        let mut c = Composer::default();
        c.perform(Action::Edit(Edit::Insert('@')));
        c.perform(Action::Edit(Edit::Insert('a')));
        c.complete(&Candidate {
            kind: "user".into(),
            user_id: "u2".into(),
            name: "Ann".into(),
            avatar: String::new(),
        });
        c.paste("hi there");
        assert_eq!(c.text(), "@Ann hi there");
        assert!(c.step(Step::Undo));
        assert_eq!(c.text(), "@Ann ");
        assert!(c.step(Step::Undo));
        assert_eq!(c.text(), "@a");
        // The cursor is back after the query, so the list offers it again.
        assert_eq!(c.mention_query().map(|q| q.2).as_deref(), Some("a"));
        // A sent message (a cleared composer) cannot be undone back.
        c.clear();
        assert!(!c.step(Step::Undo));
        c.set_text("draft");
        assert!(!c.step(Step::Undo));
        assert_eq!(c.text(), "draft");
    }

    #[test]
    fn an_edit_shows_names_and_saves_markup() {
        let e = InlineEdit::new(7, "again @mention(type=user&id=u2&name=Ann) ", |_| None);
        assert_eq!(e.editor.text(), "again @Ann ");
        assert_eq!(e.wire_text(), "again @mention(type=user&id=u2&name=Ann)");
    }

    #[test]
    fn a_file_message_shows_and_edits_no_file_name() {
        assert_eq!(caption("clip.mp4", "https://f/clip.mp4", "clip.mp4"), "");
        assert_eq!(caption("", "https://f/clip.mp4", "clip.mp4"), "");
        assert_eq!(
            caption("look at this", "https://f/a.png", "a.png"),
            "look at this"
        );
        assert_eq!(caption("clip.mp4", "", ""), "clip.mp4");
        assert!(editable(""));
        assert!(!editable("https://f/clip.mp4"));
    }

    #[test]
    fn attachments_are_capped_and_files_typed() {
        let mut c = Composer::default();
        let file = |n: usize| Attachment {
            name: format!("{n}.txt"),
            mime_type: "text/plain".into(),
            data: vec![0; 3],
        };
        assert_eq!(c.attach((0..12).map(file)), 2);
        assert_eq!(c.files.len(), MAX_ATTACHMENTS);
        let dir = std::env::temp_dir().join(format!("kumo-composer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Shot.PNG");
        std::fs::write(&path, b"png").unwrap();
        let a = load_file(&path).unwrap();
        assert_eq!(
            (a.name.as_str(), a.mime_type.as_str()),
            ("Shot.PNG", "image/png")
        );
        assert!(load_file(&dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(size_label(10), "1 KB");
        let pasted = png(2, 1, vec![255; 8]).unwrap();
        assert!(pasted.data.starts_with(b"\x89PNG"));
        assert!(png(2, 2, vec![0; 4]).is_err());
        assert_eq!(size_label(3 * 1024 * 1024 + 400_000), "3.4 MB");
    }

    #[test]
    fn pictures_attached_have_a_pending_link() {
        let file = |name: &str, mime: &str| {
            Attached::new(Attachment {
                name: name.into(),
                mime_type: mime.into(),
                data: vec![1; 3],
            })
        };
        let photo = file("a.png", "image/png");
        let url = photo.preview.clone().unwrap();
        assert!(is_pending(&url));
        assert_eq!(photo.clone().preview, Some(url.clone()));
        // The same file attached again is another attachment, with a link of its own.
        let again = file("a.png", "image/png");
        assert_ne!(again.preview, Some(url));
        assert_eq!(again, photo);
        assert!(file("shot.jpg", "").preview.is_some());
        assert!(
            file("IMG_1.DNG", "application/octet-stream")
                .preview
                .is_some()
        );
        assert!(file("notes.txt", "text/plain").preview.is_none());
        assert!(file("logo.svg", "image/svg+xml").preview.is_none());
        assert_eq!(
            file("clip.mp4", "video/mp4").preview.is_some(),
            crate::video_preview::SUPPORTED
        );
        assert!(!is_pending("https://file.sendbird.com/a.png"));
    }
}
