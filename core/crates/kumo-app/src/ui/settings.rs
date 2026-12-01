use iced::widget::{button, column, container, row, scrollable, text, toggler};
use iced::{Alignment, Element, Length};

use crate::app::{App, Main, Message, SettingKey};
use crate::theme;
use crate::ui::widgets::{bold, heading, muted};

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let s = &app.settings;
    let switch = |label: &'static str, hint: &'static str, on: bool, key: SettingKey| {
        row![
            column![text(label).size(14), muted(hint)]
                .spacing(2)
                .width(Length::Fill),
            toggler(on).on_toggle(move |_| Message::ToggleSetting(key)),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
    };
    let account = app.backend.session();
    let section = |title: &'static str, body: Element<'a, Message>| {
        container(column![heading(title), body].spacing(12))
            .padding(18)
            .width(Length::Fill)
            .style(theme::card)
    };
    let content = column![
        text("Settings").size(24).font(bold()),
        section(
            "Notifications",
            column![
                switch(
                    "Direct messages",
                    "DMs and group DMs",
                    s.notify_messages,
                    SettingKey::Messages
                ),
                switch(
                    "Mentions",
                    "@you, @here and @channel in channels",
                    s.notify_mentions,
                    SettingKey::Mentions
                ),
                switch(
                    "Nudges and knocks",
                    "Someone nudges you or knocks on your door",
                    s.notify_nudges,
                    SettingKey::Nudges
                ),
                switch(
                    "People joining your floor",
                    "\"Amy joined the Floor\"",
                    s.notify_floor_entries,
                    SettingKey::FloorEntries
                ),
            ]
            .spacing(14)
            .into()
        ),
        section(
            "Office",
            column![switch(
                "Show names on the map",
                "Names under every avatar",
                s.show_names,
                SettingKey::Names
            )]
            .into()
        ),
        section(
            "Account",
            column![
                muted(format!(
                    "Signed in as {}",
                    account
                        .as_ref()
                        .map_or("—", |a| a.email.as_deref().unwrap_or(a.uid.as_str()))
                )),
                muted(format!(
                    "Space: {} (kumospace.com/{})",
                    m.space.display_name, m.space.name
                )),
                row![
                    button(text("Switch space").size(13))
                        .padding([6, 12])
                        .style(theme::secondary)
                        .on_press(Message::SwitchSpace),
                    button(text("Sign out").size(13))
                        .padding([6, 12])
                        .style(theme::secondary)
                        .on_press(Message::SignOut),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .into()
        ),
        section(
            "About",
            column![
                muted(format!(
                    "Kumo {} — native Kumospace client (Rust, iced)",
                    env!("CARGO_PKG_VERSION")
                )),
                muted(format!("Data: {}", app.backend.data_dir.display())),
                muted(format!("Images loading: {}", app.images.pending())),
            ]
            .spacing(4)
            .into()
        ),
    ]
    .spacing(16)
    .max_width(720);
    scrollable(container(content).padding(24).center_x(Length::Fill))
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
}
