//! The Floor, drawn on a canvas. World coordinates are Kumospace pixels; the camera maps them to
//! the screen. Three layers: the static Floor (background, rooms, walls, furniture) from a
//! cache that is redrawn only when the camera or the Floor changes, the avatars on every frame,
//! and overhead furniture on top.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Frame, Geometry, Path, Stroke, Text};
use iced::widget::image::FilterMethod;
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, Vector, alignment, color};
use kumo_core::space::{Avatar, FloorMap};

use crate::icons::Icon;
use crate::images::{Images, Key, Shape};
use crate::theme;

/// Avatars are this many world pixels across, as in the official app (a 160 px square with
/// a 40 px corner radius, `div._avatar` measured on 2026-12-01).
pub const AVATAR_SIZE: f32 = 160.0;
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
    /// A click on a Door: its Zone and wall segment.
    Door {
        zone: String,
        wall: String,
    },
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
        shape: avatar_shape(),
    }
}

/// Avatar textures are pre-masked with the current look's corner.
pub fn avatar_shape() -> Shape {
    Shape::Avatar {
        size: AVATAR_TEXTURE,
        corner: crate::look::get().corner_pct(),
    }
}

/// An avatar's side on screen at `zoom`.
pub fn avatar_side(zoom: f32) -> f32 {
    (AVATAR_SIZE * crate::look::get().scale * zoom).max(16.0)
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
    /// Camera pictures that replace avatars, by census key.
    pub videos: &'a HashMap<String, iced::widget::image::Handle>,
    /// People talking right now (census keys): a green ring, as in the official app.
    pub speaking: &'a [String],
    pub camera: Camera,
    pub floor_cache: &'a Cache,
    pub overhead_cache: &'a Cache,
    pub positions: &'a HashMap<String, Point>,
    pub selected: Option<&'a str>,
    pub show_names: bool,
    pub show_rooms: bool,
    pub walk_target: Option<Point>,
    /// Off: one click walks (the official app's "double-click to move" setting).
    pub double_click_to_walk: bool,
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
    /// The Door under the cursor: Zone and wall segment.
    hovered_door: Option<(String, String)>,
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
        let r = AVATAR_SIZE * crate::look::get().scale / 2.0;
        self.map
            .avatars_here()
            .map(|a| (a, self.position(a)))
            .filter(|(_, p)| (p.x - world.x).abs() <= r && (p.y - world.y).abs() <= r)
            .map(|(a, p)| (a, p.distance(world)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(a, _)| a)
    }

    fn door_under(&self, size: Size, screen: Point) -> Option<(String, String)> {
        let world = self.camera.to_world(size, screen);
        self.map
            .door_at(f64::from(world.x), f64::from(world.y))
            .map(|(z, w)| (z.id.clone(), w.id.clone()))
    }

    /// A closed Door gets the official app's closed-door glyph; the hovered Door a ring.
    fn draw_doors(&self, frame: &mut Frame, size: Size, hovered: Option<&(String, String)>) {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        for z in self.map.zones.values() {
            for w in z.walls.iter().filter(|w| w.door) {
                let r = cam.rect(size, w.x, w.y, w.width, w.height);
                if r.intersection(&full).is_none() {
                    continue;
                }
                if hovered.is_some_and(|(hz, hw)| *hz == z.id && *hw == w.id) {
                    frame.stroke(
                        &Path::rounded_rectangle(r.position(), r.size(), 4.0.into()),
                        Stroke::default()
                            .with_width(2.0)
                            .with_color(theme::t().primary),
                    );
                }
                if z.open {
                    continue;
                }
                let side = (56.0 * cam.zoom).clamp(16.0, 30.0);
                let at = r.center();
                frame.fill(&Path::circle(at, side / 2.0 + 1.5), Color::WHITE);
                frame.fill(&Path::circle(at, side / 2.0), theme::ROOM_LABEL_BG);
                let icon = side * 0.6;
                frame.draw_svg(
                    Rectangle::new(
                        Point::new(at.x - icon / 2.0, at.y - icon / 2.0),
                        Size::new(icon, icon),
                    ),
                    iced::advanced::svg::Svg::new(Icon::DoorClosed.handle()).color(Color::WHITE),
                );
            }
        }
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
        let d = avatar_side(self.camera.zoom);
        let center = self.camera.to_screen(size, self.position(a));
        outline(frame, center, d, 4.0, Color::WHITE);
        name_plate(frame, display_name(a), center, d, &crate::look::get());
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
        let d = avatar_side(cam.zoom);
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
                && let Some(range) = self
                    .map
                    .current_floor()
                    .and_then(|f| f.audio_range)
                    .and_then(|r| r.distance())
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
            match self.videos.get(&a.id) {
                Some(video) => {
                    let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
                    let mut image = canvas::Image::new(video.clone());
                    image.border_radius = (d * crate::look::get().corner).into();
                    frame.draw_image(Rectangle::new(top_left, Size::new(d, d)), image);
                }
                None => draw_avatar(frame, self.images, &a.avatar_url, &a.name, center, d),
            }
            if self.speaking.contains(&a.id) {
                outline(frame, center, d, 3.0, SPEAKING);
            }
            if self.selected == Some(a.id.as_str()) {
                outline(frame, center, d, 6.0, theme::t().primary);
            }
        }
    }

    /// Everything written over people: badges and name plates, in the people's order.
    fn draw_labels(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        let d = avatar_side(cam.zoom);
        let mut people: Vec<&Avatar> = self.map.avatars_here().collect();
        people.sort_by(|a, b| self.position(a).y.total_cmp(&self.position(b).y));
        for a in people {
            let center = cam.to_screen(size, self.position(a));
            if !full.expand(d).contains(center) {
                continue;
            }
            let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
            let look = crate::look::get();
            if !look.badges {
            } else if a.deafened {
                // The web client's first badge: sound off.
                status_badge(
                    frame,
                    center,
                    d,
                    color!(0x6b6b6b),
                    Color::WHITE,
                    Icon::VolumeX,
                );
            } else if a.hand_raised {
                status_badge(frame, center, d, color!(0xe1e51b), Color::BLACK, Icon::Hand);
            } else if a.availability == "away" {
                status_badge(
                    frame,
                    center,
                    d,
                    color!(0xdc8250),
                    Color::WHITE,
                    Icon::Coffee,
                );
            }
            if let Some(e) = &a.emoji {
                badge(frame, top_left, e);
            }
            let highlighted = self.selected == Some(a.id.as_str());
            if (self.show_names && cam.zoom > 0.15) || highlighted || a.is_self {
                name_plate(frame, display_name(a), center, d, &look);
            }
            if let Some(words) = a.network.and_then(|q| q.label()) {
                network_note(frame, words, center, d);
            }
        }
    }
}

/// A rounded-square outline `gap` px outside an avatar of side `d`.
const SPEAKING: Color = Color::from_rgb(0.18, 0.75, 0.38);

fn outline(frame: &mut Frame, center: Point, d: f32, gap: f32, color: Color) {
    let side = d + gap * 2.0;
    frame.stroke(
        &Path::rounded_rectangle(
            Point::new(center.x - side / 2.0, center.y - side / 2.0),
            Size::new(side, side),
            (side * crate::look::get().corner).into(),
        ),
        Stroke::default().with_width(2.5).with_color(color),
    );
}

fn display_name(a: &Avatar) -> &str {
    if a.is_self { "You" } else { a.name.as_str() }
}

/// An avatar: the photo (pre-masked to the look's corner), or one big letter on a colour as
/// the official app shows without a photo.
pub fn draw_avatar(
    frame: &mut Frame,
    images: &Images,
    url: &str,
    name: &str,
    center: Point,
    d: f32,
) {
    let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
    match images.get(url, avatar_shape()) {
        Some(img) => frame.draw_image(
            Rectangle::new(top_left, Size::new(d, d)),
            canvas::Image::new(img.handle.clone()),
        ),
        None => {
            frame.fill(
                &Path::rounded_rectangle(
                    top_left,
                    Size::new(d, d),
                    (d * crate::look::get().corner).into(),
                ),
                theme::initials_bg(name),
            );
            frame.fill_text(Text {
                content: name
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
}

/// The name plate, in avatar units (the avatar is 160 at scale 1) so it grows with it. The
/// default look is the official app's, measured on the live app (2026-12-01): a solid black
/// pill, radius 16, padding 4 around a 24 high line, 14 px text at weight 400 in `#faf9f5`,
/// at most 150 % of the avatar wide, over the avatar's bottom edge. The official font is
/// Akkurat (licensed); Inter stands in.
pub fn name_plate(frame: &mut Frame, name: &str, center: Point, d: f32, look: &crate::look::Look) {
    let s = d / AVATAR_SIZE;
    let chars = name.chars().count().max(1) as f32;
    let max_w = d * 1.5;
    // Inter averages about 0.56 em per character in names; a long name gets a smaller font
    // rather than spilling out of the plate (the official app cuts it with an ellipsis).
    let font = (look.size * s)
        .min((max_w - 24.0 * s) / (chars * 0.56))
        .max(8.0);
    let h = (font * 1.15 + 18.0 * s).max(font + 8.0);
    let w = (chars * font * 0.56 + 24.0 * s).max(h).min(max_w);
    let top = center.y + d / 2.0 - 6.0 * s;
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(center.x - w / 2.0, top),
            Size::new(w, h),
            (look.plate_radius * s).min(h / 2.0).into(),
        ),
        look.plate,
    );
    frame.fill_text(Text {
        content: name.to_string(),
        position: Point::new(center.x, top + h / 2.0),
        color: look.text,
        size: font.into(),
        font: look.font,
        max_width: f32::INFINITY,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

/// "Slow connection" / "Poor connection" under the name plate, as the official app writes a
/// weak `networkThreshold` on the plate.
fn network_note(frame: &mut Frame, words: &str, center: Point, d: f32) {
    let s = d / AVATAR_SIZE;
    let font = (12.0 * s).max(8.0);
    let h = font + 8.0 * s;
    let w = words.chars().count() as f32 * font * 0.56 + 16.0 * s;
    let top = center.y + d / 2.0 + 30.0 * s;
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(center.x - w / 2.0, top),
            Size::new(w, h),
            (h / 2.0).into(),
        ),
        color!(0xb45309),
    );
    frame.fill_text(Text {
        content: words.to_string(),
        position: Point::new(center.x, top + h / 2.0),
        color: Color::WHITE,
        size: font.into(),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

/// The official app's status badge: a 56 circle with a 2 px white ring on the avatar's top
/// right corner (20 outside it), with an icon.
pub fn status_badge(frame: &mut Frame, center: Point, d: f32, bg: Color, fg: Color, glyph: Icon) {
    let s = d / AVATAR_SIZE;
    let at = Point::new(center.x + 72.0 * s, center.y - 72.0 * s);
    let r = 28.0 * s;
    frame.fill(&Path::circle(at, r + 2.0 * s), Color::WHITE);
    frame.fill(&Path::circle(at, r), bg);
    let icon = r * 1.05;
    frame.draw_svg(
        Rectangle::new(
            Point::new(at.x - icon / 2.0, at.y - icon / 2.0),
            Size::new(icon, icon),
        ),
        iced::advanced::svg::Svg::new(glyph.handle()).color(fg),
    );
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
                let door = match (&hovered, at) {
                    (None, Some(p)) => self.door_under(size, p),
                    _ => None,
                };
                if hovered != state.hovered || door != state.hovered_door {
                    state.hovered = hovered;
                    state.hovered_door = door;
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
                if let Some((zone, wall)) = self.door_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Door { zone, wall }).and_capture());
                }
                if !self.double_click_to_walk {
                    let world = self.camera.to_world(size, at);
                    return Some(Action::publish(MapEvent::Walk(world)).and_capture());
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
                self.draw_doors(&mut frame, size, state.hovered_door.as_ref());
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
            Some(_) if state.hovered_door.is_some() => mouse::Interaction::Pointer,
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
