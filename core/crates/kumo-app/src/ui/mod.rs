pub mod chat;
pub mod map;
pub mod office;
pub mod settings;
pub mod sign_in;
pub mod widgets;

use iced::widget::{Space, button, column, container, row, stack, text, tooltip};
use iced::{Alignment, Element, Length, alignment};

use crate::app::{App, Main, Message, Screen, Tab};
use crate::theme;

pub fn view(app: &App) -> Element<'_, Message> {
    let content: Element<_> = match &app.screen {
        Screen::Loading => container(widgets::muted("Starting…"))
            .center(Length::Fill)
            .into(),
        Screen::SignIn(form) => sign_in::view(form),
        Screen::Spaces(spaces) => sign_in::spaces(spaces),
        Screen::Main(main) => shell(app, main),
    };
    let content = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(theme::FOREST_DEEP.into()),
            text_color: Some(theme::TEXT),
            ..container::Style::default()
        });
    if app.toasts.is_empty() {
        return content.into();
    }
    stack![content, toasts(app)].into()
}

fn shell<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let body = match m.tab {
        Tab::Office => office::view(app, m),
        Tab::Chat => chat::view(app, m),
        Tab::Settings => settings::view(app, m),
    };
    let screen = row![rail(app, m), body];
    if !m.status_open {
        return screen.into();
    }
    stack![
        screen,
        container(office::status_menu(m))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(alignment::Vertical::Bottom)
            .padding(iced::Padding {
                left: 70.0,
                bottom: 12.0,
                ..iced::Padding::ZERO
            })
    ]
    .into()
}

fn rail<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let item = |icon: &'a str, label: &'a str, tab: Tab, badge: u64| {
        let inner: Element<_> = if badge > 0 {
            stack![
                container(text(icon).size(22)).center_x(48).center_y(44),
                container(widgets::badge(badge, false))
                    .width(48)
                    .align_x(alignment::Horizontal::Right)
            ]
            .into()
        } else {
            container(text(icon).size(22))
                .center_x(48)
                .center_y(44)
                .into()
        };
        tooltip(
            button(inner)
                .padding(0)
                .style(theme::row(m.tab == tab))
                .on_press(Message::Tab(tab)),
            container(text(label).size(12))
                .padding([4, 8])
                .style(theme::toast),
            tooltip::Position::Right,
        )
    };
    let me = m.office.me();
    let me_avatar = widgets::avatar_with_status(
        &app.images,
        me.map_or("", |p| p.avatar_url.as_str()),
        me.map_or("Me", |p| p.name.as_str()),
        me.map_or("", |p| p.availability.as_str()),
        34.0,
    );
    let mentions: u64 = m.channels.iter().map(|c| c.mentions).sum();
    container(
        column![
            container(
                text("K")
                    .size(22)
                    .font(widgets::bold())
                    .color(theme::ACCENT)
            )
            .center_x(48)
            .padding([10, 0]),
            item("🗺", "Office", Tab::Office, 0),
            item("💬", "Chat", Tab::Chat, m.unread_total().max(mentions)),
            Space::new().height(Length::Fill),
            item("⚙", "Settings", Tab::Settings, 0),
            button(me_avatar)
                .padding(7)
                .style(theme::row(false))
                .on_press(Message::ToggleStatus),
        ]
        .spacing(6)
        .align_x(Alignment::Center)
        .padding([8, 6]),
    )
    .height(Length::Fill)
    .style(theme::rail)
    .into()
}

fn toasts(app: &App) -> Element<'_, Message> {
    let list = column(app.toasts.iter().map(|t| {
        let mut body = column![text(&t.title).size(14).font(widgets::bold())].spacing(2);
        if !t.body.is_empty() {
            body = body.push(text(&t.body).size(13).color(theme::MUTED));
        }
        button(
            container(body)
                .padding([10, 14])
                .width(320)
                .style(theme::toast),
        )
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press(Message::DismissToast(t.id))
        .into()
    }))
    .spacing(8);
    container(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
        .padding(20)
        .into()
}
