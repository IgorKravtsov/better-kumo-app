//! Sign-in and the space picker: a single centred card, T3 Code's auth layout.

use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{Message, SignIn, Spaces};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::widgets::{hline, label, sel, selectable, subtle};

fn logo<'a>() -> Element<'a, Message> {
    container(
        text("K")
            .size(20)
            .font(theme::SEMIBOLD)
            .color(theme::t().on_primary),
    )
    .center_x(40)
    .center_y(40)
    .style(|_| container::Style {
        background: Some(theme::t().primary.into()),
        border: iced::Border {
            radius: 10.0.into(),
            ..iced::Border::default()
        },
        ..container::Style::default()
    })
    .into()
}

fn frame<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(
        container(content)
            .padding(28)
            .width(400)
            .style(theme::popover(1.0)),
    )
    .center(Length::Fill)
    .into()
}

fn or<'a>() -> Element<'a, Message> {
    row![hline(), sel::subtle("or"), hline()]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

fn field<'a>(
    placeholder: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .size(theme::TEXT)
        .padding([9, 12])
        .style(theme::input)
}

pub fn view(form: &SignIn) -> Element<'_, Message> {
    let busy = form.busy;
    let primary = |label: &'static str, msg: Message, enabled: bool| {
        button(
            text(label)
                .size(theme::TEXT)
                .font(theme::MEDIUM)
                .width(Length::Fill)
                .center(),
        )
        .padding([9, 12])
        .width(Length::Fill)
        .style(theme::primary)
        .on_press_maybe((enabled && !busy).then_some(msg))
    };
    let mut col = column![
        logo(),
        Space::new().height(4),
        sel::heading(format!("Sign in to {}", crate::APP_SHORT), 20.0),
        sel::muted("A fast, native client for your Kumospace office."),
        Space::new().height(8),
    ]
    .spacing(6);

    if form.can_import {
        col = col.push(
            column![
                primary(
                    "Continue with this computer's account",
                    Message::ImportSession,
                    true
                ),
                sel::subtle("Uses the sign-in Better Kumo or kumo-cli saved here."),
            ]
            .spacing(6),
        );
        col = col
            .push(Space::new().height(6))
            .push(or())
            .push(Space::new().height(6));
    }

    col = col.push(
        column![
            field("Email", &form.email, Message::Email),
            field("Password", &form.password, Message::Password)
                .on_submit(Message::SignInWithPassword)
                .secure(true),
            if form.can_import {
                button(
                    text("Sign in")
                        .size(theme::TEXT)
                        .font(theme::MEDIUM)
                        .width(Length::Fill)
                        .center(),
                )
                .padding([9, 12])
                .width(Length::Fill)
                .style(theme::outline)
                .on_press_maybe(
                    (!busy && !form.email.trim().is_empty() && !form.password.is_empty())
                        .then_some(Message::SignInWithPassword),
                )
            } else {
                primary(
                    "Sign in",
                    Message::SignInWithPassword,
                    !form.email.trim().is_empty() && !form.password.is_empty(),
                )
            },
        ]
        .spacing(8),
    );
    col = col
        .push(Space::new().height(6))
        .push(or())
        .push(Space::new().height(6));
    col = col.push(
        column![
            sel::label("Google, Microsoft or SSO").font(theme::MEDIUM),
            sel::subtle(
                "Paste a kumospace://login link from Better Kumo on a device that is signed in, or from `kumo-cli transfer-token`."
            ),
            row![
                field("kumospace://login?token=…", &form.link, Message::Link)
                    .on_submit(Message::SignInWithLink),
                button(text("Continue").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([9, 12])
                    .style(theme::outline)
                    .on_press_maybe(
                        (!busy && !form.link.trim().is_empty()).then_some(Message::SignInWithLink)
                    ),
            ]
            .spacing(8),
            button(
                row![
                    text("Open kumospace.com sign-in").size(theme::TEXT_SM),
                    icon(Icon::ChevronRight, 12.0, theme::t().primary_hover)
                ]
                .spacing(4)
                .align_y(Alignment::Center)
            )
            .padding(0)
            .style(theme::link)
            .on_press(Message::OpenBrowserSignIn),
        ]
        .spacing(8),
    );
    col = col
        .push(Space::new().height(6))
        .push(or())
        .push(Space::new().height(6));
    let can_join = !busy && !form.invite.trim().is_empty();
    col = col.push(
        column![
            sel::label("Join as a guest").font(theme::MEDIUM),
            sel::subtle("Got an invite link? Join the space with it, no account needed."),
            field(
                "kumospace.com/invite/… or kumospace.com/<space>",
                &form.invite,
                Message::InviteLink
            ),
            row![
                field("Your name", &form.guest_name, Message::GuestName)
                    .on_submit_maybe(can_join.then_some(Message::JoinInvite)),
                button(text("Join").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([9, 12])
                    .style(theme::outline)
                    .on_press_maybe(can_join.then_some(Message::JoinInvite)),
            ]
            .spacing(8),
        ]
        .spacing(8),
    );
    if busy {
        col = col.push(sel::muted("Signing in…"));
    }
    if let Some(e) = &form.error {
        col = col.push(selectable(e, theme::TEXT_SM, theme::t().destructive));
    }
    frame(col)
}

pub fn spaces(s: &Spaces) -> Element<'_, Message> {
    let mut col = column![
        logo(),
        Space::new().height(4),
        sel::heading("Choose a space", 20.0),
        sel::muted("Kumo opens it next time by itself."),
        Space::new().height(8),
    ]
    .spacing(6);
    if s.loading {
        col = col.push(sel::muted("Loading your spaces…"));
    }
    if let Some(e) = &s.error {
        col = col.push(selectable(e, theme::TEXT_SM, theme::t().destructive));
    }
    let list = column(s.list.iter().map(|space| {
        button(
            row![
                column![
                    label(&space.display_name).font(theme::MEDIUM),
                    subtle(format!("kumospace.com/{}", space.name)),
                ]
                .spacing(1)
                .width(Length::Fill),
                icon(Icon::ChevronRight, 14.0, theme::t().subtle),
            ]
            .align_y(Alignment::Center),
        )
        .padding([9, 10])
        .width(Length::Fill)
        .style(theme::row(false))
        .on_press(Message::PickSpace(space.clone()))
        .into()
    }))
    .spacing(2);
    col = col.push(
        scrollable(list)
            .height(Length::Shrink)
            .style(theme::scrollbar),
    );
    let can_join = !s.loading && !s.invite.trim().is_empty();
    col = col.push(Space::new().height(8)).push(
        column![
            sel::label("Join with an invite link").font(theme::MEDIUM),
            row![
                field(
                    "kumospace.com/invite/… or kumospace.com/<space>",
                    &s.invite,
                    Message::InviteLink
                )
                .on_submit_maybe(can_join.then_some(Message::JoinInvite)),
                button(text("Join").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([9, 12])
                    .style(theme::outline)
                    .on_press_maybe(can_join.then_some(Message::JoinInvite)),
            ]
            .spacing(8),
        ]
        .spacing(8),
    );
    col = col.push(Space::new().height(8)).push(
        button(text("Sign out").size(theme::TEXT_SM))
            .padding([6, 10])
            .style(theme::ghost)
            .on_press(Message::SignOut),
    );
    frame(col)
}
