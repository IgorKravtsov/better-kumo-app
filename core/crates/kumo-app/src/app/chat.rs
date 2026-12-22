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
        let Some(url) = m.chat.open.clone() else {
            return;
        };
        let limit = m.chat.message_limit;
        m.chat.messages = match backend.with_chat(|c| c.messages(&url, limit).unwrap_or_default()) {
            Some(rows) => rows,
            None if crate::demo::dir().is_some() => crate::demo::messages(&url),
            None => Vec::new(),
        };
        if let Some(t) = &mut m.chat.thread {
            t.messages = backend
                .with_chat(|c| c.thread(&url, t.parent_id).unwrap_or_default())
                .unwrap_or_default();
        }
    }

    /// Opens conversation `url` beside the map, or brings its own window forward. With `focus`, the
    /// cursor goes to its message box; without, the caller is about to put it somewhere else (a
    /// thread's reply), and a second focus could land after its own.
    pub(super) fn open_channel(&mut self, url: String, focus: bool) -> Task<Message> {
        let backend = self.backend.clone();
        // A nudge's entry is about the direct conversation with the nudger.
        let other = match &self.screen {
            Screen::Main(m) => m
                .channels
                .iter()
                .find(|c| c.url == url && c.category() == kumo_core::chat::ChannelCategory::Direct)
                .and_then(|c| c.members.iter().find(|x| x.user_id != m.self_id))
                .map(|x| x.user_id.clone()),
            _ => None,
        };
        self.inbox_seen(|a| match a {
            crate::inbox::Action::Chat { channel_url, .. } => *channel_url == url,
            crate::inbox::Action::Direct { uid } => other.as_ref() == Some(uid),
            _ => false,
        });
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        self.cards.seen(
            &crate::cards::Target::Chat {
                channel_url: url.clone(),
                parent_id: None,
            },
            Instant::now(),
        );
        crate::notify::withdraw_conversation(&url);
        m.row_menu = None;
        if let Some(p) = m
            .popouts
            .iter()
            .find(|p| p.pane.open.as_deref() == Some(url.as_str()))
        {
            return super::popout::raise(p, focus);
        }
        close_photo(m, &mut self.images);
        m.session_open = false;
        if let Some(old) = m.chat.open.replace(url.clone()) {
            backend.with_chat(|c| c.close(&old));
            m.drafts.stash(&old, &mut m.chat.composer);
        }
        m.show_conversation(Instant::now());
        m.chat.thread = None;
        m.chat.thread_panel = anim::toggle(false, anim::PANEL);
        m.chat.reaction_picker = None;
        m.chat.edit = None;
        m.chat.composer.clear();
        if let Some(draft) = m.drafts.take(&url) {
            draft.restore(&mut m.chat.composer);
        }
        m.chat.reading_older = false;
        m.chat.message_limit = MESSAGE_PAGE;
        // Not into a composer under a dialog: what is typed would go there unseen.
        let focus = focus && !m.modal_open();
        let ids = m.chat.ids.clone();
        backend.with_chat(|c| c.open(&url));
        self.reload_messages();
        let mut tasks = vec![self.want_chat_images(), ui::chat::to_newest(&ids)];
        if focus {
            tasks.push(iced::widget::operation::focus(ids.composer));
        }
        Task::batch(tasks)
    }

    pub(super) fn update_chat(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::OpenDirect(uid) => {
                m.inbox.mark_read_where(
                    |a| matches!(a, crate::inbox::Action::Direct { uid: u } if *u == uid),
                );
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
            Message::ChatQuery(q) => {
                m.fields
                    .record(crate::undo::Field::ChatSearch, &m.chat_query, &q);
                m.chat_query = q;
            }
            Message::OpenChannel(url) => return self.open_channel(url, true),
            Message::ChatScrolled { thread, older } => match &mut m.chat.thread {
                Some(t) if thread => t.reading_older = older,
                _ if !thread => m.chat.reading_older = older,
                _ => {}
            },
            Message::ChatDone(Err(e)) => self.toast("Message not sent", e),
            Message::ChatDone(Ok(())) => {}
            Message::LoadOlder => {
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if m.chat.loading_older {
                    return Task::none();
                }
                m.chat.loading_older = true;
                let oldest = m.chat.messages.first().map_or(i64::MAX, |r| r.created_at);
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
                m.chat.loading_older = false;
                m.chat.message_limit += MESSAGE_PAGE;
                if let Err(e) = result {
                    self.toast("Could not load older messages", e);
                }
                self.reload_messages();
                return self.want_chat_images();
            }
            Message::OpenThread(parent_id) | Message::OpenThreadPanel(parent_id) => {
                let Some(url) = m.chat.open.clone() else {
                    return Task::none();
                };
                if m.chat.thread.as_ref().map(|t| t.parent_id) != Some(parent_id) {
                    m.chat.fields.forget(crate::undo::Field::ThreadReply);
                }
                let panel = matches!(message, Message::OpenThreadPanel(_));
                let change = if panel {
                    crate::chat_state::open_panel(&mut m.chat.thread, parent_id)
                } else {
                    crate::chat_state::toggle_inline(&mut m.chat.thread, parent_id)
                };
                if panel {
                    m.chat.thread_panel.go_mut(true, Instant::now());
                } else {
                    // Inline, the panel goes at once: the thread is under its message now.
                    m.chat.thread_panel = anim::toggle(false, anim::PANEL);
                }
                if change == ThreadChange::Collapsed {
                    return Task::none();
                }
                // Not into a reply field under a dialog: what is typed would go there unseen.
                let focus = if m.pane_covered(&m.chat) {
                    Task::none()
                } else {
                    iced::widget::operation::focus(m.chat.ids.thread_reply.clone())
                };
                if change == ThreadChange::Moved {
                    return focus;
                }
                if let Some(t) = &mut m.chat.thread {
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
                if m.chat
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.mode == ThreadMode::Inline)
                {
                    m.chat.thread = None;
                } else {
                    m.chat.thread_panel.go_mut(false, Instant::now());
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
                            m.chat.open.is_some(),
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
                m.chat.fields.forget(crate::undo::Field::ReactionSearch);
                // Opening it drops the toolbar from under the pointer, which sends no exit.
                if m.chat.reaction_picker.is_none() {
                    m.chat.unhover();
                }
                ReactionPicker::toggle(&mut m.chat.reaction_picker, id);
                if m.chat.reaction_picker.is_some() {
                    m.chat.composer.emoji_open = false;
                    m.chat.composer.gifs.open = false;
                }
            }
            Message::ReactionQuery(q) => {
                if let Some(p) = &mut m.chat.reaction_picker {
                    m.chat
                        .fields
                        .record(crate::undo::Field::ReactionSearch, &p.query, &q);
                    p.query = q;
                }
            }
            Message::ReactionGroup(g) => {
                if let Some(p) = &mut m.chat.reaction_picker {
                    p.group = g;
                    p.query.clear();
                }
            }
            Message::ThreadDraft(s) => {
                if let Some(t) = &mut m.chat.thread {
                    m.chat
                        .fields
                        .record(crate::undo::Field::ThreadReply, &t.draft, &s);
                    t.draft = s;
                }
            }
            Message::SendThread => {
                let (Some(url), Some(engine), Some(t)) =
                    (m.chat.open.clone(), backend.chat(), m.chat.thread.as_mut())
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
                m.chat.reaction_picker = None;
                // A reaction added (not taken back) goes first in "Recently used".
                let mine = m
                    .chat
                    .messages
                    .iter()
                    .chain(m.chat.thread.iter().flat_map(|t| t.messages.iter()))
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
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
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
            Message::Hover(id) => m.chat.hover_row(id),
            Message::Unhover(id) => m.chat.leave_row(id),
            Message::ToolbarHover(id, over) => m.chat.hover_toolbar(id, over),
            Message::Edit(id) => {
                let row = m
                    .chat
                    .messages
                    .iter()
                    .chain(m.chat.thread.iter().flat_map(|t| t.messages.iter()))
                    .find(|r| r.id == id && crate::composer::editable(&r.file_url));
                if let Some(row) = row {
                    let engine = backend.chat();
                    m.chat.edit = Some(crate::composer::InlineEdit::new(id, &row.text, |uid| {
                        engine.as_ref().and_then(|e| e.user_name(uid))
                    }));
                    m.chat.unhover();
                    return iced::widget::operation::focus(m.chat.ids.edit.clone());
                }
            }
            Message::EditAction(action) => {
                if let Some(e) = &mut m.chat.edit {
                    e.perform(action);
                }
            }
            Message::EditStep(step) => {
                if let Some(e) = &mut m.chat.edit {
                    e.step(step);
                }
            }
            Message::SaveEdit => {
                let Some(e) = m.chat.edit.take() else {
                    return Task::none();
                };
                let text = e.wire_text();
                let unchanged = m
                    .chat
                    .messages
                    .iter()
                    .chain(m.chat.thread.iter().flat_map(|t| t.messages.iter()))
                    .any(|r| r.id == e.id && r.text.trim() == text);
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
                    return Task::none();
                };
                if text.is_empty() {
                    // Nothing left to save: keep editing (Delete removes a message).
                    m.chat.edit = Some(e);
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
            Message::CancelEdit => m.chat.edit = None,
            Message::AskDelete(id) => {
                m.chat.delete_confirm = Some(id);
                m.chat.unhover();
            }
            Message::CancelDelete => m.chat.delete_confirm = None,
            Message::OpenPhoto(url) => {
                m.photo_open = Some(url);
                // In the main window (a conversation's window sets its own after).
                m.photo_window = None;
                // Nothing under it stays hovered or open: a row's toolbar floats above every
                // layer, and an open popover would take Escape too.
                m.chat.unhover();
                m.card_hover.on = None;
                m.close_menus(Instant::now());
                return self.want_chat_images();
            }
            Message::ClosePhoto => close_photo(m, &mut self.images),
            Message::Delete(id) => {
                m.chat.delete_confirm = None;
                let (Some(url), Some(engine)) = (m.chat.open.clone(), backend.chat()) else {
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

impl App {
    /// The viewer shows the previous or next picture or video of the conversation it was
    /// opened from.
    pub(super) fn step_photo(&mut self, by: i32) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let Some(current) = m.photo_open.clone() else {
            return Task::none();
        };
        let pane = match m.photo_window {
            None => &m.chat,
            Some(id) => match m.popouts.iter().find(|p| p.id == id) {
                Some(p) => &p.pane,
                None => return Task::none(),
            },
        };
        let list = crate::ui::chat::media(self, pane, &current);
        let Some(next) = crate::ui::chat::step_media(&list, &current, by) else {
            return Task::none();
        };
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        self.images.drop_shape(crate::ui::chat::PHOTO_FULL);
        // Its Copy and Download would act on the picture stepped to.
        if m.attachment_menu.as_deref() == Some(crate::ui::chat::VIEWER_MENU) {
            m.attachment_menu = None;
        }
        m.photo_open = Some(next.url);
        self.want_chat_images()
    }
}

pub(super) fn close_photo(m: &mut super::Main, images: &mut crate::images::Images) {
    m.photo_window = None;
    if m.attachment_menu.as_deref() == Some(crate::ui::chat::VIEWER_MENU) {
        m.attachment_menu = None;
    }
    if m.photo_open.take().is_some() {
        images.drop_shape(crate::ui::chat::PHOTO_FULL);
    }
}
