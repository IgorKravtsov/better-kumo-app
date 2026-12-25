//! The Floor, drawn on a canvas. World coordinates are Kumospace pixels; the camera maps them to
//! the screen. Three layers: the static Floor (background, rooms, walls, furniture) from a
//! cache that is redrawn only when the camera or the Floor changes, the avatars on every frame,
//! and overhead furniture on top. The fog and build mode's outlines and previews are drawn
//! with the labels.

use std::collections::HashMap;
use std::time::Duration;

use web_time::Instant;

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Fill, Frame, Geometry, Path, Stroke, Text};
use iced::widget::image::FilterMethod;
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, Vector, alignment, color};
use kumo_core::space::{Avatar, Drink, FloorMap, Fog, Furniture};

use crate::build::{ItemAct, MapAction, Tab};

use crate::icons::Icon;
use crate::images::{Images, Key, Loaded, Shape};
use crate::theme;

/// Avatars are this many world pixels across, as in the official app (a 160 px square with
/// a 40 px corner radius, `div._avatar` measured on 2026-12-01).
pub const AVATAR_SIZE: f32 = 160.0;
/// The avatar texture's side in pixels: sharp up to zoom ≈ 1.6 on a 1× screen.
pub const AVATAR_TEXTURE: u32 = 256;
/// Avatars in lists (the sidebar, People, cards): drawn at most about 48 points, 96 pixels on
/// a Retina screen. Kept apart from the map's, which zooms in: a quarter of the GPU memory.
pub const LIST_AVATAR_TEXTURE: u32 = 96;
/// Overhead furniture (lamps, plants hanging over desks) is drawn above people.
const OVERHEAD_ELEVATION: f64 = 11.0;
/// Textures are kept at this fraction of their world size (see `images`).
pub const TEXTURE_SCALE: f32 = 0.5;
pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 2.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Name plates are solid down to this zoom and fade out towards `NAMES_GONE`, so at the
/// farthest zoom (`MIN_ZOOM`) they are still half there.
const NAMES_FULL: f32 = 0.11;
const NAMES_GONE: f32 = 0.05;
/// Room names likewise.
const ROOMS_FULL: f32 = 0.10;
const ROOMS_GONE: f32 = 0.04;
/// Text on furniture (desk names, signs) fades between these screen sizes.
const FURNITURE_TEXT_FULL: f32 = 6.0;
const FURNITURE_TEXT_GONE: f32 = 3.0;
/// Behaviours whose sprite is a picture someone put up, which may be an animated GIF. A Picture
/// Frame's sprite is the empty frame; its picture is [`Furniture::framed_picture`].
const PICTURES: [&str; 3] = ["customImage", "gif", "giphy"];
/// A GIF drawn smaller than this many screen pixels across stands still: its motion would not
/// be seen, and each frame redraws the window.
const GIF_MIN_SIDE: f32 = 16.0;
/// The most a Floor GIF's frames are shrunk below the still sprite's texture.
const GIF_MAX_DIVISOR: u32 = 8;
/// Interactive furniture's highlight (white at 40 % with a white edge, 12 px corners) fades in
/// and out over this: the web client's `transition: … background-color 0.1s ease-in-out`.
const HOVER_FADE: Duration = Duration::from_millis(100);
const HOVER_ALPHA: f32 = 0.4;
/// A Door under the cursor flashes white: up to half over this (`Sine.Out`), then back
/// down as long again (`yoyo`); not again while it flashes (web client, 2026-12-02).
const DOOR_FLASH: Duration = Duration::from_millis(500);
const DOOR_FLASH_ALPHA: f32 = 0.5;
/// Moving to another area (a room, the common area), the old fog fades out while the new one
/// fades in over this, `Sine.InOut` (web client's fog manager).
const FOG_FADE: Duration = Duration::from_millis(250);

fn sine_out(t: f32) -> f32 {
    (t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

fn sine_in_out(t: f32) -> f32 {
    (1.0 - (t.clamp(0.0, 1.0) * std::f32::consts::PI).cos()) / 2.0
}

/// How far along a transition of `length` started at `since` is: done at once when the
/// system asks for less motion.
fn progress(since: Instant, now: Instant, length: Duration) -> f32 {
    if crate::anim::reduced() {
        return 1.0;
    }
    now.saturating_duration_since(since).as_secs_f32() / length.as_secs_f32()
}

/// One furniture highlight fading in (`on`) or out, from `from` at `since`.
#[derive(Debug, Clone, PartialEq)]
struct Glow {
    id: String,
    on: bool,
    from: f32,
    since: Instant,
}

impl Glow {
    fn level(&self, now: Instant) -> f32 {
        let t =
            crate::anim::cubic_bezier(0.42, 0.0, 0.58, 1.0, progress(self.since, now, HOVER_FADE));
        if self.on {
            self.from + (1.0 - self.from) * t
        } else {
            self.from * (1.0 - t)
        }
    }

    fn settled(&self, now: Instant) -> bool {
        progress(self.since, now, HOVER_FADE) >= 1.0
    }
}

/// The hovered furniture is now `lit`: its highlight fades in from where it is, the others
/// fade out from where they are, and those faded out go.
fn relight(glows: &mut Vec<Glow>, lit: Option<&str>, now: Instant) {
    for g in glows.iter_mut() {
        let on = Some(g.id.as_str()) == lit;
        if g.on != on {
            *g = Glow {
                id: std::mem::take(&mut g.id),
                on,
                from: g.level(now),
                since: now,
            };
        }
    }
    glows.retain(|g| g.on || !g.settled(now));
    if let Some(id) = lit
        && !glows.iter().any(|g| g.id == id)
    {
        glows.push(Glow {
            id: id.to_string(),
            on: true,
            from: 0.0,
            since: now,
        });
    }
}

/// A Door's flash `elapsed` after it started: up and back down, 0 once over.
fn door_flash(elapsed: Duration) -> f32 {
    let t = elapsed.as_secs_f32() / DOOR_FLASH.as_secs_f32();
    let up = if t <= 1.0 { t } else { 2.0 - t };
    if up <= 0.0 {
        0.0
    } else {
        DOOR_FLASH_ALPHA * sine_out(up)
    }
}

/// Whether two fogs cover the same area: the circle around you moves with you without a
/// fade; anything else changing (another room, the common area) crossfades.
fn same_area(a: &Fog, b: &Fog) -> bool {
    matches!((a, b), (Fog::Earshot { .. }, Fog::Earshot { .. })) || a == b
}

/// 1 at `full` and above, 0 at `gone` and below, linear between.
pub fn fade(value: f32, full: f32, gone: f32) -> f32 {
    ((value - gone) / (full - gone)).clamp(0.0, 1.0)
}

/// The status badge on an avatar's top right corner; one at a time, the first that applies,
/// in the web client's order (`SharedSettingsModal`, read 2026-12-02). A microphone that is
/// off is not a badge there but a red dot on the name plate (see [`faded_name_plate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    /// Sound off (`soundEnabled: false`): purple headphones. Focusing turns the sound off,
    /// so this is also how people who focus look.
    SoundOff,
    Away,
    Hand,
}

pub fn badge_for(a: &Avatar) -> Option<Badge> {
    if a.deafened {
        Some(Badge::SoundOff)
    } else if a.availability == "away" {
        Some(Badge::Away)
    } else if a.hand_raised {
        Some(Badge::Hand)
    } else {
        None
    }
}

/// The web client's badge colours (CSS `_badge_18gxy`, read 2026-12-02): background, icon.
const SOUND_OFF_BADGE: (Color, Color) = (color!(0xc37fed), Color::WHITE);
const AWAY_BADGE: (Color, Color) = (color!(0xdc8250), Color::WHITE);
pub(crate) const HAND_BADGE: (Color, Color) = (color!(0xe1e51b), Color::BLACK);
/// The red dot with a crossed-out microphone on a muted person's name plate (`_isMutedIcon`).
const MUTED: Color = color!(0xe25e58);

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

/// A plain scroll pans, with Ctrl or Cmd it zooms, as in the official app (macOS pinches come
/// from AppKit, `macos::watch_pinches`, since iced drops them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wheel {
    /// Screen pixels to move the map's content by (the same sense as a drag).
    Pan(Vector),
    /// A zoom factor around the cursor.
    Zoom(f32),
}

/// Screen pixels per wheel "line" (a mouse wheel's notch).
const WHEEL_LINE: f32 = 60.0;

pub fn wheel(delta: mouse::ScrollDelta, modifiers: iced::keyboard::Modifiers) -> Wheel {
    let (x, y, lines) = match delta {
        mouse::ScrollDelta::Lines { x, y } => (x, y, true),
        mouse::ScrollDelta::Pixels { x, y } => (x, y, false),
    };
    if modifiers.control() || modifiers.logo() {
        let steps = if lines { y } else { y / WHEEL_LINE };
        return Wheel::Zoom(1.15_f32.powf(steps));
    }
    let scale = if lines { WHEEL_LINE } else { 1.0 };
    // Shift turns a plain mouse wheel sideways (macOS does this itself and sends x).
    let (x, y) = if modifiers.shift() && x == 0.0 {
        (y, 0.0)
    } else {
        (x, y)
    };
    Wheel::Pan(Vector::new(x * scale, y * scale))
}

/// Where the cursor is over the map, and the map's size: the anchor for a trackpad pinch,
/// which reaches the app outside the canvas (macOS).
static POINTER: std::sync::Mutex<Option<(Point, Size)>> = std::sync::Mutex::new(None);

/// A pinch zoomed the map past the canvas: at its next move it reports who is under the pointer
/// even if that did not change, so a card that started to go stays.
static REHOVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn rehover() {
    REHOVER.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn pointer() -> Option<(Point, Size)> {
    POINTER.lock().ok().and_then(|p| *p)
}

fn set_pointer(at: Option<Point>, size: Size) {
    if let Ok(mut p) = POINTER.lock() {
        *p = at.map(|at| (at, size));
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
    Blank,
    Person(String),
    ViewScreen(String),
    /// A click on a Door: its Zone and wall segment.
    Door {
        zone: String,
        wall: String,
    },
    /// A click on interactive furniture.
    Furniture(String),
    /// A right-click on a sound effect: its settings.
    FurnitureSettings(String),
    /// A click on the drink in your hand: a sip.
    Drink,
    /// Build mode.
    Build(MapAction),
    /// The pointer came onto a person (or off everyone): their card shows if it rests there.
    Hover(Option<String>),
    /// The pointer came onto your own avatar (off it is a `Hover`): no card, a reactions button.
    OverMe,
    /// The pointer left this person's Gallery tile; ignored when it is already on another.
    Unhover(String),
    /// The pointer came onto (or left) the person's card.
    CardPointer(bool),
    /// Time to see whether the pointer has rested (or gone) long enough.
    HoverTick,
}

/// What is in hand in build mode, drawn under the cursor.
#[derive(Debug, Clone, PartialEq)]
pub enum Ghost {
    /// A piece of furniture: its sprite, and the footprint checked where it would go.
    Sprite {
        url: String,
        width: f64,
        height: f64,
        foot: (f64, f64),
    },
    /// A room template at its orientation, with its picture.
    Room {
        width: f64,
        height: f64,
        image: Option<String>,
    },
    /// A flooring: its tile over the room under the cursor (or the Floor), its swatch at the
    /// cursor. `none` is the flooring that removes one.
    Flooring {
        thumbnail: String,
        tile: kumo_core::space::Tile,
        none: bool,
    },
}

/// Build mode as the map needs it.
pub struct BuildView<'a> {
    pub tab: Tab,
    pub selected: Option<&'a str>,
    pub selected_zone: Option<&'a str>,
    /// A tool is in hand: clicks place or set, they do not select.
    pub tool: bool,
    pub wall_tool: bool,
    pub ghost: Option<Ghost>,
    /// Rooms you may not change (world rectangles), dimmed as the web client's build fog does.
    pub locked: Vec<Rectangle>,
    /// What you may change where (the preview turns red where it may not go).
    pub editing: kumo_core::space::build::Editing<'a>,
    /// "Snap Furniture to grid" and "Show grid overlay".
    pub snap: bool,
    pub grid: bool,
    /// Floor managers and above: rooms, flooring of the whole Floor, sound settings.
    pub can_build: bool,
    /// The catalog, for the colours of furniture under the pointer.
    pub catalog: &'a [kumo_core::space::build::StockFurniture],
    pub groups: &'a [kumo_core::space::build::VariantGroup],
    /// The demo's pointer and hovered furniture, for screenshots.
    pub demo_at: Option<Point>,
    pub demo_menu: Option<&'a str>,
    /// The furniture whose buttons show (kept by the app, so it is cleared with build mode).
    pub hovered: Option<&'a str>,
}

/// The buttons on furniture under the pointer in build mode, in screen pixels.
struct ItemMenu {
    /// Each button: where, what it does, its icon, and whether it can be pressed now.
    buttons: Vec<(Rectangle, ItemAct, Icon, bool)>,
    /// The delete button on the footprint's top right corner.
    delete: Rectangle,
    /// The colour dots: where, the item, its colours, whether it is the one placed.
    dots: Vec<(Rectangle, String, Vec<Color>, bool)>,
    generic_dots: bool,
    /// The pointer keeps the menu while it is in here.
    area: Rectangle,
}

impl ItemMenu {
    /// On any button or dot, pressable or not.
    fn on_button(&self, p: Point) -> bool {
        in_circle(&self.delete, p)
            || self.buttons.iter().any(|(r, ..)| in_circle(r, p))
            || self.dots.iter().any(|(r, ..)| r.expand(3.0).contains(p))
    }

    fn hit(&self, p: Point) -> Option<ItemAct> {
        if in_circle(&self.delete, p) {
            return Some(ItemAct::Delete);
        }
        self.buttons
            .iter()
            .find(|(r, _, _, on)| *on && in_circle(r, p))
            .map(|(_, a, _, _)| a.clone())
            .or_else(|| {
                self.dots
                    .iter()
                    .find(|(r, ..)| r.expand(3.0).contains(p))
                    .map(|(_, s, ..)| ItemAct::Variant(s.clone()))
            })
    }
}

/// The flooring swatch under the pointer, in world pixels.
pub const FLOORING_SWATCH: f64 = 200.0;

/// A room template's picture: its walls stand around the room, taller above it (drawn
/// `ROOM_PICTURE_DROP` below the room's centre).
pub fn room_picture(width: f64, height: f64) -> (f64, f64) {
    (width + 40.0, height + 280.0)
}
const ROOM_PICTURE_DROP: f64 = 120.0;

/// Where the pointer is against the menu showing.
#[derive(Debug, Clone, Copy, Default)]
struct MenuSpot {
    on_button: bool,
    on_item: bool,
    in_area: bool,
    /// The furniture under the pointer overlaps the footprint of the one showing.
    under_overlaps: bool,
}

/// Which furniture shows its buttons. Furniture under the pointer wins, except furniture the
/// one showing stands on: the buttons of a plant on a desk lie over the desk, and crossing the
/// desk to reach them must not hand the menu to the desk. A chair next to another chair
/// overlaps nothing, so moving onto it moves the menu.
fn menu_choice(shown: Option<(&str, MenuSpot)>, under: Option<&str>) -> Option<String> {
    if let Some((id, s)) = shown {
        if s.on_button || under == Some(id) || (s.on_item && under.is_none()) {
            return Some(id.to_string());
        }
        if s.in_area && !s.on_item && (under.is_none() || s.under_overlaps) {
            return Some(id.to_string());
        }
    }
    under.map(String::from)
}

/// Round buttons are hit inside their circle, not their square.
fn in_circle(r: &Rectangle, p: Point) -> bool {
    r.center().distance(p) <= r.width / 2.0
}

/// Menu buttons are this many screen pixels across, this far apart.
const MENU_BUTTON: f32 = 34.0;
const MENU_GAP: f32 = 6.0;
const MENU_DOT: f32 = 14.0;

/// The image key the map draws a sprite with (`red`: the tinted one for where furniture
/// cannot go).
pub fn sprite_key(url: &str, w: f64, h: f64, red: bool) -> Key {
    let (w, h) = (
        ((w as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
        ((h as f32) * TEXTURE_SCALE).ceil().max(1.0) as u32,
    );
    Key {
        url: url.to_string(),
        shape: if red {
            Shape::Red { w, h }
        } else {
            Shape::Fit { w, h }
        },
    }
}

/// A press in build mode that may become a drag.
#[derive(Debug, Clone)]
enum Drag {
    Furniture { id: String },
    Zone { id: String },
    Resize { id: String },
}

/// Resize handles are this many screen pixels around a room's bottom-right corner.
const HANDLE: f32 = 14.0;

/// Image keys the Floor needs, at the sizes it draws them.
pub fn wanted_images(map: &FloorMap, images: &Images) -> Vec<Key> {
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
        if let Some((url, w, h)) = f.framed_picture() {
            keys.push(sprite(url, w, h));
        }
    }
    for a in map.avatars_here() {
        keys.push(avatar_key(images, &a.avatar_url));
        keys.extend(a.drink.as_ref().and_then(super::drinks::wanted));
    }
    keys
}

/// Links of a furniture's picture that may be an animated GIF, the sprite's own first; none for
/// furniture from the catalogue. A picture's `behavior.data.imageUrl` (the file that was put up)
/// is tried too, in case the sprite is a still made from it (inferred: not seen on the wire).
/// A Picture Frame: only its picture, inside the frame.
pub fn gif_sources(f: &Furniture) -> impl Iterator<Item = &str> {
    let frame = f.behavior == "pictureFrame";
    let framed = f.framed_picture().map(|(url, _, _)| url);
    let picture = PICTURES.contains(&f.behavior.as_str());
    let own = (!frame && (picture || is_gif_link(&f.image_url))).then_some(f.image_url.as_str());
    let put_up = f.data["imageUrl"]
        .as_str()
        .filter(|u| picture && u.starts_with("https://") && *u != f.image_url);
    framed.into_iter().chain(own).chain(put_up)
}

/// The size, in world pixels, a moving picture is drawn at.
fn moving_size(f: &Furniture) -> (f64, f64) {
    f.framed_picture()
        .map_or((f.img_width, f.img_height), |(_, w, h)| (w, h))
}

fn is_gif_link(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.path().to_ascii_lowercase().ends_with(".gif"))
}

/// How much smaller than the still sprite's texture a Floor GIF's frames are decoded at `zoom`:
/// halved while they still cover the drawn size, so zooming decodes them again only at a
/// halving, not at every step.
pub fn gif_divisor(zoom: f32) -> u32 {
    let ratio = zoom / TEXTURE_SCALE;
    let mut d = 1;
    while d < GIF_MAX_DIVISOR && ratio * (2 * d) as f32 <= 1.0 {
        d *= 2;
    }
    d
}

fn gif_shape(w: f64, h: f64, divisor: u32) -> Shape {
    let side = |v: f64| {
        ((v as f32) * TEXTURE_SCALE / divisor as f32)
            .ceil()
            .max(1.0) as u32
    };
    Shape::Picture {
        w: side(w),
        h: side(h),
    }
}

/// The pictures on the Floor that may move, at the size `zoom` draws them. Not part of
/// [`wanted_images`]: the Floor shows without waiting for them, their stills drawn meanwhile.
pub fn wanted_gifs(map: &FloorMap, zoom: f32) -> Vec<Key> {
    let d = gif_divisor(zoom);
    map.furniture
        .iter()
        .flat_map(|f| {
            let (w, h) = moving_size(f);
            gif_sources(f).map(move |url| Key {
                url: url.to_string(),
                shape: gif_shape(w, h, d),
            })
        })
        .collect()
}

/// `f`'s animation, decoded for `zoom` or, while that loads, for another zoom. Stills (loaded
/// to find out they are not GIFs) are `None`.
fn gif_image<'a>(images: &'a Images, f: &Furniture, zoom: f32) -> Option<&'a Loaded> {
    let now = gif_divisor(zoom);
    let (w, h) = moving_size(f);
    for url in gif_sources(f) {
        let at = |d| images.get(url, gif_shape(w, h, d));
        match at(now) {
            Some(l) if l.was_animated() => return Some(l),
            Some(_) => continue,
            None => {}
        }
        let mut d = 1;
        while d <= GIF_MAX_DIVISOR {
            if d != now
                && let Some(l) = at(d).filter(|l| l.was_animated())
            {
                return Some(l);
            }
            d *= 2;
        }
    }
    None
}

/// Which sprites, back to front with whether each moves, the moving layer draws: the moving
/// ones, and the still ones in front of a moving one they overlap, so they stay in front.
fn over_moving(sprites: &[(Rectangle, bool)]) -> Vec<usize> {
    let mut drawn: Vec<Rectangle> = Vec::new();
    let mut out = Vec::new();
    for (i, (r, moving)) in sprites.iter().enumerate() {
        if *moving {
            drawn.push(*r);
            out.push(i);
        } else if drawn.iter().any(|d| d.intersection(r).is_some()) {
            out.push(i);
        }
    }
    out
}

/// Avatar textures are pre-masked with the look's corner (see [`Images::set_avatar_corner`]).
pub fn avatar_key(images: &Images, url: &str) -> Key {
    images.avatar_key(url, AVATAR_TEXTURE)
}

/// A list avatar's texture key ([`LIST_AVATAR_TEXTURE`]).
pub fn list_avatar_key(images: &Images, url: &str) -> Key {
    images.avatar_key(url, LIST_AVATAR_TEXTURE)
}

/// An avatar's texture as an image `d` across, clipped to the look's live corner when the
/// texture is masked with a smaller one (while a corner is being changed).
pub fn avatar_image(images: &Images, url: &str, d: f32) -> Option<canvas::Image> {
    let (img, corner) = images.avatar(url, AVATAR_TEXTURE)?;
    let mut image = canvas::Image::new(img.handle.clone());
    let look = crate::look::get();
    if corner < look.corner_pct() {
        image.border_radius = (d * look.corner).into();
    }
    Some(image)
}

/// Draws `image` at `bounds` with its corners rounded. iced rounds an image at its clip
/// bounds, which on a canvas are the whole canvas: the image gets a clip of its own (kept
/// within `canvas`, so one partly off screen is cut at the edge, square there).
pub fn draw_rounded_image(
    frame: &mut Frame,
    canvas: Rectangle,
    bounds: Rectangle,
    image: canvas::Image,
) {
    if let Some(clip) = bounds.intersection(&canvas) {
        frame.with_clip(clip, |f| f.draw_image(bounds, image));
    }
}

/// Half-pixel steps: every new size is rasterised glyph by glyph, which held zooms to 60 fps.
fn text_size(px: f32) -> iced::Pixels {
    // Small text in whole pixels: on a display without Retina scaling a half-pixel size
    // blurs every glyph.
    if px < 14.0 {
        px.round().into()
    } else {
        ((px * 2.0).round() / 2.0).into()
    }
}

/// An avatar's side on screen at `zoom`.
pub fn avatar_side(zoom: f32) -> f32 {
    avatar_hit_side(zoom).max(16.0)
}

/// The side of the square a pointer finds an avatar in (`avatar_under`), on screen.
pub fn avatar_hit_side(zoom: f32) -> f32 {
    AVATAR_SIZE * crate::look::get().scale * zoom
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

/// A sprite of the Floor's cached layers.
#[derive(Clone, Copy)]
enum Sprite<'s> {
    Wall(&'s kumo_core::space::Wall),
    Item(&'s Furniture),
}

impl Sprite<'_> {
    /// Its picture, centre and size in world pixels.
    fn place(&self) -> (&str, f64, f64, f64, f64) {
        match self {
            Sprite::Wall(w) => (&w.texture_url, w.x, w.y, w.width, w.height),
            Sprite::Item(f) => (&f.image_url, f.x, f.y, f.img_width, f.img_height),
        }
    }
}

pub struct FloorView<'a> {
    pub map: &'a FloorMap,
    pub images: &'a Images,
    /// Camera pictures that replace avatars, by census key.
    pub videos: &'a HashMap<String, iced::widget::image::Handle>,
    /// People talking right now (census keys): a green ring, as in the official app.
    pub speaking: &'a [String],
    /// The census's people by key, for their status messages.
    pub people: &'a HashMap<String, kumo_core::space::Person>,
    /// People in Kumo's call with their microphone off (census keys): a mic-off badge.
    pub mic_off: &'a [String],
    /// Census keys.
    pub presenting: &'a [String],
    /// Who started a cloud recording running in the call (census keys): a red mark.
    pub recording: &'a [String],
    /// Census key of the presenter whose screen is open.
    pub viewing: Option<&'a str>,
    pub camera: Camera,
    pub floor_cache: &'a Cache,
    pub overhead_cache: &'a Cache,
    pub positions: &'a HashMap<String, Point>,
    pub selected: Option<&'a str>,
    pub show_names: bool,
    pub show_rooms: bool,
    /// Where you are walking, and how long ago you clicked (for the ripple).
    pub walk_target: Option<(Point, f32)>,
    /// When people took the drink in their hand, by census key (see [`DRINK_APPEAR`]).
    pub sips: &'a HashMap<String, Instant>,
    /// Off: one click walks (the official app's "double-click to move" setting).
    pub double_click_to_walk: bool,
    pub layer: Layer,
    /// The Floor's GIFs move (the window has focus).
    pub animate: bool,
    /// Hosts see kiosks.
    pub host: bool,
    /// Build mode is on.
    pub build: Option<BuildView<'a>>,
}

/// The Floor is drawn as four stacked canvases, because iced draws all meshes of a layer
/// before its images: circles and labels must sit in a layer above the furniture sprites.
/// Only the top one (`Labels`) handles input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Floor,
    People,
    Overhead,
    /// Name plates, emoji and room names, above everything: text on a dark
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
    /// Interactive furniture (or, in build mode, any furniture) under the cursor.
    hovered_furniture: Option<String>,
    /// Furniture highlights fading in or out.
    glows: Vec<Glow>,
    /// The Door flashing, and since when.
    flash: Option<((String, String), Instant)>,
    /// The fog drawn last, and the one fading out with when it began to.
    fog: Option<Fog>,
    fog_before: Option<(Fog, Instant)>,
    /// Where the cursor is, for build mode's preview.
    cursor: Option<Point>,
    /// Build mode: what the press holds, and where it started (world).
    drag: Option<(Drag, Point)>,
    /// Build mode: the colour dot under the pointer and the button pressed (on its release it
    /// acts). Which furniture shows them is the app's (`BuildView::hovered`).
    menu_variant: Option<String>,
    menu_press: Option<(String, ItemAct)>,
    /// Ctrl or Cmd turns the wheel into zoom.
    modifiers: iced::keyboard::Modifiers,
}

impl<'a> FloorView<'a> {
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

    fn is_viewing(&self, a: &Avatar) -> bool {
        self.viewing == Some(a.id.as_str())
    }

    fn view_button_under(&self, size: Size, screen: Point) -> Option<String> {
        if self.layer != Layer::Labels {
            return None;
        }
        let d = avatar_side(self.camera.zoom);
        let far_names = crate::look::get().far_names;
        self.map
            .avatars_here()
            .filter(|a| self.presenting.contains(&a.id))
            .find(|a| {
                let center = self.camera.to_screen(size, self.position(a));
                view_button(center, d, self.is_viewing(a), far_names).contains(screen)
            })
            .map(|a| a.id.clone())
    }

    /// Over the drink in your hand, which a click sips (only yours: the web client's
    /// `isConsumable`).
    fn my_drink_under(&self, size: Size, screen: Point) -> bool {
        let Some((me, drink)) = self.map.me().and_then(|m| Some((m, m.drink.as_ref()?))) else {
            return false;
        };
        let d = avatar_side(self.camera.zoom);
        if d < DRINK_MIN_AVATAR {
            return false;
        }
        let center = self.camera.to_screen(size, self.position(me));
        super::drinks::spot(&drink.kind, center, d).is_some_and(|r| r.contains(screen))
    }

    fn door_under(&self, size: Size, screen: Point) -> Option<(String, String)> {
        let world = self.camera.to_world(size, screen);
        self.map
            .door_at(f64::from(world.x), f64::from(world.y))
            .map(|(z, w)| (z.id.clone(), w.id.clone()))
    }

    fn furniture_under(&self, size: Size, screen: Point) -> Option<&Furniture> {
        let world = self.camera.to_world(size, screen);
        let f = self
            .map
            .furniture_at(f64::from(world.x), f64::from(world.y), self.host)?;
        (self.build.is_some() || f.interactive()).then_some(f)
    }

    /// Any wall segment under a point (build mode's wall tool).
    fn wall_under(&self, size: Size, screen: Point) -> Option<(String, String)> {
        let world = self.camera.to_world(size, screen);
        let (x, y) = (f64::from(world.x), f64::from(world.y));
        self.map.zones.values().find_map(|z| {
            z.walls
                .iter()
                .find(|w| !w.corner && w.contains(x, y))
                .map(|w| (z.id.clone(), w.id.clone()))
        })
    }

    /// The room whose bottom-right corner is under the cursor (build mode's resize).
    fn handle_under(&self, size: Size, screen: Point) -> Option<String> {
        self.map
            .zones
            .values()
            .find(|z| {
                let corner = self.camera.to_screen(
                    size,
                    Point::new((z.x + z.width) as f32, (z.y + z.height) as f32),
                );
                corner.distance(screen) <= HANDLE
            })
            .map(|z| z.id.clone())
    }

    fn footprint(&self, size: Size, f: &Furniture, dx: f32, dy: f32) -> Rectangle {
        let (w, h) = if f.width > 0.0 && f.height > 0.0 {
            (f.width, f.height)
        } else {
            (f.img_width, f.img_height)
        };
        self.camera
            .rect(size, f.x + f64::from(dx), f.y + f64::from(dy), w, h)
    }

    /// Laid out as the web client's hover menu.
    fn item_menu(&self, size: Size, f: &Furniture, build: &BuildView<'_>) -> ItemMenu {
        use kumo_core::space::build as b;
        let foot = self.footprint(size, f, 0.0, 0.0);
        let c = foot.center();
        let step = MENU_BUTTON + MENU_GAP;
        let cell = |col: f32, row: f32| {
            Rectangle::new(
                Point::new(
                    c.x + col * step - MENU_BUTTON / 2.0,
                    c.y + row * step - MENU_BUTTON / 2.0,
                ),
                Size::new(MENU_BUTTON, MENU_BUTTON),
            )
        };
        let turns = f.allowed_rotations.len() > 1;
        let layers = !b::resizable(f);
        let mut buttons = vec![(cell(-1.0, -1.0), ItemAct::Clone, Icon::Copy, true)];
        if layers {
            buttons.push((
                cell(0.0, -1.0),
                ItemAct::Raise,
                Icon::BringToFront,
                f.elevation < b::MAX_ELEVATION,
            ));
            buttons.push((
                cell(0.0, 1.0),
                ItemAct::Lower,
                Icon::SendToBack,
                f.elevation > 0.0,
            ));
        }
        if turns {
            buttons.push((cell(-1.0, 0.0), ItemAct::Rotate(-1), Icon::RotateCcw, true));
            buttons.push((cell(1.0, 0.0), ItemAct::Rotate(1), Icon::RotateCw, true));
        }
        if build.can_build && f.behavior == "soundEffect" {
            buttons.push((
                cell(0.0, 0.0),
                ItemAct::Settings,
                Icon::SlidersHorizontal,
                true,
            ));
        }
        // On a footprint narrower than the buttons, its corner would sit on Raise.
        let corner = if foot.width < 3.0 * step {
            cell(1.0, -1.0).center()
        } else {
            Point::new(foot.x + foot.width, foot.y)
        };
        let d = MENU_BUTTON - 2.0;
        let delete = Rectangle::new(
            Point::new(corner.x - d / 2.0, corner.y - d / 2.0),
            Size::new(d, d),
        );
        let group = build
            .catalog
            .iter()
            .find(|s| s.id == f.stock_furniture_id)
            .and_then(|s| s.variant_group.as_deref())
            .and_then(|g| build.groups.iter().find(|x| x.id == g))
            .filter(|g| g.has(&f.stock_furniture_id));
        let mut dots = Vec::new();
        let mut generic_dots = false;
        if let Some(g) = group {
            generic_dots = g.kind == b::VariantKind::Generic;
            let list: Vec<_> = g
                .variants
                .iter()
                .filter(|v| build.catalog.iter().any(|s| s.id == v.stock_id))
                .collect();
            let n = list.len() as f32;
            let gap = 8.0;
            let width = n * MENU_DOT + (n - 1.0).max(0.0) * gap;
            let y = c.y + 2.0 * step - MENU_DOT / 2.0;
            for (i, v) in list.into_iter().enumerate() {
                let x = c.x - width / 2.0 + i as f32 * (MENU_DOT + gap);
                let colors = v
                    .colors
                    .iter()
                    .filter_map(|h| b::hex_color(h))
                    .map(|[r, g, b]| Color::from_rgb8(r, g, b))
                    .collect();
                dots.push((
                    Rectangle::new(Point::new(x, y), Size::new(MENU_DOT, MENU_DOT)),
                    v.stock_id.clone(),
                    colors,
                    v.stock_id == f.stock_furniture_id,
                ));
            }
        }
        let mut area = buttons
            .iter()
            .map(|(r, ..)| *r)
            .chain(dots.iter().map(|(r, ..)| r.expand(10.0)))
            .fold(foot.union(&delete), |a, r| a.union(&r));
        area = area.expand(6.0);
        ItemMenu {
            buttons,
            delete,
            dots,
            generic_dots,
            area,
        }
    }

    /// The furniture whose buttons show for the pointer at `p` (see [`menu_choice`]).
    fn menu_target(
        &self,
        size: Size,
        p: Point,
        build: &BuildView<'_>,
        current: Option<&str>,
    ) -> Option<String> {
        let under = self
            .furniture_under(size, p)
            .filter(|f| build.editing.furniture(self.map, f, None));
        let shown = current
            .and_then(|id| self.map.furniture_by_id(id))
            .map(|f| {
                let m = self.item_menu(size, f, build);
                let foot = self.footprint(size, f, 0.0, 0.0);
                (
                    f.id.as_str(),
                    MenuSpot {
                        on_button: m.on_button(p),
                        on_item: foot.contains(p),
                        in_area: m.area.contains(p),
                        under_overlaps: under
                            .is_some_and(|u| self.footprint(size, u, 0.0, 0.0).intersects(&foot)),
                    },
                )
            });
        menu_choice(shown, under.map(|f| f.id.as_str()))
    }

    fn draw_item_menu(
        &self,
        frame: &mut Frame,
        size: Size,
        state: &Interaction,
        build: &BuildView<'_>,
    ) {
        let Some(f) = build
            .hovered
            .or(build.demo_menu)
            .and_then(|id| self.map.furniture_by_id(id))
        else {
            return;
        };
        let menu = self.item_menu(size, f, build);
        let zoom = self.camera.zoom;
        let cursor = state.cursor;
        // The buttons step out of the way of a colour's preview.
        if let Some(stock) = &state.menu_variant {
            if let Some(img) = build
                .catalog
                .iter()
                .find(|s| s.id == *stock)
                .and_then(|s| s.image(f.rotation))
                && let Some(loaded) = sprite_image(self.images, &img.url, img.width, img.height)
            {
                let r = self.camera.rect(size, f.x, f.y, img.width, img.height);
                frame.draw_image(r, canvas::Image::new(loaded.handle.clone()));
            }
        } else {
            let r = self.footprint(size, f, 0.0, 0.0);
            let path = Path::rounded_rectangle(r.position(), r.size(), (12.0 * zoom).into());
            frame.fill(
                &path,
                Color {
                    a: HOVER_ALPHA,
                    ..theme::MAP_HOVER
                },
            );
            frame.stroke(
                &path,
                Stroke::default()
                    .with_width((4.0 * zoom).max(1.5))
                    .with_color(theme::MAP_HOVER),
            );
            let ink = theme::MAP_MENU_INK;
            for (r, _, glyph, on) in &menu.buttons {
                let hot = *on && cursor.is_some_and(|p| in_circle(r, p));
                let center = r.center();
                let radius = r.width / 2.0;
                frame.fill(
                    &Path::circle(Point::new(center.x, center.y + 2.0), radius + 1.0),
                    Color::BLACK.scale_alpha(0.18),
                );
                let fill = if hot {
                    theme::MAP_MENU_HOT
                } else {
                    theme::MAP_MENU
                };
                let alpha = if *on { 1.0 } else { 0.45 };
                frame.fill(&Path::circle(center, radius), fill.scale_alpha(alpha));
                let icon = radius * 1.05;
                frame.draw_svg(
                    Rectangle::new(
                        Point::new(center.x - icon / 2.0, center.y - icon / 2.0),
                        Size::new(icon, icon),
                    ),
                    iced::advanced::svg::Svg::new(glyph.handle()).color(ink.scale_alpha(alpha)),
                );
            }
            let d = menu.delete;
            let hot = cursor.is_some_and(|p| in_circle(&d, p));
            frame.fill(
                &Path::circle(
                    Point::new(d.center_x(), d.center_y() + 2.0),
                    d.width / 2.0 + 1.0,
                ),
                Color::BLACK.scale_alpha(0.2),
            );
            frame.fill(&Path::circle(d.center(), d.width / 2.0), theme::MAP_MENU);
            frame.fill(
                &Path::circle(d.center(), d.width / 2.0 - 3.0),
                if hot {
                    theme::MAP_MENU_DELETE_HOT
                } else {
                    theme::MAP_MENU_DELETE
                },
            );
            let icon = d.width * 0.5;
            frame.draw_svg(
                Rectangle::new(
                    Point::new(d.center_x() - icon / 2.0, d.center_y() - icon / 2.0),
                    Size::new(icon, icon),
                ),
                iced::advanced::svg::Svg::new(Icon::X.handle()).color(theme::MAP_MENU),
            );
        }
        if menu.dots.is_empty() {
            return;
        }
        let first = menu.dots[0].0;
        let last = menu.dots[menu.dots.len() - 1].0;
        let pill = Rectangle::new(
            Point::new(first.x - 8.0, first.y - 6.0),
            Size::new(last.x + last.width - first.x + 16.0, first.height + 12.0),
        );
        frame.fill(
            &Path::rounded_rectangle(pill.position(), pill.size(), (pill.height / 2.0).into()),
            theme::MAP_MENU,
        );
        for (r, stock, colors, selected) in &menu.dots {
            let c = r.center();
            let rad = r.width / 2.0;
            let hovered = state.menu_variant.as_deref() == Some(stock.as_str());
            if menu.generic_dots || colors.is_empty() {
                frame.fill(
                    &Path::circle(c, rad),
                    if *selected {
                        theme::MAP_MENU_INK
                    } else {
                        theme::MAP_MENU
                    },
                );
                frame.stroke(
                    &Path::circle(c, rad - 1.0),
                    Stroke::default()
                        .with_width(2.0)
                        .with_color(theme::MAP_MENU_RING),
                );
            } else {
                let n = colors.len() as f32;
                for (i, col) in colors.iter().enumerate() {
                    let from = std::f32::consts::FRAC_PI_2 + i as f32 / n * std::f32::consts::TAU;
                    let to = from + std::f32::consts::TAU / n;
                    let path = if colors.len() == 1 {
                        Path::circle(c, rad)
                    } else {
                        Path::new(|p| {
                            p.move_to(c);
                            p.arc(canvas::path::Arc {
                                center: c,
                                radius: rad,
                                start_angle: iced::Radians(from),
                                end_angle: iced::Radians(to),
                            });
                            p.close();
                        })
                    };
                    frame.fill(&path, *col);
                }
            }
            if *selected || hovered {
                frame.stroke(
                    &Path::circle(c, rad + 2.0),
                    Stroke::default()
                        .with_width(2.0)
                        .with_color(theme::MAP_MENU_INK),
                );
            }
        }
    }

    /// Every fifth line alone when the 20 px ones would be under 6 screen px apart.
    fn draw_grid(&self, frame: &mut Frame, size: Size) {
        let Some(floor) = self.map.current_floor() else {
            return;
        };
        let zoom = self.camera.zoom;
        let step = kumo_core::space::build::GRID as f32;
        let fine = step * zoom >= 6.0;
        let a = self.camera.to_screen(size, Point::ORIGIN);
        let b = self
            .camera
            .to_screen(size, Point::new(floor.width as f32, floor.height as f32));
        let light = Stroke::default()
            .with_width(1.0)
            .with_color(Color::BLACK.scale_alpha(0.10));
        let strong = Stroke::default()
            .with_width(1.0)
            .with_color(Color::BLACK.scale_alpha(0.22));
        let line = |frame: &mut Frame, from: Point, to: Point, i: usize| {
            if i % 5 == 0 {
                frame.stroke(&Path::line(from, to), strong);
            } else if fine {
                frame.stroke(&Path::line(from, to), light);
            }
        };
        let mut i = 0;
        let mut x = 0.0;
        while x <= floor.width as f32 {
            let sx = a.x + x * zoom;
            if sx >= 0.0 && sx <= size.width {
                line(
                    frame,
                    Point::new(sx, a.y.max(0.0)),
                    Point::new(sx, b.y.min(size.height)),
                    i,
                );
            }
            x += step;
            i += 1;
        }
        let (mut i, mut y) = (0, 0.0);
        while y <= floor.height as f32 {
            let sy = a.y + y * zoom;
            if sy >= 0.0 && sy <= size.height {
                line(
                    frame,
                    Point::new(a.x.max(0.0), sy),
                    Point::new(b.x.min(size.width), sy),
                    i,
                );
            }
            y += step;
            i += 1;
        }
    }

    /// The web client's fog: black at 30 % over what you cannot hear. One path, wound so
    /// that the non-zero rule leaves the clear part out: the Floor clockwise, the clear
    /// circle the other way, rooms clockwise again.
    fn current_fog(&self) -> Fog {
        let me = self
            .map
            .me()
            .map(|a| self.position(a))
            .map(|p| (f64::from(p.x), f64::from(p.y)));
        self.map.fog(me)
    }

    /// The fog now, and while you change area the one before fading out under it.
    fn draw_fogs(&self, frame: &mut Frame, size: Size, state: &Interaction) {
        let now = crate::frame_clock::now();
        let t = state
            .fog_before
            .as_ref()
            .map_or(1.0, |(_, at)| progress(*at, now, FOG_FADE).min(1.0));
        if let Some((before, _)) = state.fog_before.as_ref().filter(|_| t < 1.0) {
            self.draw_fog(frame, size, before, 1.0 - sine_in_out(t));
        }
        self.draw_fog(frame, size, &self.current_fog(), sine_in_out(t));
    }

    fn draw_fog(&self, frame: &mut Frame, size: Size, fog: &Fog, level: f32) {
        let Some(floor) = self.map.current_floor() else {
            return;
        };
        if level <= 0.0 {
            return;
        }
        let cam = self.camera;
        let screen_rect =
            |x: f64, y: f64, w: f64, h: f64| cam.rect(size, x + w / 2.0, y + h / 2.0, w, h);
        let color = Color {
            a: kumo_core::space::floor::FOG_ALPHA * level,
            ..theme::MAP_FOG
        };
        let floor_rect = screen_rect(0.0, 0.0, floor.width, floor.height);
        let path = match *fog {
            Fog::Clear => return,
            Fog::OutsideRoom { x, y, w, h } => Path::new(|p| {
                clockwise(p, floor_rect);
                counter_clockwise(p, screen_rect(x, y, w, h));
            }),
            Fog::Earshot { x, y, r } => Path::new(|p| {
                // The Floor, grown to hold the circle when you stand near its edge.
                let c = cam.to_screen(size, Point::new(x as f32, y as f32));
                let r = r as f32 * cam.zoom;
                let all = floor_rect.union(&Rectangle::new(
                    Point::new(c.x - r, c.y - r),
                    Size::new(2.0 * r, 2.0 * r),
                ));
                clockwise(p, all);
                const STEPS: usize = 72;
                for i in 0..=STEPS {
                    let a = -(i as f32) / STEPS as f32 * std::f32::consts::TAU;
                    let q = Point::new(c.x + r * a.cos(), c.y + r * a.sin());
                    if i == 0 {
                        p.move_to(q);
                    } else {
                        p.line_to(q);
                    }
                }
                p.close();
                for z in self.map.zones.values() {
                    clockwise(p, screen_rect(z.x, z.y, z.width, z.height));
                }
            }),
            Fog::Rooms => Path::new(|p| {
                for z in self.map.zones.values() {
                    clockwise(p, screen_rect(z.x, z.y, z.width, z.height));
                }
            }),
        };
        frame.fill(
            &path,
            Fill {
                style: color.into(),
                rule: canvas::fill::Rule::NonZero,
            },
        );
    }

    /// Hover on interactive furniture (the web client's white overlay), and in build mode the
    /// selection, the drag in progress and the item in hand.
    fn draw_furniture_marks(&self, frame: &mut Frame, size: Size, state: &Interaction) {
        let primary = Stroke::default()
            .with_width(2.5)
            .with_color(theme::t().primary);
        let Some(build) = &self.build else {
            let now = crate::frame_clock::now();
            for g in &state.glows {
                let (Some(f), level) = (self.map.furniture_by_id(&g.id), g.level(now)) else {
                    continue;
                };
                if level <= 0.0 {
                    continue;
                }
                let r = self.footprint(size, f, 0.0, 0.0);
                let zoom = self.camera.zoom;
                let path = Path::rounded_rectangle(r.position(), r.size(), (12.0 * zoom).into());
                let tint = |a: f32| Color {
                    a: a * level,
                    ..theme::MAP_HOVER
                };
                frame.fill(&path, tint(HOVER_ALPHA));
                frame.stroke(
                    &path,
                    Stroke::default()
                        .with_width((4.0 * zoom).max(1.5))
                        .with_color(tint(1.0)),
                );
            }
            return;
        };
        if build.grid {
            self.draw_grid(frame, size);
        }
        for r in &build.locked {
            let a = self.camera.to_screen(size, r.position());
            let b = self
                .camera
                .to_screen(size, Point::new(r.x + r.width, r.y + r.height));
            frame.fill(
                &Path::rectangle(a, Size::new(b.x - a.x, b.y - a.y)),
                Color::from_rgba(0.0, 0.0, 0.0, 0.3),
            );
        }
        let world = state
            .cursor
            .map(|c| self.camera.to_world(size, c))
            .or(build.demo_at);
        let moved = |from: Point| world.map_or(Vector::ZERO, |w| w - from);
        match build.tab {
            Tab::Furniture => {
                if let Some(f) = build.selected.and_then(|id| self.map.furniture_by_id(id)) {
                    let r = self.footprint(size, f, 0.0, 0.0);
                    frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
                }
                if let Some((Drag::Furniture { id }, from)) = &state.drag
                    && let Some(f) = self.map.furniture_by_id(id)
                    && state.dragging
                {
                    let mut d = moved(*from);
                    if build.snap {
                        let to = |v: f64, by: f32| {
                            kumo_core::space::build::snap(
                                v + f64::from(by),
                                kumo_core::space::build::GRID,
                            )
                        };
                        d = Vector::new((to(f.x, d.x) - f.x) as f32, (to(f.y, d.y) - f.y) as f32);
                    }
                    let r = self.camera.rect(
                        size,
                        f.x + f64::from(d.x),
                        f.y + f64::from(d.y),
                        f.img_width,
                        f.img_height,
                    );
                    if let Some(img) =
                        sprite_image(self.images, &f.image_url, f.img_width, f.img_height)
                    {
                        frame
                            .draw_image(r, canvas::Image::new(img.handle.clone()).opacity(0.7_f32));
                    }
                    self.draw_framed_picture(frame, size, f, d, 0.7);
                    let r = self.footprint(size, f, d.x, d.y);
                    frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
                }
                if !build.tool && !state.dragging {
                    self.draw_item_menu(frame, size, state, build);
                }
            }
            Tab::Rooms => {
                for z in self.map.zones.values() {
                    let r = self.camera.rect(
                        size,
                        z.x + z.width / 2.0,
                        z.y + z.height / 2.0,
                        z.width,
                        z.height,
                    );
                    let selected = build.selected_zone == Some(z.id.as_str());
                    frame.stroke(
                        &Path::rectangle(r.position(), r.size()),
                        if selected {
                            primary
                        } else {
                            Stroke::default().with_width(1.0).with_color(Color {
                                a: 0.7,
                                ..Color::WHITE
                            })
                        },
                    );
                    let corner = Point::new(r.x + r.width, r.y + r.height);
                    frame.fill(
                        &Path::circle(corner, 6.0),
                        if selected {
                            theme::t().primary
                        } else {
                            Color::WHITE
                        },
                    );
                }
                if let Some((drag, from)) = &state.drag
                    && state.dragging
                {
                    let d = moved(*from);
                    let outline = match drag {
                        Drag::Zone { id } => self.map.zones.get(id).map(|z| {
                            let x = kumo_core::space::build::snap(
                                z.x + f64::from(d.x),
                                kumo_core::space::build::GRID,
                            );
                            let y = kumo_core::space::build::snap(
                                z.y + f64::from(d.y),
                                kumo_core::space::build::GRID,
                            );
                            (x, y, z.width, z.height)
                        }),
                        Drag::Resize { id } => self.map.zones.get(id).map(|z| {
                            let step = kumo_core::space::build::ROOM_STEP;
                            let w = kumo_core::space::build::snap(z.width + f64::from(d.x), step)
                                .max(step);
                            let h = kumo_core::space::build::snap(z.height + f64::from(d.y), step)
                                .max(step);
                            (z.x, z.y, w, h)
                        }),
                        Drag::Furniture { .. } => None,
                    };
                    if let Some((x, y, w, h)) = outline {
                        let r = self.camera.rect(size, x + w / 2.0, y + h / 2.0, w, h);
                        frame.fill_rectangle(
                            r.position(),
                            r.size(),
                            Color {
                                a: 0.15,
                                ..theme::t().primary
                            },
                        );
                        frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
                    }
                }
            }
        }
        if build.wall_tool
            && let Some(c) = state.cursor
            && let Some((zone, wall)) = self.wall_under(size, c)
            && let Some(w) = self
                .map
                .zones
                .get(&zone)
                .and_then(|z| z.walls.iter().find(|w| w.id == wall))
        {
            let r = self.camera.rect(size, w.x, w.y, w.width, w.height);
            frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
        }
        if let (Some(ghost), Some(w)) = (&build.ghost, world) {
            self.draw_ghost(frame, size, build, ghost, w, primary);
        }
    }

    /// Furniture is hidden off the Floor, as in the web client.
    fn draw_ghost(
        &self,
        frame: &mut Frame,
        size: Size,
        build: &BuildView<'_>,
        ghost: &Ghost,
        w: Point,
        primary: Stroke<'_>,
    ) {
        use kumo_core::space::build as b;
        let floor = self.map.current_floor().map(|f| (f.width, f.height));
        let on_floor = |x: f64, y: f64| {
            floor.is_some_and(|(fw, fh)| x >= 0.0 && y >= 0.0 && x <= fw && y <= fh)
        };
        let (mut x, mut y) = (f64::from(w.x), f64::from(w.y));
        match ghost {
            Ghost::Sprite {
                url,
                width,
                height,
                foot,
            } => {
                if build.snap {
                    (x, y) = (b::snap(x, b::GRID), b::snap(y, b::GRID));
                }
                if !on_floor(x, y) {
                    return;
                }
                let ok = build.editing.footprint(self.map, x, y, foot.0, foot.1);
                let r = self.camera.rect(size, x, y, *width, *height);
                let red = self
                    .images
                    .get(url, sprite_key(url, *width, *height, true).shape);
                match (ok, sprite_image(self.images, url, *width, *height), red) {
                    (true, Some(img), _) => {
                        frame.draw_image(r, canvas::Image::new(img.handle.clone()));
                    }
                    (false, _, Some(img)) | (false, Some(img), None) => {
                        frame
                            .draw_image(r, canvas::Image::new(img.handle.clone()).opacity(0.5_f32));
                    }
                    (_, None, _) => {
                        let foot = self.camera.rect(size, x, y, foot.0, foot.1);
                        let stroke = if ok {
                            primary
                        } else {
                            Stroke::default()
                                .with_width(2.5)
                                .with_color(theme::t().destructive)
                        };
                        frame.stroke(&Path::rectangle(foot.position(), foot.size()), stroke);
                    }
                }
            }
            Ghost::Room {
                width,
                height,
                image,
            } => {
                let (left, top) = (
                    b::snap(x - width / 2.0, b::GRID).max(0.0),
                    b::snap(y - height / 2.0, b::GRID).max(0.0),
                );
                let overlap = b::room_overlap(
                    self.map,
                    floor.unwrap_or((0.0, 0.0)),
                    left,
                    top,
                    *width,
                    *height,
                );
                let (pw, ph) = room_picture(*width, *height);
                if let Some(url) = image
                    && let Some(img) = sprite_image(self.images, url, pw, ph)
                {
                    let r = self.camera.rect(
                        size,
                        left + width / 2.0,
                        top + height / 2.0 + ROOM_PICTURE_DROP,
                        pw,
                        ph,
                    );
                    frame.draw_image(r, canvas::Image::new(img.handle.clone()).opacity(0.5_f32));
                }
                let r = self.camera.rect(
                    size,
                    left + width / 2.0,
                    top + height / 2.0,
                    *width,
                    *height,
                );
                let tint = match overlap {
                    b::Overlap::Overlap => theme::MAP_ROOM_OVERLAP.scale_alpha(0.4),
                    b::Overlap::Adjacent => theme::MAP_ROOM_ADJACENT.scale_alpha(0.4),
                    b::Overlap::None => theme::t().primary.scale_alpha(0.15),
                };
                frame.fill_rectangle(r.position(), r.size(), tint);
                frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
            }
            Ghost::Flooring {
                thumbnail,
                tile,
                none,
            } => {
                if !on_floor(x, y) {
                    return;
                }
                let target = match self.map.zone_at(x, y) {
                    Some(z) => Some((z.x, z.y, z.width, z.height)),
                    None if build.can_build => floor.map(|(fw, fh)| (0.0, 0.0, fw, fh)),
                    None => None,
                };
                if let Some((zx, zy, zw, zh)) = target {
                    if !none {
                        tiles(
                            frame,
                            self.images,
                            &self.camera,
                            size,
                            tile,
                            (zx, zy, zw, zh),
                        );
                    }
                    let r = self.camera.rect(size, zx + zw / 2.0, zy + zh / 2.0, zw, zh);
                    frame.stroke(&Path::rectangle(r.position(), r.size()), primary);
                }
                let s = FLOORING_SWATCH;
                if let Some(img) = sprite_image(self.images, thumbnail, s, s) {
                    let r = self.camera.rect(size, x, y, s, s);
                    frame.draw_image(r, canvas::Image::new(img.handle.clone()));
                }
            }
        }
    }

    /// Build mode's mouse: drag furniture or rooms, resize rooms by their corner, click to
    /// select or to use the tool in hand. Dragging anything else pans.
    fn update_build(
        &self,
        build: &BuildView<'_>,
        state: &mut Interaction,
        event: &mouse::Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<MapEvent>> {
        let size = bounds.size();
        let publish = |a: MapAction| Some(Action::publish(MapEvent::Build(a)).and_capture());
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let at = cursor.position_in(bounds)?;
                let world = self.camera.to_world(size, at);
                // A button on the furniture under the pointer acts on its release.
                if build.tab == Tab::Furniture
                    && !build.tool
                    && let Some(f) = build.hovered.and_then(|id| self.map.furniture_by_id(id))
                {
                    let menu = self.item_menu(size, f, build);
                    if let Some(act) = menu.hit(at) {
                        state.menu_press = Some((f.id.clone(), act));
                    }
                    // A greyed button takes the press too, rather than what lies under it.
                    if menu.on_button(at) {
                        state.pressed = None;
                        state.drag = None;
                        return Some(Action::capture());
                    }
                }
                state.pressed = Some(at);
                state.dragging = false;
                state.drag = if build.tool {
                    None
                } else {
                    match build.tab {
                        Tab::Furniture => self
                            .furniture_under(size, at)
                            .map(|f| Drag::Furniture { id: f.id.clone() }),
                        Tab::Rooms => self
                            .handle_under(size, at)
                            .map(|id| Drag::Resize { id })
                            .or_else(|| {
                                self.map
                                    .zone_at(f64::from(world.x), f64::from(world.y))
                                    .map(|z| Drag::Zone { id: z.id.clone() })
                            }),
                    }
                }
                .map(|d| (d, world));
                Some(Action::capture())
            }
            mouse::Event::CursorLeft => {
                state.cursor = None;
                state.menu_variant = None;
                state.hovered_furniture = None;
                if build.hovered.is_some() {
                    return publish(MapAction::Hover(None));
                }
                Some(Action::request_redraw())
            }
            mouse::Event::CursorMoved { .. } => {
                let at = cursor.position_in(bounds);
                state.cursor = at;
                if let (Some(from), Some(at)) = (state.pressed, at) {
                    if state.dragging || from.distance(at) > 4.0 {
                        state.dragging = true;
                        if state.drag.is_some() {
                            return Some(Action::request_redraw().and_capture());
                        }
                        state.pressed = Some(at);
                        return Some(Action::publish(MapEvent::Pan(at - from)).and_capture());
                    }
                    return None;
                }
                let hovered = match (build.tab, at) {
                    (Tab::Furniture, Some(p)) if !build.tool => {
                        self.menu_target(size, p, build, build.hovered)
                    }
                    _ => None,
                };
                let variant = match (&hovered, at) {
                    (Some(id), Some(p)) => self.map.furniture_by_id(id).and_then(|f| {
                        match self.item_menu(size, f, build).hit(p) {
                            Some(ItemAct::Variant(s)) => Some(s),
                            _ => None,
                        }
                    }),
                    _ => None,
                };
                let menu_changed = hovered.as_deref() != build.hovered;
                let redraw = menu_changed
                    || variant != state.menu_variant
                    || hovered.is_some()
                    || build.tool
                    || build.tab == Tab::Rooms;
                state.hovered_furniture = hovered.clone();
                state.menu_variant = variant;
                if menu_changed {
                    return Some(Action::publish(MapEvent::Build(MapAction::Hover(hovered))));
                }
                redraw.then(Action::request_redraw)
            }
            mouse::Event::ButtonReleased(mouse::Button::Left)
                if let Some((id, act)) = state.menu_press.take() =>
            {
                let at = cursor.position_in(bounds)?;
                let f = self.map.furniture_by_id(&id)?;
                if self.item_menu(size, f, build).hit(at).as_ref() == Some(&act) {
                    if act == ItemAct::Delete {
                        state.hovered_furniture = None;
                    }
                    return publish(MapAction::Item { id, act });
                }
                Some(Action::capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let pressed = state.pressed.take()?;
                let drag = state.drag.take();
                let at = cursor.position_in(bounds).unwrap_or(pressed);
                let world = self.camera.to_world(size, at);
                if std::mem::take(&mut state.dragging) {
                    let Some((drag, from)) = drag else {
                        return Some(Action::capture());
                    };
                    let d = world - from;
                    return match drag {
                        Drag::Furniture { id } => {
                            let f = self.map.furniture_by_id(&id)?;
                            publish(MapAction::MoveFurniture {
                                id,
                                to: Point::new(f.x as f32 + d.x, f.y as f32 + d.y),
                            })
                        }
                        Drag::Zone { id } => publish(MapAction::MoveZone { id, by: d }),
                        Drag::Resize { id } => {
                            let z = self.map.zones.get(&id)?;
                            publish(MapAction::ResizeZone {
                                id,
                                size: Size::new(z.width as f32 + d.x, z.height as f32 + d.y),
                            })
                        }
                    };
                }
                if build.wall_tool {
                    return match self.wall_under(size, at) {
                        Some((zone, wall)) => publish(MapAction::Wall { zone, wall }),
                        None => Some(Action::capture()),
                    };
                }
                if build.tool {
                    return publish(MapAction::Click {
                        at: world,
                        keep: state.modifiers.shift(),
                    });
                }
                match build.tab {
                    Tab::Furniture => publish(MapAction::SelectFurniture(
                        self.furniture_under(size, at).map(|f| f.id.clone()),
                    )),
                    Tab::Rooms => publish(MapAction::SelectZone(
                        self.map
                            .zone_at(f64::from(world.x), f64::from(world.y))
                            .map(|z| z.id.clone()),
                    )),
                }
            }
            _ => None,
        }
    }

    /// The Door under the cursor flashes white, as in the official app, which draws nothing
    /// else on Doors: open or closed they are just their wall sprite.
    fn draw_door_flash(&self, frame: &mut Frame, size: Size, state: &Interaction) {
        let Some(((zone, wall), since)) = &state.flash else {
            return;
        };
        let level = if crate::anim::reduced() {
            // No flash with less motion: a steady highlight while it is under the cursor.
            if state.hovered_door.as_ref() == Some(&(zone.clone(), wall.clone())) {
                DOOR_FLASH_ALPHA
            } else {
                0.0
            }
        } else {
            door_flash(crate::frame_clock::now().saturating_duration_since(*since))
        };
        let Some(w) = self
            .map
            .zones
            .get(zone)
            .and_then(|z| z.walls.iter().find(|w| w.id == *wall))
        else {
            return;
        };
        if level > 0.0 {
            let r = self.camera.rect(size, w.x, w.y, w.width, w.height);
            frame.fill(
                &Path::rectangle(r.position(), r.size()),
                Color {
                    a: level,
                    ..theme::MAP_HOVER
                },
            );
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

        for s in self.floor_sprites() {
            let (url, x, y, w, h) = s.place();
            let r = cam.rect(size, x, y, w, h);
            if r.intersection(&full).is_none() {
                continue;
            }
            let moving = matches!(s, Sprite::Item(f) if self.moving_gif(size, f).is_some());
            if !moving && let Some(img) = sprite_image(self.images, url, w, h) {
                frame.draw_image(
                    r,
                    canvas::Image::new(img.handle.clone()).filter_method(FilterMethod::Linear),
                );
            }
            if !moving && let Sprite::Item(f) = s {
                self.draw_framed_picture(frame, size, f, Vector::ZERO, 1.0);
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
                let alpha = fade(px, FURNITURE_TEXT_FULL, FURNITURE_TEXT_GONE);
                if alpha > 0.0 {
                    frame.fill_text(Text {
                        content: text.to_string(),
                        position: r.center(),
                        color: theme::INK.scale_alpha(alpha),
                        size: text_size(px),
                        font: theme::MEDIUM,
                        align_x: alignment::Horizontal::Center.into(),
                        align_y: alignment::Vertical::Center,
                        ..Text::default()
                    });
                }
            }
        }
    }

    /// Walls and furniture under people, back to front.
    fn floor_sprites(&self) -> Vec<Sprite<'a>> {
        let map: &'a FloorMap = self.map;
        let Some(floor) = map.current_floor() else {
            return Vec::new();
        };
        let mut zones: Vec<_> = map.zones.values().collect();
        zones.sort_by(|a, b| a.id.cmp(&b.id));
        let mut sprites: Vec<(f64, Sprite<'a>)> = Vec::new();
        for z in zones {
            for w in &z.walls {
                let d = kumo_core::space::floor::depth(5.0, w.y, w.height, floor.height)
                    + f64::from(u8::from(w.corner));
                sprites.push((d, Sprite::Wall(w)));
            }
        }
        for f in map
            .furniture
            .iter()
            .filter(|f| f.elevation < OVERHEAD_ELEVATION && f.visible_to(self.host))
        {
            sprites.push((f.depth(floor.height), Sprite::Item(f)));
        }
        sprites.sort_by(|a, b| a.0.total_cmp(&b.0));
        sprites.into_iter().map(|(_, s)| s).collect()
    }

    /// Furniture over people, back to front.
    fn overhead_sprites(&self) -> Vec<Sprite<'a>> {
        let map: &'a FloorMap = self.map;
        let mut items: Vec<_> = map
            .furniture
            .iter()
            .filter(|f| f.elevation >= OVERHEAD_ELEVATION && f.visible_to(self.host))
            .collect();
        let height = map.current_floor().map_or(0.0, |f| f.height);
        items.sort_by(|a, b| a.depth(height).total_cmp(&b.depth(height)));
        items.into_iter().map(Sprite::Item).collect()
    }

    /// `f`'s animation, when it is on screen large enough to be seen moving. Such furniture is
    /// left out of the cached layers and drawn by [`FloorView::moving_layer`] on every frame.
    fn moving_gif(&self, size: Size, f: &Furniture) -> Option<&'a Loaded> {
        let images: &'a Images = self.images;
        let (w, h) = moving_size(f);
        let r = self.camera.rect(size, f.x, f.y, w, h);
        if r.width.max(r.height) < GIF_MIN_SIDE
            || r.intersection(&Rectangle::new(Point::ORIGIN, size))
                .is_none()
        {
            return None;
        }
        gif_image(images, f, self.camera.zoom)
    }

    /// Before each redraw: notices a change of area for the fog's crossfade, drops finished
    /// fades, and asks for the next frame while a fade or a Door's flash runs.
    fn transitions(&self, state: &mut Interaction, now: Instant) -> Option<Action<MapEvent>> {
        let fog = self.current_fog();
        if let Some(old) = state.fog.take()
            && !same_area(&old, &fog)
        {
            state.fog_before = Some((old, now));
        }
        state.fog = Some(fog);
        if state
            .fog_before
            .as_ref()
            .is_some_and(|(_, at)| progress(*at, now, FOG_FADE) >= 1.0)
        {
            state.fog_before = None;
        }
        state.glows.retain(|g| g.on || !g.settled(now));
        let flashing = !crate::anim::reduced()
            && state
                .flash
                .as_ref()
                .is_some_and(|(_, at)| now.saturating_duration_since(*at) < 2 * DOOR_FLASH);
        let moving =
            state.fog_before.is_some() || state.glows.iter().any(|g| !g.settled(now)) || flashing;
        moving.then(Action::request_redraw)
    }

    /// When the next frame of a GIF on screen in this layer is due: the layer asks for a
    /// redraw just then, so each frame shows for its own delay and nothing ticks while no GIF
    /// is in view.
    fn next_gif_change(&self, size: Size, now: Instant) -> Option<Instant> {
        let overhead = self.layer == Layer::Overhead;
        self.map
            .furniture
            .iter()
            .filter(|f| (f.elevation >= OVERHEAD_ELEVATION) == overhead && f.visible_to(self.host))
            .filter_map(|f| self.moving_gif(size, f)?.next_change(now))
            .min()
    }

    /// The moving GIFs among `sprites` (back to front) at their current frames, with the still
    /// sprites in front of them drawn again over them. `None`, and no tick asked for, when
    /// none is on screen: the cached layers alone are drawn then.
    fn moving_layer(
        &self,
        renderer: &Renderer,
        size: Size,
        sprites: impl FnOnce() -> Vec<Sprite<'a>>,
        layer: impl Fn(&Furniture) -> bool,
    ) -> Option<Geometry> {
        let any = self
            .map
            .furniture
            .iter()
            .filter(|f| layer(f) && f.visible_to(self.host))
            .any(|f| self.moving_gif(size, f).is_some());
        if !any {
            return None;
        }
        let sprites: Vec<(Sprite, Rectangle, Option<&Loaded>)> = sprites()
            .into_iter()
            .map(|s| {
                let (_, x, y, w, h) = s.place();
                let gif = match s {
                    Sprite::Item(f) => self.moving_gif(size, f),
                    Sprite::Wall(_) => None,
                };
                (s, self.camera.rect(size, x, y, w, h), gif)
            })
            .collect();
        let order: Vec<(Rectangle, bool)> =
            sprites.iter().map(|(_, r, g)| (*r, g.is_some())).collect();
        let mut frame = Frame::new(renderer, size);
        for i in over_moving(&order) {
            let (s, r, gif) = &sprites[i];
            let (url, _, _, w, h) = s.place();
            let framed = matches!(s, Sprite::Item(f) if f.framed_picture().is_some());
            // A frame stays still; only its picture moves.
            if (gif.is_none() || framed)
                && let Some(img) = sprite_image(self.images, url, w, h)
            {
                frame.draw_image(*r, canvas::Image::new(img.handle.clone()));
            }
            match (s, gif) {
                (Sprite::Item(f), Some(l)) => {
                    let (pw, ph) = moving_size(f);
                    let at = self.camera.rect(size, f.x, f.y, pw, ph);
                    let handle = self.images.moving_on_floor(l);
                    frame.draw_image(at, canvas::Image::new(handle.clone()));
                }
                (Sprite::Item(f), None) => {
                    self.draw_framed_picture(&mut frame, size, f, Vector::ZERO, 1.0);
                }
                (Sprite::Wall(_), _) => {}
            }
        }
        Some(frame.into_geometry())
    }

    /// Room names, above the furniture (meshes draw under images within a layer).
    fn draw_room_names(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let mut zones: Vec<_> = self.map.zones.values().collect();
        zones.sort_by(|a, b| a.id.cmp(&b.id));
        let alpha = fade(cam.zoom, ROOMS_FULL, ROOMS_GONE);
        if !self.show_rooms || alpha <= 0.0 {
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
            label(
                frame,
                &z.name,
                at,
                font,
                theme::ROOM_LABEL_BG.scale_alpha(alpha),
                Color::WHITE.scale_alpha(alpha),
            );
        }
    }

    fn draw_overhead(&self, frame: &mut Frame, size: Size) {
        let full = Rectangle::new(Point::ORIGIN, size);
        for s in self.overhead_sprites() {
            let Sprite::Item(f) = s else { continue };
            let r = self.camera.rect(size, f.x, f.y, f.img_width, f.img_height);
            if r.intersection(&full).is_none() || self.moving_gif(size, f).is_some() {
                continue;
            }
            if let Some(img) = sprite_image(self.images, &f.image_url, f.img_width, f.img_height) {
                frame.draw_image(r, canvas::Image::new(img.handle.clone()));
            }
            self.draw_framed_picture(frame, size, f, Vector::ZERO, 1.0);
        }
    }

    /// Drawn right after its frame's sprite, as the web client adds it over the frame.
    fn draw_framed_picture(
        &self,
        frame: &mut Frame,
        size: Size,
        f: &Furniture,
        by: Vector,
        opacity: f32,
    ) {
        let Some((url, w, h)) = f.framed_picture() else {
            return;
        };
        if let Some(img) = sprite_image(self.images, url, w, h) {
            let r = self
                .camera
                .rect(size, f.x + f64::from(by.x), f.y + f64::from(by.y), w, h);
            frame.draw_image(
                r,
                canvas::Image::new(img.handle.clone())
                    .filter_method(FilterMethod::Linear)
                    .opacity(opacity),
            );
        }
    }

    /// Back to front: your own sessions on other devices (the official app, a phone), which stand
    /// where you stand, behind everyone; then lower on the map in front. The ids settle ties, so
    /// two people on one spot do not swap places from frame to frame.
    fn draw_order(&self) -> Vec<&Avatar> {
        let my_uid = self.map.me().map(|m| m.uid.as_str());
        let yours_elsewhere =
            |a: &Avatar| !a.is_self && my_uid.is_some_and(|u| !u.is_empty() && u == a.uid);
        let mut people: Vec<&Avatar> = self.map.avatars_here().collect();
        people.sort_by(|a, b| {
            yours_elsewhere(b)
                .cmp(&yours_elsewhere(a))
                .then(self.position(a).y.total_cmp(&self.position(b).y))
                .then(a.is_self.cmp(&b.is_self))
                .then_with(|| a.id.cmp(&b.id))
        });
        people
    }

    fn draw_avatars(&self, frame: &mut Frame, size: Size) {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        let d = avatar_side(cam.zoom);
        let people = self.draw_order();

        if let Some((target, age)) = self.walk_target {
            let p = cam.to_screen(size, target);
            frame.stroke(
                &Path::circle(p, 8.0),
                Stroke::default()
                    .with_width(2.0)
                    .with_color(theme::t().primary),
            );
            // The official app's answer to a click, before the server moves you: a ring growing
            // from 16 to 64 px and fading out over 0.4 s (cubic ease-out).
            let t = age / crate::app::RIPPLE.as_secs_f32();
            if t < 1.0 {
                let eased = 1.0 - (1.0 - t).powi(3);
                frame.stroke(
                    &Path::circle(p, 16.0 * (1.0 + 3.0 * eased) * cam.zoom),
                    Stroke::default().with_width(2.0).with_color(Color {
                        a: 1.0 - eased,
                        ..theme::t().primary
                    }),
                );
            }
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
            self.draw_person(frame, full, a, center, d);
        }
    }

    /// A person's photo (or camera), with the speaking and selection rings.
    fn draw_person(&self, frame: &mut Frame, full: Rectangle, a: &Avatar, center: Point, d: f32) {
        match self.videos.get(&a.id) {
            Some(video) => {
                let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
                let mut image = canvas::Image::new(video.clone());
                image.border_radius = (d * crate::look::get().corner).into();
                draw_rounded_image(
                    frame,
                    full,
                    Rectangle::new(top_left, Size::new(d, d)),
                    image,
                );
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

    /// Everything written over people (badges, drinks, name plates), person by person in the
    /// people's order, so that whoever stands in front hides the plate of whoever stands behind,
    /// as in the official app. People whose marks overlap nobody drawn before them share a
    /// layer; the others start a new one, over which their photo is drawn again (the People
    /// layer is below the earlier plates).
    fn draw_labels(&self, renderer: &Renderer, size: Size) -> Vec<Geometry> {
        let cam = self.camera;
        let full = Rectangle::new(Point::ORIGIN, size);
        let d = avatar_side(cam.zoom);
        let people: Vec<(&Avatar, Point)> = self
            .draw_order()
            .into_iter()
            .map(|a| (a, cam.to_screen(size, self.position(a))))
            .filter(|(_, center)| full.expand(d).contains(*center))
            .collect();
        // Someone standing on the very spot of someone in front of them (your own session on
        // another device, under you) is hidden whole: their plate would only peek out around
        // the front one's.
        let people: Vec<(&Avatar, Point)> = people
            .iter()
            .enumerate()
            .filter(|(i, (_, c))| {
                !people[i + 1..]
                    .iter()
                    .any(|(_, front)| front.distance(*c) < d * SAME_SPOT)
            })
            .map(|(_, p)| *p)
            .collect();
        let far_names = crate::look::get().far_names;
        let boxes: Vec<Rectangle> = people
            .iter()
            .map(|(a, c)| {
                let b = marks_box(*c, d);
                if self.presenting.contains(&a.id) {
                    b.union(&view_button(*c, d, self.is_viewing(a), far_names))
                } else {
                    b
                }
            })
            .collect();
        let groups = depth_groups(&boxes);
        let mut layers = Vec::new();
        let mut i = 0;
        while i < people.len() {
            let group = groups[i];
            let end = groups[i..]
                .iter()
                .position(|g| *g != group)
                .map_or(people.len(), |n| i + n);
            if group > 0 {
                let mut photos = Frame::new(renderer, size);
                for (a, center) in &people[i..end] {
                    self.draw_person(&mut photos, full, a, *center, d);
                }
                layers.push(photos.into_geometry());
            }
            let mut marks = Frame::new(renderer, size);
            for (a, center) in &people[i..end] {
                self.draw_marks(&mut marks, a, *center, d);
            }
            layers.push(marks.into_geometry());
            i = end;
        }
        layers
    }

    /// One person's badge, emoji, drink, name plate, status message and connection note.
    fn draw_marks(&self, frame: &mut Frame, a: &Avatar, center: Point, d: f32) {
        let top_left = Point::new(center.x - d / 2.0, center.y - d / 2.0);
        let look = crate::look::get();
        if look.badges
            && let Some(b) = badge_for(a)
        {
            let ((bg, fg), glyph) = match b {
                Badge::SoundOff => (SOUND_OFF_BADGE, Icon::Headphones),
                Badge::Away => (AWAY_BADGE, Icon::Coffee),
                Badge::Hand => (HAND_BADGE, Icon::Hand),
            };
            status_badge(frame, center, d, bg, fg, glyph);
        }
        // Under a reaction, which takes the same corner for a moment.
        if self.recording.contains(&a.id) {
            recording_mark(frame, center, d);
        }
        if let Some(e) = &a.emoji {
            reaction(frame, top_left, e, d);
        }
        if self.presenting.contains(&a.id) {
            draw_view_button(frame, center, d, self.is_viewing(a), look.far_names);
        }
        if let Some(drink) = &a.drink
            && d >= DRINK_MIN_AVATAR
        {
            let alpha = self
                .sips
                .get(&a.id)
                .filter(|_| !crate::anim::reduced())
                .map_or(1.0, |at| {
                    (at.elapsed().as_secs_f32() / DRINK_APPEAR.as_secs_f32()).min(1.0)
                });
            super::drinks::draw(frame, self.images, drink, center, d, alpha);
        }
        let highlighted = self.selected == Some(a.id.as_str());
        // Your sessions on other devices have their name plate like everyone else; this
        // one says "You".
        let alpha = if highlighted || a.is_self {
            1.0
        } else if self.show_names {
            fade(self.camera.zoom, NAMES_FULL, NAMES_GONE)
        } else {
            0.0
        };
        if alpha > 0.0 {
            // Kumo knows a microphone is off only from its own call, so only people in it get
            // the dot: none means "on" or "unknown", never a guess.
            let muted = self.mic_off.contains(&a.id);
            // A status message wherever its name is drawn.
            let message = self
                .people
                .get(&a.id)
                .filter(|_| alpha > 0.0)
                .map_or("", |p| p.status_message.as_str());
            let plate = faded_name_plate(
                frame,
                display_name(a),
                message,
                center,
                d,
                &look,
                alpha,
                muted,
            );
            if let Some(words) = a.network.and_then(|q| q.label()) {
                let gap = 2.0 * (d / AVATAR_SIZE);
                let gap = if look.far_names { gap.max(2.0) } else { gap };
                let top = plate.y + plate.height + gap;
                network_note(frame, words, center, d, top, look.far_names, alpha);
            }
        }
    }
}

/// Two people closer than this many avatar sides stand on one spot.
const SAME_SPOT: f32 = 0.1;

/// Generously, the box a person's photo and marks may cover: the badge 20 px outside the top
/// right corner, the emoji at the top left, the drink out to the left, and below the plate,
/// status message and connection note (each with its smallest readable size).
fn marks_box(center: Point, d: f32) -> Rectangle {
    let s = d / AVATAR_SIZE;
    let half_w = (0.75 * d)
        .max(MIN_PLATE_WIDTH / 2.0)
        .max(0.5 * d + 20.0 * s + 2.0);
    let top = center.y - (0.5 * d + 22.0 * s).max(0.5 * d + 14.0);
    let bottom = center.y + 0.5 * d + (100.0 * s).max(64.0);
    Rectangle::new(
        Point::new(center.x - half_w, top),
        Size::new(2.0 * half_w, bottom - top),
    )
}

/// Splits people, back to front, into runs drawn one layer each: a run ends where the next
/// person's box overlaps a box already in it. Returns each person's run, counting from 0.
pub fn depth_groups(boxes: &[Rectangle]) -> Vec<usize> {
    let mut out = Vec::with_capacity(boxes.len());
    let mut group = 0;
    let mut start = 0;
    for (i, b) in boxes.iter().enumerate() {
        if boxes[start..i].iter().any(|o| o.intersects(b)) {
            group += 1;
            start = i;
        }
        out.push(group);
    }
    out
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
    match avatar_image(images, url, d) {
        Some(mut image) => {
            image.opacity *= theme::fade();
            frame.draw_image(Rectangle::new(top_left, Size::new(d, d)), image);
        }
        None => {
            frame.fill(
                &Path::rounded_rectangle(
                    top_left,
                    Size::new(d, d),
                    (d * crate::look::get().corner).into(),
                ),
                theme::faded(theme::initials_bg(name)),
            );
            frame.fill_text(Text {
                content: name
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "?".into()),
                position: center,
                color: theme::faded(Color::WHITE),
                size: text_size(d * 0.46),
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
/// Returns the plate's box.
pub fn name_plate(
    frame: &mut Frame,
    name: &str,
    center: Point,
    d: f32,
    look: &crate::look::Look,
) -> Rectangle {
    faded_name_plate(frame, name, "", center, d, look, theme::fade(), false)
}

/// The narrowest a plate gets when zoomed far out, where the avatar is tiny but the name
/// should still be readable.
/// Far out a plate widens past its avatar so a name fits in full.
const MIN_PLATE_WIDTH: f32 = 140.0;
/// Far out a name stays this big: smaller, unhinted glyphs break up into grey specks.
const MIN_PLATE_FONT: f32 = 12.0;
/// Under this a name is drawn a weight heavier, so its thin strokes keep whole pixels.
const SMALL_PLATE_FONT: f32 = 12.0;

/// A name cut to `max` characters, the last one an ellipsis.
pub fn ellipsize(name: &str, max: usize) -> std::borrow::Cow<'_, str> {
    if name.chars().count() <= max {
        return name.into();
    }
    let mut cut: String = name.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut.into()
}

/// A plate's layout: its box, the name cut to fit and its font, the mic dot's side and the
/// status message's line, if any.
pub struct Plate {
    pub rect: Rectangle,
    pub name: String,
    pub font: f32,
    /// The name line's width, the mic dot included.
    pub name_w: f32,
    pub dot: f32,
    pub status: Option<String>,
}

/// Lays out a plate as [`faded_name_plate`] draws it. A status message goes on a second line
/// inside the same plate, as the official app writes it, once the avatar is big enough to read
/// it.
pub fn plate_layout(
    name: &str,
    status: &str,
    center: Point,
    d: f32,
    look: &crate::look::Look,
    muted: bool,
) -> Plate {
    let s = d / AVATAR_SIZE;
    // Off, everything shrinks with the avatar; on, far out names keep a size to read.
    let far = look.far_names;
    let (min_w, min_font, min_side) = if far {
        (MIN_PLATE_WIDTH, MIN_PLATE_FONT, 10.0)
    } else {
        (0.0, 1.0, 0.0)
    };
    let max_w = (d * 1.5).max(min_w);
    let dot = if muted { (24.0 * s).max(min_side) } else { 0.0 };
    let side = (24.0 * s).max(min_side);
    let pad = side + dot;
    let chars = name.chars().count().max(1) as f32;
    // Inter averages about 0.56 em per character in names; a long name gets a smaller font
    // rather than spilling out of the plate, and below the smallest font an ellipsis, as the
    // official app cuts it.
    let font = (look.size * s)
        .min((max_w - pad) / (chars * 0.56))
        .max(min_font);
    let name = ellipsize(
        name,
        ((max_w - pad) / (font * 0.56)).floor().max(1.0) as usize,
    )
    .into_owned();
    let chars = name.chars().count().max(1) as f32;
    let h = if far {
        (font * 1.15 + 18.0 * s).max(font + 8.0)
    } else {
        font * 1.15 + 18.0 * s
    };
    let name_w = (chars * font * 0.56 + pad).max(h).min(max_w);
    let fits = ((max_w - side) / (font * 0.56)).floor().max(0.0) as usize;
    // The status goes wherever its name does, in the name's size, so it is seen however far
    // you zoom out (and with names kept readable far out, it stays readable too).
    let status = crate::status_note::short(status, fits);
    let (w, h) = match &status {
        Some(line) => (
            name_w
                .max(line.chars().count() as f32 * font * 0.56 + side)
                .min(max_w),
            h + font * 1.3 - 4.0 * s,
        ),
        None => (name_w, h),
    };
    let top = center.y + d / 2.0 - 6.0 * s;
    Plate {
        rect: Rectangle::new(Point::new(center.x - w / 2.0, top), Size::new(w, h)),
        name,
        font,
        name_w,
        dot,
        status,
    }
}

/// A plate as [`name_plate`] draws it, faded to `alpha`, with `status` on a second line;
/// `muted` adds the web client's red dot with a crossed-out microphone after the name (24 px,
/// 4 px from the name and the edge).
#[allow(clippy::too_many_arguments)]
fn faded_name_plate(
    frame: &mut Frame,
    name: &str,
    status: &str,
    center: Point,
    d: f32,
    look: &crate::look::Look,
    alpha: f32,
    muted: bool,
) -> Rectangle {
    let s = d / AVATAR_SIZE;
    let Plate {
        rect,
        name,
        font,
        name_w,
        dot,
        status,
    } = plate_layout(name, status, center, d, look, muted);
    let line = if look.far_names {
        (font * 1.15 + 18.0 * s).max(font + 8.0)
    } else {
        font * 1.15 + 18.0 * s
    };
    let name_y = if status.is_some() {
        rect.y + line / 2.0 - 2.0 * s
    } else {
        rect.y + line / 2.0
    };
    frame.fill(
        &Path::rounded_rectangle(
            rect.position(),
            rect.size(),
            (look.plate_radius * s).min(line / 2.0).into(),
        ),
        look.plate.scale_alpha(alpha),
    );
    if muted {
        let at = Point::new(center.x + name_w / 2.0 - 4.0 * s - dot / 2.0, name_y);
        mic_off_dot(frame, at, dot, alpha);
    }
    let size = text_size(font);
    let weight = if font < SMALL_PLATE_FONT {
        iced::font::Weight::Medium
    } else {
        look.font.weight
    };
    // Glyphs start on whole pixels (a line centred on `y` usually would not): blurred
    // half-pixel edges are what makes small text look smudged.
    let text = |content: String, y: f32, color: Color| Text {
        content,
        position: Point::new(center.x.round(), (y - size.0 * 0.6).round()),
        color,
        size,
        line_height: iced::widget::text::LineHeight::Relative(1.2),
        font: iced::Font {
            weight,
            ..look.font
        },
        max_width: f32::INFINITY,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Top,
        ..Text::default()
    };
    let mut first = text(name, name_y, look.text.scale_alpha(alpha));
    first.position.x = (first.position.x - dot / 2.0).round();
    frame.fill_text(first);
    if let Some(status) = status {
        let y = rect.y + line - 8.0 * s + font * 0.65;
        frame.fill_text(text(status, y, look.text.scale_alpha(alpha)));
    }
    rect
}

/// A red dot `side` across with a white, filled microphone struck through, in the manner of
/// the web client's `MicOffFilled` (drawn on a 32 grid).
fn mic_off_dot(frame: &mut Frame, at: Point, side: f32, alpha: f32) {
    let u = side / 32.0;
    let p = |x: f32, y: f32| Point::new(at.x + (x - 16.0) * u, at.y + (y - 16.0) * u);
    let red = MUTED.scale_alpha(alpha);
    let white = Color::WHITE.scale_alpha(alpha);
    frame.fill(&Path::circle(at, side / 2.0), red);
    frame.fill(
        &Path::rounded_rectangle(
            p(11.0, 4.0),
            Size::new(10.0 * u, 15.0 * u),
            (5.0 * u).into(),
        ),
        white,
    );
    let line = |w: f32, c: Color| {
        Stroke::default()
            .with_width(w * u)
            .with_color(c)
            .with_line_cap(canvas::LineCap::Round)
    };
    let stand = Path::new(|b| {
        b.move_to(p(8.0, 13.0));
        b.line_to(p(8.0, 15.0));
        b.arc(canvas::path::Arc {
            center: p(16.0, 15.0),
            radius: 8.0 * u,
            start_angle: iced::Radians(std::f32::consts::PI),
            end_angle: iced::Radians(0.0),
        });
        b.line_to(p(24.0, 13.0));
        b.move_to(p(16.0, 23.0));
        b.line_to(p(16.0, 28.0));
    });
    frame.stroke(&stand, line(2.0, white));
    let slash = Path::line(p(5.0, 26.0), p(26.0, 5.0));
    frame.stroke(&slash, line(5.0, red));
    frame.stroke(&slash, line(2.0, white));
}

/// "Slow connection" / "Poor connection" under the name plate (and the status message, from
/// `top`), as the official app writes a weak `networkThreshold` on the plate.
fn network_note(
    frame: &mut Frame,
    words: &str,
    center: Point,
    d: f32,
    top: f32,
    far: bool,
    alpha: f32,
) {
    let s = d / AVATAR_SIZE;
    let (min_font, min_pad_y, min_pad_x) = if far {
        (MIN_PLATE_FONT, 8.0, 16.0)
    } else {
        (1.0, 0.0, 0.0)
    };
    let font = (12.0 * s).max(min_font);
    let h = font + (8.0 * s).max(min_pad_y);
    let w = words.chars().count() as f32 * font * 0.56 + (16.0 * s).max(min_pad_x);
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(center.x - w / 2.0, top),
            Size::new(w, h),
            (h / 2.0).into(),
        ),
        color!(0xb45309).scale_alpha(alpha),
    );
    frame.fill_text(Text {
        content: words.to_string(),
        position: Point::new(center.x, top + h / 2.0),
        color: Color::WHITE.scale_alpha(alpha),
        size: text_size(font),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

/// Shared by drawing and hit-testing; keeps a size to read and click only with "Readable names
/// far out", as the names do.
fn view_button(center: Point, d: f32, viewing: bool, far_names: bool) -> Rectangle {
    let h = 0.34 * d;
    let h = if far_names { h.max(24.0) } else { h };
    let w = h * if viewing { 2.45 } else { 1.75 };
    Rectangle::new(
        Point::new(center.x + 0.08 * d, center.y - 0.5 * d - 0.4 * h),
        Size::new(w, h),
    )
}

fn draw_view_button(frame: &mut Frame, center: Point, d: f32, viewing: bool, far_names: bool) {
    let r = view_button(center, d, viewing, far_names);
    let (fill, outline, ink) = if viewing {
        let accent = theme::t().primary;
        let fill = theme::mix(Color::WHITE, accent, 0.16);
        let ink = readable_on(fill, accent);
        (fill, ink, ink)
    } else {
        (Color::WHITE, color!(0x1f1f1f), color!(0x3f3f3f))
    };
    let pill = Path::rounded_rectangle(r.position(), r.size(), (r.height / 2.0).into());
    frame.fill(&pill, fill);
    frame.stroke(
        &pill,
        Stroke::default()
            .with_width(if r.height >= 24.0 {
                (r.height * 0.04).max(1.0)
            } else {
                r.height / 24.0
            })
            .with_color(outline),
    );
    let icon = r.height * 0.42;
    let pad = r.height * 0.3;
    let glyph = if viewing { Icon::Eye } else { Icon::Airplay };
    frame.draw_svg(
        Rectangle::new(
            Point::new(r.x + pad, r.center_y() - icon / 2.0),
            Size::new(icon, icon),
        ),
        iced::advanced::svg::Svg::new(glyph.handle()).color(ink),
    );
    frame.fill_text(Text {
        content: if viewing { "Viewing" } else { "View" }.into(),
        position: Point::new(r.x + pad + icon + r.height * 0.15, r.center_y()),
        color: ink,
        size: text_size(r.height * 0.32),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Left.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

/// `accent`, darkened until it reads on `fill` (WCAG 4.5:1): a dark theme's accent is a pastel
/// that would fade into the pill's light tint.
fn readable_on(fill: Color, accent: Color) -> Color {
    let contrast = |a: Color| (theme::luminance(fill) + 0.05) / (theme::luminance(a) + 0.05);
    let mut ink = accent;
    for _ in 0..12 {
        if contrast(ink) >= 4.5 {
            break;
        }
        ink = theme::mix(ink, Color::BLACK, 0.2);
    }
    ink
}

/// The red record mark on the avatar's top left, opposite the status badge.
fn recording_mark(frame: &mut Frame, center: Point, d: f32) {
    let s = d / AVATAR_SIZE;
    let at = Point::new(center.x - 72.0 * s, center.y - 72.0 * s);
    let r = 24.0 * s;
    for (grow, a) in [(2.0, 0.08), (1.0, 0.12)] {
        frame.fill(
            &Path::circle(Point::new(at.x, at.y + 2.0 * s), r + grow * s),
            theme::faded(Color::BLACK.scale_alpha(a)),
        );
    }
    frame.fill(&Path::circle(at, r), theme::faded(Color::WHITE));
    frame.fill(&Path::circle(at, r - 2.0 * s), theme::t().destructive);
    frame.fill(&Path::circle(at, r * 0.4), Color::WHITE);
}

/// The official app's status badge: a 56 circle, its outer 2 px a white ring, on the avatar's
/// top right corner (20 outside it), with a 32 px icon and a soft shadow (`0 2px 4px` at 30 %).
pub fn status_badge(frame: &mut Frame, center: Point, d: f32, bg: Color, fg: Color, glyph: Icon) {
    let s = d / AVATAR_SIZE;
    let at = Point::new(center.x + 72.0 * s, center.y - 72.0 * s);
    let r = 28.0 * s;
    for (grow, a) in [(2.0, 0.08), (1.0, 0.12)] {
        frame.fill(
            &Path::circle(Point::new(at.x, at.y + 2.0 * s), r + grow * s),
            theme::faded(Color::BLACK.scale_alpha(a)),
        );
    }
    frame.fill(&Path::circle(at, r), theme::faded(Color::WHITE));
    frame.fill(&Path::circle(at, r - 2.0 * s), bg);
    // Lucide draws within 20 of its 24 grid; this makes it as big as the official 32 px icon.
    let icon = 34.0 * s;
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

/// A rectangle as a closed path, clockwise on screen (y grows downwards).
fn clockwise(p: &mut canvas::path::Builder, r: Rectangle) {
    p.move_to(Point::new(r.x, r.y));
    p.line_to(Point::new(r.x + r.width, r.y));
    p.line_to(Point::new(r.x + r.width, r.y + r.height));
    p.line_to(Point::new(r.x, r.y + r.height));
    p.close();
}

fn counter_clockwise(p: &mut canvas::path::Builder, r: Rectangle) {
    p.move_to(Point::new(r.x, r.y));
    p.line_to(Point::new(r.x, r.y + r.height));
    p.line_to(Point::new(r.x + r.width, r.y + r.height));
    p.line_to(Point::new(r.x + r.width, r.y));
    p.close();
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
        size: text_size(size),
        font: theme::MEDIUM,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

fn reaction(frame: &mut Frame, at: Point, emoji: &str, d: f32) {
    frame.fill_text(Text {
        content: emoji.to_string(),
        position: at,
        size: (d * 0.35).clamp(12.0, 56.0).into(),
        font: theme::EMOJI,
        align_x: alignment::Horizontal::Center.into(),
        align_y: alignment::Vertical::Center,
        ..Text::default()
    });
}

/// A drink or food just taken fades in over this long; the web client shows it at once, and
/// has no animation for a sip or bite either.
pub const DRINK_APPEAR: Duration = Duration::from_millis(180);
/// Below this avatar side the drink is not drawn.
const DRINK_MIN_AVATAR: f32 = 24.0;

/// Whether `now` is a drink or food just taken: none in hand before, or another kind.
pub fn newly_taken(before: Option<&Drink>, now: &Drink) -> bool {
    before.is_none_or(|b| b.kind != now.kind)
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
        if let iced::Event::Window(iced::window::Event::RedrawRequested(now)) = event
            && matches!(self.layer, Layer::Floor | Layer::Overhead)
        {
            return self
                .animate
                .then(|| self.next_gif_change(bounds.size(), *now))
                .flatten()
                .map(Action::request_redraw_at);
        }
        if self.layer != Layer::Labels {
            return None;
        }
        if let iced::Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            return self.transitions(state, *now);
        }
        if let iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(m)) = event {
            state.modifiers = *m;
            return None;
        }
        let iced::Event::Mouse(event) = event else {
            return None;
        };
        let size = bounds.size();
        match event {
            mouse::Event::CursorMoved { .. } => set_pointer(cursor.position_in(bounds), size),
            mouse::Event::CursorLeft => set_pointer(None, size),
            _ => {}
        }
        if let Some(build) = &self.build
            && !matches!(event, mouse::Event::WheelScrolled { .. })
        {
            return self.update_build(build, state, event, bounds, cursor);
        }
        match event {
            mouse::Event::WheelScrolled { delta } => {
                let at = cursor.position_in(bounds)?;
                // The app forgets who was under the pointer; the next move tells it again.
                state.hovered = None;
                let event = match wheel(*delta, state.modifiers) {
                    Wheel::Pan(by) => MapEvent::Pan(by),
                    Wheel::Zoom(factor) => MapEvent::Zoom {
                        factor,
                        anchor: at,
                        size,
                    },
                };
                Some(Action::publish(event).and_capture())
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let at = cursor.position_in(bounds)?;
                state.pressed = Some(at);
                state.dragging = false;
                Some(Action::capture())
            }
            // The web client opens a sound effect's settings on a right-click.
            mouse::Event::ButtonPressed(mouse::Button::Right) => {
                let at = cursor.position_in(bounds)?;
                let f = self
                    .furniture_under(size, at)
                    .filter(|f| f.behavior == "soundEffect")?;
                Some(Action::publish(MapEvent::FurnitureSettings(f.id.clone())).and_capture())
            }
            mouse::Event::CursorLeft if state.hovered.is_some() => {
                state.hovered = None;
                Some(Action::publish(MapEvent::Hover(None)))
            }
            mouse::Event::CursorMoved { .. } => {
                let at = cursor.position_in(bounds);
                if let (Some(from), Some(at)) = (state.pressed, at) {
                    if state.dragging || from.distance(at) > 4.0 {
                        state.dragging = true;
                        state.hovered = None;
                        state.pressed = Some(at);
                        return Some(Action::publish(MapEvent::Pan(at - from)).and_capture());
                    }
                    return None;
                }
                if REHOVER.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    state.hovered = None;
                }
                let hovered = at
                    .and_then(|p| self.avatar_under(size, p))
                    .map(|a| a.id.clone());
                let door = match (&hovered, at) {
                    (None, Some(p)) => self.door_under(size, p),
                    _ => None,
                };
                let furniture = match (&hovered, &door, at) {
                    (None, None, Some(p)) => self.furniture_under(size, p).map(|f| f.id.clone()),
                    _ => None,
                };
                let now = Instant::now();
                if door != state.hovered_door
                    && let Some(d) = &door
                {
                    let flashing = state
                        .flash
                        .as_ref()
                        .is_some_and(|(_, at)| now.saturating_duration_since(*at) < 2 * DOOR_FLASH);
                    if crate::anim::reduced() || !flashing {
                        state.flash = Some((d.clone(), now));
                    }
                }
                if furniture != state.hovered_furniture {
                    relight(&mut state.glows, furniture.as_deref(), now);
                }
                // Your own card does not open by itself; a click still shows it.
                let me = self.map.me().map(|a| a.id.as_str());
                let person = (hovered != state.hovered)
                    .then(|| hovered.clone().filter(|id| Some(id.as_str()) != me));
                if hovered != state.hovered
                    || door != state.hovered_door
                    || furniture != state.hovered_furniture
                {
                    state.hovered = hovered;
                    state.hovered_door = door;
                    state.hovered_furniture = furniture;
                    if let Some(person) = person {
                        let onto_me = me.is_some() && state.hovered.as_deref() == me;
                        return Some(Action::publish(if onto_me {
                            MapEvent::OverMe
                        } else {
                            MapEvent::Hover(person)
                        }));
                    }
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
                if self.my_drink_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Drink).and_capture());
                }
                if let Some(key) = self.view_button_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::ViewScreen(key)).and_capture());
                }
                if let Some(a) = self.avatar_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Person(a.id.clone())).and_capture());
                }
                if let Some((zone, wall)) = self.door_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Door { zone, wall }).and_capture());
                }
                if let Some(f) = self.furniture_under(size, at) {
                    state.last_click = None;
                    return Some(Action::publish(MapEvent::Furniture(f.id.clone())).and_capture());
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
                Some(Action::publish(MapEvent::Blank).and_capture())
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
        use crate::frame_trace::{Span, time};
        let size = bounds.size();
        let span = match self.layer {
            Layer::Floor => Span::Floor,
            Layer::People => Span::People,
            Layer::Overhead => Span::Overhead,
            Layer::Labels => Span::Labels,
        };
        if self.layer == Layer::People {
            crate::frame_trace::drawn();
        }
        time(span, || match self.layer {
            Layer::Floor => {
                let mut layers = vec![self.floor_cache.draw(renderer, size, |frame| {
                    time(Span::FloorCache, || self.draw_floor(frame, size))
                })];
                layers.extend(self.moving_layer(
                    renderer,
                    size,
                    || self.floor_sprites(),
                    |f| f.elevation < OVERHEAD_ELEVATION,
                ));
                layers
            }
            Layer::People => {
                let mut frame = Frame::new(renderer, size);
                self.draw_avatars(&mut frame, size);
                vec![frame.into_geometry()]
            }
            Layer::Overhead => {
                let mut layers = vec![self.overhead_cache.draw(renderer, size, |frame| {
                    time(Span::OverheadCache, || self.draw_overhead(frame, size))
                })];
                layers.extend(self.moving_layer(
                    renderer,
                    size,
                    || self.overhead_sprites(),
                    |f| f.elevation >= OVERHEAD_ELEVATION,
                ));
                layers
            }
            Layer::Labels => {
                let mut frame = Frame::new(renderer, size);
                // Highlights under the fog, as in the official app.
                self.draw_door_flash(&mut frame, size, state);
                self.draw_furniture_marks(&mut frame, size, state);
                if self.build.is_none() {
                    self.draw_fogs(&mut frame, size, state);
                }
                self.draw_room_names(&mut frame, size);
                let mut layers = vec![frame.into_geometry()];
                // A hovered person gets no ring or second name: their plate already shows it.
                layers.extend(self.draw_labels(renderer, size));
                layers
            }
        })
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
        if let Some(build) = &self.build {
            return match cursor.position_in(bounds) {
                // The official app's hand with an item in hand, and its move cursor over
                // furniture.
                Some(_) if build.tool => mouse::Interaction::Pointer,
                Some(p)
                    if build.tab == Tab::Furniture
                        && build
                            .hovered
                            .and_then(|id| self.map.furniture_by_id(id))
                            .and_then(|f| self.item_menu(bounds.size(), f, build).hit(p))
                            .is_some() =>
                {
                    mouse::Interaction::Pointer
                }
                Some(p)
                    if build.tab == Tab::Rooms && self.handle_under(bounds.size(), p).is_some() =>
                {
                    mouse::Interaction::ResizingDiagonallyDown
                }
                Some(_) if state.hovered_furniture.is_some() => mouse::Interaction::Move,
                Some(_) => mouse::Interaction::default(),
                None => mouse::Interaction::default(),
            };
        }
        match cursor.position_in(bounds) {
            Some(p) if self.my_drink_under(bounds.size(), p) => mouse::Interaction::Pointer,
            // In the order a click goes, so the cursor tells what it does.
            Some(p) if let Some(key) = self.view_button_under(bounds.size(), p) => {
                if self.viewing == Some(key.as_str()) {
                    mouse::Interaction::default()
                } else {
                    mouse::Interaction::Pointer
                }
            }
            Some(p) if self.avatar_under(bounds.size(), p).is_some() => mouse::Interaction::Pointer,
            Some(_) if state.hovered_door.is_some() => mouse::Interaction::Pointer,
            Some(_) if state.hovered_furniture.is_some() => mouse::Interaction::Pointer,
            // The official app's arrow over the floor: a hand only over what a click does
            // something to.
            _ => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_item_keeps_its_buttons_while_the_pointer_crosses_what_it_stands_on() {
        let spot = |on_button, on_item, in_area, under_overlaps| MenuSpot {
            on_button,
            on_item,
            in_area,
            under_overlaps,
        };
        // Desk showing, the pointer onto the plant on it: the plant.
        assert_eq!(
            menu_choice(Some(("desk", spot(false, true, true, true))), Some("plant")),
            Some("plant".into())
        );
        // From the plant across the desk it stands on, towards its buttons: still the plant.
        assert_eq!(
            menu_choice(
                Some(("plant", spot(false, false, true, true))),
                Some("desk")
            ),
            Some("plant".into())
        );
        assert_eq!(
            menu_choice(Some(("plant", spot(true, false, true, true))), Some("desk")),
            Some("plant".into()),
            "on its button"
        );
        // Out of the plant's buttons: the desk.
        assert_eq!(
            menu_choice(
                Some(("plant", spot(false, false, false, true))),
                Some("desk")
            ),
            Some("desk".into())
        );
        // From a chair onto the chair next to it, still inside the first one's buttons: the
        // neighbour, which the first chair does not stand on.
        assert_eq!(
            menu_choice(
                Some(("chair", spot(false, false, true, false))),
                Some("chair2")
            ),
            Some("chair2".into())
        );
        // Near but over nothing: kept; far: gone.
        assert_eq!(
            menu_choice(Some(("plant", spot(false, false, true, false))), None),
            Some("plant".into())
        );
        assert_eq!(
            menu_choice(Some(("plant", spot(false, false, false, false))), None),
            None
        );
    }

    #[test]
    fn the_viewing_pill_reads_on_every_accent() {
        for accent in [
            color!(0x346bf1),
            color!(0x7fd18f),
            color!(0x88c0d0),
            color!(0xeb6f92),
            Color::WHITE,
        ] {
            let fill = theme::mix(Color::WHITE, accent, 0.16);
            let ink = readable_on(fill, accent);
            let contrast = (theme::luminance(fill) + 0.05) / (theme::luminance(ink) + 0.05);
            assert!(contrast >= 4.5, "{accent:?}: {contrast}");
        }
    }

    fn item(behavior: &str, url: &str, data: serde_json::Value) -> Furniture {
        Furniture {
            behavior: behavior.into(),
            image_url: url.into(),
            data,
            img_width: 240.0,
            img_height: 180.0,
            ..Furniture::default()
        }
    }

    #[test]
    fn pictures_and_gif_links_may_move_catalogue_furniture_does_not() {
        let none = serde_json::Value::Null;
        let sources = |f: &Furniture| gif_sources(f).map(String::from).collect::<Vec<_>>();
        assert!(sources(&item("none", "https://a/desk/90.png", none.clone())).is_empty());
        assert!(sources(&item("link", "https://a/sign.png", none.clone())).is_empty());
        assert_eq!(
            sources(&item("none", "https://a/Party.GIF?v=2", none.clone())),
            ["https://a/Party.GIF?v=2"],
            "a GIF link, whatever the case and query"
        );
        for kind in PICTURES {
            assert_eq!(
                sources(&item(kind, "https://a/up.png", none.clone())),
                ["https://a/up.png"],
                "{kind}: detected by content, the link need not say GIF"
            );
        }
        let put_up = serde_json::json!({"imageUrl": "https://a/up.gif"});
        assert_eq!(
            sources(&item("customImage", "https://a/still.png", put_up.clone())),
            ["https://a/still.png", "https://a/up.gif"],
            "the sprite first, then the file put up"
        );
        let mut frame = item("pictureFrame", "https://a/frame.png", put_up.clone());
        (frame.width, frame.height) = (200.0, 120.0);
        assert_eq!(
            sources(&frame),
            ["https://a/up.gif"],
            "a frame's sprite is the empty frame: only its picture may move"
        );
        assert_eq!(moving_size(&frame), (200.0, 120.0));
        let gif_frame = item("pictureFrame", "https://a/frame.gif", put_up.clone());
        assert!(
            sources(&gif_frame).is_empty(),
            "no room inside the frame: no picture, and the frame itself never moves"
        );
        frame.data = serde_json::json!({"imageUrl": "https://a/frame.png"});
        assert!(sources(&frame).is_empty(), "an empty frame");
        assert_eq!(
            sources(&item("customImage", "https://a/up.gif", put_up.clone())),
            ["https://a/up.gif"],
            "once when they are the same"
        );
        assert!(
            sources(&item("none", "https://a/desk.png", put_up)).is_empty(),
            "only pictures' data is a picture"
        );
        let local = serde_json::json!({"imageUrl": "file:///etc/passwd"});
        assert_eq!(
            sources(&item("customImage", "https://a/up.png", local)),
            ["https://a/up.png"]
        );
    }

    #[test]
    fn gif_frames_shrink_only_at_each_halving_of_the_zoom() {
        assert_eq!(gif_divisor(MAX_ZOOM), 1);
        assert_eq!(gif_divisor(TEXTURE_SCALE), 1);
        assert_eq!(gif_divisor(0.3), 1, "never smaller than drawn");
        assert_eq!(gif_divisor(0.25), 2);
        assert_eq!(gif_divisor(0.2), 2);
        assert_eq!(gif_divisor(0.12), 4);
        assert_eq!(gif_divisor(MIN_ZOOM), 4);
        assert_eq!(gif_divisor(0.01), GIF_MAX_DIVISOR);
        // Every zoom decodes at least as large as it draws.
        let mut z = MIN_ZOOM;
        while z <= MAX_ZOOM {
            let Shape::Picture { w, .. } = gif_shape(240.0, 180.0, gif_divisor(z)) else {
                unreachable!()
            };
            assert!(w as f32 >= (240.0 * z).min(240.0 * TEXTURE_SCALE), "{z}");
            z *= 1.1;
        }
        let a = item("customImage", "https://a/up.gif", serde_json::Value::Null);
        let map = FloorMap {
            furniture: std::sync::Arc::new(vec![a]),
            ..FloorMap::default()
        };
        assert_eq!(
            wanted_gifs(&map, 0.5)[0].shape,
            Shape::Picture { w: 120, h: 90 }
        );
        assert_eq!(
            wanted_gifs(&map, 0.2)[0].shape,
            Shape::Picture { w: 60, h: 45 }
        );
    }

    #[test]
    fn still_sprites_in_front_of_a_gif_are_drawn_again_over_it() {
        let r = |x: f32| Rectangle::new(Point::new(x, 0.0), Size::new(10.0, 10.0));
        // A wall behind the GIF, the GIF, a lamp in front overlapping it, a desk apart.
        let sprites = [
            (r(0.0), false),
            (r(5.0), true),
            (r(12.0), false),
            (r(40.0), false),
        ];
        assert_eq!(over_moving(&sprites), [1, 2]);
        assert!(over_moving(&[(r(0.0), false), (r(5.0), false)]).is_empty());
        // Two GIFs: each drawn in its place among the others.
        let two = [(r(0.0), true), (r(5.0), false), (r(8.0), true)];
        assert_eq!(over_moving(&two), [0, 1, 2]);
    }

    #[test]
    fn the_status_message_is_a_second_line_of_the_name_plate() {
        let d = AVATAR_SIZE;
        let look = crate::look::AvatarLook::official().resolve();
        let at = Point::ORIGIN;
        let bare = plate_layout("Ann", "", at, d, &look, false);
        let with = plate_layout("Ann", "lunch", at, d, &look, false);
        assert_eq!(with.status.as_deref(), Some("lunch"));
        assert_eq!(with.rect.y, bare.rect.y, "the same plate, grown downwards");
        assert!(with.rect.height > bare.rect.height);
        assert!(
            (with.rect.x + with.rect.width / 2.0).abs() < 1e-3,
            "centred under the avatar"
        );
        let long = "a very long status message that would run far past the avatar's sides";
        let wide = plate_layout("Ann", long, at, d, &look, true);
        assert!(wide.status.unwrap().ends_with('…'));
        assert!(
            wide.rect.width <= d * 1.5 + 0.5,
            "never wider than the name plate may be"
        );
        assert!(
            plate_layout("Ann", "   ", at, d, &look, false)
                .status
                .is_none()
        );
        assert_eq!(
            plate_layout("Ann", "lunch", at, d * 0.3, &look, false)
                .status
                .as_deref(),
            Some("lunch"),
            "still there when zoomed far out"
        );
    }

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
    fn scrolling_pans_and_ctrl_or_cmd_zooms() {
        use iced::keyboard::Modifiers;
        use mouse::ScrollDelta::{Lines, Pixels};
        // Two fingers on a trackpad: pixels, both ways.
        assert_eq!(
            wheel(Pixels { x: -3.0, y: 12.0 }, Modifiers::empty()),
            Wheel::Pan(Vector::new(-3.0, 12.0))
        );
        // A mouse wheel notch pans vertically; with Shift sideways.
        assert_eq!(
            wheel(Lines { x: 0.0, y: -1.0 }, Modifiers::empty()),
            Wheel::Pan(Vector::new(0.0, -WHEEL_LINE))
        );
        assert_eq!(
            wheel(Lines { x: 0.0, y: 1.0 }, Modifiers::SHIFT),
            Wheel::Pan(Vector::new(WHEEL_LINE, 0.0))
        );
        // Ctrl (a browser's pinch) or Cmd zooms: up in, down out.
        let Wheel::Zoom(f) = wheel(Lines { x: 0.0, y: 1.0 }, Modifiers::CTRL) else {
            panic!("ctrl + wheel zooms");
        };
        assert!((f - 1.15).abs() < 1e-6);
        let Wheel::Zoom(f) = wheel(Pixels { x: 0.0, y: -60.0 }, Modifiers::LOGO) else {
            panic!("cmd + wheel zooms");
        };
        assert!(f < 1.0);
    }

    #[test]
    fn hover_highlights_fade_in_and_out_from_where_they_are() {
        if crate::anim::reduced() {
            return;
        }
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut glows = Vec::new();
        relight(&mut glows, Some("cat"), t0);
        assert_eq!(glows[0].level(t0), 0.0);
        assert!((glows[0].level(at(50)) - 0.5).abs() < 0.01, "half way");
        assert_eq!(glows[0].level(at(100)), 1.0);
        // Off half way in: it fades out from one half.
        let mut glows = Vec::new();
        relight(&mut glows, Some("cat"), t0);
        relight(&mut glows, Some("dog"), at(50));
        assert_eq!(glows.len(), 2);
        assert!((glows[0].level(at(50)) - 0.5).abs() < 0.01);
        assert!(glows[0].level(at(75)) < 0.5 && glows[0].level(at(150)) == 0.0);
        relight(&mut glows, None, at(200));
        assert_eq!(glows.len(), 1, "the faded-out cat goes, the dog fades out");
        assert!(!glows[0].on);
    }

    #[test]
    fn a_door_flashes_up_and_back_down() {
        assert_eq!(door_flash(Duration::ZERO), 0.0);
        assert!((door_flash(DOOR_FLASH) - DOOR_FLASH_ALPHA).abs() < 1e-4);
        assert!(
            door_flash(DOOR_FLASH / 2) > DOOR_FLASH_ALPHA / 2.0,
            "sine out: quick up"
        );
        assert!((door_flash(DOOR_FLASH * 3 / 2) - door_flash(DOOR_FLASH / 2)).abs() < 1e-3);
        assert_eq!(door_flash(DOOR_FLASH * 2), 0.0);
        assert_eq!(door_flash(DOOR_FLASH * 3), 0.0);
    }

    #[test]
    fn the_fog_crossfades_only_when_the_area_changes() {
        let earshot = |x| Fog::Earshot {
            x,
            y: 0.0,
            r: 400.0,
        };
        let room = |x| Fog::OutsideRoom {
            x,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(
            same_area(&earshot(1.0), &earshot(50.0)),
            "the circle follows you"
        );
        assert!(same_area(&room(1.0), &room(1.0)));
        assert!(!same_area(&room(1.0), &room(2.0)), "another room");
        assert!(!same_area(&earshot(1.0), &room(1.0)));
        assert!(!same_area(&Fog::Rooms, &Fog::Clear));
        assert!(sine_in_out(0.5) - 0.5 < 1e-6 && sine_in_out(1.0) == 1.0);
    }

    #[test]
    fn labels_fade_late_instead_of_popping() {
        // Solid at the zooms that used to hide them (names 0.15, rooms 0.12).
        assert_eq!(fade(0.15, NAMES_FULL, NAMES_GONE), 1.0);
        assert_eq!(fade(0.12, NAMES_FULL, NAMES_GONE), 1.0);
        assert_eq!(fade(0.12, ROOMS_FULL, ROOMS_GONE), 1.0);
        // Still there, fainter, at the farthest zoom.
        let far = fade(MIN_ZOOM, NAMES_FULL, NAMES_GONE);
        assert!(far > 0.4 && far < 1.0, "{far}");
        assert!(fade(MIN_ZOOM, ROOMS_FULL, ROOMS_GONE) > 0.5);
        assert_eq!(fade(0.01, NAMES_FULL, NAMES_GONE), 0.0);
        // Furniture text at 5 px (hidden before, under 7) shows.
        assert!(fade(5.0, FURNITURE_TEXT_FULL, FURNITURE_TEXT_GONE) > 0.5);
    }

    #[test]
    fn small_floor_text_goes_in_whole_pixels_and_larger_in_half_pixels() {
        assert_eq!(text_size(11.0), iced::Pixels(11.0));
        assert_eq!(text_size(11.3), iced::Pixels(11.0));
        assert_eq!(text_size(11.6), iced::Pixels(12.0));
        assert_eq!(text_size(16.2), iced::Pixels(16.0));
        assert_eq!(text_size(16.3), iced::Pixels(16.5));
    }

    #[test]
    fn long_names_get_an_ellipsis() {
        assert_eq!(ellipsize("Amy", 5), "Amy");
        assert_eq!(ellipsize("Amy Pond Smith", 9), "Amy Pond…");
        assert_eq!(ellipsize("Amy Pond", 5), "Amy…");
        assert_eq!(ellipsize("Ігор Кравцов", 6), "Ігор…");
    }

    #[test]
    fn badges_take_turns_by_priority() {
        let mut a = Avatar {
            hand_raised: true,
            ..Avatar::default()
        };
        assert_eq!(badge_for(&a), Some(Badge::Hand));
        a.availability = "away".into();
        assert_eq!(
            badge_for(&a),
            Some(Badge::Away),
            "away before a raised hand"
        );
        a.deafened = true;
        assert_eq!(badge_for(&a), Some(Badge::SoundOff));
        let focusing = Avatar {
            availability: "focusing".into(),
            deafened: true,
            ..Avatar::default()
        };
        assert_eq!(badge_for(&focusing), Some(Badge::SoundOff));
        assert_eq!(badge_for(&Avatar::default()), None);
    }

    #[test]
    fn initials_of_names() {
        assert_eq!(initials("amy pond"), "AP");
        assert_eq!(initials("Ігор Кравцов"), "ІК");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn only_a_new_drink_appears_a_sip_does_not() {
        let drink = |kind: &str, remaining: f32| Drink {
            kind: kind.into(),
            remaining,
        };
        assert!(newly_taken(None, &drink("coffee", 1.0)));
        assert!(newly_taken(
            Some(&drink("coffee", 0.4)),
            &drink("beer", 1.0)
        ));
        assert!(!newly_taken(
            Some(&drink("coffee", 1.0)),
            &drink("coffee", 0.8)
        ));
    }

    #[test]
    fn people_on_one_spot_are_drawn_in_turn() {
        let at = |x: f32, y: f32| marks_box(Point::new(x, y), AVATAR_SIZE);
        // Two on one spot, one far away, then one beside the first two.
        let boxes = [at(0.0, 0.0), at(0.0, 0.0), at(2000.0, 0.0), at(40.0, 10.0)];
        assert_eq!(depth_groups(&boxes), vec![0, 1, 1, 2]);
        let apart = [at(0.0, 0.0), at(1000.0, 0.0), at(0.0, 1000.0)];
        assert_eq!(
            depth_groups(&apart),
            vec![0, 0, 0],
            "one layer when nobody overlaps"
        );
    }
}
