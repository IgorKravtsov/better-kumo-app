use iced::widget::{Space, container, image, stack, text};
use iced::{Background, Border, Color, Element, Length, alignment};

use crate::images::{Images, Shape};
use crate::theme;
use crate::ui::map::initials;

/// A round photo, or initials on a colour when there is none (yet).
pub fn avatar<'a, M: 'a>(images: &'a Images, url: &str, name: &str, size: f32) -> Element<'a, M> {
    match images.get(url, Shape::Round { size: 96 }) {
        Some(img) => image(img.handle.clone()).width(size).height(size).into(),
        None => {
            let bg = theme::initials_bg(name);
            container(text(initials(name)).size(size * 0.4).color(Color::WHITE))
                .width(size)
                .height(size)
                .align_x(alignment::Horizontal::Center)
                .align_y(alignment::Vertical::Center)
                .style(move |_| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        radius: (size / 2.0).into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
                .into()
        }
    }
}

/// An avatar with an availability dot in its corner.
pub fn avatar_with_status<'a, M: 'a>(
    images: &'a Images,
    url: &str,
    name: &str,
    availability: &str,
    size: f32,
) -> Element<'a, M> {
    let dot = (size * 0.32).max(8.0);
    let color = theme::availability(availability);
    stack![
        avatar(images, url, name, size),
        container(
            container(Space::new().width(dot).height(dot)).style(move |_| container::Style {
                background: Some(Background::Color(color)),
                border: Border {
                    radius: (dot / 2.0).into(),
                    width: 2.0,
                    color: theme::PANEL,
                },
                ..container::Style::default()
            })
        )
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
    ]
    .into()
}

/// A small pill with a number (unread counts).
pub fn badge<'a, M: 'a>(count: u64, strong: bool) -> Element<'a, M> {
    let label = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    let bg = if strong {
        theme::MENTION
    } else {
        theme::ACCENT
    };
    container(text(label).size(11).color(theme::INK))
        .padding([1, 6])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 9.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

pub fn muted<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(12).color(theme::MUTED)
}

pub fn heading<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(15).font(bold())
}

pub fn bold() -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Bold,
        ..theme::FONT
    }
}

/// Local time of a millisecond timestamp, `HH:MM`.
pub fn clock(ms: i64) -> String {
    local(ms)
        .map(|z| z.strftime("%H:%M").to_string())
        .unwrap_or_default()
}

/// "Today", "Yesterday" or a date, for day separators.
pub fn day(ms: i64) -> String {
    let Some(z) = local(ms) else {
        return String::new();
    };
    let today = jiff::Zoned::now().date();
    let d = z.date();
    if d == today {
        "Today".into()
    } else if today.yesterday().ok() == Some(d) {
        "Yesterday".into()
    } else if d.year() == today.year() {
        z.strftime("%A, %B %-d").to_string()
    } else {
        z.strftime("%B %-d, %Y").to_string()
    }
}

pub fn same_day(a: i64, b: i64) -> bool {
    matches!((local(a), local(b)), (Some(x), Some(y)) if x.date() == y.date())
}

fn local(ms: i64) -> Option<jiff::Zoned> {
    Some(
        jiff::Timestamp::from_millisecond(ms)
            .ok()?
            .to_zoned(jiff::tz::TimeZone::system()),
    )
}
