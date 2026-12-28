//! Build mode: editing a Floor's furniture and rooms as the official web client does it
//! (`SpacePage`, `WebSocketProvider` bundles, read 2026-12-01; see `docs/kumospace-api.md`
//! "Build mode"). Edits are REST calls; the server then sends everyone on the Floor fresh
//! `furniture` / `zones` frames, so nothing here changes the map by itself (except
//! [`apply_local`], which plays the server for the offline demo).
//!
//! - Furniture: `POST /v1/spaces/{space}/rooms/{floor}/furniture/ {x, y, stockFurnitureId,
//!   rotation}` answers the new item (`{id, …}`); `PUT …/furniture/{id}` with the changed
//!   fields (`{x, y}`, `{rotation}`, `{behavior}`); `DELETE …/furniture/{id}`.
//! - Rooms: `POST …/zones {x, y, stockZoneId, orientation}` from a room template;
//!   `PUT …/zones/{id}` with `{x, y, moveFurnitureWithZone}` (move), `{x, y, width,
//!   height}` (resize) or `{displayName, type, muteOnEnter, editorIds}` (settings);
//!   `DELETE …/zones/{id}[?deleteFurniture=true]`; `PUT …/zones/{id}/walls/{segment}
//!   {stockWallId}` puts a catalog wall or Door on a wall segment.
//! - Catalogs: `GET /v1/stockFurniture`, `/v1/stockFurnitureVariantGroups` (both with
//!   `limit=200`), `/v1/zoneTemplates`, `/v1/stockWalls`, `/v1/stockBackgrounds` (no
//!   parameters, 30 a page), paged with `next` (the previous page's `metadata.next`).
//! - A colour or other variant of placed furniture: `PUT …/furniture/{id} {stockFurnitureId}`;
//!   its layer: `{elevation}` (0 to 10). Flooring: `PUT …/zones/{id} {stockBackgroundId}` for a
//!   room, `PUT /v1/spaces/{space}/rooms/{floor} {stockBackgroundId}` for the Floor.
//! - Undo and redo cover furniture only (`editHistory` in the web client): each placement,
//!   move, rotation and deletion is kept with what undoes and redoes it.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::floor::{FloorMap, Furniture, ZoneShape};

/// Rooms move on this grid (the web client's `dragGrid`).
pub const GRID: f64 = 20.0;
/// Rooms are resized in steps of this, and never smaller.
pub const ROOM_STEP: f64 = 200.0;
/// "Duplicate" puts the copy this far right and down.
pub const CLONE_OFFSET: f64 = 100.0;
/// Furniture layers ("Raise / Lower elevation") go from 0 to this.
pub const MAX_ELEVATION: f64 = 10.0;
/// "Latest Arrivals": catalog items released this recently (seconds).
pub const NEW_FOR: i64 = 30 * 24 * 3600;
/// The Floor's flooring that means "none" (the web client's `xf`): it never previews over the Floor.
pub const NO_FLOORING: &str = "zfspl96mg7EZlq3fzCxK";

/// Space roles from least to most (the web client's `Ae`; a Floor's own `floorManager` counts
/// as the space role of that name).
const ROLES: [&str; 7] = [
    "banned",
    "guest",
    "member",
    "floorManager",
    "cohost",
    "admin",
    "owner",
];

fn rank(role: Option<&str>) -> usize {
    // No role, or one Kumo does not know: a guest, as in the web client.
    role.and_then(|r| ROLES.iter().position(|x| *x == r))
        .unwrap_or(1)
}

/// "Customize Floor layout": any member of the space opens build mode (guests see it
/// disabled); what they may change there is [`Editing`]'s.
pub fn can_customize(role: Option<&str>) -> bool {
    rank(role) >= rank(Some("member"))
}

/// Floor managers and above edit the whole Floor: rooms, walls, sound settings, any furniture.
pub fn can_build(role: Option<&str>) -> bool {
    rank(role) >= rank(Some("floorManager"))
}

/// Who may change what in build mode, as the web client decides it (`hooks` bundle, read
/// 2026-12-05: `Lr` for one area, `Rr`/`zr` for a piece of furniture's footprint).
pub struct Editing<'a> {
    pub role: Option<&'a str>,
    pub uid: Option<&'a str>,
    /// Space roles by uid: a room's editors count only while they are members (not banned).
    pub roles: &'a std::collections::HashMap<String, String>,
    /// The Floor's "Restrict Floor editing" (`disableMemberEditing`).
    pub restricted: bool,
}

impl Editing<'_> {
    /// One area: a room, or the common area (`None`). A room with editors is theirs; one
    /// without, like the common area, is every member's unless the Floor is restricted.
    pub fn area(&self, zone: Option<&ZoneShape>) -> bool {
        if !can_customize(self.role) {
            return false;
        }
        if can_build(self.role) {
            return true;
        }
        let editors: Vec<&String> = zone
            .map(|z| {
                z.editor_ids
                    .iter()
                    .filter(|id| self.roles.get(*id).is_some_and(|r| r != "banned"))
                    .collect()
            })
            .unwrap_or_default();
        if editors.is_empty() {
            !self.restricted
        } else {
            self.uid.is_some_and(|me| editors.iter().any(|e| *e == me))
        }
    }

    /// A footprint `width × height` around `(x, y)`: allowed when it is in the common area
    /// (in part) and that is editable, or in a room it lies in (`zr`: nearly its full width
    /// inside, its top in the room and its bottom at most 240 below it) that is editable.
    pub fn footprint(&self, map: &FloorMap, x: f64, y: f64, width: f64, height: f64) -> bool {
        if can_build(self.role) {
            return true;
        }
        if !can_customize(self.role) {
            return false;
        }
        let (left, top) = (x - width / 2.0, y - height / 2.0);
        let mut covered = 0.0;
        let mut rooms = Vec::new();
        for z in map.zones.values() {
            let w = (z.x + z.width).min(left + width) - z.x.max(left);
            let h = (z.y + z.height).min(top + height) - z.y.max(top);
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            if w > width - 100.0 && top >= z.y && top + height < z.y + z.height + 240.0 {
                rooms.push(z);
            }
            covered += w * h;
        }
        let common = covered < width * height;
        (common && self.area(None)) || rooms.into_iter().any(|z| self.area(Some(z)))
    }

    /// A piece of furniture where it stands (or would stand at `at`).
    pub fn furniture(&self, map: &FloorMap, f: &Furniture, at: Option<(f64, f64)>) -> bool {
        let (x, y) = at.unwrap_or((f.x, f.y));
        let (w, h) = if f.width > 0.0 && f.height > 0.0 {
            (f.width, f.height)
        } else {
            (f.img_width, f.img_height)
        };
        self.footprint(map, x, y, w, h)
    }
}

pub fn snap(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

/// The catalog's categories, in the web client's order (`stockFurniture` `category`).
pub const CATEGORIES: [(&str, &str); 9] = [
    ("seating", "Seating"),
    ("tables", "Tables"),
    ("decor", "Decor"),
    ("plants", "Plants"),
    ("ground", "Ground"),
    ("rugs", "Rugs"),
    ("activities", "Activities"),
    ("seasonal", "Seasonal"),
    ("custom", "Custom"),
];

/// One rotation's sprite (`imgWidth × imgHeight`) and footprint (`width × height`, what
/// blocks and what a click hits).
#[derive(Debug, Clone, PartialEq)]
pub struct StockImage {
    pub url: String,
    pub width: f64,
    pub height: f64,
    pub foot_width: f64,
    pub foot_height: f64,
}

/// A catalog item (`GET /v1/stockFurniture`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StockFurniture {
    pub id: String,
    pub title: String,
    pub category: String,
    pub thumbnail_url: String,
    /// The sprite at each rotation (`imageUrls[rotation]`).
    pub images: BTreeMap<i64, StockImage>,
    /// The catalog sends no `allowedRotations`: the rotations are `imageUrls`' keys (the web
    /// client's `getNextRotation`).
    pub allowed_rotations: Vec<i64>,
    pub behavior: String,
    pub tags: Vec<String>,
    pub elevation: f64,
    /// Its colours and other variants (`GET /v1/stockFurnitureVariantGroups`).
    pub variant_group: Option<String>,
    /// Unix seconds; "Latest Arrivals" shows the last 30 days.
    pub released_at: Option<i64>,
}

impl StockFurniture {
    pub fn parse(v: &Value) -> Option<Self> {
        let mut images = BTreeMap::new();
        let image = |i: &Value| {
            let width = i["imgWidth"].as_f64().or(i["width"].as_f64())?;
            let height = i["imgHeight"].as_f64().or(i["height"].as_f64())?;
            Some(StockImage {
                url: i["url"].as_str().or(i["imageUrl"].as_str())?.to_string(),
                width,
                height,
                foot_width: i["width"].as_f64().or(v["width"].as_f64()).unwrap_or(width),
                foot_height: i["height"]
                    .as_f64()
                    .or(v["height"].as_f64())
                    .unwrap_or(height / 2.0),
            })
        };
        match &v["imageUrls"] {
            Value::Object(m) => {
                for (k, i) in m {
                    if let (Ok(r), Some(img)) = (k.parse::<i64>(), image(i)) {
                        images.insert(r, img);
                    }
                }
            }
            Value::Array(list) => {
                for (n, i) in list.iter().enumerate() {
                    if let Some(img) = image(i) {
                        let r = i["rotation"].as_i64().unwrap_or(n as i64 * 90);
                        images.insert(r, img);
                    }
                }
            }
            _ => {}
        }
        let mut allowed: Vec<i64> = v["allowedRotations"]
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        if allowed.is_empty() {
            allowed = images.keys().copied().collect();
        }
        if allowed.is_empty() {
            allowed.push(0);
        }
        let thumbnail = v["thumbnailUrl"]
            .as_str()
            .map(String::from)
            .or_else(|| images.values().next().map(|i| i.url.clone()))
            .unwrap_or_default();
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            category: v["category"].as_str().unwrap_or_default().to_string(),
            thumbnail_url: thumbnail,
            images,
            allowed_rotations: allowed,
            behavior: v["behavior"]["type"].as_str().unwrap_or("none").to_string(),
            tags: v["tags"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
            elevation: v["elevation"].as_f64().unwrap_or(1.0),
            variant_group: v["variantGroupId"].as_str().map(String::from),
            released_at: v["releasedAt"].as_i64(),
        })
    }

    /// Where it blocks at `rotation`: its footprint, as the web client checks a placement.
    pub fn footprint(&self, rotation: i64) -> (f64, f64) {
        self.image(rotation)
            .map_or((0.0, 0.0), |i| (i.foot_width, i.foot_height))
    }

    /// The words the catalog search matches: its tags as titles ("Halloween"), "Interactive"
    /// for furniture that does something, and its own title (the web client's `Oq`).
    pub fn terms(&self) -> Vec<String> {
        let mut out: Vec<String> = self.tags.iter().map(|t| start_case(t)).collect();
        if interactive(&self.behavior) {
            out.push("Interactive".into());
        }
        out.push(self.title.clone());
        out.sort();
        out.dedup();
        out
    }

    /// A search: every chip is in its title or is one of its terms (any case).
    pub fn matches(&self, chips: &[String]) -> bool {
        let title = self.title.to_lowercase();
        let terms: Vec<String> = self.terms().iter().map(|t| t.to_lowercase()).collect();
        chips.iter().all(|c| {
            let c = c.trim().to_lowercase();
            title.contains(&c) || terms.contains(&c)
        })
    }

    /// The sprite at `rotation`, else the first one (as the web client falls back to
    /// `imageUrls[0]`).
    pub fn image(&self, rotation: i64) -> Option<&StockImage> {
        self.images
            .get(&rotation)
            .or_else(|| self.images.values().next())
    }

    /// The catalog item behind furniture already on a Floor, for the offline demo.
    pub fn of_placed(f: &Furniture) -> Self {
        let mut images = BTreeMap::new();
        images.insert(
            f.rotation,
            StockImage {
                url: f.image_url.clone(),
                width: f.img_width,
                height: f.img_height,
                foot_width: f.width,
                foot_height: f.height,
            },
        );
        Self {
            id: f.stock_furniture_id.clone(),
            title: f.title.clone(),
            thumbnail_url: f.image_url.clone(),
            images,
            allowed_rotations: vec![f.rotation],
            behavior: f.behavior.clone(),
            elevation: f.elevation,
            ..Self::default()
        }
    }
}

/// lodash's `startCase`, as the web client shows tags: words split at spaces, dashes,
/// underscores and lower-to-upper changes, each capitalised.
pub fn start_case(s: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if !c.is_alphanumeric() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        word.push(c);
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
        .iter()
        .map(|w| {
            let mut cs = w.chars();
            cs.next()
                .map(|f| f.to_uppercase().chain(cs).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Furniture that does something when clicked (the web client's `Ym`): the catalog marks it
/// and the search knows it as "Interactive".
pub fn interactive(behavior: &str) -> bool {
    !matches!(behavior, "" | "none" | "customImage" | "pictureFrame")
}

/// The badge on a catalog tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    Drink,
    Music,
    Action,
}

pub fn badge(behavior: &str) -> Option<Badge> {
    match behavior {
        "drink" => Some(Badge::Drink),
        "staticMusic" => Some(Badge::Music),
        b if interactive(b) => Some(Badge::Action),
        _ => None,
    }
}

/// Pictures and GIFs you size yourself (the web client's `ih`): they have no layer buttons.
pub fn resizable(f: &Furniture) -> bool {
    match f.behavior.as_str() {
        "giphy" => true,
        "customImage" => {
            let url = f.data["imageUrl"].as_str().unwrap_or_default();
            if !url.starts_with("https://assets.kumospace.com") {
                return true;
            }
            let ext = url.rsplit('.').next().unwrap_or_default();
            !matches!(ext, "jpg" | "jpeg" | "png")
        }
        _ => false,
    }
}

/// How a variant group shows its choices: colour dots, or plain ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariantKind {
    Color,
    Generic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub stock_id: String,
    pub name: String,
    /// `#RRGGBB`; two make a split dot.
    pub colors: Vec<String>,
}

/// The colours (or other variants) of one item: each is its own catalog item
/// (`GET /v1/stockFurnitureVariantGroups`).
#[derive(Debug, Clone, PartialEq)]
pub struct VariantGroup {
    pub id: String,
    pub title: String,
    pub category: String,
    pub kind: VariantKind,
    pub variants: Vec<Variant>,
}

impl VariantGroup {
    pub fn parse(v: &Value) -> Option<Self> {
        if v["isDeleted"].as_bool() == Some(true) {
            return None;
        }
        let variants: Vec<Variant> = v["variants"]
            .as_array()?
            .iter()
            .filter_map(|x| {
                Some(Variant {
                    stock_id: x["stockFurnitureId"].as_str()?.to_string(),
                    name: x["name"].as_str().unwrap_or_default().to_string(),
                    colors: x["colors"]
                        .as_array()
                        .map(|l| {
                            l.iter()
                                .filter_map(Value::as_str)
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
            .collect();
        if variants.is_empty() {
            return None;
        }
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            category: v["category"].as_str().unwrap_or_default().to_string(),
            kind: if v["type"].as_str() == Some("color") {
                VariantKind::Color
            } else {
                VariantKind::Generic
            },
            variants,
        })
    }

    pub fn has(&self, stock_id: &str) -> bool {
        self.variants.iter().any(|v| v.stock_id == stock_id)
    }
}

/// `#RRGGBB` (or `#RGB`) as bytes.
pub fn hex_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().strip_prefix('#')?;
    let byte = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
    match h.len() {
        6 => Some([byte(0, 2)?, byte(2, 2)?, byte(4, 2)?]),
        3 => Some([byte(0, 1)? * 17, byte(1, 1)? * 17, byte(2, 1)? * 17]),
        _ => None,
    }
}

/// A flooring (`GET /v1/stockBackgrounds`): a tile repeated over a room or the Floor.
#[derive(Debug, Clone, PartialEq)]
pub struct StockBackground {
    pub id: String,
    pub title: String,
    pub thumbnail_url: String,
    pub tile_url: String,
    /// The tile's size in world pixels.
    pub tile_width: f64,
    pub tile_height: f64,
}

impl StockBackground {
    pub fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            thumbnail_url: v["thumbnailUrl"].as_str().unwrap_or_default().to_string(),
            tile_url: v["data"]["tileUrl"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            tile_width: v["data"]["width"].as_f64().unwrap_or(800.0),
            tile_height: v["data"]["height"].as_f64().unwrap_or(800.0),
        })
    }
}

/// The web client's flooring order: "none" first, then by title.
pub fn sort_floorings(list: &mut [StockBackground]) {
    list.sort_by(|a, b| {
        (a.id != NO_FLOORING)
            .cmp(&(b.id != NO_FLOORING))
            .then_with(|| a.title.cmp(&b.title))
    });
}

/// A tile in the catalog: one item, or a group of variants shown as its first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// An index in the furniture list.
    Item(usize),
    /// An index in the variant groups.
    Group(usize),
}

/// One category's tiles, by title (the web client's `Iq`): its variant groups, and its items
/// that belong to none. An item whose group is unknown is shown on its own.
pub fn section(
    furniture: &[StockFurniture],
    groups: &[VariantGroup],
    category: &str,
) -> Vec<Entry> {
    // Shown in its group's tile only if the group lists it.
    let grouped = |s: &StockFurniture| {
        s.variant_group
            .as_deref()
            .is_some_and(|g| groups.iter().any(|x| x.id == g && x.has(&s.id)))
    };
    let mut out: Vec<(String, Entry)> = groups
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            let first = first_variant(furniture, g)?;
            let c = if g.category.is_empty() {
                &first.category
            } else {
                &g.category
            };
            (c == category).then(|| (g.title.clone(), Entry::Group(i)))
        })
        .collect();
    out.extend(
        furniture
            .iter()
            .enumerate()
            .filter(|(_, s)| s.category == category)
            .filter(|(_, s)| !grouped(s))
            .map(|(i, s)| (s.title.clone(), Entry::Item(i))),
    );
    out.sort_by_key(|a| a.0.to_lowercase());
    out.into_iter().map(|(_, e)| e).collect()
}

/// The first variant of a group that is in the catalog (drafts are not), shown on its tile.
pub fn first_variant<'a>(
    furniture: &'a [StockFurniture],
    group: &VariantGroup,
) -> Option<&'a StockFurniture> {
    group
        .variants
        .iter()
        .find_map(|v| furniture.iter().find(|s| s.id == v.stock_id))
}

/// "Latest Arrivals": items released in the last [`NEW_FOR`] before `now`, newest first.
pub fn latest(furniture: &[StockFurniture], now: i64) -> Vec<usize> {
    let mut out: Vec<usize> = (0..furniture.len())
        .filter(|i| furniture[*i].released_at.unwrap_or(0) > now - NEW_FOR)
        .collect();
    out.sort_by_key(|i| std::cmp::Reverse(furniture[*i].released_at.unwrap_or(0)));
    out
}

/// What the search field offers while you type: the terms of the items the chips already
/// match that contain `typed`, A to Z.
pub fn suggestions(
    furniture: &[StockFurniture],
    chips: &[String],
    typed: &str,
    limit: usize,
) -> Vec<String> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = furniture
        .iter()
        .filter(|s| s.matches(chips))
        .flat_map(StockFurniture::terms)
        .filter(|t| t.to_lowercase().contains(&typed))
        .filter(|t| !chips.iter().any(|c| c.eq_ignore_ascii_case(t)))
        .collect();
    out.sort_by_key(|t| (!t.to_lowercase().starts_with(&typed), t.to_lowercase()));
    out.dedup_by_key(|t| t.to_lowercase());
    out.truncate(limit);
    out
}

/// A room template (`GET /v1/zoneTemplates`): a room with its walls and Door.
#[derive(Debug, Clone, PartialEq)]
pub struct StockZone {
    pub id: String,
    pub title: String,
    pub thumbnail_url: String,
    /// Size at each orientation (`orientations[0|90|180|270]`).
    pub sizes: BTreeMap<i64, (f64, f64)>,
    /// Its picture at each orientation, for the preview under the cursor.
    pub images: BTreeMap<i64, String>,
}

impl StockZone {
    pub fn parse(v: &Value) -> Option<Self> {
        let mut sizes = BTreeMap::new();
        let mut images = BTreeMap::new();
        let mut thumbnail = v["thumbnailUrl"].as_str().map(String::from);
        if let Some(m) = v["orientations"].as_object() {
            for (k, o) in m {
                if let (Ok(r), Some(w), Some(h)) =
                    (k.parse::<i64>(), o["width"].as_f64(), o["height"].as_f64())
                {
                    sizes.insert(r, (w, h));
                    if let Some(url) = o["imageUrl"].as_str() {
                        images.insert(r, url.to_string());
                    }
                }
                if k == "0" && thumbnail.is_none() {
                    thumbnail = o["imageUrl"].as_str().map(String::from);
                }
            }
        }
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            thumbnail_url: thumbnail.unwrap_or_default(),
            sizes,
            images,
        })
    }

    /// The orientations it comes in (`orientations`' keys), for `R`.
    pub fn orientations(&self) -> Vec<i64> {
        let list: Vec<i64> = self.sizes.keys().copied().collect();
        if list.is_empty() { vec![0] } else { list }
    }

    pub fn size(&self, orientation: i64) -> (f64, f64) {
        self.sizes
            .get(&orientation)
            .or_else(|| self.sizes.values().next())
            .copied()
            .unwrap_or((800.0, 600.0))
    }
}

/// A wall or Door from the catalog (`GET /v1/stockWalls`).
#[derive(Debug, Clone, PartialEq)]
pub struct StockWall {
    pub id: String,
    pub title: String,
    pub thumbnail_url: String,
    pub door: bool,
}

impl StockWall {
    pub fn parse(v: &Value) -> Option<Self> {
        let title = v["title"].as_str().unwrap_or_default().to_string();
        Some(Self {
            id: v["id"].as_str()?.to_string(),
            door: v["behavior"]["type"].as_str() == Some("door")
                || title.to_lowercase().contains("door"),
            thumbnail_url: v["thumbnailUrl"]
                .as_str()
                .or(v["textureUrl"].as_str())
                .unwrap_or_default()
                .to_string(),
            title,
        })
    }
}

/// Where a new room would go (the web client's `getOverlapType`): `Overlap` when it leaves the
/// Floor or covers another room, `Adjacent` when it only touches one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    None,
    Adjacent,
    Overlap,
}

pub fn room_overlap(
    map: &FloorMap,
    floor: (f64, f64),
    left: f64,
    top: f64,
    w: f64,
    h: f64,
) -> Overlap {
    let (right, bottom) = (left + w, top + h);
    if left < 0.0 || top < 0.0 || right > floor.0 || bottom > floor.1 {
        return Overlap::Overlap;
    }
    let mut touches = false;
    for z in map.zones.values() {
        let (zr, zb) = (z.x + z.width, z.y + z.height);
        let apart = left > zr || right < z.x || top > zb || bottom < z.y;
        if apart {
            continue;
        }
        if left == zr || right == z.x || top == zb || bottom == z.y {
            touches = true;
        } else {
            return Overlap::Overlap;
        }
    }
    if touches {
        Overlap::Adjacent
    } else {
        Overlap::None
    }
}

/// The next allowed rotation after `current`, `step` places on (−1 turns left).
pub fn next_rotation(allowed: &[i64], current: i64, step: i32) -> i64 {
    if allowed.is_empty() {
        return current;
    }
    let n = allowed.len() as i64;
    // An unknown rotation counts as index −1, like the web client's `indexOf`.
    let i = allowed
        .iter()
        .position(|r| *r == current)
        .map_or(-1, |i| i as i64);
    allowed[(i + i64::from(step)).rem_euclid(n) as usize]
}

pub fn place_body(stock_id: &str, x: f64, y: f64, rotation: i64) -> Value {
    json!({"x": x.round(), "y": y.round(), "stockFurnitureId": stock_id, "rotation": rotation})
}

/// What "Duplicate" creates.
pub fn clone_body(f: &Furniture) -> Value {
    place_body(
        &f.stock_furniture_id,
        f.x + CLONE_OFFSET,
        f.y + CLONE_OFFSET,
        f.rotation,
    )
}

/// What recreates a deleted item (its undo).
fn recreate_body(f: &Furniture) -> Value {
    json!({"stockFurnitureId": f.stock_furniture_id, "x": f.x, "y": f.y,
           "rotation": f.rotation, "elevation": f.elevation})
}

/// A REST call on furniture.
#[derive(Debug, Clone, PartialEq)]
pub enum FurnitureRequest {
    Create(Value),
    Update { id: String, body: Value },
    Delete { id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAction {
    Create,
    Update,
    Delete,
}

/// One furniture change, with what undoes and redoes it (the web client's `editHistory`
/// entries `{action, furnitureId, undo, redo}`).
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub action: EditAction,
    pub furniture_id: String,
    pub undo: Value,
    pub redo: Value,
}

impl Edit {
    /// The request that makes this change, and the edit to keep once it succeeds (a
    /// creation learns its id from the answer).
    pub fn placed(id: &str, body: Value) -> Self {
        Self {
            action: EditAction::Create,
            furniture_id: id.to_string(),
            undo: Value::Null,
            redo: body,
        }
    }

    pub fn moved(f: &Furniture, x: f64, y: f64) -> Self {
        Self {
            action: EditAction::Update,
            furniture_id: f.id.clone(),
            undo: json!({"x": f.x, "y": f.y}),
            redo: json!({"x": x.round(), "y": y.round()}),
        }
    }

    /// Another colour (or variant) of the same item.
    pub fn variant(f: &Furniture, stock_id: &str) -> Self {
        Self {
            action: EditAction::Update,
            furniture_id: f.id.clone(),
            undo: json!({"stockFurnitureId": f.stock_furniture_id}),
            redo: json!({"stockFurnitureId": stock_id}),
        }
    }

    /// One layer up (`by` 1) or down (−1), kept within 0 to [`MAX_ELEVATION`].
    pub fn elevated(f: &Furniture, by: f64) -> Self {
        Self {
            action: EditAction::Update,
            furniture_id: f.id.clone(),
            undo: json!({"elevation": f.elevation}),
            redo: json!({"elevation": (f.elevation + by).clamp(0.0, MAX_ELEVATION)}),
        }
    }

    pub fn rotated(f: &Furniture, rotation: i64) -> Self {
        Self {
            action: EditAction::Update,
            furniture_id: f.id.clone(),
            undo: json!({"rotation": f.rotation}),
            redo: json!({"rotation": rotation}),
        }
    }

    /// New settings (a sound effect's action and range): the whole `behavior` is sent.
    pub fn behavior(f: &Furniture, behavior: Value) -> Self {
        Self {
            action: EditAction::Update,
            furniture_id: f.id.clone(),
            undo: json!({"behavior": {"type": f.behavior, "data": f.data}}),
            redo: json!({"behavior": behavior}),
        }
    }

    pub fn deleted(f: &Furniture) -> Self {
        Self {
            action: EditAction::Delete,
            furniture_id: f.id.clone(),
            undo: recreate_body(f),
            redo: Value::Null,
        }
    }

    /// The request that makes the change (a move, rotation or deletion; a placement is
    /// [`FurnitureRequest::Create`] with `redo`).
    pub fn request(&self) -> FurnitureRequest {
        self.redo_request()
    }

    pub fn undo_request(&self) -> FurnitureRequest {
        let id = self.furniture_id.clone();
        match self.action {
            EditAction::Create => FurnitureRequest::Delete { id },
            EditAction::Delete => FurnitureRequest::Create(self.undo.clone()),
            EditAction::Update => FurnitureRequest::Update {
                id,
                body: self.undo.clone(),
            },
        }
    }

    fn redo_request(&self) -> FurnitureRequest {
        let id = self.furniture_id.clone();
        match self.action {
            EditAction::Create => FurnitureRequest::Create(self.redo.clone()),
            EditAction::Delete => FurnitureRequest::Delete { id },
            EditAction::Update => FurnitureRequest::Update {
                id,
                body: self.redo.clone(),
            },
        }
    }
}

/// Undo and redo of furniture edits. A new edit clears redo. An item that undo or redo
/// creates again gets a new id; [`EditHistory::renamed`] points the history at it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditHistory {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Edits carry no Floor of their own; the history is for one Floor at a time.
    floor: Option<String>,
}

impl EditHistory {
    /// An edit that worked on `floor`; one on another Floor starts a new history.
    pub fn push(&mut self, floor: &str, edit: Edit) {
        if self.floor.as_deref() != Some(floor) {
            self.clear();
            self.floor = Some(floor.to_string());
        }
        self.undo.push(edit);
        self.redo.clear();
    }

    /// Forgets everything unless the history is `floor`'s.
    pub fn keep_for(&mut self, floor: Option<&str>) {
        if self.floor.as_deref() != floor {
            self.clear();
            self.floor = floor.map(String::from);
        }
    }

    /// The server refused an undo (`undo = true`) or redo: the step did not happen.
    pub fn step_failed(&mut self, undo: bool) {
        let (from, to) = if undo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(edit) = from.pop() {
            to.push(edit);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Takes the last edit off and answers the request that reverts it.
    pub fn undo(&mut self) -> Option<(String, FurnitureRequest)> {
        let edit = self.undo.pop()?;
        let req = edit.undo_request();
        let id = edit.furniture_id.clone();
        self.redo.push(edit);
        Some((id, req))
    }

    pub fn redo(&mut self) -> Option<(String, FurnitureRequest)> {
        let edit = self.redo.pop()?;
        let req = edit.redo_request();
        let id = edit.furniture_id.clone();
        self.undo.push(edit);
        Some((id, req))
    }

    pub fn renamed(&mut self, old: &str, new: &str) {
        for e in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if e.furniture_id == old {
                e.furniture_id = new.to_string();
            }
        }
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

/// A REST call on a room.
#[derive(Debug, Clone, PartialEq)]
pub enum ZoneRequest {
    Create(Value),
    Update {
        id: String,
        body: Value,
    },
    Delete {
        id: String,
        with_furniture: bool,
    },
    /// A catalog wall or Door on one wall segment.
    Wall {
        zone: String,
        wall: String,
        body: Value,
    },
    /// A flooring for a room, or (`zone` none) for the whole Floor.
    Flooring {
        zone: Option<String>,
        stock_background: String,
        /// What it looks like (none for "no flooring"), for the demo to draw; not sent.
        tile: Option<super::Tile>,
    },
}

impl ZoneRequest {
    pub fn flooring_body(stock_background: &str) -> Value {
        json!({"stockBackgroundId": stock_background})
    }
}

/// A new room from a template, centred on a point.
pub fn new_zone(template: &StockZone, x: f64, y: f64, orientation: i64) -> ZoneRequest {
    let (w, h) = template.size(orientation);
    ZoneRequest::Create(json!({
        "x": snap(x - w / 2.0, GRID).max(0.0),
        "y": snap(y - h / 2.0, GRID).max(0.0),
        "stockZoneId": template.id,
        "orientation": orientation,
    }))
}

/// Moves a room by a drag, on the grid; its furniture moves with it unless told otherwise.
pub fn move_zone(zone: &ZoneShape, dx: f64, dy: f64, with_furniture: bool) -> ZoneRequest {
    ZoneRequest::Update {
        id: zone.id.clone(),
        body: json!({
            "x": snap(zone.x + dx, GRID).max(0.0),
            "y": snap(zone.y + dy, GRID).max(0.0),
            "moveFurnitureWithZone": with_furniture,
        }),
    }
}

/// Resizes a room from its bottom-right corner, in steps of [`ROOM_STEP`].
pub fn resize_zone(zone: &ZoneShape, width: f64, height: f64) -> ZoneRequest {
    ZoneRequest::Update {
        id: zone.id.clone(),
        body: json!({
            "x": zone.x,
            "y": zone.y,
            "width": snap(width, ROOM_STEP).max(ROOM_STEP),
            "height": snap(height, ROOM_STEP).max(ROOM_STEP),
        }),
    }
}

/// The room settings form: name, type (`office` or `conferenceRoom`) and "mute on enter";
/// the editors are sent back as they are.
pub fn zone_settings(zone: &ZoneShape, name: &str, kind: &str, mute_on_enter: bool) -> ZoneRequest {
    ZoneRequest::Update {
        id: zone.id.clone(),
        body: json!({
            "displayName": name.trim(),
            "type": kind,
            "muteOnEnter": mute_on_enter,
            "editorIds": zone.editor_ids,
        }),
    }
}

pub fn set_wall(zone: &str, wall: &str, stock_wall: &str) -> ZoneRequest {
    ZoneRequest::Wall {
        zone: zone.to_string(),
        wall: wall.to_string(),
        body: json!({"stockWallId": stock_wall}),
    }
}

/// Applies a furniture request to the Floor before the server's answer: for the offline demo
/// (which plays the server, `new_id` naming a created item) and to draw a live change at once,
/// laid again over every snapshot until the server's echo shows it.
pub fn apply_local(
    map: &mut FloorMap,
    catalog: &[StockFurniture],
    req: &FurnitureRequest,
    new_id: &str,
) -> Option<String> {
    let list = Arc::make_mut(&mut map.furniture);
    match req {
        FurnitureRequest::Create(body) => {
            let stock = catalog
                .iter()
                .find(|s| Some(s.id.as_str()) == body["stockFurnitureId"].as_str())?;
            let rotation = body["rotation"].as_i64().unwrap_or(0);
            let img = stock.image(rotation)?;
            list.push(Furniture {
                id: new_id.to_string(),
                title: stock.title.clone(),
                x: body["x"].as_f64().unwrap_or(0.0),
                y: body["y"].as_f64().unwrap_or(0.0),
                width: img.foot_width,
                height: img.foot_height,
                img_width: img.width,
                img_height: img.height,
                image_url: img.url.clone(),
                elevation: body["elevation"].as_f64().unwrap_or(stock.elevation),
                behavior: stock.behavior.clone(),
                stock_furniture_id: stock.id.clone(),
                rotation,
                allowed_rotations: stock.allowed_rotations.clone(),
                ..Furniture::default()
            });
            Some(new_id.to_string())
        }
        FurnitureRequest::Update { id, body } => {
            let f = list.iter_mut().find(|f| f.id == *id)?;
            if let Some(x) = body["x"].as_f64() {
                f.x = x;
            }
            if let Some(y) = body["y"].as_f64() {
                f.y = y;
            }
            if let Some(behavior) = body.get("behavior") {
                if let Some(kind) = behavior["type"].as_str() {
                    f.behavior = kind.to_string();
                }
                f.data = behavior["data"].clone();
            }
            if let Some(e) = body["elevation"].as_f64() {
                f.elevation = e;
            }
            if let Some(s) = body["stockFurnitureId"].as_str()
                && let Some(stock) = catalog.iter().find(|x| x.id == s)
            {
                f.stock_furniture_id = stock.id.clone();
                f.title = stock.title.clone();
            }
            let r = body["rotation"].as_i64().unwrap_or(f.rotation);
            if body.get("rotation").is_some() || body.get("stockFurnitureId").is_some() {
                f.rotation = r;
                if let Some(stock) = catalog.iter().find(|s| s.id == f.stock_furniture_id) {
                    f.allowed_rotations = stock.allowed_rotations.clone();
                    if let Some(img) = stock.image(r) {
                        f.image_url = img.url.clone();
                        (f.img_width, f.img_height) = (img.width, img.height);
                        (f.width, f.height) = (img.foot_width, img.foot_height);
                    }
                }
            }
            Some(id.clone())
        }
        FurnitureRequest::Delete { id } => {
            let before = list.len();
            list.retain(|f| f.id != *id);
            (list.len() < before).then(|| id.clone())
        }
    }
}

/// Plays the server for the offline demo's rooms. A new room gets `new_id` and no walls.
pub fn apply_zone_local(
    map: &mut FloorMap,
    templates: &[StockZone],
    req: &ZoneRequest,
    new_id: &str,
) -> bool {
    let zones = Arc::make_mut(&mut map.zones);
    match req {
        ZoneRequest::Create(body) => {
            let Some(t) = templates
                .iter()
                .find(|t| Some(t.id.as_str()) == body["stockZoneId"].as_str())
            else {
                return false;
            };
            let (w, h) = t.size(body["orientation"].as_i64().unwrap_or(0));
            zones.insert(
                new_id.to_string(),
                ZoneShape {
                    id: new_id.to_string(),
                    name: t.title.clone(),
                    kind: "office".into(),
                    x: body["x"].as_f64().unwrap_or(0.0),
                    y: body["y"].as_f64().unwrap_or(0.0),
                    width: w,
                    height: h,
                    open: true,
                    ..ZoneShape::default()
                },
            );
            true
        }
        ZoneRequest::Update { id, body } => {
            let Some(z) = zones.get_mut(id) else {
                return false;
            };
            let (dx, dy) = (
                body["x"].as_f64().map_or(0.0, |x| x - z.x),
                body["y"].as_f64().map_or(0.0, |y| y - z.y),
            );
            z.x += dx;
            z.y += dy;
            for w in &mut z.walls {
                w.x += dx;
                w.y += dy;
            }
            if let Some(w) = body["width"].as_f64() {
                z.width = w;
            }
            if let Some(h) = body["height"].as_f64() {
                z.height = h;
            }
            if let Some(n) = body["displayName"].as_str() {
                z.name = n.to_string();
            }
            if let Some(k) = body["type"].as_str() {
                z.kind = k.to_string();
            }
            if let Some(m) = body["muteOnEnter"].as_bool() {
                z.mute_on_enter = m;
            }
            let zone_id = id.clone();
            if body["moveFurnitureWithZone"].as_bool() == Some(true) && (dx != 0.0 || dy != 0.0) {
                for f in Arc::make_mut(&mut map.furniture)
                    .iter_mut()
                    .filter(|f| f.zone_id.as_deref() == Some(&zone_id))
                {
                    f.x += dx;
                    f.y += dy;
                }
            }
            true
        }
        ZoneRequest::Delete { id, with_furniture } => {
            let gone = zones.remove(id).is_some();
            if gone && *with_furniture {
                Arc::make_mut(&mut map.furniture).retain(|f| f.zone_id.as_deref() != Some(id));
            }
            gone
        }
        ZoneRequest::Flooring { zone, tile, .. } => match zone {
            Some(id) => zones
                .get_mut(id)
                .map(|z| z.background = tile.clone())
                .is_some(),
            None => {
                let Some(id) = map.current_floor_id().map(String::from) else {
                    return false;
                };
                Arc::make_mut(&mut map.floors)
                    .iter_mut()
                    .find(|f| f.id == id)
                    .map(|f| f.background = tile.clone())
                    .is_some()
            }
        },
        ZoneRequest::Wall { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str) -> Furniture {
        Furniture {
            id: id.into(),
            stock_furniture_id: "chair".into(),
            x: 100.0,
            y: 200.0,
            rotation: 90,
            allowed_rotations: vec![0, 90, 180, 270],
            elevation: 1.0,
            ..Furniture::default()
        }
    }

    #[test]
    fn parses_the_catalogs() {
        let s = StockFurniture::parse(&json!({
            "id": "chair", "title": "Chair", "category": "seating", "thumbnailUrl": "t.png",
            "behavior": {"type": "none"}, "allowedRotations": [0, 90],
            "imageUrls": {"0": {"url": "0.png", "imgWidth": 100, "imgHeight": 120},
                          "90": {"url": "90.png", "imgWidth": 120, "imgHeight": 100}}
        }))
        .unwrap();
        assert_eq!(s.image(90).unwrap().url, "90.png");
        assert_eq!(
            s.image(180).unwrap().url,
            "0.png",
            "falls back to the first"
        );
        assert_eq!(s.allowed_rotations, vec![0, 90]);
        let z = StockZone::parse(&json!({"id": "t1", "title": "Office",
            "orientations": {"0": {"imageUrl": "z.png", "width": 800, "height": 600}}}))
        .unwrap();
        assert_eq!(
            (z.thumbnail_url.as_str(), z.size(90)),
            ("z.png", (800.0, 600.0))
        );
        let w = StockWall::parse(&json!({"id": "w", "title": "Glass Door"})).unwrap();
        assert!(w.door);
    }

    fn stock(id: &str, title: &str, category: &str) -> StockFurniture {
        StockFurniture {
            id: id.into(),
            title: title.into(),
            category: category.into(),
            ..StockFurniture::default()
        }
    }

    #[test]
    fn parses_footprints_groups_and_floorings() {
        let s = StockFurniture::parse(&json!({
            "id": "sofa", "title": "Sofa", "width": 160, "height": 60, "tags": ["halloween"],
            "behavior": {"type": "drink"}, "variantGroupId": "g1", "releasedAt": 1000,
            "imageUrls": {"0": {"url": "0.png", "imgWidth": 180, "imgHeight": 140},
                          "90": {"url": "90.png", "imgWidth": 80, "imgHeight": 200,
                                 "width": 60, "height": 160}}
        }))
        .unwrap();
        assert_eq!(s.footprint(0), (160.0, 60.0), "the item's own size");
        assert_eq!(s.footprint(90), (60.0, 160.0), "the rotation's size");
        assert_eq!(s.allowed_rotations, vec![0, 90], "from imageUrls' keys");
        assert_eq!(s.elevation, 1.0);
        assert_eq!(
            (s.variant_group.as_deref(), s.released_at),
            (Some("g1"), Some(1000))
        );
        assert_eq!(s.terms(), vec!["Halloween", "Interactive", "Sofa"]);
        assert_eq!(badge(&s.behavior), Some(Badge::Drink));
        assert_eq!(badge("staticMusic"), Some(Badge::Music));
        assert_eq!(badge("soundEffect"), Some(Badge::Action));
        assert_eq!(badge("pictureFrame"), None);

        let g = VariantGroup::parse(&json!({"id": "g1", "title": "Sofa", "category": "seating",
            "type": "color", "variants": [
                {"stockFurnitureId": "sofa", "name": "Red", "colors": ["#ff0000"]},
                {"stockFurnitureId": "sofa-b", "name": "Blue", "colors": ["#00f", "#fff"]}]}))
        .unwrap();
        assert_eq!(g.kind, VariantKind::Color);
        assert!(g.has("sofa-b") && !g.has("chair"));
        assert_eq!(hex_color(&g.variants[1].colors[0]), Some([0, 0, 255]));
        assert_eq!(hex_color("red"), None);
        assert!(
            VariantGroup::parse(&json!({"id": "g2", "isDeleted": true,
                "variants": [{"stockFurnitureId": "x"}]}))
            .is_none()
        );
        assert!(VariantGroup::parse(&json!({"id": "g3", "variants": []})).is_none());

        let mut floorings: Vec<StockBackground> = [
            json!({"id": "wood", "title": "Wood", "thumbnailUrl": "w.png",
                   "data": {"tileUrl": "wt.png", "width": 400, "height": 200}}),
            json!({"id": NO_FLOORING, "title": "None"}),
        ]
        .iter()
        .filter_map(StockBackground::parse)
        .collect();
        sort_floorings(&mut floorings);
        assert_eq!(floorings[0].id, NO_FLOORING, "none first");
        assert_eq!(
            (
                floorings[1].tile_url.as_str(),
                floorings[1].tile_width,
                floorings[1].tile_height
            ),
            ("wt.png", 400.0, 200.0)
        );
        let z = StockZone::parse(&json!({"id": "t", "orientations": {
            "0": {"imageUrl": "a.png", "width": 800, "height": 600},
            "90": {"imageUrl": "b.png", "width": 600, "height": 800}}}))
        .unwrap();
        assert_eq!(z.orientations(), vec![0, 90]);
        assert_eq!(z.images[&90], "b.png");
    }

    #[test]
    fn shows_groups_once_and_finds_by_chips() {
        let mut furniture = vec![
            stock("sofa-red", "Sofa", "seating"),
            stock("sofa-blue", "Sofa", "seating"),
            stock("armchair", "armchair", "seating"),
            stock("orphan", "Bench", "seating"),
            stock("desk", "Desk", "tables"),
        ];
        furniture[0].variant_group = Some("g".into());
        furniture[1].variant_group = Some("g".into());
        furniture[3].variant_group = Some("unknown".into());
        furniture[4].tags = vec!["work_space".into()];
        furniture[4].released_at = Some(10_000_000);
        furniture[2].released_at = Some(10_000_000 - NEW_FOR - 1);
        let groups = vec![VariantGroup {
            id: "g".into(),
            title: "Sofa".into(),
            category: "seating".into(),
            kind: VariantKind::Color,
            variants: vec![
                Variant {
                    stock_id: "draft".into(),
                    name: "Draft".into(),
                    colors: vec![],
                },
                Variant {
                    stock_id: "sofa-blue".into(),
                    name: "Blue".into(),
                    colors: vec![],
                },
            ],
        }];
        assert_eq!(
            section(&furniture, &groups, "seating"),
            vec![
                Entry::Item(2),
                Entry::Item(3),
                Entry::Group(0),
                Entry::Item(0)
            ],
            "by title, any case; the group once; an item its group does not list, alone"
        );
        assert_eq!(
            first_variant(&furniture, &groups[0]).map(|s| s.id.as_str()),
            Some("sofa-blue"),
            "a draft variant is skipped"
        );
        assert_eq!(latest(&furniture, 10_000_100), vec![4]);
        // A group that does not list an item does not hide it; a group without a category
        // takes its first item's.
        let mut stray = stock("stray", "Stray", "seating");
        stray.variant_group = Some("g".into());
        furniture.push(stray);
        let mut untitled = groups[0].clone();
        untitled.id = "g2".into();
        untitled.category = String::new();
        let both = [groups[0].clone(), untitled];
        let entries = section(&furniture, &both, "seating");
        assert!(entries.contains(&Entry::Item(5)) && entries.contains(&Entry::Group(1)));
        furniture.pop();
        assert_eq!(start_case("work_space"), "Work Space");
        assert_eq!(start_case("halloweenDecor"), "Halloween Decor");
        assert!(furniture[4].matches(&["work space".into()]));
        assert!(furniture[4].matches(&["es".into()]), "part of the title");
        assert!(!furniture[4].matches(&["desk".into(), "sofa".into()]));
        assert_eq!(
            suggestions(&furniture, &[], "wo", 5),
            vec!["Work Space".to_string()]
        );
        assert!(suggestions(&furniture, &[], " ", 5).is_empty());
    }

    #[test]
    fn a_new_room_may_touch_but_not_cover_another() {
        let mut map = FloorMap::default();
        Arc::make_mut(&mut map.zones).insert(
            "z".into(),
            ZoneShape {
                id: "z".into(),
                x: 200.0,
                y: 200.0,
                width: 200.0,
                height: 200.0,
                ..ZoneShape::default()
            },
        );
        let floor = (2000.0, 2000.0);
        assert_eq!(
            room_overlap(&map, floor, 600.0, 600.0, 200.0, 200.0),
            Overlap::None
        );
        assert_eq!(
            room_overlap(&map, floor, 400.0, 200.0, 200.0, 200.0),
            Overlap::Adjacent
        );
        assert_eq!(
            room_overlap(&map, floor, 300.0, 300.0, 200.0, 200.0),
            Overlap::Overlap
        );
        assert_eq!(
            room_overlap(&map, floor, 1900.0, 0.0, 200.0, 200.0),
            Overlap::Overlap
        );
    }

    #[test]
    fn recolours_and_layers_furniture() {
        let f = item("f1");
        assert_eq!(Edit::elevated(&f, 1.0).redo, json!({"elevation": 2.0}));
        let top = Furniture {
            elevation: MAX_ELEVATION,
            ..item("f1")
        };
        assert_eq!(
            Edit::elevated(&top, 1.0).redo,
            json!({"elevation": MAX_ELEVATION})
        );
        let bottom = Furniture {
            elevation: 0.0,
            ..item("f1")
        };
        assert_eq!(
            Edit::elevated(&bottom, -1.0).redo,
            json!({"elevation": 0.0})
        );

        let mut map = FloorMap {
            furniture: Arc::new(vec![item("f1")]),
            ..FloorMap::default()
        };
        let image = |url: &str, w: f64| StockImage {
            url: url.into(),
            width: w,
            height: w,
            foot_width: w,
            foot_height: w / 2.0,
        };
        let mut blue = stock("blue", "Blue chair", "seating");
        blue.images = BTreeMap::from([(0, image("b0.png", 80.0)), (90, image("b90.png", 90.0))]);
        blue.allowed_rotations = vec![0, 90];
        let catalog = vec![stock("chair", "Chair", "seating"), blue];
        let edit = Edit::variant(&f, "blue");
        assert_eq!(edit.undo, json!({"stockFurnitureId": "chair"}));
        apply_local(&mut map, &catalog, &edit.request(), "");
        let got = map.furniture_by_id("f1").unwrap().clone();
        assert_eq!(
            (
                got.stock_furniture_id.as_str(),
                got.title.as_str(),
                got.image_url.as_str(),
                got.width,
                got.rotation
            ),
            ("blue", "Blue chair", "b90.png", 90.0, 90)
        );
        apply_local(&mut map, &catalog, &Edit::elevated(&got, 1.0).request(), "");
        assert_eq!(map.furniture_by_id("f1").unwrap().elevation, 2.0);
        assert_eq!(
            ZoneRequest::flooring_body("wood"),
            json!({"stockBackgroundId": "wood"})
        );
    }

    #[test]
    fn rotates_through_the_allowed_rotations() {
        assert_eq!(next_rotation(&[0, 90, 180, 270], 270, 1), 0);
        assert_eq!(next_rotation(&[0, 90, 180, 270], 0, -1), 270);
        assert_eq!(next_rotation(&[0, 180], 180, 1), 0);
        assert_eq!(next_rotation(&[0, 180], 45, 1), 0, "unknown counts as −1");
        assert_eq!(next_rotation(&[], 90, 1), 90);
    }

    #[test]
    fn builds_the_web_clients_bodies() {
        assert_eq!(
            place_body("chair", 10.4, 20.6, 90),
            json!({"x": 10.0, "y": 21.0, "stockFurnitureId": "chair", "rotation": 90})
        );
        let f = item("f1");
        assert_eq!(clone_body(&f)["x"], 200.0);
        let zone = ZoneShape {
            id: "z1".into(),
            x: 400.0,
            y: 400.0,
            width: 800.0,
            height: 600.0,
            editor_ids: vec!["u1".into()],
            ..ZoneShape::default()
        };
        assert_eq!(
            move_zone(&zone, 33.0, -19.0, true),
            ZoneRequest::Update {
                id: "z1".into(),
                body: json!({"x": 440.0, "y": 380.0, "moveFurnitureWithZone": true})
            }
        );
        assert_eq!(
            resize_zone(&zone, 130.0, 1090.0),
            ZoneRequest::Update {
                id: "z1".into(),
                body: json!({"x": 400.0, "y": 400.0, "width": 200.0, "height": 1000.0})
            }
        );
        let ZoneRequest::Update { body, .. } =
            zone_settings(&zone, " Rose ", "conferenceRoom", true)
        else {
            panic!()
        };
        assert_eq!(
            body,
            json!({"displayName": "Rose", "type": "conferenceRoom", "muteOnEnter": true,
                   "editorIds": ["u1"]})
        );
        let t = StockZone {
            id: "t1".into(),
            title: "Office".into(),
            thumbnail_url: String::new(),
            sizes: BTreeMap::from([(0, (800.0, 600.0))]),
            images: BTreeMap::new(),
        };
        assert_eq!(
            new_zone(&t, 1000.0, 1000.0, 0),
            ZoneRequest::Create(
                json!({"x": 600.0, "y": 700.0, "stockZoneId": "t1", "orientation": 0})
            )
        );
        assert_eq!(
            set_wall("z1", "w1", "door"),
            ZoneRequest::Wall {
                zone: "z1".into(),
                wall: "w1".into(),
                body: json!({"stockWallId": "door"})
            }
        );
    }

    #[test]
    fn undoes_and_redoes_like_the_web_client() {
        let mut h = EditHistory::default();
        let f = item("f1");
        h.push("A", Edit::moved(&f, 300.0, 400.0));
        h.push("A", Edit::rotated(&f, 180));
        h.push("A", Edit::deleted(&f));
        assert_eq!(
            h.undo().unwrap().1,
            FurnitureRequest::Create(json!({"stockFurnitureId": "chair", "x": 100.0, "y": 200.0,
                "rotation": 90, "elevation": 1.0}))
        );
        // The deleted item comes back with a new id.
        h.renamed("f1", "f2");
        assert_eq!(
            h.undo().unwrap().1,
            FurnitureRequest::Update {
                id: "f2".into(),
                body: json!({"rotation": 90})
            }
        );
        assert_eq!(
            h.redo().unwrap().1,
            FurnitureRequest::Update {
                id: "f2".into(),
                body: json!({"rotation": 180})
            }
        );
        assert!(h.can_redo());
        h.push("A", Edit::placed("f3", place_body("chair", 1.0, 1.0, 0)));
        assert!(!h.can_redo(), "a new edit clears redo");
        assert_eq!(
            h.undo().unwrap().1,
            FurnitureRequest::Delete { id: "f3".into() }
        );
        assert_eq!(
            h.redo().unwrap().1,
            FurnitureRequest::Create(place_body("chair", 1.0, 1.0, 0))
        );
    }

    #[test]
    fn the_history_belongs_to_one_floor() {
        let f = item("f1");
        let mut h = EditHistory::default();
        h.push("A", Edit::deleted(&f));
        h.keep_for(Some("B"));
        assert!(
            !h.can_undo(),
            "undoing floor A's delete on B would re-create it there"
        );
        h.push("A", Edit::deleted(&f));
        h.push("B", Edit::rotated(&f, 180));
        h.keep_for(Some("B"));
        assert!(
            h.can_undo() && h.undo().is_some() && !h.can_undo(),
            "only B's edit"
        );

        // A refused undo is put back.
        h.push("B", Edit::rotated(&f, 90));
        h.undo().unwrap();
        h.step_failed(true);
        assert!(h.can_undo() && !h.can_redo());
    }

    #[test]
    fn the_demo_plays_the_server() {
        let mut map = FloorMap {
            furniture: Arc::new(vec![Furniture {
                zone_id: Some("z1".into()),
                image_url: "90.png".into(),
                title: "Chair".into(),
                ..item("f1")
            }]),
            ..FloorMap::default()
        };
        let catalog: Vec<StockFurniture> = map
            .furniture
            .iter()
            .map(StockFurniture::of_placed)
            .collect();
        let req = FurnitureRequest::Create(place_body("chair", 5.0, 6.0, 90));
        assert_eq!(
            apply_local(&mut map, &catalog, &req, "n1").as_deref(),
            Some("n1")
        );
        assert_eq!(map.furniture_by_id("n1").unwrap().image_url, "90.png");
        let moved = Edit::moved(map.furniture_by_id("n1").unwrap(), 50.0, 60.0);
        apply_local(&mut map, &catalog, &moved.request(), "");
        assert_eq!(map.furniture_by_id("n1").unwrap().x, 50.0);
        apply_local(
            &mut map,
            &catalog,
            &FurnitureRequest::Delete { id: "n1".into() },
            "",
        );
        assert!(map.furniture_by_id("n1").is_none());

        let cat = Furniture {
            behavior: "soundEffect".into(),
            data: json!({"url": "cat.mp3", "action": "playSound"}),
            ..item("f1")
        };
        let set = Edit::behavior(
            &cat,
            json!({"type": "soundEffect", "data": {"url": "cat.mp3", "action": "none"}}),
        );
        apply_local(&mut map, &catalog, &set.request(), "");
        assert_eq!(map.furniture_by_id("f1").unwrap().data["action"], "none");
        apply_local(&mut map, &catalog, &set.undo_request(), "");
        assert_eq!(
            map.furniture_by_id("f1").unwrap().data["action"],
            "playSound"
        );

        Arc::make_mut(&mut map.zones).insert(
            "z1".into(),
            ZoneShape {
                id: "z1".into(),
                width: 400.0,
                height: 400.0,
                ..ZoneShape::default()
            },
        );
        let z = map.zones["z1"].clone();
        assert!(apply_zone_local(
            &mut map,
            &[],
            &move_zone(&z, 100.0, 0.0, true),
            ""
        ));
        assert_eq!(
            (map.zones["z1"].x, map.furniture_by_id("f1").unwrap().x),
            (100.0, 200.0)
        );
        assert!(apply_zone_local(
            &mut map,
            &[],
            &ZoneRequest::Delete {
                id: "z1".into(),
                with_furniture: true
            },
            ""
        ));
        assert!(map.furniture.is_empty());
    }

    #[test]
    fn members_edit_the_common_area_and_their_own_rooms() {
        let mut map = FloorMap::default();
        let room = |id: &str, x: f64, editors: &[&str]| ZoneShape {
            id: id.into(),
            x,
            width: 400.0,
            height: 400.0,
            editor_ids: editors.iter().map(|e| e.to_string()).collect(),
            ..ZoneShape::default()
        };
        let zones = Arc::make_mut(&mut map.zones);
        zones.insert("mine".into(), room("mine", 0.0, &["me", "gone"]));
        zones.insert("theirs".into(), room("theirs", 1000.0, &["anna"]));
        zones.insert("open".into(), room("open", 2000.0, &[]));
        zones.insert("left".into(), room("left", 3000.0, &["gone"]));
        let roles: std::collections::HashMap<String, String> =
            [("me", "member"), ("anna", "member"), ("gone", "banned")]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
        let e = |role, restricted| Editing {
            role: Some(role),
            uid: Some("me"),
            roles: &roles,
            restricted,
        };
        let member = e("member", false);
        let inside = |x: f64| member.footprint(&map, x + 200.0, 200.0, 100.0, 100.0);
        assert!(inside(0.0), "a room listing you");
        assert!(!inside(1000.0), "someone else's room");
        assert!(inside(2000.0), "a room with no editors");
        assert!(inside(3000.0), "its only editor is banned: no editors");
        assert!(
            member.footprint(&map, 5000.0, 200.0, 100.0, 100.0),
            "common area"
        );
        assert!(
            member.footprint(&map, 1000.0, 200.0, 100.0, 100.0),
            "half in the common area"
        );
        let restricted = e("member", true);
        assert!(!restricted.footprint(&map, 5000.0, 200.0, 100.0, 100.0));
        assert!(restricted.footprint(&map, 200.0, 200.0, 100.0, 100.0));
        assert!(e("floorManager", true).footprint(&map, 1200.0, 200.0, 100.0, 100.0));
        assert!(!e("guest", false).footprint(&map, 5000.0, 200.0, 100.0, 100.0));
        assert!(can_customize(Some("member")) && !can_customize(None));
        assert!(!can_build(Some("member")) && can_build(Some("cohost")));
    }
}
