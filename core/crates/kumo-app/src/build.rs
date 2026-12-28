//! Build mode (the roadmap's D4 "Floor editing") and interactive furniture (D2). The wire
//! formats live in `kumo_core::space::{build, furniture}`; this is the app's state around
//! them: the catalog panel, the tool in hand, the selection, undo and redo, and the panel that
//! shows a picture, a note or a link from furniture.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use iced::{Point, Size, Task, Vector};
use kumo_core::ClientOp;
use kumo_core::space::build::{
    self, Edit, EditHistory, Entry, FurnitureRequest, StockBackground, StockFurniture, StockWall,
    StockZone, VariantGroup, ZoneRequest,
};
use kumo_core::space::furniture::{self, Interaction, SoundSettings};
use kumo_core::ws::FurnitureRef;

use crate::app::{App, Main, Message, Screen};
use crate::images::{Key, Shape};

/// Catalog thumbnails are kept at this size.
pub const THUMB: u32 = 96;
/// A picture from furniture is shown at most this big.
pub const PICTURE: Shape = Shape::Fit { w: 640, h: 480 };
/// A section shows this many tiles until "Show all" (iced lays out every tile on each view).
pub const FIRST_TILES: usize = 24;
/// A search shows at most this many.
pub const MAX_TILES: usize = 120;
/// The search offers this many words while you type.
const SUGGESTIONS: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct Catalogs {
    pub furniture: Vec<StockFurniture>,
    pub groups: Vec<VariantGroup>,
    pub zones: Vec<StockZone>,
    pub walls: Vec<StockWall>,
    pub floorings: Vec<StockBackground>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Furniture,
    Rooms,
}

/// A folding part of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// Kumo's own: what you placed lately.
    Recent,
    /// "Latest Arrivals": closed until opened, as in the web client.
    Latest,
    /// A catalog category (`seating`, …).
    Category(&'static str),
    Floorings,
    Rooms,
    Walls,
}

impl Section {
    /// Latest Arrivals starts closed as in the web client; of the categories only the first
    /// is open, to keep the panel small.
    fn open_by_default(self) -> bool {
        match self {
            Section::Latest => false,
            Section::Category(c) => c == build::CATEGORIES[0].0,
            _ => true,
        }
    }
}

/// What a click on the Floor does in build mode.
#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    /// Places a catalog item at this rotation.
    Place { stock: String, rotation: i64 },
    /// Adds a room from a template, turned to `orientation`.
    Room { template: String, orientation: i64 },
    /// Puts a catalog wall or Door on the wall segment clicked.
    Wall { stock: String },
    /// Lays a flooring in the room clicked (or, outside rooms, on the Floor).
    Flooring { stock: String },
}

/// A furniture change drawn before the server has it.
#[derive(Debug, Clone)]
pub struct Local {
    pub n: u64,
    pub req: FurnitureRequest,
    pub sent: web_time::Instant,
    /// The REST call answered; the WebSocket echo may still be on its way.
    pub answered: bool,
    /// A snapshot already showed it (the echo may come before the answer).
    pub seen: bool,
}

/// The keys of an update that change how the item is drawn, as [`shows`] compares them.
/// Each `Edit` constructor sets one disjoint set of them, so a newer change either covers an
/// older one of the same item or leaves it alone ([`Build::track`]).
const DRAWN: [&str; 5] = ["x", "y", "elevation", "rotation", "stockFurnitureId"];

fn drawn_keys(req: &FurnitureRequest) -> Vec<&'static str> {
    match req {
        FurnitureRequest::Update { body, .. } => {
            DRAWN.into_iter().filter(|k| !body[*k].is_null()).collect()
        }
        _ => Vec::new(),
    }
}

fn item_of(req: &FurnitureRequest) -> Option<&str> {
    match req {
        FurnitureRequest::Update { id, .. } => Some(id),
        _ => None,
    }
}

/// After this, a change is dropped even with no echo seen (a request that hangs, an echo
/// that differs), so the item cannot stay pinned.
const LOCAL_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// The room settings form.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ZoneForm {
    pub name: String,
    pub kind: String,
    pub mute_on_enter: bool,
    pub delete_furniture: bool,
}

#[derive(Default)]
pub struct Build {
    pub on: bool,
    pub tab: Tab,
    pub catalogs: Option<Catalogs>,
    pub furniture: Arc<Vec<StockFurniture>>,
    pub groups: Arc<Vec<VariantGroup>>,
    pub templates: Arc<Vec<StockZone>>,
    pub loading: bool,
    pub error: Option<String>,
    pub chips: Vec<String>,
    pub query: String,
    pub tool: Option<Tool>,
    /// The furniture item picked on the map.
    pub selected: Option<String>,
    pub selected_zone: Option<String>,
    pub form: ZoneForm,
    pub history: EditHistory,
    /// Requests on their way.
    pub pending: usize,
    /// A sound effect's settings window (a right-click on it): its id and the settings as
    /// chosen so far.
    pub sound: Option<(String, SoundSettings)>,
    /// Sections opened or closed against their default.
    pub toggled: HashSet<Section>,
    /// The colour chosen on a catalog tile, by variant group.
    pub variant: HashMap<String, String>,
    /// A colour dot under the pointer on a tile: its group and item, previewed on the tile.
    pub tile_hover: Option<(String, String)>,
    /// The Customize menu is open.
    pub menu: bool,
    /// The furniture whose buttons show on the map (under the pointer).
    pub hovered: Option<String>,
    /// Sections showing all their tiles.
    pub all: HashSet<Section>,
    /// Catalog ids to their place in `furniture`.
    pub index: HashMap<String, usize>,
    /// Changes drawn before the server has them, laid again over every snapshot of the
    /// office (which would otherwise put the item back) until the server's echo shows them.
    pub local: Vec<Local>,
    next_local: u64,
    /// The catalog's sections and its group ids, built once per catalog.
    sections: HashMap<&'static str, Vec<Entry>>,
    group_index: HashMap<String, usize>,
    /// For screenshots (`KUMO_DEMO_SHOW=…,ghost` / `menu`): a pointer where there is none, in
    /// world pixels, and the furniture whose buttons show.
    pub demo_at: Option<(f32, f32)>,
    pub demo_menu: Option<String>,
}

impl Build {
    pub fn is_open(&self, s: Section) -> bool {
        s.open_by_default() != self.toggled.contains(&s)
    }

    pub fn stock(&self, id: &str) -> Option<&StockFurniture> {
        self.index.get(id).and_then(|i| self.furniture.get(*i))
    }

    pub fn set_catalog(&mut self, c: &Catalogs) {
        self.furniture = Arc::new(c.furniture.clone());
        self.groups = Arc::new(c.groups.clone());
        self.templates = Arc::new(c.zones.clone());
        self.index = c
            .furniture
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.clone(), i))
            .collect();
        self.group_index = c
            .groups
            .iter()
            .enumerate()
            .map(|(i, g)| (g.id.clone(), i))
            .collect();
        self.sections = build::CATEGORIES
            .iter()
            .map(|(k, _)| (*k, build::section(&c.furniture, &c.groups, k)))
            .collect();
    }

    /// Lays the changes still on their way over a fresh snapshot of the Floor, after
    /// dropping those the snapshot already shows (answered) or that are too old.
    pub fn reapply(&mut self, map: &mut kumo_core::space::FloorMap) {
        let now = web_time::Instant::now();
        for l in &mut self.local {
            l.seen |= shows(map, &l.req);
        }
        self.local
            .retain(|l| now.duration_since(l.sent) < LOCAL_FOR && !(l.answered && l.seen));
        for l in &self.local {
            if let FurnitureRequest::Update { id, .. } = &l.req
                && map.furniture_by_id(id).is_some()
            {
                build::apply_local(map, &self.furniture, &l.req, "");
            }
        }
    }

    /// Keeps an update drawn until the server shows it, and answers its number; `None` for a
    /// request that changes nothing drawn (sound settings). An older change of the same item
    /// that this one fully covers goes: a snapshot holding both echoes at once would never
    /// show the older one, and laying it over later snapshots would put the item back.
    pub fn track(&mut self, req: &FurnitureRequest) -> Option<u64> {
        let keys = drawn_keys(req);
        if keys.is_empty() {
            return None;
        }
        let item = item_of(req);
        self.local.retain(|l| {
            item_of(&l.req) != item || !drawn_keys(&l.req).iter().all(|k| keys.contains(k))
        });
        let n = self.next_local;
        self.next_local += 1;
        self.local.push(Local {
            n,
            req: req.clone(),
            sent: web_time::Instant::now(),
            answered: false,
            seen: false,
        });
        Some(n)
    }

    /// The server answered request `n`: dropped when it failed or a snapshot already showed
    /// it, else kept until its echo.
    pub fn answered(&mut self, n: Option<u64>, ok: bool) {
        self.local.retain(|l| Some(l.n) != n || (ok && !l.seen));
        for l in self.local.iter_mut().filter(|l| Some(l.n) == n) {
            l.answered = true;
        }
    }

    pub fn shown(&self, s: Section) -> usize {
        if self.all.contains(&s) {
            usize::MAX
        } else {
            FIRST_TILES
        }
    }

    pub fn group_of(&self, stock: &StockFurniture) -> Option<&VariantGroup> {
        let g = &self.groups[*self.group_index.get(stock.variant_group.as_deref()?)?];
        g.has(&stock.id).then_some(g)
    }

    /// The item a group's tile stands for: the colour chosen on it, else its first.
    pub fn tile_stock(&self, group: &VariantGroup) -> Option<&StockFurniture> {
        self.variant
            .get(&group.id)
            .and_then(|id| self.stock(id))
            .or_else(|| group.variants.iter().find_map(|v| self.stock(&v.stock_id)))
    }

    pub fn search_words(&self) -> Vec<String> {
        let mut words = self.chips.clone();
        if !self.query.trim().is_empty() {
            words.push(self.query.trim().to_string());
        }
        words
    }

    pub fn searching(&self) -> bool {
        !self.chips.is_empty() || !self.query.trim().is_empty()
    }

    /// What the search finds, item by item (colours too), A to Z.
    pub fn found(&self) -> Vec<&StockFurniture> {
        let words = self.search_words();
        let mut out: Vec<&StockFurniture> = self
            .furniture
            .iter()
            .filter(|s| s.matches(&words))
            .collect();
        out.sort_by_key(|s| s.title.to_lowercase());
        out
    }

    pub fn suggestions(&self) -> Vec<String> {
        build::suggestions(&self.furniture, &self.chips, &self.query, SUGGESTIONS)
    }

    pub fn section(&self, category: &str) -> &[Entry] {
        self.sections.get(category).map_or(&[], Vec::as_slice)
    }

    pub fn latest(&self) -> Vec<&StockFurniture> {
        build::latest(&self.furniture, now_secs())
            .into_iter()
            .map(|i| &self.furniture[i])
            .collect()
    }

    /// The sprite in hand and its footprint, for the preview under the cursor.
    pub fn ghost(&self) -> Option<crate::ui::map::Ghost> {
        match self.tool.as_ref()? {
            Tool::Place { stock, rotation } => {
                let img = self.stock(stock)?.image(*rotation)?;
                Some(crate::ui::map::Ghost::Sprite {
                    url: img.url.clone(),
                    width: img.width,
                    height: img.height,
                    foot: (img.foot_width, img.foot_height),
                })
            }
            Tool::Room {
                template,
                orientation,
            } => {
                let t = self.templates.iter().find(|t| t.id == *template)?;
                let (w, h) = t.size(*orientation);
                Some(crate::ui::map::Ghost::Room {
                    width: w,
                    height: h,
                    image: t.images.get(orientation).cloned(),
                })
            }
            Tool::Flooring { stock } => {
                let f = self.flooring(stock)?;
                Some(crate::ui::map::Ghost::Flooring {
                    thumbnail: f.thumbnail_url.clone(),
                    tile: kumo_core::space::Tile {
                        url: f.tile_url.clone(),
                        width: f.tile_width,
                        height: f.tile_height,
                    },
                    none: f.id == build::NO_FLOORING,
                })
            }
            Tool::Wall { .. } => None,
        }
    }

    pub fn flooring(&self, id: &str) -> Option<&StockBackground> {
        self.catalogs
            .as_ref()?
            .floorings
            .iter()
            .find(|f| f.id == id)
    }

    /// Pictures to load: the panel's thumbnails (open sections only), the preview in hand,
    /// and the colours of the furniture under the pointer (previewed on it).
    pub fn wanted_images(&self, recent: &[String], map: &kumo_core::space::FloorMap) -> Vec<Key> {
        if !self.on {
            return Vec::new();
        }
        let key = |url: &str| Key {
            url: url.to_string(),
            shape: thumb(),
        };
        let mut keys: Vec<Key> = Vec::new();
        match self.tab {
            Tab::Furniture => {
                let mut urls: Vec<&str> = Vec::new();
                if self.searching() {
                    urls.extend(
                        self.found()
                            .iter()
                            .take(MAX_TILES)
                            .map(|s| s.thumbnail_url.as_str()),
                    );
                } else {
                    if self.is_open(Section::Recent) {
                        urls.extend(
                            recent
                                .iter()
                                .take(self.shown(Section::Recent))
                                .filter_map(|id| self.stock(id))
                                .map(|s| s.thumbnail_url.as_str()),
                        );
                    }
                    if self.is_open(Section::Latest) {
                        urls.extend(
                            self.latest()
                                .iter()
                                .take(self.shown(Section::Latest))
                                .map(|s| s.thumbnail_url.as_str()),
                        );
                    }
                    for (category, _) in build::CATEGORIES {
                        let s = Section::Category(category);
                        if !self.is_open(s) {
                            continue;
                        }
                        for &e in self.section(category).iter().take(self.shown(s)) {
                            match e {
                                Entry::Item(i) => urls.push(&self.furniture[i].thumbnail_url),
                                Entry::Group(i) => {
                                    if let Some(s) = self.tile_stock(&self.groups[i]) {
                                        urls.push(&s.thumbnail_url);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some((_, stock)) = &self.tile_hover
                    && let Some(s) = self.stock(stock)
                {
                    urls.push(&s.thumbnail_url);
                }
                keys.extend(urls.into_iter().map(key));
            }
            Tab::Rooms => {
                if let Some(c) = &self.catalogs {
                    if self.is_open(Section::Floorings) {
                        keys.extend(c.floorings.iter().map(|f| key(&f.thumbnail_url)));
                    }
                    if self.is_open(Section::Rooms) {
                        keys.extend(c.zones.iter().map(|z| key(&z.thumbnail_url)));
                    }
                    if self.is_open(Section::Walls) {
                        keys.extend(c.walls.iter().map(|w| key(&w.thumbnail_url)));
                    }
                }
            }
        }
        // The preview in hand, as the map draws it (and red, for where it cannot go).
        match self.ghost() {
            Some(crate::ui::map::Ghost::Sprite {
                url, width, height, ..
            }) => {
                keys.push(crate::ui::map::sprite_key(&url, width, height, false));
                keys.push(crate::ui::map::sprite_key(&url, width, height, true));
            }
            Some(crate::ui::map::Ghost::Room {
                width,
                height,
                image: Some(url),
            }) => {
                let (w, h) = crate::ui::map::room_picture(width, height);
                keys.push(crate::ui::map::sprite_key(&url, w, h, false));
            }
            Some(crate::ui::map::Ghost::Flooring {
                thumbnail, tile, ..
            }) => {
                let s = crate::ui::map::FLOORING_SWATCH;
                keys.push(crate::ui::map::sprite_key(&thumbnail, s, s, false));
                keys.push(crate::ui::map::sprite_key(
                    &tile.url,
                    tile.width,
                    tile.height,
                    false,
                ));
            }
            _ => {}
        }
        if let Some(f) = self
            .hovered
            .as_deref()
            .and_then(|id| map.furniture_by_id(id))
            && let Some(g) = self
                .stock(&f.stock_furniture_id)
                .and_then(|s| self.group_of(s))
        {
            for v in &g.variants {
                if let Some(img) = self.stock(&v.stock_id).and_then(|s| s.image(f.rotation)) {
                    keys.push(crate::ui::map::sprite_key(
                        &img.url, img.width, img.height, false,
                    ));
                }
            }
        }
        keys.retain(|k| !k.url.is_empty());
        keys
    }
}

/// The map already has what an update sets (only the keys in [`DRAWN`]).
fn shows(map: &kumo_core::space::FloorMap, req: &FurnitureRequest) -> bool {
    let FurnitureRequest::Update { id, body } = req else {
        return true;
    };
    let Some(f) = map.furniture_by_id(id) else {
        return true;
    };
    let num = |k: &str, v: f64| body[k].as_f64().is_none_or(|b| (b - v).abs() < 0.5);
    num("x", f.x)
        && num("y", f.y)
        && num("elevation", f.elevation)
        && body["rotation"].as_i64().is_none_or(|r| r == f.rotation)
        && body["stockFurnitureId"]
            .as_str()
            .is_none_or(|s| s == f.stock_furniture_id)
}

pub fn now_secs() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn thumb() -> Shape {
    Shape::Fit { w: THUMB, h: THUMB }
}

/// The furniture whose picture, text or link is showing; `pushed` when someone nearby opened
/// it for everyone (`openApp`).
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub id: String,
    pub pushed: bool,
}

/// A button on furniture under the pointer in build mode (the web client's hover menu).
#[derive(Debug, Clone, PartialEq)]
pub enum ItemAct {
    /// −1 counterclockwise, 1 clockwise.
    Rotate(i32),
    Raise,
    Lower,
    Clone,
    Delete,
    /// Its settings (a sound effect's).
    Settings,
    /// Another colour: this catalog item.
    Variant(String),
}

/// What happens on the map in build mode.
#[derive(Debug, Clone)]
pub enum MapAction {
    /// A click with a tool, or on nothing; with Shift (`keep`) the tool stays in hand.
    Click {
        at: Point,
        keep: bool,
    },
    SelectFurniture(Option<String>),
    SelectZone(Option<String>),
    MoveFurniture {
        id: String,
        to: Point,
    },
    MoveZone {
        id: String,
        by: Vector,
    },
    ResizeZone {
        id: String,
        size: Size,
    },
    Wall {
        zone: String,
        wall: String,
    },
    Item {
        id: String,
        act: ItemAct,
    },
    /// The furniture whose buttons show changed.
    Hover(Option<String>),
}

#[derive(Debug, Clone)]
pub enum Msg {
    Toggle,
    Tab(Tab),
    Loaded(Result<Catalogs, String>),
    Query(String),
    /// Enter in the search, or a word it offers: a chip.
    AddChip(String),
    RemoveChip(usize),
    Section(Section),
    ShowAll(Section),
    /// Loads the catalogs again after they failed.
    Retry,
    Pick(Tool),
    DropTool,
    /// Turns the item in hand, or the selected one (−1 left, 1 right).
    Rotate(i32),
    /// `R`: turns what is in hand (a piece of furniture or a room), else the selected item.
    RotateKey,
    Duplicate,
    Delete,
    /// The arrows on the selected item: world pixels.
    Nudge(f32, f32),
    Undo,
    Redo,
    Map(MapAction),
    /// A colour dot on a catalog tile: that group's tile shows this item.
    TileVariant(String, String),
    TileHover(Option<(String, String)>),
    /// The Customize menu.
    Menu,
    Snap(bool),
    Grid(bool),
    MoveWithRoom(bool),
    /// The panel goes to the other side of the map.
    Side,
    /// A furniture request came back: the edit to keep (with the id of a new item), or the
    /// id an undo or redo gave back to a recreated item.
    Done(Done, Result<Option<String>, String>),
    ZoneDone(Result<(), String>),
    ZoneName(String),
    ZoneKind(String),
    ZoneMute(bool),
    ZoneDeleteFurniture(bool),
    SaveZone,
    DeleteZone,
    /// Interactive furniture: a click on it in the Office.
    Interact(String),
    /// "Open for everyone nearby".
    Push(String),
    OpenLink(String),
    CloseShown,
    /// A right-click on a sound effect: its settings window, for those who may build.
    SoundSettings(String),
    SoundAction(String),
    SoundRange(String),
    SaveSound,
    CloseSound,
}

#[derive(Debug, Clone)]
pub enum Done {
    /// A new edit on this Floor: keep it once it worked (a placement learns its id). `local`:
    /// its entry in `Build::local`; `select`: select what it creates.
    New {
        floor: String,
        edit: Edit,
        local: Option<u64>,
        select: bool,
    },
    /// An undo (`true`) or redo of the item that had this id.
    History(String, bool),
}

impl From<Msg> for Message {
    fn from(m: Msg) -> Self {
        Message::Build(m)
    }
}

fn floor_of(m: &Main) -> Option<String> {
    m.office.map.current_floor_id().map(String::from)
}

/// What you may change on this Floor (the web client's rules, [`build::Editing`]).
pub fn editing(m: &Main) -> build::Editing<'_> {
    build::Editing {
        role: m.office.my_role(),
        uid: m.office.self_uid.as_deref(),
        roles: &m.office.roles,
        restricted: m.office.map.current_floor().is_some_and(|f| f.restricted),
    }
}

/// Rooms on this Floor you may not change, for the map to dim in build mode.
pub fn locked_rooms(m: &Main) -> Vec<iced::Rectangle> {
    let e = editing(m);
    if build::can_build(e.role) {
        return Vec::new();
    }
    m.office
        .map
        .zones
        .values()
        .filter(|z| !e.area(Some(z)))
        .map(|z| {
            iced::Rectangle::new(
                iced::Point::new(z.x as f32, z.y as f32),
                iced::Size::new(z.width as f32, z.height as f32),
            )
        })
        .collect()
}

fn stock_size(b: &Build, stock: &str, rotation: i64) -> (f64, f64) {
    b.stock(stock).map_or((0.0, 0.0), |s| s.footprint(rotation))
}

fn floor_size(m: &Main) -> Option<(f64, f64)> {
    m.office.map.current_floor().map(|f| (f.width, f.height))
}

fn inside(floor: Option<(f64, f64)>, p: Point) -> bool {
    floor.is_some_and(|(w, h)| {
        let (x, y) = (f64::from(p.x), f64::from(p.y));
        x >= 0.0 && y >= 0.0 && x <= w && y <= h
    })
}

const NOT_YOURS: &str = "Not your area";
const NOT_YOURS_WHY: &str = "Members change furniture in the common area and in rooms they edit; rooms and walls are for Floor managers.";

impl App {
    fn save_build_prefs(&mut self) {
        self.settings.save(&self.backend.data_dir);
    }

    pub fn update_build(&mut self, msg: Msg) -> Task<Message> {
        let backend = self.backend.clone();
        match &msg {
            Msg::Snap(v) => {
                self.settings.build.snap = *v;
                self.save_build_prefs();
                return Task::none();
            }
            Msg::Grid(v) => {
                self.settings.build.grid = *v;
                self.save_build_prefs();
                return Task::none();
            }
            Msg::MoveWithRoom(v) => {
                self.settings.build.move_with_room = *v;
                self.save_build_prefs();
                return Task::none();
            }
            Msg::Side => {
                self.settings.build.right = !self.settings.build.right;
                self.save_build_prefs();
                return Task::none();
            }
            Msg::Section(Section::Latest) if matches!(&self.screen, Screen::Main(m) if m.build.is_open(Section::Latest)) =>
            {
                // Closing "Latest Arrivals" marks what it shows as seen (no more NEW).
                self.settings.build.seen_new = now_secs();
                self.save_build_prefs();
            }
            _ => {}
        }
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let can_build = build::can_build(m.office.my_role());
        let can_customize = build::can_customize(m.office.my_role());
        // The selected item, if you may change it.
        let selected_ok = m
            .build
            .selected
            .as_deref()
            .and_then(|id| m.office.map.furniture_by_id(id))
            .is_none_or(|f| editing(m).furniture(&m.office.map, f, None));
        let b = &mut m.build;
        match msg {
            Msg::Rotate(_) | Msg::Duplicate | Msg::Delete | Msg::Nudge(..)
                if b.tool.is_none() && !selected_ok =>
            {
                self.toast(NOT_YOURS, NOT_YOURS_WHY);
                return Task::none();
            }
            Msg::Tab(Tab::Rooms) | Msg::SaveZone | Msg::DeleteZone if !can_build => {
                self.toast(NOT_YOURS, NOT_YOURS_WHY);
                return Task::none();
            }
            Msg::Toggle => {
                if !b.on && !can_customize {
                    self.toast(
                        "Customizing is for members",
                        "Guests cannot change the Floor.",
                    );
                    return Task::none();
                }
                b.on = !b.on;
                b.tool = None;
                b.selected = None;
                b.selected_zone = None;
                b.menu = false;
                b.hovered = None;
                if b.on && b.catalogs.is_none() && !b.loading {
                    b.loading = true;
                    b.error = None;
                    return Task::perform(backend.build_catalogs(), |r| Msg::Loaded(r).into());
                }
            }
            Msg::Tab(tab) => {
                b.tab = tab;
                b.tool = None;
                b.selected = None;
                b.selected_zone = None;
            }
            Msg::Loaded(r) => {
                b.loading = false;
                match r {
                    Ok(c) => {
                        b.set_catalog(&c);
                        b.catalogs = Some(c);
                    }
                    Err(e) => b.error = Some(e),
                }
            }
            Msg::Query(q) => b.query = q,
            Msg::AddChip(word) => {
                let word = word.trim().to_string();
                if !word.is_empty() && !b.chips.iter().any(|c| c.eq_ignore_ascii_case(&word)) {
                    b.chips.push(word);
                }
                b.query.clear();
            }
            Msg::RemoveChip(i) => {
                if i < b.chips.len() {
                    b.chips.remove(i);
                }
            }
            Msg::Section(s) => {
                if !b.toggled.remove(&s) {
                    b.toggled.insert(s);
                }
            }
            Msg::ShowAll(s) => {
                b.all.insert(s);
            }
            Msg::Retry => {
                if b.on && !b.loading {
                    b.loading = true;
                    b.error = None;
                    return Task::perform(backend.build_catalogs(), |r| Msg::Loaded(r).into());
                }
            }
            Msg::TileVariant(group, stock) => {
                let allowed = b.stock(&stock).map(|s| s.allowed_rotations.clone());
                if let Some(Tool::Place {
                    stock: held,
                    rotation,
                }) = &mut b.tool
                    && b.groups.iter().any(|g| g.id == group && g.has(held))
                {
                    *held = stock.clone();
                    if let Some(allowed) = allowed
                        && !allowed.contains(rotation)
                    {
                        *rotation = allowed.first().copied().unwrap_or(0);
                    }
                }
                b.variant.insert(group, stock);
            }
            Msg::TileHover(h) => b.tile_hover = h,
            Msg::Menu => b.menu = !b.menu,
            Msg::Snap(_) | Msg::Grid(_) | Msg::MoveWithRoom(_) | Msg::Side => {}
            Msg::Pick(tool) => {
                // The same tile again puts it back, whichever way it was turned.
                let same = match (&b.tool, &tool) {
                    (Some(Tool::Place { stock: a, .. }), Tool::Place { stock: c, .. }) => a == c,
                    (Some(Tool::Room { template: a, .. }), Tool::Room { template: c, .. }) => {
                        a == c
                    }
                    (held, _) => held.as_ref() == Some(&tool),
                };
                b.tool = (!same).then_some(tool);
                b.selected = None;
                b.menu = false;
            }
            Msg::DropTool => b.tool = None,
            Msg::RotateKey => match &mut b.tool {
                Some(Tool::Place { stock, rotation }) => {
                    let allowed = b
                        .index
                        .get(stock.as_str())
                        .map(|i| b.furniture[*i].allowed_rotations.clone())
                        .unwrap_or_default();
                    if allowed.len() < 2 {
                        self.toast("This Furniture cannot be rotated.", "");
                        return Task::none();
                    }
                    *rotation = build::next_rotation(&allowed, *rotation, 1);
                }
                Some(Tool::Room {
                    template,
                    orientation,
                }) => {
                    let list = b
                        .templates
                        .iter()
                        .find(|t| t.id == *template)
                        .map(|t| t.orientations())
                        .unwrap_or_default();
                    if list.len() < 2 {
                        self.toast("This Room cannot be rotated.", "");
                        return Task::none();
                    }
                    *orientation = build::next_rotation(&list, *orientation, 1);
                }
                Some(_) => {}
                None if b.selected.is_some() => {
                    if !selected_ok {
                        self.toast(NOT_YOURS, NOT_YOURS_WHY);
                        return Task::none();
                    }
                    return self.update_build(Msg::Rotate(1));
                }
                None => {}
            },
            Msg::Rotate(step) => {
                if let Some(Tool::Place { stock, rotation }) = &mut b.tool {
                    let allowed = b
                        .index
                        .get(stock.as_str())
                        .map(|i| b.furniture[*i].allowed_rotations.clone())
                        .unwrap_or_default();
                    *rotation = build::next_rotation(&allowed, *rotation, step);
                    return Task::none();
                }
                if let Some(Tool::Room {
                    template,
                    orientation,
                }) = &mut b.tool
                {
                    let list = b
                        .templates
                        .iter()
                        .find(|t| t.id == *template)
                        .map(|t| t.orientations())
                        .unwrap_or_default();
                    *orientation = build::next_rotation(&list, *orientation, step);
                    return Task::none();
                }
                if let Some(id) = b.selected.clone() {
                    return self.item_act(id, ItemAct::Rotate(step));
                }
            }
            Msg::Duplicate => {
                if let Some(id) = b.selected.clone() {
                    return self.act_on(id, ItemAct::Clone, true);
                }
            }
            Msg::Delete => {
                if let Some(id) = b.selected.take() {
                    return self.item_act(id, ItemAct::Delete);
                }
            }
            Msg::Nudge(dx, dy) => {
                let floor = floor_of(m);
                if let (Some(floor), Some(f)) = (
                    floor,
                    m.build
                        .selected
                        .as_deref()
                        .and_then(|id| m.office.map.furniture_by_id(id)),
                ) {
                    let to = (f.x + f64::from(dx), f.y + f64::from(dy));
                    if !inside(floor_size(m), Point::new(to.0 as f32, to.1 as f32)) {
                        return Task::none();
                    }
                    if !editing(m).furniture(&m.office.map, f, Some(to)) {
                        self.toast(NOT_YOURS, NOT_YOURS_WHY);
                        return Task::none();
                    }
                    let edit = Edit::moved(f, to.0, to.1);
                    return self.request_furniture(floor, edit);
                }
            }
            Msg::Undo | Msg::Redo => {
                let floor = floor_of(m);
                let b = &mut m.build;
                // One step at a time: the next one depends on the server's answer (new ids).
                if !b.on || b.pending > 0 {
                    return Task::none();
                }
                b.history.keep_for(floor.as_deref());
                let undo = matches!(msg, Msg::Undo);
                let step = if undo {
                    b.history.undo()
                } else {
                    b.history.redo()
                };
                if let (Some(floor), Some((id, req))) = (floor, step) {
                    b.selected = None;
                    // Every change is answered by now (`pending` is 0); one still waiting for
                    // its echo would be laid over the undo's.
                    b.local.clear();
                    return self.send_furniture(floor, req, Done::History(id, undo));
                }
            }
            Msg::Done(done, r) => {
                b.pending = b.pending.saturating_sub(1);
                match (done, r) {
                    (
                        Done::New {
                            floor,
                            mut edit,
                            local,
                            select,
                        },
                        Ok(new_id),
                    ) => {
                        b.answered(local, true);
                        if edit.action == build::EditAction::Create {
                            let Some(id) = new_id else {
                                return Task::none();
                            };
                            edit.furniture_id = id.clone();
                            if select {
                                b.selected = Some(id);
                            }
                            if let Some(stock) = edit.redo["stockFurnitureId"].as_str() {
                                self.settings.build.placed(stock);
                                self.settings.save(&self.backend.data_dir);
                            }
                        }
                        b.history.push(&floor, edit);
                    }
                    (Done::History(old, _), Ok(Some(new))) => b.history.renamed(&old, &new),
                    (Done::History(_, _), Ok(None)) => {}
                    (Done::History(_, undo), Err(e)) => {
                        b.history.step_failed(undo);
                        self.toast("Could not change the Floor", e);
                    }
                    (Done::New { local, edit, .. }, Err(e)) => {
                        b.answered(local, false);
                        self.toast("Could not change the Floor", e);
                        // Every update was drawn at once, tracked or not (sound settings).
                        if edit.action == build::EditAction::Update {
                            // Back to the server's word, through the usual snapshot.
                            return Task::done(Message::Backend(
                                crate::backend::Event::SpaceChanged,
                            ));
                        }
                    }
                }
            }
            Msg::ZoneDone(r) => {
                b.pending = b.pending.saturating_sub(1);
                if let Err(e) = r {
                    self.toast("Could not change the room", e);
                }
            }
            Msg::Map(action) => return self.build_map(action),
            Msg::ZoneName(s) => b.form.name = s,
            Msg::ZoneKind(s) => b.form.kind = s,
            Msg::ZoneMute(v) => b.form.mute_on_enter = v,
            Msg::ZoneDeleteFurniture(v) => b.form.delete_furniture = v,
            Msg::SaveZone => {
                let floor = floor_of(m);
                let b = &mut m.build;
                if let (Some(floor), Some(z)) = (
                    floor,
                    b.selected_zone
                        .as_deref()
                        .and_then(|id| m.office.map.zones.get(id)),
                ) {
                    if b.form.name.trim().is_empty() {
                        self.toast("A room needs a name", "");
                        return Task::none();
                    }
                    let req =
                        build::zone_settings(z, &b.form.name, &b.form.kind, b.form.mute_on_enter);
                    return self.request_zone(floor, req);
                }
            }
            Msg::DeleteZone => {
                let floor = floor_of(m);
                let b = &mut m.build;
                if let (Some(floor), Some(id)) = (floor, b.selected_zone.take()) {
                    let req = ZoneRequest::Delete {
                        id,
                        with_furniture: b.form.delete_furniture,
                    };
                    return self.request_zone(floor, req);
                }
            }
            Msg::Interact(id) => return self.interact(id),
            Msg::Push(id) => {
                if let Some(floor) = floor_of(m) {
                    backend.send(ClientOp::PushApp(FurnitureRef {
                        furniture_id: id,
                        room_id: floor,
                    }));
                    self.toast("Opened for everyone nearby", "");
                }
            }
            Msg::OpenLink(url) => {
                crate::web_link::open(&url);
            }
            Msg::CloseShown => m.shown = None,
            // The web client opens it for anyone and leaves the rest to the server; Kumo
            // keeps it to those who may edit the Floor.
            Msg::SoundSettings(id) if can_build => {
                b.sound = m
                    .office
                    .map
                    .furniture_by_id(&id)
                    .and_then(SoundSettings::of)
                    .map(|s| (id, s));
            }
            Msg::SoundSettings(_) => {}
            Msg::SoundAction(action) => {
                if let Some((_, s)) = &mut b.sound {
                    s.action = action;
                }
            }
            Msg::SoundRange(range) => {
                if let Some((_, s)) = &mut b.sound {
                    s.audio_range = range;
                }
            }
            Msg::CloseSound => b.sound = None,
            Msg::SaveSound => {
                let Some((id, s)) = b.sound.take() else {
                    return Task::none();
                };
                if let (Some(floor), Some(f)) = (floor_of(m), m.office.map.furniture_by_id(&id))
                    && SoundSettings::of(f).as_ref() != Some(&s)
                {
                    let edit = Edit::behavior(f, s.behavior(f));
                    return self.request_furniture(floor, edit);
                }
            }
        }
        Task::none()
    }

    /// A button on placed furniture (or its keyboard shortcut on the selected item).
    fn item_act(&mut self, id: String, act: ItemAct) -> Task<Message> {
        self.act_on(id, act, false)
    }

    /// `select_copy`: a duplicate made from the keyboard is selected, to move it next.
    fn act_on(&mut self, id: String, act: ItemAct, select_copy: bool) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let (Some(floor), Some(f)) = (floor_of(m), m.office.map.furniture_by_id(&id)) else {
            return Task::none();
        };
        if !editing(m).furniture(&m.office.map, f, None) {
            self.toast(NOT_YOURS, NOT_YOURS_WHY);
            return Task::none();
        }
        let edit = match act {
            ItemAct::Rotate(step) => {
                if f.allowed_rotations.len() < 2 {
                    self.toast("This Furniture cannot be rotated.", "");
                    return Task::none();
                }
                Edit::rotated(
                    f,
                    build::next_rotation(&f.allowed_rotations, f.rotation, step),
                )
            }
            ItemAct::Raise | ItemAct::Lower => {
                let by = if act == ItemAct::Raise { 1.0 } else { -1.0 };
                let to = (f.elevation + by).clamp(0.0, build::MAX_ELEVATION);
                if to == f.elevation {
                    return Task::none();
                }
                Edit::elevated(f, by)
            }
            ItemAct::Clone => {
                let at = (f.x + build::CLONE_OFFSET, f.y + build::CLONE_OFFSET);
                if !inside(floor_size(m), Point::new(at.0 as f32, at.1 as f32)) {
                    self.toast("Furniture cannot be added out of bounds", "");
                    return Task::none();
                }
                if !editing(m).furniture(&m.office.map, f, Some(at)) {
                    self.toast(NOT_YOURS, NOT_YOURS_WHY);
                    return Task::none();
                }
                let body = build::clone_body(f);
                return self.request_create(floor, body, select_copy);
            }
            ItemAct::Delete => {
                if m.build.selected.as_deref() == Some(id.as_str()) {
                    m.build.selected = None;
                }
                if m.build.hovered.as_deref() == Some(id.as_str()) {
                    m.build.hovered = None;
                }
                Edit::deleted(f)
            }
            ItemAct::Settings => return self.update_build(Msg::SoundSettings(id)),
            ItemAct::Variant(stock) => {
                if stock == f.stock_furniture_id {
                    return Task::none();
                }
                Edit::variant(f, &stock)
            }
        };
        self.request_furniture(floor, edit)
    }

    fn build_map(&mut self, action: MapAction) -> Task<Message> {
        let snap = self.settings.build.snap;
        let move_with_room = self.settings.build.move_with_room;
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(floor) = floor_of(m) else {
            return Task::none();
        };
        let can_build = build::can_build(m.office.my_role());
        let size = floor_size(m);
        let grid = |p: Point| {
            if snap {
                Point::new(
                    build::snap(f64::from(p.x), build::GRID) as f32,
                    build::snap(f64::from(p.y), build::GRID) as f32,
                )
            } else {
                p
            }
        };
        let action = match action {
            MapAction::Click { at, keep } if m.build.tool.is_some() => {
                let tool_snaps = matches!(m.build.tool, Some(Tool::Place { .. }));
                MapAction::Click {
                    at: if tool_snaps { grid(at) } else { at },
                    keep,
                }
            }
            MapAction::MoveFurniture { id, to } => MapAction::MoveFurniture { id, to: grid(to) },
            other => other,
        };
        if let MapAction::Click { at, .. } = &action
            && !inside(size, *at)
        {
            match &m.build.tool {
                Some(Tool::Place { .. }) => {
                    self.toast("Furniture cannot be added out of bounds", "");
                    return Task::none();
                }
                Some(Tool::Flooring { .. }) => {
                    self.toast("Flooring cannot be set out of bounds", "");
                    return Task::none();
                }
                _ => {}
            }
        }
        let allowed = match &action {
            MapAction::SelectZone(Some(_))
            | MapAction::MoveZone { .. }
            | MapAction::ResizeZone { .. }
            | MapAction::Wall { .. } => can_build,
            MapAction::SelectFurniture(Some(id)) => m
                .office
                .map
                .furniture_by_id(id)
                .is_none_or(|f| editing(m).furniture(&m.office.map, f, None)),
            MapAction::MoveFurniture { id, to } => {
                m.office.map.furniture_by_id(id).is_none_or(|f| {
                    let e = editing(m);
                    e.furniture(&m.office.map, f, None)
                        && e.furniture(&m.office.map, f, Some((to.x.into(), to.y.into())))
                })
            }
            MapAction::Click { at: p, .. } => match &m.build.tool {
                Some(Tool::Place { stock, rotation }) => {
                    let (w, h) = stock_size(&m.build, stock, *rotation);
                    editing(m).footprint(&m.office.map, p.x.into(), p.y.into(), w, h)
                }
                Some(Tool::Room { .. } | Tool::Wall { .. } | Tool::Flooring { .. }) => can_build,
                None => true,
            },
            _ => true,
        };
        if !allowed {
            if !matches!(action, MapAction::SelectFurniture(_)) {
                self.toast(NOT_YOURS, NOT_YOURS_WHY);
            }
            return Task::none();
        }
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let map = &m.office.map;
        let b = &mut m.build;
        match action {
            MapAction::SelectFurniture(id) => b.selected = id,
            MapAction::SelectZone(id) => {
                if let Some(z) = id.as_deref().and_then(|id| map.zones.get(id)) {
                    b.form = ZoneForm {
                        name: z.name.clone(),
                        kind: if z.kind.is_empty() {
                            "office".into()
                        } else {
                            z.kind.clone()
                        },
                        mute_on_enter: z.mute_on_enter,
                        delete_furniture: false,
                    };
                }
                b.selected_zone = id;
            }
            MapAction::Hover(id) => b.hovered = id,
            MapAction::Item { id, act } => return self.item_act(id, act),
            MapAction::Click { at: p, keep } => match b.tool.clone() {
                Some(Tool::Place { stock, rotation }) => {
                    let body = build::place_body(&stock, p.x.into(), p.y.into(), rotation);
                    if !keep {
                        b.tool = None;
                    }
                    return self.request_create(floor, body, false);
                }
                Some(Tool::Room {
                    template,
                    orientation,
                }) => {
                    let Some(t) = b.templates.iter().find(|t| t.id == template).cloned() else {
                        return Task::none();
                    };
                    if !keep {
                        b.tool = None;
                    }
                    let req = build::new_zone(&t, p.x.into(), p.y.into(), orientation);
                    return self.request_zone(floor, req);
                }
                Some(Tool::Flooring { stock }) => {
                    let zone = map
                        .zone_at(f64::from(p.x), f64::from(p.y))
                        .map(|z| z.id.clone());
                    if !keep {
                        b.tool = None;
                    }
                    let tile = b
                        .flooring(&stock)
                        .filter(|f| f.id != build::NO_FLOORING)
                        .map(|f| kumo_core::space::Tile {
                            url: f.tile_url.clone(),
                            width: f.tile_width,
                            height: f.tile_height,
                        });
                    let req = ZoneRequest::Flooring {
                        zone,
                        stock_background: stock,
                        tile,
                    };
                    return self.request_zone(floor, req);
                }
                Some(Tool::Wall { .. }) | None => {
                    b.selected = None;
                    b.selected_zone = None;
                }
            },
            MapAction::MoveFurniture { id, to } => {
                if let Some(f) = map.furniture_by_id(&id) {
                    let edit = Edit::moved(f, to.x.into(), to.y.into());
                    b.selected = Some(id);
                    return self.request_furniture(floor, edit);
                }
            }
            MapAction::MoveZone { id, by } => {
                if let Some(z) = map.zones.get(&id) {
                    let req = build::move_zone(z, by.x.into(), by.y.into(), move_with_room);
                    b.selected_zone = Some(id);
                    return self.request_zone(floor, req);
                }
            }
            MapAction::ResizeZone { id, size } => {
                if let Some(z) = map.zones.get(&id) {
                    let req = build::resize_zone(z, size.width.into(), size.height.into());
                    b.selected_zone = Some(id);
                    return self.request_zone(floor, req);
                }
            }
            MapAction::Wall { zone, wall } => {
                if let Some(Tool::Wall { stock }) = &b.tool {
                    let req = build::set_wall(&zone, &wall, stock);
                    return self.request_zone(floor, req);
                }
            }
        }
        Task::none()
    }

    fn request_create(
        &mut self,
        floor: String,
        body: serde_json::Value,
        select: bool,
    ) -> Task<Message> {
        let edit = Edit::placed("", body.clone());
        let done = Done::New {
            floor: floor.clone(),
            edit,
            local: None,
            select,
        };
        self.send_furniture(floor, FurnitureRequest::Create(body), done)
    }

    fn request_furniture(&mut self, floor: String, edit: Edit) -> Task<Message> {
        let req = edit.request();
        // Drawn at once, so the next key or click builds on it rather than on the server's
        // last word (two quick turns are two turns).
        let mut local = None;
        if edit.action == build::EditAction::Update
            && let Screen::Main(m) = &mut self.screen
        {
            local = m.build.track(&req);
            build::apply_local(&mut m.office.map, &m.build.furniture, &req, "");
            m.redraw_floor();
        }
        let done = Done::New {
            floor: floor.clone(),
            edit,
            local,
            select: false,
        };
        self.send_furniture(floor, req, done)
    }

    fn send_furniture(
        &mut self,
        floor: String,
        req: FurnitureRequest,
        done: Done,
    ) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        m.build.pending += 1;
        let fut =
            backend.edit_furniture(m.space.name.clone(), floor, req, m.build.furniture.clone());
        Task::perform(fut, move |r| Msg::Done(done.clone(), r).into())
    }

    fn request_zone(&mut self, floor: String, req: ZoneRequest) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        m.build.pending += 1;
        let fut = backend.edit_zone(m.space.name.clone(), floor, req, m.build.templates.clone());
        Task::perform(fut, |r| Msg::ZoneDone(r).into())
    }

    /// A click on furniture in the Office: tells the server (as the web client does), then
    /// opens the link, or shows the picture or text.
    fn interact(&mut self, id: String) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(f) = m.office.map.furniture_by_id(&id).cloned() else {
            return Task::none();
        };
        if let Some(floor) = floor_of(m)
            && furniture::sends_interact(&f.behavior)
        {
            backend.send(ClientOp::InteractFurniture(FurnitureRef {
                furniture_id: f.id.clone(),
                room_id: floor,
            }));
        }
        match furniture::interaction(&f) {
            Interaction::Link { url } => {
                crate::web_link::open(&url);
            }
            Interaction::Image { url } => {
                m.shown = Some(Shown { id, pushed: false });
                return self.load_picture(url);
            }
            Interaction::Text { .. } | Interaction::Kiosk { .. } => {
                m.shown = Some(Shown { id, pushed: false });
            }
            Interaction::Broadcast => self.toast(
                "Broadcasts start in the Kumospace app",
                "Kumo can present your screen from the dock (Present).",
            ),
            Interaction::Unsupported => {
                let title = if f.title.is_empty() {
                    "This".to_string()
                } else {
                    f.title.clone()
                };
                self.toast(
                    format!("{title} opens in the Kumospace app"),
                    "Kumo does not have it yet.",
                );
            }
            Interaction::Drink { allowed } => {
                let holding = m.office.map.me().and_then(|a| a.drink.as_ref());
                let pick = |n: usize| (uuid::Uuid::new_v4().as_u128() % n as u128) as usize;
                if let Some(drink_type) =
                    furniture::pick_drink(&allowed, holding.map(|d| d.kind.as_str()), pick)
                {
                    let sound = furniture::drink_sound(&drink_type);
                    backend.send(ClientOp::FillDrink { drink_type });
                    // The web client pours it itself, once per tray at a time.
                    if let Some(url) = sound {
                        return self.sound_effect(url.to_string(), Some(id), false);
                    }
                }
            }
            Interaction::Server | Interaction::Nothing => {}
        }
        Task::none()
    }

    /// Someone nearby opened furniture for everyone (`openApp`): show it, with its link to
    /// open, rather than opening a browser unasked.
    pub fn app_pushed(&mut self, id: String) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(f) = m.office.map.furniture_by_id(&id) else {
            return Task::none();
        };
        let picture = match furniture::interaction(f) {
            Interaction::Image { url } => Some(url),
            _ => None,
        };
        m.shown = Some(Shown { id, pushed: true });
        match picture {
            Some(url) => self.load_picture(url),
            None => Task::none(),
        }
    }

    fn load_picture(&mut self, url: String) -> Task<Message> {
        self.load_images(vec![Key {
            url,
            shape: PICTURE,
        }])
    }
}

/// `KUMO_DEMO_SHOW` for screenshots: `build` opens build mode, with `rooms`, `place`,
/// `selected`, `ghost` (a pointer on the Floor) and `menu` (the cat's buttons); `note` shows
/// the first note or text on the Floor, `catsound` the first sound effect's settings.
pub fn demo_show(m: &mut Main, show: &str) {
    if show.contains("catsound") {
        m.build.sound = m
            .office
            .map
            .furniture
            .iter()
            .find_map(|f| Some((f.id.clone(), SoundSettings::of(f)?)));
    }
    if show.contains("build") {
        let c = crate::demo::catalogs(&m.office);
        let b = &mut m.build;
        b.on = true;
        b.set_catalog(&c);
        if show.contains("place")
            && let Some(s) = c
                .furniture
                .iter()
                .find(|s| s.allowed_rotations.len() > 1)
                .or(c.furniture.first())
        {
            b.tool = Some(Tool::Place {
                stock: s.id.clone(),
                rotation: s.allowed_rotations[0],
            });
        }
        b.catalogs = Some(c);
        if show.contains("rooms") {
            b.tab = Tab::Rooms;
            if let Some(z) = m.office.map.zones.values().max_by_key(|z| z.name.clone()) {
                b.selected_zone = Some(z.id.clone());
                b.form = ZoneForm {
                    name: z.name.clone(),
                    kind: z.kind.clone(),
                    mute_on_enter: z.mute_on_enter,
                    delete_furniture: false,
                };
            }
        }
        if show.contains("ghost")
            && let Some(f) = m.office.map.furniture.first()
        {
            b.demo_at = Some((f.x as f32 + 260.0, f.y as f32 + 40.0));
        }
        if show.contains("menu") {
            let list = &m.office.map.furniture;
            b.demo_menu = list
                .iter()
                .find(|f| f.id == "cat")
                .or(list.first())
                .map(|f| f.id.clone());
        }
        if show.contains("selected") {
            b.selected = m
                .office
                .map
                .furniture
                .iter()
                .find(|f| f.allowed_rotations.len() > 1 && f.behavior == "none")
                .map(|f| f.id.clone());
        }
    }
    if show.contains("note") {
        m.shown = m
            .office
            .map
            .furniture
            .iter()
            .find(|f| matches!(f.behavior.as_str(), "stickyNote" | "customText"))
            .map(|f| Shown {
                id: f.id.clone(),
                pushed: false,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::space::FloorMap;
    use kumo_core::space::floor::Furniture;

    #[test]
    fn a_change_on_its_way_outlives_a_fresh_snapshot() {
        let chair = Furniture {
            id: "f1".into(),
            rotation: 0,
            allowed_rotations: vec![0, 90],
            ..Furniture::default()
        };
        let snapshot = || FloorMap {
            furniture: Arc::new(vec![chair.clone()]),
            ..FloorMap::default()
        };
        let mut b = Build::default();
        let n1 = b.track(&Edit::rotated(&chair, 90).request());
        let n2 = b.track(&Edit::moved(&chair, 40.0, 0.0).request());
        let mut map = snapshot();
        b.reapply(&mut map);
        let f = map.furniture_by_id("f1").unwrap();
        assert_eq!((f.rotation, f.x), (90, 40.0));
        // The first failed: the second is still laid over the next snapshot.
        b.answered(n1, false);
        let mut map = snapshot();
        b.reapply(&mut map);
        let f = map.furniture_by_id("f1").unwrap();
        assert_eq!((f.rotation, f.x), (0, 40.0));
        // The second answered: kept while the snapshots lag behind it, dropped once one shows it.
        b.answered(n2, true);
        let mut map = snapshot();
        b.reapply(&mut map);
        assert_eq!(map.furniture_by_id("f1").unwrap().x, 40.0);
        assert_eq!(b.local.len(), 1);
        let mut map = snapshot();
        Arc::make_mut(&mut map.furniture)[0].x = 40.0;
        b.reapply(&mut map);
        assert!(b.local.is_empty());
        // One whose item is gone is dropped from the map, not added back.
        b.track(&Edit::moved(&chair, 80.0, 0.0).request());
        let mut map = FloorMap::default();
        b.reapply(&mut map);
        assert!(map.furniture.is_empty());
        b.local.clear();

        // The echo before the answer: gone on the answer, not laid over later snapshots.
        let n = b.track(&Edit::moved(&chair, 40.0, 0.0).request());
        let mut map = snapshot();
        Arc::make_mut(&mut map.furniture)[0].x = 40.0;
        b.reapply(&mut map);
        b.answered(n, true);
        assert!(b.local.is_empty());

        // Two moves whose echoes come in one snapshot: the newer one covers the older.
        let moved = |x| Edit::moved(&chair, x, 0.0).request();
        b.track(&moved(40.0));
        let n = b.track(&moved(80.0));
        assert_eq!(b.local.len(), 1);
        b.answered(n, true);
        let mut map = snapshot();
        Arc::make_mut(&mut map.furniture)[0].x = 80.0;
        b.reapply(&mut map);
        assert!(b.local.is_empty());
        // A turn is not covered by a move.
        b.track(&Edit::rotated(&chair, 90).request());
        b.track(&moved(40.0));
        assert_eq!(b.local.len(), 2);
    }
}
