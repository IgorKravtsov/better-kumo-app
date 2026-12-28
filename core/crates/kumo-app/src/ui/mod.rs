pub mod account;
pub mod broadcast;
pub mod build;
pub mod call_bar;
pub mod cards;
pub mod chat;
pub mod drinks;
pub mod floor_map;
pub mod grab;
pub mod guide;
pub mod inbox;
pub mod keyed;
pub mod layered;
pub mod map;
pub mod motion;
pub mod office;
pub mod popup;
pub mod present;
pub mod reactions;
#[cfg(not(target_arch = "wasm32"))]
pub mod relay_pane;
pub mod screen_texture;
pub mod session;
pub mod settings;
pub mod sidebar;
pub mod sign_in;
pub mod undoable;
pub mod wheel;
pub mod widgets;

use iced::widget::{Space, button, column, container, float, mouse_area, opaque, row, stack, text};
use iced::{Alignment, Element, Length, Padding, Vector, alignment};

use crate::anim;
use crate::app::{Anchor, App, Main, Message, Screen};
use crate::chat_state::{HANDLE, Pane, ThreadMode};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use widgets::{hline, sel, vline};

/// The main window's outermost container, so an operation can keep to that window.
pub fn main_root() -> iced::widget::Id {
    iced::widget::Id::new("kumo-main")
}

pub fn view(app: &App) -> Element<'_, Message> {
    let content: Element<_> = match &app.screen {
        Screen::Loading => container(sel::muted("Starting…"))
            .center(Length::Fill)
            .into(),
        Screen::SignIn(form) => sign_in::view(form),
        Screen::Spaces(spaces) => sign_in::spaces(spaces),
        Screen::Main(main) => {
            main.chat_card.viewed();
            shell(app, main)
        }
    };
    let content = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::app);
    // Always a stack: a root that changes type as the last card or toast goes makes iced
    // rebuild every widget's state (focus, scroll).
    let over: Element<_> = if app.toasts.is_empty() && app.cards.is_empty() {
        Space::new().into()
    } else {
        toasts(app)
    };
    stack![content, over].into()
}

/// A panel that slides in by growing from zero to `width`, clipped while it moves. Once `opening`,
/// it is in the tree from the first frame, so a focus sent with the opening reaches its fields.
fn drawer<'a>(
    content: Element<'a, Message>,
    width: f32,
    t: f32,
    opening: bool,
) -> Option<Element<'a, Message>> {
    (t > 0.001 || opening).then(|| {
        // Never 0 wide: a row leaves out a child of width 0 (`Size::is_void`), fields and all.
        container(content)
            .width((width * t).max(0.01))
            .height(Length::Fill)
            .clip(true)
            .into()
    })
}

/// The office is always on screen, as in the official app; chat slides in beside it.
fn shell<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let now = crate::frame_clock::now();
    // A presentation over the whole window: the chat's panels open over it.
    if let Some(screen) = crate::ui::present::fill(app, m) {
        let screen: Element<_> = if m.present.place.chat {
            let panels = row(chat_panels(app, m, 1.0)).height(Length::Fill);
            stack![
                screen,
                row![opaque(panels), crate::ui::present::chat_toggle(true)]
            ]
            .into()
        } else {
            screen
        };
        // The dialogs too (Settings by Cmd+,): only the status bar stays off the presentation.
        return shell_layers(app, m, screen, false, now);
    }
    let chat_t = anim::progress(&m.chat_panel, now);
    // The office keeps its child slot as Chat's drawers come and go: moved, its widgets would
    // lose their state, a focused field its cursor.
    let screen = row![
        row(chat_panels(app, m, chat_t)).height(Length::Fill),
        office::view(app, m)
    ]
    .height(Length::Fill);
    shell_layers(app, m, screen.into(), true, now)
}

/// The sidebar and the open conversation and thread beside it, `chat_t` of the way open.
fn chat_panels<'a>(app: &'a App, m: &'a Main, chat_t: f32) -> Vec<Element<'a, Message>> {
    let now = crate::frame_clock::now();
    let conversation_t = anim::progress(&m.conversation, now) * chat_t;
    let thread_t = anim::progress(&m.chat.thread_panel, now) * conversation_t;
    let mut screen: Vec<Element<'a, Message>> = Vec::new();
    let sidebar_width = crate::chat_state::clamp_sidebar(app.settings.sidebar_width);
    if let Some(d) = drawer(
        row![
            container(sidebar::view(app, m, sidebar_width))
                .height(Length::Fill)
                .style(theme::sidebar),
            resize_handle(Pane::Sidebar)
        ]
        .into(),
        sidebar_width + HANDLE,
        chat_t,
        m.chat_panel.value(),
    ) {
        screen.push(d);
    }
    // Never so wide that the map (and the other panel's handle) leaves the window.
    let (chat_width, thread_width) = crate::chat_state::drawn_widths(
        sidebar_width,
        app.settings.chat_width,
        app.settings.thread_width,
        m.chat.open.is_some() || m.session_open,
        m.chat
            .thread
            .as_ref()
            .is_some_and(|t| t.mode == ThreadMode::Panel),
        app.window_width,
    );
    let pane = if m.session_open {
        Some(session::view(m, Length::Fixed(chat_width)))
    } else {
        m.chat
            .open
            .is_some()
            .then(|| chat::view(app, m, &m.chat, Length::Fixed(chat_width)))
    };
    if let Some(pane) = pane
        && chat_width > 0.0
        && let Some(d) = drawer(
            row![
                container(pane).height(Length::Fill).style(theme::panel),
                resize_handle(Pane::Conversation)
            ]
            .into(),
            chat_width + HANDLE,
            conversation_t,
            m.chat_shown() && m.conversation.value(),
        )
    {
        screen.push(d);
    }
    if let Some(thread) = m
        .chat
        .thread
        .as_ref()
        .filter(|t| t.mode == ThreadMode::Panel)
        && thread_width > 0.0
        && let Some(d) = drawer(
            row![
                container(chat::thread_panel(app, m, &m.chat, thread, thread_width))
                    .height(Length::Fill)
                    .style(theme::panel),
                resize_handle(Pane::Thread)
            ]
            .into(),
            thread_width + HANDLE,
            thread_t,
            m.chat_shown() && m.conversation.value() && m.chat.thread_panel.value(),
        )
    {
        screen.push(d);
    }
    screen
}

/// The window's office layout with what goes over it: menus, dialogs and the rest.
fn shell_layers<'a>(
    app: &'a App,
    m: &'a Main,
    screen: Element<'a, Message>,
    banner: bool,
    now: web_time::Instant,
) -> Element<'a, Message> {
    // A map popover also closes on a click in the chat column (the map has its own scrim),
    // though not on selectable text there, which takes the press.
    // Always wrapped, as `view`'s stack, so a menu coming or going keeps focus and scrolling.
    let screen = mouse_area(screen);
    let screen: Element<_> = if m.map_popover_open() {
        screen.on_press(Message::CloseMenus).into()
    } else {
        screen.into()
    };
    // Away or focusing: the status bar across the top pushes everything down.
    let screen: Element<_> = if banner {
        column![
            motion::reveal(m.banner_open, office::status_banner(m)),
            screen
        ]
        .into()
    } else {
        screen
    };
    let mut layers = vec![screen];
    let status_t = anim::progress(&m.status_menu, now);
    if status_t > 0.001 && m.status_anchor == Anchor::Sidebar {
        layers.push(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::CloseMenus)
                .into(),
        );
        let menu = float(opaque(sidebar::status_menu(app, m, status_t)))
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
    // The dialog and its backdrop fade and scale in and out as one piece.
    let settings_t = anim::gentle(&m.settings_dialog, now);
    // Drawn from the opening update on, so operations sent with it find its scrollable.
    if m.settings_dialog.value() || settings_t > 0.001 {
        let frame = settings_area(app.window_size)
            .map(|area| crate::settings_page::Frame::resolve(app.settings.settings_frame, area));
        let size = frame.map(|f| (f.width, f.height));
        let dialog = theme::with_fade(settings_t, || settings::dialog(app, m, size));
        let dialog = float(motion::fade(settings_t, opaque(dialog)))
            .scale(0.97 + 0.03 * settings_t)
            .translate(move |_, _| Vector::new(0.0, (1.0 - settings_t) * 6.0));
        let placed = match frame {
            Some(f) => container(dialog)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    left: f.x,
                    top: f.y,
                    ..Padding::ZERO
                }),
            None => container(dialog).center(Length::Fill).padding(40),
        };
        layers.push(modal(
            stack![scrim(settings_t, Some(Message::CloseSettings)), placed].into(),
        ));
        // Keeps the drag's cursor wherever the pointer goes.
        if let Some(drag) = m.settings_grab {
            layers.push(
                mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                    .interaction(settings::grip_cursor(drag.grip))
                    .into(),
            );
        }
    }
    if let Some(crop) = &m.account.crop {
        layers.push(modal(
            stack![
                scrim(1.0, None),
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
        layers.push(modal(
            stack![
                scrim(1.0, Some(close)),
                container(opaque(dialog)).center(Length::Fill).padding(40)
            ]
            .into(),
        ));
    }
    layers.extend(delete_layer(&m.chat));
    if m.photo_window.is_none()
        && let Some(url) = &m.photo_open
    {
        layers.push(modal(chat::photo_viewer(app, m, &m.chat, url)));
    }
    if app.better_kumo_conflict {
        layers.push(modal(
            stack![
                scrim(1.0, None),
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
    // Last, so the layers under it keep their place (and state) as a drag starts and ends.
    // Holds the drag's cursor over all of Kumo, and keeps what is under it from reacting, when
    // the pointer outruns the presentation window's grip.
    if let Some(cursor) = m.present.place.drag_cursor() {
        layers.push(opaque(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).interaction(cursor),
        ));
    }
    stack(layers).into()
}

/// A panel's right edge: its hairline with a few pixels of the panel to grab, dragged to
/// resize the panel.
fn resize_handle<'a>(pane: Pane) -> Element<'a, Message> {
    mouse_area(
        container(row![Space::new().width(HANDLE - 1.0), vline()])
            .height(Length::Fill)
            .style(if pane == Pane::Sidebar {
                theme::sidebar
            } else {
                theme::panel
            }),
    )
    .on_press(Message::ResizeStart(pane))
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}

/// "Delete this message?" over a conversation, while it asks.
pub(crate) fn delete_layer<'a>(pane: &crate::chat_state::ChatPane) -> Option<Element<'a, Message>> {
    let id = pane.delete_confirm?;
    let file = pane
        .messages
        .iter()
        .chain(pane.thread.iter().flat_map(|t| t.messages.iter()))
        .any(|x| x.id == id && !x.file_url.is_empty());
    Some(modal(
        stack![
            scrim(1.0, Some(Message::CancelDelete)),
            container(opaque(delete_dialog(id, file)))
                .center(Length::Fill)
                .padding(40)
        ]
        .into(),
    ))
}

/// Shown while the Better Kumo tray app runs next to Kumo.
/// "Delete this message?", before a message (or a file) is deleted for everyone.
fn delete_dialog<'a>(id: i64, file: bool) -> Element<'a, Message> {
    let what = if file { "file" } else { "message" };
    container(
        column![
            sel::heading(format!("Delete this {what}?"), theme::TITLE),
            sel::muted("It is deleted for everyone in the conversation. This cannot be undone."),
            row![
                Space::new().width(Length::Fill),
                button(text("Cancel").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([7, 14])
                    .style(theme::outline)
                    .on_press(Message::CancelDelete),
                button(text("Delete").size(theme::TEXT).font(theme::MEDIUM))
                    .padding([7, 14])
                    .style(theme::danger)
                    .on_press(Message::Delete(id)),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .width(380),
    )
    .padding(20)
    .style(theme::popover(1.0))
    .into()
}

fn better_kumo_dialog<'a>() -> Element<'a, Message> {
    container(
        column![
            sel::heading("Better Kumo is running", theme::TITLE),
            sel::muted(
                "Kumo already does everything Better Kumo does: phone notifications and pairing, \
                 AI agents, webhooks. Running both shows you twice in the office, sends \
                 notifications twice, and they cannot share the phone connection."
            ),
            sel::muted(
                "Your phones, ntfy and agent settings carry over: both use the same relay.toml."
            ),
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

/// A modal's backdrop. It keeps the pointer from everything under it (no hover effects,
/// toolbars or clicks there): a layer with an interaction lifts the cursor off the layers
/// below it.
fn scrim<'a>(a: f32, close: Option<Message>) -> Element<'a, Message> {
    let area = mouse_area(
        container(Space::new().width(Length::Fill).height(Length::Fill)).style(theme::scrim(a)),
    )
    .interaction(iced::mouse::Interaction::Idle);
    match close {
        Some(close) => area.on_press(close).into(),
        None => area.into(),
    }
}

/// Where the settings dialog can be: the window less the row `modal` leaves at the bottom.
pub fn settings_area(window: Option<iced::Size>) -> Option<(f32, f32)> {
    window.map(|w| (w.width, (w.height - 1.0).max(0.01)))
}

/// A full-window overlay drawn above everything. iced merges consecutive layers with the same
/// bounds and draws a layer's quads before its text and images, so an overlay exactly the
/// window's size can end up under the panels; one pixel less keeps it a layer of its own.
pub(crate) fn modal(content: Element<'_, Message>) -> Element<'_, Message> {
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
            sel::heading(heading, theme::TITLE).wrapping(text::Wrapping::None),
            sel::subtle(subtitle).wrapping(text::Wrapping::None)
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
    let now = crate::frame_clock::now();
    // Message cards first (newest on top), then the other notices.
    let cards = cards::view(app);
    let shown = app
        .toasts
        .iter()
        .filter(|t| t.anim.value() || t.anim.is_animating(now));
    let list = column(cards.into_iter().chain(shown.map(|toast| {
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
        let close = button(
            container(icon(Icon::X, 14.0, theme::alpha(t().muted, p)))
                .center_x(22)
                .center_y(22),
        )
        .padding(0)
        .style(theme::ghost)
        .on_press(Message::CloseToast(toast.id));
        let content = row![body.width(Length::Fill), close]
            .spacing(6)
            .align_y(alignment::Vertical::Top);
        let card = button(
            container(content)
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
    // Nudges stay until closed and may pile up past the window's height: the stack scrolls. Its
    // padding sits inside the clip, for the cards' shadows; the scrollbar floats over the right
    // one rather than pushing the column left when it appears.
    let list = iced::widget::scrollable(container(list).padding(Padding {
        top: 8.0,
        right: 10.0,
        bottom: 24.0,
        left: 32.0,
    }))
    .direction(iced::widget::scrollable::Direction::Vertical(
        iced::widget::scrollable::Scrollbar::new()
            .width(4)
            .scroller_width(4),
    ))
    .style(theme::scrollbar);
    let list = column(cards::close_nudges(app).map(|b| container(b).padding([0, 10]).into()))
        .push(list)
        .align_x(alignment::Horizontal::Right);
    container(list)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Top)
        .padding(Padding {
            top: 56.0,
            // Left of the map's button column (12 margin, 38 buttons, 8 gap) in the office.
            right: if matches!(app.screen, crate::app::Screen::Main(_)) {
                64.0
            } else {
                6.0
            },
            ..Padding::ZERO
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::{Element, drawer};

    #[test]
    fn an_opening_drawer_is_in_the_tree_from_its_first_frame() {
        let empty = || iced::widget::Space::new().into();
        let opening = drawer(empty(), 300.0, 0.0, true).expect("in the tree");
        // A row keeps it (it leaves out a child of width 0).
        let row: Element<_> = iced::widget::row([opening]).into();
        assert_eq!(iced::advanced::widget::Tree::new(&row).children.len(), 1);
        assert!(drawer(empty(), 300.0, 0.0, false).is_none());
        assert!(drawer(empty(), 300.0, 0.5, false).is_some());
    }
}
