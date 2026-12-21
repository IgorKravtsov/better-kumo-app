//! The notification center's entries made and opened (see `crate::inbox`).

use iced::Task;
use web_time::Instant;

use super::{App, Message, Screen};
use crate::inbox::{Action, Msg};

impl App {
    /// Keeps what just popped up in the space's notification center.
    pub(crate) fn log(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        sender_id: impl Into<String>,
        avatar_url: impl Into<String>,
        action: Action,
    ) {
        if let Screen::Main(m) = &mut self.screen {
            m.inbox.push(title, body, sender_id, avatar_url, action);
        }
    }

    /// [`Self::log`] unless the same is kept already.
    pub(crate) fn log_once(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        sender_id: impl Into<String>,
        avatar_url: impl Into<String>,
        action: Action,
    ) {
        let body = body.into();
        if matches!(&self.screen, Screen::Main(m) if m.inbox.has(&action, &body)) {
            return;
        }
        self.log(title, body, sender_id, avatar_url, action);
    }

    /// What `opened` opens was seen elsewhere: its entries are read.
    pub(crate) fn inbox_seen(&mut self, opened: impl Fn(&Action) -> bool) {
        if let Screen::Main(m) = &mut self.screen {
            m.inbox.mark_read_where(opened);
        }
    }

    pub(super) fn on_inbox(&mut self, msg: Msg) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match msg {
            Msg::Remove(id) => m.inbox.remove(id),
            Msg::MarkAllRead => m.inbox.mark_all_read(),
            Msg::Clear => m.inbox.clear(),
            Msg::Download(id) => {
                let Some(Action::Recording { id: rec }) = m.inbox.get(id).map(|e| e.action.clone())
                else {
                    return Task::none();
                };
                m.inbox.mark_read(id);
                return self.update_present(crate::present::Msg::Download(rec));
            }
            Msg::Open(id) => {
                let Some(action) = m.inbox.get(id).map(|e| e.action.clone()) else {
                    return Task::none();
                };
                m.inbox.mark_read(id);
                m.map_menu = None;
                return self.open_action(action);
            }
        }
        Task::none()
    }

    /// What the entry's card or prompt did; a toast says why when it no longer can.
    fn open_action(&mut self, action: Action) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match action {
            Action::Chat {
                channel_url,
                parent_id,
            } => {
                if !m.channels.iter().any(|c| c.url == channel_url) {
                    self.toast(
                        "Conversation not found",
                        "It was deleted, or you are no longer in it.",
                    );
                    return Task::none();
                }
                self.open_conversation(channel_url, parent_id)
            }
            Action::Floor { public } => self.update_main(Message::OpenSession(public)),
            Action::Direct { uid } => self.update_main(Message::OpenDirect(uid)),
            Action::Person { key } => {
                if m.office.person(&key).is_none() {
                    self.toast("Not in the office", "They have left since.");
                    return Task::none();
                }
                m.people_panel.go_mut(true, Instant::now());
                m.selected_person = Some(key);
                Task::none()
            }
            Action::People => {
                m.people_panel.go_mut(true, Instant::now());
                Task::none()
            }
            Action::Recording { id } => self.open_recording(id, None),
            Action::Meeting(target) => {
                self.go_to_meeting(target.into());
                Task::none()
            }
            Action::Updates => self.update(Message::ShowUpdates),
            Action::None => Task::none(),
        }
    }
}
