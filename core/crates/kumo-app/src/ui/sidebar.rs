//! The sidebar, after T3 Code's: the space on top, search, navigation, the conversation list in
//! collapsible groups (T3's threads grouped by project), and you at the bottom.

use std::collections::HashMap;

use iced::mouse;
use iced::widget::{
    Space, button, column, container, mouse_area, row, scrollable, svg, text, text_input,
};
use iced::{Alignment, Color, Element, Length, Radians};
use kumo_core::chat::{ChannelCategory, ChannelRow};
use kumo_core::space::Person;
use kumo_core::ws::Availability;

use crate::app::{Anchor, App, Main, Message, Section};
use crate::icons::{Icon, icon};
use crate::settings::{SidebarCollapsed, SidebarSort};
use crate::theme;
use crate::ui::motion::{fade, reveal};
use crate::ui::widgets::{avatar, avatar_with_status, badge, dot, hline, muted, subtle, tip};

pub fn view<'a>(app: &'a App, m: &'a Main, width: f32) -> Element<'a, Message> {
    let header = container(
        row![
            container(
                text("K")
                    .size(13)
                    .font(theme::SEMIBOLD)
                    .color(theme::t().on_primary)
            )
            .center_x(24)
            .center_y(24)
            .style(|_| container::Style {
                background: Some(theme::t().primary.into()),
                border: iced::Border {
                    radius: 6.0.into(),
                    ..iced::Border::default()
                },
                ..container::Style::default()
            }),
            column![
                text(&m.space.display_name)
                    .size(theme::TEXT)
                    .font(theme::SEMIBOLD),
                subtle(format!("kumospace.com/{}", m.space.name)),
            ]
            .spacing(0),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .height(theme::TOPBAR_HEIGHT)
    .padding([0, 14])
    .align_y(iced::alignment::Vertical::Center);

    let search = container(crate::ui::undoable::undoable(
        search_field("Search conversations", &m.chat_query, Message::ChatQuery),
        |s| Message::FieldStep(crate::undo::Field::ChatSearch, s),
    ))
    .padding([0, 8]);

    let q = m.chat_query.trim().to_lowercase();
    let mut channels: Vec<&ChannelRow> = m
        .channels
        .iter()
        .filter(|c| q.is_empty() || c.title.to_lowercase().contains(&q))
        .collect();
    channels.sort_by_key(|c| std::cmp::Reverse(c.last_message_at));
    let (rooms, rest): (Vec<&ChannelRow>, Vec<&ChannelRow>) = channels
        .into_iter()
        .partition(|c| c.category() == ChannelCategory::Channel);
    let (mut groups, mut people): (Vec<&ChannelRow>, Vec<&ChannelRow>) = rest
        .into_iter()
        .partition(|c| c.category() == ChannelCategory::Group);
    let sort = app.settings.sidebar_sort;
    for rows in [&mut people, &mut groups] {
        match sort {
            SidebarSort::Newest => {}
            SidebarSort::Oldest => rows.reverse(),
            // Stable, so equal names keep the newest first.
            SidebarSort::NameAz => rows.sort_by_cached_key(|c| c.title.to_lowercase()),
            SidebarSort::NameZa => {
                rows.sort_by_cached_key(|c| std::cmp::Reverse(c.title.to_lowercase()))
            }
        }
    }

    let shut = &app.settings.sidebar_collapsed;
    let mut list = column![].spacing(1).padding([0, 8]);
    let floor_chats: Vec<bool> = [false, true]
        .into_iter()
        .filter(|&public| {
            q.is_empty()
                || crate::ui::session::title(public)
                    .to_lowercase()
                    .contains(&q)
        })
        .collect();
    if !floor_chats.is_empty() {
        for public in floor_chats {
            list = list.push(floor_chat(m, public));
        }
        list = list.push(Space::new().height(8));
    }
    list = list.push(group(
        shut,
        Section::Channels,
        "Channels".into(),
        Some(rooms.len()),
        unread(&rooms),
    ));
    list = list.push(reveal(
        !shut.get(Section::Channels),
        column(
            rooms
                .into_iter()
                .map(|c| conversation(app, m, c, None, false)),
        )
        .spacing(1),
    ));
    list = list.push(Space::new().height(8));
    list = list.push(
        row![
            group(
                shut,
                Section::Direct,
                "Direct messages".into(),
                Some(people.len()),
                unread(&people),
            ),
            sort_button(sort, m.sort_menu),
        ]
        .align_y(Alignment::Center),
    );
    list = list.push(reveal(m.sort_menu, sort_menu(sort)));
    list = list.push(reveal(!shut.get(Section::Direct), direct(app, m, people)));
    if !groups.is_empty() {
        list = list.push(Space::new().height(8));
        list = list.push(group(
            shut,
            Section::Groups,
            "Groups".into(),
            Some(groups.len()),
            unread(&groups),
        ));
        list = list.push(reveal(
            !shut.get(Section::Groups),
            group_list(app, m, groups),
        ));
    }

    column![
        header,
        search,
        Space::new().height(8),
        Space::new().height(4),
        scrollable(list.padding([0, 8]))
            .height(Length::Fill)
            .style(theme::scrollbar),
        hline(),
        footer(app, m),
    ]
    .width(width)
    .height(Length::Fill)
    .into()
}

/// The direct and group messages: people online now first, then the rest, faded; each in its
/// own group. While the census is unknown (the office not connected), one list as before.
fn direct<'a>(app: &'a App, m: &'a Main, people: Vec<&'a ChannelRow>) -> Element<'a, Message> {
    let shut = &app.settings.sidebar_collapsed;
    let known = m.office.connected;
    let census: HashMap<&str, &Person> = m
        .office
        .people
        .values()
        .filter(|p| !p.pending && !p.uid.is_empty())
        .map(|p| (p.uid.as_str(), p))
        .collect();
    let (here, gone) = by_presence(people, &m.self_id, |id| !known || census.contains_key(id));
    let availability = |c: &ChannelRow| {
        if !known || c.category() != ChannelCategory::Direct {
            return None;
        }
        let id = c
            .members
            .iter()
            .find(|x| x.user_id != m.self_id)
            .map_or(m.self_id.as_str(), |x| x.user_id.as_str());
        census.get(id).map(|p| p.availability.as_str())
    };
    let header = |section, title: &str, rows: &[&ChannelRow]| -> Element<'a, Message> {
        if known {
            group(
                shut,
                section,
                format!("{title} · {}", rows.len()),
                None,
                unread(rows),
            )
        } else {
            Space::new().into()
        }
    };
    column![
        header(Section::Online, "Online", &here),
        reveal(
            !known || !shut.get(Section::Online),
            column(
                here.into_iter()
                    .map(|c| conversation(app, m, c, availability(c), false))
            )
            .spacing(1),
        ),
        header(Section::Offline, "Offline", &gone),
        reveal(
            known && !shut.get(Section::Offline),
            column(
                gone.into_iter()
                    .map(|c| conversation(app, m, c, None, true))
            )
            .spacing(1),
        ),
    ]
    .spacing(1)
    .into()
}

/// Splits direct and group messages into those with someone online now (`online` says who is,
/// by user id) and the rest, each in the order given. A group is online when any other member
/// is; your own notes (only you in it) always are.
fn by_presence<'a>(
    rows: Vec<&'a ChannelRow>,
    self_id: &str,
    online: impl Fn(&str) -> bool,
) -> (Vec<&'a ChannelRow>, Vec<&'a ChannelRow>) {
    rows.into_iter().partition(|c| {
        let mut others = c.members.iter().filter(|x| x.user_id != self_id).peekable();
        match others.peek() {
            None => c.members.iter().any(|x| x.user_id == self_id),
            Some(_) => others.any(|x| online(&x.user_id)),
        }
    })
}

/// The unread messages in these conversations, and whether any mentions you.
fn unread(rows: &[&ChannelRow]) -> (u64, bool) {
    (
        rows.iter().map(|c| c.unread).sum(),
        rows.iter().any(|c| c.mentions > 0),
    )
}

/// Group messages: those with someone online first, then the rest, faded.
fn group_list<'a>(app: &'a App, m: &'a Main, rows: Vec<&'a ChannelRow>) -> Element<'a, Message> {
    let known = m.office.connected;
    let online: std::collections::HashSet<&str> = m
        .office
        .people
        .values()
        .filter(|p| !p.pending && !p.uid.is_empty())
        .map(|p| p.uid.as_str())
        .collect();
    let (here, gone) = by_presence(rows, &m.self_id, |id| !known || online.contains(id));
    column(
        here.into_iter()
            .map(|c| conversation(app, m, c, None, false))
            .chain(
                gone.into_iter()
                    .map(|c| conversation(app, m, c, None, true)),
            ),
    )
    .spacing(1)
    .into()
}

/// A group's header with its chevron; `count` on the right when given, and a badge with the
/// unread messages in it.
fn group<'a>(
    shut: &SidebarCollapsed,
    section: Section,
    title: String,
    count: Option<usize>,
    (unread, mentions): (u64, bool),
) -> Element<'a, Message> {
    let open = !shut.get(section);
    button(
        row![
            svg(Icon::ChevronDown.handle())
                .width(12)
                .height(12)
                .rotation(Radians(if open {
                    0.0
                } else {
                    -std::f32::consts::FRAC_PI_2
                }))
                .style(theme::icon_color(theme::t().subtle)),
            text(title)
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM)
                .color(theme::t().subtle)
                .width(Length::Fill),
        ]
        .push(count.map(|n| subtle(n.to_string())))
        .push((unread > 0).then(|| badge(unread, mentions)))
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([5, 6])
    .style(theme::ghost)
    .on_press(Message::ToggleSection(section))
    .into()
}

/// The sort button beside "Direct messages": the chosen order's own icon; it opens the menu.
fn sort_button<'a>(sort: SidebarSort, open: bool) -> Element<'a, Message> {
    let tip_text = match sort {
        SidebarSort::Newest => "Sorted: newest first",
        SidebarSort::Oldest => "Sorted: oldest first",
        SidebarSort::NameAz => "Sorted: name A–Z",
        SidebarSort::NameZa => "Sorted: name Z–A",
    };
    tip(
        button(
            svg(sort.icon().handle())
                .width(14)
                .height(14)
                .style(theme::icon_color(if open {
                    theme::t().primary
                } else {
                    theme::t().muted
                })),
        )
        .padding(5)
        .style(theme::row(open))
        .on_press(Message::ToggleSortMenu),
        tip_text,
        iced::widget::tooltip::Position::Bottom,
    )
}

/// The sort menu, opened under "Direct messages": each order with its icon, the chosen one
/// marked.
fn sort_menu<'a>(sort: SidebarSort) -> Element<'a, Message> {
    let item = |s: SidebarSort| -> Element<'a, Message> {
        let on = s == sort;
        let color = if on {
            theme::t().primary
        } else {
            theme::t().muted
        };
        button(
            row![
                svg(s.icon().handle())
                    .width(14)
                    .height(14)
                    .style(theme::icon_color(color)),
                text(s.to_string()).size(theme::TEXT_SM).width(Length::Fill),
            ]
            .push(on.then(|| {
                svg(Icon::Check.handle())
                    .width(14)
                    .height(14)
                    .style(theme::icon_color(color))
            }))
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .style(theme::row(on))
        .on_press(Message::SortSidebar(s))
        .into()
    };
    container(column(SidebarSort::ALL.map(item)).spacing(2))
        .padding(4)
        .style(theme::popover(1.0))
        .into()
}

/// Nearby or Public Chat, above the conversations as in the official app.
fn floor_chat(m: &Main, public: bool) -> Element<'_, Message> {
    let selected = m.session_open && m.session_public == public && m.conversation.value();
    let unread = m.session_unread_of(public);
    let strong = unread > 0;
    let mut r = row![
        container(icon(
            crate::ui::session::glyph(public),
            14.0,
            if strong {
                theme::t().foreground
            } else {
                theme::t().subtle
            },
        ))
        .center_x(20)
        .center_y(20),
        text(crate::ui::session::title(public))
            .size(theme::TEXT)
            .font(if strong { theme::SEMIBOLD } else { theme::FONT })
            .color(if strong || selected {
                theme::t().foreground
            } else {
                theme::t().muted
            })
            .width(Length::Fill)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if strong {
        r = r.push(badge(unread, false));
    }
    button(r)
        .width(Length::Fill)
        .padding([6, 10])
        .style(theme::conversation_row(selected, strong))
        .on_press(if selected {
            Message::CloseConversation
        } else {
            Message::OpenSession(public)
        })
        .into()
}

/// A conversation's row; `availability` adds a status dot to the avatar, `offline` fades the
/// avatar and name unless it has unread messages, so who wrote stands out.
fn conversation<'a>(
    app: &'a App,
    m: &'a Main,
    c: &'a ChannelRow,
    availability: Option<&str>,
    offline: bool,
) -> Element<'a, Message> {
    let selected = m.conversation.value() && m.chat.open.as_deref() == Some(c.url.as_str());
    let in_window = m
        .popouts
        .iter()
        .any(|p| p.pane.open.as_deref() == Some(c.url.as_str()));
    let draft = m.drafts.get(&c.url);
    let menu_open = m.row_menu.as_deref() == Some(c.url.as_str());
    let a = if offline && c.unread == 0 {
        theme::OFFLINE_OPACITY
    } else {
        1.0
    };
    let (lead, name) = theme::with_fade(a, || lead_and_name(app, m, c, availability, selected));
    let mut r = row![fade(a, lead), fade(a, name)]
        .spacing(10)
        .align_y(Alignment::Center);
    if let Some((names, lit)) = m.typing.get(&c.url) {
        r = r.push(tip(
            fade(a, crate::ui::widgets::typing_dots(lit, theme::t().primary)),
            crate::typing::line(names),
            iced::widget::tooltip::Position::Top,
        ));
    }
    if draft.is_some() {
        r = r.push(tip(
            icon(Icon::Pencil, 12.0, theme::t().muted),
            "Draft",
            iced::widget::tooltip::Position::Top,
        ));
    }
    if in_window {
        r = r.push(tip(
            icon(Icon::PictureInPictureTwo, 12.0, theme::t().muted),
            "In its own window",
            iced::widget::tooltip::Position::Top,
        ));
    }
    if c.unread > 0 {
        r = r.push(badge(c.unread, c.mentions > 0));
    }
    let row_button = button(r)
        .width(Length::Fill)
        .padding([6, 10])
        .style(theme::conversation_row(selected || menu_open, c.unread > 0))
        // A second press on the open conversation closes it again.
        .on_press(if selected {
            Message::CloseConversation
        } else {
            Message::OpenChannel(c.url.clone())
        });
    let other = (c.category() == ChannelCategory::Direct)
        .then(|| c.members.iter().find(|x| x.user_id != m.self_id))
        .flatten();
    let row_button: Element<'a, Message> = match other {
        Some(o) => crate::ui::office::chat_person(
            app,
            m,
            row_button,
            format!("dm:{}", c.url),
            &o.user_id,
            crate::ui::popup::Side::Right,
        ),
        None => row_button.into(),
    };
    let has_menu = crate::chat_state::POPOUTS || draft.is_some() || c.unread > 0;
    let row_button =
        mouse_area(row_button).on_right_press(Message::RowMenu(has_menu.then(|| c.url.clone())));
    let panel = menu_open.then(|| row_menu(c, draft.is_some(), in_window));
    crate::ui::popup::popup(row_button, panel, Message::RowMenu(None))
        .width(230.0)
        .max_height(132.0)
        .at_cursor()
        .into()
}

/// A conversation's right-click menu.
fn row_menu<'a>(c: &'a ChannelRow, draft: bool, in_window: bool) -> Element<'a, Message> {
    let item = |glyph: Icon, label: &'a str, msg: Message| -> Element<'a, Message> {
        button(
            row![
                icon(glyph, 14.0, theme::t().muted),
                text(label).size(theme::TEXT_SM).width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .style(theme::row(false))
        .on_press(msg)
        .into()
    };
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    if crate::chat_state::POPOUTS {
        items.push(item(
            Icon::PictureInPictureTwo,
            if in_window {
                "Show chat window"
            } else {
                "Open chat in new window"
            },
            Message::PopOut(c.url.clone()),
        ));
    }
    if c.unread > 0 {
        items.push(item(
            Icon::Check,
            "Mark as read",
            Message::MarkRead(c.url.clone()),
        ));
    }
    if draft {
        items.push(item(
            Icon::TrashTwo,
            "Discard draft",
            Message::DiscardDraft(c.url.clone()),
        ));
    }
    container(column(items).spacing(2))
        .padding(4)
        .style(theme::popover(1.0))
        .into()
}

fn lead_and_name<'a>(
    app: &'a App,
    m: &'a Main,
    c: &'a ChannelRow,
    availability: Option<&str>,
    selected: bool,
) -> (Element<'a, Message>, Element<'a, Message>) {
    let unread = c.unread > 0;
    let lead: Element<_> = match c.category() {
        ChannelCategory::Channel => container(icon(
            Icon::Hash,
            14.0,
            if unread {
                theme::t().foreground
            } else {
                theme::t().subtle
            },
        ))
        .center_x(20)
        .center_y(20)
        .into(),
        _ => {
            let other = c.members.iter().find(|x| x.user_id != m.self_id);
            let url = other.map_or("", |o| o.profile_url.as_str());
            match availability {
                Some(a) => avatar_with_status(&app.images, url, &c.title, a, 20.0, theme::t().card),
                None => avatar(&app.images, url, &c.title, 20.0),
            }
        }
    };
    let name = text(&c.title)
        .size(theme::TEXT)
        .font(if unread { theme::SEMIBOLD } else { theme::FONT })
        .color(if unread || selected {
            theme::t().foreground
        } else {
            theme::t().muted
        })
        .width(Length::Fill)
        .wrapping(text::Wrapping::None);
    (lead, name.into())
}

fn footer<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let me = m.office.me();
    let availability = me.map_or("", |p| p.availability.as_str());
    let name = me.map_or("You", |p| p.name.as_str());
    let status = button(
        row![
            avatar_with_status(
                &app.images,
                me.map_or("", |p| p.avatar_url.as_str()),
                name,
                availability,
                28.0,
                theme::t().card,
            ),
            column![
                text(name)
                    .size(theme::TEXT)
                    .font(theme::MEDIUM)
                    .wrapping(text::Wrapping::None),
                subtle(theme::availability_label(availability)),
            ]
            .spacing(0)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .style(theme::row(
        m.status_open() && m.status_anchor == Anchor::Sidebar,
    ))
    .on_press(Message::ToggleStatus(Anchor::Sidebar));
    container(
        row![
            status,
            crate::ui::widgets::icon_button(
                Icon::Settings,
                Some(Message::OpenSettings),
                "Settings"
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding(8)
    .into()
}

/// The status menu over the sidebar's footer; `t` is its entrance (0 → 1).
/// The status menu's message field: focused when the menu opens, so typing sets it at once.
pub const STATUS_INPUT: &str = "status-menu-message";

pub fn status_menu<'a>(app: &'a App, m: &'a Main, t: f32) -> Element<'a, Message> {
    let fade = |c: Color| theme::alpha(c, t);
    let me = m.office.me();
    let now = crate::status_note::availability(me.map_or("", |p| p.availability.as_str()));
    let set_message = me.map_or("", |p| p.status_message.as_str());
    let line = |s: &str, n: usize| crate::status_note::short(s, n).unwrap_or_default();
    let option = |a: Availability| {
        let current = a == now && me.is_some();
        // The message this status comes back with: the one typed for the current status.
        let message = if current {
            m.status_message.as_str()
        } else {
            m.status_messages.get(a)
        };
        let label = column![
            text(a.label())
                .size(theme::TEXT)
                .color(fade(theme::t().foreground))
        ]
        .push(
            crate::status_note::short(message, 34)
                .map(|s| text(s).size(theme::TEXT_XS).color(fade(theme::t().subtle))),
        )
        .width(Length::Fill);
        button(
            row![
                dot(
                    fade(theme::availability(a.as_str())),
                    8.0,
                    Color::TRANSPARENT
                ),
                label,
                if current {
                    Element::from(icon(Icon::ChevronRight, 14.0, fade(theme::t().subtle)))
                } else {
                    Space::new().width(14).into()
                },
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::row(current))
        .on_press(Message::SetStatus(a))
    };
    let typed = !m.status_message.trim().is_empty();
    let owner = crate::status_note::owner(
        me.map_or("", |p| p.availability.as_str()),
        me.is_some_and(|p| p.idle),
    );
    let kept = me.is_some()
        && crate::status_note::is_saved(&app.settings.saved_statuses, &m.status_message, owner);
    let input = row![
        text_input("What are you working on?", &m.status_message)
            .id(STATUS_INPUT)
            .on_input(Message::StatusNote)
            .on_submit(Message::StatusMenuSave)
            .size(theme::TEXT)
            .padding([7, 10])
            .style(theme::input),
        save_pin(
            kept,
            (typed && me.is_some() && !kept).then_some(Message::SaveCurrentStatus)
        ),
        tip(
            button(
                container(icon(
                    if m.status_saving && typed {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    14.0,
                    if typed {
                        theme::t().muted
                    } else {
                        theme::t().subtle
                    }
                ))
                .center_x(18)
                .center_y(28)
            )
            .padding(0)
            .style(theme::row(m.status_saving && typed))
            .on_press_maybe(typed.then_some(Message::ToggleSaveAs)),
            "Save as…",
            iced::widget::tooltip::Position::Bottom,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    let mut col = column![
        container(muted("Set a status").color(fade(theme::t().muted))).padding([4, 10]),
        container(input).padding([0, 4]),
    ]
    .spacing(2);
    if m.status_saving && typed {
        let choices = std::iter::once(None)
            .chain(Availability::ALL.map(Some))
            .fold(row![].spacing(6), |r, a| {
                r.push(availability_chip(a, false, t, Message::SaveStatus(a)))
            })
            .wrap()
            .vertical_spacing(6);
        col = col.push(
            container(
                column![subtle("Save as").color(fade(theme::t().subtle)), choices].spacing(6),
            )
            .padding([6, 8]),
        );
    }
    col = col.push(Space::new().height(4));
    for a in Availability::ALL {
        col = col.push(option(a));
    }
    let saved = &app.settings.saved_statuses;
    let folded = app.settings.saved_statuses_collapsed;
    col = col.push(hline()).push(
        button(
            row![
                text(if saved.is_empty() {
                    "Saved".to_string()
                } else {
                    format!("Saved · {}", saved.len())
                })
                .size(theme::TEXT_XS)
                .color(fade(theme::t().subtle))
                .width(Length::Fill),
                icon(
                    if folded {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    12.0,
                    fade(theme::t().subtle)
                ),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4, 10])
        .style(theme::row(false))
        .on_press(Message::ToggleSavedStatuses),
    );
    if !folded && saved.is_empty() {
        col = col.push(
            container(
                text("Type a message, then the pin to save it with this status.")
                    .size(theme::TEXT_XS)
                    .color(fade(theme::t().subtle)),
            )
            .padding([2, 10]),
        );
    }
    let mut rows = column![].spacing(2);
    for (i, s) in saved.iter().enumerate().filter(|_| !folded) {
        if let Some(e) = m.saved_edit.as_ref().filter(|e| e.index == i) {
            rows = rows.push(saved_edit_row(e, e.is_valid(saved), t));
            continue;
        }
        let mark: Element<'_, Message> = match s.availability {
            Some(a) => dot(
                fade(theme::availability(a.as_str())),
                7.0,
                Color::TRANSPARENT,
            ),
            None => icon(Icon::MessageSquareText, 12.0, fade(theme::t().subtle)).into(),
        };
        let dragged = m.saved_drag == Some(i);
        let current = dragged || (me.is_some() && s.is_current(now, set_message));
        let small = |glyph, hint, message| {
            tip(
                button(icon(glyph, 12.0, fade(theme::t().subtle)))
                    .padding(2)
                    .style(theme::ghost)
                    .on_press_maybe(m.saved_drag.is_none().then_some(message)),
                hint,
                iced::widget::tooltip::Position::Top,
            )
        };
        let handle = mouse_area(
            container(icon(Icon::GripVertical, 12.0, fade(theme::t().subtle)))
                .center_x(14)
                .center_y(24),
        )
        .interaction(if m.saved_drag.is_some() {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::Grab
        })
        .on_press(Message::SavedDragStart(i));
        let entry = button(
            row![
                container(mark).center_x(12),
                text(line(&s.message, 26))
                    .size(theme::TEXT_SM)
                    .color(fade(theme::t().foreground))
                    .width(Length::Fill),
                text(s.availability.map_or("", Availability::label))
                    .size(theme::TEXT_XS)
                    .color(fade(theme::t().subtle)),
                small(Icon::Pencil, "Rename", Message::EditSavedStatus(i)),
                small(Icon::X, "Remove", Message::RemoveSavedStatus(i)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(iced::Padding::from([4, 6]).left(4))
        .style(theme::row(current))
        .on_press_maybe(
            m.saved_drag
                .is_none()
                .then_some(Message::ApplySavedStatus(i)),
        );
        let line = mouse_area(row![handle, entry].spacing(2).align_y(Alignment::Center));
        rows = rows.push(if m.saved_drag.is_some() {
            line.interaction(mouse::Interaction::Grabbing)
                .on_enter(Message::SavedDragOver(i))
        } else {
            line
        });
    }
    // A long list scrolls instead of pushing the menu's top off the window.
    col = col.push(container(scrollable(rows).spacing(4)).max_height(SAVED_MAX_HEIGHT));
    col = col
        .push(hline())
        .push(
            button(crate::ui::widgets::icon_label(
                Icon::Repeat,
                "Switch space",
                fade(theme::t().muted),
            ))
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(false))
            .on_press(Message::SwitchSpace),
        )
        .push(
            button(crate::ui::widgets::icon_label(
                Icon::LogOut,
                "Sign out",
                fade(theme::t().muted),
            ))
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(false))
            .on_press(Message::SignOut),
        );
    container(col.width(theme::SIDEBAR_WIDTH + 40.0))
        .padding(6)
        .style(theme::popover(t))
        .into()
}

/// About seven saved statuses; more scroll.
const SAVED_MAX_HEIGHT: f32 = 220.0;

/// The rename field's id, focused when renaming starts.
pub const SAVED_EDIT_INPUT: &str = "saved-status-edit";

fn saved_edit_row(e: &crate::status_note::SavedEdit, valid: bool, t: f32) -> Element<'_, Message> {
    let choices = std::iter::once(None)
        .chain(Availability::ALL.map(Some))
        .fold(row![].spacing(6), |r, a| {
            r.push(availability_chip(
                a,
                e.availability == a,
                t,
                Message::SavedEditAvailability(a),
            ))
        })
        .wrap()
        .vertical_spacing(6);
    container(
        column![
            row![
                text_input("Status message", &e.message)
                    .id(SAVED_EDIT_INPUT)
                    .on_input(Message::SavedEditInput)
                    .on_submit(Message::SavedEditSave)
                    .size(theme::TEXT_SM)
                    .padding([5, 8])
                    .style(theme::input),
                crate::ui::widgets::icon_button(
                    Icon::Check,
                    valid.then_some(Message::SavedEditSave),
                    "Save"
                ),
                crate::ui::widgets::icon_button(Icon::X, Some(Message::SavedEditCancel), "Cancel"),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
            choices,
        ]
        .spacing(6),
    )
    .padding([4, 4])
    .into()
}

/// Saves the typed message with the status set now; lit once it is saved.
fn save_pin<'a>(kept: bool, on_press: Option<Message>) -> Element<'a, Message> {
    let color = if kept {
        theme::t().foreground
    } else if on_press.is_some() {
        theme::t().muted
    } else {
        theme::t().subtle
    };
    tip(
        button(
            container(icon(Icon::Pin, 16.0, color))
                .center_x(28)
                .center_y(28),
        )
        .padding(0)
        .style(theme::row(kept))
        .on_press_maybe(on_press),
        if kept {
            "Saved with this status"
        } else {
            "Save with this status"
        },
        iced::widget::tooltip::Position::Bottom,
    )
}

/// "Text only" or a status with its dot, as a small rounded choice.
fn availability_chip<'a>(
    a: Option<Availability>,
    selected: bool,
    t: f32,
    on_press: Message,
) -> Element<'a, Message> {
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    if let Some(a) = a {
        r = r.push(dot(
            theme::alpha(theme::availability(a.as_str()), t),
            7.0,
            Color::TRANSPARENT,
        ));
    }
    r = r.push(
        text(a.map_or("Text only", Availability::label))
            .size(theme::TEXT_SM)
            .color(theme::alpha(theme::t().foreground, t)),
    );
    button(r)
        .padding([4, 9])
        .style(theme::chip(selected))
        .on_press(on_press)
        .into()
}

/// The status message input a status shortcut opens, with the keyboard in it.
pub fn status_note_card<'a>(
    n: &'a crate::status_note::StatusNote,
    saved: &'a [crate::status_note::SavedStatus],
    set_message: &str,
) -> Element<'a, Message> {
    let a = n.availability;
    let kept = crate::status_note::is_saved(saved, &n.draft, a);
    let mut col = column![
        row![
            dot(theme::availability(a.as_str()), 8.0, Color::TRANSPARENT),
            text(format!("{} · status message", a.label()))
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![
            text_input("What are you working on?", &n.draft)
                .id(crate::status_note::INPUT)
                .on_input(Message::StatusNoteInput)
                .on_submit(Message::StatusNoteSave)
                .size(theme::TEXT)
                .padding([7, 10])
                .style(theme::input),
            save_pin(
                kept,
                (!kept && !n.draft.trim().is_empty()).then_some(Message::StatusNoteKeep),
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    ]
    .spacing(6)
    .width(300);
    let mut picks = column![].spacing(2);
    let mut any = false;
    for (k, s) in crate::status_note::picks(saved, a).enumerate() {
        any = true;
        let key = crate::status_note::PICK_MODIFIER
            .filter(|_| k < crate::status_note::PICK_KEYS)
            .map(|m| {
                text(format!("{m}{}", k + 1))
                    .size(theme::TEXT_XS)
                    .color(theme::t().subtle)
            });
        picks = picks.push(
            button(
                row![
                    text(crate::status_note::short(&s.message, 30).unwrap_or_default())
                        .size(theme::TEXT_SM)
                        .color(theme::t().foreground)
                        .width(Length::Fill),
                ]
                .push(key)
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::row(s.is_current(a, set_message)))
            .on_press(Message::StatusNotePick(k)),
        );
    }
    if any {
        // A long list scrolls instead of pushing the card's field off the window.
        col = col.push(container(scrollable(picks).spacing(4)).max_height(SAVED_MAX_HEIGHT));
    }
    col = col.push(subtle(match crate::status_note::PICK_MODIFIER {
        Some(m) => format!("Enter to set · {m}S to save · Esc to close"),
        None => "Enter to set · Esc to close".to_string(),
    }));
    container(col).padding(10).style(theme::popover(1.0)).into()
}

/// A search box: the lucide magnifier inside a T3-style input.
pub fn search_field<'a>(
    placeholder: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
) -> Element<'a, Message> {
    container(
        row![
            icon(Icon::Search, 14.0, theme::t().subtle),
            text_input(placeholder, value)
                .on_input(on_input)
                .size(theme::TEXT)
                .padding([7, 0])
                .style(theme::bare_input),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .style(|_| container::Style {
        background: Some(theme::tint(0.03).into()),
        border: iced::Border {
            color: theme::t().input,
            width: 1.0,
            radius: theme::RADIUS.into(),
        },
        ..container::Style::default()
    })
    .into()
}

#[cfg(test)]
mod tests {
    use kumo_core::chat::MemberRow;

    use super::*;

    fn dm(url: &str, kind: &str, members: &[&str]) -> ChannelRow {
        ChannelRow {
            url: url.into(),
            custom_type: kind.into(),
            raw_name: String::new(),
            title: url.into(),
            cover_url: String::new(),
            member_count: members.len() as u64,
            unread: 0,
            mentions: 0,
            frozen: false,
            last_message_id: 0,
            last_message_at: 0,
            last_message_text: String::new(),
            last_sender_name: String::new(),
            members: members
                .iter()
                .map(|id| MemberRow {
                    user_id: (*id).into(),
                    nickname: (*id).into(),
                    profile_url: String::new(),
                    is_online: false,
                })
                .collect(),
        }
    }

    fn urls(rows: &[&ChannelRow]) -> Vec<String> {
        rows.iter().map(|c| c.url.clone()).collect()
    }

    #[test]
    fn online_first_in_their_order_offline_after() {
        let rows = [
            dm("ann", "user", &["me", "ann"]),
            dm("bo", "user", &["me", "bo"]),
            dm("cy", "user", &["me", "cy"]),
            dm("dee", "user", &["me", "dee"]),
        ];
        let (on, off) = by_presence(rows.iter().collect(), "me", |id| id == "cy" || id == "ann");
        assert_eq!(urls(&on), ["ann", "cy"]);
        assert_eq!(urls(&off), ["bo", "dee"]);
    }

    #[test]
    fn a_group_is_online_when_anyone_else_is_and_your_notes_always_are() {
        let rows = [
            dm("group-on", "group_dms", &["me", "bo", "cy"]),
            dm("group-off", "group_dms", &["me", "bo", "dee"]),
            dm("notes", "user", &["me"]),
            dm("unknown", "user", &[]),
        ];
        // You being online does not make a group with others in it online.
        let (on, off) = by_presence(rows.iter().collect(), "me", |id| id == "cy" || id == "me");
        assert_eq!(urls(&on), ["group-on", "notes"]);
        assert_eq!(urls(&off), ["group-off", "unknown"]);
    }
}
