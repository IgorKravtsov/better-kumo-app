//! The message composer: typing, mentions, emoji, GIFs and files.

use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use kumo_core::chat::{Attachment, OutgoingMessage};

use super::{App, Message, Screen};
use crate::backend::Backend;
use crate::composer;
use crate::ui;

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

    pub(super) fn update_composer(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::Compose(action) => {
                let edit = action.is_edit();
                m.composer.editor.perform(action);
                if !edit {
                    return Task::none();
                }
                m.composer.highlight = 0;
                let typing = !m.composer.text().trim().is_empty();
                if let Some(url) = m.open.clone()
                    && let Some(engine) = backend.chat()
                {
                    return Task::perform(
                        backend.run(async move {
                            engine.set_typing(&url, typing).await;
                            Ok(())
                        }),
                        |_: Result<(), String>| Message::Tick,
                    );
                }
            }
            Message::MentionPick(index) => {
                let found = m.suggestions(&backend);
                if let Some(c) = found.get(index).or(found.first()) {
                    m.composer.complete(c);
                }
            }
            Message::MentionMove(delta) => {
                let n = m.suggestions(&backend).len();
                if n > 0 {
                    let h = m.composer.highlight as i32 + delta;
                    m.composer.highlight = h.rem_euclid(n as i32) as usize;
                }
            }
            Message::MentionDismiss => {
                if let Some((line, at, _)) = m.composer.mention_query() {
                    m.composer.dismissed = Some((line, at));
                }
            }
            Message::ToggleGifs => {
                let g = &mut m.composer.gifs;
                g.open = !g.open;
                g.scroll_y = 0.0;
                m.composer.emoji_open = false;
                if g.open && g.found.is_empty() && !g.loading {
                    return search_gifs(&backend, g, 0, false);
                }
                if !g.open {
                    return iced::widget::operation::focus(ui::chat::COMPOSER);
                }
            }
            Message::GifQuery(q) => {
                let g = &mut m.composer.gifs;
                g.query = q;
                return search_gifs(&backend, g, 0, true);
            }
            Message::GifsScrolled { y, near_end } => {
                let g = &mut m.composer.gifs;
                g.scroll_y = y;
                if near_end && !g.loading && !g.reached_end {
                    let offset = g.next_offset;
                    return search_gifs(&backend, g, offset, false);
                }
            }
            Message::GifsFound(search, offset, result) => {
                let g = &mut m.composer.gifs;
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
                let Some(gif) = m.composer.gifs.found.get(i) else {
                    return Task::none();
                };
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                // On its own, as the official composer sends it: the GIF as a Markdown image.
                let text = kumo_core::chat::gifs::GifMarkdown::markdown(gif);
                m.composer.gifs.open = false;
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
                    ui::chat::to_newest(),
                    iced::widget::operation::focus(ui::chat::COMPOSER),
                ]);
            }
            Message::ToggleEmoji => {
                m.composer.gifs.open = false;
                m.composer.emoji_open = !m.composer.emoji_open;
                m.composer.emoji_query.clear();
                if !m.composer.emoji_open {
                    return iced::widget::operation::focus(ui::chat::COMPOSER);
                }
            }
            Message::EmojiQuery(q) => m.composer.emoji_query = q,
            Message::EmojiGroup(g) => {
                m.composer.emoji_group = g;
                m.composer.emoji_query.clear();
            }
            Message::InsertEmoji(e) => {
                m.composer.paste(&e);
                m.composer.emoji_open = false;
                return iced::widget::operation::focus(ui::chat::COMPOSER);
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
                composer::Clip::Text(text) => m.composer.paste(&text),
                composer::Clip::Files(files) => {
                    let mut errors = Vec::new();
                    let ok: Vec<Attachment> = files
                        .into_iter()
                        .filter_map(|f| f.map_err(|e| errors.push(e)).ok())
                        .collect();
                    let left_out = m.composer.attach(ok);
                    self.attach_errors(errors, left_out);
                }
                composer::Clip::Empty => {}
                // arboard has no clipboard here (Wayland without X): iced's has text.
                composer::Clip::Unavailable => {
                    return iced::clipboard::read().map(Message::PasteText);
                }
            },
            Message::PasteText(Some(text)) => m.composer.paste(&text),
            Message::PasteText(None) => {}
            Message::FileHovered => m.drop_hover = true,
            Message::FilesHoveredLeft => m.drop_hover = false,
            Message::FileDropped(path) if m.settings_dialog.value() => {
                m.drop_hover = false;
                return crate::account::dropped_photo(path);
            }
            Message::FileDropped(path) => {
                m.drop_hover = false;
                let frozen = m.open_channel().is_some_and(|c| c.frozen);
                if m.open.is_none() || !m.conversation.value() || frozen {
                    self.toast("Open a conversation to attach files", "");
                    return Task::none();
                }
                return Task::perform(
                    async move {
                        crate::os::blocking(move || composer::load_file(&path))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    Message::FileLoaded,
                );
            }
            Message::FileLoaded(Ok(file)) => {
                let left_out = m.composer.attach([file]);
                self.attach_errors(Vec::new(), left_out);
            }
            Message::FileLoaded(Err(e)) => self.attach_errors(vec![e], 0),
            Message::RemoveFile(i) if i < m.composer.files.len() => {
                m.composer.files.remove(i);
            }
            Message::Send => {
                let text = m.composer.wire_text();
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.composer.is_empty() {
                    return Task::none();
                }
                let editing = m.editing.take();
                if editing.is_some() && text.is_empty() {
                    m.editing = editing;
                    return Task::none();
                }
                let files = std::mem::take(&mut m.composer.files);
                m.composer.clear();
                return Task::batch([
                    Task::perform(
                        backend.run(async move {
                            let r = match editing {
                                Some(id) => engine.edit_message(&url, id, &text).await,
                                None => {
                                    engine
                                        .send(OutgoingMessage {
                                            channel_url: url.clone(),
                                            text,
                                            files,
                                            parent_id: None,
                                        })
                                        .await
                                }
                            };
                            engine.set_typing(&url, false).await;
                            r.map_err(|e| e.to_string())
                        }),
                        Message::ChatDone,
                    ),
                    ui::chat::to_newest(),
                ]);
            }
            _ => {}
        }
        Task::none()
    }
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
