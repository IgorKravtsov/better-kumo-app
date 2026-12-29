//! The Office: the Floor full-bleed with the official app's controls floating over it — the
//! call dock at the bottom centre, Chat at the bottom left, view controls down the top right —
//! drawn in T3 Code's style, and a people panel that slides in from the right.

use std::collections::BTreeMap;

use iced::widget::{
    Canvas, Space, button, column, container, float, mouse_area, opaque, row, scrollable, stack,
    text, text_input, tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding, Vector, alignment, color};
use kumo_core::calendar::MeetingTarget;
use kumo_core::space::Person;
use kumo_core::ws::AccessDecision;

use crate::anim;
use crate::app::{
    Anchor, App, DeviceMenu, Main, MapMenu, Message, PasswordPrompt, Prompt, PromptChoice,
    PromptKind, SettingKey,
};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::map::{FloorView, Layer, MapEvent};
use crate::ui::sidebar::{search_field, status_menu};
use crate::ui::widgets::{
    avatar_with_status, badge, clock, dot, label, muted, sel, selectable, subtle, tinted, tip,
    vline,
};

/// The official app's status banner (`SpacePage`, 2026-12-02): a 60 px bar across the top
/// while you are away or focusing, "You've been away since 3:45" with "Return to available".
pub fn status_banner(m: &Main) -> Element<'_, Message> {
    let Some(b) = m.status_banner else {
        return Space::new().into();
    };
    let fg = if b.away { theme::INK } else { Color::WHITE };
    let word = if b.away { "away" } else { "focusing" };
    let mut spans = vec![
        iced::widget::text::Span::new("You\u{2019}ve been ".to_string()),
        iced::widget::text::Span::new(word.to_string()).font(theme::SEMIBOLD),
    ];
    if let Some(since) = b.since.filter(|ms| *ms > 0) {
        spans.push(iced::widget::text::Span::new(" since ".to_string()));
        spans.push(iced::widget::text::Span::new(clock(since)).font(theme::SEMIBOLD));
    }
    let selection = theme::alpha(t().primary, 0.35);
    let line = iced_selection::text::Rich::<'_, (), Message>::with_spans(spans)
        .size(theme::TEXT)
        .style(move |_| iced_selection::text::Style {
            color: None,
            selection,
        });
    let back = tip(
        button(
            text("Return to available")
                .size(theme::TEXT)
                .font(theme::MEDIUM),
        )
        .padding([7, 14])
        .style(theme::banner_button)
        .on_press(Message::QuickStatus {
            availability: kumo_core::ws::Availability::Available,
            note: false,
        }),
        "Set status to available (3)",
        tooltip::Position::Bottom,
    );
    container(
        row![
            icon(if b.away { Icon::Coffee } else { Icon::VolumeX }, 20.0, fg),
            line.width(Length::Fill),
            back,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(60)
    .padding([8, 24])
    .align_y(alignment::Vertical::Center)
    .style(theme::status_banner(b.away))
    .into()
}

/// Narrower maps get an icon-only dock.
const COMPACT_BELOW: f32 = 860.0;

/// Where the dock may start: right of the Chat button (14 margin, 70 card, 8 gap).
const CHAT_BUTTON_EDGE: f32 = 92.0;

/// The dock's height: icons only, or icons over labels.
fn dock_height(compact: bool) -> f32 {
    if compact { 46.0 } else { 62.0 }
}

/// The bottom margin of what sits just above the dock (its 14 margin, then 8 apart).
fn above_dock_bottom(compact: bool) -> f32 {
    14.0 + dock_height(compact) + 8.0
}

/// How many of Present, Record, Gallery and Pop-out fit in the dock beside the Chat button;
/// the first six items always show. Below the compact width each item is 40 wide.
fn dock_extras(compact: bool, width: f32) -> usize {
    if !compact {
        return 4;
    }
    let room = width - CHAT_BUTTON_EDGE - 14.0;
    let base = 6.0 + 6.0 * 40.0 + 5.0 * 2.0;
    (((room - base) / 42.0).floor().max(0.0) as usize).min(4)
}

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let t = anim::progress(&m.people_panel, crate::frame_clock::now());
    let map =
        iced::widget::responsive(move |size| map_view(app, m, size.width < COMPACT_BELOW, size));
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
    view_button_tip(glyph, msg, hint, selected, tooltip::Position::Left)
}

fn view_button_tip<'a>(
    glyph: Icon,
    msg: Option<Message>,
    hint: &'a str,
    selected: bool,
    position: tooltip::Position,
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
        position,
    )
}

/// A card over the map. Its text stays plain: a press on it goes through to the Floor.
fn card<'a>(content: impl Into<Element<'a, Message>>) -> container::Container<'a, Message> {
    container(content).padding(3).style(theme::floating)
}

/// A dock item: an icon over a label, like the official app's call bar.
#[allow(clippy::too_many_arguments)]
/// Why a call button does nothing yet, or `None` when it works.
pub(super) fn call_hint(app: &App) -> Option<&'static str> {
    use kumo_core::call::CallPhase;
    if !crate::calls::AVAILABLE {
        return Some(if crate::calls::JOINS {
            "Sound and video are not in this version of Kumo yet"
        } else {
            "This build of Kumo has no calls"
        });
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

pub(super) fn mic_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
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

/// As the official app's call bar: an arrow on hover opens the device menu.
fn with_devices<'a>(
    app: &'a App,
    m: &'a Main,
    item: Element<'a, Message>,
    menu: DeviceMenu,
    compact: bool,
) -> Element<'a, Message> {
    // The browser lists no devices; a call not joined yet has none to switch.
    if cfg!(target_arch = "wasm32") || call_hint(app).is_some() {
        return item;
    }
    let open = m.device_menu == Some(menu);
    let button = button(icon(Icon::ChevronUp, 10.0, t().foreground))
        .padding(2)
        .style(theme::floating_button(open))
        .on_press(Message::ToggleDeviceMenu(menu));
    // `hover` shows the compact item's own tooltip over any of the arrow's.
    let arrow: Element<_> = if compact {
        button.into()
    } else {
        tip(
            button,
            match menu {
                DeviceMenu::Camera => "Choose a camera",
                DeviceMenu::Mic => "Choose a microphone",
            },
            tooltip::Position::Top,
        )
    };
    let arrow = container(arrow)
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Right);
    if open {
        stack![item, arrow].into()
    } else {
        iced::widget::hover(item, arrow)
    }
}

fn device_menu(app: &App, menu: DeviceMenu) -> Element<'_, Message> {
    let camera = menu == DeviceMenu::Camera;
    let (title, names, none) = if camera {
        ("Camera", &app.cameras, "No camera found")
    } else {
        ("Microphone", &app.audio_devices.0, "No microphone found")
    };
    let chosen = if camera {
        app.backend
            .calls
            .camera_in_use()
            .or_else(|| app.settings.camera_device.clone())
    } else {
        app.settings.mic_device.clone()
    };
    let current = in_use(names, chosen.as_deref(), camera);
    let mut list = column![
        row![
            text(title)
                .size(theme::TEXT)
                .font(theme::SEMIBOLD)
                .width(Length::Fill),
            button(icon(Icon::X, 14.0, t().muted))
                .padding(4)
                .style(theme::floating_button(false))
                .on_press(Message::CloseMenus),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(2)
    .width(320);
    if names.is_empty() {
        let words = if app.devices_reading == Some(menu) {
            "Looking for devices…"
        } else {
            none
        };
        list = list.push(container(subtle(words)).padding([7, 10]));
    }
    for name in names {
        let on = current == Some(name.as_str());
        let check: Element<_> = if on {
            icon(Icon::Check, 14.0, t().primary).into()
        } else {
            Space::new().width(14).into()
        };
        let pick = if camera {
            Message::CameraDevice(name.clone())
        } else {
            Message::MicDevice(name.clone())
        };
        list = list.push(
            button(
                row![
                    check,
                    text(name.as_str())
                        .size(theme::TEXT_SM)
                        .wrapping(text::Wrapping::None)
                        .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::row(on))
            .on_press(pick),
        );
    }
    opaque(
        container(scrollable(list).spacing(4))
            .padding(8)
            .max_height(420)
            .style(theme::popover(1.0)),
    )
}

/// Nothing chosen (or it is gone): a camera falls back to the first, the system's microphone is
/// not known.
fn in_use<'a>(names: &'a [String], chosen: Option<&str>, camera: bool) -> Option<&'a str> {
    names
        .iter()
        .find(|n| Some(n.as_str()) == chosen)
        .or(names.first().filter(|_| camera))
        .map(String::as_str)
}

/// Present's picker: a screen or a window, as the official desktop app offers them.
fn share_picker<'a>(sources: &'a [crate::calls::ShareSource]) -> Element<'a, Message> {
    let choice = |glyph: Icon, title: String, msg: Message| -> Element<'a, Message> {
        button(
            row![
                icon(glyph, 14.0, t().muted),
                text(title)
                    .size(theme::TEXT_SM)
                    .wrapping(text::Wrapping::None)
                    .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::row(false))
        .on_press(msg)
        .into()
    };
    let mut list = column![
        row![
            text("Share your screen")
                .size(theme::TEXT)
                .font(theme::SEMIBOLD)
                .width(Length::Fill),
            button(icon(Icon::X, 14.0, t().muted))
                .padding(4)
                .style(theme::floating_button(false))
                .on_press(Message::CloseSharePicker),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(2)
    .width(320);
    let screens: Vec<_> = sources.iter().filter(|s| !s.window).collect();
    let windows: Vec<_> = sources.iter().filter(|s| s.window).collect();
    if cfg!(target_os = "macos") || screens.is_empty() {
        list = list.push(choice(
            Icon::Monitor,
            if cfg!(target_os = "macos") {
                "Choose with macOS…".into()
            } else {
                "Your screen".into()
            },
            Message::ShareScreen(None),
        ));
    }
    if !screens.is_empty() {
        list = list.push(subtle("Screens"));
        for s in screens {
            list = list.push(choice(
                Icon::Monitor,
                s.title.clone(),
                Message::ShareScreen(Some(s.clone())),
            ));
        }
    }
    if !windows.is_empty() {
        list = list.push(subtle("Windows"));
        for s in windows {
            list = list.push(choice(
                Icon::PanelRight,
                s.title.clone(),
                Message::ShareScreen(Some(s.clone())),
            ));
        }
    }
    opaque(
        container(scrollable(list).spacing(4))
            .padding(8)
            .max_height(420)
            .style(theme::popover(1.0)),
    )
}

/// A Broadcast or presentation on now, when Kumo does not show it ("Watch Broadcasts" off,
/// hidden by others' privacy, the browser, no Agora channel): its window (`ui::broadcast`) does
/// otherwise.
fn broadcast_banner<'a>(app: &'a App, m: &'a Main) -> Option<Element<'a, Message>> {
    if m.broadcast.visible() {
        return None;
    }
    let b = m.office.broadcasts.first()?;
    let name = m
        .office
        .people
        .get(&b.host_id)
        .map_or("Someone", |p| p.name.as_str());
    let what = match b.kind {
        kumo_core::space::BroadcastKind::Camera => "Broadcasting now",
        kumo_core::space::BroadcastKind::Screen => "Presenting now",
    };
    Some(
        card(
            row![
                icon(Icon::Presentation, 14.0, t().primary),
                text(format!("{what}: {name}"))
                    .size(theme::TEXT_SM)
                    .font(theme::MEDIUM),
                subtle(
                    if crate::calls::AVAILABLE && !app.settings.watch_broadcasts {
                        "turn on Watch Broadcasts in Settings to see it"
                    } else if app.privacy_hidden.broadcasts {
                        "hidden while your status is Away or Focusing"
                    } else {
                        "watch it in the Kumospace app"
                    }
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([7, 12])
        .into(),
    )
}

pub(super) fn camera_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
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

/// The official app's Picture-in-Picture: the call in a small window above other windows.
fn pop_out_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
    let hint = call_hint(app);
    dock_item(
        Icon::PictureInPictureTwo,
        "Pop-out",
        if hint.is_none() {
            t().foreground
        } else {
            t().subtle
        },
        hint.is_none().then_some(Message::TogglePip),
        app.pip.is_some(),
        hint.or(Some("The call in a small window above the others")),
        compact,
    )
}

fn gallery_item<'a>(app: &'a App, m: &'a Main, compact: bool) -> Element<'a, Message> {
    let hint = call_hint(app);
    dock_item(
        Icon::LayoutGrid,
        "Gallery",
        if hint.is_none() {
            t().foreground
        } else {
            t().subtle
        },
        hint.is_none().then_some(Message::ToggleGallery),
        m.gallery,
        hint,
        compact,
    )
}

/// The pinned people or the rest.
struct GalleryGroup<'a> {
    tiles: Vec<&'a kumo_core::call::CallTile>,
    cols: usize,
    tile: iced::Size,
}

fn gallery_groups<'a>(app: &'a App, m: &'a Main, size: iced::Size) -> Vec<GalleryGroup<'a>> {
    let in_call = app.call.tiles.iter().filter(|t| t.in_call);
    let ordered = m.present.order(in_call, |t| t.key.as_str());
    let (pinned, rest): (Vec<_>, Vec<_>) = ordered
        .into_iter()
        .partition(|t| m.present.is_pinned(&t.key));
    let area = gallery_area(size);
    let (big, small) = match (pinned.is_empty(), rest.is_empty()) {
        (false, false) => (
            iced::Size::new(area.width, area.height * 0.7),
            iced::Size::new(area.width, area.height * 0.3 - GALLERY_GAP),
        ),
        (false, true) => (area, iced::Size::ZERO),
        _ => (iced::Size::ZERO, area),
    };
    [(pinned, big), (rest, small)]
        .into_iter()
        .filter(|(group, _)| !group.is_empty())
        .map(|(tiles, room)| {
            let (cols, tile) = gallery_fit(tiles.len(), room);
            GalleryGroup { tiles, cols, tile }
        })
        .collect()
}

fn gallery_area(size: iced::Size) -> iced::Size {
    iced::Size::new(
        (size.width - 2.0 * GALLERY_PAD).max(0.0),
        (size.height - GALLERY_TOP - GALLERY_BOTTOM).max(0.0),
    )
}

/// Each tile's rectangle for bands of `(tiles, cols, picture size)`, mirroring [`gallery`]'s layout.
fn gallery_rects(groups: &[(usize, usize, iced::Size)], size: iced::Size) -> Vec<iced::Rectangle> {
    let outer =
        |t: iced::Size| iced::Size::new(t.width + TILE_CHROME.width, t.height + TILE_CHROME.height);
    let rows = |n: usize, cols: usize| n.div_ceil(cols.max(1));
    let height = groups
        .iter()
        .map(|&(n, cols, t)| rows(n, cols) as f32 * (outer(t).height + GALLERY_GAP))
        .sum::<f32>()
        - GALLERY_GAP;
    let area = gallery_area(size);
    // iced top-aligns content taller than its container instead of centring it.
    let mut y = GALLERY_TOP + ((area.height - height) / 2.0).max(0.0);
    let mut rects = Vec::new();
    for &(n, cols, t) in groups {
        let o = outer(t);
        let cols = cols.max(1);
        for start in (0..n).step_by(cols) {
            let k = cols.min(n - start);
            let width = k as f32 * (o.width + GALLERY_GAP) - GALLERY_GAP;
            let mut x = GALLERY_PAD + (area.width - width) / 2.0;
            for _ in 0..k {
                rects.push(iced::Rectangle::new(iced::Point::new(x, y), o));
                x += o.width + GALLERY_GAP;
            }
            y += o.height + GALLERY_GAP;
        }
    }
    rects
}

fn gallery_rect(app: &App, m: &Main, size: iced::Size, key: &str) -> Option<iced::Rectangle> {
    let groups = gallery_groups(app, m, size);
    let shape: Vec<_> = groups
        .iter()
        .map(|g| (g.tiles.len(), g.cols, g.tile))
        .collect();
    let keys = groups
        .iter()
        .flat_map(|g| g.tiles.iter().map(|t| t.key.as_str()));
    keys.zip(gallery_rects(&shape, size))
        .find(|(k, _)| *k == key)
        .map(|(_, r)| r)
}

fn gallery<'a>(app: &'a App, m: &'a Main, size: iced::Size) -> Element<'a, Message> {
    let mut body = column![].spacing(GALLERY_GAP).align_x(Alignment::Center);
    for group in gallery_groups(app, m, size) {
        let rows = group.tiles.chunks(group.cols).map(|line| {
            iced::widget::row(line.iter().map(|t| {
                if t.is_local {
                    let open = m.map_menu == Some(MapMenu::OwnReactions);
                    let react = (m.own_tile_hovered || open).then(|| own_react_button(m));
                    mouse_area(gallery_tile(app, m, t, group.tile, react))
                        .on_press(Message::Map(MapEvent::Person(t.key.clone())))
                        .on_enter(Message::OwnTileHover(true))
                        .on_exit(Message::OwnTileHover(false))
                        .into()
                } else {
                    let tile = mouse_area(gallery_tile(app, m, t, group.tile, None))
                        .on_press(Message::Map(MapEvent::Person(t.key.clone())));
                    // An exit can arrive after the next tile's enter, so it names its tile; a
                    // reflow moves another person under a still-hovered tile, sending no enter.
                    let key = t.key.clone();
                    tile.on_enter(Message::Map(MapEvent::Hover(Some(t.key.clone()))))
                        .on_move(move |_| Message::Map(MapEvent::Hover(Some(key.clone()))))
                        .on_exit(Message::Map(MapEvent::Unhover(t.key.clone())))
                        .into()
                }
            }))
            .spacing(GALLERY_GAP)
            .into()
        });
        body = body.push(column(rows).spacing(GALLERY_GAP).align_x(Alignment::Center));
    }
    opaque(
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: GALLERY_TOP,
                bottom: GALLERY_BOTTOM,
                left: GALLERY_PAD,
                right: GALLERY_PAD,
            })
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(theme::map_bg),
    )
}

/// Room for the controls and prompts above and the dock below.
const GALLERY_TOP: f32 = 64.0;
const GALLERY_BOTTOM: f32 = 96.0;
const GALLERY_PAD: f32 = 24.0;
const GALLERY_GAP: f32 = 10.0;
/// Tiles narrower than this have no Pin, to keep room for the name.
const NARROW_TILE: f32 = 160.0;
pub(crate) const TILE_CHROME: iced::Size = iced::Size::new(12.0, 12.0 + 6.0 + 24.0);

/// The reactions button on your own tile or beside your map avatar.
fn own_react_button<'a>(m: &Main) -> Element<'a, Message> {
    let open = m.map_menu == Some(MapMenu::OwnReactions);
    // On its own card, to stand out on a camera picture or a light floor.
    tip(
        container(
            button(
                container(icon(Icon::Smile, 18.0, t().foreground))
                    .center_x(REACT_SIDE - 4.0)
                    .center_y(REACT_SIDE - 4.0),
            )
            .padding(0)
            .style(theme::floating_button(open))
            .on_press(Message::ToggleMapMenu(MapMenu::OwnReactions)),
        )
        .padding(2)
        .style(theme::popover(1.0)),
        "React",
        tooltip::Position::Bottom,
    )
}

/// The side of the reactions button with its card.
const REACT_SIDE: f32 = 36.0;
/// From the avatar's edge to the map's reactions button.
const REACT_GAP: f32 = 6.0;

/// The map's reactions button, just right of your avatar (below its status badge).
fn map_react_button<'a>(m: &'a Main, view: iced::Size) -> Option<Element<'a, Message>> {
    let me = m.office.map.me()?;
    if m.map_card.as_deref() == Some(me.id.as_str()) {
        return None;
    }
    let at = m.camera.to_screen(view, *m.positions.get(&me.id)?);
    let hit = crate::ui::map::avatar_hit_side(m.camera.zoom) / 2.0;
    let d = crate::ui::map::avatar_side(m.camera.zoom) / 2.0;
    let button = iced::Point::new(at.x + d + REACT_GAP, at.y - 4.0);
    if button.x < 0.0
        || button.y < 0.0
        || button.x + REACT_SIDE > view.width
        || button.y + REACT_SIDE > view.height - 88.0
    {
        return None;
    }
    // Meets the avatar's right edge along its whole height, so no pointer move between the two finds
    // neither; the padding has no interaction, so the canvas still sees the avatar under it.
    let left = (at.x + hit - 4.0).max(0.0);
    let top = (at.y - hit).clamp(0.0, button.y);
    let pad = Padding {
        left: button.x - left,
        top: button.y - top,
        bottom: ((at.y + hit).min(view.height) - (button.y + REACT_SIDE)).max(0.0),
        right: 0.0,
    };
    Some(
        container(
            mouse_area(container(own_react_button(m)).padding(pad))
                .on_enter(Message::OwnReactHover(true))
                .on_exit(Message::OwnReactHover(false)),
        )
        .padding(Padding {
            left,
            top,
            ..Padding::ZERO
        })
        .into(),
    )
}

/// The picker beside your own tile or avatar, or inside the tile's corner when neither side
/// has room.
fn own_reactions<'a>(
    app: &'a App,
    m: &'a Main,
    view: iced::Size,
    gallery_on: bool,
) -> Option<Element<'a, Message>> {
    let iced::Size {
        width: w,
        height: h,
    } = crate::ui::reactions::menu_size();
    let r = if gallery_on {
        let key = &app.call.tiles.iter().find(|t| t.is_local)?.key;
        gallery_rect(app, m, view, key)?
    } else {
        let me = m.office.map.me()?;
        let at = m.camera.to_screen(view, *m.positions.get(&me.id)?);
        let d = crate::ui::map::avatar_side(m.camera.zoom);
        iced::Rectangle::new(
            iced::Point::new(at.x - d / 2.0, at.y - d / 2.0),
            iced::Size::new(d + REACT_GAP + REACT_SIDE, d),
        )
    };
    let (right, left) = (r.x + r.width + 8.0, r.x - 8.0 - w);
    let (left, top) = if right + w + 12.0 <= view.width {
        (right, r.y)
    } else if left >= 12.0 {
        (left, r.y)
    } else {
        (r.x + r.width - w - 8.0, r.y + 52.0)
    };
    let left = left.clamp(12.0, (view.width - w - 12.0).max(12.0));
    let top = top.clamp(12.0, (view.height - h - 12.0).max(12.0));
    Some(
        container(opaque(crate::ui::reactions::menu(m)))
            .padding(Padding {
                left,
                top,
                ..Padding::ZERO
            })
            .into(),
    )
}

fn gallery_fit(n: usize, room: iced::Size) -> (usize, iced::Size) {
    let mut best = (1, iced::Size::ZERO);
    for cols in 1..=n.max(1) {
        let rows = n.div_ceil(cols);
        let w = (room.width - GALLERY_GAP * (cols - 1) as f32) / cols as f32 - TILE_CHROME.width;
        let h = (room.height - GALLERY_GAP * (rows - 1) as f32) / rows as f32 - TILE_CHROME.height;
        let w = w.min(h * 4.0 / 3.0).max(0.0);
        if w > best.1.width {
            best = (cols, iced::Size::new(w, w * 3.0 / 4.0));
        }
    }
    best
}

/// A red dot, and "REC" where there is room: this person started a recording.
pub(crate) fn recording_tag<'a>(wide: bool) -> Element<'a, Message> {
    let dot =
        container(Space::new().width(8).height(8)).style(|_: &iced::Theme| container::Style {
            background: Some(t().destructive.into()),
            border: iced::Border {
                radius: 4.0.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        });
    let tag: Element<_> = if wide {
        row![
            dot,
            text("REC")
                .size(theme::TEXT_SM)
                .font(theme::SEMIBOLD)
                .color(t().destructive)
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        dot.into()
    };
    crate::ui::widgets::tip(
        tag,
        "Started a recording",
        iced::widget::tooltip::Position::Top,
    )
}

/// A call tile; `react` is your own tile's reactions button, put beside the raised hand.
pub(crate) fn gallery_tile<'a>(
    app: &'a App,
    m: &'a Main,
    tile: &'a kumo_core::call::CallTile,
    size: iced::Size,
    react: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let (w, h) = (size.width, size.height);
    let pinned = m.present.is_pinned(&tile.key);
    let picture: Element<_> = match m.videos.get(&tile.key) {
        Some(video) => iced::widget::image(video.clone())
            .width(w)
            .height(h)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(8)
            .into(),
        None => container(crate::ui::widgets::avatar(
            &app.images,
            &tile.avatar,
            &tile.name,
            (h * 0.4).clamp(32.0, 160.0),
        ))
        .center_x(w)
        .center_y(h)
        .into(),
    };
    let mic = icon(
        if tile.mic_on { Icon::Mic } else { Icon::MicOff },
        14.0,
        if tile.mic_on {
            t().foreground
        } else {
            t().destructive
        },
    );
    let pin = crate::ui::widgets::icon_button(
        if pinned { Icon::PinOff } else { Icon::Pin },
        Some(crate::present::Msg::TogglePin(tile.key.clone()).into()),
        if pinned { "Unpin" } else { "Pin" },
    );
    let mut name = row![
        mic,
        text(&tile.name)
            .size(theme::TEXT_SM)
            .wrapping(text::Wrapping::None)
            .width(Length::Fill)
    ]
    .spacing(6)
    .height(24)
    .align_y(Alignment::Center);
    if app.recording.contains(&tile.key) {
        name = name.push(recording_tag(w >= NARROW_TILE));
    }
    if tile.has_screen && !tile.is_local {
        name = name.push(crate::ui::widgets::icon_button(
            Icon::Presentation,
            Some(crate::present::Msg::View(tile.key.clone()).into()),
            "View their screen",
        ));
    }
    if w >= NARROW_TILE {
        name = name.push(pin);
    }
    let speaking = tile.speaking;
    let card = container(column![picture, name].spacing(6).width(w))
        .padding(6)
        .style(move |_: &iced::Theme| container::Style {
            background: Some(t().card.into()),
            border: iced::Border {
                color: if speaking {
                    Color::from_rgb(0.18, 0.75, 0.38)
                } else {
                    t().border
                },
                width: if speaking { 2.0 } else { 1.0 },
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });
    let avatar = m.office.map.avatars.get(&tile.key);
    let mut layers = stack![card];
    if let Some(emoji) = avatar.and_then(|a| a.emoji.as_deref()) {
        let size = (h * 0.2).clamp(16.0, 36.0);
        layers = layers.push(container(text(emoji).size(size).font(theme::EMOJI)).padding(8));
    }
    // Unlike the map's single badge, a tile shows a hand also when away or deafened.
    let hand = avatar
        .is_some_and(|a| a.hand_raised)
        .then(|| hand_badge((h * 0.16).clamp(20.0, 32.0)));
    if react.is_some() || hand.is_some() {
        let corner = row![]
            .push(react)
            .push(hand)
            .spacing(6)
            .align_y(Alignment::Center);
        layers = layers.push(
            container(corner)
                .width(Length::Fill)
                .padding(12)
                .align_x(alignment::Horizontal::Right),
        );
    }
    layers.into()
}

/// The map's hand badge.
fn hand_badge<'a>(side: f32) -> Element<'a, Message> {
    let (bg, fg) = crate::ui::map::HAND_BADGE;
    tip(
        container(icon(Icon::Hand, side * 0.56, fg))
            .center_x(side)
            .center_y(side)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(bg.into()),
                border: iced::Border {
                    color: Color::WHITE,
                    width: 2.0,
                    radius: (side / 2.0).into(),
                },
                ..container::Style::default()
            }),
        "Hand raised",
        tooltip::Position::Bottom,
    )
}

fn present_item<'a>(app: &'a App, compact: bool) -> Element<'a, Message> {
    use crate::ui::present::CallReady;
    let ready = crate::ui::present::call_ready(app);
    if ready == CallReady::Off {
        // Calls are off: Present offers to join the call.
        return dock_item(
            Icon::Presentation,
            "Present",
            t().foreground,
            Some(crate::present::Msg::OfferJoin.into()),
            false,
            Some("Join the call to present"),
            compact,
        );
    }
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

pub(super) fn dock_item<'a>(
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

fn map_view<'a>(
    app: &'a App,
    m: &'a Main,
    compact: bool,
    view_size: iced::Size,
) -> Element<'a, Message> {
    let map = &m.office.map;
    if map.current_floor().is_none() || !m.floor_ready {
        let msg = if m.office.connected {
            "Loading the floor…"
        } else {
            "Connecting to the office…"
        };
        return stack![
            container(sel::muted(msg))
                .center(Length::Fill)
                .style(theme::map_bg),
            chat_button(m),
        ]
        .into();
    }
    m.map_view.set(view_size);
    let role = m.office.my_role();
    let host = kumo_core::admin::is_admin(role) || role == Some("floorManager");
    let can_customize = kumo_core::space::build::can_customize(role);
    let layer = |layer: Layer| -> Element<'a, MapEvent> {
        let view = FloorView {
            map,
            images: &app.images,
            videos: &m.videos,
            speaking: &app.speaking,
            people: &m.office.people,
            mic_off: &app.mic_off,
            presenting: &app.presenting,
            recording: &app.recording,
            viewing: m.present.viewing.as_ref().map(|v| v.presenter.as_str()),
            camera: m.camera,
            floor_cache: &m.floor_cache,
            overhead_cache: &m.overhead_cache,
            positions: &m.positions,
            selected: m.selected_person.as_deref(),
            show_names: app.settings.show_names,
            show_rooms: app.settings.show_rooms,
            walk_target: m.walk_target.map(|(p, at)| (p, at.elapsed().as_secs_f32())),
            sips: &m.sips,
            double_click_to_walk: app.settings.double_click_to_walk,
            layer,
            animate: app.focused(),
            host,
            build: m.build.on.then(|| crate::ui::map::BuildView {
                tab: m.build.tab,
                selected: m.build.selected.as_deref(),
                selected_zone: m.build.selected_zone.as_deref(),
                tool: m.build.tool.is_some(),
                wall_tool: matches!(m.build.tool, Some(crate::build::Tool::Wall { .. })),
                ghost: m.build.ghost(),
                locked: crate::build::locked_rooms(m),
                editing: crate::build::editing(m),
                snap: app.settings.build.snap,
                grid: app.settings.build.grid,
                can_build: kumo_core::space::build::can_build(m.office.my_role()),
                catalog: &m.build.furniture,
                groups: &m.build.groups,
                demo_at: m.build.demo_at.map(|(x, y)| iced::Point::new(x, y)),
                demo_menu: m.build.demo_menu.as_deref(),
                hovered: m.build.hovered.as_deref(),
            }),
        };
        // The labels are drawn person by person, the one in front over the one behind.
        if layer == Layer::Labels {
            crate::ui::layered::Layered::new(view).into()
        } else {
            Canvas::new(view)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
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
                subtle(format!(
                    "{} online",
                    m.office.people.values().filter(|p| !p.pending).count()
                ))
            } else {
                text("Connecting…").size(theme::TEXT_XS).color(t().mention)
            },
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([7, 12]);
    let mut top_left = column![].spacing(8);
    if app.settings.show_place || !m.office.connected {
        top_left = top_left.push(place);
    }
    if let Some(banner) = broadcast_banner(app, m) {
        top_left = top_left.push(banner);
    }
    if let Some(chip) = follow_chip(m) {
        top_left = top_left.push(chip);
    }

    // Top right: view controls, one column, as in the official app.
    let people_open = m.people_panel.value();
    let floors_open = m.map_menu == Some(MapMenu::Floors);
    let inbox_open = m.map_menu == Some(MapMenu::Notifications);
    let mut bell = stack![card(view_button(
        Icon::Bell,
        Some(Message::ToggleMapMenu(MapMenu::Notifications)),
        "Notifications",
        inbox_open,
    ))];
    let unread = m.inbox.unread();
    if unread > 0 {
        // In the bell's own box, not a `float`: an overlay would show through a full-window
        // presentation or a dialog.
        bell = bell.push(
            container(badge(unread as u64, true))
                .width(Length::Fixed(38.0))
                .align_x(alignment::Horizontal::Right),
        );
    }
    let mut controls = column![bell].spacing(8).align_x(Alignment::End);
    if map.floors.len() > 1 {
        // The open list sits on the left, where the hint would cover it.
        controls = controls.push(card(view_button_tip(
            Icon::Layers,
            Some(Message::ToggleMapMenu(MapMenu::Floors)),
            "Floors",
            floors_open,
            if floors_open {
                tooltip::Position::Bottom
            } else {
                tooltip::Position::Left
            },
        )));
    }
    if let Some((zone, _)) = map.my_door() {
        let (glyph, hint) = if zone.open {
            (Icon::DoorOpen, "Close the Door (O)")
        } else {
            (Icon::DoorClosed, "Open the Door (O)")
        };
        controls = controls.push(card(view_button(
            glyph,
            Some(Message::ToggleMyDoor),
            hint,
            !zone.open,
        )));
    }
    // Every member, as in the official app; what they may change is `build::Editing`'s.
    if can_customize {
        controls = controls.push(card(view_button(
            Icon::Armchair,
            Some(Message::Build(crate::build::Msg::Toggle)),
            if m.build.on {
                "Done customizing (E)"
            } else {
                "Customize Floor layout (E)"
            },
            m.build.on,
        )));
    }
    let full = m.present.place.full_screen;
    // Still there in full screen when the call drops and the map shows instead of the cameras.
    if m.faces_shown() && (full || app.call.phase == kumo_core::call::CallPhase::Joined) {
        use crate::present::{FULL_SCREEN_HINT, LEAVE_FULL_SCREEN_HINT, Msg, ViewMode};
        controls = controls.push(card(view_button(
            if full { Icon::Minimize } else { Icon::Expand },
            Some(
                Msg::Mode(if full {
                    ViewMode::App
                } else {
                    ViewMode::Screen
                })
                .into(),
            ),
            if full {
                LEAVE_FULL_SCREEN_HINT
            } else {
                FULL_SCREEN_HINT
            },
            full,
        )));
    }
    controls = controls
        .push(card(view_button(
            Icon::Users,
            Some(Message::TogglePeople),
            "People",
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
            Icon::Map,
            Some(Message::ToggleMiniMap),
            if app.settings.show_minimap {
                "Hide the map (M)"
            } else {
                "Map (M)"
            },
            app.settings.show_minimap,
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
        ))
        .push(card(view_button(
            Icon::Keyboard,
            Some(Message::ToggleShortcuts),
            "Keyboard shortcuts (?)",
            m.shortcuts_open,
        )));
    let right: Element<_> = controls.into();
    // The floors list is its own layer, above the scrim that closes popovers.
    let mut floors_list = None;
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
        floors_list = Some(
            container(
                container(opaque(list))
                    .padding(6)
                    .style(theme::popover(1.0)),
            )
            .width(Length::Fill)
            .padding(Padding {
                // Left of the controls column: a 32 px button in a 3 px card, 8 apart.
                right: 12.0 + 38.0 + 8.0,
                ..Padding::new(12.0)
            })
            .align_x(alignment::Horizontal::Right),
        );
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
    let hand_raised = map.me().is_some_and(|a| a.hand_raised);
    let dock = card(
        row![
            with_devices(
                app,
                m,
                camera_item(app, compact),
                DeviceMenu::Camera,
                compact
            ),
            with_devices(app, m, mic_item(app, compact), DeviceMenu::Mic, compact),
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
            dock_item(
                Icon::Hand,
                if hand_raised { "Lower" } else { "Hand" },
                if hand_raised {
                    color!(0xc9a800)
                } else {
                    t().foreground
                },
                Some(Message::ToggleHand),
                hand_raised,
                Some(if hand_raised {
                    "Lower your hand"
                } else {
                    "Raise your hand"
                }),
                compact
            ),
        ]
        .extend(
            [
                present_item(app, compact),
                crate::ui::present::record_item(app, m, compact),
                gallery_item(app, m, compact),
                pop_out_item(app, compact),
            ]
            .into_iter()
            .take(dock_extras(compact, view_size.width)),
        )
        .spacing(2),
    );

    let mut floor_layers = stack![];
    if let (Some(picture), Some(floor)) = (&app.backdrop, map.current_floor()) {
        floor_layers = floor_layers.push(
            Canvas::new(crate::backdrop::Layer {
                picture,
                camera: m.camera,
                floor: iced::Size::new(floor.width as f32, floor.height as f32),
                parallax: app.settings.backdrop.parallax,
            })
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    floor_layers = floor_layers.push(Element::from(canvas).map(Message::Map));
    let gallery_on = m.gallery && app.call.phase == kumo_core::call::CallPhase::Joined;
    let mut layers: Vec<Element<_>> = vec![
        if gallery_on {
            gallery(app, m, view_size)
        } else {
            container(floor_layers)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(theme::map_backdrop)
                .into()
        },
        container(top_left)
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
            .padding(Padding {
                // Clear of the Chat button: beside it when narrow, centred between equal margins
                // otherwise.
                left: CHAT_BUTTON_EDGE,
                right: if compact { 14.0 } else { CHAT_BUTTON_EDGE },
                top: 14.0,
                bottom: 14.0,
            })
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Bottom)
            .into(),
        chat_button(m),
    ];
    if let Some(notices) = floor_notices(app, compact) {
        layers.push(notices);
    }
    // Always a layer, so the ones above keep their state as the button comes and goes.
    let own_picker = m.map_menu == Some(MapMenu::OwnReactions);
    let react =
        (!gallery_on && !m.build.on && (m.own_avatar_hovered || m.own_react_hovered || own_picker))
            .then(|| map_react_button(m, view_size))
            .flatten();
    layers.push(react.unwrap_or_else(|| Space::new().into()));
    if app.settings.show_minimap && !gallery_on {
        // Beside the view controls, as the official app's window is, and clear of the dock.
        let (top, right) = (12.0, 60.0);
        let bottom = above_dock_bottom(compact);
        let room = iced::Size::new(
            view_size.width - right - 12.0,
            view_size.height - top - bottom,
        );
        if let Some(window) = crate::ui::floor_map::window(app, m, room) {
            layers.push(
                container(opaque(window))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(Padding {
                        top,
                        right,
                        bottom,
                        left: 12.0,
                    })
                    .align_x(alignment::Horizontal::Right)
                    .into(),
            );
        }
    }
    if m.build.on {
        let right_side = app.settings.build.right;
        layers.push(
            container(crate::ui::build::panel(app, m))
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    top: 64.0,
                    left: if right_side { 0.0 } else { 12.0 },
                    bottom: 90.0,
                    // Clear of the zoom buttons on the map's right edge.
                    right: if right_side { 60.0 } else { 0.0 },
                })
                .align_x(if right_side {
                    alignment::Horizontal::Right
                } else {
                    alignment::Horizontal::Left
                })
                .into(),
        );
    }
    if let Some(card) = crate::ui::build::shown(app, m) {
        layers.push(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    top: 180.0,
                    bottom: 96.0,
                    ..Padding::ZERO
                })
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into(),
        );
    }
    if let Some(card) = crate::ui::build::sound_settings(m) {
        // A modal: a click beside it cancels.
        layers.push(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::Build(crate::build::Msg::CloseSound))
                .into(),
        );
        layers.push(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into(),
        );
    }
    if let Some(screen) = crate::ui::present::presentation(app, m, view_size) {
        layers.push(screen);
    }
    if let Some(window) = crate::ui::broadcast::window(app, m, view_size) {
        layers.push(window);
    }
    // Above a floating share, which would otherwise hide the card of a tile beside it.
    if let Some(card) = map_person_card(app, m, view_size, gallery_on) {
        layers.push(card);
    }
    if let Some(chip) = crate::ui::present::recording_chip(app, m) {
        layers.push(
            container(chip)
                .width(Length::Fill)
                .padding(Padding {
                    top: 14.0,
                    ..Padding::ZERO
                })
                .align_x(alignment::Horizontal::Center)
                .into(),
        );
    }
    if !m.prompts.is_empty() {
        layers.push(
            container(column(m.prompts.iter().map(|p| prompt_card(m, p))).spacing(8))
                .width(Length::Fill)
                .padding(Padding {
                    top: 12.0,
                    ..Padding::ZERO
                })
                .align_x(alignment::Horizontal::Center)
                .into(),
        );
    }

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
    // A click anywhere outside the open popover closes it (and only does that).
    if m.map_popover_open() {
        layers.push(
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::CloseMenus)
                .on_right_press(Message::CloseMenus)
                .into(),
        );
    }
    if let Some(list) = floors_list {
        layers.push(list.into());
    }
    if m.map_menu == Some(MapMenu::Notifications) {
        layers.push(
            container(opaque(crate::ui::inbox::panel(
                app,
                m,
                (view_size.height - 24.0 - 96.0).max(200.0),
            )))
            .width(Length::Fill)
            .padding(Padding {
                // Left of the controls column, as the floors list.
                right: 12.0 + 38.0 + 8.0,
                ..Padding::new(12.0)
            })
            .align_x(alignment::Horizontal::Right)
            .into(),
        );
    }
    if let Some(sources) = &m.share_picker {
        layers.push(above_dock(share_picker(sources)));
    }
    if let Some(menu) = m.device_menu {
        layers.push(above_dock(device_menu(app, menu)));
    }
    if let Some(menu) = crate::ui::present::dock_menu(app, m) {
        layers.push(above_dock(menu));
    }
    if let Some(n) = &m.status_note {
        layers.push(above_dock(opaque(crate::ui::sidebar::status_note_card(
            n,
            &app.settings.saved_statuses,
            m.office.me().map_or("", |p| p.status_message.as_str()),
        ))));
    }
    if reactions_open {
        layers.push(above_dock(opaque(crate::ui::reactions::menu(m))));
    }
    if m.map_menu == Some(MapMenu::OwnReactions)
        && !m.build.on
        && let Some(picker) = own_reactions(app, m, view_size, gallery_on)
    {
        layers.push(picker);
    }
    let status_t = anim::progress(&m.status_menu, crate::frame_clock::now());
    if status_t > 0.001 && m.status_anchor == Anchor::Dock {
        let menu = float(opaque(status_menu(app, m, status_t)))
            .translate(move |_, _| Vector::new(0.0, (1.0 - status_t) * 6.0));
        layers.push(above_dock(menu.into()));
    }
    stack(layers).into()
}

/// Floor-entry notices, centred just above the call dock. Not buttons: they sit over the
/// walkable Floor and leave by themselves; plain text, as a selectable one would take the press.
fn floor_notices(app: &App, compact: bool) -> Option<Element<'_, Message>> {
    if app.floor_notices.is_empty() {
        return None;
    }
    let now = crate::frame_clock::now();
    let list = column(app.floor_notices.iter().map(|n| {
        let p = anim::progress(&n.anim, now);
        container(
            row![
                icon(Icon::Users, 14.0, theme::alpha(t().muted, p)),
                text(&n.title)
                    .size(theme::TEXT)
                    .font(theme::MEDIUM)
                    .color(theme::alpha(t().foreground, p)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([7, 14])
        .style(theme::popover(p))
        .into()
    }))
    .spacing(6)
    .align_x(Alignment::Center);
    Some(
        container(list)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                left: CHAT_BUTTON_EDGE,
                right: if compact { 14.0 } else { CHAT_BUTTON_EDGE },
                top: 14.0,
                bottom: above_dock_bottom(compact),
            })
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Bottom)
            .into(),
    )
}

/// Bottom left: the official app's Chat button, here showing and hiding the chat column.
fn chat_button(m: &Main) -> Element<'_, Message> {
    let open = m.chat_panel.value();
    let unread = m.unread_total() + m.session_unread_of(false) + m.session_unread_of(true);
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
    container(people(app, m))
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
        if p.pending || (!q.is_empty() && !p.name.to_lowercase().contains(&q)) {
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
    if kumo_core::admin::is_admin(m.office.my_role()) {
        let pending = m.office.pending();
        if !pending.is_empty() {
            list = list.push(group_title("Asking to join", pending.len()));
            for p in pending {
                list = list.push(access_row(app, p));
            }
        }
    }
    let viewer = app.backend.session().and_then(|s| s.email);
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
        list = list.push(group_title(title, people.len()));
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
            let mut line = row![text(name).size(theme::TEXT).wrapping(text::Wrapping::None)]
                .spacing(5)
                .align_y(Alignment::Center);
            if p.calendar_event.is_some() {
                line = line.push(tip(
                    icon(Icon::Calendar, 12.0, theme::t().muted),
                    "In a meeting",
                    tooltip::Position::Top,
                ));
            }
            if app.recording.contains(&p.key) {
                line = line.push(recording_tag(false));
            }
            let mut info = column![line];
            if let Some(note) = crate::status_note::short(&p.status_message, 40) {
                info = info.push(
                    text(note)
                        .size(theme::TEXT_SM)
                        .color(theme::t().muted)
                        .wrapping(text::Wrapping::None),
                );
            }
            if let Some(room) = room {
                info = info.push(subtle(room));
            }
            let entry = button(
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
            }));
            // A selected row shows the card under it already.
            list = list.push(if selected {
                Element::from(entry)
            } else {
                person_hover(
                    app,
                    m,
                    entry,
                    format!("people:{}", p.key),
                    &p.key,
                    crate::ui::popup::Side::Left,
                    0.0,
                )
            });
            if selected {
                // "Mute" for members and up, while the person's microphone is on in the call.
                let mic_on = app
                    .call
                    .tiles
                    .iter()
                    .any(|t| t.key == p.key && t.in_call && t.mic_on);
                let mute = (mic_on && kumo_core::admin::can_mute_others(m.office.my_role()))
                    .then(|| Message::MuteParticipant(p.key.clone()));
                list = list.push(person_card(m, p, viewer.as_deref(), mute, true));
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

/// `content` with a short form of the person's card after a rest, where a full card has no
/// room (the call's pop-out window).
pub(crate) fn person_tip<'a>(
    m: &'a Main,
    key: &str,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let Some(p) = m.office.person(key) else {
        return content.into();
    };
    let mut lines = column![
        text(&p.name).size(theme::TEXT_SM).font(theme::SEMIBOLD),
        muted(format!(
            "{} · {}",
            theme::availability_label(&p.availability),
            place_name(m, p)
        )),
    ]
    .spacing(2);
    if let Some(note) = crate::status_note::short(&p.status_message, 40) {
        lines = lines.push(muted(note));
    }
    let mine = m.office.me().is_some_and(|me| me.uid == p.uid);
    if let Some(tz) = (!p.is_self && !mine)
        .then(|| m.account.time_zones.by_uid.get(&p.uid))
        .flatten()
    {
        lines = lines.push(muted(local_time_line(&jiff::Zoned::now(), tz)));
    }
    if p.calendar_event.is_some() {
        lines = lines.push(muted("In a meeting"));
    }
    tooltip(
        content,
        container(lines).padding([6, 10]).style(theme::popover(1.0)),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .delay(crate::app::CardHover::REST)
    .into()
}

/// Someone's status and place in their card, then their status message when they have one.
fn status_lines<'a>(m: &Main, p: &Person) -> Element<'a, Message> {
    let mut lines = column![sel::muted(format!(
        "{} · {}",
        theme::availability_label(&p.availability),
        place_name(m, p)
    ))]
    .spacing(4);
    if let Some(note) = crate::status_note::short(&p.status_message, 200) {
        lines = lines.push(selectable(
            format!("“{note}”"),
            theme::TEXT,
            theme::t().foreground,
        ));
    }
    lines.into()
}

fn group_title<'a>(title: impl text::IntoFragment<'a>, count: usize) -> Element<'a, Message> {
    container(
        row![
            text(title)
                .size(theme::TEXT_SM)
                .font(theme::MEDIUM)
                .color(theme::t().subtle)
                .width(Length::Fill),
            subtle(count.to_string()),
        ]
        .align_y(Alignment::Center),
    )
    .padding([8, 6])
    .into()
}

/// Someone waiting at the door, with the web client's ✕ (deny) and ✓ (let in).
fn access_row<'a>(app: &'a App, p: &'a Person) -> Element<'a, Message> {
    let answer = |glyph: Icon, hint: &'static str, d: AccessDecision, primary: bool| {
        tip(
            button(icon(
                glyph,
                13.0,
                if primary {
                    theme::on(theme::t().primary)
                } else {
                    theme::t().muted
                },
            ))
            .padding(5)
            .style(if primary {
                theme::primary
            } else {
                theme::outline
            })
            .on_press(Message::Account(crate::account::Msg::Access(
                p.key.clone(),
                d,
            ))),
            hint,
            tooltip::Position::Top,
        )
    };
    container(
        row![
            avatar_with_status(
                &app.images,
                &p.avatar_url,
                &p.name,
                &p.availability,
                26.0,
                theme::t().card
            ),
            column![
                sel::label(&p.name).wrapping(text::Wrapping::None),
                sel::subtle("Waiting to be let in"),
            ]
            .width(Length::Fill),
            answer(Icon::X, "Deny", AccessDecision::Deny, false),
            answer(Icon::Check, "Let in", AccessDecision::Approve, true),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([5, 6])
    .into()
}

/// "Today" on a profile card: the person's meetings from `sharedCalendar` (members see them,
/// as in the web client), past ones left out.
fn calendar_lines<'a>(
    m: &'a Main,
    p: &'a Person,
    viewer: Option<&str>,
) -> Option<Element<'a, Message>> {
    let member = kumo_core::admin::can_invite(m.office.my_role()) || m.office.my_role().is_none();
    let events = m.office.shared_calendar.get(&p.uid)?;
    if !member {
        return None;
    }
    let now = jiff::Zoned::now();
    let today = kumo_core::calendar::today(events, &now);
    let left: Vec<_> = today
        .into_iter()
        .filter(|e| e.end().is_none_or(|end| end > now.timestamp()))
        .take(4)
        .collect();
    let clock_of = |t: Option<jiff::Timestamp>| {
        t.map(|t| {
            t.to_zoned(now.time_zone().clone())
                .strftime("%-I:%M %p")
                .to_string()
        })
        .unwrap_or_default()
    };
    let mut lines = column![
        row![
            icon(Icon::Calendar, 13.0, t().muted),
            text("Today").size(theme::TEXT_SM).font(theme::MEDIUM),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    ]
    .spacing(4);
    if left.is_empty() {
        lines = lines.push(sel::subtle("No upcoming events"));
    }
    for e in left {
        lines = lines.push(
            row![
                sel::subtle(clock_of(e.start())).width(64),
                tinted(e.title_for(viewer), theme::TEXT_SM, None).wrapping(text::Wrapping::None),
            ]
            .spacing(6),
        );
    }
    Some(lines.into())
}

/// "4:12 PM local time · 7 h ahead".
fn local_time_line(now: &jiff::Zoned, tz: &jiff::tz::TimeZone) -> String {
    let theirs = now.with_time_zone(tz.clone());
    let clock = theirs.strftime("%-I:%M %p");
    let diff = theirs.offset().seconds() - now.offset().seconds();
    if diff == 0 {
        return format!("{clock} local time · same as yours");
    }
    let minutes = diff.unsigned_abs() / 60;
    let (h, min) = (minutes / 60, minutes % 60);
    let span = match (h, min) {
        (0, min) => format!("{min} min"),
        (h, 0) => format!("{h} h"),
        (h, min) => format!("{h} h {min} min"),
    };
    let way = if diff > 0 { "ahead" } else { "behind" };
    format!("{clock} local time · {span} {way}")
}

fn person_card<'a>(
    m: &'a Main,
    p: &'a Person,
    viewer: Option<&str>,
    mute: Option<Message>,
    framed: bool,
) -> Element<'a, Message> {
    let frame = move |t: &iced::Theme| {
        if framed {
            theme::card(t)
        } else {
            container::Style::default()
        }
    };
    let job = m
        .office
        .profiles
        .get(&p.uid)
        .and_then(|pr| pr.job_title.clone())
        .filter(|j| !j.trim().is_empty());
    let meeting = p.calendar_event.as_ref().map(|e| {
        let until = kumo_core::calendar::parse_time(&e.end_time)
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime(" until %-I:%M %p")
                    .to_string()
            })
            .unwrap_or_default();
        format!("In a meeting{until}")
    });
    let mine = m.office.me().is_some_and(|me| me.uid == p.uid);
    // Not on your own card, nor on you on another device.
    let local = (!p.is_self && !mine)
        .then(|| m.account.time_zones.by_uid.get(&p.uid))
        .flatten()
        .map(|tz| local_time_line(&jiff::Zoned::now(), tz));
    let mut head = column![].spacing(2);
    if let Some(job) = job {
        head = head.push(sel::label(job));
    }
    if let Some(local) = local {
        head = head.push(sel::muted(local));
    }
    if let Some(meeting) = meeting {
        head = head.push(sel::muted(meeting));
    }
    let calendar = calendar_lines(m, p, viewer);
    if p.is_self {
        let mut col = column![head].spacing(8);
        if let Some(c) = calendar {
            col = col.push(c);
        }
        return container(col)
            .padding(if framed { 10 } else { 0 })
            .width(Length::Fill)
            .style(frame)
            .into();
    }
    let map = &m.office.map;
    let me = map.self_id.as_deref();
    let i_follow = map.me().and_then(|a| a.following.as_deref()) == Some(p.key.as_str());
    let follows_me =
        me.is_some() && map.avatars.get(&p.key).and_then(|a| a.following.as_deref()) == me;
    // The web client follows only people on your Floor. You on another device: following
    // yourself only ties this session to that one, so it is offered only to undo.
    let same_floor =
        !mine && p.floor_id.is_some() && p.floor_id.as_deref() == map.current_floor_id();
    let act = |glyph: Icon, label: &'static str, msg: Option<Message>| {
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
        .on_press_maybe(msg)
    };
    let follow = if follows_me {
        act(
            Icon::Users,
            "Unfollow me",
            Some(Message::RemoveFollower(p.key.clone())),
        )
    } else if i_follow {
        act(
            Icon::Users,
            "Unfollow",
            Some(Message::StopFollowing(p.key.clone())),
        )
    } else {
        act(
            Icon::Users,
            "Follow",
            same_floor.then(|| Message::Follow(p.key.clone())),
        )
    };
    let mut last_row = row![act(
        Icon::Hand,
        "Request follow",
        (same_floor && !follows_me).then(|| Message::RequestFollow(p.key.clone())),
    )]
    .spacing(6);
    if let Some(msg) = mute {
        last_row = last_row.push(act(Icon::MicOff, "Mute", Some(msg)));
    }
    let mut extra = column![].spacing(8);
    if let Some(c) = calendar {
        extra = extra.push(c);
    }
    container(
        column![
            head,
            status_lines(m, p),
            row![
                act(
                    Icon::MessageCircle,
                    "Message",
                    Some(Message::OpenDirect(p.uid.clone()))
                ),
                act(
                    Icon::LocateFixed,
                    "Go to",
                    Some(Message::GoTo(p.key.clone()))
                ),
            ]
            .spacing(6),
            row![
                follow,
                act(
                    Icon::Bell,
                    "Nudge",
                    (!mine).then(|| Message::Nudge(p.key.clone()))
                ),
            ]
            .spacing(6),
            last_row,
            extra,
        ]
        .spacing(8),
    )
    .padding(if framed { 10 } else { 0 })
    .width(Length::Fill)
    .style(frame)
    .into()
}

const MAP_CARD_WIDTH: f32 = 300.0;
/// The usual card's height, to lift it clear of the bottom; a longer one scrolls.
const MAP_CARD_HEIGHT: f32 = 230.0;

fn map_person_card<'a>(
    app: &'a App,
    m: &'a Main,
    view: iced::Size,
    gallery_on: bool,
) -> Option<Element<'a, Message>> {
    let key = m.map_card.as_deref()?;
    let p = m.office.person(key)?;
    let fits_right = |x: f32| x + MAP_CARD_WIDTH + 12.0 <= view.width;
    let (left, top) = if gallery_on {
        let r = gallery_rect(app, m, view, key)?;
        let (right, left) = (r.x + r.width + 8.0, r.x - 8.0 - MAP_CARD_WIDTH);
        if fits_right(right) {
            (right, r.y)
        } else if left >= 12.0 {
            (left, r.y)
        } else {
            // No room beside a wide tile: inside its right edge, below its corner buttons.
            (
                r.x + r.width - MAP_CARD_WIDTH - 8.0,
                r.y + 12.0 + REACT_SIDE + 8.0,
            )
        }
    } else {
        let at = *m.positions.get(&p.key)?;
        let screen = m.camera.to_screen(view, at);
        let reach = crate::ui::map::avatar_side(m.camera.zoom) / 2.0 + 12.0;
        let left = if fits_right(screen.x + reach) {
            screen.x + reach
        } else {
            screen.x - reach - MAP_CARD_WIDTH
        };
        (left, screen.y - 40.0)
    };
    let left = left.clamp(12.0, (view.width - MAP_CARD_WIDTH - 12.0).max(12.0));
    let top = top.clamp(12.0, (view.height - MAP_CARD_HEIGHT - 12.0).max(12.0));
    let card = container(card_content(app, m, p, Message::Map(MapEvent::Blank)))
        .padding(10)
        .width(MAP_CARD_WIDTH)
        .max_height((view.height - top - 12.0).max(120.0))
        .style(theme::popover(1.0));
    Some(
        container(
            iced::widget::mouse_area(opaque(card))
                .on_enter(Message::Map(MapEvent::CardPointer(true)))
                .on_exit(Message::Map(MapEvent::CardPointer(false))),
        )
        .padding(Padding {
            left,
            top,
            ..Padding::ZERO
        })
        .into(),
    )
}

/// The card's inside, shared by the map and the chat.
fn card_content<'a>(
    app: &'a App,
    m: &'a Main,
    p: &'a Person,
    close: Message,
) -> iced::widget::Column<'a, Message> {
    let mic_on = app
        .call
        .tiles
        .iter()
        .any(|t| t.key == p.key && t.in_call && t.mic_on);
    let mute = (mic_on && kumo_core::admin::can_mute_others(m.office.my_role()))
        .then(|| Message::MuteParticipant(p.key.clone()));
    let viewer = app.backend.session().and_then(|s| s.email);
    let head = row![
        avatar_with_status(
            &app.images,
            &p.avatar_url,
            &p.name,
            &p.availability,
            32.0,
            theme::t().popover
        ),
        sel::heading(&p.name, theme::TEXT)
            .wrapping(text::Wrapping::None)
            .width(Length::Fill),
        crate::ui::widgets::icon_button(Icon::X, Some(close), "Close"),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let body = scrollable(person_card(m, p, viewer.as_deref(), mute, false)).spacing(4);
    column![head, body].spacing(8)
}

/// `anchor` with the person's card beside it, on `side`, after a rest; `key` tells this place
/// from the others showing them, and `id` (a user id or a people key) whose card it is.
pub fn chat_person<'a>(
    app: &'a App,
    m: &'a Main,
    anchor: impl Into<Element<'a, Message>>,
    key: String,
    id: &str,
    side: crate::ui::popup::Side,
) -> Element<'a, Message> {
    person_hover(app, m, anchor, key, id, side, 0.0)
}

/// [`chat_person`] with the card `reach` farther out on its side.
pub fn person_hover<'a>(
    app: &'a App,
    m: &'a Main,
    anchor: impl Into<Element<'a, Message>>,
    key: String,
    id: &str,
    side: crate::ui::popup::Side,
    reach: f32,
) -> Element<'a, Message> {
    use crate::person_card::Msg;
    // Only someone in the office has a card.
    let panel = m
        .chat_card
        .at(&key)
        .and_then(|id| m.office.person(id))
        .filter(|p| !p.pending)
        .map(|p| {
            m.chat_card.drawn();
            let card = container(card_content(app, m, p, Message::PersonCard(Msg::Close)))
                .padding(10)
                .width(MAP_CARD_WIDTH)
                .style(theme::popover(1.0));
            iced::widget::mouse_area(card)
                .on_enter(Message::PersonCard(Msg::OverCard(true)))
                .on_exit(Message::PersonCard(Msg::OverCard(false)))
                .into()
        });
    let enter = Message::PersonCard(Msg::Enter {
        anchor: key.clone(),
        id: id.to_string(),
    });
    let tracked = m.chat_card.tracks(&key);
    let anchor = iced::widget::mouse_area(anchor)
        .on_enter(enter.clone())
        .on_exit(Message::PersonCard(Msg::Exit(key)));
    // A list reordering under a still pointer reuses this widget for another person, sending
    // no enter: a move reports them.
    let anchor = if tracked {
        anchor
    } else {
        anchor.on_move(move |_| enter.clone())
    };
    crate::ui::popup::popup(anchor, panel, Message::PersonCard(Msg::Close))
        .width(MAP_CARD_WIDTH)
        .max_height(420.0)
        .beside(side)
        .reach(reach)
        .into()
}

/// Under "where you are": whom you follow, and who follows you, with a way out of each.
fn follow_chip(m: &Main) -> Option<Element<'_, Message>> {
    let map = &m.office.map;
    let small = |label: &'static str, msg: Message| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([3, 8])
            .style(theme::outline)
            .on_press(msg)
    };
    let mut lines = column![].spacing(6);
    let mut any = false;
    if let Some(leader) = map.following() {
        any = true;
        lines = lines.push(
            row![
                icon(Icon::Users, 14.0, t().primary),
                text(format!("Following {}", leader.name)).size(theme::TEXT_SM),
                small("Stop", Message::StopFollowing(leader.id.clone())),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let followers = map.followers();
    if let Some(first) = followers.first() {
        any = true;
        let who = match followers.len() {
            1 => format!("{} is following you", first.name),
            n => format!("{n} people are following you"),
        };
        let mut line = row![
            icon(Icon::Users, 14.0, t().muted),
            text(who).size(theme::TEXT_SM),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if followers.len() == 1 {
            line = line.push(small(
                "Unfollow me",
                Message::RemoveFollower(first.id.clone()),
            ));
        }
        lines = lines.push(line);
    }
    any.then(|| card(lines).padding([6, 10]).into())
}

/// A knock or a follow request, with the official app's actions.
fn prompt_card<'a>(m: &'a Main, p: &'a Prompt) -> Element<'a, Message> {
    let choice = |label: &'static str, c: PromptChoice, primary: bool| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([5, 10])
            .style(if primary {
                theme::primary
            } else {
                theme::outline
            })
            .on_press(Message::Prompt(p.id, c))
    };
    let (glyph, title, accept) = match &p.kind {
        PromptKind::Knock { zone, .. } => {
            let mine = m
                .office
                .map
                .my_door()
                .filter(|(z, _)| !z.open && zone.as_deref().is_none_or(|k| k == z.id));
            (
                Icon::DoorClosed,
                format!("{} knocked on the Door", p.name),
                mine.map(|_| "Open Door"),
            )
        }
        PromptKind::Follow => (
            Icon::Users,
            format!("{} requested you to follow", p.name),
            Some("Follow"),
        ),
        PromptKind::Meeting { target, .. } => (
            Icon::Calendar,
            p.name.clone(),
            target.as_ref().map(|t| match t {
                MeetingTarget::Zone { .. } => "Go to Room",
                MeetingTarget::Floor(_) | MeetingTarget::KumospaceUrl(_) => "Go to",
                MeetingTarget::Video(_) => "Join Meeting",
            }),
        ),
    };
    let heading = sel::label(title).font(theme::MEDIUM);
    let heading: Element<'a, Message> = match &p.kind {
        PromptKind::Meeting { line, .. } => column![heading, sel::subtle(line.clone())]
            .spacing(1)
            .width(Length::Fill)
            .into(),
        _ => heading.width(Length::Fill).into(),
    };
    let mut actions = row![].spacing(6);
    if !p.uid.is_empty() {
        actions = actions.push(choice("Message", PromptChoice::Message, false));
    }
    if let Some(label) = accept {
        actions = actions.push(choice(label, PromptChoice::Accept, true));
    }
    container(opaque(
        row![
            icon(glyph, 16.0, t().primary),
            heading,
            actions,
            button(icon(Icon::X, 14.0, t().muted))
                .padding(4)
                .style(theme::plain)
                .on_press(Message::Prompt(p.id, PromptChoice::Dismiss)),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ))
    .padding([8, 12])
    .width(460)
    .style(theme::popover(1.0))
    .into()
}

/// `ROOM_PASSWORD_REQUIRED`: the official app's "This Floor requires a password".
pub fn password_dialog(p: &PasswordPrompt) -> Element<'_, Message> {
    let mut body = column![sel::heading("This Floor requires a password", theme::TITLE)]
        .spacing(12)
        .width(360);
    if p.wrong {
        body = body.push(selectable(
            "That password is not right. Try again.",
            theme::TEXT_SM,
            t().destructive,
        ));
    }
    body = body.push(
        container(
            text_input("Password", &p.draft)
                .secure(true)
                .on_input(Message::PasswordDraft)
                .on_submit(Message::SubmitPassword)
                .size(theme::TEXT)
                .padding([9, 12])
                .style(theme::bare_input),
        )
        .style(theme::composer),
    );
    body = body.push(
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::outline)
                .on_press(Message::CancelPassword),
            button(text("Join").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::primary)
                .on_press_maybe((!p.draft.is_empty()).then_some(Message::SubmitPassword)),
        ]
        .spacing(8),
    );
    container(body)
        .padding(20)
        .style(theme::popover(1.0))
        .into()
}

/// Its key is drawn from Settings, not from this table.
const PEOPLE_SHORTCUT: &str = "Show or hide People beside a shared screen (Settings → Office)";

#[cfg(target_os = "macos")]
const CHAT_ANYWHERE: &str = "⌘⇧C";
#[cfg(not(target_os = "macos"))]
const CHAT_ANYWHERE: &str = "Ctrl+Shift+C";

/// The shortcuts Kumo has, laid out like the official app's "Keyboard shortcuts" window.
pub const SHORTCUTS: [(&str, &str); 21] = [
    ("W A S D / arrows", "Walk"),
    ("+ / −", "Zoom in / out"),
    ("Scroll / two fingers", "Move the map"),
    ("Pinch / Ctrl + scroll", "Zoom"),
    ("H", "Go Home"),
    ("O", "Open or close the Door of your room"),
    ("M", "Show or hide the Map"),
    ("C", "Show or hide Chat"),
    (CHAT_ANYWHERE, "Show or hide Chat, from anywhere"),
    ("F", "Find people"),
    ("G", "Show or hide the call's Gallery"),
    ("P", PEOPLE_SHORTCUT),
    (":", "Reactions"),
    ("1", "Turn the camera on or off"),
    ("2", "Turn the microphone on or off"),
    ("3", "Set status to Available"),
    ("4", "Set status to Away"),
    ("5", "Set status to Focusing"),
    ("Esc", "Close menus"),
    ("?", "Show keyboard shortcuts"),
    ("Double-click", "Walk there (Settings → Office)"),
];

pub fn shortcuts_dialog(app: &App) -> Element<'_, Message> {
    let key = |k: &str| {
        container(tinted(k.to_string(), theme::TEXT_SM, None).font(theme::MEDIUM))
            .padding([2, 8])
            .style(theme::card)
    };
    let people = app.settings.people_key.to_ascii_uppercase().to_string();
    let picks = crate::status_note::PICK_MODIFIER.map(|m| (format!("{m}1…9"), format!("{m}S")));
    let pick_rows = picks.iter().flat_map(|(pick, keep)| {
        [
            (pick.as_str(), "After 3, 4 or 5: set a status saved with it"),
            (
                keep.as_str(),
                "After 3, 4 or 5: save the message with that status",
            ),
        ]
    });
    let after_status = SHORTCUTS
        .iter()
        .position(|&(k, _)| k == "5")
        .map_or(SHORTCUTS.len(), |i| i + 1);
    let all = SHORTCUTS[..after_status]
        .iter()
        .copied()
        .chain(pick_rows)
        .chain(SHORTCUTS[after_status..].iter().copied());
    let rows = column(all.map(|(k, what)| {
        let k = if what == PEOPLE_SHORTCUT { &people } else { k };
        row![
            container(key(k)).width(150),
            sel::label(what).width(Length::Fill),
        ]
        .align_y(Alignment::Center)
        .into()
    }))
    .spacing(8);
    let mut body = column![
        row![
            sel::heading("Keyboard shortcuts", theme::TITLE).width(Length::Fill),
            button(icon(Icon::X, 14.0, t().muted))
                .padding(4)
                .style(theme::plain)
                .on_press(Message::ToggleShortcuts),
        ]
        .align_y(Alignment::Center),
        rows,
    ]
    .spacing(14)
    .width(420);
    if !app.settings.keyboard_shortcuts {
        body = body.push(
            row![
                sel::muted("Single-key shortcuts are off.").width(Length::Fill),
                button(text("Turn on").size(theme::TEXT_SM).font(theme::MEDIUM))
                    .padding([4, 10])
                    .style(theme::outline)
                    .on_press(Message::ToggleSetting(SettingKey::Shortcuts)),
            ]
            .align_y(Alignment::Center),
        );
    }
    container(body)
        .padding(20)
        .style(theme::popover(1.0))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_says_the_clock_and_how_far_it_is() {
        let tz = |n| jiff::tz::TimeZone::get(n).unwrap();
        let now = jiff::civil::date(2026, 12, 8)
            .at(10, 5, 0, 0)
            .to_zoned(tz("Europe/Kyiv"))
            .unwrap();
        assert_eq!(
            local_time_line(&now, &tz("America/New_York")),
            "3:05 AM local time · 7 h behind"
        );
        assert_eq!(
            local_time_line(&now, &tz("Asia/Kolkata")),
            "1:35 PM local time · 3 h 30 min ahead"
        );
        assert_eq!(
            local_time_line(&now, &tz("Europe/Kyiv")),
            "10:05 AM local time · same as yours"
        );
        assert_eq!(
            local_time_line(&now, &tz("Asia/Kathmandu")),
            "1:50 PM local time · 3 h 45 min ahead"
        );
        assert_eq!(
            local_time_line(&now, &tz("Europe/London")),
            "8:05 AM local time · 2 h behind"
        );
        let tehran = jiff::civil::date(2026, 12, 8)
            .at(10, 5, 0, 0)
            .to_zoned(tz("Asia/Tehran"))
            .unwrap();
        assert_eq!(
            local_time_line(&tehran, &tz("Asia/Dubai")),
            "10:35 AM local time · 30 min ahead"
        );
    }

    #[test]
    fn the_gallery_fills_the_office_with_the_largest_tiles() {
        let room = iced::Size::new(1600.0, 900.0);
        let (cols, one) = gallery_fit(1, room);
        assert_eq!(cols, 1);
        assert!(one.height > 800.0, "{one:?}");
        let (cols, four) = gallery_fit(4, room);
        assert_eq!(cols, 2);
        assert!(four.width > 500.0, "{four:?}");
        assert_eq!(gallery_fit(3, iced::Size::ZERO).1, iced::Size::ZERO);
    }

    #[test]
    fn gallery_rects_centre_each_row_and_stack_the_bands() {
        let room = iced::Size::new(1000.0, 800.0);
        let tile = iced::Size::new(200.0, 150.0);
        let rects = gallery_rects(&[(3, 2, tile)], room);
        let (w, h) = (
            tile.width + TILE_CHROME.width,
            tile.height + TILE_CHROME.height,
        );
        assert_eq!(rects.len(), 3);
        let height = 2.0 * h + GALLERY_GAP;
        let top = GALLERY_TOP + (800.0 - GALLERY_TOP - GALLERY_BOTTOM - height) / 2.0;
        assert_eq!(rects[0].y, top);
        assert_eq!(rects[0].x, (1000.0 - (2.0 * w + GALLERY_GAP)) / 2.0);
        assert_eq!(rects[1].x, rects[0].x + w + GALLERY_GAP);
        assert_eq!(rects[2].y, top + h + GALLERY_GAP);
        assert_eq!(rects[2].x, (1000.0 - w) / 2.0);
        let rects = gallery_rects(&[(1, 1, tile), (2, 2, tile)], room);
        assert_eq!(rects[1].y, rects[0].y + h + GALLERY_GAP);
    }

    #[test]
    fn the_device_in_use_is_the_chosen_one_or_the_first_camera() {
        let names = vec!["Built-in".to_string(), "USB".to_string()];
        assert_eq!(in_use(&names, Some("USB"), true), Some("USB"));
        assert_eq!(in_use(&names, Some("Gone"), true), Some("Built-in"));
        assert_eq!(in_use(&names, None, true), Some("Built-in"));
        assert_eq!(in_use(&names, None, false), None);
        assert_eq!(in_use(&names, Some("Gone"), false), None);
        assert_eq!(in_use(&[], None, true), None);
    }
}
