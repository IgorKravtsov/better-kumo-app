//! The open conversation and its threads.

use web_time::Instant;

use iced::Task;

use super::{App, MESSAGE_PAGE, Message, Screen};
use crate::anim;
use crate::chat_state::{Pane, ReactionPicker, ThreadChange, ThreadMode};
use crate::ui;

impl App {
    pub(super) fn reload_messages(&mut self) {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let Some(url) = m.open.clone() else { return };
        let limit = m.message_limit;
        m.messages = match backend.with_chat(|c| c.messages(&url, limit).unwrap_or_default()) {
            Some(rows) => rows,
            None if crate::demo::dir().is_some() => crate::demo::messages(&url),
            None => Vec::new(),
        };
        if let Some(t) = &mut m.thread {
            t.messages = backend
                .with_chat(|c| c.thread(&url, t.parent_id).unwrap_or_default())
                .unwrap_or_default();
        }
    }

    pub(super) fn update_chat(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::OpenDirect(uid) => {
                let Some(engine) = backend.chat() else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine.open_direct(&uid).await.map_err(|e| e.to_string())
                    }),
                    Message::DirectOpened,
                );
            }
            Message::DirectOpened(Ok(url)) => {
                return self.update_main(Message::OpenChannel(url));
            }
            Message::DirectOpened(Err(e)) => self.toast("Could not open the conversation", e),
            Message::ChatQuery(q) => m.chat_query = q,
            Message::OpenChannel(url) => {
                close_photo(m, &mut self.images);
                self.cards.seen(
                    &crate::cards::Target::Chat {
                        channel_url: url.clone(),
                        parent_id: None,
                    },
                    Instant::now(),
                );
                if let Some(old) = m.open.replace(url.clone()) {
                    backend.with_chat(|c| c.close(&old));
                }
                let now = Instant::now();
                m.conversation.go_mut(true, now);
                if !m.chat_panel.value() {
                    m.chat_panel.go_mut(true, now);
                }
                m.thread = None;
                m.thread_panel = anim::toggle(false, anim::PANEL);
                m.reaction_picker = None;
                m.edit = None;
                m.composer.clear();
                m.reading_older = false;
                m.message_limit = MESSAGE_PAGE;
                backend.with_chat(|c| c.open(&url));
                self.reload_messages();
                return Task::batch([self.want_chat_images(), ui::chat::to_newest()]);
            }
            Message::ChatScrolled { thread, older } => match &mut m.thread {
                Some(t) if thread => t.reading_older = older,
                _ if !thread => m.reading_older = older,
                _ => {}
            },
            Message::ChatDone(Err(e)) => self.toast("Message not sent", e),
            Message::ChatDone(Ok(())) => {}
            Message::LoadOlder => {
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.loading_older {
                    return Task::none();
                }
                m.loading_older = true;
                let oldest = m.messages.first().map_or(i64::MAX, |r| r.created_at);
                return Task::perform(
                    backend.run(async move {
                        engine
                            .load_page(&url, oldest)
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    }),
                    Message::OlderLoaded,
                );
            }
            Message::OlderLoaded(result) => {
                m.loading_older = false;
                m.message_limit += MESSAGE_PAGE;
                if let Err(e) = result {
                    self.toast("Could not load older messages", e);
                }
                self.reload_messages();
                return self.want_chat_images();
            }
            Message::OpenThread(parent_id) | Message::OpenThreadPanel(parent_id) => {
                let Some(url) = m.open.clone() else {
                    return Task::none();
                };
                let panel = matches!(message, Message::OpenThreadPanel(_));
                let change = if panel {
                    crate::chat_state::open_panel(&mut m.thread, parent_id)
                } else {
                    crate::chat_state::toggle_inline(&mut m.thread, parent_id)
                };
                if panel {
                    m.thread_panel.go_mut(true, Instant::now());
                } else {
                    // Inline, the panel goes at once: the thread is under its message now.
                    m.thread_panel = anim::toggle(false, anim::PANEL);
                }
                if change == ThreadChange::Collapsed {
                    return Task::none();
                }
                let focus = iced::widget::operation::focus(ui::chat::THREAD_REPLY);
                if change == ThreadChange::Moved {
                    return focus;
                }
                if let Some(t) = &mut m.thread {
                    t.messages = backend
                        .with_chat(|c| c.thread(&url, parent_id).unwrap_or_default())
                        .unwrap_or_default();
                    if t.messages.is_empty() && crate::demo::dir().is_some() {
                        t.messages = crate::demo::replies(&url, parent_id);
                    }
                }
                if let Some(engine) = backend.chat() {
                    return Task::batch([
                        focus,
                        Task::perform(
                            backend.run(async move {
                                engine
                                    .load_thread(&url, parent_id)
                                    .await
                                    .map_err(|e| e.to_string())
                            }),
                            Message::ChatDone,
                        ),
                    ]);
                }
                return focus;
            }
            Message::CloseThread => {
                if m.thread
                    .as_ref()
                    .is_some_and(|t| t.mode == ThreadMode::Inline)
                {
                    m.thread = None;
                } else {
                    m.thread_panel.go_mut(false, Instant::now());
                }
            }
            Message::ResizeStart(pane) => m.resizing = Some(pane),
            Message::ResizeMove(p) => {
                // The conversation starts right of the sidebar, the thread panel right of it.
                let sidebar = crate::chat_state::clamp_sidebar(self.settings.sidebar_width);
                let conversation = sidebar + crate::chat_state::HANDLE;
                match m.resizing {
                    Some(Pane::Sidebar) => {
                        self.settings.sidebar_width =
                            crate::chat_state::clamp_sidebar(p.x - crate::chat_state::HANDLE / 2.0);
                    }
                    Some(Pane::Conversation) => {
                        self.settings.chat_width = crate::chat_state::width_at(p.x, conversation);
                    }
                    Some(Pane::Thread) => {
                        let (drawn, _) = crate::chat_state::drawn_widths(
                            sidebar,
                            self.settings.chat_width,
                            self.settings.thread_width,
                            m.open.is_some(),
                            true,
                            self.window_width,
                        );
                        let left = conversation
                            + if drawn > 0.0 {
                                drawn + crate::chat_state::HANDLE
                            } else {
                                0.0
                            };
                        self.settings.thread_width = crate::chat_state::width_at(p.x, left);
                    }
                    None => {}
                }
            }
            Message::ResizeEnd => {
                if m.resizing.take().is_some() {
                    self.settings.save(&self.backend.data_dir);
                }
            }
            Message::ToggleReactionPicker(id) => {
                ReactionPicker::toggle(&mut m.reaction_picker, id);
                if m.reaction_picker.is_some() {
                    m.composer.emoji_open = false;
                    m.composer.gifs.open = false;
                }
            }
            Message::ReactionQuery(q) => {
                if let Some(p) = &mut m.reaction_picker {
                    p.query = q;
                }
            }
            Message::ReactionGroup(g) => {
                if let Some(p) = &mut m.reaction_picker {
                    p.group = g;
                    p.query.clear();
                }
            }
            Message::ThreadDraft(s) => {
                if let Some(t) = &mut m.thread {
                    t.draft = s;
                }
            }
            Message::SendThread => {
                let (Some(url), Some(engine), Some(t)) =
                    (m.open.clone(), backend.chat(), m.thread.as_mut())
                else {
                    return Task::none();
                };
                let text = t.draft.trim().to_string();
                if text.is_empty() {
                    return Task::none();
                }
                t.draft.clear();
                let parent = t.parent_id;
                return Task::perform(
                    backend.run(async move {
                        engine
                            .send_text(&url, &text, Some(parent))
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            Message::React(id, key) => {
                m.reaction_picker = None;
                // A reaction added (not taken back) goes first in "Recently used".
                let mine = m
                    .messages
                    .iter()
                    .chain(m.thread.iter().flat_map(|t| t.messages.iter()))
                    .find(|r| r.id == id)
                    .is_some_and(|r| {
                        r.reactions
                            .iter()
                            .any(|x| x.key == key && x.user_ids.contains(&m.self_id))
                    });
                if !mine {
                    let recent = std::mem::take(&mut self.settings.recent_reactions);
                    self.settings.recent_reactions = kumo_core::chat::emoji::remember(recent, &key);
                    self.settings.save(&self.backend.data_dir);
                }
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine
                            .toggle_reaction(&url, id, &key)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            Message::Hover(id) => m.hovered_message = id,
            Message::Edit(id) => {
                let row = m
                    .messages
                    .iter()
                    .chain(m.thread.iter().flat_map(|t| t.messages.iter()))
                    .find(|r| r.id == id && crate::composer::editable(&r.file_url));
                if let Some(row) = row {
                    let engine = backend.chat();
                    m.edit = Some(crate::composer::InlineEdit::new(id, &row.text, |uid| {
                        engine.as_ref().and_then(|e| e.user_name(uid))
                    }));
                    m.hovered_message = None;
                    return iced::widget::operation::focus(ui::chat::EDIT_INPUT);
                }
            }
            Message::EditAction(action) => {
                if let Some(e) = &mut m.edit {
                    e.editor.perform(action);
                }
            }
            Message::SaveEdit => {
                let Some(e) = m.edit.take() else {
                    return Task::none();
                };
                let text = e.wire_text();
                let unchanged = m
                    .messages
                    .iter()
                    .chain(m.thread.iter().flat_map(|t| t.messages.iter()))
                    .any(|r| r.id == e.id && r.text.trim() == text);
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if text.is_empty() {
                    // Nothing left to save: keep editing (Delete removes a message).
                    m.edit = Some(e);
                    return Task::none();
                }
                if unchanged {
                    return Task::none();
                }
                let id = e.id;
                return Task::perform(
                    backend.run(async move {
                        engine
                            .edit_message(&url, id, &text)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            Message::CancelEdit => m.edit = None,
            Message::AskDelete(id) => m.delete_confirm = Some(id),
            Message::CancelDelete => m.delete_confirm = None,
            Message::OpenPhoto(url) => {
                m.photo_open = Some(url);
                // Nothing under it stays hovered or open: a row's toolbar floats above every
                // layer, and an open popover would take Escape too.
                m.hovered_message = None;
                m.card_hover.on = None;
                m.close_menus(Instant::now());
                return self.want_chat_images();
            }
            Message::ClosePhoto => close_photo(m, &mut self.images),
            Message::Delete(id) => {
                m.delete_confirm = None;
                let (Some(url), Some(engine)) = (m.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(async move {
                        engine
                            .delete_message(&url, id)
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                );
            }
            _ => {}
        }
        Task::none()
    }
}

pub(super) fn close_photo(m: &mut super::Main, images: &mut crate::images::Images) {
    if m.photo_open.take().is_some() {
        images.drop_shape(crate::ui::chat::PHOTO_FULL);
    }
}
