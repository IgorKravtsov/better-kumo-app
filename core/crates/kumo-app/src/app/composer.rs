//! The message composer: typing, mentions, emoji, GIFs and files.

use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use kumo_core::chat::{Attachment, OutgoingMessage};

use super::{App, Message, Screen};
use crate::backend::Backend;
use crate::composer::{self, Attached};
use crate::ui;
use crate::undo::Field;

/// The composer's text changed: the mention list starts over, and the others see the typing.
fn typed(m: &mut super::state::Main, backend: &Arc<Backend>) -> Task<Message> {
    m.chat.composer.highlight = 0;
    let typing = !m.chat.composer.text().trim().is_empty();
    let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
        return Task::none();
    };
    Task::perform(
        backend.run(async move {
            engine.set_typing(&url, typing).await;
            Ok(())
        }),
        |_: Result<(), String>| Message::Tick,
    )
}

/// The text a one-line field shows, where it is open.
fn field_value(m: &mut super::state::Main, field: Field) -> Option<&mut String> {
    Some(match field {
        Field::ThreadReply => &mut m.chat.thread.as_mut()?.draft,
        Field::EmojiSearch => &mut m.chat.composer.emoji_query,
        Field::GifSearch => &mut m.chat.composer.gifs.query,
        Field::ReactionSearch => &mut m.chat.reaction_picker.as_mut()?.query,
        Field::FloorMessage { public } => &mut m.session_drafts[usize::from(public)],
        Field::ChatSearch => &mut m.chat_query,
    })
}

impl App {
    fn attach_errors(&mut self, errors: Vec<String>, left_out: usize) {
        if left_out > 0 {
            self.toast(
                format!(
                    "{left_out} file{} not attached",
                    if left_out == 1 { "" } else { "s" }
                ),
                format!(
                    "A message takes up to {} files.",
                    kumo_core::chat::MAX_ATTACHMENTS
                ),
            );
        }
        for e in errors {
            self.toast("Could not attach the file", e);
        }
    }

    /// A composer's message; a change to what it holds saves its draft once typing pauses.
    pub(super) fn update_composer(&mut self, message: Message) -> Task<Message> {
        let fingerprint = |app: &Self| match &app.screen {
            Screen::Main(m) => Some((
                m.chat.open.clone(),
                m.chat.composer.text(),
                m.chat
                    .composer
                    .files
                    .iter()
                    .map(|f| (f.name.clone(), f.data.len()))
                    .collect::<Vec<_>>(),
            )),
            _ => None,
        };
        let changes = matches!(
            &message,
            Message::Compose(a) if a.is_edit()
        ) || matches!(
            message,
            Message::MentionPick(..)
                | Message::ComposeStep(..)
                | Message::InsertEmoji(..)
                | Message::Pasted(..)
                | Message::PasteText(..)
                | Message::FileLoaded(..)
                | Message::RemoveFile(..)
        );
        let before = changes.then(|| fingerprint(self));
        let task = self.composer_message(message);
        if changes
            && before != Some(fingerprint(self))
            && let Screen::Main(m) = &mut self.screen
            && m.chat.open.is_some()
        {
            m.chat.draft_edits += 1;
            let edit = m.chat.draft_edits;
            let save = Task::perform(crate::os::sleep(DRAFT_PAUSE), move |_| {
                Message::DraftAutosave(edit)
            });
            return Task::batch([task, save]);
        }
        task
    }

    fn composer_message(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::Compose(action) => {
                let edit = action.is_edit();
                m.chat.composer.perform(action);
                if edit {
                    return typed(m, &backend);
                }
            }
            Message::ComposeStep(step) => {
                if m.chat.composer.step(step) {
                    return typed(m, &backend);
                }
            }
            Message::MentionPick(index) => {
                let found = m.suggestions(&m.chat, &backend);
                if let Some(c) = found.get(index).or(found.first()) {
                    m.chat.composer.complete(c);
                }
            }
            Message::MentionMove(delta) => {
                let n = m.suggestions(&m.chat, &backend).len();
                if n > 0 {
                    let h = m.chat.composer.highlight as i32 + delta;
                    m.chat.composer.highlight = h.rem_euclid(n as i32) as usize;
                }
            }
            Message::MentionDismiss => {
                if let Some((line, at, _)) = m.chat.composer.mention_query() {
                    m.chat.composer.dismissed = Some((line, at));
                }
            }
            Message::ToggleGifs => {
                let g = &mut m.chat.composer.gifs;
                g.open = !g.open;
                g.scroll_y = 0.0;
                m.chat.composer.emoji_open = false;
                if g.open && g.found.is_empty() && !g.loading {
                    return search_gifs(&backend, g, 0, false);
                }
                if !g.open {
                    return iced::widget::operation::focus(m.chat.ids.composer.clone());
                }
            }
            Message::GifQuery(q) => {
                let g = &mut m.chat.composer.gifs;
                m.chat.fields.record(Field::GifSearch, &g.query, &q);
                g.query = q;
                return search_gifs(&backend, g, 0, true);
            }
            Message::GifsScrolled { y, near_end } => {
                let g = &mut m.chat.composer.gifs;
                g.scroll_y = y;
                if near_end && !g.loading && !g.reached_end {
                    let offset = g.next_offset;
                    return search_gifs(&backend, g, offset, false);
                }
            }
            Message::GifsFound(search, offset, result) => {
                let g = &mut m.chat.composer.gifs;
                if !g.is_latest(search) {
                    return Task::none();
                }
                g.loading = false;
                match result {
                    Ok(page) => {
                        if offset == 0 {
                            g.found = page.gifs;
                        } else {
                            g.found.extend(page.gifs);
                        }
                        g.next_offset = page.next_offset;
                        g.reached_end = page.reached_end;
                        g.error = None;
                    }
                    Err(e) => g.error = Some(e),
                }
                return self.want_chat_images();
            }
            Message::SendGif(i) => {
                let Some(gif) = m.chat.composer.gifs.found.get(i) else {
                    return Task::none();
                };
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                // On its own, as the official composer sends it: the GIF as a Markdown image.
                let text = kumo_core::chat::gifs::GifMarkdown::markdown(gif);
                m.chat.composer.gifs.open = false;
                return Task::batch([
                    Task::perform(
                        backend.run(async move {
                            engine
                                .send(OutgoingMessage {
                                    channel_url: url,
                                    text,
                                    files: Vec::new(),
                                    parent_id: None,
                                })
                                .await
                                .map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    ),
                    ui::chat::to_newest(&m.chat.ids),
                    iced::widget::operation::focus(m.chat.ids.composer.clone()),
                ]);
            }
            Message::ToggleEmoji => {
                m.chat.composer.gifs.open = false;
                m.chat.composer.emoji_open = !m.chat.composer.emoji_open;
                m.chat.composer.emoji_query.clear();
                if !m.chat.composer.emoji_open {
                    return iced::widget::operation::focus(m.chat.ids.composer.clone());
                }
            }
            Message::FocusComposer => {
                return iced::widget::operation::focus(m.chat.ids.composer.clone());
            }
            Message::EmojiQuery(q) => {
                let c = &mut m.chat;
                c.fields
                    .record(Field::EmojiSearch, &c.composer.emoji_query, &q);
                c.composer.emoji_query = q;
            }
            Message::FieldStep(field, step) => {
                let Some(current) = field_value(m, field).cloned() else {
                    return Task::none();
                };
                let fields = if field.in_main() {
                    &mut m.fields
                } else {
                    &mut m.chat.fields
                };
                let Some(value) = fields.step(field, &current, step) else {
                    return Task::none();
                };
                if let Some(v) = field_value(m, field) {
                    *v = value;
                }
                if field == Field::GifSearch {
                    return search_gifs(&backend, &mut m.chat.composer.gifs, 0, true);
                }
            }
            Message::EmojiGroup(g) => {
                m.chat.composer.emoji_group = g;
                m.chat.composer.emoji_query.clear();
            }
            Message::InsertEmoji(e) => {
                m.chat.composer.paste(&e);
                m.chat.composer.emoji_open = false;
                return iced::widget::operation::focus(m.chat.ids.composer.clone());
            }
            Message::Paste => {
                return Task::perform(
                    async {
                        crate::os::blocking(composer::read_clipboard)
                            .await
                            .unwrap_or(composer::Clip::Unavailable)
                    },
                    Message::Pasted,
                );
            }
            Message::Pasted(clip) => match clip {
                composer::Clip::Text(text) => m.chat.composer.paste(&text),
                composer::Clip::Files(files) => {
                    let mut errors = Vec::new();
                    let ok: Vec<Attachment> = files
                        .into_iter()
                        .filter_map(|f| f.map_err(|e| errors.push(e)).ok())
                        .collect();
                    let left_out = m.chat.composer.attach(ok);
                    self.attach_errors(errors, left_out);
                    return self.want_chat_images();
                }
                composer::Clip::Empty => {}
                // arboard has no clipboard here (Wayland without X): iced's has text.
                composer::Clip::Unavailable => {
                    return iced::clipboard::read().map(Message::PasteText);
                }
            },
            Message::PasteText(Some(text)) => m.chat.composer.paste(&text),
            Message::PasteText(None) => {}
            Message::FileHovered | Message::FileDropped(_) if m.photo_open.is_some() => {}
            Message::FileHovered => m.chat.drop_hover = true,
            Message::FilesHoveredLeft => m.chat.drop_hover = false,
            // Settings' profile photo; not in a conversation's own window.
            Message::FileDropped(path)
                if m.settings_dialog.value() && self.pane_window.is_none() =>
            {
                m.chat.drop_hover = false;
                return crate::account::dropped_photo(path);
            }
            Message::FileDropped(path) => {
                m.chat.drop_hover = false;
                let frozen = m.open_channel().is_some_and(|c| c.frozen);
                let shown = self.pane_window.is_some() || m.conversation.value();
                if m.chat.open.is_none() || !shown || frozen {
                    self.toast("Open a conversation to attach files", "");
                    return Task::none();
                }
                return load_files(vec![path]);
            }
            Message::AttachFiles => return crate::pick::files().map(Message::FilesPicked),
            Message::FilesPicked(Ok(paths)) => return load_files(paths),
            Message::FilesPicked(Err(e)) => self.attach_errors(vec![e], 0),
            Message::FileLoaded(Ok(file)) => {
                let left_out = m.chat.composer.attach([file]);
                self.attach_errors(Vec::new(), left_out);
                return self.want_chat_images();
            }
            Message::FileLoaded(Err(e)) => self.attach_errors(vec![e], 0),
            Message::RemoveFile(i) if i < m.chat.composer.files.len() => {
                m.chat.composer.files.remove(i);
            }
            Message::Send => {
                let text = m.chat.composer.wire_text();
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.chat.composer.is_empty() {
                    return Task::none();
                }
                let files = std::mem::take(&mut m.chat.composer.files)
                    .into_iter()
                    .map(Attached::into_file)
                    .collect();
                m.chat.composer.clear();
                m.drafts.forget(&url);
                return Task::batch([
                    Task::perform(
                        backend.run(async move {
                            let r = engine
                                .send(OutgoingMessage {
                                    channel_url: url.clone(),
                                    text,
                                    files,
                                    parent_id: None,
                                })
                                .await;
                            engine.set_typing(&url, false).await;
                            r.map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    ),
                    ui::chat::to_newest(&m.chat.ids),
                ]);
            }
            Message::DraftAutosave(edit) => {
                if edit == m.chat.draft_edits
                    && let Some(url) = &m.chat.open
                {
                    m.drafts.autosave(url, &m.chat.composer);
                }
            }
            Message::DiscardDraft(url) => {
                m.row_menu = None;
                m.drafts.forget(&url);
            }
            _ => {}
        }
        Task::none()
    }
}

/// How long typing pauses before the draft is saved.
const DRAFT_PAUSE: Duration = Duration::from_secs(1);

/// Reads files to attach (as a drop does), each into the composer once read.
fn load_files(paths: Vec<std::path::PathBuf>) -> Task<Message> {
    Task::batch(paths.into_iter().map(|path| {
        Task::perform(
            async move {
                crate::os::blocking(move || composer::load_file(&path))
                    .await
                    .map_err(|e| e.to_string())?
            },
            Message::FileLoaded,
        )
    }))
}

/// Asks Giphy for a page of GIFs: trending with no query. `wait` gives typing a moment to stop
/// first, so a word typed letter by letter is one search.
fn search_gifs(
    backend: &Arc<Backend>,
    g: &mut composer::GifPicker,
    offset: u32,
    wait: bool,
) -> Task<Message> {
    let search = g.next_search();
    g.loading = true;
    let latest = g.latest.clone();
    let giphy = backend.giphy.clone();
    let query = g.query.clone();
    Task::perform(
        backend.run(async move {
            if wait {
                kumo_core::platform::time::sleep(Duration::from_millis(300)).await;
                if latest.load(std::sync::atomic::Ordering::SeqCst) != search {
                    return Err(String::new());
                }
            }
            giphy
                .search(&query, offset)
                .await
                .map_err(|e| e.to_string())
        }),
        move |r| Message::GifsFound(search, offset, r),
    )
}
