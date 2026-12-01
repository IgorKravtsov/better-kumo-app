//! The Floor, drawn on a canvas. World coordinates are Kumospace pixels; the camera maps them to
//! the screen. Three layers: the static Floor (background, rooms, walls, furniture) from a
//! cache that is redrawn only when the camera or the Floor changes, the avatars on every frame,
//! and overhead furniture on top.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Frame, Geometry, Path, Stroke, Text};
use iced::widget::image::FilterMethod;
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, Vector, alignment};
use kumo_core::space::{Avatar, FloorMap};

use crate::images::{Images, Key, Shape};
use crate::theme;

/// Avatars are this many world pixels across, as in the official app (a 160 px square with
/// a 40 px corner radius, `div._avatar` measured on 2026-12-01).
pub const AVATAR_SIZE: f32 = 160.0;
const AVATAR_CORNER: f32 = 0.25;
/// The avatar texture's side in pixels: sharp up to zoom ≈ 1.6 on a 1× screen.
pub const AVATAR_TEXTURE: u32 = 256;
/// Overhead furniture (lamps, plants hanging over desks) is drawn above people.
const OVERHEAD_ELEVATION: f64 = 11.0;
/// Textures are kept at this fraction of their world size (see `images`).
pub const TEXTURE_SCALE: f32 = 0.5;
pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 2.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub center: Point,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            center: Point::ORIGIN,
            zoom: 0.5,
        }
    }
}

impl Camera {
    pub fn to_screen(self, bounds: Size, world: Point) -> Point {
        Point::new(
            (world.x - self.center.x) * self.zoom + bounds.width / 2.0,
            (world.y - self.center.y) * self.zoom + bounds.height / 2.0,
        )
    }

    pub fn to_world(self, bounds: Size, screen: Point) -> Point {
        Point::new(
            (screen.x - bounds.width / 2.0) / self.zoom + self.center.x,
            (screen.y - bounds.height / 2.0) / self.zoom + self.center.y,
        )
    }

    fn rect(self, bounds: Size, cx: f64, cy: f64, w: f64, h: f64) -> Rectangle {
        let tl = self.to_screen(
            bounds,
            Point::new((cx - w / 2.0) as f32, (cy - h / 2.0) as f32),
        );
        Rectangle::new(tl, Size::new(w as f32 * self.zoom, h as f32 * self.zoom))
    }

    /// Zooms by `factor` keeping the world point under `anchor` (screen) in place.
    pub fn zoom_at(&mut self, bounds: Size, anchor: Point, factor: f32) {
        let before = self.to_world(bounds, anchor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_world(bounds, anchor);
        self.center += before - after;
    }
}

#[derive(Debug, Clone)]
pub enum MapEvent {
    Zoom {
        factor: f32,
        anchor: Point,
        size: Size,
    },
    Pan(Vector),
    Walk(Point),
    Person(String),
}

/// Image keys the Floor needs, at the sizes it draws them.
pub fn wanted_images(map: &FloorMap) -> Vec<Key> {
    let sprite = |url: &str, w: f64, h: f64| Key {
        url: url.to_string(),
        shape: Shape::Fit {
            w: ((w as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
            h: ((h as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
        },
    };
    let mut keys = Vec::new();
    for floor in map.floors.iter() {
        if let Some(t) = &floor.background {
            keys.push(sprite(&t.url, t.width, t.height));
        }
    }
    for zone in map.zones.values() {
        if let Some(t) = &zone.background {
            keys.push(sprite(&t.url, t.width, t.height));
        }
        for w in &zone.walls {
            keys.push(sprite(&w.texture_url, w.width, w.height));
        }
    }
    for f in map.furniture.iter() {
        keys.push(sprite(&f.image_url, f.img_width, f.img_height));
    }
    for a in map.avatars_here() {
        keys.push(avatar_key(&a.avatar_url));
    }
    keys
}

pub fn avatar_key(url: &str) -> Key {
    Key {
        url: url.to_string(),
        shape: Shape::Avatar {
            size: AVATAR_TEXTURE,
        },
    }
}

fn sprite_image<'a>(
    images: &'a Images,
    url: &str,
    w: f64,
    h: f64,
) -> Option<&'a crate::images::Loaded> {
    images.get(
        url,
        Shape::Fit {
            w: ((w as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
            h: ((h as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
        },
    )
}

pub struct FloorView<'a> {
    pub map: &'a FloorMap,
    pub images: &'a Images,
    pub camera: Camera,
    pub floor_cache: &'a Cache,
    pub overhead_cache: &'a Cache,
    pub positions: &'a HashMap<String, Point>,
    pub selected: Option<&'a str>,
    pub show_names: bool,
    pub show_rooms: bool,
    pub walk_target: Option<Point>,
    pub layer: Layer,
}

/// The Floor is drawn as four stacked canvases, because iced draws all meshes of a layer
/// before its images: circles and labels must sit in a layer above the furniture sprites.
/// Only the top one (`Labels`) handles input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Floor,
    People,
    Overhead,
    /// Name plates, emoji, room names and the hover ring, above everything: text on a dark
    /// plate must not share a layer with the photos it sits over.
    Labels,
}

#[derive(Default)]
pub struct Interaction {
    pressed: Option<Point>,
    dragging: bool,
    last_click: Option<(Instant, Point)>,
    hovered: Option<String>,
}

impl FloorView<'_> {
    fn position(&self, a: &Avatar) -> Point {
        self.positions
            .get(&a.id)
            .copied()
            .unwrap_or(Point::new(a.x as f32, a.y as f32))
    }

    fn avatar_under(&self, size: Size, screen: Point) -> Option<&Avatar> {
        let world = self.camera.to_world(size, screen);
        let r = AVATAR_SIZE / 2.0;
        self.map
            .avatars_here()
            .map(|a| (a, self.position(a)))
            .filter(|(_, p)| (p.x - world.x).abs() <= r && (p.y - world.y).abs() <= r)
            .map(|(a, p)| (a, p.distance(world)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(a, _)| a)
    }

    fn draw_floor(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let Some(floor) = self.map.current_floor() else {
            return;
        };
        let full = Rectangle::new(Point::ORIGIN, size);
        let floor_rect = cam.rect(
            size,
            floor.width / 2.0,
            floor.height / 2.0,
            floor.width,
            floor.height,
        );
        frame.fill_rectangle(floor_rect.position(), floor_rect.size(), theme::FLOOR_BASE);
        if let Some(tile) = &floor.background {
            tiles(
                frame,
                self.images,
                &cam,
                size,
                tile,
                (0.0, 0.0, floor.width, floor.height),
            );
        }
        let mut zones: Vec<_> = self.map.zones.values().collect();
        zones.sort_by(|a, b| a.id.cmp(&b.id));
        for z in &zones {
            let r = cam.rect(
                size,
                z.x + z.width / 2.0,
                z.y + z.height / 2.0,
                z.width,
                z.height,
            );
            if r.intersection(&full).is_none() {
                continue;
            }
            match &z.background {
                Some(tile) => tiles(
                    frame,
                    self.images,
                    &cam,
                    size,
                    tile,
                    (z.x, z.y, z.width, z.height),
                ),
                None => frame.fill_rectangle(r.position(), r.size(), theme::ZONE_FILL),
            }
            frame.stroke(
                &Path::rectangle(r.position(), r.size()),
                Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::ZONE_EDGE),
            );
        }

        // Walls and furniture, back to front.
        enum Sprite<'s> {
            Wall(&'s kumo_core::space::Wall),
            Item(&'s kumo_core::space::Furniture),
        }
        let mut sprites: Vec<(f64, Sprite)> = Vec::new();
        for z in &zones {
            for w in &z.walls {
                let d = kumo_core::space::floor::depth(5.0, w.y, w.height, floor.height)
                    + f64::from(u8::from(w.corner));
                sprites.push((d, Sprite::Wall(w)));
            }
        }
        for f in self
            .map
            .furniture
            .iter()
            .filter(|f| f.elevation < OVERHEAD_ELEVATION)
        {
            sprites.push((f.depth(floor.height), Sprite::Item(f)));
        }
        sprites.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, s) in sprites {
            let (url, x, y, w, h) = match s {
                Sprite::Wall(w) => (&w.texture_url, w.x, w.y, w.width, w.height),
                Sprite::Item(f) => (&f.image_url, f.x, f.y, f.img_width, f.img_height),
            };
            let r = cam.rect(size, x, y, w, h);
            if r.intersection(&full).is_none() {
                continue;
            }
            if let Some(img) = sprite_image(self.images, url, w, h) {
                frame.draw_image(
                    r,
                    canvas::Image::new(img.handle.clone()).filter_method(FilterMethod::Linear),
                );
            }
            if let Sprite::Item(f) = s
                && let Some(text) = f.text.as_deref().filter(|t| !t.is_empty())
            {
                // Fit the text to the plate: never wider than the item, at most 24 world px,
                // hidden when it would be too small to read.
                let chars = text.chars().count().max(1) as f32;
                let box_w = (f.width.max(f.img_width * 0.6) as f32) * 0.9;
                let box_h = (f.img_height as f32) * 0.45;
                let world = (box_w / (chars * 0.58)).min(box_h).min(24.0);
                let px = world * cam.zoom;
                if px >= 7.0 {
                    frame.fill_text(Text {
                        content: text.to_string(),
                        position: r.center(),
                        color: theme::INK,
                        size: px.into(),
                        font: theme::MEDIUM,
                        align_x: alignment::Horizontal::Center.into(),
                        align_y: alignment::Vertical::Center,
                        ..Text::default()
                    });
                }
            }
        }
    }

    /// Room names, above the furniture (meshes draw under images within a layer).
    fn draw_room_names(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let mut zones: Vec<_> = self.map.zones.values().collect();
        zones.sort_by(|a, b| a.id.cmp(&b.id));
        if !self.show_rooms || cam.zoom <= 0.12 {
            return;
        }
        // Inside the room's top-left corner: the doors, and the name plates beside them, are
        // on the other walls in the templates seen.
        for z in &zones {
            if z.name.is_empty() {
                continue;
            }
            let font = 12.0;
            let width = z.name.chars().count() as f32 * font * 0.6 + 14.0;
            let top_left = cam.to_screen(size, Point::new(z.x as f32, z.y as f32));
            let at = Point::new(
                top_left.x + 10.0 + width / 2.0,
                top_left.y + 10.0 + (font + 8.0) / 2.0,
            );
            label(frame, &z.name, at, font, theme::ROOM_LABEL_BG, Color::WHITE);
        }
    }

    /// The hovered person, drawn on top of everything: a ring and their name.
    fn draw_highlight(&self, frame: &mut Frame, size: Size, a: &Avatar) {
        let d = (AVATAR_SIZE * self.camera.zoom).max(16.0);
        let center = self.camera.to_screen(size, self.position(a));
        outline(frame, center, d, 4.0, Color::WHITE);
        name_plate(frame, a, center, d, self.camera.zoom);
    }

    fn draw_overhead(&self, frame: &mut Frame, size: Size) {
        let full = Rectangle::new(Point::ORIGIN, size);
        let mut items: Vec<_> = self
            .map
            .furniture
            .iter()
            .filter(|f| f.elevation >= OVERHEAD_ELEVATION)
            .collect();
        let height = self.map.current_floor().map_or(0.0, |f| f.height);
        items.sort_by(|a, b| a.depth(height).total_cmp(&b.depth(height)));
        for f in items {
            let r = self.camera.rect(size, f.x, f.y, f.img_width, f.img_height);
            if r.intersection(&full).is_none() {
                continue;
            }
            if let Some(img) = sprite_image(self.images, &f.image_url, f.img_width, f.img_height) {
                frame.draw_image(r, canvas::Image::new(img.handle.clone()));
            }
        }
    }

    fn draw_avatars(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        let d = (AVATAR_SIZE * cam.zoom).max(16.0);
        let mut people: Vec<&Avatar> = self.map.avatars_here().collect();
        people.sort_by(|a, b| self.position(a).y.total_cmp(&self.position(b).y));

        if let Some(target) = self.walk_target {
            let p = cam.to_screen(size, target);
            frame.stroke(
                &Path::circle(p, 8.0),
                Stroke::default()
                    .with_width(2.0)
                    .with_color(theme::t().primary),
            );
        }
        if let Some(me) = self.map.me() {
            // Earshot outside rooms.
            if me.zone_id.is_none()
                && let Some(range) = self.map.current_floor().and_then(|f| f.audio_range)
            {
                let p = cam.to_screen(size, self.position(me));
                frame.fill(
                    &Path::circle(p, range as f32 * cam.zoom),
                    Color {
                        a: 0.06,
                        ..theme::t().primary
                    },
                );
            }
        }
        for a in people {
            let center = cam.to_screen(size, self.position(a));
            if !full.expand(d).contains(center) {
                continue;
            }
            let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
            let square = Rectangle::new(top_left, Size::new(d, d));
            match self.images.get(
                &a.avatar_url,
                Shape::Avatar {
                    size: AVATAR_TEXTURE,
                },
            ) {
                Some(img) => frame.draw_image(square, canvas::Image::new(img.handle.clone())),
                None => {
                    // The official app's fallback: one big letter on a colour.
                    frame.fill(
                        &Path::rounded_rectangle(
                            top_left,
                            Size::new(d, d),
                            (d * AVATAR_CORNER).into(),
                        ),
                        theme::initials_bg(&a.name),
                    );
                    frame.fill_text(Text {
                        content: a
                            .name
                            .chars()
                            .next()
                            .map(|c| c.to_uppercase().to_string())
                            .unwrap_or_else(|| "?".into()),
                        position: center,
                        color: Color::WHITE,
                        size: (d * 0.46).into(),
                        font: theme::MEDIUM,
                        align_x: alignment::Horizontal::Center.into(),
                        align_y: alignment::Vertical::Center,
                        ..Text::default()
                    });
                }
            }
            if self.selected == Some(a.id.as_str()) {
                outline(frame, center, d, 4.0, theme::t().primary);
            }
        }
    }

    /// Everything written over people: badges and name plates, in the people's order.
    fn draw_labels(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        let d = (AVATAR_SIZE * cam.zoom).max(16.0);
        let mut people: Vec<&Avatar> = self.map.avatars_here().collect();
        people.sort_by(|a, b| self.position(a).y.total_cmp(&self.position(b).y));
        for a in people {
            let center = cam.to_screen(size, self.position(a));
            if !full.expand(d).contains(center) {
                continue;
            }
            let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
            if a.hand_raised {
                badge(frame, top_left, "✋");
            }
            if let Some(e) = &a.emoji {
                badge(frame, Point::new(center.x + d / 2.0, top_left.y), e);
            }
            let highlighted = self.selected == Some(a.id.as_str());
            if (self.show_names && cam.zoom > 0.15) || highlighted || a.is_self {
                name_plate(frame, a, center, d, cam.zoom);
            }
        }
    }
}

/// A rounded-square outline `gap` px outside an avatar of side `d`.
fn outline(frame: &mut Frame, center: Point, d: f32, gap: f32, color: Color) {
    let side = d + gap * 2.0;
    frame.stroke(
        &Path::rounded_rectangle(
            Point::new(center.x - side / 2.0, center.y - side / 2.0),
            Size::new(side, side),
            (side * AVATAR_CORNER).into(),
        ),
        Stroke::default().with_width(2.5).with_color(color),
    );
}

/// The official app's name plate: a dark pill over the avatar's bottom edge, here with the
/// availability dot in front of the name.
fn name_plate(frame: &mut Frame, a: &Avatar, center: Point, d: f32, zoom: f32) {
    let name = if a.is_self { "You" } else { a.name.as_str() };
    let size = (13.0 * zoom).clamp(12.0, 15.0);
    let h = size + 10.0;
    let dot = size * 0.55;
    let w = (name.chars().count() as f32 * size * 0.6 + dot + 24.0).min(d * 1.8);
    let at = Point::new(center.x, center.y + d / 2.0 - h * 0.15);
    let left = at.x - w / 2.0;
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(left, at.y - h / 2.0),
            Size::new(w, h),
            (h / 2.0).into(),
        ),
        theme::NAME_BG,
    );
    frame.fill(
        &Path::circle(Point::new(left + 9.0 + dot / 2.0, at.y), dot / 2.0),
        theme::availability(&a.availability),
    );
    frame.fill_text(Text {
        content: name.to_string(),
        position: Point::new(left + 9.0 + dot + 6.0, at.y),
        color: Color::WHITE,
        size: size.into(),
        font: theme::MEDIUM,
        max_width: f32::INFINITY,
        align_x: alignment::Horizontal::Left.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

fn tiles(
    frame: &mut Frame,
    images: &Images,
    cam: &Camera,
    size: Size,
    tile: &kumo_core::space::Tile,
    (x0, y0, w, h): (f64, f64, f64, f64),
) {
    let Some(img) = sprite_image(images, &tile.url, tile.width, tile.height) else {
        return;
    };
    let full = Rectangle::new(Point::ORIGIN, size);
    // The clip must stay inside the canvas: an image's clip replaces the layer's.
    let Some(area) = cam
        .rect(size, x0 + w / 2.0, y0 + h / 2.0, w, h)
        .intersection(&full)
    else {
        return;
    };
    frame.with_clip(area, |frame| {
        let mut y = y0;
        while y < y0 + h {
            let mut x = x0;
            while x < x0 + w {
                let r = cam.rect(
                    size,
                    x + tile.width / 2.0,
                    y + tile.height / 2.0,
                    tile.width,
                    tile.height,
                );
                // `with_clip` only clips; coordinates stay the frame's.
                if r.intersection(&full).is_some() {
                    frame.draw_image(r, canvas::Image::new(img.handle.clone()));
                }
                x += tile.width;
            }
            y += tile.height;
        }
    });
}

fn label(frame: &mut Frame, text: &str, at: Point, size: f32, bg: Color, fg: Color) {
    let width = text.chars().count() as f32 * size * 0.58 + 12.0;
    let height = size + 8.0;
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(at.x - width / 2.0, at.y - height / 2.0),
            Size::new(width, height),
            (height / 2.0).into(),
        ),
        bg,
    );
    frame.fill_text(Text {
        content: text.to_string(),
        position: at,
        color: fg,
        size: size.into(),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

fn badge(frame: &mut Frame, at: Point, emoji: &str) {
    frame.fill(&Path::circle(at, 13.0), Color::WHITE);
    frame.fill_text(Text {
        content: emoji.to_string(),
        position: at,
        size: 16.0.into(),
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

pub fn initials(name: &str) -> String {
    let mut out: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect();
    if out.is_empty() {
        out.push('?');
    }
    out.to_uppercase()
}

impl canvas::Program<MapEvent> for FloorView<'_> {
    type State = Interaction;

    fn update(
        &self,
        state: &mut Interaction,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<MapEvent>> {
        if self.layer != Layer::Labels {
            return None;
        }
        let iced::Event::Mouse(event) = event else {
            return None;
        };
        let size = bounds.size();
        match event {
            mouse::Event::WheelScrolled { delta } => {
                let at = cursor.position_in(bounds)?;
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 60.0,
                };
                let factor = 1.15_f32.powf(lines);
                Some(
                    Action::publish(MapEvent::Zoom {
                        factor,
                        anchor: at,
                        size,
                    })
                    .and_capture(),
                )
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let at = cursor.position_in(bounds)?;
                state.pressed = Some(at);
                state.dragging = false;
                Some(Action::capture())
            }
            mouse::Event::CursorMoved { .. } => {
                let at = cursor.position_in(bounds);
                if let (Some(from), Some(at)) = (state.pressed, at) {
                    if state.dragging || from.distance(at) > 4.0 {
                        state.dragging = true;
                        state.pressed = Some(at);
                        return Some(Action::publish(MapEvent::Pan(at - from)).and_capture());
                    }
                    return None;
                }
                let hovered = at
                    .and_then(|p| self.avatar_under(size, p))
                    .map(|a| a.id.clone());
                if hovered != state.hovered {
                    state.hovered = hovered;
                    return Some(Action::request_redraw());
                }
                None
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let pressed = state.pressed.take()?;
                if std::mem::take(&mut state.dragging) {
                    return Some(Action::capture());
                }
                let at = cursor.position_in(bounds).unwrap_or(pressed);
                if let Some(a) = self.avatar_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Person(a.id.clone())).and_capture());
                }
                let now = Instant::now();
                let double = state
                    .last_click
                    .is_some_and(|(t, p)| now - t < DOUBLE_CLICK && p.distance(at) < 8.0);
                if double {
                    state.last_click = None;
                    let world = self.camera.to_world(size, at);
                    return Some(Action::publish(MapEvent::Walk(world)).and_capture());
                }
                state.last_click = Some((now, at));
                Some(Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Interaction,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        match self.layer {
            Layer::Floor => vec![
                self.floor_cache
                    .draw(renderer, size, |frame| self.draw_floor(frame, size)),
            ],
            Layer::People => {
                let mut frame = Frame::new(renderer, size);
                self.draw_avatars(&mut frame, size);
                vec![frame.into_geometry()]
            }
            Layer::Overhead => vec![
                self.overhead_cache
                    .draw(renderer, size, |frame| self.draw_overhead(frame, size)),
            ],
            Layer::Labels => {
                let mut frame = Frame::new(renderer, size);
                self.draw_room_names(&mut frame, size);
                self.draw_labels(&mut frame, size);
                if let Some(a) = state
                    .hovered
                    .as_deref()
                    .and_then(|id| self.map.avatars.get(id))
                {
                    self.draw_highlight(&mut frame, size, a);
                }
                vec![frame.into_geometry()]
            }
        }
    }

    fn mouse_interaction(
        &self,
        state: &Interaction,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if self.layer != Layer::Labels {
            return mouse::Interaction::default();
        }
        if state.dragging {
            return mouse::Interaction::Grabbing;
        }
        match cursor.position_in(bounds) {
            Some(p) if self.avatar_under(bounds.size(), p).is_some() => mouse::Interaction::Pointer,
            Some(_) => mouse::Interaction::Crosshair,
            None => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_round_trips_and_zooms_around_the_cursor() {
        let mut cam = Camera {
            center: Point::new(1000.0, 500.0),
            zoom: 0.5,
        };
        let size = Size::new(800.0, 600.0);
        let w = Point::new(1200.0, 300.0);
        let s = cam.to_screen(size, w);
        assert!(cam.to_world(size, s).distance(w) < 0.01);
        cam.zoom_at(size, s, 2.0);
        assert!((cam.zoom - 1.0).abs() < 1e-6);
        assert!(
            cam.to_screen(size, w).distance(s) < 0.01,
            "the point under the cursor stays"
        );
        cam.zoom_at(size, s, 100.0);
        assert_eq!(cam.zoom, MAX_ZOOM);
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("amy pond"), "AP");
        assert_eq!(initials("Ігор Кравцов"), "ІК");
        assert_eq!(initials(""), "?");
    }
}
