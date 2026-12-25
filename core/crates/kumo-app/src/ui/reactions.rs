//! The map's reactions menu (the dock's "React", `:`): the quick reactions in a row, and
//! below them a searchable picker of any emoji (the chat's catalogue,
//! `kumo_core::chat::emoji`). A pick sends `emote {emoji}`, which carries any emoji as text;
//! the server shows it over your avatar as the entity's `emoji`.

use std::sync::LazyLock;

use iced::widget::{button, column, container, row, scrollable, text, text_input, tooltip};
use iced::{Element, Length};
use kumo_core::chat::emoji::{self, EmojiGroup};

use crate::app::{Main, Message};
use crate::theme;
use crate::ui::widgets::{subtle, tip};

/// About the size `menu` takes, for placing it: its list grows with Settings → Chat's emoji
/// size.
pub fn menu_size() -> iced::Size {
    let grid = crate::chat_state::EmojiGrid::map(theme::emoji_pick());
    iced::Size::new(300.0, 320.0 + grid.height - 180.0)
}

/// The quick row.
pub const QUICK: [&str; 6] = ["👋", "👍", "❤️", "😂", "🎉", "☕"];

static GROUPS: LazyLock<Vec<EmojiGroup>> = LazyLock::new(emoji::groups);

/// What the picker lists: the search's hits, or the chosen group without a query.
pub fn choices(query: &str, group: usize) -> Vec<&'static str> {
    if query.trim().is_empty() {
        GROUPS
            .get(group.min(GROUPS.len().saturating_sub(1)))
            .map(|g| g.emojis.clone())
            .unwrap_or_default()
    } else {
        emoji::search(query, crate::chat_state::SEARCH_LIMIT)
    }
}

fn emoji_button<'a>(e: &str, side: f32, size: f32) -> Element<'a, Message> {
    button(
        container(text(e.to_string()).size(size).font(theme::EMOJI))
            .center_x(side)
            .center_y(side),
    )
    .padding(0)
    .style(theme::floating_button(false))
    .on_press(Message::Emote(e.to_string()))
    .into()
}

pub fn menu(m: &Main) -> Element<'_, Message> {
    let group = m.emote_group.min(GROUPS.len().saturating_sub(1));
    let dims = crate::chat_state::EmojiGrid::map(theme::emoji_pick());
    let quick = row(QUICK
        .iter()
        .map(|e| emoji_button(e, 40.0, dims.glyph.max(20.0))))
    .spacing(2);
    let tabs = row(GROUPS.iter().enumerate().map(|(i, g)| {
        tip(
            button(
                text(g.emojis.first().copied().unwrap_or("·"))
                    .size(15)
                    .font(theme::EMOJI),
            )
            .padding([3, 6])
            .style(theme::row(i == group && m.emote_query.is_empty()))
            .on_press(Message::EmoteGroup(i)),
            g.name,
            tooltip::Position::Top,
        )
    }))
    .spacing(2);
    let list = choices(&m.emote_query, group);
    let grid: Element<_> = if list.is_empty() {
        container(subtle("No emoji found"))
            .center_x(Length::Fill)
            .padding(20)
            .into()
    } else {
        let grid = column(list.chunks(dims.columns).map(|chunk| {
            row(chunk.iter().map(|e| emoji_button(e, dims.cell, dims.glyph)))
                .spacing(2)
                .into()
        }))
        .spacing(2);
        scrollable(container(grid).padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        }))
        .height(Length::Fixed(dims.height))
        .style(theme::scrollbar)
        .into()
    };
    container(
        column![
            quick,
            text_input("Search emoji", &m.emote_query)
                .on_input(Message::EmoteQuery)
                .size(theme::TEXT)
                .padding([6, 10])
                .style(theme::input),
            tabs,
            grid,
        ]
        .spacing(8),
    )
    .padding(8)
    .width(Length::Shrink)
    .style(theme::popover(1.0))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_emoji_can_be_found() {
        assert!(choices("pizza", 0).contains(&"🍕"));
        assert!(choices("rocket", 0).contains(&"🚀"));
        // Without a query, the chosen group; out of range, the last one.
        assert_eq!(choices("", 0), GROUPS[0].emojis);
        assert_eq!(choices(" ", 99), GROUPS.last().unwrap().emojis);
        assert!(choices("zzzzqqq", 0).is_empty());
    }
}
