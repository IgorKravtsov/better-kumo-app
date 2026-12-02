//! The Broadcast window over the map (state in `crate::broadcast`): drag it by its header;
//! the presenter's picture; the volume, 0 to 100.

use iced::widget::{Space, column, container, image, mouse_area, opaque, row, slider, text};
use iced::{Alignment, ContentFit, Element, Length, Padding, mouse};

use crate::app::{App, Main, Message};
use crate::broadcast::{Status, title};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::widgets::{muted, subtle};

/// The window's size.
pub const WIDTH: f32 = 340.0;
const PICTURE: f32 = 191.0;
const HEIGHT: f32 = PICTURE + 92.0;

/// The window placed over a map of `map` size, or nothing without a Broadcast to watch.
pub fn window<'a>(_: &'a App, m: &'a Main, map: iced::Size) -> Option<Element<'a, Message>> {
    let shown = m.broadcast.shown()?;
    let name = m
        .office
        .people
        .get(&shown.presenter)
        .map_or("Someone", |p| p.name.as_str());
    let state = match &shown.status {
        Status::Connecting => Some("Connecting…"),
        Status::Reconnecting => Some("Reconnecting…"),
        Status::Ended(_) => Some("Can't play it"),
        Status::Live => None,
    };
    let mut header = row![
        icon(Icon::Presentation, 15.0, t().primary),
        text(title(shown.kind))
            .size(theme::TEXT)
            .font(theme::MEDIUM),
        subtle(name),
        Space::new().width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(s) = state {
        header = header.push(text(s).size(theme::TEXT_XS).color(t().mention));
    }
    let header = mouse_area(container(header).width(Length::Fill))
        .on_press(Message::BroadcastDrag(DragMsg::Start))
        .interaction(if m.broadcast.dragging() {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::Grab
        });

    let picture: Element<_> = match (&m.broadcast_frame, &shown.video_peer) {
        (Some((handle, peer)), Some(want)) if peer == want => image(handle.clone())
            .content_fit(ContentFit::Contain)
            .width(Length::Fill)
            .height(PICTURE)
            .into(),
        _ => container(muted(match (&shown.status, &shown.video_peer) {
            (Status::Live, Some(_)) => "Waiting for the picture…",
            (Status::Live, None) => "No picture: listening only",
            (Status::Ended(_), _) => "Watch it in the Kumospace app",
            _ => "",
        }))
        .center_x(Length::Fill)
        .center_y(PICTURE)
        .style(theme::map_bg)
        .into(),
    };

    let volume = m.broadcast.volume;
    let sound_off = m.office.map.me().is_some_and(|a| a.deafened);
    let speaker = if volume == 0 || sound_off {
        Icon::VolumeX
    } else {
        Icon::VolumeTwo
    };
    let controls = row![
        icon(speaker, 15.0, t().muted),
        slider(0..=100u8, volume, Message::BroadcastVolume).width(Length::Fill),
        text(if sound_off {
            "Sound off".to_string()
        } else {
            volume.to_string()
        })
        .size(theme::TEXT_XS)
        .color(t().muted)
        .width(56),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let body = opaque(
        container(column![header, picture, controls].spacing(8))
            .padding(10)
            .width(WIDTH)
            .style(theme::popover(1.0)),
    );
    let (x, y) = m.broadcast.place(
        (map.width, map.height),
        (WIDTH, HEIGHT),
        16.0,
        (64.0, ABOVE_DOCK, TOOLBAR),
    );
    Some(
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: y,
                left: x,
                ..Padding::ZERO
            })
            .into(),
    )
}

/// The map's view buttons on the right (12 margin, 38 buttons, 8 gap), which stay usable.
const TOOLBAR: f32 = 58.0;
/// Clear of the dock at the bottom (14 margin, 62 dock, 14 gap).
const ABOVE_DOCK: f32 = 90.0;

/// Dragging the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DragMsg {
    Start,
    /// The cursor, in window coordinates.
    Move(iced::Point),
    End,
}

/// While dragging: every cursor move and the release, wherever the cursor is.
pub fn drag_events(
    event: iced::Event,
    _: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::BroadcastDrag(DragMsg::Move(position)))
        }
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
        | iced::Event::Mouse(mouse::Event::CursorLeft) => {
            Some(Message::BroadcastDrag(DragMsg::End))
        }
        _ => None,
    }
}
