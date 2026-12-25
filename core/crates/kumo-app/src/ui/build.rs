//! Build mode's panel (the official app's Build menu: Furniture and Rooms) and the card that
//! shows what interactive furniture holds.

use iced::widget::{
    Space, button, column, container, image, mouse_area, opaque, row, scrollable, stack, text,
    text_input, toggler,
};
use iced::{Alignment, Color, Element, Length};
use kumo_core::space::build::{
    self as core_build, Badge, CATEGORIES, Entry, StockFurniture, VariantGroup, VariantKind,
};
use kumo_core::space::furniture::{self, Interaction};

use crate::app::{App, Main, Message};
use crate::build::{MAX_TILES, Msg, Section, Tab, Tool, thumb};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::widgets::{icon_button, sel, selectable, tinted, tip};

/// The web client's drawer is 328 px wide.
pub const WIDTH: f32 = 328.0;
/// Two tiles a row.
const TILE: f32 = 138.0;
const THUMB_SIDE: f32 = 88.0;

fn msg(m: Msg) -> Message {
    Message::Build(m)
}

fn thumbnail<'a>(app: &'a App, url: &str, title: &str) -> Element<'a, Message> {
    match app.images.get(url, thumb()) {
        Some(img) => image(img.handle.clone())
            .width(THUMB_SIDE)
            .height(THUMB_SIDE)
            .content_fit(iced::ContentFit::Contain)
            .into(),
        None => container(
            text(crate::ui::map::initials(title))
                .size(theme::TEXT_XS)
                .color(t().subtle),
        )
        .center_x(THUMB_SIDE)
        .center_y(THUMB_SIDE)
        .into(),
    }
}

fn badge_icon(b: Badge) -> Icon {
    match b {
        Badge::Drink => Icon::GlassWater,
        Badge::Music => Icon::Music,
        Badge::Action => Icon::Zap,
    }
}

// `selected` and `new` depend on the section the tile is in, which only the caller knows.
#[allow(clippy::too_many_arguments)]
fn tile<'a>(
    app: &'a App,
    stock: &'a StockFurniture,
    shown: &'a StockFurniture,
    group: Option<&'a VariantGroup>,
    selected: bool,
    new: bool,
    on_press: Message,
    b: &'a crate::build::Build,
) -> Element<'a, Message> {
    let mut badges = row![].spacing(4).align_y(Alignment::Center);
    if let Some(kind) = core_build::badge(&stock.behavior) {
        badges = badges.push(
            container(icon(badge_icon(kind), 12.0, t().on_primary))
                .padding(3)
                .style(|_| container::Style {
                    background: Some(t().primary.into()),
                    border: iced::border::rounded(8),
                    ..container::Style::default()
                }),
        );
    }
    badges = badges.push(Space::new().width(Length::Fill));
    if new {
        badges = badges.push(
            container(
                text("NEW")
                    .size(10)
                    .font(theme::SEMIBOLD)
                    .color(t().on_primary),
            )
            .padding([1, 5])
            .style(|_| container::Style {
                background: Some(t().primary.into()),
                border: iced::border::rounded(8),
                ..container::Style::default()
            }),
        );
    }
    let picture = stack![
        container(thumbnail(app, &shown.thumbnail_url, &shown.title)).center_x(Length::Fill),
        container(badges).width(Length::Fill).padding(2),
    ];
    let title = text(short(&stock.title, 22))
        .size(theme::TEXT_XS)
        .color(t().muted)
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .wrapping(text::Wrapping::None);
    let card = button(
        column![picture, title]
            .spacing(4)
            .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(6)
    .style(theme::row(selected))
    .on_press(on_press);
    let mut col = column![card].spacing(4).align_x(Alignment::Center);
    if let Some(g) = group {
        col = col.push(dots(g, &shown.id, b));
    }
    let (w, h) = stock.footprint(0);
    let mut hint = format!("{}\n{} × {} px", stock.title, w.round(), h.round());
    if let Some(g) = group {
        let names: Vec<&str> = g
            .variants
            .iter()
            .map(|v| v.name.as_str())
            .filter(|n| !n.is_empty())
            .collect();
        if !names.is_empty() {
            hint.push('\n');
            hint.push_str(&names.join(", "));
        }
    }
    if stock.allowed_rotations.len() > 1 {
        hint.push_str("\nR turns it while you place it");
    }
    container(tip(col, hint, iced::widget::tooltip::Position::Bottom))
        .width(TILE)
        .into()
}

/// A click only recolours the tile; it swaps the item in hand when that item is of this group.
fn dots<'a>(g: &'a VariantGroup, shown: &str, b: &'a crate::build::Build) -> Element<'a, Message> {
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    for v in &g.variants {
        if b.stock(&v.stock_id).is_none() {
            continue;
        }
        let selected = v.stock_id == shown;
        let colors: Vec<Color> = v
            .colors
            .iter()
            .filter_map(|h| core_build::hex_color(h))
            .map(|[r, g, b]| Color::from_rgb8(r, g, b))
            .collect();
        let dot: Element<_> = match (g.kind, colors.as_slice()) {
            (VariantKind::Color, [one]) => swatch(*one, *one, selected),
            (VariantKind::Color, [a, b, ..]) => swatch(*a, *b, selected),
            _ => {
                let c = if selected {
                    t().foreground
                } else {
                    t().background
                };
                swatch(c, c, selected)
            }
        };
        let hover = Some((g.id.clone(), v.stock_id.clone()));
        r = r.push(tip(
            mouse_area(dot)
                .on_press(msg(Msg::TileVariant(g.id.clone(), v.stock_id.clone())))
                .on_enter(msg(Msg::TileHover(hover)))
                .on_exit(msg(Msg::TileHover(None)))
                .interaction(iced::mouse::Interaction::Pointer),
            v.name.as_str(),
            iced::widget::tooltip::Position::Top,
        ));
    }
    r.into()
}

fn swatch<'a>(a: Color, b: Color, selected: bool) -> Element<'a, Message> {
    let fill = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
        .add_stop(0.0, a)
        .add_stop(0.5, a)
        .add_stop(0.5, b)
        .add_stop(1.0, b);
    let inner = container(Space::new())
        .width(12)
        .height(12)
        .style(move |_| container::Style {
            background: Some(iced::Background::Gradient(fill.into())),
            border: iced::border::rounded(6),
            ..container::Style::default()
        });
    container(inner)
        .width(18)
        .height(18)
        .padding(2)
        .style(move |_| container::Style {
            border: iced::Border {
                color: if selected { t().foreground } else { t().subtle },
                width: if selected { 2.0 } else { 1.0 },
                radius: 9.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn grid(tiles: Vec<Element<'_, Message>>) -> Element<'_, Message> {
    row(tiles).spacing(6).wrap().vertical_spacing(10).into()
}

fn section_header<'a>(
    b: &crate::build::Build,
    s: Section,
    title: &'a str,
    count: usize,
    new: usize,
) -> Element<'a, Message> {
    let open = b.is_open(s);
    let mut r = row![
        icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            14.0,
            t().muted
        ),
        text(title).size(theme::TEXT_SM).font(theme::SEMIBOLD),
        text(count.to_string())
            .size(theme::TEXT_XS)
            .color(t().subtle),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if new > 0 {
        r = r.push(
            container(text(format!("{new} new")).size(10).color(t().on_primary))
                .padding([1, 6])
                .style(|_| container::Style {
                    background: Some(t().primary.into()),
                    border: iced::border::rounded(8),
                    ..container::Style::default()
                }),
        );
    }
    button(r)
        .width(Length::Fill)
        .padding([6, 4])
        .style(theme::ghost)
        .on_press(msg(Msg::Section(s)))
        .into()
}

fn action<'a>(glyph: Icon, title: &'a str, on_press: Option<Message>) -> Element<'a, Message> {
    button(
        row![
            icon(glyph, 14.0, t().foreground),
            text(title).size(theme::TEXT_SM)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([5, 9])
    .style(theme::outline)
    .on_press_maybe(on_press)
    .into()
}

fn check<'a>(title: &'a str, on: bool, to: fn(bool) -> Msg) -> Element<'a, Message> {
    row![
        text(title).size(theme::TEXT_SM).width(Length::Fill),
        toggler(on)
            .size(18)
            .style(theme::toggle)
            .on_toggle(move |v| msg(to(v))),
    ]
    .align_y(Alignment::Center)
    .into()
}

pub fn panel<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let prefs = &app.settings.build;
    let can_build = core_build::can_build(m.office.my_role());
    let header = row![
        button(
            row![
                icon(Icon::Hammer, 16.0, t().foreground),
                sel::heading("Customize", theme::TEXT),
                icon(
                    if b.menu {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    14.0,
                    t().muted
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
        )
        .padding([4, 6])
        .style(theme::ghost)
        .on_press(msg(Msg::Menu)),
        Space::new().width(Length::Fill),
        icon_button(
            Icon::UndoTwo,
            (b.history.can_undo() && b.pending == 0).then(|| msg(Msg::Undo)),
            "Undo (Z)"
        ),
        icon_button(
            Icon::RedoTwo,
            (b.history.can_redo() && b.pending == 0).then(|| msg(Msg::Redo)),
            "Redo (Y)"
        ),
        icon_button(
            Icon::ArrowLeftRight,
            Some(msg(Msg::Side)),
            if prefs.right {
                "Move the panel to the left"
            } else {
                "Move the panel to the right"
            }
        ),
        icon_button(Icon::X, Some(msg(Msg::Toggle)), "Done (E)"),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    let mut top = column![header].spacing(8);
    if b.menu {
        let mut menu = column![
            check("Snap Furniture to grid", prefs.snap, Msg::Snap),
            check("Show grid overlay", prefs.grid, Msg::Grid),
        ]
        .spacing(8);
        if can_build {
            menu = menu.push(check(
                "Move Furniture with Room",
                prefs.move_with_room,
                Msg::MoveWithRoom,
            ));
        }
        top = top.push(
            container(menu)
                .padding(10)
                .width(Length::Fill)
                .style(theme::card),
        );
    }
    let tab = |title: &'a str, which: Tab| {
        button(text(title).size(theme::TEXT_SM).align_x(Alignment::Center))
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::segment(b.tab == which))
            .on_press(msg(Msg::Tab(which)))
    };
    let mut tabs = row![tab("Furniture", Tab::Furniture)].spacing(4);
    if can_build {
        tabs = tabs.push(tab("Rooms", Tab::Rooms));
    }
    top = top.push(tabs);

    let body: Element<_> = if b.loading {
        sel::muted("Loading the catalog…").into()
    } else if let Some(e) = &b.error {
        column![
            selectable(
                format!("The catalog did not load: {e}"),
                theme::TEXT_SM,
                t().destructive,
            ),
            action(Icon::Repeat, "Try again", Some(msg(Msg::Retry))),
        ]
        .spacing(8)
        .into()
    } else {
        match b.tab {
            Tab::Furniture => furniture_tab(app, m),
            Tab::Rooms => rooms_tab(app, m),
        }
    };
    let busy: Element<_> = if b.pending > 0 {
        sel::subtle("Saving…").into()
    } else {
        Space::new().into()
    };
    container(opaque(
        column![
            top,
            scrollable(container(body).padding(iced::Padding {
                right: 10.0,
                ..iced::Padding::ZERO
            }))
            .height(Length::Fill)
            .style(theme::scrollbar),
            busy
        ]
        .spacing(10),
    ))
    .width(WIDTH)
    .height(Length::Fill)
    .padding(12)
    .style(theme::popover(1.0))
    .into()
}

fn status<'a>(m: &'a Main) -> Option<Element<'a, Message>> {
    let b = &m.build;
    if let Some(Tool::Place { stock, .. }) = &b.tool {
        let title = b.stock(stock).map_or("the item", |s| s.title.as_str());
        let turns = b
            .stock(stock)
            .is_some_and(|s| s.allowed_rotations.len() > 1);
        return Some(
            column![
                selectable(
                    format!("Click the Floor to place {title}."),
                    theme::TEXT_SM,
                    t().foreground,
                ),
                sel::subtle("R turns it · Shift+click places another · Esc puts it back"),
                row![
                    action(Icon::RotateCcw, "Left", turns.then(|| msg(Msg::Rotate(-1)))),
                    action(Icon::RotateCw, "Right", turns.then(|| msg(Msg::Rotate(1)))),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(4),
            ]
            .spacing(6)
            .into(),
        );
    }
    let f = b
        .selected
        .as_deref()
        .and_then(|id| m.office.map.furniture_by_id(id))?;
    let turns = f.allowed_rotations.len() > 1;
    Some(
        column![
            sel::label(if f.title.is_empty() {
                "Furniture"
            } else {
                &f.title
            }),
            row![
                action(Icon::RotateCcw, "Left", turns.then(|| msg(Msg::Rotate(-1)))),
                action(Icon::RotateCw, "Right", turns.then(|| msg(Msg::Rotate(1)))),
                action(Icon::Copy, "Duplicate", Some(msg(Msg::Duplicate))),
            ]
            .spacing(4),
            row![
                button(
                    row![
                        icon(Icon::TrashTwo, 14.0, t().destructive),
                        text("Delete").size(theme::TEXT_SM)
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::ghost_danger)
                .on_press(msg(Msg::Delete)),
            ]
            .spacing(4),
            sel::subtle(if cfg!(target_os = "macos") {
                "R turns it · arrows move it (Shift: by 20) · ⌘D duplicates · Delete removes"
            } else {
                "R turns it · arrows move it (Shift: by 20) · Ctrl+D duplicates · Delete removes"
            }),
        ]
        .spacing(6)
        .into(),
    )
}

fn entry_tile<'a>(
    app: &'a App,
    m: &'a Main,
    e: Entry,
    new_after: Option<i64>,
) -> Option<Element<'a, Message>> {
    let b = &m.build;
    let in_hand = match &b.tool {
        Some(Tool::Place { stock, .. }) => Some(stock.as_str()),
        _ => None,
    };
    // Only a group's own tile has colour dots: elsewhere (Recent, search) each colour is a
    // tile of its own.
    let (stock, group) = match e {
        Entry::Item(i) => (&b.furniture[i], None),
        Entry::Group(i) => {
            let g = &b.groups[i];
            (b.tile_stock(g)?, Some(g))
        }
    };
    let shown = match (&b.tile_hover, group) {
        (Some((gid, sid)), Some(g)) if *gid == g.id => b.stock(sid).unwrap_or(stock),
        _ => stock,
    };
    let selected = in_hand.is_some_and(|h| h == stock.id || group.is_some_and(|g| g.has(h)));
    let new = new_after.is_some_and(|after| stock.released_at.unwrap_or(0) > after);
    Some(tile(
        app,
        stock,
        shown,
        group,
        selected,
        new,
        msg(Msg::Pick(Tool::Place {
            stock: stock.id.clone(),
            rotation: stock.allowed_rotations.first().copied().unwrap_or(0),
        })),
        b,
    ))
}

fn furniture_tab<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let prefs = &app.settings.build;
    let mut col = column![].spacing(8);
    match status(m) {
        Some(s) => col = col.push(s),
        None => {
            col = col.push(sel::subtle(
                "Click an object to select it, then click on the Floor to place it. Hover furniture on the map to turn, layer, recolour or remove it; drag it to move it.",
            ))
        }
    }
    let mut search = column![crate::ui::undoable::keep_keys(
        text_input("Search Furniture", &b.query)
            .on_input(|q| msg(Msg::Query(q)))
            .on_submit(msg(Msg::AddChip(b.query.clone())))
            .padding([6, 10])
            .size(theme::TEXT_SM)
            .style(theme::input),
    )]
    .spacing(6);
    if !b.chips.is_empty() {
        search = search.push(
            row(b.chips.iter().enumerate().map(|(i, c)| {
                button(
                    row![
                        text(c.as_str()).size(theme::TEXT_XS),
                        icon(Icon::X, 10.0, t().muted)
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([3, 8])
                .style(theme::chip(true))
                .on_press(msg(Msg::RemoveChip(i)))
                .into()
            }))
            .spacing(4)
            .wrap()
            .vertical_spacing(4),
        );
    }
    let offered = b.suggestions();
    if !offered.is_empty() {
        search = search.push(
            row(offered.into_iter().map(|w| {
                button(text(w.clone()).size(theme::TEXT_XS))
                    .padding([3, 8])
                    .style(theme::chip(false))
                    .on_press(msg(Msg::AddChip(w)))
                    .into()
            }))
            .spacing(4)
            .wrap()
            .vertical_spacing(4),
        );
    }
    col = col.push(search);
    if b.searching() {
        let found = b.found();
        col = col.push(
            text(format!("Search results ({})", found.len()))
                .size(theme::TEXT_SM)
                .font(theme::SEMIBOLD),
        );
        if found.is_empty() {
            col = col.push(sel::muted("No results found"));
        }
        let tiles = found
            .into_iter()
            .take(MAX_TILES)
            .filter_map(|s| {
                let i = *b.index.get(&s.id)?;
                entry_tile(app, m, Entry::Item(i), None)
            })
            .collect();
        return col.push(grid(tiles)).into();
    }
    let recent: Vec<usize> = prefs
        .recent
        .iter()
        .filter_map(|id| b.index.get(id).copied())
        .collect();
    if !recent.is_empty() {
        col = col.push(section_header(
            b,
            Section::Recent,
            "Recent",
            recent.len(),
            0,
        ));
        if b.is_open(Section::Recent) {
            let n = recent.len();
            col = col.push(grid(
                recent
                    .into_iter()
                    .take(b.shown(Section::Recent))
                    .filter_map(|i| entry_tile(app, m, Entry::Item(i), None))
                    .collect(),
            ));
            col = col.push(show_all(b, Section::Recent, n));
        }
    }
    let latest = b.latest();
    if !latest.is_empty() {
        let unseen = latest
            .iter()
            .filter(|s| s.released_at.unwrap_or(0) > prefs.seen_new)
            .count();
        col = col.push(section_header(
            b,
            Section::Latest,
            "Latest Arrivals",
            latest.len(),
            unseen,
        ));
        if b.is_open(Section::Latest) {
            col = col.push(grid(
                latest
                    .iter()
                    .take(b.shown(Section::Latest))
                    .filter_map(|s| {
                        let i = *b.index.get(&s.id)?;
                        entry_tile(app, m, Entry::Item(i), Some(prefs.seen_new))
                    })
                    .collect(),
            ));
            col = col.push(show_all(b, Section::Latest, latest.len()));
        }
    }
    for (key, title) in CATEGORIES {
        let entries = b.section(key);
        if entries.is_empty() {
            continue;
        }
        let s = Section::Category(key);
        col = col.push(section_header(b, s, title, entries.len(), 0));
        if b.is_open(s) {
            let n = entries.len();
            col = col.push(grid(
                entries
                    .iter()
                    .take(b.shown(s))
                    .filter_map(|e| entry_tile(app, m, *e, None))
                    .collect(),
            ));
            col = col.push(show_all(b, s, n));
        }
    }
    col.into()
}

fn show_all<'a>(b: &crate::build::Build, s: Section, total: usize) -> Element<'a, Message> {
    if total <= b.shown(s) {
        return Space::new().into();
    }
    button(text(format!("Show all ({total})")).size(theme::TEXT_SM))
        .padding([5, 9])
        .style(theme::outline)
        .on_press(msg(Msg::ShowAll(s)))
        .into()
}

fn simple_tile<'a>(
    app: &'a App,
    url: &str,
    title: &'a str,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        column![
            container(thumbnail(app, url, title)).center_x(Length::Fill),
            text(short(title, 22))
                .size(theme::TEXT_XS)
                .color(t().muted)
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(4)
        .align_x(Alignment::Center),
    )
    .width(TILE)
    .padding(6)
    .style(theme::row(selected))
    .on_press(on_press)
    .into()
}

fn rooms_tab<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let mut col = column![].spacing(8);
    match &b.tool {
        Some(Tool::Room { .. }) => {
            col = col.push(
                column![
                    tinted("Click the Floor to add the room.", theme::TEXT_SM, None),
                    sel::subtle("R turns it · Shift+click adds another · Esc puts it back"),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(6),
            );
        }
        Some(Tool::Wall { .. }) => {
            col = col.push(
                row![
                    tinted("Click a wall to put it there.", theme::TEXT_SM, None),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        Some(Tool::Flooring { .. }) => {
            col = col.push(
                column![
                    tinted(
                        "Click a room to lay it there, or the Floor outside rooms.",
                        theme::TEXT_SM,
                        None
                    ),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(6),
            );
        }
        _ => {}
    }
    if let Some(z) = b
        .selected_zone
        .as_deref()
        .and_then(|id| m.office.map.zones.get(id))
    {
        let f = &b.form;
        let kind = |title: &'a str, value: &'static str| {
            button(text(title).size(theme::TEXT_SM).align_x(Alignment::Center))
                .width(Length::Fill)
                .padding([5, 8])
                .style(theme::segment(f.kind == value))
                .on_press(msg(Msg::ZoneKind(value.into())))
        };
        let dirty =
            f.name.trim() != z.name || f.kind != z.kind || f.mute_on_enter != z.mute_on_enter;
        col = col.push(
            column![
                text("Room").size(theme::TEXT_SM).font(theme::SEMIBOLD),
                crate::ui::undoable::keep_keys(
                    text_input("Room name", &f.name)
                        .on_input(|s| msg(Msg::ZoneName(s)))
                        .on_submit(msg(Msg::SaveZone))
                        .padding([6, 10])
                        .size(theme::TEXT_SM)
                        .style(theme::input)
                ),
                row![
                    kind("Office", "office"),
                    kind("Conference room", "conferenceRoom")
                ]
                .spacing(4),
                check("Mute on enter", f.mute_on_enter, Msg::ZoneMute),
                button(text("Save").size(theme::TEXT_SM))
                    .padding([5, 12])
                    .style(theme::primary)
                    .on_press_maybe(dirty.then(|| msg(Msg::SaveZone))),
                check(
                    "Also delete its furniture",
                    f.delete_furniture,
                    Msg::ZoneDeleteFurniture
                ),
                button(
                    row![
                        icon(Icon::TrashTwo, 14.0, t().destructive),
                        text("Delete the room").size(theme::TEXT_SM)
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .style(theme::ghost_danger)
                .on_press(msg(Msg::DeleteZone)),
            ]
            .spacing(8),
        );
    } else {
        col = col.push(sel::subtle(
            "Click a room to rename it or change its settings. Drag a room to move it; drag its corner to resize it.",
        ));
    }
    let Some(c) = &b.catalogs else {
        return col.into();
    };
    let tool = b.tool.as_ref();
    col = col.push(section_header(
        b,
        Section::Floorings,
        "Flooring",
        c.floorings.len(),
        0,
    ));
    if b.is_open(Section::Floorings) {
        col = col.push(grid(
            c.floorings
                .iter()
                .map(|f| {
                    let t = Tool::Flooring {
                        stock: f.id.clone(),
                    };
                    simple_tile(
                        app,
                        &f.thumbnail_url,
                        &f.title,
                        tool == Some(&t),
                        msg(Msg::Pick(t)),
                    )
                })
                .collect(),
        ));
    }
    col = col.push(section_header(b, Section::Rooms, "Rooms", c.zones.len(), 0));
    if b.is_open(Section::Rooms) {
        col = col.push(grid(
            c.zones
                .iter()
                .map(|z| {
                    let held =
                        matches!(tool, Some(Tool::Room { template, .. }) if *template == z.id);
                    simple_tile(
                        app,
                        &z.thumbnail_url,
                        &z.title,
                        held,
                        msg(Msg::Pick(Tool::Room {
                            template: z.id.clone(),
                            orientation: z.orientations()[0],
                        })),
                    )
                })
                .collect(),
        ));
    }
    col = col.push(section_header(b, Section::Walls, "Walls", c.walls.len(), 0));
    if b.is_open(Section::Walls) {
        if c.walls.is_empty() {
            col = col.push(sel::muted("No walls in this catalog."));
        }
        let mut walls: Vec<_> = c.walls.iter().collect();
        walls.sort_by_key(|w| !w.door);
        col = col.push(grid(
            walls
                .into_iter()
                .map(|w| {
                    let t = Tool::Wall {
                        stock: w.id.clone(),
                    };
                    simple_tile(
                        app,
                        &w.thumbnail_url,
                        &w.title,
                        tool == Some(&t),
                        msg(Msg::Pick(t)),
                    )
                })
                .collect(),
        ));
    }
    col.into()
}

/// The card that shows a picture, text, a link or a kiosk's tutorial from furniture.
pub fn shown<'a>(app: &'a App, m: &'a Main) -> Option<Element<'a, Message>> {
    let s = m.shown.as_ref()?;
    let f = m.office.map.furniture_by_id(&s.id)?;
    let title = if f.title.is_empty() {
        "Furniture"
    } else {
        f.title.as_str()
    };
    let mut col = column![
        row![
            sel::heading(title, theme::TEXT).width(Length::Fill),
            icon_button(Icon::X, Some(msg(Msg::CloseShown)), "Close"),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(10);
    if s.pushed {
        col = col.push(sel::subtle("Opened for everyone nearby"));
    }
    match furniture::interaction(f) {
        Interaction::Text { text: body } => {
            col = col.push(
                container(selectable(body, theme::TEXT, t().foreground))
                    .padding(12)
                    .width(Length::Fill)
                    .style(theme::card),
            );
        }
        Interaction::Image { url } => {
            col = col.push(match app.images.get(&url, crate::build::PICTURE) {
                Some(img) => Element::from(
                    image(img.handle.clone())
                        .width(Length::Fill)
                        .content_fit(iced::ContentFit::Contain),
                ),
                None => sel::muted("Loading the picture…").into(),
            });
        }
        Interaction::Link { url } => {
            let mut actions = row![action(
                Icon::Link,
                "Open in the browser",
                Some(msg(Msg::OpenLink(url.clone())))
            )]
            .spacing(4);
            if furniture::can_push(f) && !s.pushed {
                actions = actions.push(action(
                    Icon::Users,
                    "Open for everyone nearby",
                    Some(msg(Msg::Push(f.id.clone()))),
                ));
            }
            col = col
                .push(selectable(url, theme::TEXT_SM, t().muted).wrapping(text::Wrapping::Glyph))
                .push(actions);
        }
        Interaction::Kiosk { tutorial } => {
            col = col.push(sel::muted(if tutorial.is_empty() {
                "A kiosk: it walks newcomers through Kumospace in the official app.".to_string()
            } else {
                format!(
                    "A kiosk with the \"{tutorial}\" tutorial: it walks newcomers through Kumospace in the official app. Only hosts see it."
                )
            }));
        }
        _ => {
            col = col.push(sel::muted("Kumo cannot show this one."));
        }
    }
    Some(
        container(opaque(col))
            .width(420)
            .max_height(560)
            .padding(14)
            .style(theme::popover(1.0))
            .into(),
    )
}

/// A sound effect's settings (a right-click on it), as the web client asks them: what a click
/// does, and, when it plays the sound, who hears it.
pub fn sound_settings(m: &Main) -> Option<Element<'_, Message>> {
    let (id, s) = m.build.sound.as_ref()?;
    let f = m.office.map.furniture_by_id(id)?;
    let title = if f.title.is_empty() {
        "Sound effect"
    } else {
        f.title.as_str()
    };
    let choice = |glyph: Option<Icon>, label: &'static str, selected: bool, on: Msg| {
        let mut content = row![].spacing(8).align_y(Alignment::Center);
        if let Some(glyph) = glyph {
            content = content.push(icon(glyph, 14.0, t().foreground));
        }
        button(content.push(text(label).size(theme::TEXT_SM)))
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::segment(selected))
            .on_press(msg(on))
    };
    let mut col = column![
        sel::heading(title, theme::TEXT),
        sel::label("What should happen when this Furniture is clicked?"),
        column(furniture::SOUND_ACTIONS.iter().map(|(value, name)| {
            choice(
                None,
                name,
                s.action == *value,
                Msg::SoundAction((*value).into()),
            )
            .into()
        }))
        .spacing(4),
    ]
    .spacing(10);
    if s.action == "playSound" {
        col = col
            .push(sel::label("Who should hear this sound effect when played?"))
            .push(
                column(furniture::SOUND_RANGES.iter().map(|(value, name)| {
                    let glyph = if *value == "room" {
                        Icon::Layers
                    } else {
                        Icon::Users
                    };
                    choice(
                        Some(glyph),
                        name,
                        s.audio_range == *value,
                        Msg::SoundRange((*value).into()),
                    )
                    .into()
                }))
                .spacing(4),
            );
    }
    col = col.push(
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(theme::TEXT_SM))
                .padding([5, 12])
                .style(theme::outline)
                .on_press(msg(Msg::CloseSound)),
            button(text("Save").size(theme::TEXT_SM))
                .padding([5, 12])
                .style(theme::primary)
                .on_press(msg(Msg::SaveSound)),
        ]
        .spacing(8),
    );
    Some(
        container(opaque(col))
            .width(360)
            .padding(16)
            .style(theme::popover(1.0))
            .into(),
    )
}

/// A catalog title cut to fit under its thumbnail.
fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}
