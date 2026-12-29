//! The call's extras on screen: someone's presentation with everyone's pointers, drawings and
//! stamps (the web client's pointer sharing), the dock's Record, who else is recording, and
//! the space's recordings.

use web_time::Instant;

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Frame, Geometry, Path, Stroke};
use iced::widget::{
    Canvas, Space, button, column, container, opaque, row, scrollable, text, text_input,
};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use kumo_core::space::pointer::{PointerStyle, Pointers};

use crate::app::{App, Main, Message};
use crate::icons::{Icon, icon};
use crate::present::{COLORS, DockMenu, EMOJI, LocalAction, Msg, PlaceMsg, ViewMode};
use crate::theme::{self, t};
use crate::ui::widgets::{sel, selectable, tinted, tip};

/// `#RRGGBB` to a colour; grey for anything else.
fn hex(s: &str) -> Color {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).ok().filter(|_| s.len() == 6);
    v.map_or(Color::from_rgb8(0xAF, 0xAF, 0xAF), |v| {
        Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8)
    })
}

/// The presentation over all of Kumo's window (or the screen), with its bar on top and the
/// chat's button below; `None` unless one is watched that way.
pub fn fill<'a>(app: &'a App, m: &'a Main) -> Option<Element<'a, Message>> {
    let v = m
        .present
        .viewing
        .as_ref()
        .filter(|_| m.present.place.fills())?;
    let bar = container(header(app, m, v, None))
        .padding([8, 12])
        .width(Length::Fill)
        .style(theme::popover(1.0));
    // Sized from the room it gets, not the window.
    let body = iced::widget::responsive(move |size| {
        use crate::present::{PEOPLE_MIN, PEOPLE_SHARE};
        let place = &m.present.place;
        let picture = iced::widget::stack![screen(app, m, v), people_toggle(m)]
            .width(Length::Fill)
            .height(Length::Fill);
        let most = (size.width * PEOPLE_SHARE).max(PEOPLE_MIN);
        let width = place.people_width.clamp(PEOPLE_MIN, most);
        place.people_drawn.set(width);
        // One shape whether the panel is shown or where, so the picture keeps its state.
        let slot = |left: bool| -> Element<'a, Message> {
            // A chat opened over a panel on the left hides it.
            if place.people && place.people_left == left && !(left && place.chat) {
                people_panel(app, m, width, most)
            } else {
                Space::new().width(0).into()
            }
        };
        let body = row![slot(true), picture, slot(false)];
        let mut layers: Vec<Element<_>> = vec![body.into()];
        // With the chat open its button goes beside the chat (see `ui::shell`).
        if !place.chat {
            let left = if place.people && place.people_left {
                width
            } else {
                0.0
            };
            layers.push(
                container(chat_toggle(false))
                    .padding(iced::Padding {
                        left,
                        ..iced::Padding::ZERO
                    })
                    .into(),
            );
        }
        iced::widget::Stack::with_children(layers).into()
    });
    Some(
        container(column![bar, body])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_: &Theme| container::Style {
                background: Some(Color::BLACK.into()),
                ..container::Style::default()
            })
            .into(),
    )
}

/// The Chat button at the bottom of a presentation that fills the window.
pub fn chat_toggle<'a>(chat_open: bool) -> Element<'a, Message> {
    let chat = container(
        button(
            row![
                icon(
                    Icon::MessageCircle,
                    16.0,
                    if chat_open {
                        t().primary
                    } else {
                        t().foreground
                    }
                ),
                text("Chat").size(theme::TEXT_SM)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .style(theme::ghost)
        .on_press(Msg::Chat.into()),
    )
    // Solid, as the dock's Chat: the picture under it may be any colour.
    .padding(3)
    .style(theme::floating);
    container(chat)
        .height(Length::Fill)
        .padding(14)
        .align_bottom(Length::Fill)
        .into()
}

/// The People button at the bottom right of a presentation that fills the window: everyone's
/// cameras beside it.
fn people_toggle<'a>(m: &'a Main) -> Element<'a, Message> {
    let open = m.present.place.people;
    let people = container(
        button(
            row![
                icon(
                    Icon::Users,
                    16.0,
                    if open { t().primary } else { t().foreground }
                ),
                text("People").size(theme::TEXT_SM)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .style(theme::ghost)
        .on_press(Msg::People.into()),
    )
    .padding(3)
    .style(theme::floating);
    container(people)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(14)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill)
        .into()
}

/// Everyone in the call (your earshot), camera or avatar, beside the presentation: `width`
/// wide, and no wider than `most` when resized.
fn people_panel<'a>(app: &'a App, m: &'a Main, width: f32, most: f32) -> Element<'a, Message> {
    let left = m.present.place.people_left;
    let in_call = app.call.tiles.iter().filter(|t| t.in_call);
    let tiles = m.present.order(in_call, |t| t.key.as_str());
    use crate::present::{PEOPLE_EDGE, PEOPLE_GAP, PEOPLE_PAD};
    let (cols, tile_w) = crate::present::people_tiles(width);
    let size = Size::new(tile_w, tile_w * 3.0 / 4.0);
    let (side_icon, side_hint) = if left {
        (Icon::ArrowRight, "Move to the right")
    } else {
        (Icon::ArrowLeft, "Move to the left")
    };
    let header = row![
        icon(Icon::Users, 15.0, t().primary),
        sel::label(format!(
            "People · {}",
            tiles.iter().filter(|t| !t.is_local).count()
        ))
        .font(theme::MEDIUM)
        .wrapping(iced::widget::text::Wrapping::None)
        .width(Length::Fill),
        crate::ui::widgets::icon_button(side_icon, Some(Msg::PeopleSide.into()), side_hint),
        crate::ui::widgets::icon_button(Icon::X, Some(Msg::People.into()), "Hide"),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let body: Element<_> = if tiles.iter().all(|t| t.is_local) {
        container(sel::muted(
            if app.call.phase == kumo_core::call::CallPhase::Joined {
                "Nobody is in your call"
            } else {
                "Join the call to see everyone"
            },
        ))
        .center_x(Length::Fill)
        .padding([20, 0])
        .into()
    } else {
        let rows = tiles.chunks(cols).map(|line| {
            row(line.iter().enumerate().map(|(i, t)| {
                let tile = crate::ui::office::gallery_tile(app, m, t, size, None);
                let reach = crate::present::people_reach(width, line.len(), i, left);
                let side = if left {
                    crate::ui::popup::Side::Right
                } else {
                    crate::ui::popup::Side::Left
                };
                crate::ui::office::person_hover(
                    app,
                    m,
                    tile,
                    format!("present:{}", t.key),
                    &t.key,
                    side,
                    reach,
                )
            }))
            .spacing(PEOPLE_GAP)
            .into()
        });
        scrollable(
            column(rows)
                .spacing(PEOPLE_GAP)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        )
        .height(Length::Fill)
        .into()
    };
    let panel = container(column![header, body].spacing(10))
        .padding(PEOPLE_PAD)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true);
    let edge = crate::ui::grab::grab(
        container(crate::ui::widgets::vline())
            .width(PEOPLE_EDGE)
            .height(Length::Fill)
            .center_x(PEOPLE_EDGE),
        move |p| Msg::Place(PlaceMsg::PeopleResize(p, width, most)).into(),
        Msg::Place(PlaceMsg::End).into(),
        mouse::Interaction::ResizingHorizontally,
    );
    let content = if left {
        row![panel, edge]
    } else {
        row![edge, panel]
    };
    opaque(
        container(content)
            .width(width)
            .height(Length::Fill)
            .style(theme::panel),
    )
}

/// The picture with the pointers on it, or why there is none yet.
fn screen<'a>(app: &'a App, m: &'a Main, v: &'a crate::present::Viewing) -> Element<'a, Message> {
    match &v.frame {
        Some(f) => iced::widget::stack![
            iced::widget::shader(crate::ui::screen_texture::Screen {
                frame: f.clone(),
                sharpen: app.settings.sharpen_screens,
            })
            .width(Length::Fill)
            .height(Length::Fill),
            Canvas::new(Overlay {
                size: Size::new(f.width as f32, f.height as f32),
                pointers: &m.present.pointers,
                presenter: &v.presenter,
                me: m.office.map.self_id.as_deref(),
                pointer_on: v.pointer_on,
                hover: v.hover,
                style: &m.present.style,
                now: Instant::now(),
                mode: m.present.place.mode,
            })
            .width(Length::Fill)
            .height(Length::Fill)
        ]
        .into(),
        None => container(sel::muted(
            if crate::calls::AVAILABLE && app.settings.join_calls {
                "Waiting for the screen…"
            } else {
                "Turn on calls in Settings → Calls to see the screen"
            },
        ))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into(),
    }
}

/// The presentation's bar: whose screen (it moves the window, `frame`, when it is one), the
/// other presentations, your pointer, how it is shown, and close.
fn header<'a>(
    app: &'a App,
    m: &'a Main,
    v: &'a crate::present::Viewing,
    frame: Option<Rectangle>,
) -> Element<'a, Message> {
    let name = m
        .office
        .people
        .get(&v.presenter)
        .map_or("Someone", |p| p.name.as_str());
    let pointer_label = if v.pointer_on {
        "Hide pointer"
    } else {
        "Show pointer"
    };
    let title = container(
        row![
            icon(Icon::Presentation, 15.0, t().primary),
            text(format!("{name}'s screen"))
                .size(theme::TEXT)
                .font(theme::MEDIUM)
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(30)
    .center_y(30)
    .clip(true);
    let title: Element<_> = match frame {
        Some(_) => crate::ui::grab::grab(
            title,
            |p| Msg::Place(PlaceMsg::Start(p)).into(),
            Msg::Place(PlaceMsg::End).into(),
            mouse::Interaction::Grab,
        )
        .into(),
        None => title.into(),
    };
    let mut header = row![title].spacing(8).align_y(Alignment::Center);
    let narrower = |w: f32| {
        frame
            .map(|f| f.width)
            .or(app.window_width)
            .is_some_and(|width| width < w)
    };
    let compact = narrower(crate::present::COMPACT_WIDTH);
    // More than one presentation: one button each, to go from one to another.
    if app.presenting.len() > 1 && !compact {
        for key in &app.presenting {
            let who = m
                .office
                .people
                .get(key)
                .map_or("Someone", |p| p.name.as_str());
            let first = who.split_whitespace().next().unwrap_or(who);
            header = header.push(
                button(text(first).size(theme::TEXT_SM))
                    .padding([4, 9])
                    .style(theme::segment(*key == v.presenter))
                    .on_press(Msg::View(key.clone()).into()),
            );
        }
    }
    // Your own screen: you point with your real cursor, so there is no pointer to show.
    let mine = m.office.map.self_id.as_deref() == Some(v.presenter.as_str());
    if v.pointer_on && !mine && !narrower(crate::present::PALETTE_WIDTH) {
        for c in COLORS {
            let selected = m.present.style == PointerStyle::Color(c.to_string());
            header = header.push(
                button(
                    container(Space::new().width(12).height(12)).style(move |_: &Theme| {
                        container::Style {
                            background: Some(hex(c).into()),
                            border: iced::Border {
                                radius: 6.0.into(),
                                width: if selected { 2.0 } else { 0.0 },
                                color: t().foreground,
                            },
                            ..container::Style::default()
                        }
                    }),
                )
                .padding(5)
                .style(theme::ghost)
                .on_press(Msg::Style(PointerStyle::Color(c.to_string())).into()),
            );
        }
        for e in EMOJI {
            let selected = m.present.style == PointerStyle::Emoji(e.to_string());
            header = header.push(
                button(text(e).size(15).font(theme::EMOJI))
                    .padding([2, 5])
                    .style(theme::segment(selected))
                    .on_press(Msg::Style(PointerStyle::Emoji(e.to_string())).into()),
            );
        }
    }
    if !compact {
        header = header.push(if mine {
            quality_picker(app.settings.screen_quality)
        } else {
            pointer_button(v.pointer_on, pointer_label)
        });
    } else if v.pointer_on && !mine {
        // Still drawing on their screen: keep the way to stop it.
        header = header.push(tip(
            button(
                container(icon(Icon::MousePointer, 16.0, t().primary))
                    .center_x(28)
                    .center_y(28),
            )
            .padding(0)
            .style(theme::ghost)
            .on_press(Msg::TogglePointer.into()),
            pointer_label,
            iced::widget::tooltip::Position::Bottom,
        ));
    }
    let mode = |glyph: Icon, to: ViewMode, hint: &'static str| {
        crate::ui::widgets::icon_button(glyph, Some(Msg::Mode(to).into()), hint)
    };
    header = match m.present.place.mode {
        ViewMode::App => header
            .push(mode(
                Icon::Expand,
                ViewMode::Screen,
                "Full screen (Esc leaves it)",
            ))
            .push(mode(
                Icon::PictureInPicture,
                ViewMode::Window,
                "In a window over the office",
            )),
        ViewMode::Window => header.push(mode(
            Icon::Maximize,
            ViewMode::App,
            "Over all of Kumo's window",
        )),
        ViewMode::Screen => header.push(mode(
            Icon::Minimize,
            ViewMode::App,
            "Leave full screen (Esc)",
        )),
    };
    header
        .push(crate::ui::widgets::icon_button(
            Icon::X,
            Some(Msg::CloseView.into()),
            "Close",
        ))
        .into()
}

/// The presentation in its window over the map (`ViewMode::Window` only).
pub fn presentation<'a>(app: &'a App, m: &'a Main, map: Size) -> Option<Element<'a, Message>> {
    let v = m
        .present
        .viewing
        .as_ref()
        .filter(|_| !m.present.place.fills())?;
    let frame = m.present.place.frame(map);
    let compact = frame.width < crate::present::COMPACT_WIDTH;
    let window = opaque(iced::widget::stack![
        container(
            column![header(app, m, v, Some(frame)), screen(app, m, v)].spacing(if compact {
                4
            } else {
                10
            })
        )
        .padding(if compact { 6 } else { 12 })
        .clip(true)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::popover(1.0)),
        crate::ui::grab::resize_grips(
            GRIP_EDGE,
            GRIP_CORNER,
            |e, p| Msg::Place(PlaceMsg::Resize(e, p)).into(),
            Msg::Place(PlaceMsg::End).into(),
        ),
    ]);
    let placed = container(container(window).width(frame.width).height(frame.height))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding {
            top: frame.y,
            left: frame.x,
            ..iced::Padding::ZERO
        });
    Some(placed.into())
}

/// At most the compact padding (6), so the grips never cover the header or the screen.
const GRIP_EDGE: f32 = 6.0;
const GRIP_CORNER: f32 = 16.0;

/// While the window is moved or resized: every cursor move and the release, wherever the
/// cursor is.
pub fn place_events(
    event: iced::Event,
    _: iced::event::Status,
    _: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Msg::Place(PlaceMsg::Move(position)).into())
        }
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
        | iced::Event::Mouse(mouse::Event::CursorLeft) => Some(Msg::Place(PlaceMsg::End).into()),
        _ => None,
    }
}

/// The screen with the pointers on it. Mouse positions go out as fractions of the picture.
/// Where a picture of `size` sits in `bounds` (fitted, centred).
fn fit(size: Size, bounds: Size) -> Rectangle {
    let scale = (bounds.width / size.width).min(bounds.height / size.height);
    let (w, h) = (size.width * scale, size.height * scale);
    Rectangle::new(
        Point::new((bounds.width - w) / 2.0, (bounds.height - h) / 2.0),
        Size::new(w, h),
    )
}

struct Overlay<'a> {
    size: Size,
    pointers: &'a Pointers,
    presenter: &'a str,
    me: Option<&'a str>,
    pointer_on: bool,
    hover: Option<(f32, f32)>,
    style: &'a PointerStyle,
    now: Instant,
    mode: ViewMode,
}

/// What the screen's canvas remembers: whether the cursor is over the picture, and the last
/// click, for a double click.
#[derive(Default)]
struct OverlayState {
    inside: bool,
    clicked: Option<Instant>,
}

/// Two clicks within this are a double click.
const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);

impl Overlay<'_> {
    /// Where the picture sits in the canvas (fitted, centred).
    fn fit(&self, bounds: Size) -> Rectangle {
        fit(self.size, bounds)
    }

    fn at(&self, bounds: Rectangle, cursor: Cursor) -> Option<(f32, f32, Rectangle)> {
        let p = cursor.position_in(bounds)?;
        let r = self.fit(bounds.size());
        r.contains(p)
            .then_some(((p.x - r.x) / r.width, (p.y - r.y) / r.height, r))
    }
}

impl canvas::Program<Message> for Overlay<'_> {
    type State = OverlayState;

    fn update(
        &self,
        state: &mut OverlayState,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Message>> {
        let iced::Event::Mouse(event) = event else {
            return None;
        };
        match event {
            mouse::Event::CursorMoved { .. } => match self.at(bounds, cursor) {
                Some((x, y, _)) => {
                    state.inside = true;
                    Some(Action::publish(Msg::PointerMove(x, y).into()))
                }
                None if state.inside => {
                    state.inside = false;
                    Some(Action::publish(Msg::PointerLeave.into()))
                }
                None => None,
            },
            mouse::Event::CursorLeft if state.inside => {
                state.inside = false;
                Some(Action::publish(Msg::PointerLeave.into()))
            }
            // Without your pointer on it, a double click puts it full screen and back.
            mouse::Event::ButtonPressed(mouse::Button::Left)
                if !self.pointer_on && cursor.is_over(bounds) =>
            {
                let now = Instant::now();
                if state
                    .clicked
                    .is_some_and(|at| now.saturating_duration_since(at) < DOUBLE_CLICK)
                {
                    state.clicked = None;
                    let to = if self.mode == ViewMode::Screen {
                        ViewMode::App
                    } else {
                        ViewMode::Screen
                    };
                    Some(Action::publish(Msg::Mode(to).into()).and_capture())
                } else {
                    state.clicked = Some(now);
                    None
                }
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) if self.pointer_on => {
                let (x, y, r) = self.at(bounds, cursor)?;
                Some(
                    Action::publish(Msg::PointerDown(x, y, r.width, r.height).into()).and_capture(),
                )
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) if self.pointer_on => {
                Some(Action::publish(Msg::PointerUp.into()))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &OverlayState,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: Cursor,
    ) -> Vec<Geometry> {
        let r = self.fit(bounds.size());
        let mut frame = Frame::new(renderer, bounds.size());
        let to = |x: f64, y: f64| Point::new(r.x + x as f32 * r.width, r.y + y as f32 * r.height);
        for stroke in self.pointers.strokes(self.presenter) {
            let path = Path::new(|b| {
                for (i, (x, y)) in stroke.points.iter().enumerate() {
                    if i == 0 {
                        b.move_to(to(*x, *y));
                    } else {
                        b.line_to(to(*x, *y));
                    }
                }
            });
            frame.stroke(
                &path,
                Stroke::default()
                    .with_width(3.0)
                    .with_color(hex(&stroke.color)),
            );
        }
        for p in self.pointers.pointers(self.presenter, self.me) {
            pointer(
                &mut frame,
                to(p.x, p.y),
                &p.name,
                p.emoji.as_deref(),
                p.color.as_deref(),
            );
        }
        if self.pointer_on
            && let Some((x, y)) = self.hover
        {
            let (emoji, color) = match self.style {
                PointerStyle::Emoji(e) => (Some(e.as_str()), None),
                PointerStyle::Color(c) => (None, Some(c.as_str())),
            };
            pointer(&mut frame, to(x as f64, y as f64), "You", emoji, color);
        }
        for (emoji, x, y) in self.pointers.stamps(self.presenter, self.me, self.now) {
            frame.fill_text(canvas::Text {
                content: emoji,
                position: to(x, y),
                size: 40.0.into(),
                font: theme::EMOJI,
                ..canvas::Text::default()
            });
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _: &OverlayState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if self.pointer_on && self.at(bounds, cursor).is_some() {
            mouse::Interaction::Hidden
        } else {
            mouse::Interaction::default()
        }
    }
}

/// A pointer: an emoji, or a coloured dot, with the person's name beside it.
fn pointer(frame: &mut Frame, at: Point, name: &str, emoji: Option<&str>, color: Option<&str>) {
    match emoji {
        Some(e) => frame.fill_text(canvas::Text {
            content: e.to_string(),
            position: Point::new(at.x - 10.0, at.y - 10.0),
            size: 20.0.into(),
            font: theme::EMOJI,
            ..canvas::Text::default()
        }),
        None => {
            frame.fill(&Path::circle(at, 7.0), Color::WHITE);
            frame.fill(
                &Path::circle(at, 5.5),
                hex(color.unwrap_or(kumo_core::space::pointer::DEFAULT_COLOR)),
            );
        }
    }
    if !name.is_empty() {
        let label = Point::new(at.x + 12.0, at.y + 6.0);
        let w = 7.0 * name.chars().count() as f32 + 10.0;
        frame.fill(
            &Path::rounded_rectangle(label, Size::new(w, 18.0), 4.0.into()),
            Color::from_rgba(0.0, 0.0, 0.0, 0.7),
        );
        frame.fill_text(canvas::Text {
            content: name.to_string(),
            position: Point::new(label.x + 5.0, label.y + 3.0),
            size: 12.0.into(),
            color: Color::WHITE,
            ..canvas::Text::default()
        });
    }
}

/// The dock's Record: opens the choice of Kumospace's cloud recording or Better Kumo's local
/// one; red while either records.
pub fn record_item<'a>(_app: &'a App, m: &'a Main, compact: bool) -> Element<'a, Message> {
    let p = &m.present;
    let on = p.recording.is_some() || p.local.as_ref().is_some_and(|l| l.recording());
    crate::ui::office::dock_item(
        if on { Icon::Square } else { Icon::CircleDot },
        if on { "Recording" } else { "Record" },
        if on { t().destructive } else { t().foreground },
        Some(Msg::ToggleRecordMenu.into()),
        on || p.menu == Some(DockMenu::Record),
        Some("Record the call: in Kumospace, or locally with Better Kumo"),
        compact,
    )
}

/// Whether Present and Record can use the call now, or offer to join it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallReady {
    Joined,
    /// Calls are off: one click joins.
    Off,
    /// Joining, failed, or no calls in this build: the reason.
    Waiting(&'static str),
}

pub fn call_ready(app: &App) -> CallReady {
    if crate::calls::AVAILABLE && !app.settings.join_calls {
        return CallReady::Off;
    }
    match crate::ui::office::call_hint(app) {
        None => CallReady::Joined,
        Some(why) => CallReady::Waiting(why),
    }
}

/// The line under the join offer.
pub const JOIN_NOTE: &str = "Colleagues will see you in the call";

fn join_button<'a>() -> Element<'a, Message> {
    button(
        text("Join the call")
            .size(theme::TEXT_SM)
            .font(theme::MEDIUM),
    )
    .padding([5, 12])
    .style(theme::primary)
    .on_press(Msg::JoinCall.into())
    .into()
}

fn menu_header<'a>(title: &'a str) -> Element<'a, Message> {
    row![
        text(title)
            .size(theme::TEXT)
            .font(theme::SEMIBOLD)
            .width(Length::Fill),
        button(icon(Icon::X, 14.0, t().muted))
            .padding(4)
            .style(theme::floating_button(false))
            .on_press(Msg::CloseMenu.into()),
    ]
    .align_y(Alignment::Center)
    .into()
}

/// One choice: an icon, its title and state, and its action on the right.
fn option<'a>(
    glyph: Icon,
    color: Color,
    title: &'a str,
    lines: Vec<Element<'a, Message>>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut body = column![sel::label(title).font(theme::MEDIUM)].spacing(2);
    for l in lines {
        body = body.push(l);
    }
    let mut line = row![
        container(icon(glyph, 15.0, color)).padding([2, 0]),
        body.width(Length::Fill)
    ]
    .spacing(10)
    .align_y(Alignment::Start);
    if let Some(a) = action {
        line = line.push(a);
    }
    container(line).padding([7, 8]).into()
}

fn action<'a>(label: &'a str, msg: Option<Message>, danger: bool) -> Element<'a, Message> {
    button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
        .padding([5, 12])
        .style(if danger {
            theme::ghost_danger
        } else {
            theme::outline
        })
        .on_press_maybe(msg)
        .into()
}

/// What Present or Record has open above the dock: the offer to join the call, or Record's
/// choice of recording.
pub fn dock_menu<'a>(app: &'a App, m: &'a Main) -> Option<Element<'a, Message>> {
    let body: Element<_> = match m.present.menu? {
        DockMenu::JoinToPresent => column![
            menu_header("Present your screen"),
            sel::muted("You are not in the call. Join it to present."),
            sel::subtle(JOIN_NOTE),
            Space::new().height(4),
            row![
                join_button(),
                action("Not now", Some(Msg::CloseMenu.into()), false)
            ]
            .spacing(8),
        ]
        .spacing(4)
        .width(300)
        .into(),
        DockMenu::Record => record_menu(app, m),
    };
    Some(opaque(
        container(body).padding(10).style(theme::popover(1.0)),
    ))
}

fn record_menu<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let p = &m.present;
    let ready = call_ready(app);
    let mut list = column![menu_header("Record")].spacing(2).width(340);
    if ready == CallReady::Off {
        list = list.push(
            container(
                row![
                    column![
                        tinted("You are not in the call", theme::TEXT_SM, None).font(theme::MEDIUM),
                        sel::subtle(JOIN_NOTE),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    join_button(),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 8]),
        );
    }

    let (lines, act): (Vec<Element<_>>, Option<Element<_>>) = match (&p.recording, ready) {
        (Some(r), _) => (
            vec![
                selectable(
                    format!("Recording {}", crate::present::elapsed(r.since)),
                    theme::TEXT_SM,
                    t().destructive,
                )
                .into(),
            ],
            Some(action("Stop", Some(Msg::ToggleRecord.into()), true)),
        ),
        (None, CallReady::Joined) => (
            vec![sel::subtle("You and the people you hear, saved 30 days").into()],
            Some(action("Start", Some(Msg::ToggleRecord.into()), false)),
        ),
        (None, CallReady::Off) => (
            vec![sel::subtle("Join the call to record").into()],
            Some(action("Start", None, false)),
        ),
        (None, CallReady::Waiting(why)) => (
            vec![sel::subtle(why).into()],
            Some(action("Start", None, false)),
        ),
    };
    list = list.push(option(
        Icon::CircleDot,
        if p.recording.is_some() {
            t().destructive
        } else {
            t().muted
        },
        "Kumospace recording",
        lines,
        act,
    ));
    list = list.push(crate::ui::widgets::hline());

    // Better Kumo's local recording (the bundled Relay's meetings service).
    let now_ms = kumo_core::platform::now_ms() as i64;
    let meetings_page = || Some(Message::OpenRelaySettings);
    let (lines, act): (Vec<Element<_>>, Option<Element<_>>) = match &p.local {
        None => (vec![sel::subtle(local_unavailable(app)).into()], None),
        Some(l) if !l.installed() => (
            vec![
                sel::subtle(l.line(now_ms)).into(),
                sel::subtle("Install it in Settings → Recordings").into(),
            ],
            Some(action("Open settings", meetings_page(), false)),
        ),
        Some(l) => {
            let mut lines: Vec<Element<_>> = vec![
                selectable(
                    l.phase_line(now_ms),
                    theme::TEXT_SM,
                    if l.recording() {
                        t().destructive
                    } else if l.paused() {
                        t().primary
                    } else {
                        t().muted
                    },
                )
                .into(),
            ];
            if let Some(percent) = l.model_download {
                lines.push(sel::subtle(format!("Speech model {percent}%")).into());
            }
            if l.auto_start {
                lines.push(sel::subtle("Automatic recording is on").into());
            }
            if let Some(problem) = &l.problem {
                lines.push(selectable(problem.clone(), theme::TEXT_XS, t().destructive).into());
            }
            let busy = p.local_busy;
            let on = |m: Msg| (!busy).then_some(Message::from(m));
            let act: Element<_> = if l.recording() || l.paused() {
                let (label, step) = if l.paused() {
                    ("Continue", LocalAction::Continue)
                } else {
                    ("Pause", LocalAction::Pause)
                };
                row![
                    action(label, on(Msg::Local(step)), false),
                    action("Stop", on(Msg::StopLocal), true),
                ]
                .spacing(6)
                .into()
            } else {
                action("Start", on(Msg::StartLocal), false)
            };
            (lines, Some(act))
        }
    };
    list = list.push(option(
        Icon::Mic,
        if p.local.as_ref().is_some_and(|l| l.recording()) {
            t().destructive
        } else {
            t().muted
        },
        "Local recording (Better Kumo)",
        lines,
        act,
    ));
    if p.local
        .as_ref()
        .is_some_and(|l| l.recording() || l.paused())
    {
        list = list.push(
            container(
                row![
                    text_input("A note for the transcript", &p.local_note)
                        .on_input(|v| Msg::LocalNote(v).into())
                        .on_submit(Msg::Local(LocalAction::Note(String::new())).into())
                        .size(theme::TEXT_SM)
                        .padding([5, 8])
                        .style(theme::input),
                    action(
                        "Add note",
                        (!p.local_busy && !p.local_note.trim().is_empty())
                            .then_some(Msg::Local(LocalAction::Note(String::new())).into()),
                        false,
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([0, 8]),
        );
    }
    if let Some(l) = p
        .local
        .as_ref()
        .filter(|l| l.transcription.is_some() || l.transcription_paused)
    {
        let (label, step) = if l.transcription_paused {
            ("Resume", LocalAction::ResumeTranscription)
        } else {
            ("Pause", LocalAction::PauseTranscription)
        };
        list = list.push(
            container(
                row![
                    sel::subtle(
                        l.transcription
                            .clone()
                            .unwrap_or_else(|| { "Transcription paused".into() })
                    )
                    .width(Length::Fill),
                    action(
                        label,
                        (!p.local_busy).then_some(Msg::Local(step).into()),
                        false
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([4, 8]),
        );
    }
    if p.local.as_ref().is_some_and(|l| l.installed()) {
        list = list.push(
            container(
                button(text("Recording settings").size(theme::TEXT_XS))
                    .padding(0)
                    .style(theme::link)
                    .on_press(Message::OpenRelaySettings),
            )
            .padding([0, 8]),
        );
    }
    list.into()
}

/// Why there is no local recorder to show.
fn local_unavailable(app: &App) -> String {
    match app.backend.bundled.error() {
        Some(e) => e,
        None => "Waiting for phones and agents (the bundled Relay) to start".into(),
    }
}

/// Who records the call now: you (with the time), others, or Better Kumo's local recorder;
/// the first shows, and the mouse over it unfolds the rest.
pub fn recording_chip<'a>(app: &'a App, m: &'a Main) -> Option<Element<'a, Message>> {
    // Someone else's recording is yours only while its starter is in your earshot: it goes
    // when you walk away and comes back when you return.
    let others = m.present.others_recording.iter().filter_map(|r| {
        let t = r.near(&app.call.tiles)?;
        let who = if t.name.is_empty() { &r.who } else { &t.name };
        Some(format!("{who} is recording"))
    });
    let mut lines = Vec::new();
    if let Some(r) = &m.present.recording {
        lines.push(format!("Recording {}", crate::present::elapsed(r.since)));
    }
    lines.extend(others);
    if let Some(l) = m
        .present
        .local
        .as_ref()
        .filter(|l| l.recording() || l.paused())
    {
        lines.push(format!(
            "Local · {}",
            l.line(kumo_core::platform::now_ms() as i64)
        ));
    }
    const GAP: f32 = 6.0;
    let mut lines = lines.into_iter().map(recording_line);
    let head = lines.next()?;
    let more: Vec<Element<_>> = lines.collect();
    if more.is_empty() {
        return Some(
            container(head)
                .padding([6, 12])
                .style(theme::floating)
                .into(),
        );
    }
    Some(
        crate::ui::motion::unfold(head, column(more).spacing(GAP), theme::floating)
            .padding([6, 12])
            .spacing(GAP)
            .into(),
    )
}

fn recording_line<'a>(line: String) -> Element<'a, Message> {
    row![
        container(Space::new().width(8).height(8)).style(|_: &Theme| container::Style {
            background: Some(t().destructive.into()),
            border: iced::Border {
                radius: 4.0.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        }),
        text(line).size(theme::TEXT_SM).font(theme::MEDIUM),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// Settings → Recordings: the space's recordings, newest first, to download.
pub fn recordings_section<'a>(m: &'a Main) -> Element<'a, Message> {
    let p = &m.present;
    let toggle = button(
        text(if p.recordings_open {
            "Hide"
        } else {
            "Show recordings"
        })
        .size(theme::TEXT_SM),
    )
    .padding([5, 10])
    .style(theme::outline)
    .on_press(Msg::ToggleRecordings.into());
    let mut list = column![
        row![
            sel::subtle("Recordings are saved for 30 days"),
            Space::new().width(Length::Fill),
            toggle
        ]
        .align_y(Alignment::Center)
        // Aligned with the rows' padding.
        .padding([0, 8])
    ]
    .spacing(2);
    if p.recordings_open {
        match &p.recordings {
            None => list = list.push(container(sel::muted("Loading…")).padding([6, 8])),
            Some(Err(e)) => {
                list = list.push(
                    container(sel::muted(format!("Could not load recordings: {e}")))
                        .padding([6, 8]),
                )
            }
            Some(Ok(items)) if items.is_empty() => {
                list = list.push(container(sel::muted("No Recordings")).padding([6, 8]))
            }
            Some(Ok(items)) => {
                let floors = &m.office.map.floors;
                // While the fold is closed, the recording a link opened stays shown.
                let (shown, older) = crate::ui::widgets::fold_recordings(items, |r| {
                    !p.older_recordings && p.shown_recording.as_deref() == Some(r.id.as_str())
                });
                let entry = |r: &'a kumo_core::recording::Recording| -> Element<'a, Message> {
                    let when = r
                        .start_timestamp
                        .map(|s| {
                            let ms = (s * 1000.0) as i64;
                            format!(
                                "{}, {}",
                                crate::ui::widgets::day(ms),
                                crate::ui::widgets::clock(ms)
                            )
                        })
                        .unwrap_or_else(|| "Unknown start time".into());
                    let floor = r
                        .room_id
                        .as_deref()
                        .and_then(|id| floors.iter().find(|f| f.id == id))
                        .map(|f| f.name.clone())
                        .unwrap_or_default();
                    let mut details = vec![floor];
                    if let Some(d) = r.duration_label() {
                        details.push(d);
                    }
                    if r.firebase_uid.as_deref() != m.office.self_uid.as_deref()
                        && let Some(by) = r
                            .firebase_uid
                            .as_deref()
                            .and_then(|uid| m.office.person_by_uid(uid))
                    {
                        details.push(format!("Shared by {}", by.name));
                    }
                    let details: Vec<String> =
                        details.into_iter().filter(|d| !d.is_empty()).collect();
                    let opened = p.shown_recording.as_deref() == Some(r.id.as_str());
                    container(
                        row![
                            column![
                                sel::label(when).font(theme::MEDIUM),
                                sel::subtle(details.join(" · "))
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            crate::ui::widgets::icon_button(
                                Icon::Download,
                                Some(Msg::Download(r.id.clone()).into()),
                                "Download",
                            )
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 8])
                    .style(move |_: &Theme| container::Style {
                        background: opened.then(|| t().selected.into()),
                        border: iced::Border {
                            radius: 8.0.into(),
                            ..iced::Border::default()
                        },
                        ..container::Style::default()
                    })
                    .into()
                };
                for r in shown {
                    list = list.push(entry(r));
                }
                if !older.is_empty() {
                    list = list.push(crate::ui::widgets::older_recordings(
                        older.len(),
                        p.older_recordings,
                        Msg::ToggleOlderRecordings.into(),
                    ));
                    if p.older_recordings {
                        for r in older {
                            list = list.push(entry(r));
                        }
                    }
                }
                if let Some(id) = &p.shown_recording
                    && !items.iter().any(|r| &r.id == id)
                {
                    list = list.push(
                        container(sel::muted(
                            "The recording you opened is not in this space's list: it may be \
                             another space's, or older than 30 days.",
                        ))
                        .padding([6, 8]),
                    );
                }
            }
        }
    }
    scrollable(list).height(Length::Shrink).into()
}

/// The resolution your screen is shared at, changed while sharing.
fn quality_picker<'a>(chosen: crate::settings::ScreenQuality) -> Element<'a, Message> {
    let buttons = row(crate::settings::ScreenQuality::ALL.map(|q| {
        button(text(q.label()).size(theme::TEXT_SM))
            .padding([4, 9])
            .style(theme::segment(q == chosen))
            .on_press(Message::ScreenQuality(q))
            .into()
    }))
    .spacing(2);
    tip(
        buttons,
        "The resolution your screen is sent at: lower takes less memory and processor, Full \
         keeps small text sharp",
        iced::widget::tooltip::Position::Bottom,
    )
}

/// Show or hide your pointer on someone else's screen.
fn pointer_button<'a>(pointer_on: bool, pointer_label: &'a str) -> Element<'a, Message> {
    tip(
        button(
            row![
                icon(
                    Icon::MousePointer,
                    14.0,
                    if pointer_on { t().primary } else { t().muted }
                ),
                text(pointer_label).size(theme::TEXT_SM)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 9])
        .style(theme::outline)
        .on_press(Msg::TogglePointer.into()),
        "Your pointer on the screen for everyone watching: a colour draws, an emoji stamps",
        iced::widget::tooltip::Position::Bottom,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hex_colours() {
        assert_eq!(hex("#EF4444"), Color::from_rgb8(0xEF, 0x44, 0x44));
        assert_eq!(hex("nope"), Color::from_rgb8(0xAF, 0xAF, 0xAF));
    }
}
