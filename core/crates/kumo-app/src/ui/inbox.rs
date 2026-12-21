//! The notification center's list, opened from the bell over the map.

use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};

use crate::app::{App, Main, Message};
use crate::icons::{Icon, icon};
use crate::inbox::{Action, Entry, Msg};
use crate::theme::{self, t};
use crate::ui::widgets::{avatar, dot, icon_button, muted, subtle};

pub const WIDTH: f32 = 360.0;

pub fn panel<'a>(app: &'a App, m: &'a Main, height: f32) -> Element<'a, Message> {
    let inbox = &m.inbox;
    let small = |label: &'static str, msg: Msg| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([3, 8])
            .style(theme::outline)
            .on_press(Message::Inbox(msg))
    };
    let mut head = row![
        text("Notifications")
            .size(theme::TEXT)
            .font(theme::SEMIBOLD)
            .width(Length::Fill)
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if inbox.unread() > 0 {
        head = head.push(small("Mark all as read", Msg::MarkAllRead));
    }
    if !inbox.entries().is_empty() {
        head = head.push(small("Clear all", Msg::Clear));
    }
    let now = kumo_core::platform::now_ms() as i64;
    let tz = jiff::tz::TimeZone::system();
    let body: Element<_> = if inbox.entries().is_empty() {
        container(muted(
            "Nothing yet. Messages, nudges, knocks and recordings that come for you are kept \
             here for 30 days.",
        ))
        .padding([16, 4])
        .into()
    } else {
        scrollable(
            column(inbox.entries().iter().map(|e| item(app, e, now, &tz)))
                .spacing(2)
                .padding(iced::Padding {
                    right: 10.0,
                    ..iced::Padding::ZERO
                }),
        )
        .style(theme::scrollbar)
        .into()
    };
    container(column![head, body].spacing(8))
        .padding(10)
        .width(WIDTH)
        .max_height(height)
        .style(theme::popover(1.0))
        .into()
}

fn item<'a>(app: &'a App, e: &'a Entry, now: i64, tz: &jiff::tz::TimeZone) -> Element<'a, Message> {
    const SIDE: f32 = 32.0;
    let face: Element<_> = if !e.avatar_url.is_empty() || !e.sender_id.is_empty() {
        let name = if e.sender_name.is_empty() {
            &e.title
        } else {
            &e.sender_name
        };
        avatar(&app.images, &e.avatar_url, name, SIDE)
    } else {
        let glyph = match e.action {
            Action::Recording { .. } => Icon::Disc,
            Action::Meeting { .. } => Icon::Calendar,
            Action::Person { .. } => Icon::Hand,
            Action::People => Icon::Users,
            Action::Updates => Icon::Download,
            Action::Chat { .. } | Action::Floor { .. } | Action::Direct { .. } => {
                Icon::MessageCircle
            }
            Action::None => Icon::Bell,
        };
        container(icon(glyph, 16.0, t().foreground))
            .center_x(SIDE)
            .center_y(SIDE)
            .style(|_: &iced::Theme| container::Style {
                background: Some(theme::tint(0.08).into()),
                border: iced::Border {
                    radius: (SIDE / 2.0).into(),
                    ..iced::Border::default()
                },
                ..container::Style::default()
            })
            .into()
    };
    let mut words = column![
        text(&e.title)
            .size(theme::TEXT_SM)
            .font(if e.read {
                theme::MEDIUM
            } else {
                theme::SEMIBOLD
            })
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(2)
    .width(Length::Fill);
    if !e.body.is_empty() {
        words = words.push(muted(&e.body).wrapping(text::Wrapping::WordOrGlyph));
    }
    words = words.push(subtle(when(e.at, now, tz)));
    if let Action::Recording { .. } = e.action {
        words = words.push(
            button(
                row![
                    icon(Icon::Download, 13.0, t().foreground),
                    text("Download").size(theme::TEXT_SM).font(theme::MEDIUM)
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([3, 8])
            .style(theme::outline)
            .on_press(Message::Inbox(Msg::Download(e.id))),
        );
    }
    let mark: Element<_> = if e.read {
        Space::new().width(8).into()
    } else {
        dot(t().primary, 8.0, iced::Color::TRANSPARENT)
    };
    button(
        row![
            face,
            words,
            column![
                icon_button(Icon::X, Some(Message::Inbox(Msg::Remove(e.id))), "Remove"),
                mark
            ]
            .spacing(4)
            .align_x(Alignment::Center),
        ]
        .spacing(10)
        .align_y(Alignment::Start),
    )
    .width(Length::Fill)
    .padding([6, 6])
    .style(theme::row(false))
    .on_press(Message::Inbox(Msg::Open(e.id)))
    .into()
}

/// "now", "5 min ago", "3 h ago", then the day and time.
fn when(at: i64, now: i64, tz: &jiff::tz::TimeZone) -> String {
    let mins = (now - at).max(0) / 60_000;
    match mins {
        0 => "now".into(),
        1..=59 => format!("{mins} min ago"),
        60..=719 => format!("{} h ago", mins / 60),
        _ => jiff::Timestamp::from_millisecond(at)
            .map(|ts| {
                ts.to_zoned(tz.clone())
                    .strftime("%b %-d, %-I:%M %p")
                    .to_string()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn says_how_long_ago() {
        let now = 1_000_000_000_000;
        let tz = jiff::tz::TimeZone::UTC;
        assert_eq!(super::when(now - 20_000, now, &tz), "now");
        assert_eq!(super::when(now - 5 * 60_000, now, &tz), "5 min ago");
        assert_eq!(super::when(now - 3 * 3_600_000, now, &tz), "3 h ago");
        assert!(!super::when(now - 30 * 3_600_000, now, &tz).contains("ago"));
    }
}
