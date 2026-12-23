//! The call's pop-out window, as the official app's Picture-in-Picture: everyone in the call
//! as small tiles, and the camera and microphone (with Sound) under them. It stays above other
//! windows while you work elsewhere.

use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Alignment, Color, Element, Length};

use crate::app::{App, Message, Screen};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::office::{call_hint, camera_item, dock_item, mic_item};
use crate::ui::widgets::{sel, tip};

const W: f32 = 128.0;
const H: f32 = 96.0;

pub fn view(app: &App) -> Element<'_, Message> {
    let Screen::Main(m) = &app.screen else {
        return container(sel::muted("Not in a call"))
            .center(Length::Fill)
            .style(theme::app)
            .into();
    };
    let tiles = app.call.tiles.iter().filter(|t| t.in_call).map(|tile| {
        let picture: Element<_> = match m.videos.get(&tile.key) {
            Some(video) => iced::widget::image(video.clone())
                .width(W)
                .height(H)
                .content_fit(iced::ContentFit::Cover)
                .border_radius(8)
                .into(),
            None => container(crate::ui::widgets::avatar(
                &app.images,
                &tile.avatar,
                &tile.name,
                48.0,
            ))
            .center_x(W)
            .center_y(H)
            .into(),
        };
        let mut name = row![
            icon(
                if tile.mic_on { Icon::Mic } else { Icon::MicOff },
                12.0,
                if tile.mic_on {
                    t().foreground
                } else {
                    t().destructive
                },
            ),
            text(&tile.name)
                .size(theme::TEXT_XS)
                .wrapping(text::Wrapping::None)
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        if app.recording.contains(&tile.key) {
            name = name.push(crate::ui::office::recording_tag(false));
        }
        let speaking = tile.speaking;
        let tile_box = container(column![picture, name].spacing(4).width(W))
            .padding(4)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(t().card.into()),
                border: iced::Border {
                    color: if speaking {
                        Color::from_rgb(0.18, 0.75, 0.38)
                    } else {
                        t().border
                    },
                    width: if speaking { 2.0 } else { 1.0 },
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });
        crate::ui::office::person_tip(m, &tile.key, tile_box)
    });
    let grid: Element<_> = if call_hint(app).is_none() {
        scrollable(iced::widget::row(tiles).spacing(6).wrap())
            .spacing(4)
            .height(Length::Fill)
            .into()
    } else {
        container(sel::muted(call_hint(app).unwrap_or_default()))
            .center(Length::Fill)
            .into()
    };
    let mut controls = row![
        camera_item(app, true),
        mic_item(app, true),
        dock_item(
            Icon::PanelRight,
            "Open window",
            t().foreground,
            Some(Message::ShowWindow),
            false,
            None,
            true,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    if let Some(words) = app.call.network.and_then(|q| q.label()) {
        controls = controls.push(tip(
            button(icon(Icon::WifiLow, 18.0, t().destructive))
                .padding(11)
                .style(theme::floating_button(false)),
            words,
            iced::widget::tooltip::Position::Top,
        ));
    }
    container(
        column![
            grid,
            container(controls)
                .padding(4)
                .style(theme::popover(1.0))
                .center_x(Length::Fill)
        ]
        .spacing(8),
    )
    .padding(8)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::app)
    .into()
}
