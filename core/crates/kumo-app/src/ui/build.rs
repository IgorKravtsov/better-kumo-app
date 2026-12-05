//! Build mode's panel (the official app's Build menu: Furniture and Rooms) and the card that
//! shows what interactive furniture holds.

use iced::widget::{
    Space, button, column, container, image, opaque, row, scrollable, text, text_input, toggler,
};
use iced::{Alignment, Element, Length};
use kumo_core::space::build::{CATEGORIES, StockFurniture};
use kumo_core::space::furniture::{self, Interaction};

use crate::app::{App, Main, Message};
use crate::build::{Msg, Tab, Tool, thumb};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::widgets::{icon_button, label, muted, subtle};

pub const WIDTH: f32 = 300.0;
const TILE: f32 = 82.0;

fn msg(m: Msg) -> Message {
    Message::Build(m)
}

fn thumbnail<'a>(app: &'a App, url: &str, title: &str) -> Element<'a, Message> {
    match app.images.get(url, thumb()) {
        Some(img) => image(img.handle.clone())
            .width(56)
            .height(56)
            .content_fit(iced::ContentFit::Contain)
            .into(),
        None => container(subtle(crate::ui::map::initials(title)))
            .center_x(56)
            .center_y(56)
            .into(),
    }
}

fn tile<'a>(
    app: &'a App,
    url: &str,
    title: &'a str,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        column![
            thumbnail(app, url, title),
            text(short(title, 14))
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

fn grid(tiles: Vec<Element<'_, Message>>) -> Element<'_, Message> {
    row(tiles).spacing(4).wrap().vertical_spacing(4).into()
}

fn section_title(s: &str) -> Element<'_, Message> {
    text(s)
        .size(theme::TEXT_XS)
        .font(theme::SEMIBOLD)
        .color(t().muted)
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

/// The panel on the left of the map while build mode is on.
pub fn panel<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let header = row![
        icon(Icon::Hammer, 16.0, t().foreground),
        text("Build").size(theme::TEXT).font(theme::SEMIBOLD),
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
        icon_button(Icon::X, Some(msg(Msg::Toggle)), "Done (E)"),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let tab = |title: &'a str, which: Tab| {
        button(text(title).size(theme::TEXT_SM).align_x(Alignment::Center))
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::segment(b.tab == which))
            .on_press(msg(Msg::Tab(which)))
    };
    // Rooms and walls are for Floor managers and above.
    let mut tabs = row![tab("Furniture", Tab::Furniture)].spacing(4);
    if kumo_core::space::build::can_build(m.office.my_role()) {
        tabs = tabs.push(tab("Rooms", Tab::Rooms));
    }

    let body: Element<_> = if b.loading {
        muted("Loading the catalog…").into()
    } else if let Some(e) = &b.error {
        column![
            text(format!("The catalog did not load: {e}"))
                .size(theme::TEXT_SM)
                .color(t().destructive),
            action(Icon::Repeat, "Try again", Some(msg(Msg::Toggle))),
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
        subtle("Saving…").into()
    } else {
        Space::new().into()
    };
    container(opaque(
        column![
            header,
            tabs,
            scrollable(body)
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

fn furniture_tab<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let mut col = column![].spacing(10);
    if let Some(Tool::Place { stock, .. }) = &b.tool {
        let title = b.stock(stock).map_or("the item", |s| s.title.as_str());
        col = col.push(
            column![
                text(format!("Click the Floor to place {title}."))
                    .size(theme::TEXT_SM)
                    .color(t().foreground),
                row![
                    action(Icon::RotateCcw, "Left", Some(msg(Msg::Rotate(-1)))),
                    action(Icon::RotateCw, "Right", Some(msg(Msg::Rotate(1)))),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(4),
            ]
            .spacing(6),
        );
    } else if let Some(f) = b
        .selected
        .as_deref()
        .and_then(|id| m.office.map.furniture_by_id(id))
    {
        let turns = f.allowed_rotations.len() > 1;
        col = col.push(
            column![
                label(if f.title.is_empty() {
                    "Furniture"
                } else {
                    &f.title
                }),
                row![
                    action(Icon::RotateCcw, "Left", turns.then(|| msg(Msg::Rotate(-1)))),
                    action(Icon::RotateCw, "Right", turns.then(|| msg(Msg::Rotate(1)))),
                ]
                .spacing(4),
                row![
                    action(Icon::Copy, "Duplicate", Some(msg(Msg::Duplicate))),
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
                subtle("Drag it on the map to move it."),
            ]
            .spacing(6),
        );
    } else {
        col = col.push(subtle(
            "Pick an item, then click the Floor. Click furniture to select it; drag it to move it.",
        ));
    }
    let chip = |title: &'a str, value: Option<String>| {
        let selected = b.category == value;
        button(text(title).size(theme::TEXT_XS))
            .padding([3, 8])
            .style(theme::segment(selected))
            .on_press(msg(Msg::Category(value)))
            .into()
    };
    let mut chips: Vec<Element<_>> = vec![chip("All", None)];
    for (key, title) in CATEGORIES {
        if b.furniture.iter().any(|s| s.category == key) {
            chips.push(chip(title, Some(key.to_string())));
        }
    }
    col = col
        .push(
            text_input("Search furniture", &b.query)
                .on_input(|q| msg(Msg::Query(q)))
                .padding([6, 10])
                .size(theme::TEXT_SM)
                .style(theme::input),
        )
        .push(row(chips).spacing(4).wrap().vertical_spacing(4));
    let shown = b.shown();
    if shown.is_empty() {
        col = col.push(muted("Nothing found."));
    }
    let in_hand = match &b.tool {
        Some(Tool::Place { stock, .. }) => Some(stock.as_str()),
        _ => None,
    };
    let tiles = shown
        .into_iter()
        .take(240)
        .map(|s: &StockFurniture| {
            tile(
                app,
                &s.thumbnail_url,
                &s.title,
                in_hand == Some(s.id.as_str()),
                msg(Msg::Pick(Tool::Place {
                    stock: s.id.clone(),
                    rotation: s.allowed_rotations.first().copied().unwrap_or(0),
                })),
            )
        })
        .collect();
    col.push(grid(tiles)).into()
}

fn rooms_tab<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let b = &m.build;
    let mut col = column![].spacing(10);
    match &b.tool {
        Some(Tool::Room { .. }) => {
            col = col.push(
                row![
                    text("Click the Floor to add the room.").size(theme::TEXT_SM),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        Some(Tool::Wall { .. }) => {
            col = col.push(
                row![
                    text("Click a wall to put it there.").size(theme::TEXT_SM),
                    action(Icon::X, "Cancel", Some(msg(Msg::DropTool))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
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
                section_title("ROOM"),
                text_input("Room name", &f.name)
                    .on_input(|s| msg(Msg::ZoneName(s)))
                    .on_submit(msg(Msg::SaveZone))
                    .padding([6, 10])
                    .size(theme::TEXT_SM)
                    .style(theme::input),
                row![
                    kind("Office", "office"),
                    kind("Conference room", "conferenceRoom")
                ]
                .spacing(4),
                row![
                    text("Mute on enter")
                        .size(theme::TEXT_SM)
                        .width(Length::Fill),
                    toggler(f.mute_on_enter)
                        .size(18)
                        .style(theme::toggle)
                        .on_toggle(|v| msg(Msg::ZoneMute(v))),
                ]
                .align_y(Alignment::Center),
                button(text("Save").size(theme::TEXT_SM))
                    .padding([5, 12])
                    .style(theme::primary)
                    .on_press_maybe(dirty.then(|| msg(Msg::SaveZone))),
                row![
                    text("Also delete its furniture")
                        .size(theme::TEXT_SM)
                        .width(Length::Fill),
                    toggler(f.delete_furniture)
                        .size(18)
                        .style(theme::toggle)
                        .on_toggle(|v| msg(Msg::ZoneDeleteFurniture(v))),
                ]
                .align_y(Alignment::Center),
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
        col = col.push(subtle(
            "Click a room to rename it or change its settings. Drag a room to move it; drag its corner to resize it.",
        ));
    }
    let Some(c) = &b.catalogs else {
        return col.into();
    };
    let tool = b.tool.as_ref();
    col = col.push(section_title("ADD A ROOM"));
    col = col.push(grid(
        c.zones
            .iter()
            .map(|z| {
                let t = Tool::Room {
                    template: z.id.clone(),
                };
                tile(
                    app,
                    &z.thumbnail_url,
                    &z.title,
                    tool == Some(&t),
                    msg(Msg::Pick(t)),
                )
            })
            .collect(),
    ));
    col = col.push(section_title("WALLS AND DOORS"));
    if c.walls.is_empty() {
        col = col.push(muted("No walls in this catalog."));
    }
    let mut walls: Vec<_> = c.walls.iter().collect();
    walls.sort_by_key(|w| !w.door);
    col.push(grid(
        walls
            .into_iter()
            .map(|w| {
                let t = Tool::Wall {
                    stock: w.id.clone(),
                };
                tile(
                    app,
                    &w.thumbnail_url,
                    &w.title,
                    tool == Some(&t),
                    msg(Msg::Pick(t)),
                )
            })
            .collect(),
    ))
    .into()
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
            text(title)
                .size(theme::TEXT)
                .font(theme::SEMIBOLD)
                .width(Length::Fill),
            icon_button(Icon::X, Some(msg(Msg::CloseShown)), "Close"),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(10);
    if s.pushed {
        col = col.push(subtle("Opened for everyone nearby"));
    }
    match furniture::interaction(f) {
        Interaction::Text { text: body } => {
            col = col.push(
                container(text(body).size(theme::TEXT).color(t().foreground))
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
                None => muted("Loading the picture…").into(),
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
                .push(
                    text(url)
                        .size(theme::TEXT_SM)
                        .color(t().muted)
                        .wrapping(text::Wrapping::Glyph),
                )
                .push(actions);
        }
        Interaction::Kiosk { tutorial } => {
            col = col.push(muted(if tutorial.is_empty() {
                "A kiosk: it walks newcomers through Kumospace in the official app.".to_string()
            } else {
                format!(
                    "A kiosk with the \"{tutorial}\" tutorial: it walks newcomers through Kumospace in the official app. Only hosts see it."
                )
            }));
        }
        _ => {
            col = col.push(muted("Kumo cannot show this one."));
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
        text(title).size(theme::TEXT).font(theme::SEMIBOLD),
        label("What should happen when this Furniture is clicked?"),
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
            .push(label("Who should hear this sound effect when played?"))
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
