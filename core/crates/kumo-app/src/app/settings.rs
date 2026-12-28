//! Themes, the avatar look and Settings' switches.

use iced::Task;

use std::time::Duration;

use web_time::Instant;

use super::{App, Message, Screen, SettingKey, ThemeDraft};
use crate::look::Edit;

/// A drag or typing that pauses this long has settled, even before the slider is let go.
const LOOK_SETTLES: Duration = Duration::from_millis(300);

impl App {
    pub(super) fn apply_theme(&self) {
        let tokens = match self.theme_editor.as_ref().and_then(ThemeDraft::base) {
            Some(base) => crate::theme::Tokens::derive(base),
            None => crate::themes::resolve(
                &self.settings.theme,
                &self.settings.custom_themes,
                self.system_dark,
            ),
        };
        crate::theme::set_tokens(tokens);
        if let Screen::Main(m) = &self.screen {
            // Labels on the map are drawn in theme colours.
            m.redraw_map();
        }
    }

    /// Saves the look and masks avatars with its corner, once per settled change rather
    /// than for every step of a drag: the textures are prepared again (from the disk cache)
    /// for each corner, the old ones drawn meanwhile.
    fn settle_look(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.look_unsettled) {
            return Task::none();
        }
        self.settings.save(&self.backend.data_dir);
        if self
            .images
            .set_avatar_corner(crate::look::get().corner_pct())
        {
            return Task::batch([self.want_office_images(), self.want_chat_images()]);
        }
        Task::none()
    }

    pub(super) fn on_settings_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Look(change) => {
                let continuous = change.is_continuous();
                if matches!(change, Edit::Font(_) | Edit::Family(_)) {
                    self.font_picker = None;
                }
                self.settings.avatar.apply(change);
                // The map's people and labels are drawn every frame from the live look.
                crate::look::set(&self.settings.avatar);
                self.look_unsettled = true;
                if continuous {
                    self.look_edits += 1;
                    let n = self.look_edits;
                    return Task::perform(crate::os::sleep(LOOK_SETTLES), move |_| {
                        Message::LookSettled(Some(n))
                    });
                }
                return self.settle_look();
            }
            Message::FontPicker(open) => {
                self.font_picker = open.then(String::new);
                if open {
                    return iced::widget::operation::focus(crate::ui::settings::FONT_SEARCH);
                }
            }
            Message::FontQuery(query) => {
                if let Some(q) = &mut self.font_picker {
                    *q = query;
                }
            }
            Message::EditQuickReaction(slot) => {
                crate::chat_state::QuickReactionEdit::toggle(&mut self.quick_reaction_edit, slot);
                self.rebinding_people = false;
                if self.quick_reaction_edit.is_some() {
                    return iced::widget::operation::focus(
                        crate::ui::settings::QUICK_REACTION_SEARCH,
                    );
                }
            }
            Message::QuickReactionQuery(q) => {
                if let Some(e) = &mut self.quick_reaction_edit {
                    e.query = q;
                }
            }
            Message::QuickReactionGroup(g) => {
                if let Some(e) = &mut self.quick_reaction_edit {
                    e.group = g;
                    e.query.clear();
                }
            }
            Message::SetQuickReaction(slot, emoji) => {
                self.settings.set_quick_reaction(slot, emoji);
                self.settings.save(&self.backend.data_dir);
                self.quick_reaction_edit = None;
            }
            Message::ResetQuickReactions => {
                self.settings.quick_reactions =
                    crate::settings::QUICK_REACTIONS.map(String::from).to_vec();
                self.settings.save(&self.backend.data_dir);
                self.quick_reaction_edit = None;
            }
            Message::LookSettled(n) => {
                if n.is_none_or(|n| n == self.look_edits) {
                    return self.settle_look();
                }
            }
            Message::SelectTheme(id) => {
                self.settings.theme = id;
                self.settings.save(&self.backend.data_dir);
                self.apply_theme();
            }
            Message::NewTheme => {
                let n = self.settings.custom_themes.len() + 1;
                self.theme_editor = Some(ThemeDraft::from_tokens(
                    None,
                    format!("My theme {n}"),
                    &crate::theme::t(),
                ));
                self.apply_theme();
            }
            Message::EditTheme(id) => {
                if let Some(c) = self.settings.custom_themes.iter().find(|c| c.id == id) {
                    self.theme_editor = Some(ThemeDraft {
                        id: Some(c.id.clone()),
                        name: c.name.clone(),
                        dark: c.dark,
                        colors: [
                            c.background.clone(),
                            c.surface.clone(),
                            c.text.clone(),
                            c.accent.clone(),
                        ],
                    });
                    self.apply_theme();
                }
            }
            Message::DeleteTheme(id) => {
                self.settings.custom_themes.retain(|c| c.id != id);
                if self.settings.theme == id {
                    self.settings.theme = crate::themes::SYSTEM.into();
                }
                self.settings.save(&self.backend.data_dir);
                self.apply_theme();
            }
            Message::DraftName(name) => {
                if let Some(d) = &mut self.theme_editor {
                    d.name = name;
                }
            }
            Message::DraftDark(dark) => {
                if let Some(d) = &mut self.theme_editor {
                    // Switching light/dark starts from that side's defaults, keeping the accent.
                    let accent = d.colors[3].clone();
                    let base = if dark {
                        crate::theme::DARK
                    } else {
                        crate::theme::LIGHT
                    };
                    *d = ThemeDraft::from_tokens(d.id.clone(), d.name.clone(), &base);
                    d.colors[3] = accent;
                }
                self.apply_theme();
            }
            Message::DraftColor(slot, value) => {
                if let Some(d) = &mut self.theme_editor
                    && slot < 4
                {
                    d.colors[slot] = value;
                }
                self.apply_theme();
            }
            Message::SaveTheme => {
                if let Some(d) = self.theme_editor.take()
                    && let Some(base) = d.base()
                {
                    let id =
                        d.id.unwrap_or_else(|| crate::themes::new_id(&self.settings.custom_themes));
                    let name = if d.name.trim().is_empty() {
                        "My theme".to_string()
                    } else {
                        d.name.trim().to_string()
                    };
                    let theme = crate::themes::CustomTheme::from_base(id.clone(), name, base);
                    match self.settings.custom_themes.iter_mut().find(|c| c.id == id) {
                        Some(existing) => *existing = theme,
                        None => self.settings.custom_themes.push(theme),
                    }
                    self.settings.theme = id;
                    self.settings.save(&self.backend.data_dir);
                }
                self.apply_theme();
            }
            Message::CancelTheme => {
                self.theme_editor = None;
                self.apply_theme();
            }
            Message::SystemTheme(mode) => {
                self.system_dark = !matches!(mode, iced::theme::Mode::Light);
                self.apply_theme();
            }
            Message::NotificationsDenied(true) => self.notice(
                "System notifications are off",
                "Allow Kumo in System Settings \u{2192} Notifications.",
            ),
            Message::NoticeSeconds(seconds) => {
                self.settings.notice_seconds = seconds;
                self.settings.save(&self.backend.data_dir);
                // What is on screen gets the new time in full, rather than leaving at once.
                let now = Instant::now();
                for t in self.toasts.iter_mut().filter(|t| t.lasting) {
                    t.at = now;
                }
                self.cards.restart(now);
            }
            Message::ChatTextSize(size) => {
                self.settings.chat_text_size = size;
                self.settings.save(&self.backend.data_dir);
                crate::theme::set_chat_sizes(size, self.settings.emoji_picker_size);
            }
            Message::EmojiPickerSize(size) => {
                self.settings.emoji_picker_size = size;
                self.settings.save(&self.backend.data_dir);
                crate::theme::set_chat_sizes(self.settings.chat_text_size, size);
            }
            Message::ToggleSetting(key) => {
                let s = &mut self.settings;
                let flag = match key {
                    SettingKey::Messages => &mut s.notify_messages,
                    SettingKey::Mentions => &mut s.notify_mentions,
                    SettingKey::Reactions => &mut s.notify_reactions,
                    SettingKey::Nudges => &mut s.notify_nudges,
                    SettingKey::FloorEntries => &mut s.notify_floor_entries,
                    SettingKey::SystemNotifications => &mut s.system_notifications,
                    SettingKey::Names => &mut s.show_names,
                    SettingKey::RoomNames => &mut s.show_rooms,
                    SettingKey::Calls => &mut s.join_calls,
                    SettingKey::CloseToTray => &mut s.close_to_tray,
                    SettingKey::MonochromeTrayIcon => &mut s.monochrome_tray_icon,
                    SettingKey::DoubleClickWalk => &mut s.double_click_to_walk,
                    SettingKey::Shortcuts => &mut s.keyboard_shortcuts,
                    SettingKey::MiniMap => &mut s.show_minimap,
                    SettingKey::PlaceCard => &mut s.show_place,
                    SettingKey::Sounds => &mut s.sounds,
                    SettingKey::SoundDirect => &mut s.sound_direct,
                    SettingKey::SoundMentions => &mut s.sound_mentions,
                    SettingKey::SoundFloorChat => &mut s.sound_floor_chat,
                    SettingKey::SoundNudges => &mut s.sound_nudges,
                    SettingKey::SoundKnocks => &mut s.sound_knocks,
                    SettingKey::SoundEnter => &mut s.sound_enter,
                    SettingKey::SoundDoors => &mut s.sound_doors,
                    SettingKey::SoundRange => &mut s.sound_range,
                    SettingKey::SoundRangeMine => &mut s.sound_range_mine,
                    SettingKey::SoundRecording => &mut s.sound_recording,
                    SettingKey::SoundEffects => &mut s.sound_effects,
                    SettingKey::AmbientSounds => &mut s.ambient_sounds,
                    SettingKey::Broadcasts => &mut s.watch_broadcasts,
                    SettingKey::StopShareWithView => &mut s.stop_share_with_view,
                    SettingKey::OpenNearbyScreens => &mut s.open_nearby_screens,
                    SettingKey::SharpenScreens => &mut s.sharpen_screens,
                    SettingKey::MirrorVideos => &mut s.mirror_videos,
                    SettingKey::PrivacyAway => &mut s.others_privacy.hide_when_away,
                    SettingKey::PrivacyFocusing => &mut s.others_privacy.hide_when_focusing,
                    SettingKey::PrivacyDoors => &mut s.others_privacy.hide_behind_closed_doors,
                    SettingKey::PrivacyOutside => &mut s.others_privacy.hide_outside_closed_room,
                    SettingKey::PrivacyBroadcastsAway => {
                        &mut s.others_privacy.hide_broadcasts_when_away
                    }
                    SettingKey::PrivacyBroadcastsFocusing => {
                        &mut s.others_privacy.hide_broadcasts_when_focusing
                    }
                };
                *flag = !*flag;
                s.save(&self.backend.data_dir);
                if key == SettingKey::SystemNotifications && self.settings.system_notifications {
                    crate::notify::ask_permission();
                    return Task::perform(crate::notify::denied(), Message::NotificationsDenied);
                }
                if key == SettingKey::Broadcasts {
                    self.sync_broadcasts();
                }
                if key == SettingKey::Calls {
                    if self.settings.join_calls {
                        self.join_call_when_ready();
                    } else {
                        self.backend.calls.leave();
                        self.call = Default::default();
                        if let Screen::Main(m) = &mut self.screen {
                            m.device_menu = None;
                        }
                    }
                    self.sync_broadcasts();
                    self.sync_call();
                    if !self.settings.join_calls {
                        return self.update_present(crate::present::Msg::CloseView);
                    }
                }
                if matches!(key, SettingKey::Sounds | SettingKey::AmbientSounds) {
                    return self.sync_ambience();
                }
                if matches!(
                    key,
                    SettingKey::PrivacyAway
                        | SettingKey::PrivacyFocusing
                        | SettingKey::PrivacyDoors
                        | SettingKey::PrivacyOutside
                        | SettingKey::PrivacyBroadcastsAway
                        | SettingKey::PrivacyBroadcastsFocusing
                ) {
                    return self.check_privacy();
                }
            }
            _ => {}
        }
        Task::none()
    }
}
