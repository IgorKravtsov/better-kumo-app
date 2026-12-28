//! Conversations in windows of their own: opened from a conversation's menu in the sidebar
//! (right click) or its header, moved and sized anywhere, closed like any window.
//!
//! Each window keeps its own [`ChatPane`]. The chat's handlers work on `Main::chat`, so a
//! window's message is handled with its pane swapped in there for the time (`with_pane`), and
//! what the handler starts comes back to the same window.

use iced::{Task, window};

use super::{App, Message, Screen};
use crate::chat_state::{ChatPane, Popout};

/// The window a conversation opens in.
const SIZE: iced::Size = iced::Size::new(480.0, 680.0);
const MIN_SIZE: iced::Size = iced::Size::new(340.0, 360.0);

/// Messages a conversation's window handles with its own conversation.
fn for_pane(message: &Message) -> bool {
    matches!(
        message,
        Message::ChatScrolled { .. }
            | Message::LoadOlder
            | Message::OlderLoaded(..)
            | Message::OpenThread(..)
            | Message::OpenThreadPanel(..)
            | Message::CloseThread
            | Message::ToggleReactionPicker(..)
            | Message::ReactionQuery(..)
            | Message::ReactionGroup(..)
            | Message::ThreadDraft(..)
            | Message::ThreadStep(..)
            | Message::SendThread
            | Message::React(..)
            | Message::Hover(..)
            | Message::Unhover(..)
            | Message::ToolbarHover(..)
            | Message::Edit(..)
            | Message::EditAction(..)
            | Message::EditStep(..)
            | Message::SaveEdit
            | Message::CancelEdit
            | Message::Delete(..)
            | Message::AskDelete(..)
            | Message::CancelDelete
            | Message::Compose(..)
            | Message::ComposeStep(..)
            | Message::FieldStep(..)
            | Message::MentionPick(..)
            | Message::MentionMove(..)
            | Message::MentionDismiss
            | Message::ToggleGifs
            | Message::GifQuery(..)
            | Message::GifsScrolled { .. }
            | Message::GifsFound(..)
            | Message::SendGif(..)
            | Message::ToggleEmoji
            | Message::FocusComposer
            | Message::EmojiQuery(..)
            | Message::EmojiGroup(..)
            | Message::InsertEmoji(..)
            | Message::Paste
            | Message::Pasted(..)
            | Message::PasteText(..)
            | Message::FileHovered
            | Message::FilesHoveredLeft
            | Message::FileDropped(..)
            | Message::AttachFiles
            | Message::FilesPicked(..)
            | Message::FileLoaded(..)
            | Message::RemoveFile(..)
            | Message::Send
            | Message::DraftAutosave(..)
    )
}

impl App {
    pub(crate) fn is_popout(&self, id: window::Id) -> bool {
        matches!(&self.screen, Screen::Main(m) if m.popouts.iter().any(|p| p.id == id))
    }

    /// Runs `f` with window `id`'s conversation as `Main::chat`; `None` when there is no such
    /// window.
    pub(super) fn with_pane<R>(
        &mut self,
        id: window::Id,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let Screen::Main(m) = &mut self.screen else {
            return None;
        };
        let p = m.popouts.iter_mut().find(|p| p.id == id)?;
        std::mem::swap(&mut m.chat, &mut p.pane);
        let outer = self.pane_window.replace(id);
        let r = f(self);
        self.pane_window = outer;
        // `f` may have replaced the screen.
        if let Screen::Main(m) = &mut self.screen
            && let Some(p) = m.popouts.iter_mut().find(|p| p.id == id)
        {
            std::mem::swap(&mut m.chat, &mut p.pane);
        }
        Some(r)
    }

    /// A message from window `id` (see [`Message::Window`]).
    pub(super) fn on_window_msg(&mut self, id: window::Id, message: Message) -> Task<Message> {
        if !self.is_popout(id) {
            // A closed window's late answer (a page, a file read) is not the main one's.
            if Some(id) != self.window && for_pane(&message) {
                return Task::none();
            }
            return self.handle(message);
        }
        match message {
            Message::DockPopout => self.dock_popout(id),
            Message::OpenPhoto(url) => {
                self.with_pane(id, |app| {
                    if let Screen::Main(m) = &mut app.screen {
                        m.chat.unhover();
                    }
                });
                let task = self.handle(Message::OpenPhoto(url));
                if let Screen::Main(m) = &mut self.screen {
                    m.photo_window = Some(id);
                }
                task
            }
            message if for_pane(&message) => self
                .with_pane(id, |app| app.update_main(message))
                .unwrap_or_else(Task::none)
                .map(move |m| Message::Window(id, Box::new(m))),
            message => self.handle(message),
        }
    }

    /// Opens conversation `url` in a window of its own, or brings its window forward. Open
    /// beside the map, it moves to the window as it is (what is typed included).
    pub(super) fn pop_out(&mut self, url: String) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        m.row_menu = None;
        if let Some(p) = m
            .popouts
            .iter()
            .find(|p| p.pane.open.as_deref() == Some(&url))
        {
            return raise(p, true);
        }
        let docked = m.chat.open.as_deref() == Some(url.as_str());
        let mut pane = if docked {
            let pane = std::mem::take(&mut m.chat);
            m.conversation = crate::anim::toggle(false, crate::anim::PANEL);
            self.backend.with_chat(|c| c.close(&url));
            pane
        } else {
            let mut pane = ChatPane {
                open: Some(url.clone()),
                ..ChatPane::default()
            };
            if let Some(d) = m.drafts.take(&url) {
                d.restore(&mut pane.composer);
            }
            pane
        };
        // The window has no side panel: threads open in place there.
        if let Some(t) = &mut pane.thread {
            t.mode = crate::chat_state::ThreadMode::Inline;
        }
        pane.thread_panel = crate::anim::toggle(false, crate::anim::PANEL);
        pane.unhover();
        pane.drop_hover = false;
        self.backend.with_chat(|c| c.open_also(&url));
        let (id, open) = window::open(window::Settings {
            size: SIZE,
            min_size: Some(MIN_SIZE),
            ..crate::window()
        });
        pane.window = Some(id);
        let ids = pane.ids.clone();
        m.popouts.push(Popout { id, pane });
        let load = self
            .with_pane(id, |app| {
                app.reload_messages();
                app.want_chat_images()
            })
            .unwrap_or_else(Task::none);
        Task::batch([
            // Chained: a focus sent before the window exists reaches no composer.
            open.discard()
                .chain(iced::widget::operation::focus(ids.composer.clone())),
            load.map(move |m| Message::Window(id, Box::new(m))),
            crate::ui::chat::to_newest(&ids),
        ])
    }

    /// Closes conversation window `id`, keeping what was typed as the conversation's draft.
    pub(super) fn close_popout(&mut self, id: window::Id) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return window::close(id);
        };
        let Some(i) = m.popouts.iter().position(|p| p.id == id) else {
            return window::close(id);
        };
        let mut p = m.popouts.remove(i);
        if let Some(url) = &p.pane.open {
            m.drafts.stash(url, &mut p.pane.composer);
            self.backend.with_chat(|c| c.close_also(url));
        }
        if m.photo_window == Some(id) {
            super::chat::close_photo(m, &mut self.images);
        }
        // Its `Unfocused` comes after it is closed, and is ignored then.
        if self.active_popout == Some(id) {
            self.active_popout = None;
            self.focused = false;
        }
        self.closed_windows.insert(id);
        window::close(id)
    }

    /// The space is being left (another space, signing out): every conversation keeps its
    /// draft, and the windows close (`App::update`).
    pub(super) fn leave_main(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if let Some(url) = m.chat.open.take() {
            m.drafts.stash(&url, &mut m.chat.composer);
            self.backend.with_chat(|c| c.close(&url));
        }
        for mut p in std::mem::take(&mut m.popouts) {
            if let Some(url) = &p.pane.open {
                m.drafts.stash(url, &mut p.pane.composer);
                self.backend.with_chat(|c| c.close_also(url));
            }
            self.closed_windows.insert(p.id);
            self.closing.push(p.id);
        }
        if self.active_popout.take().is_some() {
            self.focused = false;
        }
    }

    /// Before Kumo quits: what is typed is saved, and the saves are waited for (a little).
    pub(super) fn save_drafts(&mut self) {
        if let Screen::Main(m) = &mut self.screen {
            for pane in std::iter::once(&m.chat).chain(m.popouts.iter().map(|p| &p.pane)) {
                if let Some(url) = &pane.open {
                    m.drafts.autosave(url, &pane.composer);
                }
            }
        }
        crate::drafts::flush();
        crate::inbox::flush();
    }

    /// Back beside the map from window `id`, as it is; the window closes.
    fn dock_popout(&mut self, id: window::Id) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(i) = m.popouts.iter().position(|p| p.id == id) else {
            return Task::none();
        };
        let mut p = m.popouts.remove(i);
        // Its `Unfocused` comes after it is closed, and is ignored then.
        if self.active_popout == Some(id) {
            self.active_popout = None;
            self.focused = false;
        }
        self.closed_windows.insert(id);
        let Some(url) = p.pane.open.clone() else {
            return window::close(id);
        };
        self.backend.with_chat(|c| c.close_also(&url));
        if m.photo_window == Some(id) {
            super::chat::close_photo(m, &mut self.images);
        }
        if let Some(old) = m.chat.open.take() {
            m.drafts.stash(&old, &mut m.chat.composer);
            self.backend.with_chat(|c| c.close(&old));
        }
        p.pane.window = None;
        let ids = p.pane.ids.clone();
        m.chat = p.pane;
        m.session_open = false;
        let now = web_time::Instant::now();
        m.conversation.go_mut(true, now);
        if !m.chat_panel.value() {
            m.chat_panel.go_mut(true, now);
        }
        self.backend.with_chat(|c| c.open(&url));
        // The main window may be closed to the tray.
        let main = match self.main_window() {
            Some(main) => window::gain_focus(main),
            None => self.show_window(),
        };
        Task::batch([
            window::close(id),
            self.want_chat_images(),
            crate::ui::chat::to_newest(&ids),
            main.chain(iced::widget::operation::focus(ids.composer.clone())),
        ])
    }

    /// The windows showing conversation `url`.
    /// The conversations in front of the user: the one in the focused window, when it shows one
    /// (the main window's only while its chat panel is out).
    pub(super) fn seen_channels(&self) -> Vec<String> {
        let Screen::Main(m) = &self.screen else {
            return Vec::new();
        };
        if !self.focused {
            return Vec::new();
        }
        let open = match self.active_popout {
            Some(id) => m
                .popouts
                .iter()
                .find(|p| p.id == id)
                .and_then(|p| p.pane.open.clone()),
            None if m.chat_panel.value() && m.conversation.value() => m.chat.open.clone(),
            None => None,
        };
        open.into_iter().collect()
    }

    /// Tells the chat engine [`seen_channels`](Self::seen_channels): only those are marked read
    /// as messages arrive.
    pub(super) fn sync_seen(&self) {
        let seen = self.seen_channels();
        self.backend.with_chat(|c| c.set_seen(seen));
    }

    pub(super) fn popouts_of(&self, url: &str) -> Vec<window::Id> {
        match &self.screen {
            Screen::Main(m) => m
                .popouts
                .iter()
                .filter(|p| p.pane.open.as_deref() == Some(url))
                .map(|p| p.id)
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Brings conversation window `p` forward, with the cursor in its message box when `focus` and
/// nothing half-typed there (a thread reply, an edit) would lose it.
pub(super) fn raise(p: &Popout, focus: bool) -> Task<Message> {
    let raise = window::gain_focus(p.id);
    if focus && p.pane.thread.is_none() && p.pane.edit.is_none() {
        Task::batch([
            raise,
            iced::widget::operation::focus(p.pane.ids.composer.clone()),
        ])
    } else {
        raise
    }
}
