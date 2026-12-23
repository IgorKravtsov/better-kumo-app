//! Toasts, message cards and system notifications.

use web_time::Instant;

use iced::Task;
use kumo_core::chat::OutgoingMessage;
use kumo_core::space::SessionChat;

use super::{App, Message, Screen, Toast};
use crate::anim;
use crate::ui;

impl App {
    fn new_toast(&mut self, title: String, body: String) -> Toast {
        self.next_toast += 1;
        let now = Instant::now();
        Toast {
            id: self.next_toast,
            title,
            body,
            at: now,
            anim: anim::toggle(false, anim::QUICK).go(true, now),
            action: None,
            lasting: false,
            entry: None,
        }
    }

    pub(crate) fn toast(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let toast = self.new_toast(title.into(), body.into());
        self.push_toast(toast);
    }

    /// A toast that tells of others or the system (see [`Toast::lasting`]).
    pub(crate) fn notice(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.notice_of(title.into(), body.into(), None);
    }

    fn notice_of(&mut self, title: String, body: String, entry: Option<u64>) {
        let mut toast = self.new_toast(title, body);
        toast.lasting = true;
        toast.entry = entry;
        self.push_toast(toast);
    }

    /// A [`Self::notice`] of what others did, kept in the notification center too.
    pub(crate) fn notice_logged(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let (title, body) = (title.into(), body.into());
        let entry = self.log(
            crate::inbox::Item::new(title.clone(), crate::inbox::Action::None).body(body.clone()),
        );
        self.notice_of(title, body, entry);
    }

    pub(crate) fn toast_with(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        action: Message,
        entry: Option<u64>,
    ) {
        let mut toast = self.new_toast(title.into(), body.into());
        toast.action = Some(action);
        toast.lasting = true;
        toast.entry = entry;
        self.push_toast(toast);
    }

    /// At most four: a closed one leaves first, then the oldest confirmation, then the oldest
    /// without an action (the update toast stays).
    fn push_toast(&mut self, toast: Toast) {
        self.toasts.push(toast);
        if self.toasts.len() > 4 {
            let older = &self.toasts[..self.toasts.len() - 1];
            let gone = older
                .iter()
                .position(|t| !t.anim.value())
                .or_else(|| older.iter().position(|t| !t.lasting))
                .or_else(|| older.iter().position(|t| t.action.is_none()))
                .unwrap_or(0);
            self.toasts.remove(gone);
        }
    }

    /// Leaving a space: its cards and news no longer apply.
    pub(super) fn forget_space_notices(&mut self) {
        self.cards.clear();
        self.toasts.retain(|t| !t.lasting || t.action.is_some());
        // Entry ids are per space: the next space's inbox reuses them.
        for t in &mut self.toasts {
            t.entry = None;
        }
    }

    pub(crate) fn floor_notice(&mut self, text: String) {
        let notice = self.new_toast(text, String::new());
        self.floor_notices.push(notice);
        if self.floor_notices.len() > 3 {
            self.floor_notices.remove(0);
        }
    }

    /// Alerts go to the system only while Kumo is not in front.
    pub(crate) fn posts_to_system(&self) -> bool {
        posts_to_system(
            self.main_focused(),
            self.backend.is_demo(),
            self.settings.system_notifications,
        )
    }

    pub(crate) fn system_notification(&self, title: &str, body: &str) {
        if self.posts_to_system() {
            crate::notify::show(title, body);
        }
    }

    /// `toast`: a notice in Kumo too, which waits there while Kumo is in the background.
    pub(crate) fn notify(&mut self, title: String, body: String, toast: bool) {
        self.system_notification(&title, &body);
        if toast {
            self.notice(title, body);
        }
    }

    /// [`Self::notify`] of what others did, kept in the notification center as `new`.
    pub(crate) fn notify_logged(&mut self, body: String, toast: bool, new: crate::inbox::Item) {
        let title = new.title.clone();
        let new = if new.body.is_empty() {
            new.body(body.clone())
        } else {
            new
        };
        let entry = self.log(new);
        self.system_notification(&title, &body);
        if toast {
            self.notice_of(title, body, entry);
        }
    }

    /// Someone wrote to you: a card that waits at the top right, plus a system notification
    /// (a click opens the conversation).
    pub(super) fn message_card(&mut self, msg: &kumo_core::chat::IncomingMessage) -> Task<Message> {
        let row = self
            .backend
            .with_chat(|c| c.store().message(&msg.channel_url, msg.message_id).ok())
            .flatten()
            .flatten();
        let Some(preview) = self.preview_of(&msg.channel_url, row.as_ref(), &msg.text) else {
            return Task::none();
        };
        self.chat_card(ChatCard {
            channel_url: &msg.channel_url,
            channel_title: &msg.channel_title,
            category: msg.category,
            parent_id: msg.parent_id,
            sender_id: &msg.sender_id,
            sender_name: &msg.sender_name,
            sender_avatar: row.as_ref().map(|r| r.sender_avatar.as_str()),
            preview,
            reaction: false,
            message_id: Some(msg.message_id),
        })
    }

    /// The finished-recording message (an admin message in your notes): a card and a
    /// notification that open the recording in Settings → Recordings, not the notes.
    pub(super) fn recording_card(&mut self, id: String, channel: String) -> Task<Message> {
        if self.posts_to_system() {
            crate::notify::show_link(
                RECORDING_TITLE,
                RECORDING_BODY,
                format!("kumospace://recordings/{id}"),
            );
        }
        self.chime(crate::sound::Sound::Message, self.settings.sound_direct);
        let note = recording_note(id, channel);
        self.show_card(note, None, None, false);
        Task::none()
    }

    /// Someone reacted to a message of yours; a click opens its thread when it is a reply.
    pub(super) fn reaction_card(
        &mut self,
        reaction: &kumo_core::chat::IncomingReaction,
    ) -> Task<Message> {
        let now = Instant::now();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let key = (
            reaction.channel_url.clone(),
            reaction.message_id,
            reaction.user_id.clone(),
        );
        if told_lately(&mut m.reacted, key, now) {
            return Task::none();
        }
        let row = self
            .backend
            .with_chat(|c| {
                c.store()
                    .message(&reaction.channel_url, reaction.message_id)
                    .ok()
            })
            .flatten()
            .flatten();
        let Some(message) = self.preview_of(&reaction.channel_url, row.as_ref(), "") else {
            return Task::none();
        };
        let file = row
            .as_ref()
            .filter(|r| r.kind == "FILE" && r.text.trim().is_empty());
        self.chat_card(ChatCard {
            channel_url: &reaction.channel_url,
            channel_title: &reaction.channel_title,
            category: reaction.category,
            parent_id: reaction.parent_id,
            sender_id: &reaction.user_id,
            sender_name: &reaction.user_name,
            sender_avatar: None,
            preview: reaction_preview(&reaction.emoji, &message, file),
            reaction: true,
            message_id: None,
        })
    }

    /// A message's one line, with mentions by name; `None` outside a space.
    fn preview_of(
        &self,
        channel_url: &str,
        row: Option<&kumo_core::chat::MessageRow>,
        fallback: &str,
    ) -> Option<String> {
        let Screen::Main(m) = &self.screen else {
            return None;
        };
        let channel = m.channels.iter().find(|c| c.url == channel_url);
        let name_of = |id: &str| {
            channel
                .and_then(|c| c.members.iter().find(|x| x.user_id == id))
                .filter(|x| !x.nickname.trim().is_empty())
                .map(|x| x.nickname.clone())
                .or_else(|| m.office.person(id).map(|p| p.name.clone()))
        };
        let text = row.map_or(fallback, |r| r.text.as_str());
        let file = row.filter(|r| r.kind == "FILE");
        Some(crate::cards::preview(text, file, name_of))
    }

    fn chat_card(&mut self, c: ChatCard<'_>) -> Task<Message> {
        use kumo_core::chat::ChannelCategory;
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let channel = m.channels.iter().find(|x| x.url == c.channel_url);
        let member = |id: &str| {
            channel
                .and_then(|x| x.members.iter().find(|x| x.user_id == id))
                .filter(|x| !x.nickname.trim().is_empty())
        };
        let sender_name = Some(c.sender_name.to_string())
            .filter(|n| !n.trim().is_empty())
            .or_else(|| member(c.sender_id).map(|x| x.nickname.clone()))
            .or_else(|| m.office.person(c.sender_id).map(|p| p.name.clone()))
            .unwrap_or_else(|| "Someone".into());
        let direct = c.category == ChannelCategory::Direct;
        if self.posts_to_system() {
            let title = if direct {
                sender_name.clone()
            } else {
                format!("{sender_name} in {}", c.channel_title)
            };
            if c.reaction {
                crate::notify::show_reaction(&title, &c.preview, c.channel_url, c.parent_id);
            } else {
                crate::notify::show_conversation(&title, &c.preview, c.channel_url, c.parent_id);
            }
        }
        let avatar_url = [
            c.sender_avatar.map(str::to_string),
            member(c.sender_id).map(|x| x.profile_url.clone()),
            m.office.person(c.sender_id).map(|p| p.avatar_url.clone()),
        ]
        .into_iter()
        .flatten()
        .find(|u| !u.is_empty())
        .unwrap_or_default();
        let place = (!direct).then(|| match c.category {
            ChannelCategory::Channel => format!("#{}", c.channel_title),
            _ => c.channel_title.to_string(),
        });
        let note = crate::cards::Note {
            target: crate::cards::Target::Chat {
                channel_url: c.channel_url.to_string(),
                parent_id: c.parent_id,
            },
            sender_id: c.sender_id.to_string(),
            sender_name,
            avatar_url,
            place,
            preview: c.preview,
        };
        let key = c
            .message_id
            .map(|id| crate::inbox::message_key(c.channel_url, id));
        self.show_card(note, key, None, c.reaction);
        self.want_chat_images()
    }

    /// Back online (on entering a space, or after the connection dropped): a card for each
    /// conversation with messages you have not read that came while Kumo was away, as the card
    /// of a message coming in now (Settings → Notifications decides which), the newest last.
    pub(super) fn unread_cards(&mut self) -> Task<Message> {
        use kumo_core::chat::ChannelCategory;
        let Some((channels, self_id)) = self
            .backend
            .with_chat(|c| (c.channels().unwrap_or_default(), c.self_id()))
        else {
            return Task::none();
        };
        let (messages, mentions) = (self.settings.notify_messages, self.settings.notify_mentions);
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let mut unread: Vec<_> = channels
            .iter()
            .filter(|c| c.unread > 0 && c.last_message_id != 0)
            .filter(|c| m.carded.get(&c.url) != Some(&c.last_message_id))
            .filter(|c| match c.category() {
                // A finished recording shows even with message notifications off.
                ChannelCategory::Direct
                    if c.last_sender_name.is_empty()
                        && super::events::recording_ready(&c.last_message_text).is_some() =>
                {
                    true
                }
                ChannelCategory::Direct | ChannelCategory::Group => {
                    messages || (mentions && c.mentions > 0)
                }
                ChannelCategory::Channel | ChannelCategory::Other => mentions && c.mentions > 0,
            })
            .collect();
        unread.sort_by_key(|c| c.last_message_at);
        // All of them, not only those shown: a reconnect must not bring up the older rest.
        for c in &unread {
            m.carded.insert(c.url.clone(), c.last_message_id);
        }
        let start = unread.len().saturating_sub(crate::cards::MAX);
        let mut notes = Vec::new();
        for c in &unread[start..] {
            let row = self
                .backend
                .with_chat(|e| e.store().message(&c.url, c.last_message_id).ok())
                .flatten()
                .flatten();
            let member = |id: &str| c.members.iter().find(|x| x.user_id == id);
            let sender_id = row.as_ref().map_or_else(
                || {
                    c.members
                        .iter()
                        .find(|x| {
                            !c.last_sender_name.is_empty() && x.nickname == c.last_sender_name
                        })
                        .map(|x| x.user_id.clone())
                        .unwrap_or_default()
                },
                |r| r.sender_id.clone(),
            );
            if !self_id.is_empty() && sender_id == self_id {
                continue;
            }
            let sent = Some(c.last_message_at).filter(|t| *t > 0);
            // Finished while Kumo was away.
            if sender_id.is_empty()
                && c.category() == ChannelCategory::Direct
                && let Some(id) = super::events::recording_ready(
                    row.as_ref()
                        .map_or(c.last_message_text.as_str(), |r| r.text.as_str()),
                )
            {
                notes.push((recording_note(id, c.url.clone()), None, sent));
                continue;
            }
            let name_of = |id: &str| {
                member(id)
                    .filter(|x| !x.nickname.trim().is_empty())
                    .map(|x| x.nickname.clone())
                    .or_else(|| m.office.person(id).map(|p| p.name.clone()))
            };
            let text = row
                .as_ref()
                .map_or(c.last_message_text.as_str(), |r| r.text.as_str());
            let file = row.as_ref().filter(|r| r.kind == "FILE");
            let preview = crate::cards::preview(text, file, name_of);
            let sender_name = [
                row.as_ref().map(|r| r.sender_name.clone()),
                Some(c.last_sender_name.clone()),
                name_of(&sender_id),
            ]
            .into_iter()
            .flatten()
            .find(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "Someone".into());
            let avatar_url = [
                row.as_ref().map(|r| r.sender_avatar.clone()),
                member(&sender_id).map(|x| x.profile_url.clone()),
                m.office.person(&sender_id).map(|p| p.avatar_url.clone()),
            ]
            .into_iter()
            .flatten()
            .find(|u| !u.is_empty())
            .unwrap_or_default();
            let title = if c.title.trim().is_empty() {
                c.compute_title(&self_id)
            } else {
                c.title.clone()
            };
            let place = match c.category() {
                ChannelCategory::Direct => None,
                ChannelCategory::Channel => Some(format!("#{title}")),
                ChannelCategory::Group | ChannelCategory::Other => Some(title),
            };
            let key = Some(crate::inbox::message_key(&c.url, c.last_message_id));
            notes.push((
                crate::cards::Note {
                    target: crate::cards::Target::Chat {
                        channel_url: c.url.clone(),
                        // The store keeps thread replies out of a conversation's newest message, but one
                        // synced from Sendbird may still be a reply (shown in the channel too): then
                        // the card opens its thread.
                        parent_id: row.as_ref().map(|r| r.parent_id).filter(|p| *p > 0),
                    },
                    sender_id,
                    sender_name,
                    avatar_url,
                    place,
                    preview,
                },
                key,
                sent,
            ));
        }
        if notes.is_empty() {
            return Task::none();
        }
        for (note, key, sent) in notes {
            self.show_card(note, key, sent, false);
        }
        self.want_chat_images()
    }

    /// Opens a conversation, and the thread `parent_id` for a reply written in one (a message's
    /// card or system notification).
    pub(super) fn open_conversation(
        &mut self,
        channel_url: String,
        parent_id: Option<i64>,
    ) -> Task<Message> {
        let window = self.popouts_of(&channel_url).first().copied();
        let open = self.open_channel(channel_url, parent_id.is_none());
        match parent_id {
            // Its own window has no side panel: the thread opens in place.
            Some(p) if let Some(id) = window => {
                // `OpenThread` toggles: an open thread stays open.
                let shown = matches!(&self.screen, Screen::Main(m) if m.popouts.iter().any(|w| w.id == id && w.pane.thread.as_ref().is_some_and(|t| t.is_inline(p))));
                if shown {
                    // Typing would otherwise go to the conversation, not the thread.
                    let reply = match &self.screen {
                        Screen::Main(m) => m
                            .popouts
                            .iter()
                            .find(|w| w.id == id && !m.pane_covered(&w.pane))
                            .map(|w| w.pane.ids.thread_reply.clone()),
                        _ => None,
                    };
                    match reply {
                        Some(field) => Task::batch([open, iced::widget::operation::focus(field)]),
                        None => open,
                    }
                } else {
                    Task::batch([open, self.on_window_msg(id, Message::OpenThread(p))])
                }
            }
            Some(p) => {
                // In the side panel: its parent may be older than the loaded page,
                // where an inline thread would have no row to sit under.
                Task::batch([open, self.update_main(Message::OpenThreadPanel(p))])
            }
            None => open,
        }
    }

    pub(super) fn on_card(&mut self, msg: crate::cards::Msg) -> Task<Message> {
        use crate::cards::{Msg, Target};
        let now = Instant::now();
        // Closing a card is not reading it; a nudge's are read by `answer_nudge`, and a reply's
        // once it goes out.
        if let Msg::Open(id) | Msg::GoTo(id) = msg
            && !self.cards.get(id).is_some_and(|c| c.note.target.is_nudge())
        {
            let entries = self.cards.entries(id).to_vec();
            self.inbox_read(&entries);
        }
        match msg {
            Msg::Dismiss(id) | Msg::Cancel(id) => {
                // Else it comes back as unread at the next start.
                let notes = self.cards.get(id).and_then(|c| match &c.note.target {
                    Target::Recording { channel, .. } => Some(channel.clone()),
                    _ => None,
                });
                self.cards.dismiss(id, now);
                if let Some(channel) = notes {
                    return self.update_main(Message::MarkRead(channel));
                }
            }
            Msg::DismissNudges => {
                self.cards.dismiss_nudges(None, now);
            }
            Msg::Message(id) => return self.answer_nudge(id, false),
            Msg::Hover(id, on) => self.cards.hover(id, on, now),
            Msg::Edit(id, action) => self.cards.edit_reply(id, action),
            Msg::Step(id, step) => self.cards.step_reply(id, step),
            Msg::Reply(id) => {
                if self.cards.start_reply(id) {
                    return iced::widget::operation::focus(ui::cards::reply_id(id));
                }
            }
            Msg::Open(id) => {
                let Some(target) = self.cards.get(id).map(|c| c.note.target.clone()) else {
                    return Task::none();
                };
                if target.is_nudge() {
                    return self.answer_nudge(id, false);
                }
                self.cards.dismiss(id, now);
                match target {
                    Target::Chat {
                        channel_url,
                        parent_id,
                    } => return self.open_conversation(channel_url, parent_id),
                    Target::Nudge { .. } => {}
                    Target::Recording { id, channel } => {
                        let read = self.update_main(Message::MarkRead(channel));
                        return Task::batch([self.open_recording(id, None), read]);
                    }
                    Target::Floor { chat, .. } => {
                        let public = match &self.screen {
                            Screen::Main(m) if chat == SessionChat::Private => m.session_public,
                            _ => chat == SessionChat::Public,
                        };
                        return self.update_main(Message::OpenSession(public));
                    }
                }
            }
            Msg::GoTo(id) => {
                if self.cards.get(id).is_some_and(|c| c.note.target.is_nudge()) {
                    return self.answer_nudge(id, true);
                }
                let Some(sender) = self.cards.get(id).map(|c| c.note.sender_id.clone()) else {
                    return Task::none();
                };
                self.cards.dismiss(id, now);
                return self.update_main(Message::GoTo(sender));
            }
            Msg::Send(id) => return self.send_card_reply(id, now),
        }
        Task::none()
    }

    fn send_card_reply(&mut self, id: u64, now: Instant) -> Task<Message> {
        use crate::cards::{Reply, Target};
        let entries = self.cards.entries(id).to_vec();
        match self.cards.submit(id, now) {
            Some(Reply {
                target:
                    Target::Chat {
                        channel_url,
                        parent_id,
                    },
                text,
            }) => {
                let Some(engine) = self.backend.chat() else {
                    self.toast("Reply not sent", "Chat is not connected.");
                    return Task::none();
                };
                self.inbox_read(&entries);
                Task::perform(
                    self.backend.run(async move {
                        engine
                            .send(OutgoingMessage {
                                channel_url,
                                text,
                                files: Vec::new(),
                                parent_id,
                            })
                            .await
                            .map_err(|e| e.to_string())
                    }),
                    Message::ChatDone,
                )
            }
            Some(Reply {
                target:
                    Target::Floor {
                        chat,
                        space,
                        floor,
                        sender,
                    },
                text,
            }) => {
                let Screen::Main(m) = &mut self.screen else {
                    return Task::none();
                };
                // See cards::Target::Floor.
                let same_place = m.space.name == space
                    && m.office.map.current_floor_id().map(str::to_owned) == floor;
                let sender_near = chat != SessionChat::Nearby
                    || m.office.map.in_earshot().iter().any(|a| a.id == sender);
                let public = chat == SessionChat::Public;
                let slot = usize::from(public);
                if !same_place || !sender_near {
                    let draft = &mut m.session_drafts[slot];
                    *draft = if draft.trim().is_empty() {
                        text
                    } else {
                        format!("{}\n{text}", draft.trim_end())
                    };
                    self.toast(
                        "Reply not sent",
                        "You are not where the message reached you anymore: your reply is in the Floor chat to check before sending.",
                    );
                    return self.update_main(Message::OpenSession(public));
                }
                self.inbox_read(&entries);
                let Screen::Main(m) = &mut self.screen else {
                    return Task::none();
                };
                // The Floor chat's own send, with the reply as its text; the draft and
                // Public/Nearby choice you had stay.
                let draft = std::mem::replace(&mut m.session_drafts[slot], text);
                let was = std::mem::replace(&mut m.session_public, public);
                let task = self.update_main(Message::SessionSend);
                if let Screen::Main(m) = &mut self.screen {
                    m.session_drafts[slot] = draft;
                    m.session_public = was;
                }
                task
            }
            Some(Reply {
                target: Target::Nudge { .. } | Target::Recording { .. },
                ..
            })
            | None => Task::none(),
        }
    }

    /// Message or Go to on a nudge card: the nudges from that person are answered and close.
    fn answer_nudge(&mut self, id: u64, go_to: bool) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let Some((key, uid)) = self.cards.get(id).and_then(|c| match &c.note.target {
            crate::cards::Target::Nudge { uid } => {
                Some((c.note.person_key(&m.office), uid.clone()))
            }
            _ => None,
        }) else {
            return Task::none();
        };
        let then = if go_to {
            Message::GoTo(key)
        } else if !uid.is_empty() {
            Message::OpenDirect(uid.clone())
        } else {
            return Task::none();
        };
        let entries = self.cards.dismiss_nudges(Some(id), Instant::now());
        self.inbox_read(&entries);
        self.inbox_seen(|a| matches!(a, crate::inbox::Action::Direct { uid: u } if *u == uid));
        self.update_main(then)
    }

    /// A card for `note`, kept in the notification center too; `reaction` as in
    /// [`crate::cards::Cards::push_reaction`].
    pub(super) fn show_card(
        &mut self,
        note: crate::cards::Note,
        key: Option<String>,
        at: Option<i64>,
        reaction: bool,
    ) {
        let entry = self.log_note(&note, key, at);
        let now = Instant::now();
        let id = if reaction {
            self.cards.push_reaction(note, now)
        } else {
            self.cards.push(note, now)
        };
        self.cards.link(id, entry);
    }

    /// Keeps a card's note in the notification center; `key` is the message's dedupe key, `at`
    /// when it was sent (Unix ms), if not now.
    fn log_note(
        &mut self,
        note: &crate::cards::Note,
        key: Option<String>,
        at: Option<i64>,
    ) -> Option<u64> {
        use crate::cards::Target;
        use crate::inbox::{Action, Item};
        let action = match &note.target {
            Target::Chat {
                channel_url,
                parent_id,
            } => Action::Chat {
                channel_url: channel_url.clone(),
                parent_id: *parent_id,
            },
            Target::Floor { chat, floor, .. } => Action::Floor {
                chat: (*chat).into(),
                floor: floor.clone(),
            },
            Target::Nudge { uid } if !uid.is_empty() => Action::Direct { uid: uid.clone() },
            Target::Nudge { .. } if !note.sender_id.is_empty() => Action::Person {
                key: note.sender_id.clone(),
            },
            Target::Nudge { .. } => Action::None,
            Target::Recording { id, .. } => Action::Recording { id: id.clone() },
        };
        let name = &note.sender_name;
        let title = match (&note.target, &note.place) {
            // As the system notification says it.
            (Target::Floor { chat, .. }, _) => match chat {
                SessionChat::Public => format!("{name} in Public Chat"),
                SessionChat::Nearby => format!("{name} nearby"),
                SessionChat::Private => format!("{name} (private)"),
            },
            (_, Some(place)) => format!("{name} in {place}"),
            (_, None) => name.clone(),
        };
        let mut new = Item::new(title, action).body(note.preview.clone()).sender(
            note.sender_id.clone(),
            name.clone(),
            note.avatar_url.clone(),
        );
        if let Some(at) = at {
            new = new.at(at);
        }
        if matches!(note.target, Target::Floor { .. }) {
            new = new.replacing();
        }
        new.key = key.or_else(|| match &note.target {
            Target::Recording { id, .. } => Some(format!("recording:{id}")),
            _ => None,
        });
        self.log(new)
    }

    /// Someone nudged you: a card that stays until closed, with Message and Go to.
    /// The caller loads its avatar (`want_chat_images`).
    pub(super) fn nudge_card(&mut self, data: &serde_json::Value, who: &str) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        let person = m.office.sender(data);
        let sender_id = person.map(|p| p.key.clone()).unwrap_or_else(|| {
            kumo_core::space::session::sender_ids(data)
                .next()
                .unwrap_or_default()
                .to_string()
        });
        let note = crate::cards::Note {
            target: crate::cards::Target::Nudge {
                uid: person.map(|p| p.uid.clone()).unwrap_or_default(),
            },
            sender_id,
            sender_name: who.to_string(),
            avatar_url: person.map(|p| p.avatar_url.clone()).unwrap_or_default(),
            place: None,
            preview: "Nudged you".into(),
        };
        self.show_card(note, None, None, false);
    }

    /// Returns the toast's click action, at most once.
    pub(super) fn dismiss_toast(&mut self, id: u64) -> Option<Message> {
        let now = Instant::now();
        let t = self.toasts.iter_mut().find(|t| t.id == id)?;
        t.anim.go_mut(false, now);
        t.action.take()
    }

    /// Unlike the X ([`Message::CloseToast`]), a click reads the toast's entry.
    pub(super) fn click_toast(&mut self, id: u64) -> Option<Message> {
        if let Some(entry) = self.toasts.iter_mut().find(|t| t.id == id)?.entry.take() {
            self.inbox_read(&[entry]);
        }
        self.dismiss_toast(id)
    }
}

/// The demo's people are made up: nothing of theirs reaches the system.
fn posts_to_system(main_focused: bool, demo: bool, allowed: bool) -> bool {
    !main_focused && !demo && allowed
}

/// Someone picking through emojis (on, off, another one) is told once in this long.
const REACTION_QUIET: std::time::Duration = std::time::Duration::from_secs(60);

type ReactionKey = (String, i64, String);

/// Whether this reaction was told less than `REACTION_QUIET` ago; if not, it is told now.
fn told_lately(
    told: &mut std::collections::HashMap<ReactionKey, Instant>,
    key: ReactionKey,
    now: Instant,
) -> bool {
    told.retain(|_, at| now.saturating_duration_since(*at) < REACTION_QUIET);
    if told.contains_key(&key) {
        return true;
    }
    told.insert(key, now);
    false
}

struct ChatCard<'a> {
    channel_url: &'a str,
    channel_title: &'a str,
    category: kumo_core::chat::ChannelCategory,
    parent_id: Option<i64>,
    sender_id: &'a str,
    /// Empty when not known.
    sender_name: &'a str,
    sender_avatar: Option<&'a str>,
    preview: String,
    reaction: bool,
    /// The message, for a new one (not a reaction).
    message_id: Option<i64>,
}

fn reaction_preview(
    emoji: &str,
    message: &str,
    file: Option<&kumo_core::chat::MessageRow>,
) -> String {
    match file {
        Some(f) if f.file_type.starts_with("image/") && f.file_type != "image/gif" => {
            format!("Reacted {emoji} to your photo")
        }
        Some(f) if f.file_type.starts_with("video/") => format!("Reacted {emoji} to your video"),
        Some(f) if f.file_type == "image/gif" => format!("Reacted {emoji} to your GIF"),
        Some(_) => format!("Reacted {emoji} to your file"),
        None if message.is_empty() => format!("Reacted {emoji} to your message"),
        None => format!("Reacted {emoji} to \u{201c}{message}\u{201d}"),
    }
}

const RECORDING_TITLE: &str = "Your recording is ready";
const RECORDING_BODY: &str = "Open it in Settings → Recordings to download it";

fn recording_note(id: String, channel: String) -> crate::cards::Note {
    crate::cards::Note {
        target: crate::cards::Target::Recording { id, channel },
        sender_id: String::new(),
        sender_name: RECORDING_TITLE.into(),
        avatar_url: String::new(),
        place: None,
        preview: RECORDING_BODY.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{REACTION_QUIET, posts_to_system, reaction_preview, told_lately};
    use web_time::Instant;

    #[test]
    fn the_same_reactor_on_the_same_message_is_told_once_a_minute() {
        let t0 = Instant::now();
        let mut told = std::collections::HashMap::new();
        let key = |user: &str| ("c".to_string(), 5, user.to_string());
        assert!(!told_lately(&mut told, key("amy"), t0));
        assert!(told_lately(&mut told, key("amy"), t0 + REACTION_QUIET / 2));
        assert!(!told_lately(&mut told, key("ben"), t0 + REACTION_QUIET / 2));
        // A fixed window: the reaction in between did not extend it.
        assert!(!told_lately(&mut told, key("amy"), t0 + REACTION_QUIET));
    }

    #[test]
    fn a_reaction_names_the_message_it_is_on() {
        assert_eq!(
            reaction_preview("👍", "See you at 3", None),
            "Reacted 👍 to \u{201c}See you at 3\u{201d}"
        );
        assert_eq!(
            reaction_preview("🎉", "", None),
            "Reacted 🎉 to your message"
        );
    }

    #[test]
    fn only_the_background_of_a_real_space_posts_to_the_system_when_allowed() {
        assert!(posts_to_system(false, false, true));
        assert!(!posts_to_system(true, false, true), "Kumo in front");
        assert!(!posts_to_system(false, true, true), "the demo");
        assert!(!posts_to_system(false, false, false), "turned off");
    }
}
