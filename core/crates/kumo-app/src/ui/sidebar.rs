//! The sidebar, after T3 Code's: the space on top, search, navigation, the conversation list in
//! collapsible groups (T3's threads grouped by project), and you at the bottom.

use iced::widget::{Space, button, column, container, row, scrollable, svg, text, text_input};
use iced::{Alignment, Color, Element, Length, Radians};
use kumo_core::chat::{ChannelCategory, ChannelRow};
use kumo_core::ws::Availability;

use crate::app::{Anchor, App, Main, Message, Section};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::widgets::{avatar, avatar_with_status, badge, dot, hline, muted, subtle};

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let header = container(
        row![
            container(
                text("K")
                    .size(13)
                    .font(theme::SEMIBOLD)
                    .color(theme::t().on_primary)
            )
            .center_x(24)
            .center_y(24)
            .style(|_| container::Style {
                background: Some(theme::t().primary.into()),
                border: iced::Border {
                    radius: 6.0.into(),
                    ..iced::Border::default()
                },
                ..container::Style::default()
            }),
            column![
                text(&m.space.display_name)
                    .size(theme::TEXT)
                    .font(theme::SEMIBOLD),
                subtle(format!("kumospace.com/{}", m.space.name)),
            ]
            .spacing(0),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .height(theme::TOPBAR_HEIGHT)
    .padding([0, 14])
    .align_y(iced::alignment::Vertical::Center);

    let search = container(search_field(
        "Search conversations",
        &m.chat_query,
        Message::ChatQuery,
    ))
    .padding([0, 8]);

    let q = m.chat_query.trim().to_lowercase();
    let mut channels: Vec<&ChannelRow> = m
        .channels
        .iter()
        .filter(|c| q.is_empty() || c.title.to_lowercase().contains(&q))
        .collect();
    channels.sort_by_key(|c| std::cmp::Reverse(c.last_message_at));
    let (rooms, people): (Vec<&ChannelRow>, Vec<&ChannelRow>) = channels
        .into_iter()
        .partition(|c| c.category() == ChannelCategory::Channel);

    let mut list = column![].spacing(1).padding([0, 8]);
    list = list.push(group(m, Section::Channels, "Channels", rooms.len()));
    if !m.collapsed.contains(&Section::Channels) {
        for c in rooms {
            list = list.push(conversation(app, m, c));
        }
    }
    list = list.push(Space::new().height(8));
    list = list.push(group(m, Section::Direct, "Direct messages", people.len()));
    if !m.collapsed.contains(&Section::Direct) {
        for c in people {
            list = list.push(conversation(app, m, c));
        }
    }

    column![
        header,
        search,
        Space::new().height(8),
        Space::new().height(4),
        scrollable(list.padding([0, 8]))
            .height(Length::Fill)
            .style(theme::scrollbar),
        hline(),
        footer(app, m),
    ]
    .width(theme::SIDEBAR_WIDTH)
    .height(Length::Fill)
    .into()
}

fn group<'a>(m: &Main, section: Section, title: &'a str, count: usize) -> Element<'a, Message> {
    let open = !m.collapsed.contains(&section);
    button(
        row![
            svg(Icon::ChevronDown.handle())
                .width(12)
                .height(12)
                .rotation(Radians(if open {
                    0.0
                } else {
                    -std::f32::consts::FRAC_PI_2
                }))
                .style(theme::icon_color(theme::t().subtle)),
            text(title)
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM)
                .color(theme::t().subtle)
                .width(Length::Fill),
            subtle(count.to_string()),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([5, 6])
    .style(theme::ghost)
    .on_press(Message::ToggleSection(section))
    .into()
}

fn conversation<'a>(app: &'a App, m: &'a Main, c: &'a ChannelRow) -> Element<'a, Message> {
    let selected = m.conversation.value() && m.open.as_deref() == Some(c.url.as_str());
    let unread = c.unread > 0;
    let lead: Element<_> = match c.category() {
        ChannelCategory::Channel => container(icon(
            Icon::Hash,
            14.0,
            if unread {
                theme::t().foreground
            } else {
                theme::t().subtle
            },
        ))
        .center_x(20)
        .center_y(20)
        .into(),
        _ => {
            let other = c.members.iter().find(|x| x.user_id != m.self_id);
            avatar(
                &app.images,
                other.map_or("", |o| o.profile_url.as_str()),
                &c.title,
                20.0,
            )
        }
    };
    let name = text(&c.title)
        .size(theme::TEXT)
        .font(if unread { theme::MEDIUM } else { theme::FONT })
        .color(if unread || selected {
            theme::t().foreground
        } else {
            theme::t().muted
        })
        .width(Length::Fill)
        .wrapping(text::Wrapping::None);
    let mut r = row![lead, name].spacing(10).align_y(Alignment::Center);
    if unread {
        r = r.push(badge(c.unread, c.mentions > 0));
    }
    button(r)
        .width(Length::Fill)
        .padding([6, 10])
        .style(theme::row(selected))
        .on_press(Message::OpenChannel(c.url.clone()))
        .into()
}

fn footer<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let me = m.office.me();
    let availability = me.map_or("", |p| p.availability.as_str());
    let name = me.map_or("You", |p| p.name.as_str());
    let status = button(
        row![
            avatar_with_status(
                &app.images,
                me.map_or("", |p| p.avatar_url.as_str()),
                name,
                availability,
                28.0,
                theme::t().card,
            ),
            column![
                text(name)
                    .size(theme::TEXT)
                    .font(theme::MEDIUM)
                    .wrapping(text::Wrapping::None),
                subtle(theme::availability_label(availability)),
            ]
            .spacing(0)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .style(theme::row(
        m.status_open() && m.status_anchor == Anchor::Sidebar,
    ))
    .on_press(Message::ToggleStatus(Anchor::Sidebar));
    container(
        row![
            status,
            crate::ui::widgets::icon_button(
                Icon::Settings,
                Some(Message::OpenSettings),
                "Settings"
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding(8)
    .into()
}

/// The status menu over the sidebar's footer; `t` is its entrance (0 → 1).
pub fn status_menu(m: &Main, t: f32) -> Element<'_, Message> {
    let fade = |c: Color| theme::alpha(c, t);
    let option = |a: Availability| {
        let current = m.office.me().is_some_and(|p| p.availability == a.as_str());
        button(
            row![
                dot(
                    fade(theme::availability(a.as_str())),
                    8.0,
                    Color::TRANSPARENT
                ),
                text(a.label())
                    .size(theme::TEXT)
                    .color(fade(theme::t().foreground))
                    .width(Length::Fill),
                if current {
                    Element::from(icon(Icon::ChevronRight, 14.0, fade(theme::t().subtle)))
                } else {
                    Space::new().width(14).into()
                },
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::row(current))
        .on_press(Message::SetStatus(a))
    };
    container(
        column![
            container(muted("Set a status").color(fade(theme::t().muted))).padding([4, 10]),
            container(
                text_input("What are you working on?", &m.status_message)
                    .on_input(Message::StatusNote)
                    .on_submit(Message::StatusMenuSave)
                    .size(theme::TEXT)
                    .padding([7, 10])
                    .style(theme::input)
            )
            .padding([0, 4]),
            Space::new().height(4),
            option(Availability::Available),
            option(Availability::Away),
            option(Availability::Focusing),
            hline(),
            button(crate::ui::widgets::icon_label(
                Icon::Repeat,
                "Switch space",
                fade(theme::t().muted)
            ))
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(false))
            .on_press(Message::SwitchSpace),
            button(crate::ui::widgets::icon_label(
                Icon::LogOut,
                "Sign out",
                fade(theme::t().muted)
            ))
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(false))
            .on_press(Message::SignOut),
        ]
        .spacing(2)
        .width(theme::SIDEBAR_WIDTH - 16.0),
    )
    .padding(6)
    .style(theme::popover(t))
    .into()
}

/// The status message input a status shortcut opens, with the keyboard in it.
pub fn status_note_card(n: &crate::status_note::StatusNote) -> Element<'_, Message> {
    let a = n.availability;
    container(
        column![
            row![
                dot(theme::availability(a.as_str()), 8.0, Color::TRANSPARENT),
                text(format!("{} · status message", a.label()))
                    .size(theme::TEXT_SM)
                    .font(theme::MEDIUM),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text_input("What are you working on?", &n.draft)
                .id(crate::status_note::INPUT)
                .on_input(Message::StatusNoteInput)
                .on_submit(Message::StatusNoteSave)
                .size(theme::TEXT)
                .padding([7, 10])
                .style(theme::input),
            subtle("Enter to save · Esc to close"),
        ]
        .spacing(6)
        .width(300),
    )
    .padding(10)
    .style(theme::popover(1.0))
    .into()
}

/// A search box: the lucide magnifier inside a T3-style input.
pub fn search_field<'a>(
    placeholder: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
) -> Element<'a, Message> {
    container(
        row![
            icon(Icon::Search, 14.0, theme::t().subtle),
            text_input(placeholder, value)
                .on_input(on_input)
                .size(theme::TEXT)
                .padding([7, 0])
                .style(theme::bare_input),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .style(|_| container::Style {
        background: Some(theme::tint(0.03).into()),
        border: iced::Border {
            color: theme::t().input,
            width: 1.0,
            radius: theme::RADIUS.into(),
        },
        ..container::Style::default()
    })
    .into()
}
