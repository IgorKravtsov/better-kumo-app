//! Message cards at the top right (see `crate::cards`): who wrote, where, a preview, and
//! Reply / Go to; a nudge's card has Message / Go to.

use iced::keyboard::{Key, key::Named};
use iced::widget::text_editor::{self, Binding, KeyPress};
use iced::widget::{Id, button, column, container, float, mouse_area, row, text};
use iced::{Alignment, Element, Length, Vector};

use crate::anim;
use crate::app::{App, Message, Screen};
use crate::cards::{Card, Msg, can_go_to, can_reply};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::widgets::avatar;

pub const WIDTH: f32 = 340.0;
const AVATAR: f32 = 32.0;

/// The reply field of a card, to focus when Reply opens it.
pub fn reply_id(card: u64) -> Id {
    Id::from(format!("card-reply-{card}"))
}

/// The open cards, newest on top.
pub fn view(app: &App) -> Vec<Element<'_, Message>> {
    let Screen::Main(m) = &app.screen else {
        return Vec::new();
    };
    let now = crate::frame_clock::now();
    app.cards
        .list
        .iter()
        .filter(|card| card.open() || card.anim.is_animating(now))
        .map(|card| {
            let p = anim::progress(&card.anim, now);
            let go_to = can_go_to(&m.office, &card.note.person_key(&m.office));
            float(card_view(app, card, go_to, p))
                .translate(move |_, _| Vector::new((1.0 - p) * 16.0, 0.0))
                .into()
        })
        .collect()
}

/// Only with two or more nudges open: one is closed with its own ×.
pub fn close_nudges(app: &App) -> Option<Element<'_, Message>> {
    let nudges = app.cards.nudges();
    (nudges > 1).then(|| {
        button(text(format!("Close {nudges} nudges")).size(theme::TEXT_SM))
            .padding([4, 10])
            .style(theme::outline)
            .on_press(Message::Card(Msg::DismissNudges))
            .into()
    })
}

fn card_view<'a>(app: &'a App, card: &'a Card, go_to: bool, p: f32) -> Element<'a, Message> {
    let id = card.id;
    let note = &card.note;
    let fade = |c| theme::alpha(c, p);
    let mut who = row![
        text(&note.sender_name)
            .size(theme::TEXT)
            .font(theme::SEMIBOLD)
            .color(fade(t().foreground))
            .wrapping(text::Wrapping::None)
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if let Some(place) = &note.place {
        who = who.push(
            text(format!("in {place}"))
                .size(theme::TEXT_SM)
                .color(fade(t().muted))
                .wrapping(text::Wrapping::None),
        );
    }
    let close = button(
        container(icon(Icon::X, 14.0, fade(t().muted)))
            .center_x(22)
            .center_y(22),
    )
    .padding(0)
    .style(theme::ghost)
    .on_press(Message::Card(Msg::Dismiss(id)));
    let head =
        row![container(who).width(Length::Fill).clip(true), close].align_y(Alignment::Center);
    let body = column![
        head,
        text(&note.preview)
            .size(theme::TEXT)
            .color(fade(t().foreground))
    ]
    .spacing(2)
    .width(Length::Fill);
    // The sender and the preview open the conversation (a nudge's: Message).
    let top = mouse_area(
        row![
            avatar(&app.images, &note.avatar_url, &note.sender_name, AVATAR),
            body
        ]
        .spacing(10),
    );
    let opens = !matches!(&note.target, crate::cards::Target::Nudge { uid } if uid.is_empty());
    let top = if opens {
        top.on_press(Message::Card(Msg::Open(id)))
            .interaction(iced::mouse::Interaction::Pointer)
    } else {
        top
    };

    let mut content = column![top].spacing(10);
    match &card.reply {
        Some(draft) => content = content.push(reply_field(id, draft, note, p)),
        None => {
            let mut actions = row![].spacing(6);
            if let crate::cards::Target::Nudge { uid } = &note.target
                && !uid.is_empty()
            {
                actions = actions.push(action(
                    Icon::MessageCircle,
                    "Message".into(),
                    Msg::Message(id),
                ));
            }
            // A reply to a reaction would land in the conversation as a stray message.
            if can_reply(&note.target) && !card.is_reaction() {
                actions = actions.push(action(Icon::Reply, "Reply".into(), Msg::Reply(id)));
            }
            if go_to {
                let first = note.sender_name.split_whitespace().next().unwrap_or("them");
                actions = actions.push(action(
                    Icon::LocateFixed,
                    format!("Go to {first}"),
                    Msg::GoTo(id),
                ));
            }
            content = content.push(container(actions).padding(iced::Padding {
                left: AVATAR + 10.0,
                ..iced::Padding::ZERO
            }));
        }
    }
    let card_box = container(content)
        .padding([12, 14])
        .width(WIDTH)
        .style(theme::popover(p));
    mouse_area(card_box)
        .on_enter(Message::Card(Msg::Hover(id, true)))
        .on_exit(Message::Card(Msg::Hover(id, false)))
        .into()
}

fn action<'a>(glyph: Icon, label: String, msg: Msg) -> Element<'a, Message> {
    button(
        row![
            icon(glyph, 13.0, t().foreground),
            text(label).size(theme::TEXT_SM)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([4, 10])
    .style(theme::outline)
    .on_press(Message::Card(msg))
    .into()
}

fn reply_field<'a>(
    id: u64,
    draft: &'a text_editor::Content,
    note: &'a crate::cards::Note,
    p: f32,
) -> Element<'a, Message> {
    let first = note.sender_name.split_whitespace().next().unwrap_or("");
    let placeholder = match &note.place {
        Some(place) => format!("Reply in {place}"),
        None => format!("Reply to {first}"),
    };
    let editor = iced::widget::text_editor(draft)
        .id(reply_id(id))
        .placeholder(placeholder)
        .on_action(move |a| Message::Card(Msg::Edit(id, a)))
        .key_binding({
            let selected = draft.selection().is_some();
            move |key| reply_keys(id, key, selected)
        })
        .size(theme::TEXT)
        .padding([6, 10])
        .max_height(120.0)
        .style(theme::bare_editor);
    column![
        container(editor).style(theme::composer),
        text("Enter to send · Shift+Enter for a new line · Esc to cancel")
            .size(theme::TEXT_XS)
            .color(theme::alpha(t().subtle, p)),
    ]
    .spacing(4)
    .into()
}

/// Enter sends, Shift+Enter breaks the line, Escape cancels, Cmd/Ctrl+Z undoes.
fn reply_keys(id: u64, key: KeyPress, selected: bool) -> Option<Binding<Message>> {
    if !matches!(key.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    if let Some(undo) = crate::undo::binding(&key, |s| Message::Card(Msg::Step(id, s))) {
        return Some(undo);
    }
    if let Key::Named(named) = key.key.as_ref() {
        match named {
            Named::Enter if key.modifiers.shift() => return Some(Binding::Enter),
            Named::Enter if !key.modifiers.command() && !key.modifiers.alt() => {
                return Some(Binding::Custom(Message::Card(Msg::Send(id))));
            }
            Named::Escape => {
                return Some(Binding::Custom(Message::by_escape(
                    key.modifiers,
                    Message::Card(Msg::Cancel(id)),
                )));
            }
            _ => {}
        }
    }
    crate::ui::widgets::editor_keys(key, selected)
}
