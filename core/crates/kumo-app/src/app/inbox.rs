//! The notification center's entries made and opened (see `crate::inbox`).

use iced::Task;
use web_time::Instant;

use super::{App, Message, Screen};
use crate::inbox::{Action, FloorChat, Item, Msg};
use kumo_core::calendar::MeetingTarget;

impl App {
    /// Someone's avatar, and the id an entry keeps for them: their chat user id, which
    /// outlives a census key (a new one after a re-join), when the office knows it.
    pub(super) fn lasting(&self, key: &str) -> (Option<String>, String) {
        let person = match &self.screen {
            Screen::Main(m) => m.office.person(key),
            _ => None,
        };
        let id = person
            .map(|p| p.uid.clone())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| key.to_string());
        (person.map(|p| p.avatar_url.clone()), id)
    }

    /// Keeps what just popped up in the space's notification center; returns its entry, for
    /// the toast or card that shows it to mark read when clicked.
    pub(crate) fn log(&mut self, new: Item) -> Option<u64> {
        match &mut self.screen {
            Screen::Main(m) => m.inbox.push(new),
            _ => None,
        }
    }

    pub(crate) fn inbox_read(&mut self, entries: &[u64]) {
        if let Screen::Main(m) = &mut self.screen {
            for &id in entries {
                m.inbox.mark_read(id);
            }
        }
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
            Action::Floor { chat, floor } => {
                let here = m.office.map.current_floor_id().map(str::to_owned);
                if floor.is_some() && floor != here {
                    let name = floor
                        .as_ref()
                        .and_then(|f| m.office.map.floors.iter().find(|x| &x.id == f))
                        .map_or("another Floor".to_string(), |f| f.name.clone());
                    self.toast("Not on this Floor", format!("That was said on {name}."));
                    return Task::none();
                }
                // A private message opens the tab that is current, as its card does.
                let public = match chat {
                    FloorChat::Public => true,
                    FloorChat::Nearby => false,
                    FloorChat::Private => m.session_public,
                };
                self.update_main(Message::OpenSession(public))
            }
            Action::Direct { uid } => self.update_main(Message::OpenDirect(uid)),
            Action::Person { key } => {
                let Some(key) = m.office.person(&key).map(|p| p.key.clone()) else {
                    self.toast("Not in the office", "They have left since.");
                    return Task::none();
                };
                m.people_panel.go_mut(true, Instant::now());
                // Else a filtered list may not show them.
                m.people_query.clear();
                self.update(Message::SelectPerson(Some(key)))
            }
            Action::People => {
                m.people_panel.go_mut(true, Instant::now());
                Task::none()
            }
            Action::Recording { id } => self.open_recording(id, None),
            Action::Meeting { target, ends, .. } => {
                if ends.is_some_and(|end| kumo_core::platform::now_ms() as i64 > end) {
                    self.toast("This meeting is over", "");
                    return Task::none();
                }
                let Some(target) = target else {
                    return Task::none();
                };
                // Kept with its Floor; walking there from the same Floor is no rejoin.
                let here = m.office.map.current_floor_id().map(String::from);
                let target = match target.into() {
                    MeetingTarget::Zone { floor, zone } => MeetingTarget::Zone {
                        floor: floor.filter(|f| Some(f) != here.as_ref()),
                        zone,
                    },
                    MeetingTarget::Floor(f) if Some(&f) == here.as_ref() => return Task::none(),
                    t => t,
                };
                self.go_to_meeting(target);
                Task::none()
            }
            Action::Updates => self.update(Message::ShowUpdates),
            Action::None => Task::none(),
        }
    }
}
