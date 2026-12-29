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
    // Small ones from the list size; larger, or until it loads, the map's.
    let tiers = if size <= 48.0 {
        [
            crate::ui::map::LIST_AVATAR_TEXTURE,
            crate::ui::map::AVATAR_TEXTURE,
        ]
    } else {
        [
            crate::ui::map::AVATAR_TEXTURE,
            crate::ui::map::LIST_AVATAR_TEXTURE,
        ]
    };
    match tiers.into_iter().find_map(|t| images.avatar(url, t)) {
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
            let bg = theme::faded(theme::initials_bg(name));
            container(
                text(initials(name))
                    .size((size * 0.38).round())
                    .font(theme::SEMIBOLD)
                    .color(theme::faded(Color::WHITE)),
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

const TYPING_DOT: f32 = 4.0;
const TYPING_DOT_GAP: f32 = 2.5;
const TYPING_DOT_DIM: f32 = 0.3;

/// Three dots, the `lit` one bright: someone is typing (see `crate::typing`).
pub fn typing_dots<'a, M: 'a>(lit: usize, color: Color) -> Element<'a, M> {
    let faint = Color {
        a: color.a * TYPING_DOT_DIM,
        ..color
    };
    let size = TYPING_DOT;
    row((0..3).map(|i| {
        dot(
            if i == lit { color } else { faint },
            size,
            Color::TRANSPARENT,
        )
    }))
    .spacing(TYPING_DOT_GAP)
    .align_y(Alignment::Center)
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
    hint: impl text::IntoFragment<'a>,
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

/// How many of the newest recordings a list shows; the same number as `RECENT_RECORDINGS` in
/// kumo-relay's settings.html.
pub const RECENT_RECORDINGS: usize = 5;

/// Splits a newest-first list into the rows always shown and the older ones that fold away. An
/// older row `keep` holds stays shown: one still recording or being renamed must not vanish.
pub fn fold_recordings<T>(items: &[T], keep: impl Fn(&T) -> bool) -> (Vec<&T>, Vec<&T>) {
    let (mut shown, mut older) = (Vec::new(), Vec::new());
    for (i, item) in items.iter().enumerate() {
        if i < RECENT_RECORDINGS || keep(item) {
            shown.push(item);
        } else {
            older.push(item);
        }
    }
    (shown, older)
}

fn older_label(older: usize, open: bool) -> String {
    match (open, older) {
        (true, _) => "Hide older recordings".to_string(),
        (false, 1) => "Show 1 older recording".to_string(),
        (false, n) => format!("Show {n} older recordings"),
    }
}

/// The toggle after a list's newest recordings; `older` is how many it hides.
pub fn older_recordings<'a, M: Clone + 'a>(
    older: usize,
    open: bool,
    on_press: M,
) -> Element<'a, M> {
    let label = older_label(older, open);
    let color = theme::t().muted;
    button(
        row![
            icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                14.0,
                color
            ),
            text(label).size(theme::TEXT_SM).color(color),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([5, 8])
    .style(theme::ghost)
    .on_press(on_press)
    .into()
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

/// A message box's keys: Enter sends, Shift+Enter breaks the line, Cmd/Ctrl+Z undoes.
pub fn message_keys<M>(
    key: iced::widget::text_editor::KeyPress,
    selected: bool,
    send: M,
    step: impl FnOnce(crate::undo::Step) -> M,
) -> Option<iced::widget::text_editor::Binding<M>> {
    use iced::keyboard::{Key, key::Named};
    use iced::widget::text_editor::{Binding, Status};
    if !matches!(key.status, Status::Focused { .. }) {
        return None;
    }
    if key.key == Key::Named(Named::Enter) {
        if key.modifiers.shift() {
            return Some(Binding::Enter);
        }
        if !key.modifiers.command() && !key.modifiers.alt() {
            return Some(Binding::Custom(send));
        }
    }
    if let Some(undo) = crate::undo::binding(&key, step) {
        return Some(undo);
    }
    editor_keys(key, selected)
}

/// iced lacks modified deletions, and stretching a selection would delete extra text.
pub fn editor_keys<M>(
    key: iced::widget::text_editor::KeyPress,
    selected: bool,
) -> Option<iced::widget::text_editor::Binding<M>> {
    use iced::keyboard::{Key, key::Named};
    use iced::widget::text_editor::{Binding, Motion, Status};
    if !matches!(key.status, Status::Focused { .. }) {
        return iced::widget::text_editor::Binding::from_key_press(key);
    }
    let m = key.modifiers;
    let line = cfg!(target_os = "macos") && m.logo();
    let word = if cfg!(target_os = "macos") {
        m.alt()
    } else {
        m.control()
    };
    if selected {
        return Binding::from_key_press(key);
    }
    let deletion = match key.key.as_ref() {
        Key::Named(Named::Backspace) if line => Some((Motion::Home, Binding::Backspace)),
        Key::Named(Named::Backspace) if word => Some((Motion::WordLeft, Binding::Backspace)),
        Key::Named(Named::Delete) if line => Some((Motion::End, Binding::Delete)),
        Key::Named(Named::Delete) if word => Some((Motion::WordRight, Binding::Delete)),
        _ => None,
    };
    match deletion {
        Some((motion, delete)) => Some(Binding::Sequence(vec![Binding::Select(motion), delete])),
        None => Binding::from_key_press(key),
    }
}

/// Text the mouse can select and ⌘C copies. It takes the press, so never inside a button.
pub fn selectable<'a>(
    s: impl text::IntoFragment<'a>,
    size: f32,
    color: Color,
) -> iced_selection::Text<'a> {
    tinted(s, size, Some(color))
}

/// [`selectable`] in `color`, or in the text colour around it (a container's) when `None`.
pub fn tinted<'a>(
    s: impl text::IntoFragment<'a>,
    size: f32,
    color: Option<Color>,
) -> iced_selection::Text<'a> {
    // Read now, as the caller reads `color`, so both fade with the dialog.
    let selection = theme::alpha(theme::t().primary, 0.35);
    iced_selection::text(s)
        .size(size)
        .style(move |_| iced_selection::text::Style { color, selection })
}

/// Selectable `label`, `muted`, `subtle` and `heading`: never inside a button, a drag handle
/// or a layer the map is clicked through.
pub mod sel {
    use iced::widget::text::IntoFragment;
    use iced_selection::Text;

    use crate::theme;

    pub fn label<'a>(s: impl IntoFragment<'a>) -> Text<'a> {
        super::tinted(s, theme::TEXT, None)
    }

    pub fn muted<'a>(s: impl IntoFragment<'a>) -> Text<'a> {
        super::selectable(s, theme::TEXT_SM, theme::t().muted)
    }

    pub fn subtle<'a>(s: impl IntoFragment<'a>) -> Text<'a> {
        super::selectable(s, theme::TEXT_XS, theme::t().subtle)
    }

    pub fn heading<'a>(s: impl IntoFragment<'a>, size: f32) -> Text<'a> {
        super::tinted(s, size, None).font(theme::SEMIBOLD)
    }
}

#[cfg(test)]
mod editor_tests {
    use iced::keyboard::{Key, Modifiers, key::Named, key::Physical};
    use iced::widget::text_editor::{Action, Binding, Content, Edit, KeyPress, Status};

    fn press(key: Named, modifiers: Modifiers, selected: bool) -> Option<Binding<()>> {
        super::editor_keys(
            KeyPress {
                key: Key::Named(key),
                modified_key: Key::Named(key),
                physical_key: Physical::Unidentified(iced::keyboard::key::NativeCode::Unidentified),
                modifiers,
                text: None,
                status: Status::Focused { is_hovered: false },
            },
            selected,
        )
    }

    fn apply(content: &mut Content, binding: Binding<()>) {
        match binding {
            Binding::Sequence(steps) => steps.into_iter().for_each(|b| apply(content, b)),
            Binding::Select(motion) => content.perform(Action::Select(motion)),
            Binding::Backspace => content.perform(Action::Edit(Edit::Backspace)),
            Binding::Delete => content.perform(Action::Edit(Edit::Delete)),
            Binding::Move(motion) => content.perform(Action::Move(motion)),
            other => panic!("unexpected {other:?}"),
        }
    }

    fn after(keys: Named, modifiers: Modifiers) -> String {
        let mut content = Content::with_text("first line\nhello big world");
        content.perform(Action::Move(iced::widget::text_editor::Motion::DocumentEnd));
        apply(&mut content, press(keys, modifiers, false).expect("bound"));
        content.text()
    }

    #[test]
    fn option_backspace_deletes_a_word_and_command_backspace_the_line() {
        let word = if cfg!(target_os = "macos") {
            Modifiers::ALT
        } else {
            Modifiers::CTRL
        };
        assert_eq!(after(Named::Backspace, word), "first line\nhello big ");
        if cfg!(target_os = "macos") {
            assert_eq!(after(Named::Backspace, Modifiers::LOGO), "first line\n");
        }
        assert_eq!(
            after(Named::Backspace, Modifiers::empty()),
            "first line\nhello big worl"
        );
    }

    #[test]
    fn a_selection_is_deleted_as_it_is() {
        use iced::widget::text_editor::Motion;
        let word = if cfg!(target_os = "macos") {
            Modifiers::ALT
        } else {
            Modifiers::CTRL
        };
        for key in [Named::Backspace, Named::Delete] {
            for (from, to) in [
                (Motion::WordLeft, Motion::WordRight),
                (Motion::WordRight, Motion::WordLeft),
            ] {
                let mut content = Content::with_text("hello big world");
                content.perform(Action::Move(Motion::DocumentStart));
                content.perform(Action::Move(Motion::WordRight));
                content.perform(Action::Move(Motion::Right));
                if from == Motion::WordRight {
                    content.perform(Action::Move(Motion::WordRight));
                }
                content.perform(Action::Select(to));
                assert_eq!(content.selection().as_deref().map(str::trim), Some("big"));
                apply(&mut content, press(key, word, true).expect("bound"));
                assert_eq!(content.text(), "hello  world");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_all_but_the_newest_recordings_and_the_kept_ones() {
        let items: Vec<usize> = (0..8).collect();
        let (shown, older) = fold_recordings(&items, |&i| i == 6);
        assert_eq!(shown, [&0, &1, &2, &3, &4, &6]);
        assert_eq!(older, [&5, &7]);
        let few: Vec<usize> = (0..RECENT_RECORDINGS).collect();
        assert!(fold_recordings(&few, |_| false).1.is_empty());
    }

    #[test]
    fn labels_the_toggle() {
        assert_eq!(older_label(1, false), "Show 1 older recording");
        assert_eq!(older_label(3, false), "Show 3 older recordings");
        assert_eq!(older_label(3, true), "Hide older recordings");
    }
}
