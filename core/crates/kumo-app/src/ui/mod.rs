pub mod chat;
pub mod map;
pub mod office;
pub mod settings;
pub mod sidebar;
pub mod sign_in;
pub mod widgets;

use iced::widget::{Space, button, column, container, float, mouse_area, opaque, row, stack, text};
use iced::{Alignment, Element, Length, Padding, Vector, alignment};

use crate::anim;
use crate::app::{App, Main, Message, Screen, Tab};
use crate::theme;
use widgets::{hline, muted, subtle, title, vline};

pub fn view(app: &App) -> Element<'_, Message> {
    let content: Element<_> = match &app.screen {
        Screen::Loading => container(muted("Starting…")).center(Length::Fill).into(),
        Screen::SignIn(form) => sign_in::view(form),
        Screen::Spaces(spaces) => sign_in::spaces(spaces),
        Screen::Main(main) => shell(app, main),
    };
    let content = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::app);
    if app.toasts.is_empty() {
        return content.into();
    }
    stack![content, toasts(app)].into()
}

/// T3 Code's frame: a sidebar, a hairline, and the workspace with a 52 px top bar.
fn shell<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let body = match m.tab {
        Tab::Office => office::view(app, m),
        Tab::Chat => chat::view(app, m),
        Tab::Settings => settings::view(app, m),
    };
    let screen = row![sidebar::view(app, m), vline(), body];
    let t = anim::progress(&m.status_menu, std::time::Instant::now());
    if t <= 0.001 {
        return screen.into();
    }
    // Clicking outside the menu closes it.
    let scrim = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::ToggleStatus);
    let menu = float(opaque(sidebar::status_menu(m, t)))
        .translate(move |_, _| Vector::new(0.0, (1.0 - t) * 6.0));
    stack![
        screen,
        scrim,
        container(menu)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(alignment::Vertical::Bottom)
            .padding(Padding {
                left: 8.0,
                bottom: 60.0,
                ..Padding::ZERO
            })
    ]
    .into()
}

/// The workspace header: a title, a muted subtitle and actions on the right.
pub fn topbar<'a>(
    leading: Option<Element<'a, Message>>,
    heading: impl text::IntoFragment<'a>,
    subtitle: impl text::IntoFragment<'a>,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut left = row![].spacing(10).align_y(Alignment::Center);
    if let Some(l) = leading {
        left = left.push(l);
    }
    left = left.push(title(heading)).push(subtle(subtitle));
    column![
        container(
            row![
                left.width(Length::Fill),
                row(actions).spacing(4).align_y(Alignment::Center)
            ]
            .align_y(Alignment::Center)
        )
        .height(theme::TOPBAR_HEIGHT)
        .padding([0, 16])
        .align_y(alignment::Vertical::Center),
        hline(),
    ]
    .into()
}

fn toasts(app: &App) -> Element<'_, Message> {
    let list = column(app.toasts.iter().map(|t| {
        let p = anim::progress(&t.anim, std::time::Instant::now());
        let mut body = column![
            text(&t.title)
                .size(theme::TEXT)
                .font(theme::MEDIUM)
                .color(theme::alpha(theme::FOREGROUND, p))
        ]
        .spacing(3);
        if !t.body.is_empty() {
            body = body.push(
                text(&t.body)
                    .size(theme::TEXT_SM)
                    .color(theme::alpha(theme::MUTED, p)),
            );
        }
        let card = button(
            container(body)
                .padding([10, 14])
                .width(320)
                .style(theme::popover(p)),
        )
        .padding(0)
        .style(theme::plain)
        .on_press(Message::DismissToast(t.id));
        float(card)
            .translate(move |_, _| Vector::new((1.0 - p) * 16.0, 0.0))
            .into()
    }))
    .spacing(8)
    .align_x(alignment::Horizontal::Right);
    container(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
        .padding(16)
        .into()
}
