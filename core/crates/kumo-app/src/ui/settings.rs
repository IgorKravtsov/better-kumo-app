//! Settings, in a dialog over the office, after T3 Code's settings page: sections, each a card
//! of rows separated by hairlines, with a label, a hint and a control on the right.

use iced::widget::{
    Space, button, column, container, row, scrollable, text, text_input, toggler, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length};

use crate::app::{App, Main, Message, SettingKey, ThemeDraft};
use crate::icons::{Icon, icon};
use crate::theme::{self, DARK, LIGHT, Tokens, t};
use crate::themes;
use crate::ui::widgets::{heading, hline, icon_button, icon_label, label, muted, subtle, tip};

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

/// A miniature of a palette: background, a panel strip, two lines of text and the accent.
fn swatch<'a>(tk: Tokens, split: Option<Tokens>) -> Element<'a, Message> {
    let mini = move |tk: Tokens, w: f32| -> Element<'a, Message> {
        let line = move |c: Color, w: f32| {
            container(Space::new().width(w).height(5)).style(move |_| container::Style {
                background: Some(c.into()),
                border: Border {
                    radius: 3.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
        };
        container(
            row![
                container(column![line(tk.subtle, 14.0), line(tk.subtle, 10.0)].spacing(4))
                    .padding([8, 6])
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(tk.card.into()),
                        ..container::Style::default()
                    }),
                column![
                    line(tk.foreground, (w - 40.0).max(20.0)),
                    line(tk.muted, (w - 56.0).max(14.0)),
                    Space::new().height(Length::Fill),
                    container(Space::new().width(22).height(8)).style(move |_| {
                        container::Style {
                            background: Some(tk.primary.into()),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }
                    }),
                ]
                .spacing(4)
                .padding([8, 6]),
            ]
            .height(Length::Fill),
        )
        .width(w)
        .height(64)
        .style(move |_| container::Style {
            background: Some(tk.background.into()),
            ..container::Style::default()
        })
        .into()
    };
    let inner: Element<_> = match split {
        Some(other) => row![mini(tk, 60.0), mini(other, 60.0)].into(),
        None => mini(tk, 120.0),
    };
    container(inner)
        .clip(true)
        .style(|_| container::Style {
            border: Border {
                color: t().border,
                width: 1.0,
                radius: theme::RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn theme_card<'a>(
    name: String,
    preview: Element<'a, Message>,
    selected: bool,
    on_press: Message,
    actions: Option<(String, String)>,
) -> Element<'a, Message> {
    let mut title_row = row![
        text(name)
            .size(theme::TEXT_SM)
            .font(theme::MEDIUM)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None)
    ]
    .align_y(Alignment::Center);
    if let Some((edit, delete)) = actions {
        title_row = title_row
            .push(small_icon(Icon::Pencil, Message::EditTheme(edit), "Edit"))
            .push(small_icon(
                Icon::TrashTwo,
                Message::DeleteTheme(delete),
                "Delete",
            ));
    }
    button(column![preview, title_row].spacing(6))
        .padding(6)
        .width(134)
        .style(move |th, status| {
            let mut st = theme::row(selected)(th, status);
            st.border = Border {
                color: if selected {
                    t().primary
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 2.0 } else { 0.0 },
                radius: (theme::RADIUS + 2.0).into(),
            };
            st
        })
        .on_press(on_press)
        .into()
}

fn small_icon<'a>(glyph: Icon, msg: Message, hint: &'a str) -> Element<'a, Message> {
    tip(
        button(
            container(icon(glyph, 12.0, t().muted))
                .center_x(20)
                .center_y(20),
        )
        .padding(0)
        .style(theme::ghost)
        .on_press(msg),
        hint,
        tooltip::Position::Top,
    )
}

/// Every theme as a card: System, the built-in ones, yours, and "New theme".
fn theme_grid(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let mut cards: Vec<Element<_>> = vec![theme_card(
        "System".into(),
        swatch(LIGHT, Some(DARK)),
        s.theme == themes::SYSTEM,
        Message::SelectTheme(themes::SYSTEM.into()),
        None,
    )];
    for p in themes::PRESETS.iter() {
        cards.push(theme_card(
            p.name.into(),
            swatch(p.tokens(), None),
            s.theme == p.id,
            Message::SelectTheme(p.id.into()),
            None,
        ));
    }
    for c in &s.custom_themes {
        let Some(base) = c.base() else { continue };
        cards.push(theme_card(
            c.name.clone(),
            swatch(Tokens::derive(base), None),
            s.theme == c.id,
            Message::SelectTheme(c.id.clone()),
            Some((c.id.clone(), c.id.clone())),
        ));
    }
    cards.push(
        button(
            container(
                column![
                    icon(Icon::Plus, 18.0, t().muted),
                    text("New theme").size(theme::TEXT_SM).color(t().muted)
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .center_x(122)
            .center_y(88),
        )
        .padding(6)
        .width(134)
        .style(|th, status| {
            let mut st = theme::outline(th, status);
            st.border.radius = (theme::RADIUS + 2.0).into();
            st
        })
        .on_press(Message::NewTheme)
        .into(),
    );
    row(cards).spacing(8).wrap().vertical_spacing(8).into()
}

/// Quick picks per colour, light or dark.
fn suggestions(slot: usize, dark: bool) -> &'static [&'static str] {
    match (slot, dark) {
        (0, true) => &[
            "#000000", "#0a0f1e", "#0e1716", "#17141f", "#1c1c1f", "#2b303b",
        ],
        (0, false) => &[
            "#ffffff", "#fcfcfd", "#f6f5f1", "#fbf8f1", "#f4f6fb", "#f3f0ff",
        ],
        (1, true) => &[
            "#111111", "#10172a", "#152220", "#1e1a29", "#26262b", "#323844",
        ],
        (1, false) => &[
            "#f7f7f8", "#edebe4", "#f2ecdf", "#eaeef7", "#f1f5f9", "#ebe5ff",
        ],
        (2, true) => &[
            "#f5f5f5", "#e4e8f3", "#e7efed", "#e6e1f2", "#eceff4", "#fafaf9",
        ],
        (2, false) => &[
            "#18181b", "#1f2a29", "#2b2925", "#111827", "#1e1b4b", "#3f3f46",
        ],
        _ => &[
            "#346bf1", "#7c9cff", "#2f7a55", "#7fd18f", "#eb6f92", "#c2410c", "#f59e0b", "#8b5cf6",
            "#06b6d4", "#ef4444",
        ],
    }
}

fn color_row<'a>(slot: usize, value: &'a str, dark: bool) -> Element<'a, Message> {
    let current = themes::parse_hex(value);
    let chip = move |c: Color, size: f32, ring: bool| {
        container(Space::new().width(size).height(size)).style(move |_| container::Style {
            background: Some(c.into()),
            border: Border {
                color: if ring { t().primary } else { t().input },
                width: if ring { 2.0 } else { 1.0 },
                radius: 6.0.into(),
            },
            ..container::Style::default()
        })
    };
    let picks = row(suggestions(slot, dark).iter().filter_map(|hex| {
        let c = themes::parse_hex(hex)?;
        Some(
            button(chip(c, 18.0, current == Some(c)))
                .padding(1)
                .style(theme::plain)
                .on_press(Message::DraftColor(slot, (*hex).to_string()))
                .into(),
        )
    }))
    .spacing(4);
    row![
        text(ThemeDraft::SLOTS[slot])
            .size(theme::TEXT)
            .font(theme::MEDIUM)
            .width(92),
        chip(current.unwrap_or(Color::TRANSPARENT), 24.0, false),
        text_input("#rrggbb", value)
            .on_input(move |v| Message::DraftColor(slot, v))
            .size(theme::TEXT)
            .padding([5, 8])
            .width(92)
            .style(move |th, st| {
                let mut s = theme::input(th, st);
                if current.is_none() {
                    s.border.color = t().destructive;
                }
                s
            }),
        picks,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// The theme editor: a name, light or dark, four colours. The app wears the draft live.
fn editor(d: &ThemeDraft) -> Element<'_, Message> {
    let seg = |label: &'static str, dark: bool| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([5, 12])
            .style(theme::segment(d.dark == dark))
            .on_press(Message::DraftDark(dark))
    };
    let valid = d.base().is_some();
    column![
        row![
            text_input("Theme name", &d.name)
                .on_input(Message::DraftName)
                .size(theme::TEXT)
                .padding([7, 10])
                .style(theme::input),
            container(row![seg("Light", false), seg("Dark", true)].spacing(2))
                .padding(2)
                .style(theme::track),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        color_row(0, &d.colors[0], d.dark),
        color_row(1, &d.colors[1], d.dark),
        color_row(2, &d.colors[2], d.dark),
        color_row(3, &d.colors[3], d.dark),
        muted("Borders, secondary text and hover colours follow from these four. Kumo shows the theme while you edit it."),
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::outline)
                .on_press(Message::CancelTheme),
            button(text("Save theme").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::primary)
                .on_press_maybe(valid.then_some(Message::SaveTheme)),
        ]
        .spacing(8),
    ]
    .spacing(12)
    .padding(16)
    .into()
}

fn appearance_section(app: &App) -> Element<'_, Message> {
    let body: Element<_> = match &app.theme_editor {
        Some(d) => container(editor(d))
            .width(Length::Fill)
            .style(theme::card)
            .into(),
        None => theme_grid(app),
    };
    column![
        column![
            heading(
                match &app.theme_editor {
                    Some(d) if d.id.is_some() => "Edit theme",
                    Some(_) => "New theme",
                    None => "Theme",
                },
                theme::TITLE
            ),
            muted(if app.theme_editor.is_some() {
                "Pick four colours, or type them as hex."
            } else {
                "System follows your computer between Kumo Light and Kumo Dark."
            }),
        ]
        .spacing(2),
        body,
    ]
    .spacing(10)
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
        appearance_section(app),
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
            vec![
                switch(
                    "Names on the map",
                    "Show everyone's name under their avatar",
                    s.show_names,
                    SettingKey::Names
                ),
                switch(
                    "Room names on the map",
                    "Off by default, as in the Kumospace app: they can cover the name plates",
                    s.show_rooms,
                    SettingKey::RoomNames
                )
            ]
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
