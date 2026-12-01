//! Settings, in a dialog over the office, after T3 Code's settings page: sections, each a card
//! of rows separated by hairlines, with a label, a hint and a control on the right.

use iced::widget::{Space, button, column, container, row, scrollable, text, toggler};
use iced::{Alignment, Element, Length};

use crate::app::{App, Main, Message, SettingKey};
use crate::icons::Icon;
use crate::theme;
use crate::theme::{ThemeMode, t};
use crate::ui::widgets::{heading, hline, icon_button, icon_label, label, muted, subtle};

fn setting_row<'a>(
    title: &'a str,
    hint: impl text::IntoFragment<'a>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            column![label(title).font(theme::MEDIUM), muted(hint)]
                .spacing(2)
                .width(Length::Fill),
            control.into(),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .into()
}

fn section<'a>(
    title: &'a str,
    hint: &'a str,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut list = column![];
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        list = list.push(r);
        if i + 1 < n {
            list = list.push(hline());
        }
    }
    column![
        if hint.is_empty() {
            column![heading(title, theme::TITLE)]
        } else {
            column![heading(title, theme::TITLE), muted(hint)].spacing(2)
        },
        container(list).width(Length::Fill).style(theme::card),
    ]
    .spacing(10)
    .into()
}

/// Light, dark, or as the system is: a segmented control.
fn appearance<'a>(current: ThemeMode) -> Element<'a, Message> {
    let item = |mode: ThemeMode| {
        let glyph = match mode {
            ThemeMode::System => Icon::Monitor,
            ThemeMode::Light => Icon::Sun,
            ThemeMode::Dark => Icon::Moon,
        };
        let selected = mode == current;
        button(
            row![
                crate::icons::icon(
                    glyph,
                    14.0,
                    if selected { t().foreground } else { t().muted }
                ),
                text(mode.label()).size(theme::TEXT_SM).font(theme::MEDIUM)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .style(theme::segment(selected))
        .on_press(Message::SetTheme(mode))
        .into()
    };
    container(row(ThemeMode::ALL.map(item)).spacing(2))
        .padding(2)
        .style(theme::track)
        .into()
}

/// The settings dialog; `a` is its entrance (0 → 1).
pub fn dialog<'a>(app: &'a App, m: &'a Main, a: f32) -> Element<'a, Message> {
    container(column![
        container(
            row![
                heading("Settings", 18.0).width(Length::Fill),
                icon_button(Icon::X, Some(Message::CloseSettings), "Close"),
            ]
            .align_y(Alignment::Center)
        )
        .padding([12, 16]),
        hline(),
        view(app, m),
    ])
    .width(Length::Fixed(680.0))
    .max_height(760)
    .style(theme::popover(a))
    .into()
}

fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let s = &app.settings;
    let switch = |title: &'a str, hint: &'a str, on: bool, key: SettingKey| {
        setting_row(
            title,
            hint,
            toggler(on)
                .size(18)
                .style(theme::toggle)
                .on_toggle(move |_| Message::ToggleSetting(key)),
        )
    };
    let account = app.backend.session();
    let who = account.as_ref().map_or("—".to_string(), |a| {
        a.email.clone().unwrap_or(a.uid.clone())
    });
    let content = column![
        section(
            "Appearance",
            "Follow the system, or pick light or dark.",
            vec![setting_row(
                "Theme",
                "Light matches the Kumospace app; dark matches T3 Code.",
                appearance(s.theme)
            )]
        ),
        section(
            "Notifications",
            "System notifications while Kumo is in the background, toasts while you use it.",
            vec![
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
                    "\u{201c}Amy joined the Floor\u{201d}",
                    s.notify_floor_entries,
                    SettingKey::FloorEntries
                ),
            ]
        ),
        section(
            "Office",
            "How the floor map looks.",
            vec![switch(
                "Names on the map",
                "Show everyone's name under their avatar",
                s.show_names,
                SettingKey::Names
            )]
        ),
        section(
            "Account",
            "",
            vec![
                setting_row(
                    "Signed in",
                    who,
                    button(icon_label(Icon::LogOut, "Sign out", theme::t().muted))
                        .padding([6, 10])
                        .style(theme::outline)
                        .on_press(Message::SignOut),
                ),
                setting_row(
                    "Space",
                    format!("{} · kumospace.com/{}", m.space.display_name, m.space.name),
                    button(icon_label(Icon::Repeat, "Switch", theme::t().muted))
                        .padding([6, 10])
                        .style(theme::outline)
                        .on_press(Message::SwitchSpace),
                ),
            ]
        ),
        column![
            subtle(format!(
                "Kumo {} · native Kumospace client · Rust and iced",
                env!("CARGO_PKG_VERSION")
            )),
            subtle(format!("Data in {}", app.backend.data_dir.display())),
        ]
        .spacing(2),
        Space::new().height(24),
    ]
    .spacing(24);
    scrollable(container(content).padding([20, 20]))
        .height(Length::Shrink)
        .width(Length::Fill)
        .style(theme::scrollbar)
        .into()
}
