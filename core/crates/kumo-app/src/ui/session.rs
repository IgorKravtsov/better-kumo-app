//! The Floor's chats, Nearby and Public, in the conversation pane: the WS session chat, not
//! Sendbird, so no history, threads or reactions.

use iced::widget::{Id, column, container, row, scrollable, text_input};
use iced::{Alignment, Element, Length};
use kumo_core::space::SessionChat;

use crate::app::{Main, Message};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::keyed::keyed;
use crate::ui::topbar;
use crate::ui::widgets::{clock, icon_button, selectable};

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
            container(crate::ui::undoable::undoable(
                text_input(
                    if public {
                        "Message everyone"
                    } else {
                        "Message people nearby"
                    },
                    &m.session_drafts[usize::from(public)]
                )
                .id(INPUT)
                .on_input(Message::SessionDraft)
                .on_submit(Message::SessionSend)
                .size(theme::chat_text())
                .padding([9, 12])
                .style(theme::bare_input),
                move |s| Message::FieldStep(crate::undo::Field::FloorMessage { public }, s),
            ))
            .style(theme::composer)
        )
        .padding([8, 12]),
    ]
    .width(width)
    .height(Length::Fill)
    .into()
}
