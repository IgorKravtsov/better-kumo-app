pub mod account;
pub mod broadcast;
pub mod build;
pub mod call_bar;
pub mod cards;
pub mod chat;
pub mod map;
pub mod minimap;
pub mod office;
pub mod present;
pub mod reactions;
pub mod settings;
pub mod sidebar;
pub mod sign_in;
pub mod widgets;

use web_time::Instant;

use iced::widget::{Space, button, column, container, float, mouse_area, opaque, row, stack, text};
use iced::{Alignment, Element, Length, Padding, Vector, alignment};

use crate::anim;
use crate::app::{Anchor, App, Main, Message, Screen};
use crate::chat_state::{HANDLE, Pane, ThreadMode, clamp_width};
use crate::theme::{self, t};
use widgets::{hline, muted, subtle, title, vline};

/// What a panel leaves the map, at least.
const MAP_ROOM: f32 = 160.0;

/// A panel's width within `room`, down to the smallest it can be drawn.
fn fit_width(width: f32, room: f32) -> f32 {
    width.min(room).max(crate::chat_state::MIN_WIDTH.min(width))
}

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
    if app.toasts.is_empty() && app.cards.is_empty() {
        return content.into();
    }
    stack![content, toasts(app)].into()
}

/// A panel that slides in by growing from zero to `width`, clipped while it moves.
fn drawer<'a>(content: Element<'a, Message>, width: f32, t: f32) -> Option<Element<'a, Message>> {
    (t > 0.001).then(|| {
        container(content)
            .width(width * t)
            .height(Length::Fill)
            .clip(true)
            .into()
    })
}

/// The office is always on screen, as in the official app; chat slides in beside it.
fn shell<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let now = Instant::now();
    let chat_t = anim::progress(&m.chat_panel, now);
    let conversation_t = anim::progress(&m.conversation, now) * chat_t;
    let thread_t = anim::progress(&m.thread_panel, now) * conversation_t;

    let mut screen = row![].height(Length::Fill);
    if let Some(d) = drawer(
        row![
            container(sidebar::view(app, m))
                .height(Length::Fill)
                .style(theme::sidebar),
            vline()
        ]
        .into(),
        theme::SIDEBAR_WIDTH + 1.0,
        chat_t,
    ) {
        screen = screen.push(d);
    }
    // Never so wide that the map (and the other panel's handle) leaves the window.
    let room = app
        .window_width
        .map_or(f32::INFINITY, |w| w - theme::SIDEBAR_WIDTH - 1.0 - MAP_ROOM);
    let chat_width = fit_width(clamp_width(app.settings.chat_width), room);
    if m.open.is_some()
        && let Some(d) = drawer(
            row![
                container(chat::view(app, m, chat_width))
                    .height(Length::Fill)
                    .style(theme::panel),
                resize_handle(Pane::Conversation)
            ]
            .into(),
            chat_width + HANDLE,
            conversation_t,
        )
    {
        screen = screen.push(d);
    }
    let thread_width = fit_width(
        clamp_width(app.settings.thread_width),
        room - if m.open.is_some() {
            chat_width + HANDLE
        } else {
            0.0
        } - HANDLE,
    );
    if let Some(thread) = m.thread.as_ref().filter(|t| t.mode == ThreadMode::Panel)
        && let Some(d) = drawer(
            row![
                container(chat::thread_panel(app, m, thread, thread_width))
                    .height(Length::Fill)
                    .style(theme::panel),
                resize_handle(Pane::Thread)
            ]
            .into(),
            thread_width + HANDLE,
            thread_t,
        )
    {
        screen = screen.push(d);
    }
    screen = screen.push(office::view(app, m));

    // A map popover also closes on a click in the chat column (the map has its own scrim).
    let screen: Element<_> = if m.map_popover_open() {
        mouse_area(screen).on_press(Message::CloseMenus).into()
    } else {
        screen.into()
    };
    let mut layers = vec![screen];
    let status_t = anim::progress(&m.status_menu, now);
    if status_t > 0.001 && m.status_anchor == Anchor::Sidebar {
        layers.push(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::CloseMenus)
                .into(),
        );
        let menu = float(opaque(sidebar::status_menu(m, status_t)))
            .translate(move |_, _| Vector::new(0.0, (1.0 - status_t) * 6.0));
        layers.push(
            container(menu)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(alignment::Vertical::Bottom)
                .padding(Padding {
                    left: 8.0,
                    bottom: 60.0,
                    ..Padding::ZERO
                })
                .into(),
        );
    }
    let settings_t = anim::progress(&m.settings_dialog, now);
    if settings_t > 0.001 {
        let scrim = mouse_area(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .style(theme::scrim(settings_t)),
        )
        .on_press(Message::CloseSettings);
        let dialog = float(opaque(settings::dialog(app, m, settings_t)))
            .translate(move |_, _| Vector::new(0.0, (1.0 - settings_t) * 10.0));
        layers.push(modal(
            stack![scrim, container(dialog).center(Length::Fill).padding(40)].into(),
        ));
    }
    if let Some(crop) = &m.account.crop {
        layers.push(modal(
            stack![
                container(Space::new().width(Length::Fill).height(Length::Fill))
                    .style(theme::scrim(1.0)),
                container(opaque(account::crop_dialog(crop)))
                    .center(Length::Fill)
                    .padding(40)
            ]
            .into(),
        ));
    }
    let floor_dialog = match (&m.password, m.shortcuts_open) {
        (Some(p), _) => Some((office::password_dialog(p), Message::CancelPassword)),
        (None, true) => Some((office::shortcuts_dialog(app), Message::ToggleShortcuts)),
        _ => None,
    };
    if let Some((dialog, close)) = floor_dialog {
        let scrim = mouse_area(
            container(Space::new().width(Length::Fill).height(Length::Fill))
                .style(theme::scrim(1.0)),
        )
        .on_press(close);
        layers.push(modal(
            stack![
                scrim,
                container(opaque(dialog)).center(Length::Fill).padding(40)
            ]
            .into(),
        ));
    }
    if app.better_kumo_conflict {
        layers.push(modal(
            stack![
                container(Space::new().width(Length::Fill).height(Length::Fill))
                    .style(theme::scrim(1.0)),
                container(opaque(better_kumo_dialog()))
                    .center(Length::Fill)
                    .padding(40)
            ]
            .into(),
        ));
    }
    // While a panel's edge is dragged, the whole window follows the pointer.
    if m.resizing.is_some() {
        layers.push(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_move(Message::ResizeMove)
                .on_release(Message::ResizeEnd)
                .interaction(iced::mouse::Interaction::ResizingHorizontally)
                .into(),
        );
    }
    stack(layers).into()
}

/// A panel's right edge: its hairline with a few pixels of the panel to grab, dragged to
/// resize the panel.
fn resize_handle<'a>(pane: Pane) -> Element<'a, Message> {
    mouse_area(
        container(row![Space::new().width(HANDLE - 1.0), vline()])
            .height(Length::Fill)
            .style(theme::panel),
    )
    .on_press(Message::ResizeStart(pane))
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}

/// Shown while the Better Kumo tray app runs next to Kumo.
fn better_kumo_dialog<'a>() -> Element<'a, Message> {
    container(
        column![
            title("Better Kumo is running"),
            muted(
                "Kumo already does everything Better Kumo does: phone notifications and pairing, \
                 AI agents, webhooks. Running both shows you twice in the office, sends \
                 notifications twice, and they cannot share the phone connection."
            ),
            muted("Your phones, ntfy and agent settings carry over: both use the same relay.toml."),
            row![
                Space::new().width(Length::Fill),
                button(text("Keep both").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([7, 14])
                    .style(theme::outline)
                    .on_press(Message::KeepBetterKumo),
                button(
                    text("Quit Better Kumo")
                        .size(theme::TEXT)
                        .font(theme::MEDIUM)
                )
                .padding([7, 14])
                .style(theme::primary)
                .on_press(Message::QuitBetterKumo),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .width(440),
    )
    .padding(20)
    .style(theme::popover(1.0))
    .into()
}

/// A full-window overlay drawn above everything. iced merges consecutive layers with the same
/// bounds and draws a layer's quads before its text and images, so an overlay exactly the
/// window's size can end up under the panels; one pixel less keeps it a layer of its own.
fn modal(content: Element<'_, Message>) -> Element<'_, Message> {
    container(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
    )
    .padding(Padding {
        bottom: 1.0,
        ..Padding::ZERO
    })
    .into()
}

/// A drawer's header: a title, a muted subtitle and actions on the right, 52 px high.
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
    left = left.push(
        column![
            title(heading).wrapping(text::Wrapping::None),
            subtle(subtitle).wrapping(text::Wrapping::None)
        ]
        .spacing(0),
    );
    column![
        container(
            row![
                left.width(Length::Fill),
                row(actions).spacing(2).align_y(Alignment::Center)
            ]
            .align_y(Alignment::Center)
        )
        .height(theme::TOPBAR_HEIGHT)
        .padding([0, 12])
        .align_y(alignment::Vertical::Center),
        hline(),
    ]
    .into()
}

fn toasts(app: &App) -> Element<'_, Message> {
    let now = Instant::now();
    // Message cards first (newest on top), then the other notices.
    let cards = cards::view(app);
    let list = column(cards.into_iter().chain(app.toasts.iter().map(|toast| {
        let p = anim::progress(&toast.anim, now);
        let mut body = column![
            text(&toast.title)
                .size(theme::TEXT)
                .font(theme::MEDIUM)
                .color(theme::alpha(t().foreground, p))
        ]
        .spacing(3);
        if !toast.body.is_empty() {
            body = body.push(
                text(&toast.body)
                    .size(theme::TEXT_SM)
                    .color(theme::alpha(t().muted, p)),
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
        .on_press(Message::DismissToast(toast.id));
        float(card)
            .translate(move |_, _| Vector::new((1.0 - p) * 16.0, 0.0))
            .into()
    })))
    .spacing(8)
    .align_x(alignment::Horizontal::Right);
    container(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Top)
        .padding(Padding {
            top: 64.0,
            // Left of the map's button column (12 margin, 38 buttons, 8 gap) in the office.
            right: if matches!(app.screen, crate::app::Screen::Main(_)) {
                74.0
            } else {
                16.0
            },
            ..Padding::ZERO
        })
        .into()
}
