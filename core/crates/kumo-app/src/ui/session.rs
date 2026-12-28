//! The Floor's chats, Nearby and Public, in the conversation pane: the WS session chat, not
//! Sendbird, so no history, threads or reactions.

use iced::widget::{Id, column, container, row, scrollable, text_editor};
use iced::{Alignment, Element, Length};
use kumo_core::space::SessionChat;

use crate::app::{Main, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::keyed::keyed;
use crate::ui::topbar;
use crate::ui::widgets::{clock, icon_button, message_keys, selectable};

pub const INPUT: Id = Id::new("session-input");

pub fn title(public: bool) -> &'static str {
    if public { "Public Chat" } else { "Nearby Chat" }
}

pub fn glyph(public: bool) -> Icon {
    if public {
        Icon::Megaphone
    } else {
        Icon::MessagesSquare
    }
}

pub fn view(m: &Main, width: Length) -> Element<'_, Message> {
    let public = m.session_public;
    let draft = &m.session_drafts[usize::from(public)];
    let selected = draft.editor().selection().is_some();
    let wanted = if public {
        SessionChat::Public
    } else {
        SessionChat::Nearby
    };
    let lines = m
        .session
        .iter()
        .filter(|l| l.chat == wanted || l.chat == SessionChat::Private)
        .fold(keyed(), |list, l| {
            list.push(
                l.id,
                column![
                    row![
                        selectable(
                            &l.sender,
                            theme::chat_text() - 1.0,
                            if l.mine {
                                theme::t().primary_hover
                            } else {
                                theme::t().foreground
                            },
                        )
                        .font(theme::SEMIBOLD),
                        selectable(clock(l.at), theme::TEXT_XS, theme::t().subtle),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .wrap(),
                    selectable(&l.text, theme::chat_text(), theme::t().foreground),
                ]
                .spacing(2),
            )
        })
        .spacing(12)
        .padding([12, 16]);
    let earshot = m.office.map.in_earshot().len();
    let hint = if public {
        "Everyone in the space sees it. Nothing is kept.".to_string()
    } else if earshot == 0 {
        "Nobody is in earshot. Walk up to someone or into their room.".to_string()
    } else if earshot == 1 {
        "1 person in earshot sees it. Nothing is kept.".to_string()
    } else {
        format!("{earshot} people in earshot see it. Nothing is kept.")
    };
    column![
        topbar(
            Some(icon(glyph(public), 16.0, theme::t().subtle).into()),
            title(public),
            hint,
            vec![icon_button(
                Icon::X,
                Some(Message::CloseConversation),
                "Close"
            )],
        ),
        scrollable(iced_selection::group(lines))
            .height(Length::Fill)
            .anchor_bottom()
            .style(theme::scrollbar),
        container(
            container(
                text_editor(draft.editor())
                    .id(INPUT)
                    .placeholder(if public {
                        "Message everyone"
                    } else {
                        "Message people nearby"
                    })
                    .on_action(Message::SessionDraft)
                    .key_binding(move |key| {
                        message_keys(key, selected, Message::SessionSend, Message::SessionStep)
                    })
                    .size(theme::chat_text())
                    .padding([7, 2])
                    .max_height(180.0)
                    .style(theme::bare_editor),
            )
            .padding([2, 10])
            .style(theme::composer)
        )
        .padding([8, 12]),
    ]
    .width(width)
    .height(Length::Fill)
    .into()
}
