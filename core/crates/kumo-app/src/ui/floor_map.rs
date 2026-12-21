//! The Map window (`M`), as in the official app (`SpacePage`, 2026-12-02): the whole Floor in
//! a window titled "Map", everyone on it as a badge with their initials, their name on hover,
//! and a click walks there. The official app shows the Floor's server-rendered thumbnail; Kumo
//! draws the Floor itself with the main map's pictures, so the overview is never out of date and
//! costs no download. It is drawn once into its own caches (see `Main::redraw_overview`); only the
//! badges are drawn again as people move.
//!
//! Also here: how far the main map zooms out and pans, so the Floor never shrinks to a speck or
//! drifts out of view.

use std::collections::HashMap;

use iced::alignment;
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{Canvas, button, column, container, row, stack, text};
use iced::{Alignment, Color, Element, Length, Padding, Point, Rectangle, Renderer, Size, Theme};
use kumo_core::space::{Avatar, FloorMap};

use crate::app::{App, Main, Message};
use crate::icons::{Icon, icon};
use crate::theme::{self, t};
use crate::ui::map::{Camera, FloorView, Layer, MAX_ZOOM, MIN_ZOOM, MapEvent, initials};

/// Screen pixels kept around the Floor at the farthest zoom.
const MARGIN: f32 = 48.0;
/// The official window's widest picture (640) and the padding around it (8).
const MAX_WIDTH: f32 = 656.0;
const PADDING: f32 = 8.0;
const TITLE_HEIGHT: f32 = 44.0;
const BADGE_FONT: f32 = 11.0;
const BADGE_HEIGHT: f32 = 20.0;
const NAME_FONT: f32 = 10.0;

/// At the farthest zoom the Floor fills this fraction of the view, so it can be dragged clear
/// of the call dock and the panels over the map.
const PAST_FIT: f32 = 0.6;

/// The farthest the map zooms out in a `view`: [`PAST_FIT`] × the zoom that fits the Floor
/// with [`MARGIN`] around it (no more than 1).
pub fn min_zoom(view: Size, floor: Size) -> f32 {
    if floor.width <= 0.0 || floor.height <= 0.0 || view.width <= 0.0 || view.height <= 0.0 {
        return MIN_ZOOM;
    }
    let fit = ((view.width - 2.0 * MARGIN).max(1.0) / floor.width)
        .min((view.height - 2.0 * MARGIN).max(1.0) / floor.height);
    // A small Floor need not be blown up to fill the window.
    (fit.min(1.0) * PAST_FIT).max(MIN_ZOOM)
}

/// `cam` within the limits: zoom in [[`min_zoom`], [`MAX_ZOOM`]], and on each axis the Floor's
/// edges no more than [`MARGIN`] inside the view where it is larger than the view less the
/// margins. Where it is smaller, `centred` keeps it in the middle (the camera following you);
/// otherwise it may sit anywhere at least [`MARGIN`] inside the view (the user moved it).
pub fn clamp(cam: Camera, view: Size, floor: Size, centred: bool) -> Camera {
    if floor.width <= 0.0 || floor.height <= 0.0 || view.width <= 0.0 || view.height <= 0.0 {
        return cam;
    }
    let zoom = cam.zoom.clamp(min_zoom(view, floor), MAX_ZOOM);
    let axis = |center: f32, view: f32, floor: f32| {
        let half = view / 2.0 / zoom;
        let margin = MARGIN / zoom;
        let (a, b) = (half - margin, floor - half + margin);
        if a >= b && centred {
            floor / 2.0
        } else {
            center.clamp(a.min(b), a.max(b))
        }
    };
    Camera {
        zoom,
        center: Point::new(
            axis(cam.center.x, view.width, floor.width),
            axis(cam.center.y, view.height, floor.height),
        ),
    }
}

/// Whether the Floor at `zoom` fits in `view` with [`MARGIN`] around it.
#[cfg(test)]
fn fits(zoom: f32, view: Size, floor: Size) -> bool {
    floor.width * zoom + 2.0 * MARGIN <= view.width
        && floor.height * zoom + 2.0 * MARGIN <= view.height
}

/// `cam` zoomed by `factor` around `anchor` (on screen), within the limits. The zoom is limited
/// before anchoring: past the limit the centre would still shift, sliding the Floor toward the
/// cursor at every step of a pinch.
pub fn zoom_at(cam: Camera, view: Size, floor: Size, anchor: Point, factor: f32) -> Camera {
    let mut out = cam;
    let factor = if cam.zoom > 0.0 && floor.width > 0.0 && floor.height > 0.0 {
        (cam.zoom * factor).clamp(min_zoom(view, floor), MAX_ZOOM) / cam.zoom
    } else {
        factor
    };
    out.zoom_at(view, anchor, factor);
    clamp(out, view, floor, false)
}

/// The picture's scale: as wide as the window allows (at most [`MAX_WIDTH`]), and no taller
/// than `room`'s height.
fn scale(floor: Size, room: Size) -> f32 {
    let width = (room.width - 2.0 * PADDING).min(MAX_WIDTH - 2.0 * PADDING);
    let height = room.height - 2.0 * PADDING - TITLE_HEIGHT;
    (width / floor.width).min(height / floor.height).max(0.01)
}

/// The window, in `room` (the space the map leaves it), or `None` without a Floor.
pub fn window<'a>(app: &'a App, m: &'a Main, room: Size) -> Option<Element<'a, Message>> {
    let map = &m.office.map;
    let floor = map.current_floor()?;
    let floor = Size::new(floor.width as f32, floor.height as f32);
    if floor.width <= 0.0 || floor.height <= 0.0 {
        return None;
    }
    let scale = scale(floor, room);
    let size = Size::new(floor.width * scale, floor.height * scale);
    let camera = Camera {
        center: Point::new(floor.width / 2.0, floor.height / 2.0),
        zoom: scale,
    };
    let layer = |layer: Layer| -> Element<'a, Message> {
        Element::from(
            Canvas::new(FloorView {
                map,
                images: &app.images,
                videos: &m.videos,
                speaking: &app.speaking,
                people: &m.office.people,
                mic_off: &app.mic_off,
                presenting: &app.presenting,
                recording: &app.recording,
                viewing: None,
                camera,
                floor_cache: &m.overview_floor,
                overhead_cache: &m.overview_overhead,
                positions: &m.positions,
                selected: None,
                show_names: false,
                show_rooms: false,
                walk_target: None,
                sips: &m.sips,
                double_click_to_walk: false,
                layer,
                animate: false,
                host: false,
                build: None,
            })
            .width(size.width)
            .height(size.height),
        )
        .map(Message::Map)
    };
    let markers = Canvas::new(Markers {
        map,
        positions: &m.positions,
        scale,
        camera: m.camera,
        view: m.map_view.get(),
    })
    .width(size.width)
    .height(size.height);
    let picture = stack![
        layer(Layer::Floor),
        layer(Layer::Overhead),
        Element::from(markers).map(Message::Map),
    ];
    let title = row![
        text("Map")
            .size(theme::TITLE)
            .font(theme::SEMIBOLD)
            .width(Length::Fill),
        button(icon(Icon::X, 14.0, t().muted))
            .padding(4)
            .style(theme::plain)
            .on_press(Message::ToggleMiniMap),
    ]
    .align_y(Alignment::Center)
    .height(TITLE_HEIGHT)
    .padding(Padding {
        left: 14.0,
        right: 8.0,
        ..Padding::ZERO
    });
    Some(
        container(
            column![title, container(picture).padding(PADDING)].width(size.width + 2.0 * PADDING),
        )
        .clip(true)
        .style(theme::popover(1.0))
        .into(),
    )
}

/// The people on the Floor, the part of it the big map shows, and the clicks.
struct Markers<'a> {
    map: &'a FloorMap,
    positions: &'a HashMap<String, Point>,
    scale: f32,
    camera: Camera,
    view: Size,
}

impl Markers<'_> {
    fn at(&self, a: &Avatar) -> Point {
        let p = self
            .positions
            .get(&a.id)
            .copied()
            .unwrap_or(Point::new(a.x as f32, a.y as f32));
        Point::new(p.x * self.scale, p.y * self.scale)
    }

    /// Back to front: others, then you on top.
    fn order(&self) -> Vec<&Avatar> {
        let mut people: Vec<&Avatar> = self.map.avatars_here().collect();
        people.sort_by(|a, b| a.is_self.cmp(&b.is_self).then(a.id.cmp(&b.id)));
        people
    }

    fn under(&self, at: Point) -> Option<&Avatar> {
        self.order()
            .into_iter()
            .rev()
            .find(|a| badge_rect(&badge_text(a), self.at(a)).contains(at))
    }
}

fn badge_text(a: &Avatar) -> String {
    initials(&a.name)
}

/// A text's width at `size`, near enough for the app's sans-serif.
fn text_width(s: &str, size: f32) -> f32 {
    s.chars().count() as f32 * size * 0.62
}

fn badge_rect(label: &str, center: Point) -> Rectangle {
    let w = (text_width(label, BADGE_FONT) + 12.0).max(BADGE_HEIGHT);
    Rectangle::new(
        Point::new(center.x - w / 2.0, center.y - BADGE_HEIGHT / 2.0),
        Size::new(w, BADGE_HEIGHT),
    )
}

/// The name under a badge.
fn name_rect(name: &str, badge: Rectangle) -> Rectangle {
    let w = text_width(name, NAME_FONT) + 10.0;
    Rectangle::new(
        Point::new(badge.center_x() - w / 2.0, badge.y + badge.height + 2.0),
        Size::new(w, NAME_FONT + 6.0),
    )
}

fn overlaps(r: &Rectangle, taken: &[Rectangle]) -> bool {
    taken.iter().any(|o| r.intersects(o))
}

fn plate(frame: &mut Frame, r: Rectangle, label: &str, size: f32, bg: Color, fg: Color) {
    frame.fill(
        &Path::rounded_rectangle(r.position(), r.size(), (r.height / 2.0).min(6.0).into()),
        bg,
    );
    frame.fill_text(Text {
        content: label.to_string(),
        position: r.center(),
        color: fg,
        size: size.into(),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

#[derive(Default)]
pub struct Hover {
    person: Option<String>,
}

impl canvas::Program<MapEvent> for Markers<'_> {
    type State = Hover;

    fn update(
        &self,
        hover: &mut Hover,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<MapEvent>> {
        let iced::Event::Mouse(event) = event else {
            return None;
        };
        match event {
            mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft => {
                let now = cursor
                    .position_in(bounds)
                    .and_then(|at| self.under(at))
                    .map(|a| a.id.clone());
                (now != hover.person).then(|| {
                    hover.person = now;
                    Action::request_redraw()
                })
            }
            // As in the official app, a click walks there, onto a badge as anywhere else.
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let at = cursor.position_in(bounds)?;
                let world = Point::new(at.x / self.scale, at.y / self.scale);
                Some(Action::publish(MapEvent::Walk(world)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        hover: &Hover,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let tk = t();
        // What the big map shows.
        if self.view.width > 0.0 {
            let cam = self.camera;
            let (w, h) = (self.view.width / cam.zoom, self.view.height / cam.zoom);
            let r = Rectangle::new(
                Point::new(
                    (cam.center.x - w / 2.0) * self.scale,
                    (cam.center.y - h / 2.0) * self.scale,
                ),
                Size::new(w * self.scale, h * self.scale),
            );
            if let Some(r) = r.intersection(&Rectangle::new(Point::ORIGIN, size)) {
                frame.stroke(
                    &Path::rounded_rectangle(r.position(), r.size(), 4.0.into()),
                    Stroke::default()
                        .with_width(1.5)
                        .with_color(theme::alpha(tk.primary, 0.8)),
                );
            }
        }
        let people = self.order();
        let hovered = hover
            .person
            .as_deref()
            .and_then(|id| people.iter().find(|a| a.id == id).copied());
        let badges: Vec<_> = people
            .iter()
            .map(|a| (*a, badge_rect(&badge_text(a), self.at(a))))
            .collect();
        // Names where they fit: you first, then the others, never over a badge or each other.
        let mut taken: Vec<Rectangle> = badges.iter().map(|(_, r)| *r).collect();
        let mut names = Vec::new();
        for (a, r) in badges.iter().rev() {
            if hovered.is_some_and(|h| h.id == a.id) {
                continue;
            }
            let name = if a.is_self { "You" } else { a.name.as_str() };
            let label = crate::ui::map::ellipsize(name, 18);
            let nr = name_rect(&label, *r);
            if !overlaps(&nr, &taken) {
                taken.push(nr);
                names.push((label.into_owned(), nr));
            }
        }
        for (label, r) in &names {
            plate(
                &mut frame,
                *r,
                label,
                NAME_FONT,
                theme::alpha(theme::ROOM_LABEL_BG, 0.55),
                Color::WHITE,
            );
        }
        for (a, r) in &badges {
            let bg = if a.is_self {
                tk.primary
            } else {
                theme::ROOM_LABEL_BG
            };
            let fg = if a.is_self {
                tk.on_primary
            } else {
                Color::WHITE
            };
            plate(
                &mut frame,
                *r,
                &badge_text(a),
                BADGE_FONT,
                theme::alpha(bg, 0.92),
                fg,
            );
        }
        if let Some(a) = hovered
            && let Some((_, r)) = badges.iter().find(|(b, _)| b.id == a.id)
        {
            frame.stroke(
                &Path::rounded_rectangle(r.position(), r.size(), 6.0.into()),
                Stroke::default().with_width(2.0).with_color(Color::WHITE),
            );
            let name = if a.is_self { "You" } else { a.name.as_str() };
            let mut nr = name_rect(name, *r);
            nr.height += 4.0;
            // Kept inside the picture at its edges.
            nr.x = nr.x.clamp(0.0, (size.width - nr.width).max(0.0));
            if nr.y + nr.height > size.height {
                nr.y = r.y - nr.height - 2.0;
            }
            plate(
                &mut frame,
                nr,
                name,
                NAME_FONT + 2.0,
                theme::ROOM_LABEL_BG,
                Color::WHITE,
            );
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _hover: &Hover,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOOR: Size = Size::new(3200.0, 3200.0);
    const VIEW: Size = Size::new(1000.0, 800.0);

    #[test]
    fn zooms_out_until_the_floor_fits_with_a_margin() {
        let z = min_zoom(VIEW, FLOOR);
        assert!((z - PAST_FIT * (800.0 - 2.0 * MARGIN) / 3200.0).abs() < 1e-6);
        let far = clamp(
            Camera {
                center: Point::new(9000.0, -500.0),
                zoom: 0.01,
            },
            VIEW,
            FLOOR,
            false,
        );
        assert_eq!(far.zoom, z);
        // Smaller than the view: free to move, but a MARGIN inside it (here bottom-left).
        let top_left = far.to_screen(VIEW, Point::ORIGIN);
        assert!((top_left.x - MARGIN).abs() < 0.01, "{top_left:?}");
        assert!((top_left.y + FLOOR.height * z - (VIEW.height - MARGIN)).abs() < 0.01);
        let middle = Camera {
            center: Point::new(1600.0, 1600.0),
            zoom: z,
        };
        assert_eq!(clamp(middle, VIEW, FLOOR, false), middle);
        // Following you, it stays in the middle.
        assert_eq!(
            clamp(Camera { zoom: 0.01, ..far }, VIEW, FLOOR, true),
            middle
        );
        // A tiny Floor is not blown up, and a degenerate one changes nothing.
        assert_eq!(min_zoom(VIEW, Size::new(100.0, 100.0)), PAST_FIT);
        let cam = Camera::default();
        assert_eq!(clamp(cam, Size::ZERO, FLOOR, false), cam);
    }

    #[test]
    fn panning_stops_a_margin_past_the_edge() {
        let zoom = 1.0;
        let cam = clamp(
            Camera {
                center: Point::new(-1000.0, 5000.0),
                zoom,
            },
            VIEW,
            FLOOR,
            true,
        );
        assert_eq!(cam.center.x, 500.0 - MARGIN);
        assert_eq!(cam.center.y, 3200.0 - 400.0 + MARGIN);
        let inside = Camera {
            center: Point::new(1200.0, 900.0),
            zoom,
        };
        assert_eq!(clamp(inside, VIEW, FLOOR, true), inside);
        assert_eq!(
            clamp(
                Camera {
                    zoom: 9.0,
                    ..inside
                },
                VIEW,
                FLOOR,
                false
            )
            .zoom,
            MAX_ZOOM
        );
    }

    #[test]
    fn a_zoom_keeps_the_point_under_the_cursor() {
        let anchor = Point::new(100.0, 100.0);
        let cam = Camera {
            center: Point::new(1600.0, 1600.0),
            zoom: 0.5,
        };
        let world = cam.to_world(VIEW, anchor);
        let near = zoom_at(cam, VIEW, FLOOR, anchor, 2.0);
        assert_eq!(near.zoom, 1.0);
        assert!(near.to_world(VIEW, anchor).distance(world) < 0.01);
    }

    #[test]
    fn a_zoom_out_at_the_limit_does_not_slide_the_floor() {
        let far = Camera {
            center: Point::new(1600.0, 1600.0),
            zoom: min_zoom(VIEW, FLOOR),
        };
        assert_eq!(zoom_at(far, VIEW, FLOOR, Point::new(10.0, 10.0), 0.9), far);
        assert!(fits(far.zoom, VIEW, FLOOR) && !fits(1.0, VIEW, FLOOR));
        // Below the limit (the window grew): out to the limit, the cursor's point kept.
        let below = Camera {
            zoom: far.zoom / 2.0,
            ..far
        };
        let anchor = Point::new(400.0, 300.0);
        let world = below.to_world(VIEW, anchor);
        let up = zoom_at(below, VIEW, FLOOR, anchor, 0.9);
        assert_eq!(up.zoom, far.zoom);
        assert!(up.to_world(VIEW, anchor).distance(world) < 0.01);
    }

    #[test]
    fn the_picture_fits_the_room_it_is_given() {
        let s = scale(FLOOR, Size::new(2000.0, 2000.0));
        assert!((s * FLOOR.width - (MAX_WIDTH - 2.0 * PADDING)).abs() < 0.01);
        let s = scale(FLOOR, Size::new(2000.0, 400.0));
        assert!((s * FLOOR.height - (400.0 - 2.0 * PADDING - TITLE_HEIGHT)).abs() < 0.01);
    }

    #[test]
    fn names_go_under_their_badge() {
        let b = badge_rect("AB", Point::new(50.0, 50.0));
        assert!(b.contains(Point::new(50.0, 50.0)));
        let n = name_rect("Ann Bell", b);
        assert!(n.y > b.y + b.height && (n.center_x() - b.center_x()).abs() < 0.01);
        assert!(overlaps(&n, &[n]) && !overlaps(&n, &[b]));
    }
}
