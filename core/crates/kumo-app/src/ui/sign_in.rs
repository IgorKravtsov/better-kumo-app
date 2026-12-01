use iced::widget::{Space, button, column, container, row, rule, scrollable, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{Message, SignIn, Spaces};
use crate::theme;
use crate::ui::widgets::{bold, muted};

fn frame<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(container(content).padding(32).width(440).style(theme::card))
        .center(Length::Fill)
        .into()
}

pub fn view(form: &SignIn) -> Element<'_, Message> {
    let busy = form.busy;
    let action = |label: &'static str, msg: Message, enabled: bool| {
        button(text(label).width(Length::Fill).center())
            .padding(10)
            .width(Length::Fill)
            .style(theme::primary)
            .on_press_maybe((enabled && !busy).then_some(msg))
    };
    let mut col = column![
        text("Kumo").size(30).font(bold()).color(theme::ACCENT),
        muted("A fast, native Kumospace client."),
        Space::new().height(8),
    ]
    .spacing(10);

    if form.can_import {
        col = col.push(
            column![
                action(
                    "Continue with the account on this computer",
                    Message::ImportSession,
                    true
                ),
                muted("Uses the sign-in saved by Better Kumo / kumo-cli."),
            ]
            .spacing(6),
        );
        col = col.push(rule::horizontal(1));
    }

    col = col.push(
        column![
            text("Email and password").size(14).font(bold()),
            text_input("Email", &form.email)
                .on_input(Message::Email)
                .padding(10)
                .style(theme::input),
            text_input("Password", &form.password)
                .on_input(Message::Password)
                .on_submit(Message::SignInWithPassword)
                .secure(true)
                .padding(10)
                .style(theme::input),
            action(
                "Sign in",
                Message::SignInWithPassword,
                !form.email.trim().is_empty() && !form.password.is_empty()
            ),
        ]
        .spacing(8),
    );
    col = col.push(rule::horizontal(1));
    col = col.push(
        column![
            text("Google, Microsoft or SSO").size(14).font(bold()),
            muted(
                "Paste a kumospace://login sign-in link: from Better Kumo on a device that is already signed in, or `kumo-cli transfer-token`."
            ),
            button(text("Open kumospace.com sign-in").width(Length::Fill).center())
                .padding(10)
                .width(Length::Fill)
                .style(theme::secondary)
                .on_press(Message::OpenBrowserSignIn),
            text_input("kumospace://login?token=…", &form.link)
                .on_input(Message::Link)
                .on_submit(Message::SignInWithLink)
                .padding(10)
                .style(theme::input),
            action(
                "Sign in with link",
                Message::SignInWithLink,
                !form.link.trim().is_empty()
            ),
        ]
        .spacing(8),
    );
    if busy {
        col = col.push(muted("Signing in…"));
    }
    if let Some(e) = &form.error {
        col = col.push(text(e).size(13).color(theme::DANGER));
    }
    frame(col)
}

pub fn spaces(s: &Spaces) -> Element<'_, Message> {
    let mut col = column![text("Choose a space").size(22).font(bold())].spacing(12);
    if s.loading {
        col = col.push(muted("Loading your spaces…"));
    }
    if let Some(e) = &s.error {
        col = col.push(text(e).size(13).color(theme::DANGER));
    }
    let list = column(s.list.iter().map(|space| {
        button(
            row![
                column![
                    text(&space.display_name).size(15).font(bold()),
                    muted(format!("kumospace.com/{}", space.name)),
                ]
                .spacing(2)
                .width(Length::Fill),
                text("→").color(theme::MUTED),
            ]
            .align_y(Alignment::Center),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::row(false))
        .on_press(Message::PickSpace(space.clone()))
        .into()
    }))
    .spacing(4);
    col = col.push(scrollable(list).height(Length::Shrink));
    col = col.push(
        button(text("Sign out").size(13))
            .style(theme::secondary)
            .on_press(Message::SignOut),
    );
    frame(col)
}
