//! The Office: the Floor full-bleed with glass controls floating over it (as T3 Code floats its
//! controls over content), and a people panel that slides in from the right.

use std::collections::BTreeMap;

use iced::widget::{
    Canvas, Space, button, column, container, row, scrollable, stack, text, text_input,
};
use iced::{Alignment, Element, Length, alignment};
use kumo_core::space::{Person, SessionChat};

use crate::anim;
use crate::app::{App, Main, Message, SideTab};
use crate::icons::{Icon, icon};
use crate::theme;
use crate::ui::map::{FloorView, Layer, MapEvent};
use crate::ui::sidebar::search_field;
use crate::ui::topbar;
use crate::ui::widgets::{
    avatar_with_status, clock, icon_button, label, muted, subtle, tip, vline,
};

const EMOTES: [&str; 5] = ["👋", "👍", "❤️", "😂", "🎉"];

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let map = &m.office.map;
    let floor = map.current_floor().map_or("Office", |f| f.name.as_str());
    let room = map
        .me()
        .and_then(|me| me.zone_id.as_ref())
        .and_then(|z| map.zones.get(z))
        .map_or("Common area".to_string(), |z| z.name.clone());
    let online = m.office.people.len();
    let subtitle = if m.office.connected {
        format!("{room} · {online} online")
    } else {
        "Connecting…".into()
    };

    let floors = row(map.floors.iter().map(|f| {
        let current = map.current_floor_id() == Some(f.id.as_str());
        button(text(&f.name).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([4, 10])
            .style(theme::segment(current))
            .on_press_maybe((!current).then(|| Message::ChangeFloor(f.id.clone())))
            .into()
    }))
    .spacing(2);
    let mut actions: Vec<Element<_>> = Vec::new();
    if map.floors.len() > 1 {
        actions.push(
            container(floors)
                .padding(2)
                .style(|_| container::Style {
                    background: Some(theme::white(0.03).into()),
                    border: iced::Border {
                        color: theme::BORDER,
                        width: 1.0,
                        radius: theme::RADIUS.into(),
                    },
                    ..container::Style::default()
                })
                .into(),
        );
        actions.push(Space::new().width(8).into());
    }
    actions.push(icon_button(
        Icon::PanelRight,
        Some(Message::TogglePeople),
        "People and Nearby Chat",
    ));

    let t = anim::progress(&m.people_panel, std::time::Instant::now());
    let mut body = row![map_view(app, m)].height(Length::Fill);
    if t > 0.001 {
        body = body.push(
            container(row![vline(), panel(app, m)])
                .width(theme::PANEL_WIDTH * t)
                .height(Length::Fill)
                .clip(true),
        );
    }
    column![
        topbar(
            Some(icon(Icon::Map, 16.0, theme::SUBTLE).into()),
            floor,
            subtitle,
            actions
        ),
        body
    ]
    .into()
}

fn map_view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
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
    let canvas = stack![
        layer(Layer::Floor),
        layer(Layer::People),
        layer(Layer::Overhead)
    ];

    let glass_icon = |glyph: Icon, msg: Option<Message>, hint: &'a str| -> Element<'a, Message> {
        let color = if msg.is_some() {
            theme::FOREGROUND
        } else {
            theme::SUBTLE
        };
        tip(
            button(
                container(icon(glyph, 16.0, color))
                    .center_x(32)
                    .center_y(32),
            )
            .padding(0)
            .style(theme::glass_button)
            .on_press_maybe(msg),
            hint,
            iced::widget::tooltip::Position::Top,
        )
    };
    let zoom = container(
        row![
            glass_icon(Icon::Minus, Some(Message::ZoomBy(1.0 / 1.25)), "Zoom out"),
            glass_icon(Icon::Plus, Some(Message::ZoomBy(1.25)), "Zoom in"),
            glass_icon(Icon::LocateFixed, Some(Message::CenterOnMe), "Center on me"),
        ]
        .spacing(2),
    )
    .padding(3)
    .style(theme::glass);

    let me = m.office.me();
    let status = me.map_or("", |p| p.availability.as_str());
    let status_chip = button(
        row![
            crate::ui::widgets::dot(theme::availability(status), 8.0, iced::Color::TRANSPARENT),
            text(theme::availability_label(status))
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([7, 12])
    .style(theme::glass_button)
    .on_press(Message::ToggleStatus);
    let emotes = row(EMOTES.iter().map(|e| {
        button(container(text(*e).size(16)).center_x(32).center_y(32))
            .padding(0)
            .style(theme::glass_button)
            .on_press(Message::Emote((*e).to_string()))
            .into()
    }))
    .spacing(0);
    let soon = "Calls arrive with Kumo's own Daily client (milestone D3)";
    let divider = || {
        container(Space::new().width(1).height(18)).style(|_| container::Style {
            background: Some(theme::white(0.12).into()),
            ..container::Style::default()
        })
    };
    let dock = container(
        row![
            status_chip,
            divider(),
            emotes,
            divider(),
            glass_icon(Icon::MicOff, None, soon),
            glass_icon(Icon::VideoOff, None, soon),
            glass_icon(Icon::MonitorUp, None, soon),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(3)
    .style(theme::glass);

    let hint = container(subtle("Double-click to walk · WASD · scroll to zoom"))
        .padding([5, 12])
        .style(theme::glass);

    stack![
        container(Element::from(canvas).map(Message::Map))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(theme::map_bg),
        container(hint)
            .width(Length::Fill)
            .padding(14)
            .align_x(alignment::Horizontal::Left),
        container(zoom)
            .width(Length::Fill)
            .padding(14)
            .align_x(alignment::Horizontal::Right),
        container(dock)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(18)
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Bottom),
    ]
    .into()
}

fn panel<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let tab = |label: &'static str, side: SideTab| {
        button(
            text(label)
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM)
                .width(Length::Fill)
                .center(),
        )
        .width(Length::Fill)
        .padding([5, 8])
        .style(theme::segment(m.side == side))
        .on_press(Message::Side(side))
    };
    let tabs = container(
        row![
            tab("People", SideTab::People),
            tab("Nearby & Public", SideTab::Talk)
        ]
        .spacing(2),
    )
    .padding(2)
    .style(|_| container::Style {
        background: Some(theme::white(0.03).into()),
        border: iced::Border {
            color: theme::BORDER,
            width: 1.0,
            radius: theme::RADIUS.into(),
        },
        ..container::Style::default()
    });
    let body = match m.side {
        SideTab::People => people(app, m),
        SideTab::Talk => talk(m),
    };
    container(column![tabs, body].spacing(12))
        .width(theme::PANEL_WIDTH - 1.0)
        .height(Length::Fill)
        .padding(12)
        .style(theme::sidebar)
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
    let mut list = column![].spacing(1);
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
        list = list.push(
            container(
                row![
                    text(title)
                        .size(theme::TEXT_SM)
                        .font(theme::MEDIUM)
                        .color(theme::SUBTLE)
                        .width(Length::Fill),
                    subtle(people.len().to_string()),
                ]
                .align_y(Alignment::Center),
            )
            .padding([8, 6]),
        );
        for p in people {
            let selected = m.selected_person.as_deref() == Some(p.key.as_str());
            let room = p
                .zone_id
                .as_ref()
                .and_then(|z| m.office.map.zones.get(z))
                .map(|z| z.name.clone());
            let name = if p.is_self {
                format!("{} (you)", p.name)
            } else {
                p.name.clone()
            };
            let mut info = column![text(name).size(theme::TEXT).wrapping(text::Wrapping::None)];
            if let Some(room) = room {
                info = info.push(subtle(room));
            }
            list = list.push(
                button(
                    row![
                        avatar_with_status(
                            &app.images,
                            &p.avatar_url,
                            &p.name,
                            &p.availability,
                            26.0,
                            theme::CARD
                        ),
                        info.spacing(0),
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
        search_field("Search people", &m.people_query, Message::PeopleQuery),
        scrollable(list)
            .height(Length::Fill)
            .style(theme::scrollbar),
    ]
    .spacing(8)
    .into()
}

fn person_card<'a>(m: &'a Main, p: &'a Person) -> Element<'a, Message> {
    let act = |glyph: Icon, label: &'static str, msg: Message| {
        button(
            row![
                icon(glyph, 13.0, theme::MUTED),
                text(label).size(theme::TEXT_SM)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .style(theme::outline)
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
                act(
                    Icon::MessageCircle,
                    "Message",
                    Message::OpenDirect(p.uid.clone())
                ),
                act(Icon::LocateFixed, "Go to", Message::GoTo(p.key.clone())),
            ]
            .spacing(6),
            row![
                act(Icon::Users, "Follow", Message::Follow(p.key.clone())),
                act(Icon::Bell, "Nudge", Message::Nudge(p.key.clone())),
            ]
            .spacing(6),
        ]
        .spacing(8),
    )
    .padding(10)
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
                        text(&l.sender)
                            .size(theme::TEXT)
                            .font(theme::SEMIBOLD)
                            .color(if l.mine {
                                theme::PRIMARY_HOVER
                            } else {
                                theme::FOREGROUND
                            }),
                        subtle(clock(l.at)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    label(&l.text),
                ]
                .spacing(2)
                .into()
            }),
    )
    .spacing(12);
    let earshot = m.office.map.in_earshot().len();
    let hint = if public {
        "Everyone in the space sees Public Chat. Nothing is kept."
    } else if earshot == 0 {
        "Nobody is in earshot. Walk up to someone or into their room."
    } else {
        "People in earshot see Nearby Chat. Nothing is kept."
    };
    let seg = |label: &'static str, on: bool| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([4, 10])
            .style(theme::segment(on == public))
            .on_press(Message::SessionPublic(on))
    };
    column![
        row![seg("Nearby", false), seg("Public", true)].spacing(4),
        subtle(hint),
        scrollable(lines)
            .height(Length::Fill)
            .anchor_bottom()
            .style(theme::scrollbar),
        container(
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
            .size(theme::TEXT)
            .padding([9, 12])
            .style(theme::bare_input)
        )
        .style(theme::composer),
    ]
    .spacing(10)
    .into()
}
