//! The Office: the Floor full-bleed with the official app's controls floating over it — the
//! call dock at the bottom centre, Chat at the bottom left, view controls down the top right —
//! drawn in T3 Code's style, and a people panel that slides in from the right.

use std::collections::BTreeMap;
use std::time::Instant;

use iced::widget::{
    Canvas, Space, button, column, container, float, opaque, row, scrollable, stack, text,
    text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding, Vector, alignment};
use kumo_core::space::{Person, SessionChat};

use crate::anim;
use crate::app::{Anchor, App, Main, MapMenu, Message, SideTab};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::map::{FloorView, Layer, MapEvent};
use crate::ui::sidebar::{search_field, status_menu};
use crate::ui::widgets::{avatar_with_status, badge, clock, dot, label, muted, subtle, tip, vline};

const EMOTES: [&str; 6] = ["👋", "👍", "❤️", "😂", "🎉", "☕"];
/// Narrower maps get an icon-only dock.
const COMPACT_BELOW: f32 = 860.0;
const SOON: &str = "Calls arrive with Kumo's own Daily client (milestone D3)";

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let t = anim::progress(&m.people_panel, Instant::now());
    let map = iced::widget::responsive(move |size| map_view(app, m, size.width < COMPACT_BELOW));
    let mut body = row![map].height(Length::Fill);
    if t > 0.001 {
        body = body.push(
            container(row![vline(), panel(app, m)])
                .width(theme::PANEL_WIDTH * t)
                .height(Length::Fill)
                .clip(true),
        );
    }
    body.into()
}

/// A square button of the right-hand column (the official app's 32 px view controls).
fn view_button<'a>(
    glyph: Icon,
    msg: Option<Message>,
    hint: &'a str,
    selected: bool,
) -> Element<'a, Message> {
    let color = if msg.is_some() {
        t().foreground
    } else {
        t().subtle
    };
    tip(
        button(
            container(icon(glyph, 16.0, color))
                .center_x(32)
                .center_y(32),
        )
        .padding(0)
        .style(theme::floating_button(selected))
        .on_press_maybe(msg),
        hint,
        tooltip::Position::Left,
    )
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> container::Container<'a, Message> {
    container(content).padding(3).style(theme::floating)
}

/// A dock item: an icon over a label, like the official app's call bar.
#[allow(clippy::too_many_arguments)]
/// Why a call button does nothing yet, or `None` when it works.
fn call_hint(app: &App) -> Option<&'static str> {
    use kumo_core::call::CallPhase;
    if !crate::calls::AVAILABLE {
        return Some("This build of Kumo has no calls");
    }
    if !app.settings.join_calls {
        return Some("Turn on calls in Settings → Calls");
    }
    match app.call.phase {
        CallPhase::Joined => None,
        CallPhase::Failed { .. } => Some("The call failed; it tries again"),
        _ => Some("Joining the call…"),
    }
}

fn mic_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
    let hint = call_hint(app);
    let on = hint.is_none() && app.call.mic_on;
    dock_item(
        if on { Icon::Mic } else { Icon::MicOff },
        "Mic",
        if on { t().foreground } else { t().destructive },
        hint.is_none().then_some(Message::ToggleMic),
        false,
        hint,
        compact,
    )
}

fn camera_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
    let hint = call_hint(app);
    let on = hint.is_none() && app.backend.calls.camera_on();
    dock_item(
        if on { Icon::Video } else { Icon::VideoOff },
        "Camera",
        if on { t().foreground } else { t().destructive },
        hint.is_none().then_some(Message::ToggleCamera),
        false,
        hint,
        compact,
    )
}

fn present_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
    let hint = call_hint(app);
    let on = hint.is_none() && app.backend.calls.sharing_screen();
    dock_item(
        if on {
            Icon::MonitorUp
        } else {
            Icon::Presentation
        },
        if on { "Stop" } else { "Present" },
        if on {
            t().primary
        } else if hint.is_none() {
            t().foreground
        } else {
            t().subtle
        },
        hint.is_none().then_some(Message::ToggleScreenShare),
        on,
        hint,
        compact,
    )
}

fn dock_item<'a>(
    glyph: Icon,
    label_text: &'a str,
    color: Color,
    msg: Option<Message>,
    selected: bool,
    hint: Option<&'a str>,
    compact: bool,
) -> Element<'a, Message> {
    let fg = if msg.is_some() {
        t().foreground
    } else {
        t().subtle
    };
    let content: Element<_> = if compact {
        container(icon(glyph, 18.0, color))
            .center_x(40)
            .center_y(40)
            .into()
    } else {
        column![
            icon(glyph, 18.0, color),
            text(label_text)
                .size(theme::TEXT_XS)
                .font(theme::MEDIUM)
                .color(fg)
        ]
        .spacing(4)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
    };
    let hint = if compact {
        hint.or(Some(label_text))
    } else {
        hint
    };
    let item = button(content)
        .width(if compact { 40 } else { 64 })
        .padding(if compact { 0 } else { 7 })
        .style(theme::floating_button(selected))
        .on_press_maybe(msg);
    match hint {
        Some(h) => tip(item, h, tooltip::Position::Top),
        None => item.into(),
    }
}

fn map_view<'a>(app: &'a App, m: &'a Main, compact: bool) -> Element<'a, Message> {
    let map = &m.office.map;
    if map.current_floor().is_none() {
        let msg = if m.office.connected {
            "Loading the floor…"
        } else {
            "Connecting to the office…"
        };
        return stack![
            container(muted(msg))
                .center(Length::Fill)
                .style(theme::map_bg),
            chat_button(m),
        ]
        .into();
    }
    let layer = |layer: Layer| -> Element<'a, MapEvent> {
        Canvas::new(FloorView {
            map,
            images: &app.images,
            camera: m.camera,
            floor_cache: &m.floor_cache,
            overhead_cache: &m.overhead_cache,
            positions: &m.positions,
            selected: m.selected_person.as_deref(),
            show_names: app.settings.show_names,
            show_rooms: app.settings.show_rooms,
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
        layer(Layer::Overhead),
        layer(Layer::Labels)
    ];

    // Top left: where you are.
    let room = map
        .me()
        .and_then(|me| me.zone_id.as_ref())
        .and_then(|z| map.zones.get(z))
        .map_or("Common area".to_string(), |z| z.name.clone());
    let floor = map.current_floor().map_or("", |f| f.name.as_str());
    let place = card(
        row![
            text(floor).size(theme::TEXT).font(theme::SEMIBOLD),
            subtle(room),
            subtle("·"),
            if m.office.connected {
                subtle(format!("{} online", m.office.people.len()))
            } else {
                text("Connecting…").size(theme::TEXT_XS).color(t().mention)
            },
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([7, 12]);

    // Top right: view controls, one column, as in the official app.
    let people_open = m.people_panel.value();
    let floors_open = m.map_menu == Some(MapMenu::Floors);
    let mut controls = column![].spacing(8).align_x(Alignment::End);
    if map.floors.len() > 1 {
        controls = controls.push(card(view_button(
            Icon::Layers,
            Some(Message::ToggleMapMenu(MapMenu::Floors)),
            "Floors",
            floors_open,
        )));
    }
    controls = controls
        .push(card(view_button(
            Icon::Users,
            Some(Message::TogglePeople),
            "People and Nearby Chat",
            people_open,
        )))
        .push(card(view_button(
            Icon::Tag,
            Some(Message::ToggleSetting(crate::app::SettingKey::RoomNames)),
            if app.settings.show_rooms {
                "Hide room names"
            } else {
                "Show room names"
            },
            app.settings.show_rooms,
        )))
        .push(card(view_button(
            Icon::LocateFixed,
            Some(Message::CenterOnMe),
            "Center on me",
            false,
        )))
        .push(card(
            column![
                view_button(Icon::Plus, Some(Message::ZoomBy(1.25)), "Zoom in", false),
                view_button(
                    Icon::Minus,
                    Some(Message::ZoomBy(1.0 / 1.25)),
                    "Zoom out",
                    false
                ),
            ]
            .spacing(2),
        ));
    let mut right: Element<_> = controls.into();
    if floors_open {
        let list = column(map.floors.iter().map(|f| {
            let current = map.current_floor_id() == Some(f.id.as_str());
            button(
                row![
                    icon(Icon::Layers, 14.0, t().muted),
                    label(&f.name).width(Length::Fill),
                    if current {
                        Element::from(dot(t().primary, 7.0, Color::TRANSPARENT))
                    } else {
                        Space::new().into()
                    },
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(current))
            .on_press(Message::ChangeFloor(f.id.clone()))
            .into()
        }))
        .spacing(2)
        .width(220);
        right = row![
            container(opaque(list))
                .padding(6)
                .style(theme::popover(1.0)),
            right
        ]
        .spacing(8)
        .align_y(Alignment::Start)
        .into();
    }

    // Bottom centre: the call dock.
    let me = m.office.me();
    let status = me.map_or("", |p| p.availability.as_str());
    let status_icon: Element<_> = stack![
        icon(Icon::User, 18.0, t().foreground),
        container(dot(theme::availability(status), 7.0, t().floating))
            .width(21)
            .height(21)
            .align_x(alignment::Horizontal::Right)
            .align_y(alignment::Vertical::Bottom),
    ]
    .into();
    let status_content: Element<_> = if compact {
        container(status_icon).center_x(40).center_y(40).into()
    } else {
        column![
            status_icon,
            text(theme::availability_label(status))
                .size(theme::TEXT_XS)
                .color(t().foreground)
        ]
        .spacing(4)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .into()
    };
    let status_item = button(status_content)
        .width(if compact { 40 } else { 72 })
        .padding(if compact { 0 } else { 7 })
        .style(theme::floating_button(
            m.status_open() && m.status_anchor == Anchor::Dock,
        ))
        .on_press(Message::ToggleStatus(Anchor::Dock));
    let reactions_open = m.map_menu == Some(MapMenu::Reactions);
    let off = t().subtle;
    let dock = card(
        row![
            camera_item(app, compact),
            mic_item(app, compact),
            status_item,
            dock_item(
                Icon::Smile,
                "React",
                t().foreground,
                Some(Message::ToggleMapMenu(MapMenu::Reactions)),
                reactions_open,
                None,
                compact
            ),
            present_item(app, compact),
            dock_item(
                Icon::CircleDot,
                "Record",
                off,
                None,
                false,
                Some(SOON),
                compact
            ),
            dock_item(
                Icon::LayoutGrid,
                "Gallery",
                off,
                None,
                false,
                Some(SOON),
                compact
            ),
            dock_item(
                Icon::PictureInPictureTwo,
                "Pop-out",
                off,
                None,
                false,
                Some(SOON),
                compact
            ),
        ]
        .spacing(2),
    );

    let mut layers: Vec<Element<_>> = vec![
        container(Element::from(canvas).map(Message::Map))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(theme::map_bg)
            .into(),
        container(place)
            .width(Length::Fill)
            .padding(12)
            .align_x(alignment::Horizontal::Left)
            .into(),
        container(right)
            .width(Length::Fill)
            .padding(12)
            .align_x(alignment::Horizontal::Right)
            .into(),
        container(dock)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(14)
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Bottom)
            .into(),
        chat_button(m),
    ];

    // Popovers above the dock.
    let above_dock = |content: Element<'a, Message>| -> Element<'a, Message> {
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                bottom: 88.0,
                ..Padding::ZERO
            })
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Bottom)
            .into()
    };
    if reactions_open {
        let emotes = row(EMOTES.iter().map(|e| {
            button(container(text(*e).size(20)).center_x(40).center_y(40))
                .padding(0)
                .style(theme::floating_button(false))
                .on_press(Message::Emote((*e).to_string()))
                .into()
        }))
        .spacing(2);
        layers.push(above_dock(
            container(opaque(emotes))
                .padding(4)
                .style(theme::popover(1.0))
                .into(),
        ));
    }
    let status_t = anim::progress(&m.status_menu, Instant::now());
    if status_t > 0.001 && m.status_anchor == Anchor::Dock {
        let menu = float(opaque(status_menu(m, status_t)))
            .translate(move |_, _| Vector::new(0.0, (1.0 - status_t) * 6.0));
        layers.push(above_dock(menu.into()));
    }
    stack(layers).into()
}

/// Bottom left: the official app's Chat button, here showing and hiding the chat column.
fn chat_button(m: &Main) -> Element<'_, Message> {
    let open = m.chat_panel.value();
    let unread = m.unread_total();
    let mentions: u64 = m.channels.iter().map(|c| c.mentions).sum();
    // A fixed box: the icon stays centred and the count sits on its top-right corner.
    let mut glyph = stack![
        container(icon(Icon::MessageCircle, 18.0, t().foreground))
            .center_x(Length::Fixed(44.0))
            .center_y(Length::Fixed(20.0))
    ];
    if unread > 0 {
        glyph = glyph.push(
            container(float(badge(unread, mentions > 0)).translate(|_, _| Vector::new(0.0, -7.0)))
                .width(Length::Fixed(44.0))
                .height(Length::Fixed(20.0))
                .padding(Padding {
                    left: 24.0,
                    ..Padding::ZERO
                })
                .align_x(alignment::Horizontal::Left)
                .align_y(alignment::Vertical::Top),
        );
    }
    let item = button(
        column![
            glyph,
            text("Chat")
                .size(theme::TEXT_XS)
                .font(theme::MEDIUM)
                .color(t().foreground)
        ]
        .spacing(4)
        .align_x(Alignment::Center)
        .width(Length::Fill),
    )
    .width(64)
    .padding([7, 0])
    .style(theme::floating_button(open))
    .on_press(Message::ToggleChat);
    container(card(item))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(14)
        .align_x(alignment::Horizontal::Left)
        .align_y(alignment::Vertical::Bottom)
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
        background: Some(theme::tint(0.03).into()),
        border: iced::Border {
            color: theme::t().border,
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
                        .color(theme::t().subtle)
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
                            theme::t().card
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
                icon(glyph, 13.0, theme::t().muted),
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
                                theme::t().primary_hover
                            } else {
                                theme::t().foreground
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
