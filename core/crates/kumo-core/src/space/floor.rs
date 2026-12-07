//! The Floor as the web/desktop client sees it: geometry, walls, furniture and avatars with
//! positions. Fed by the web protocol (`Platform::Web`): `config` (Floors), `zones`
//! (`{created, updated, deleted}`), `furniture` (`{furniture: [...]}`) and `entities`.
//!
//! Coordinates are world pixels with the origin at the Floor's top left. Sprites are drawn
//! centred on their position (Phaser's default origin), sorted by `depth`.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::ws::Entity;

/// Depth of avatars: above floor furniture (elevation ≤ 7 in the templates seen), below
/// overhead items (elevation 11 and up).
pub const AVATAR_ELEVATION: f64 = 10.0;
/// The range used when a Floor gives none, and the web client's reach for furniture on a
/// `"room"` Floor.
pub const ROOM_AUDIO_RANGE: f64 = 560.0;

/// How far voices carry outside rooms (a Floor's `audioRange`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioRange {
    /// World pixels from you.
    Distance(f64),
    /// `"room"`: everyone outside rooms on the Floor hears everyone else there.
    Floor,
}

impl AudioRange {
    fn parse(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) if s == "room" => Some(AudioRange::Floor),
            v => v.as_f64().map(AudioRange::Distance),
        }
    }

    pub fn distance(self) -> Option<f64> {
        match self {
            AudioRange::Distance(d) => Some(d),
            AudioRange::Floor => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tile {
    pub url: String,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FloorInfo {
    pub id: String,
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub audio_range: Option<AudioRange>,
    pub background: Option<Tile>,
    pub thumbnail: Option<String>,
    /// `privacySettings.type`: `open`, `password` (non-members type a password to enter) or
    /// `closed` (admins and Floor managers only).
    pub privacy: String,
    /// `features.fog`: the parts of the Floor you cannot hear are dimmed (see [`FloorMap::fog`]).
    pub fog: bool,
    /// "Restrict Floor editing" (`disableMemberEditing`): only a room's editors, Floor managers
    /// and above change its furniture (see [`super::build::Editing`]).
    pub restricted: bool,
}

impl FloorInfo {
    pub fn needs_password(&self) -> bool {
        self.privacy == "password"
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Wall {
    pub id: String,
    /// Centre, in world coordinates (the zone's origin already added).
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub texture_url: String,
    pub corner: bool,
    pub door: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ZoneShape {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub open: bool,
    /// "Mute users automatically when entering Room" (`muteOnEnter`). The web client has no
    /// code for it: the server mutes whoever enters (presumably with `hostMute`).
    pub mute_on_enter: bool,
    pub background: Option<Tile>,
    pub walls: Vec<Wall>,
    /// The room's settings, sent back whole when they are edited.
    pub editor_ids: Vec<String>,
}

impl ZoneShape {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    /// The room's Door (the web client opens and closes the first one).
    pub fn door(&self) -> Option<&Wall> {
        self.walls.iter().find(|w| w.door)
    }
}

impl Wall {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (x - self.x).abs() <= self.width / 2.0 && (y - self.y).abs() <= self.height / 2.0
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Furniture {
    pub id: String,
    pub title: String,
    /// Centre of the sprite.
    pub x: f64,
    pub y: f64,
    /// Footprint (collision box).
    pub width: f64,
    pub height: f64,
    /// Sprite size.
    pub img_width: f64,
    pub img_height: f64,
    pub image_url: String,
    pub elevation: f64,
    pub behavior: String,
    /// `customText` furniture: the text written on it.
    pub text: Option<String>,
    pub zone_id: Option<String>,
    /// The catalog item it was placed from (`GET /v1/stockFurniture`).
    pub stock_furniture_id: String,
    /// Degrees: 0, 90, 180 or 270.
    pub rotation: i64,
    pub allowed_rotations: Vec<i64>,
    /// `behavior.data`: the link, image, text or tutorial behind interactive furniture.
    pub data: Value,
}

impl Furniture {
    /// Draw order, as the web client computes it (`floor(H·elevation + y + h/2)`).
    pub fn depth(&self, floor_height: f64) -> f64 {
        depth(self.elevation, self.y, self.height, floor_height)
    }

    /// The picture put up in a Picture Frame, whose sprite is the empty frame: link and size in
    /// world pixels, drawn centred over the frame as the web client does (`docs/kumospace-api.md`).
    pub fn framed_picture(&self) -> Option<(&str, f64, f64)> {
        if self.behavior != "pictureFrame" {
            return None;
        }
        let url = self.data["imageUrl"]
            .as_str()
            .map(str::trim)
            .filter(|u| u.starts_with("https://") && *u != self.image_url)?;
        // Never larger than the frame: the picture is culled and layered by the frame's sprite.
        let inset = |k: &str| self.data[k].as_f64().unwrap_or(0.0).max(0.0);
        let (w, h) = (self.width - inset("left"), self.height - inset("top"));
        (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((url, w, h))
    }

    /// Music plays by itself to whoever is near it: in the web client it takes no clicks.
    pub fn interactive(&self) -> bool {
        !matches!(self.behavior.as_str(), "" | "none" | "staticMusic")
    }

    /// Kiosks (onboarding stands) are shown to hosts only, as in the web client.
    pub fn visible_to(&self, host: bool) -> bool {
        host || self.behavior != "kiosk"
    }

    /// Under a point: the footprint the web client makes clickable (`width × height` around
    /// the sprite's centre), or the sprite when the item has no footprint.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (w, h) = if self.width > 0.0 && self.height > 0.0 {
            (self.width, self.height)
        } else {
            (self.img_width, self.img_height)
        };
        (x - self.x).abs() <= w / 2.0 && (y - self.y).abs() <= h / 2.0
    }
}

/// What the fog leaves clear (the web client's fog, `SpacePage`, 2026-12-01): everything
/// else on the Floor is covered with black at [`FOG_ALPHA`].
#[derive(Debug, Clone, PartialEq)]
pub enum Fog {
    /// Fog is off, or there is nothing to dim.
    Clear,
    /// In a room: everything outside it.
    OutsideRoom { x: f64, y: f64, w: f64, h: f64 },
    /// In the common area of a Floor with a numeric audio range: everything outside the
    /// circle around you, and every room.
    Earshot { x: f64, y: f64, r: f64 },
    /// In the common area of a Floor whose range is `"room"`: the rooms only.
    Rooms,
}

pub const FOG_ALPHA: f32 = 0.3;

pub fn depth(elevation: f64, y: f64, height: f64, floor_height: f64) -> f64 {
    (floor_height * elevation + (y + height / 2.0)).floor()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Avatar {
    /// Census key (the per-session entity id).
    pub id: String,
    pub uid: String,
    pub name: String,
    pub avatar_url: String,
    pub availability: String,
    pub x: f64,
    pub y: f64,
    pub zone_id: Option<String>,
    pub floor_id: Option<String>,
    pub emoji: Option<String>,
    pub hand_raised: bool,
    pub is_self: bool,
    /// The census key of the person this one follows.
    pub following: Option<String>,
    /// Sound turned off (the entity's `soundEnabled: false`): they hear nobody.
    pub deafened: bool,
    /// Their connection when it is weak (`networkThreshold`); `None` when fine or unknown.
    pub network: Option<crate::call::NetworkQuality>,
    /// The drink or food in their hand.
    pub drink: Option<Drink>,
}

/// A drink or food in someone's hand (the entity's `drink`), as the web client draws it beside
/// the avatar (`SharedSettingsModal`, 2026-12-02): a glass that empties, or food in six
/// stages of eaten.
#[derive(Debug, Clone, PartialEq)]
pub struct Drink {
    /// `beer`, `coffee`, `pepperoniPizza`, … (the tray's `allowedDrinks`).
    pub kind: String,
    /// What is left, 1 (full) to 0.
    pub remaining: f32,
}

impl Drink {
    /// `{type, remaining}`; without a `remaining` it is full. Anything else is no drink.
    pub fn parse(v: &Value) -> Option<Drink> {
        let kind = v["type"].as_str().filter(|k| !k.is_empty())?.to_string();
        let remaining = v["remaining"].as_f64().map_or(1.0, |r| r.clamp(0.0, 1.0)) as f32;
        Some(Drink { kind, remaining })
    }
}

/// Everything needed to draw the current Floor. Big collections sit behind `Arc` so a snapshot
/// of the office is cheap to clone at the rate entity frames arrive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FloorMap {
    pub floors: Arc<Vec<FloorInfo>>,
    pub zones: Arc<HashMap<String, ZoneShape>>,
    pub furniture: Arc<Vec<Furniture>>,
    pub avatars: HashMap<String, Avatar>,
    pub self_id: Option<String>,
    /// Everyone's home spot (`spaceConfig.spawnHomes`), keyed by Firebase uid.
    pub spawn_homes: Arc<HashMap<String, SpawnHome>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpawnHome {
    pub floor_id: String,
    pub x: f64,
    pub y: f64,
}

impl FloorMap {
    pub fn me(&self) -> Option<&Avatar> {
        self.self_id.as_ref().and_then(|id| self.avatars.get(id))
    }

    pub fn current_floor_id(&self) -> Option<&str> {
        self.me().and_then(|a| a.floor_id.as_deref())
    }

    pub fn current_floor(&self) -> Option<&FloorInfo> {
        let id = self.current_floor_id()?;
        self.floors.iter().find(|f| f.id == id)
    }

    /// Avatars on the Floor I am on.
    pub fn avatars_here(&self) -> impl Iterator<Item = &Avatar> {
        let floor = self.current_floor_id().map(str::to_owned);
        self.avatars
            .values()
            .filter(move |a| floor.is_none() || a.floor_id == floor)
    }

    /// Whom I follow.
    pub fn following(&self) -> Option<&Avatar> {
        self.me()
            .and_then(|me| me.following.as_deref())
            .and_then(|id| self.avatars.get(id))
    }

    /// People following me.
    pub fn followers(&self) -> Vec<&Avatar> {
        let Some(me) = self.self_id.as_deref() else {
            return Vec::new();
        };
        let mut list: Vec<&Avatar> = self
            .avatars
            .values()
            .filter(|a| a.following.as_deref() == Some(me))
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    /// The Door under a point: the zone and the wall segment.
    pub fn door_at(&self, x: f64, y: f64) -> Option<(&ZoneShape, &Wall)> {
        self.zones.values().find_map(|z| {
            z.walls
                .iter()
                .find(|w| w.door && w.contains(x, y))
                .map(|w| (z, w))
        })
    }

    /// The room I am in, if it has a Door.
    pub fn my_door(&self) -> Option<(&ZoneShape, &Wall)> {
        let zone = self.zones.get(self.me()?.zone_id.as_deref()?)?;
        Some((zone, zone.door()?))
    }

    /// The topmost furniture under a point (the highest depth wins), among what `host` sees.
    pub fn furniture_at(&self, x: f64, y: f64, host: bool) -> Option<&Furniture> {
        let height = self.current_floor().map_or(0.0, |f| f.height);
        self.furniture
            .iter()
            .filter(|f| f.visible_to(host) && f.contains(x, y))
            .max_by(|a, b| a.depth(height).total_cmp(&b.depth(height)))
    }

    pub fn furniture_by_id(&self, id: &str) -> Option<&Furniture> {
        self.furniture.iter().find(|f| f.id == id)
    }

    /// The fog over the Floor, for where I am (`me` is where I am drawn, which runs a little
    /// behind the server while I walk).
    pub fn fog(&self, me: Option<(f64, f64)>) -> Fog {
        let Some(floor) = self.current_floor().filter(|f| f.fog) else {
            return Fog::Clear;
        };
        let Some(avatar) = self.me() else {
            return Fog::Clear;
        };
        if let Some(z) = avatar.zone_id.as_deref().and_then(|z| self.zones.get(z)) {
            // A room reaching past the Floor's edge is cut at it.
            return Fog::OutsideRoom {
                x: z.x,
                y: z.y,
                w: z.width.min(floor.width - z.x),
                h: z.height.min(floor.height - z.y),
            };
        }
        let (x, y) = me.unwrap_or((avatar.x, avatar.y));
        match floor.audio_range {
            Some(AudioRange::Distance(r)) => Fog::Earshot { x, y, r },
            // "room": everyone outside rooms hears everyone there.
            _ => Fog::Rooms,
        }
    }

    pub fn zone_at(&self, x: f64, y: f64) -> Option<&ZoneShape> {
        self.zones.values().find(|z| z.contains(x, y))
    }

    pub fn avatar_at(&self, x: f64, y: f64, radius: f64) -> Option<&Avatar> {
        self.avatars_here()
            .map(|a| (a, (a.x - x).powi(2) + (a.y - y).powi(2)))
            .filter(|(_, d)| *d <= radius * radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(a, _)| a)
    }

    /// People I can hear, as the web client decides it (`permissions` bundle, `kn`): same
    /// Zone, or both outside a Zone and within the audio range (anywhere on a `"room"` Floor).
    pub fn in_earshot(&self) -> Vec<&Avatar> {
        let Some(me) = self.me() else {
            return Vec::new();
        };
        let range = self
            .current_floor()
            .and_then(|f| f.audio_range)
            .unwrap_or(AudioRange::Distance(ROOM_AUDIO_RANGE));
        self.avatars_here()
            .filter(|a| !a.is_self)
            .filter(|a| match (&me.zone_id, &a.zone_id) {
                (Some(mine), Some(theirs)) => mine == theirs,
                (None, None) => match range {
                    AudioRange::Floor => true,
                    AudioRange::Distance(d) => (a.x - me.x).hypot(a.y - me.y) <= d,
                },
                _ => false,
            })
            .collect()
    }

    pub fn set_config(&mut self, config: &Value) {
        let Some(rooms) = config["rooms"].as_array() else {
            return;
        };
        self.floors = Arc::new(rooms.iter().filter_map(parse_floor).collect());
        if let Some(homes) = config["spawnHomes"].as_object() {
            self.spawn_homes = Arc::new(
                homes
                    .iter()
                    .filter_map(|(uid, h)| {
                        Some((
                            uid.clone(),
                            SpawnHome {
                                floor_id: h["roomId"].as_str()?.to_string(),
                                x: h["x"].as_f64()?,
                                y: h["y"].as_f64()?,
                            },
                        ))
                    })
                    .collect(),
            );
        }
    }

    /// Where to enter the office: the user's home spot if its Floor still exists, else the
    /// first Floor. The web client does the same (`join {roomName, destination}`) once
    /// connected; until then the server sends no Floor.
    pub fn entry_point(&self, uid: &str) -> Option<(String, Option<(f64, f64)>)> {
        if let Some(home) = self.spawn_homes.get(uid)
            && self.floors.iter().any(|f| f.id == home.floor_id)
        {
            return Some((home.floor_id.clone(), Some((home.x, home.y))));
        }
        self.floors.first().map(|f| (f.id.clone(), None))
    }

    pub fn apply_zones(&mut self, delta: &Value) {
        let zones = Arc::make_mut(&mut self.zones);
        if let Some(deleted) = delta["deleted"].as_object() {
            for (id, gone) in deleted {
                if !gone.is_null() && gone != &Value::Bool(false) {
                    zones.remove(id);
                }
            }
        }
        for part in ["created", "updated"] {
            if let Some(map) = delta[part].as_object() {
                for (id, raw) in map {
                    if raw.is_null() {
                        zones.remove(id);
                    } else if let Some(zone) = parse_zone(id, raw) {
                        zones.insert(id.clone(), zone);
                    }
                }
            }
        }
    }

    pub fn set_furniture(&mut self, data: &Value) {
        let list = data["furniture"].as_array().or_else(|| data.as_array());
        let Some(list) = list else { return };
        self.furniture = Arc::new(list.iter().filter_map(parse_furniture).collect());
    }

    /// Merges entity frames: the first frame lists everyone on the Floor, later ones only what
    /// changed, often just `id, x, y`.
    pub fn apply_entities(&mut self, list: &[Entity]) -> bool {
        let mut changed = false;
        for e in list {
            if e.kind.as_deref().is_some_and(|k| k != "user") {
                continue;
            }
            if e.is_deleted {
                changed |= self.avatars.remove(&e.id).is_some();
                continue;
            }
            if e.is_self {
                self.self_id = Some(e.id.clone());
            }
            let a = self.avatars.entry(e.id.clone()).or_insert_with(|| Avatar {
                id: e.id.clone(),
                ..Avatar::default()
            });
            let before = a.clone();
            a.is_self |= e.is_self;
            set(&mut a.uid, &e.firebase_uid);
            set(&mut a.name, &e.name);
            set(&mut a.avatar_url, &e.avatar_url);
            if let Some(status) = &e.user_status
                && let Some(av) = &status.availability
            {
                a.availability = av.clone();
            }
            if let Some(x) = e.x {
                a.x = x;
            }
            if let Some(y) = e.y {
                a.y = y;
            }
            if e.zone_id.is_some() || e.room_name.is_some() {
                // A position frame carries both; a missing zoneId there means the common area.
                a.zone_id = e.zone_id.clone();
            }
            if e.room_name.is_some() {
                a.floor_id = e.room_name.clone();
            }
            if let Some(emoji) = &e.emoji {
                a.emoji = emoji.clone().filter(|s| !s.is_empty());
            }
            if let Some(t) = e.hand_raised_timestamp {
                // `null` lowers the hand.
                a.hand_raised = t.is_some_and(|t| t > 0.0);
            }
            if let Some(on) = e.sound_enabled {
                a.deafened = !on;
            }
            if let Some(n) = &e.network_threshold {
                a.network = crate::call::NetworkQuality::parse(n)
                    .filter(|q| *q != crate::call::NetworkQuality::Good);
            }
            if let Some(f) = &e.following_user_id {
                a.following = f.clone().filter(|s| !s.is_empty());
            }
            if let Some(d) = &e.drink {
                a.drink = d.as_ref().and_then(Drink::parse);
            }
            changed |= *a != before;
        }
        changed
    }

    /// Census names and photos fill in what entity frames leave out.
    pub fn fill_from_census(&mut self, key: &str, name: &str, avatar: &str, availability: &str) {
        if let Some(a) = self.avatars.get_mut(key) {
            if !name.is_empty() {
                a.name = name.to_string();
            }
            if !avatar.is_empty() {
                a.avatar_url = avatar.to_string();
            }
            if !availability.is_empty() {
                a.availability = availability.to_string();
            }
        }
    }
}

fn set(target: &mut String, value: &Option<String>) {
    if let Some(v) = value.as_ref().filter(|v| !v.is_empty()) {
        target.clone_from(v);
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn tile(kind: &Value, data: &Value) -> Option<Tile> {
    if kind.as_str().is_some_and(|k| k != "singleTile") {
        return None;
    }
    let url = data["tileUrl"].as_str()?.to_string();
    Some(Tile {
        url,
        width: data["width"].as_f64().unwrap_or(800.0),
        height: data["height"].as_f64().unwrap_or(800.0),
    })
}

fn parse_floor(v: &Value) -> Option<FloorInfo> {
    Some(FloorInfo {
        id: v["id"].as_str()?.to_string(),
        name: v["displayName"].as_str().unwrap_or_default().to_string(),
        width: num(&v["width"]),
        height: num(&v["height"]),
        audio_range: AudioRange::parse(&v["audioRange"]),
        background: tile(&v["backgroundType"], &v["backgroundData"]),
        thumbnail: v["thumbnails"]["large"]
            .as_str()
            .or(v["thumbnails"]["small"].as_str())
            .map(String::from),
        privacy: v["privacySettings"]["type"]
            .as_str()
            .unwrap_or("open")
            .to_string(),
        fog: v["features"]["fog"].as_bool().unwrap_or(false),
        restricted: v["disableMemberEditing"].as_bool().unwrap_or(false),
    })
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawWall {
    id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    img_width: Option<f64>,
    img_height: Option<f64>,
    texture_url: String,
    orientation: Value,
    behavior: Value,
}

fn parse_zone(id: &str, v: &Value) -> Option<ZoneShape> {
    let (zx, zy) = (num(&v["x"]), num(&v["y"]));
    let walls = v["wallSegments"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|w| serde_json::from_value::<RawWall>(w.clone()).ok())
                .map(|w| Wall {
                    id: w.id,
                    x: zx + w.x,
                    y: zy + w.y,
                    width: w.img_width.unwrap_or(w.width),
                    height: w.img_height.unwrap_or(w.height),
                    texture_url: w.texture_url,
                    corner: w.orientation.as_str() == Some("corner"),
                    door: w.behavior["type"].as_str() == Some("door"),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ZoneShape {
        id: v["id"].as_str().unwrap_or(id).to_string(),
        name: v["displayName"].as_str().unwrap_or_default().to_string(),
        kind: v["type"].as_str().unwrap_or_default().to_string(),
        x: zx,
        y: zy,
        width: num(&v["width"]),
        height: num(&v["height"]),
        open: v["status"].as_str() != Some("closed"),
        mute_on_enter: v["muteOnEnter"].as_bool().unwrap_or(false),
        background: tile(&v["backgroundType"], &v["backgroundData"]),
        walls,
        editor_ids: v["editorIds"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(|e| e.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn parse_furniture(v: &Value) -> Option<Furniture> {
    let image_url = v["imageUrl"].as_str()?.to_string();
    let (width, height) = (num(&v["width"]), num(&v["height"]));
    Some(Furniture {
        id: v["id"].as_str()?.to_string(),
        title: v["title"].as_str().unwrap_or_default().to_string(),
        x: num(&v["x"]),
        y: num(&v["y"]),
        width,
        height,
        img_width: v["imgWidth"].as_f64().unwrap_or(width),
        img_height: v["imgHeight"].as_f64().unwrap_or(height),
        image_url,
        elevation: num(&v["elevation"]),
        behavior: v["behavior"]["type"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        text: v["behavior"]["data"]["text"].as_str().map(String::from),
        zone_id: v["zoneId"].as_str().map(String::from),
        stock_furniture_id: v["stockFurnitureId"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        rotation: v["rotation"].as_i64().unwrap_or(0),
        allowed_rotations: v["allowedRotations"]
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default(),
        data: v["behavior"]["data"].clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::ServerOp;
    use serde_json::json;

    fn entities(frame: Value) -> Vec<Entity> {
        match ServerOp::parse(&json!({"op": "entities", "data": frame}).to_string()).unwrap() {
            ServerOp::Entities(list) => list,
            other => panic!("expected entities, got {other:?}"),
        }
    }

    #[test]
    fn builds_floor_from_web_frames() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"uid": "s1", "rooms": [{
            "id": "f1", "displayName": "Office", "width": 5600, "height": 4000, "audioRange": 400,
            "backgroundType": "singleTile",
            "backgroundData": {"width": 800, "height": 800, "tileUrl": "https://a/tile.png"}
        }]}));
        map.apply_zones(&json!({"created": {"z1": {
            "id": "z1", "x": 100, "y": 200, "width": 600, "height": 400, "status": "open",
            "displayName": "Rose Office", "type": "office", "muteOnEnter": true,
            "wallSegments": [{"id": "w1", "x": 0, "y": 120, "width": 40, "height": 280,
                "textureUrl": "https://a/w.png", "orientation": "corner", "behavior": {"type": "none"}}]
        }}}));
        map.set_furniture(&json!({"furniture": [{
            "id": "d1", "title": "Desk", "x": 300, "y": 400, "width": 200, "height": 440,
            "imgWidth": 520, "imgHeight": 520, "elevation": 5,
            "imageUrl": "https://a/desk/90.png", "behavior": {"type": "none"}, "zoneId": "z1"
        }]}));
        assert!(map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "x": 300, "y": 300, "zoneId": "z1",
             "roomName": "f1", "name": "Me", "userStatus": {"availability": "available"}},
            {"id": "amy", "type": "user", "x": 350, "y": 320, "zoneId": "z1", "roomName": "f1", "name": "Amy"},
            {"id": "bob", "type": "user", "x": 3000, "y": 3000, "roomName": "f1", "name": "Bob"}
        ]))));

        assert_eq!(map.current_floor().unwrap().name, "Office");
        assert_eq!(
            map.current_floor()
                .unwrap()
                .background
                .as_ref()
                .unwrap()
                .width,
            800.0
        );
        let zone = &map.zones["z1"];
        assert_eq!((zone.walls[0].x, zone.walls[0].y), (100.0, 320.0));
        assert!(zone.walls[0].corner);
        assert!(zone.mute_on_enter);
        assert_eq!(map.zone_at(150.0, 250.0).unwrap().name, "Rose Office");
        assert_eq!(
            map.furniture[0].depth(4000.0),
            (4000.0 * 5.0 + 400.0 + 220.0)
        );
        let heard: Vec<&str> = map.in_earshot().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(heard, vec!["amy"]);
        assert_eq!(map.avatar_at(352.0, 318.0, 40.0).unwrap().name, "Amy");
    }

    #[test]
    fn a_room_range_floor_carries_voices_everywhere_outside_rooms() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"rooms": [{"id": "f1", "audioRange": "room"}]}));
        assert_eq!(map.floors[0].audio_range, Some(AudioRange::Floor));
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "x": 0, "y": 0, "roomName": "f1"},
            {"id": "far", "type": "user", "x": 5000, "y": 3000, "roomName": "f1",
             "soundEnabled": false, "networkThreshold": "very-low"},
            {"id": "inside", "type": "user", "x": 10, "y": 10, "roomName": "f1", "zoneId": "z1"}
        ])));
        let heard: Vec<&str> = map.in_earshot().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(heard, vec!["far"]);
        let far = &map.avatars["far"];
        assert!(far.deafened);
        assert_eq!(far.network, Some(crate::call::NetworkQuality::VeryLow));
        map.apply_entities(&entities(json!([
            {"id": "far", "soundEnabled": true, "networkThreshold": "good"}
        ])));
        assert!(!map.avatars["far"].deafened);
        assert_eq!(map.avatars["far"].network, None);
    }

    #[test]
    fn merges_position_frames_and_deletions() {
        let mut map = FloorMap::default();
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "x": 0, "y": 0, "roomName": "f1", "name": "Me"},
            {"id": "amy", "type": "user", "x": 10, "y": 10, "roomName": "f1", "name": "Amy", "zoneId": "z1"}
        ])));
        assert!(map.apply_entities(&entities(json!([{"id": "amy", "x": 50, "y": 60}]))));
        let amy = &map.avatars["amy"];
        assert_eq!((amy.x, amy.y, amy.name.as_str()), (50.0, 60.0, "Amy"));
        assert_eq!(
            amy.zone_id.as_deref(),
            Some("z1"),
            "a bare position keeps the zone"
        );
        assert!(!map.apply_entities(&entities(json!([{"id": "amy", "x": 50, "y": 60}]))));
        map.apply_entities(&entities(json!([{"id": "amy", "isDeleted": true}])));
        assert!(!map.avatars.contains_key("amy"));
        map.apply_zones(&json!({"created": {"z1": {"id": "z1", "width": 10, "height": 10}}}));
        map.apply_zones(&json!({"deleted": {"z1": true}}));
        assert!(map.zones.is_empty());
    }

    #[test]
    fn enters_at_the_home_spot_or_the_first_floor() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"rooms": [{"id": "f1"}, {"id": "f2"}],
            "spawnHomes": {"u1": {"roomId": "f2", "x": 10, "y": 20}, "u2": {"roomId": "gone", "x": 1, "y": 1}}}));
        assert_eq!(
            map.entry_point("u1"),
            Some(("f2".into(), Some((10.0, 20.0))))
        );
        assert_eq!(
            map.entry_point("u2"),
            Some(("f1".into(), None)),
            "a home on a deleted floor"
        );
        assert_eq!(map.entry_point("nobody"), Some(("f1".into(), None)));
    }

    #[test]
    fn finds_doors_and_follows() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"rooms": [
            {"id": "f1", "privacySettings": {"type": "open"}},
            {"id": "f2", "privacySettings": {"type": "password"}},
            {"id": "f3"}
        ]}));
        assert!(!map.floors[0].needs_password());
        assert!(map.floors[1].needs_password());
        assert_eq!(map.floors[2].privacy, "open");
        map.apply_zones(&json!({"created": {"z1": {
            "id": "z1", "x": 100, "y": 100, "width": 400, "height": 300, "status": "closed",
            "wallSegments": [
                {"id": "w0", "x": 0, "y": 0, "width": 40, "height": 40, "behavior": {"type": "none"}},
                {"id": "w1", "x": 200, "y": 300, "width": 80, "height": 40, "behavior": {"type": "door"}}
            ]
        }}}));
        let (zone, door) = map.door_at(310.0, 395.0).unwrap();
        assert_eq!(
            (zone.id.as_str(), door.id.as_str(), zone.open),
            ("z1", "w1", false)
        );
        assert!(
            map.door_at(100.0, 100.0).is_none(),
            "a plain wall is no door"
        );
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "roomName": "f1", "zoneId": "z1", "name": "Me"},
            {"id": "amy", "type": "user", "roomName": "f1", "name": "Amy", "followingUserId": "me"},
            {"id": "bob", "type": "user", "roomName": "f1", "name": "Bob"}
        ])));
        assert_eq!(map.my_door().unwrap().1.id, "w1");
        let followers: Vec<&str> = map.followers().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(followers, vec!["amy"]);
        map.apply_entities(&entities(json!([{"id": "me", "followingUserId": "bob"}])));
        assert_eq!(map.following().unwrap().name, "Bob");
        map.apply_entities(&entities(json!([{"id": "amy", "x": 5, "y": 5}])));
        assert_eq!(
            map.followers().len(),
            1,
            "a position frame keeps the follow"
        );
        map.apply_entities(&entities(json!([
            {"id": "amy", "followingUserId": null},
            {"id": "me", "followingUserId": null}
        ])));
        assert!(map.followers().is_empty());
        assert!(map.following().is_none());
    }

    #[test]
    fn a_null_timestamp_lowers_the_hand_and_a_null_emoji_clears_it() {
        let mut map = FloorMap::default();
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "roomName": "f1", "name": "Me",
             "handRaisedTimestamp": 1764600000000.0_f64, "emoji": "👋"}
        ])));
        assert!(map.me().unwrap().hand_raised);
        map.apply_entities(&entities(json!([{"id": "me", "x": 5, "y": 5}])));
        assert!(
            map.me().unwrap().hand_raised,
            "a frame without the field keeps it"
        );
        map.apply_entities(&entities(json!([
            {"id": "me", "handRaisedTimestamp": null, "emoji": null}
        ])));
        let me = map.me().unwrap();
        assert!(!me.hand_raised, "null lowers the hand");
        assert_eq!(me.emoji, None);
        map.apply_entities(&entities(json!([{"id": "me", "handRaisedTimestamp": 1.0}])));
        map.apply_entities(&entities(json!([{"id": "me", "handRaisedTimestamp": 0}])));
        assert!(!map.me().unwrap().hand_raised, "0 lowers it too");
    }

    #[test]
    fn drinks_fill_empty_and_go() {
        let mut map = FloorMap::default();
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "drink": {"type": "coffee", "remaining": 1}}
        ])));
        let drink = |m: &FloorMap| m.me().unwrap().drink.clone();
        assert_eq!(
            drink(&map),
            Some(Drink {
                kind: "coffee".into(),
                remaining: 1.0
            })
        );
        map.apply_entities(&entities(json!([{"id": "me", "x": 5, "y": 5}])));
        assert!(drink(&map).is_some(), "a frame without the field keeps it");
        map.apply_entities(&entities(json!([
            {"id": "me", "drink": {"type": "coffee", "remaining": 0.4}}
        ])));
        assert_eq!(drink(&map).unwrap().remaining, 0.4);
        map.apply_entities(&entities(json!([{"id": "me", "drink": null}])));
        assert_eq!(drink(&map), None);
        for odd in [json!("beer"), json!({"remaining": 1}), json!({"type": ""})] {
            assert_eq!(Drink::parse(&odd), None, "{odd}");
        }
        assert_eq!(
            Drink::parse(&json!({"type": "pepperoniPizza", "remaining": 7})),
            Some(Drink {
                kind: "pepperoniPizza".into(),
                remaining: 1.0
            }),
            "out of range is clamped, and no remaining is full"
        );
    }

    #[test]
    fn fog_follows_where_i_am() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"rooms": [
            {"id": "f1", "width": 1000, "height": 800, "audioRange": 300, "features": {"fog": true}},
            {"id": "f2", "width": 1000, "height": 800, "audioRange": "room", "features": {"fog": true}},
            {"id": "f3", "width": 1000, "height": 800, "features": {"fog": false}}
        ]}));
        map.apply_zones(&json!({"created": {"z1": {
            "id": "z1", "x": 800, "y": 0, "width": 400, "height": 400, "muteOnEnter": true,
            "editorIds": ["u1"]
        }}}));
        assert!(map.zones["z1"].mute_on_enter);
        assert_eq!(map.zones["z1"].editor_ids, vec!["u1".to_string()]);
        let me = |floor: &str, zone: Option<&str>| {
            entities(
                json!([{"id": "me", "type": "user", "self": true, "x": 100, "y": 120,
                "roomName": floor, "zoneId": zone}]),
            )
        };
        map.apply_entities(&me("f1", None));
        assert_eq!(
            map.fog(None),
            Fog::Earshot {
                x: 100.0,
                y: 120.0,
                r: 300.0
            }
        );
        assert_eq!(
            map.fog(Some((90.0, 110.0))),
            Fog::Earshot {
                x: 90.0,
                y: 110.0,
                r: 300.0
            },
            "the circle follows the drawn avatar"
        );
        map.apply_entities(&me("f1", Some("z1")));
        assert_eq!(
            map.fog(None),
            Fog::OutsideRoom {
                x: 800.0,
                y: 0.0,
                w: 200.0,
                h: 400.0
            },
            "cut at the Floor's edge"
        );
        map.apply_entities(&me("f2", None));
        assert_eq!(map.fog(None), Fog::Rooms);
        map.apply_entities(&me("f3", None));
        assert_eq!(map.fog(None), Fog::Clear);
    }

    #[test]
    fn finds_furniture_under_a_point() {
        let mut map = FloorMap::default();
        map.set_config(&json!({"rooms": [{"id": "f1", "width": 1000, "height": 1000}]}));
        map.apply_entities(&entities(
            json!([{"id": "me", "type": "user", "self": true, "roomName": "f1"}]),
        ));
        map.set_furniture(&json!({"furniture": [
            {"id": "rug", "x": 100, "y": 100, "width": 300, "height": 300, "imgWidth": 300,
             "imgHeight": 300, "elevation": 0, "imageUrl": "u", "behavior": {"type": "none"},
             "stockFurnitureId": "s-rug", "rotation": 90, "allowedRotations": [0, 90]},
            {"id": "note", "x": 120, "y": 110, "width": 40, "height": 40, "imgWidth": 60,
             "imgHeight": 60, "elevation": 3, "imageUrl": "u",
             "behavior": {"type": "stickyNote", "data": {"text": "Hi"}}},
            {"id": "kiosk", "x": 400, "y": 400, "width": 40, "height": 40, "imageUrl": "u",
             "behavior": {"type": "kiosk", "data": {"tutorial": "chat"}}}
        ]}));
        assert_eq!(map.furniture_at(120.0, 110.0, false).unwrap().id, "note");
        assert_eq!(map.furniture_at(0.0, 0.0, false).unwrap().id, "rug");
        let rug = map.furniture_by_id("rug").unwrap();
        assert_eq!(
            (rug.rotation, rug.allowed_rotations.as_slice()),
            (90, &[0, 90][..])
        );
        assert_eq!(rug.stock_furniture_id, "s-rug");
        assert_eq!(map.furniture_by_id("note").unwrap().data["text"], "Hi");
        assert!(
            map.furniture_at(400.0, 400.0, false).is_none(),
            "kiosks are for hosts"
        );
        assert_eq!(map.furniture_at(400.0, 400.0, true).unwrap().id, "kiosk");
    }

    #[test]
    fn people_on_other_floors_are_not_drawn() {
        let mut map = FloorMap::default();
        map.apply_entities(&entities(json!([
            {"id": "me", "type": "user", "self": true, "roomName": "f1"},
            {"id": "far", "type": "user", "roomName": "f2"}
        ])));
        let here: Vec<&str> = map.avatars_here().map(|a| a.id.as_str()).collect();
        assert_eq!(here, vec!["me"]);
    }

    #[test]
    fn a_picture_frame_shows_its_picture_inside_the_frame() {
        let frame = |data: Value| Furniture {
            behavior: "pictureFrame".into(),
            image_url: "https://a/frame.png".into(),
            width: 200.0,
            height: 120.0,
            data,
            ..Furniture::default()
        };
        let f = frame(serde_json::json!({"imageUrl": "https://a/logo.png", "left": 20, "top": 16}));
        assert_eq!(
            f.framed_picture(),
            Some(("https://a/logo.png", 180.0, 104.0))
        );
        let f = frame(serde_json::json!({"imageUrl": "https://a/logo.png"}));
        assert_eq!(
            f.framed_picture(),
            Some(("https://a/logo.png", 200.0, 120.0))
        );
        assert_eq!(
            frame(serde_json::json!({"imageUrl": "https://a/frame.png"})).framed_picture(),
            None
        );
        let f = frame(serde_json::json!({"imageUrl": " https://a/logo.png ", "left": -50}));
        assert_eq!(
            f.framed_picture(),
            Some(("https://a/logo.png", 200.0, 120.0)),
            "trimmed, and never larger than the frame"
        );
        let f = frame(serde_json::json!({"imageUrl": "https://a/logo.png", "left": 200}));
        assert_eq!(f.framed_picture(), None, "no room inside the frame");
        for url in ["file:///x.png", "http://a/logo.png"] {
            assert_eq!(
                frame(serde_json::json!({"imageUrl": url})).framed_picture(),
                None,
                "{url}: Kumo fetches only https"
            );
        }
        assert_eq!(frame(Value::Null).framed_picture(), None);
        let mut image = frame(serde_json::json!({"imageUrl": "https://a/logo.png"}));
        image.behavior = "customImage".into();
        assert_eq!(
            image.framed_picture(),
            None,
            "only frames draw a second picture"
        );
    }
}
