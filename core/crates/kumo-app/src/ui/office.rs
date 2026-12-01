use std::collections::BTreeMap;
use std::fmt;

use iced::widget::{
    Canvas, Space, button, column, container, pick_list, row, scrollable, text, text_input, tooltip,
};
use iced::{Alignment, Element, Length};
use kumo_core::space::{Person, SessionChat};
use kumo_core::ws::Availability;

use crate::app::{App, Main, Message, SideTab};
use crate::theme;
use crate::ui::map::{FloorView, Layer, MapEvent};
use crate::ui::widgets::{avatar_with_status, bold, clock, heading, muted};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloorOption {
    pub id: String,
    pub name: String,
}

impl fmt::Display for FloorOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

const EMOTES: [&str; 6] = ["👋", "👍", "❤️", "😂", "🎉", "☕"];

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    column![
        top_bar(m),
        row![map(app, m), sidebar(app, m)].height(Length::Fill),
        bottom_bar(m)
    ]
    .into()
}

fn top_bar(m: &Main) -> Element<'_, Message> {
    let map = &m.office.map;
    let floors: Vec<FloorOption> = map
        .floors
        .iter()
        .map(|f| FloorOption {
            id: f.id.clone(),
            name: f.name.clone(),
        })
        .collect();
    let current = map.current_floor().map(|f| FloorOption {
        id: f.id.clone(),
        name: f.name.clone(),
    });
    let room = map
        .me()
        .and_then(|me| me.zone_id.as_ref())
        .and_then(|z| map.zones.get(z))
        .map(|z| z.name.clone())
        .unwrap_or_else(|| "Common area".into());
    let status = if !m.office.connected {
        text("Connecting…").size(12).color(theme::MENTION)
    } else {
        muted(format!("{} online", m.office.people.len()))
    };
    let small = |label: &'static str, msg: Message, tip: &'static str| {
        tooltip(
            button(text(label).size(14))
                .padding([4, 10])
                .style(theme::secondary)
                .on_press(msg),
            container(text(tip).size(12))
                .padding([4, 8])
                .style(theme::toast),
            tooltip::Position::Bottom,
        )
    };
    container(
        row![
            text(&m.space.display_name).size(15).font(bold()),
            pick_list(floors, current, |f: FloorOption| Message::ChangeFloor(f.id))
                .placeholder("Floor")
                .text_size(13)
                .padding([4, 10]),
            text(format!("· {room}")).size(13).color(theme::MUTED),
            Space::new().width(Length::Fill),
            status,
            small("−", Message::ZoomBy(1.0 / 1.25), "Zoom out"),
            small("+", Message::ZoomBy(1.25), "Zoom in"),
            small("◎", Message::CenterOnMe, "Center on me"),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([8, 14])
    .style(theme::panel)
    .into()
}

fn map<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    if m.office.map.current_floor().is_none() {
        let msg = if m.office.connected {
            "Loading the floor…"
        } else {
            "Connecting to the office…"
        };
        return container(muted(msg))
            .center(Length::Fill)
            .style(theme::map_bg)
            .into();
    }
    let layer = |layer: Layer| -> Element<'a, MapEvent> {
        Canvas::new(FloorView {
            map: &m.office.map,
            images: &app.images,
            camera: m.camera,
            floor_cache: &m.floor_cache,
            overhead_cache: &m.overhead_cache,
            positions: &m.positions,
            selected: m.selected_person.as_deref(),
            show_names: app.settings.show_names,
            walk_target: m.walk_target.map(|(p, _)| p),
            layer,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };
    let canvas = iced::widget::stack![
        layer(Layer::Floor),
        layer(Layer::People),
        layer(Layer::Overhead)
    ];
    let hint = container(muted(
        "Double-click to walk · arrows / WASD · scroll to zoom · drag to pan",
    ))
    .padding([4, 10])
    .style(theme::toast);
    iced::widget::stack![
        container(Element::from(canvas).map(Message::Map))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(theme::map_bg),
        container(hint).padding(10)
    ]
    .into()
}

fn bottom_bar(m: &Main) -> Element<'_, Message> {
    let emotes = row(EMOTES.iter().map(|e| {
        button(text(*e).size(16))
            .padding([4, 8])
            .style(theme::row(false))
            .on_press(Message::Emote((*e).to_string()))
            .into()
    }))
    .spacing(2);
    let off = |label: &'static str| {
        tooltip(
            button(text(label).size(13))
                .padding([6, 12])
                .style(theme::secondary),
            container(
                text("Calls arrive with Kumo's native Daily client (milestone D3).").size(12),
            )
            .padding([4, 8])
            .style(theme::toast),
            tooltip::Position::Top,
        )
    };
    let me = m.office.me();
    let status = me.map_or("", |p| p.availability.as_str());
    container(
        row![
            button(
                row![
                    container(Space::new().width(10).height(10)).style(move |_| container::Style {
                        background: Some(theme::availability(status).into()),
                        border: iced::Border {
                            radius: 5.0.into(),
                            ..iced::Border::default()
                        },
                        ..container::Style::default()
                    }),
                    text(theme::availability_label(status)).size(13),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
            )
            .padding([6, 12])
            .style(theme::secondary)
            .on_press(Message::ToggleStatus),
            emotes,
            Space::new().width(Length::Fill),
            off("🎤 Mic"),
            off("📷 Camera"),
            off("🖥 Share"),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([8, 14])
    .style(theme::panel)
    .into()
}

pub fn status_menu(m: &Main) -> Element<'_, Message> {
    let option = |a: Availability| {
        let color = theme::availability(a.as_str());
        button(
            row![
                container(Space::new().width(10).height(10)).style(move |_| container::Style {
                    background: Some(color.into()),
                    border: iced::Border {
                        radius: 5.0.into(),
                        ..iced::Border::default()
                    },
                    ..container::Style::default()
                }),
                text(a.label()).size(14),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 10])
        .style(theme::row(false))
        .on_press(Message::SetStatus(a))
    };
    container(
        column![
            heading("Your status"),
            text_input("What are you working on?", &m.status_message)
                .on_input(Message::StatusNote)
                .padding(8)
                .style(theme::input),
            option(Availability::Available),
            option(Availability::Away),
            option(Availability::Focusing),
        ]
        .spacing(6)
        .width(260),
    )
    .padding(14)
    .style(theme::card)
    .into()
}

fn sidebar<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let tab = |label: &'static str, side: SideTab| {
        button(text(label).size(13).width(Length::Fill).center())
            .width(Length::Fill)
            .padding(6)
            .style(theme::chip(m.side == side))
            .on_press(Message::Side(side))
    };
    let body = match m.side {
        SideTab::People => people(app, m),
        SideTab::Talk => talk(m),
    };
    container(
        column![
            row![
                tab("People", SideTab::People),
                tab("Nearby & Public", SideTab::Talk)
            ]
            .spacing(6),
            body
        ]
        .spacing(10),
    )
    .width(320)
    .height(Length::Fill)
    .padding(12)
    .style(theme::panel)
    .into()
}

fn place_name(m: &Main, p: &Person) -> String {
    let floor = p
        .floor_id
        .as_ref()
        .and_then(|f| m.office.map.floors.iter().find(|x| &x.id == f))
        .map(|f| f.name.clone());
    let zone = p.zone_id.as_ref().and_then(|z| {
        m.office
            .map
            .zones
            .get(z)
            .map(|z| z.name.clone())
            .or_else(|| m.office.zones.get(z).map(|z| z.name.clone()))
    });
    match (zone, floor) {
        (Some(z), Some(f)) => format!("{z} · {f}"),
        (Some(z), None) => z,
        (None, Some(f)) => f,
        (None, None) => "Lobby".into(),
    }
}

fn people<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let q = m.people_query.trim().to_lowercase();
    let mut groups: BTreeMap<(u8, String), Vec<&Person>> = BTreeMap::new();
    let my_floor = m.office.map.current_floor_id();
    for p in m.office.people.values() {
        if !q.is_empty() && !p.name.to_lowercase().contains(&q) {
            continue;
        }
        let floor_name = p
            .floor_id
            .as_ref()
            .and_then(|f| m.office.map.floors.iter().find(|x| &x.id == f))
            .map(|f| f.name.clone());
        let key = match (&p.floor_id, floor_name) {
            (Some(f), Some(name)) if Some(f.as_str()) == my_floor => (0, name),
            (_, Some(name)) => (1, name),
            _ => (2, "Lobby".to_string()),
        };
        groups.entry(key).or_default().push(p);
    }
    let mut list = column![].spacing(2);
    for ((_, title), mut people) in groups {
        people.sort_by(|a, b| {
            (
                !a.is_self,
                a.availability != "available",
                a.name.to_lowercase(),
            )
                .cmp(&(
                    !b.is_self,
                    b.availability != "available",
                    b.name.to_lowercase(),
                ))
        });
        list = list.push(container(muted(format!("{title} · {}", people.len()))).padding([8, 4]));
        for p in people {
            let selected = m.selected_person.as_deref() == Some(p.key.as_str());
            let room = p
                .zone_id
                .as_ref()
                .and_then(|z| m.office.map.zones.get(z))
                .map(|z| z.name.clone());
            let mut info = column![
                text(if p.is_self {
                    format!("{} (you)", p.name)
                } else {
                    p.name.clone()
                })
                .size(14)
            ];
            if let Some(room) = room {
                info = info.push(muted(room));
            }
            list = list.push(
                button(
                    row![
                        avatar_with_status(
                            &app.images,
                            &p.avatar_url,
                            &p.name,
                            &p.availability,
                            30.0
                        ),
                        info.spacing(1),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([5, 6])
                .style(theme::row(selected))
                .on_press(Message::SelectPerson(if selected {
                    None
                } else {
                    Some(p.key.clone())
                })),
            );
            if selected && !p.is_self {
                list = list.push(person_card(m, p));
            }
        }
    }
    column![
        text_input("Search people", &m.people_query)
            .on_input(Message::PeopleQuery)
            .padding(8)
            .style(theme::input),
        scrollable(list).height(Length::Fill),
    ]
    .spacing(8)
    .into()
}

fn person_card<'a>(m: &'a Main, p: &'a Person) -> Element<'a, Message> {
    let act = |label: &'static str, msg: Message| {
        button(text(label).size(12).center())
            .padding([5, 8])
            .style(theme::secondary)
            .on_press(msg)
    };
    container(
        column![
            muted(format!(
                "{} · {}",
                theme::availability_label(&p.availability),
                place_name(m, p)
            )),
            row![
                act("Message", Message::OpenDirect(p.uid.clone())),
                act("Go to", Message::GoTo(p.key.clone())),
                act("Follow", Message::Follow(p.key.clone())),
                act("Nudge", Message::Nudge(p.key.clone())),
            ]
            .spacing(6),
        ]
        .spacing(8),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .style(theme::card)
    .into()
}

fn talk(m: &Main) -> Element<'_, Message> {
    let public = m.session_public;
    let wanted = if public {
        SessionChat::Public
    } else {
        SessionChat::Nearby
    };
    let lines = column(
        m.session
            .iter()
            .filter(|l| l.chat == wanted || l.chat == SessionChat::Private)
            .map(|l| {
                column![
                    row![
                        text(&l.sender).size(13).font(bold()).color(if l.mine {
                            theme::ACCENT
                        } else {
                            theme::TEXT
                        }),
                        muted(clock(l.at)),
                    ]
                    .spacing(6),
                    text(&l.text).size(14),
                ]
                .spacing(2)
                .into()
            }),
    )
    .spacing(10);
    let earshot = m.office.map.in_earshot().len();
    let hint = if public {
        "Everyone in the space sees Public Chat. Messages are not kept."
    } else if earshot == 0 {
        "Nobody is in earshot. Walk up to someone or into their room."
    } else {
        "People in earshot see Nearby Chat. Messages are not kept."
    };
    column![
        row![
            button(text("Nearby").size(12))
                .padding([4, 10])
                .style(theme::chip(!public))
                .on_press(Message::SessionPublic(false)),
            button(text("Public").size(12))
                .padding([4, 10])
                .style(theme::chip(public))
                .on_press(Message::SessionPublic(true)),
        ]
        .spacing(6),
        muted(hint),
        scrollable(lines).height(Length::Fill).anchor_bottom(),
        text_input(
            if public {
                "Message everyone"
            } else {
                "Message people nearby"
            },
            &m.session_draft
        )
        .on_input(Message::SessionDraft)
        .on_submit(Message::SessionSend)
        .padding(8)
        .style(theme::input),
    ]
    .spacing(8)
    .into()
}
