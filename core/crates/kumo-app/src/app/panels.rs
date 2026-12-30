//! The side panels, the status menu, reactions and the Floor chat.

use web_time::Instant;

use iced::Task;
use kumo_core::ClientOp;
use kumo_core::space::SessionChat;
use kumo_core::ws::SessionChatData;

use super::{App, MapMenu, Message, Screen, SessionLine};
use crate::anim;

impl App {
    pub(super) fn update_panels(&mut self, message: Message) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        match message {
            Message::TogglePeople => {
                let open = !m.people_panel.value();
                m.people_panel.go_mut(open, Instant::now());
            }
            Message::ToggleSection(section) => {
                self.settings.sidebar_collapsed.toggle(section);
                self.settings.save(&backend.data_dir);
            }
            Message::ToggleSortMenu => m.sort_menu = !m.sort_menu,
            Message::RowMenu(url) => {
                m.sort_menu = false;
                m.row_menu = url;
            }
            Message::MarkRead(url) => {
                m.row_menu = None;
                let Some(engine) = backend.chat() else {
                    return Task::none();
                };
                return Task::perform(
                    backend.run(
                        async move { engine.mark_read(&url).await.map_err(|e| e.to_string()) },
                    ),
                    Message::MarkedRead,
                );
            }
            Message::MarkedRead(Err(e)) => self.toast("Not marked as read", e),
            Message::MarkedRead(Ok(())) => {}
            Message::SortSidebar(sort) => {
                m.sort_menu = false;
                self.settings.sidebar_sort = sort;
                self.settings.save(&backend.data_dir);
            }
            Message::ToggleStatus(anchor) => {
                let open = !m.status_open() || m.status_anchor != anchor;
                if open && !m.status_open() {
                    // The message to edit starts as the one set now.
                    m.status_message = m
                        .office
                        .me()
                        .map(|p| p.status_message.clone())
                        .unwrap_or_default();
                }
                m.status_anchor = anchor;
                m.map_menu = None;
                m.close_status_menu(Instant::now());
                if open {
                    m.status_menu.go_mut(true, Instant::now());
                    use iced::widget::operation;
                    let id = crate::ui::sidebar::STATUS_INPUT;
                    return operation::focus(id).chain(operation::move_cursor_to_end(id));
                }
            }
            Message::ToggleChat => m.toggle_chat(Instant::now()),
            Message::CloseConversation => {
                m.conversation.go_mut(false, Instant::now());
                m.chat.thread_panel.go_mut(false, Instant::now());
            }
            Message::ShowUpdates => {
                let page =
                    self.update_panels(Message::SettingsPage(crate::settings_page::Page::Computer));
                let open = self.update_panels(Message::OpenSettings);
                // Updates is the page's last row; chained so the page's scroll to the top runs first.
                let end = iced::widget::operation::snap_to(
                    crate::ui::settings::SETTINGS_SCROLL,
                    iced::widget::scrollable::RelativeOffset::END,
                );
                return Task::batch([open, page.chain(end)]);
            }
            // Cmd+, while it is open: already there (opening again would drop unsaved edits).
            Message::OpenSettings if m.settings_dialog.value() => {}
            Message::OpenSettings => {
                super::chat::close_photo(m, &mut self.images);
                // Nothing under the dialog stays hovered.
                m.chat.unhover();
                m.card_hover.on = None;
                m.close_status_menu(Instant::now());
                m.settings_dialog.go_mut(true, Instant::now());
                self.rebinding_people = false;
                let name = backend.session().and_then(|s| s.display_name);
                m.account.open(&m.office, name.as_deref());
                // These reads are slow (a process list; device lists, the first of which starts
                // the call engine), so they are made off the UI thread, not in the dialog's first frames.
                let call_devices = if self.settings.join_calls && crate::calls::AVAILABLE {
                    Task::batch([read_audio_devices(backend.clone()), read_cameras(backend)])
                } else {
                    Task::none()
                };
                let devices = Task::batch([call_devices, super::sounds::read_sound_devices()]);
                #[cfg(not(target_arch = "wasm32"))]
                if self.relay_pane.tab == crate::relay_pane::Tab::Relay {
                    return Task::batch([
                        self.check_better_kumo(),
                        devices,
                        self.relay_tab_shown(),
                    ]);
                }
                return Task::batch([self.check_better_kumo(), devices]);
            }
            Message::OpenGuide => {
                m.guide = Some(crate::onboarding::Guide::default());
                m.settings_query.clear();
                let open = self.update_panels(Message::OpenSettings);
                return Task::batch([open, self.guide_shows(crate::onboarding::Step::Welcome)]);
            }
            Message::GuideStep(step) => {
                let Some(guide) = &mut m.guide else {
                    return Task::none();
                };
                guide.step = step;
                return self.guide_shows(step);
            }
            Message::FinishGuide => return self.update_panels(Message::CloseSettings),
            Message::SettingsPage(page) => {
                m.settings_query.clear();
                self.quick_reaction_edit = None;
                self.rebinding_people = false;
                let was = std::mem::replace(&mut m.settings_page, page);
                let top = iced::widget::operation::scroll_to(
                    crate::ui::settings::SETTINGS_SCROLL,
                    iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                );
                #[cfg(not(target_arch = "wasm32"))]
                {
                    use crate::relay_pane::{Msg, Tab};
                    if was == crate::settings_page::Page::Recordings && page != was {
                        self.relay_pane.left_recordings();
                    }
                    let tab = if page.relay() { Tab::Relay } else { Tab::Kumo };
                    if self.relay_pane.tab != tab {
                        return Task::batch([top, self.on_relay_pane(Msg::Tab(tab))]);
                    }
                    if tab == Tab::Relay && was != page {
                        return Task::batch([top, self.relay_tab_shown()]);
                    }
                }
                let _ = was;
                return top;
            }
            // Closing, the dialog is still drawn as it fades; opening, it is scaled, so the press
            // is not where the pointer is in the window.
            Message::SettingsGrab(..)
                if !m.settings_dialog.value()
                    || (m.settings_dialog.is_animating(Instant::now())
                        && !crate::anim::reduced()) => {}
            Message::SettingsGrab(grip, p) => {
                if let Some(area) = crate::ui::settings_area(self.window_size) {
                    let start =
                        crate::settings_page::Frame::resolve(self.settings.settings_frame, area);
                    m.settings_grab =
                        Some(crate::settings_page::Drag::new(grip, start, (p.x, p.y)));
                }
            }
            Message::SettingsDrag(p) => {
                let area = crate::ui::settings_area(self.window_size);
                match (&mut m.settings_grab, area) {
                    (Some(drag), Some(area)) => match drag.to((p.x, p.y), area) {
                        Some(frame) => self.settings.settings_frame = Some(frame),
                        None => crate::quiet(),
                    },
                    _ => crate::quiet(),
                }
            }
            Message::SettingsRelease => {
                let moved = m.settings_grab.take().is_some_and(|drag| drag.moved);
                if moved {
                    self.settings.save(&backend.data_dir);
                } else {
                    crate::quiet();
                }
            }
            Message::SettingsResetFrame => {
                m.settings_grab = None;
                if self.settings.settings_frame.take().is_some() {
                    self.settings.save(&backend.data_dir);
                }
            }
            Message::SettingsQuery(query) => {
                m.settings_query = query;
                self.quick_reaction_edit = None;
                self.rebinding_people = false;
            }
            Message::RebindPeople(on) => {
                self.rebinding_people = on;
                if on {
                    self.quick_reaction_edit = None;
                }
            }
            Message::SetPeopleKey(c) => {
                self.rebinding_people = false;
                self.settings.people_key = c.to_ascii_lowercase();
                self.settings.save(&backend.data_dir);
            }
            Message::SettingsTyped(c)
                if m.settings_dialog.value() && m.guide.is_none() && m.secret_typed.push(c) =>
            {
                self.settings.others_privacy_unlocked = true;
                return self.update_panels(Message::SettingsPage(
                    crate::settings_page::Page::OthersPrivacy,
                ));
            }
            Message::SettingsTyped(_) => {}
            Message::FocusSettingsSearch if !m.settings_dialog.value() => {}
            Message::FocusSettingsSearch => {
                self.rebinding_people = false;
                return iced::widget::operation::focus(crate::ui::settings::SETTINGS_SEARCH);
            }
            Message::CloseSettings => {
                self.quick_reaction_edit = None;
                self.rebinding_people = false;
                m.present.shown_recording = None;
                m.present.older_recordings = false;
                // Closed or finished, the guide does not open by itself again.
                if m.guide.take().is_some() {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        use crate::relay_pane::Tab;
                        self.relay_pane.tab = if m.settings_page.relay() {
                            Tab::Relay
                        } else {
                            Tab::Kumo
                        };
                    }
                    if !self.settings.guide_seen {
                        self.settings.guide_seen = true;
                        self.settings.save(&backend.data_dir);
                    }
                }
                m.settings_grab = None;
                m.settings_query.clear();
                m.secret_typed = Default::default();
                m.settings_dialog.go_mut(false, Instant::now());
                #[cfg(not(target_arch = "wasm32"))]
                self.relay_pane.closed();
                // Closing the dialog drops an unsaved theme and puts the chosen one back.
                if self.theme_editor.take().is_some() {
                    crate::theme::set_tokens(crate::themes::resolve(
                        &self.settings.theme,
                        &self.settings.custom_themes,
                        self.system_dark,
                    ));
                    m.redraw_map();
                }
            }
            Message::ToggleMapMenu(menu) => {
                m.map_menu = if m.map_menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                if matches!(m.map_menu, Some(MapMenu::Reactions | MapMenu::OwnReactions)) {
                    m.emote_query.clear();
                }
                if m.map_menu == Some(MapMenu::OwnReactions) {
                    // Your card and the picker take the same place beside you.
                    m.close_card();
                }
                if m.map_menu == Some(MapMenu::Notifications) {
                    return self.want_chat_images();
                }
            }
            Message::StatusNote(s) => {
                if s.trim().is_empty() {
                    m.status_saving = false;
                }
                m.status_message = s;
                return typed(m, &backend);
            }
            Message::SetStatus(availability) => {
                // A pause timer still running must not save over this.
                m.status_edits += 1;
                // The typed text belongs to the status being left, as in the official app.
                m.status_message = m
                    .status_messages
                    .go(owner(m), &m.status_message, availability);
                backend.send(ClientOp::SetUserStatus(crate::status_note::user_change(
                    availability,
                    &m.status_message,
                )));
                m.close_status_menu(Instant::now());
            }
            Message::ToggleSaveAs => m.status_saving = !m.status_saving,
            Message::SaveCurrentStatus => {
                let availability = owner(m);
                return self.update_main(Message::SaveStatus(Some(availability)));
            }
            Message::SaveStatus(availability) => {
                m.status_saving = false;
                if crate::status_note::save(
                    &mut self.settings.saved_statuses,
                    &m.status_message,
                    availability,
                ) {
                    self.settings.save(&backend.data_dir);
                }
            }
            Message::ApplySavedStatus(i) => {
                let Some(saved) = self.settings.saved_statuses.get(i) else {
                    return Task::none();
                };
                let change = saved.change(owner(m));
                apply_status(m, &backend, change);
                m.close_status_menu(Instant::now());
            }
            Message::RemoveSavedStatus(i) if i < self.settings.saved_statuses.len() => {
                self.settings.saved_statuses.remove(i);
                m.saved_edit = None;
                self.settings.save(&backend.data_dir);
            }
            Message::ToggleSavedStatuses => {
                m.saved_edit = None;
                self.settings.saved_statuses_collapsed = !self.settings.saved_statuses_collapsed;
                self.settings.save(&backend.data_dir);
            }
            Message::SavedDragStart(i) => {
                m.saved_edit = None;
                m.saved_drag = Some(i);
            }
            // Saved on each move: a drag can also end by the menu closing, with no release seen.
            Message::SavedDragOver(to) => {
                if let Some(from) = m.saved_drag
                    && crate::status_note::move_item(&mut self.settings.saved_statuses, from, to)
                {
                    m.saved_drag = Some(to);
                    self.settings.save(&backend.data_dir);
                }
            }
            Message::SavedDragEnd => m.saved_drag = None,
            Message::EditSavedStatus(i) => {
                if let Some(saved) = self.settings.saved_statuses.get(i) {
                    m.saved_edit = Some(crate::status_note::SavedEdit::new(i, saved));
                    let id = crate::ui::sidebar::SAVED_EDIT_INPUT;
                    use iced::widget::operation;
                    return operation::focus(id).chain(operation::move_cursor_to_end(id));
                }
            }
            Message::SavedEditInput(s) => {
                if let Some(e) = m.saved_edit.as_mut() {
                    e.message = s;
                }
            }
            Message::SavedEditAvailability(a) => {
                if let Some(e) = m.saved_edit.as_mut() {
                    e.availability = a;
                    // Keeps Enter and Escape working after a click on a chip.
                    return iced::widget::operation::focus(crate::ui::sidebar::SAVED_EDIT_INPUT);
                }
            }
            // Keeps the field open when the edit is refused.
            Message::SavedEditSave => {
                if let Some(e) = &m.saved_edit
                    && e.apply(&mut self.settings.saved_statuses)
                {
                    m.saved_edit = None;
                    self.settings.save(&backend.data_dir);
                }
            }
            Message::SavedEditCancel => m.saved_edit = None,
            Message::StatusMenuSave => {
                // During an idle Away, owner is Available: acting on the status means being back.
                let availability = owner(m);
                return self.update_main(Message::SetStatus(availability));
            }
            Message::QuickStatus { availability, note } => {
                let set_now = m
                    .office
                    .me()
                    .map(|p| p.status_message.clone())
                    .unwrap_or_default();
                let current = m.status_messages.go(owner(m), &set_now, availability);
                let (change, open) = crate::status_note::shortcut(availability, &current);
                backend.send(ClientOp::SetUserStatus(change));
                if note {
                    m.close_status_menu(Instant::now());
                    m.status_note = Some(open);
                    return iced::widget::operation::focus(crate::status_note::INPUT);
                }
            }
            Message::StatusNoteInput(s) => {
                if let Some(n) = m.status_note.as_mut() {
                    n.draft = s;
                    return typed(m, &backend);
                }
            }
            Message::StatusNoteSave => {
                m.status_edits += 1;
                if let Some(n) = m.status_note.take() {
                    m.status_messages.set(n.availability, &n.draft);
                    backend.send(ClientOp::SetUserStatus(n.change()));
                }
            }
            Message::StatusNoteKeep => {
                let Some(n) = &m.status_note else {
                    return Task::none();
                };
                // ⌘S on an empty draft would clear the status: there is nothing to save.
                if n.draft.trim().is_empty() {
                    return Task::none();
                }
                if crate::status_note::save(
                    &mut self.settings.saved_statuses,
                    &n.draft,
                    Some(n.availability),
                ) {
                    self.settings.save(&backend.data_dir);
                }
                return self.update_main(Message::StatusNoteSave);
            }
            Message::StatusNotePick(k) => {
                let Some(change) = m
                    .status_note
                    .as_ref()
                    .and_then(|n| n.pick(&self.settings.saved_statuses, k))
                else {
                    return Task::none();
                };
                self.idle.away = false;
                // A typing pause before the pick would otherwise send the draft after it.
                m.status_edits += 1;
                m.status_note = None;
                m.status_messages.set(change.availability, &change.message);
                backend.send(ClientOp::SetUserStatus(change));
            }
            Message::StatusNoteClose => {
                m.status_edits += 1;
                m.status_note = None;
            }
            Message::StatusTyped(n) if n == m.status_edits => {
                let me = m.office.me();
                let change = match &m.status_note {
                    Some(note) => note.change(),
                    None => crate::status_note::user_change(owner(m), &m.status_message),
                };
                if me.is_some_and(|p| p.status_message.trim() != change.message) {
                    backend.send(ClientOp::SetUserStatus(change));
                }
            }
            Message::Emote(emoji) => {
                // Only the dock's picker stays open for another pick.
                if m.map_menu == Some(MapMenu::OwnReactions) {
                    m.map_menu = None;
                }
                backend.send(ClientOp::Emote { emoji });
            }
            Message::OwnTileHover(on) => {
                m.own_tile_hovered = on;
                // Your card opens beside your tile after a rest, as others' do.
                if let Some(me) = m.office.map.me().map(|a| a.id.clone()) {
                    if on {
                        m.hover(Some(me));
                    } else {
                        m.unhover(&me);
                    }
                }
            }
            Message::OwnReactHover(on) => m.own_react_hovered = on,
            Message::PersonCard(msg) => m.chat_card.update(msg, Instant::now()),
            Message::EmoteQuery(q) => m.emote_query = q,
            Message::EmoteGroup(i) => {
                m.emote_group = i;
                m.emote_query.clear();
            }
            Message::CloseMenus => m.close_menus(Instant::now()),
            Message::SessionDraft(action) => {
                m.session_drafts[usize::from(m.session_public)].perform(action);
            }
            Message::SessionStep(step) => {
                m.session_drafts[usize::from(m.session_public)].step(step);
            }
            Message::OpenSession(public) => {
                let here = m.office.map.current_floor_id().map(String::from);
                m.inbox.mark_read_where(|a| {
                    matches!(a, crate::inbox::Action::Floor { chat, floor }
                        if (floor.is_none() || *floor == here)
                            && ((*chat == crate::inbox::FloorChat::Public) == public
                                || *chat == crate::inbox::FloorChat::Private))
                });
                super::chat::close_photo(m, &mut self.images);
                m.row_menu = None;
                if let Some(old) = m.chat.open.take() {
                    backend.with_chat(|c| c.close(&old));
                    m.drafts.stash(&old, &mut m.chat.composer);
                    m.chat.composer.clear();
                }
                m.chat.thread = None;
                m.chat.thread_panel = anim::toggle(false, anim::PANEL);
                m.chat.reaction_picker = None;
                m.chat.edit = None;
                m.session_public = public;
                m.session_open = true;
                let now = Instant::now();
                let chat = if public {
                    SessionChat::Public
                } else {
                    SessionChat::Nearby
                };
                self.cards.seen_floor(chat, now);
                m.conversation.go_mut(true, now);
                if !m.chat_shown() {
                    m.toggle_chat(now);
                }
                // Not into a field under a dialog: what is typed would go there unseen.
                if !m.modal_open() {
                    return iced::widget::operation::focus(crate::ui::session::INPUT);
                }
            }
            Message::SessionSend => {
                let public = m.session_public;
                let text = m.session_drafts[usize::from(public)].text();
                if send_floor_chat(m, &backend, public, &text) {
                    m.session_drafts[usize::from(public)].take();
                }
            }
            _ => {}
        }
        Task::none()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_audio_devices(
    backend: std::sync::Arc<crate::backend::Backend>,
) -> Task<Message> {
    Task::perform(
        crate::os::blocking(move || backend.calls.devices(&backend)),
        |devices| {
            let (mics, speakers) = devices.unwrap_or_default();
            Message::AudioDevices(mics, speakers)
        },
    )
}

/// The browser has no device list to read.
#[cfg(target_arch = "wasm32")]
pub(super) fn read_audio_devices(_: std::sync::Arc<crate::backend::Backend>) -> Task<Message> {
    Task::none()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_cameras(backend: std::sync::Arc<crate::backend::Backend>) -> Task<Message> {
    Task::perform(
        crate::os::blocking(move || backend.calls.cameras()),
        |cameras| Message::Cameras(cameras.unwrap_or_default()),
    )
}

#[cfg(target_arch = "wasm32")]
pub(super) fn read_cameras(_: std::sync::Arc<crate::backend::Backend>) -> Task<Message> {
    Task::none()
}

/// How long typing in a status message pauses before the message is saved.
const STATUS_PAUSE: std::time::Duration = std::time::Duration::from_millis(800);

/// Counts an edit to a status message and saves it once typing pauses, without Enter.
fn typed(m: &mut super::Main, backend: &crate::backend::Backend) -> Task<Message> {
    m.status_edits += 1;
    let n = m.status_edits;
    Task::perform(
        backend.run(async {
            kumo_core::platform::time::sleep(STATUS_PAUSE).await;
            Ok(())
        }),
        move |_: Result<(), String>| Message::StatusTyped(n),
    )
}

/// Sets your status as a saved status does: the message of the status you leave is kept for
/// when it comes back.
pub(super) fn apply_status(
    m: &mut super::Main,
    backend: &crate::backend::Backend,
    change: kumo_core::ws::UserStatusChange,
) {
    m.status_edits += 1;
    // Closed, the menu's field may hold an old text: the message set now is the one left.
    if !m.status_open() {
        m.status_message = m
            .office
            .me()
            .map(|p| p.status_message.clone())
            .unwrap_or_default();
    }
    let from = owner(m);
    if change.availability != from {
        m.status_messages.set(from, &m.status_message);
    }
    m.status_messages.set(change.availability, &change.message);
    m.status_message = change.message.clone();
    backend.send(ClientOp::SetUserStatus(change));
}

/// Sends `text` to Nearby Chat (the people in earshot) or Public Chat and shows it as yours;
/// false when there is nothing to send.
pub(super) fn send_floor_chat(
    m: &mut super::Main,
    backend: &crate::backend::Backend,
    public: bool,
    text: &str,
) -> bool {
    let text = text.trim().to_string();
    if text.is_empty() {
        return false;
    }
    let map = &m.office.map;
    let mut participants: Vec<String> = map
        .in_earshot()
        .iter()
        .map(|a| crate::bridge::uid_of(&m.office, a))
        .filter(|u| !u.is_empty())
        .collect();
    participants.sort();
    participants.dedup();
    let (range, zone_id, chat) = if public {
        ("space", None, SessionChat::Public)
    } else {
        (
            "nearby",
            map.me().and_then(|me| me.zone_id.clone()),
            SessionChat::Nearby,
        )
    };
    backend.send(ClientOp::Chat(SessionChatData {
        message: text.clone(),
        range: range.into(),
        participant_ids: if public { Vec::new() } else { participants },
        zone_id,
    }));
    m.session
        .push(SessionLine::new(chat, "You".into(), text, true));
    true
}

/// Your availability as the status menu counts it: an idle Away belongs to Available.
pub(super) fn owner(m: &super::Main) -> kumo_core::ws::Availability {
    let me = m.office.me();
    crate::status_note::owner(
        me.map_or("", |p| p.availability.as_str()),
        me.is_some_and(|p| p.idle),
    )
}

impl App {
    /// The guide moved to `step`: its top shows, and the Relay is read while a step shows its
    /// settings (as Settings reads it on Phones, Recordings and AI agents).
    fn guide_shows(&mut self, step: crate::onboarding::Step) -> Task<Message> {
        let top = iced::widget::operation::scroll_to(
            crate::ui::settings::SETTINGS_SCROLL,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::relay_pane::{Msg, Tab};
            let tab = if step.uses_relay() {
                Tab::Relay
            } else {
                Tab::Kumo
            };
            if self.relay_pane.tab != tab {
                return Task::batch([top, self.on_relay_pane(Msg::Tab(tab))]);
            }
        }
        let _ = step;
        top
    }
}
