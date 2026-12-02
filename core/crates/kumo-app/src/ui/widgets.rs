//! Small building blocks in T3 Code's metrics: 13 px text, 8 px radius, hairlines, ghost icon
//! buttons, count pills.

use iced::widget::{Space, button, container, image, row, stack, text, tooltip};
use iced::{Alignment, Border, Color, Element, Length, alignment};

use crate::icons::{Icon, icon};
use crate::images::Images;
use crate::theme;
use crate::ui::map::initials;

/// A round photo, or initials on a colour when there is none (yet).
pub fn avatar<'a, M: 'a>(images: &'a Images, url: &str, name: &str, size: f32) -> Element<'a, M> {
    match images.avatar(url, crate::ui::map::AVATAR_TEXTURE) {
        Some((img, corner)) => {
            let look = crate::look::get();
            let picture = image(img.handle.clone())
                .width(size)
                .height(size)
                .opacity(theme::fade());
            // Masked with a smaller corner while the look's corner changes: clipped to it.
            if corner < look.corner_pct() {
                picture.border_radius(size * look.corner).into()
            } else {
                picture.into()
            }
        }
        None => {
            let bg = theme::alpha(theme::initials_bg(name), theme::fade());
            container(
                text(initials(name))
                    .size((size * 0.38).round())
                    .font(theme::SEMIBOLD)
                    .color(theme::alpha(Color::WHITE, theme::fade())),
            )
            .width(size)
            .height(size)
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center)
            .style(move |_| container::Style {
                background: Some(bg.into()),
                border: Border {
                    radius: (size * crate::look::get().corner).into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
            .into()
        }
    }
}

/// A coloured dot.
pub fn dot<'a, M: 'a>(color: Color, size: f32, ring: Color) -> Element<'a, M> {
    container(Space::new().width(size).height(size))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: (size / 2.0 + 2.0).into(),
                width: if ring.a > 0.0 { 2.0 } else { 0.0 },
                color: ring,
            },
            ..container::Style::default()
        })
        .into()
}

/// An avatar with an availability dot in its corner, ringed in `surface`.
pub fn avatar_with_status<'a, M: 'a>(
    images: &'a Images,
    url: &str,
    name: &str,
    availability: &str,
    size: f32,
    surface: Color,
) -> Element<'a, M> {
    let d = (size * 0.34).clamp(7.0, 11.0);
    stack![
        avatar(images, url, name, size),
        container(dot(theme::availability(availability), d, surface))
            .width(Length::Fixed(size + 2.0))
            .height(Length::Fixed(size + 2.0))
            .align_x(alignment::Horizontal::Right)
            .align_y(alignment::Vertical::Bottom)
    ]
    .into()
}

/// A count pill: neutral, or blue when it counts mentions.
pub fn badge<'a, M: 'a>(count: u64, strong: bool) -> Element<'a, M> {
    let label = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    let (bg, fg) = if strong {
        (theme::t().primary, theme::t().on_primary)
    } else {
        (theme::tint(0.1), theme::t().foreground)
    };
    container(text(label).size(theme::TEXT_XS).font(theme::MEDIUM))
        .padding([1, 6])
        .style(theme::pill(bg, fg))
        .into()
}

pub fn label<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(theme::TEXT)
}

pub fn muted<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(theme::TEXT_SM).color(theme::t().muted)
}

pub fn subtle<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(theme::TEXT_XS).color(theme::t().subtle)
}

pub fn title<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(theme::TITLE).font(theme::SEMIBOLD)
}

pub fn heading<'a>(s: impl text::IntoFragment<'a>, size: f32) -> text::Text<'a> {
    text(s).size(size).font(theme::SEMIBOLD)
}

/// A 1 px horizontal rule in the border colour.
pub fn hline<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new().width(Length::Fill).height(1))
        .style(theme::hairline)
        .into()
}

/// A 1 px vertical rule in the border colour.
pub fn vline<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new().width(1).height(Length::Fill))
        .style(theme::hairline)
        .into()
}

/// A tooltip in a popover bubble.
pub fn tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    hint: &'a str,
    position: tooltip::Position,
) -> Element<'a, M> {
    tooltip(
        content,
        container(text(hint).size(theme::TEXT_SM))
            .padding([5, 9])
            .style(theme::popover(1.0)),
        position,
    )
    .gap(6)
    .into()
}

/// T3 Code's `icon-sm` ghost button: 28 px square, muted icon, accent on hover.
pub fn icon_button<'a, M: Clone + 'a>(
    glyph: Icon,
    on_press: Option<M>,
    hint: &'a str,
) -> Element<'a, M> {
    let color = if on_press.is_some() {
        theme::t().muted
    } else {
        theme::t().subtle
    };
    tip(
        button(
            container(icon(glyph, 16.0, color))
                .center_x(28)
                .center_y(28),
        )
        .padding(0)
        .style(theme::ghost)
        .on_press_maybe(on_press),
        hint,
        tooltip::Position::Bottom,
    )
}

/// A button with a leading icon and a label.
pub fn icon_label<'a, M: 'a>(glyph: Icon, label: &'a str, color: Color) -> Element<'a, M> {
    row![icon(glyph, 15.0, color), text(label).size(theme::TEXT)]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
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
