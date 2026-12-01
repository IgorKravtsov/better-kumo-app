//! The mini-map: the whole Floor at a glance (rooms, people, what the map shows), in the
//! map's bottom right corner. A click moves the view there. Drawn from rectangles and dots
//! only, so it costs no textures.

use std::collections::HashMap;

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};
use kumo_core::space::FloorMap;

use crate::app::Message;
use crate::theme;
use crate::ui::map::Camera;

pub const WIDTH: f32 = 200.0;

pub struct MiniMap<'a> {
    pub map: &'a FloorMap,
    pub positions: &'a HashMap<String, Point>,
    pub camera: Camera,
    /// The big map's size on screen, for the "you are looking here" frame.
    pub view: Size,
}

/// The mini-map's height for a Floor, keeping its proportions within sane bounds.
pub fn height(map: &FloorMap) -> f32 {
    map.current_floor()
        .filter(|f| f.width > 0.0)
        .map_or(120.0, |f| {
            (WIDTH * (f.height / f.width) as f32).clamp(80.0, 180.0)
        })
}

/// World ↔ mini-map: a uniform scale, centred.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fit {
    scale: f32,
    offset: Point,
}

impl Fit {
    fn new(floor: Size, bounds: Size) -> Option<Self> {
        if floor.width <= 0.0 || floor.height <= 0.0 {
            return None;
        }
        let scale = (bounds.width / floor.width).min(bounds.height / floor.height);
        Some(Self {
            scale,
            offset: Point::new(
                (bounds.width - floor.width * scale) / 2.0,
                (bounds.height - floor.height * scale) / 2.0,
            ),
        })
    }

    fn to_mini(self, world: Point) -> Point {
        Point::new(
            self.offset.x + world.x * self.scale,
            self.offset.y + world.y * self.scale,
        )
    }

    fn to_world(self, mini: Point) -> Point {
        Point::new(
            (mini.x - self.offset.x) / self.scale,
            (mini.y - self.offset.y) / self.scale,
        )
    }

    fn rect(self, x: f64, y: f64, w: f64, h: f64) -> Rectangle {
        Rectangle::new(
            self.to_mini(Point::new(x as f32, y as f32)),
            Size::new(w as f32 * self.scale, h as f32 * self.scale),
        )
    }
}

impl MiniMap<'_> {
    fn fit(&self, bounds: Size) -> Option<Fit> {
        let floor = self.map.current_floor()?;
        Fit::new(Size::new(floor.width as f32, floor.height as f32), bounds)
    }
}

impl canvas::Program<Message> for MiniMap<'_> {
    type State = bool;

    fn update(
        &self,
        dragging: &mut bool,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Message>> {
        let iced::Event::Mouse(event) = event else {
            return None;
        };
        let jump = |at: Point| {
            let world = self.fit(bounds.size())?.to_world(at);
            Some(Action::publish(Message::MiniMapJump(world)).and_capture())
        };
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let at = cursor.position_in(bounds)?;
                *dragging = true;
                jump(at)
            }
            mouse::Event::CursorMoved { .. } if *dragging => jump(cursor.position_in(bounds)?),
            mouse::Event::ButtonReleased(mouse::Button::Left) if *dragging => {
                *dragging = false;
                Some(Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _dragging: &bool,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let (Some(fit), Some(floor)) = (self.fit(size), self.map.current_floor()) else {
            return vec![frame.into_geometry()];
        };
        let r = fit.rect(0.0, 0.0, floor.width, floor.height);
        frame.fill_rectangle(r.position(), r.size(), theme::FLOOR_BASE);
        let mut zones: Vec<_> = self.map.zones.values().collect();
        zones.sort_by(|a, b| a.id.cmp(&b.id));
        for z in zones {
            let r = fit.rect(z.x, z.y, z.width, z.height);
            let fill = if z.open {
                theme::ZONE_FILL
            } else {
                // A closed room, darker, as the glyph on its Door says on the big map.
                Color::from_rgb(0.80, 0.77, 0.72)
            };
            frame.fill_rectangle(r.position(), r.size(), fill);
            frame.stroke(
                &Path::rectangle(r.position(), r.size()),
                Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::ZONE_EDGE),
            );
        }
        let primary = theme::t().primary;
        let mut me = None;
        for a in self.map.avatars_here() {
            let p = self
                .positions
                .get(&a.id)
                .copied()
                .unwrap_or(Point::new(a.x as f32, a.y as f32));
            if a.is_self {
                me = Some(fit.to_mini(p));
                continue;
            }
            let at = fit.to_mini(p);
            frame.fill(&Path::circle(at, 3.0), Color::WHITE);
            frame.fill(&Path::circle(at, 2.0), theme::INK);
        }
        if let Some(at) = me {
            frame.fill(&Path::circle(at, 4.5), Color::WHITE);
            frame.fill(&Path::circle(at, 3.5), primary);
        }
        // What the big map shows.
        let cam = self.camera;
        let (w, h) = (self.view.width / cam.zoom, self.view.height / cam.zoom);
        let view = fit.rect(
            f64::from(cam.center.x - w / 2.0),
            f64::from(cam.center.y - h / 2.0),
            f64::from(w),
            f64::from(h),
        );
        if let Some(view) = view.intersection(&Rectangle::new(Point::ORIGIN, size)) {
            frame.stroke(
                &Path::rectangle(view.position(), view.size()),
                Stroke::default().with_width(1.5).with_color(primary),
            );
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _dragging: &bool,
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

    #[test]
    fn fits_the_floor_and_maps_back() {
        let fit = Fit::new(Size::new(4000.0, 2000.0), Size::new(200.0, 140.0)).unwrap();
        assert!((fit.scale - 0.05).abs() < 1e-6);
        assert_eq!(fit.offset, Point::new(0.0, 20.0));
        let w = Point::new(1234.0, 567.0);
        assert!(fit.to_world(fit.to_mini(w)).distance(w) < 0.01);
        assert!(Fit::new(Size::ZERO, Size::new(10.0, 10.0)).is_none());
    }
}
