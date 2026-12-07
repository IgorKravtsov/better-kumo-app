//! Build mode (the roadmap's D4 "Floor editing") and interactive furniture (D2). The wire
//! formats live in `kumo_core::space::{build, furniture}`; this is the app's state around
//! them: the catalog panel, the tool in hand, the selection, undo and redo, and the panel that
//! shows a picture, a note or a link from furniture.

use std::sync::Arc;

use iced::{Point, Size, Task, Vector};
use kumo_core::ClientOp;
use kumo_core::space::build::{
    self, Edit, EditHistory, FurnitureRequest, StockFurniture, StockWall, StockZone, ZoneRequest,
};
use kumo_core::space::furniture::{self, Interaction, SoundSettings};
use kumo_core::ws::FurnitureRef;

use crate::app::{App, Main, Message, Screen};
use crate::images::{Key, Shape};

/// Catalog thumbnails are kept at this size.
pub const THUMB: u32 = 96;
/// A picture from furniture is shown at most this big.
pub const PICTURE: Shape = Shape::Fit { w: 640, h: 480 };

#[derive(Debug, Clone, Default)]
pub struct Catalogs {
    pub furniture: Vec<StockFurniture>,
    pub zones: Vec<StockZone>,
    pub walls: Vec<StockWall>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Furniture,
    Rooms,
}

/// What a click on the Floor does in build mode.
#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    /// Places a catalog item at this rotation.
    Place { stock: String, rotation: i64 },
    /// Adds a room from a template.
    Room { template: String },
    /// Puts a catalog wall or Door on the wall segment clicked.
    Wall { stock: String },
}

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
    pub templates: Arc<Vec<StockZone>>,
    pub loading: bool,
    pub error: Option<String>,
    pub category: Option<String>,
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
}

impl Build {
    /// The catalog items shown: this category and the search.
    pub fn shown(&self) -> Vec<&StockFurniture> {
        let q = self.query.trim().to_lowercase();
        self.furniture
            .iter()
            .filter(|s| self.category.as_ref().is_none_or(|c| s.category == *c))
            .filter(|s| q.is_empty() || s.title.to_lowercase().contains(&q))
            .collect()
    }

    pub fn stock(&self, id: &str) -> Option<&StockFurniture> {
        self.furniture.iter().find(|s| s.id == id)
    }

    /// The sprite of the item in hand, for the preview under the cursor.
    pub fn ghost(&self) -> Option<crate::ui::map::Ghost> {
        match self.tool.as_ref()? {
            Tool::Place { stock, rotation } => {
                let img = self.stock(stock)?.image(*rotation)?;
                Some(crate::ui::map::Ghost::Sprite {
                    url: img.url.clone(),
                    width: img.width,
                    height: img.height,
                })
            }
            Tool::Room { template } => {
                let (w, h) = self.templates.iter().find(|t| t.id == *template)?.size(0);
                Some(crate::ui::map::Ghost::Room {
                    width: w,
                    height: h,
                })
            }
            Tool::Wall { .. } => None,
        }
    }

    /// Thumbnails to load for the panel.
    pub fn wanted_images(&self) -> Vec<Key> {
        if !self.on {
            return Vec::new();
        }
        let key = |url: &str| Key {
            url: url.to_string(),
            shape: thumb(),
        };
        let mut keys: Vec<Key> = match self.tab {
            Tab::Furniture => self
                .shown()
                .iter()
                .take(240)
                .map(|s| key(&s.thumbnail_url))
                .collect(),
            Tab::Rooms => self
                .catalogs
                .iter()
                .flat_map(|c| {
                    c.zones
                        .iter()
                        .map(|z| z.thumbnail_url.as_str())
                        .chain(c.walls.iter().map(|w| w.thumbnail_url.as_str()))
                })
                .map(key)
                .collect(),
        };
        keys.retain(|k| !k.url.is_empty());
        keys
    }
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

/// What happens on the map in build mode.
#[derive(Debug, Clone)]
pub enum MapAction {
    /// A click with a tool, or on nothing.
    Click(Point),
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
}

#[derive(Debug, Clone)]
pub enum Msg {
    Toggle,
    Tab(Tab),
    Loaded(Result<Catalogs, String>),
    Category(Option<String>),
    Query(String),
    Pick(Tool),
    DropTool,
    /// Turns the item in hand, or the selected one (−1 left, 1 right).
    Rotate(i32),
    Duplicate,
    Delete,
    Undo,
    Redo,
    Map(MapAction),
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
    /// A new edit on this Floor: keep it once it worked (a placement learns its id).
    New(String, Edit),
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
fn editing(m: &Main) -> build::Editing<'_> {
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

/// The footprint a catalog item would have at this rotation (its picture's size).
fn stock_size(b: &Build, stock: &str, rotation: i64) -> (f64, f64) {
    b.furniture
        .iter()
        .find(|s| s.id == stock)
        .and_then(|s| s.images.get(&rotation).or_else(|| s.images.values().next()))
        .map_or((0.0, 0.0), |i| (i.width, i.height))
}

const NOT_YOURS: &str = "Not your area";
const NOT_YOURS_WHY: &str = "Members change furniture in the common area and in rooms they edit; rooms and walls are for Floor managers.";

impl App {
    pub fn update_build(&mut self, msg: Msg) -> Task<Message> {
        let backend = self.backend.clone();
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
            Msg::Rotate(_) | Msg::Duplicate | Msg::Delete if b.tool.is_none() && !selected_ok => {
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
                        b.furniture = Arc::new(c.furniture.clone());
                        b.templates = Arc::new(c.zones.clone());
                        b.catalogs = Some(c);
                    }
                    Err(e) => b.error = Some(e),
                }
            }
            Msg::Category(c) => b.category = c,
            Msg::Query(q) => b.query = q,
            Msg::Pick(tool) => {
                b.tool = (b.tool.as_ref() != Some(&tool)).then_some(tool);
                b.selected = None;
            }
            Msg::DropTool => b.tool = None,
            Msg::Rotate(step) => {
                if let Some(Tool::Place { stock, rotation }) = &mut b.tool {
                    let allowed = b
                        .furniture
                        .iter()
                        .find(|s| s.id == *stock)
                        .map(|s| s.allowed_rotations.clone())
                        .unwrap_or_default();
                    *rotation = build::next_rotation(&allowed, *rotation, step);
                    return Task::none();
                }
                let floor = floor_of(m);
                let b = &mut m.build;
                if let (Some(floor), Some(f)) = (
                    floor,
                    b.selected
                        .as_deref()
                        .and_then(|id| m.office.map.furniture_by_id(id)),
                ) && f.allowed_rotations.len() > 1
                {
                    let edit = Edit::rotated(
                        f,
                        build::next_rotation(&f.allowed_rotations, f.rotation, step),
                    );
                    return self.request_furniture(floor, edit);
                }
            }
            Msg::Duplicate => {
                let floor = floor_of(m);
                let b = &mut m.build;
                if let (Some(floor), Some(f)) = (
                    floor,
                    b.selected
                        .as_deref()
                        .and_then(|id| m.office.map.furniture_by_id(id)),
                ) {
                    let at = (f.x + build::CLONE_OFFSET, f.y + build::CLONE_OFFSET);
                    if !editing(m).furniture(&m.office.map, f, Some(at)) {
                        self.toast(NOT_YOURS, NOT_YOURS_WHY);
                        return Task::none();
                    }
                    let body = build::clone_body(f);
                    return self.request_create(floor, body);
                }
            }
            Msg::Delete => {
                let floor = floor_of(m);
                let b = &mut m.build;
                if let (Some(floor), Some(f)) = (
                    floor,
                    b.selected
                        .take()
                        .and_then(|id| m.office.map.furniture_by_id(&id)),
                ) {
                    let edit = Edit::deleted(f);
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
                    return self.send_furniture(floor, req, Done::History(id, undo));
                }
            }
            Msg::Done(done, r) => {
                b.pending = b.pending.saturating_sub(1);
                match (done, r) {
                    (Done::New(floor, mut edit), Ok(new_id)) => {
                        if edit.action == build::EditAction::Create {
                            let Some(id) = new_id else {
                                return Task::none();
                            };
                            edit.furniture_id = id.clone();
                            b.selected = Some(id);
                        }
                        b.history.push(&floor, edit);
                    }
                    (Done::History(old, _), Ok(Some(new))) => b.history.renamed(&old, &new),
                    (Done::History(_, _), Ok(None)) => {}
                    (Done::History(_, undo), Err(e)) => {
                        b.history.step_failed(undo);
                        self.toast("Could not change the Floor", e);
                    }
                    (Done::New(..), Err(e)) => self.toast("Could not change the Floor", e),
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

    fn build_map(&mut self, action: MapAction) -> Task<Message> {
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(floor) = floor_of(m) else {
            return Task::none();
        };
        let can_build = build::can_build(m.office.my_role());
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
            MapAction::Click(p) => match &m.build.tool {
                Some(Tool::Place { stock, rotation }) => {
                    let (w, h) = stock_size(&m.build, stock, *rotation);
                    editing(m).footprint(&m.office.map, p.x.into(), p.y.into(), w, h)
                }
                Some(Tool::Room { .. } | Tool::Wall { .. }) => can_build,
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
            MapAction::Click(p) => match b.tool.clone() {
                Some(Tool::Place { stock, rotation }) => {
                    let body = build::place_body(&stock, p.x.into(), p.y.into(), rotation);
                    b.tool = None;
                    return self.request_create(floor, body);
                }
                Some(Tool::Room { template }) => {
                    let Some(t) = b.templates.iter().find(|t| t.id == template).cloned() else {
                        return Task::none();
                    };
                    b.tool = None;
                    let req = build::new_zone(&t, p.x.into(), p.y.into(), 0);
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
                    let req = build::move_zone(z, by.x.into(), by.y.into(), true);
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

    fn request_create(&mut self, floor: String, body: serde_json::Value) -> Task<Message> {
        let edit = Edit::placed("", body.clone());
        let done = Done::New(floor.clone(), edit);
        self.send_furniture(floor, FurnitureRequest::Create(body), done)
    }

    fn request_furniture(&mut self, floor: String, edit: Edit) -> Task<Message> {
        let req = edit.request();
        let done = Done::New(floor.clone(), edit);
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

/// `KUMO_DEMO_SHOW` for screenshots: `build` (with `rooms`, `place`, `selected`) opens build
/// mode, `note` shows the first note or text on the Floor, `catsound` the first sound
/// effect's settings.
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
        b.furniture = Arc::new(c.furniture.clone());
        b.templates = Arc::new(c.zones.clone());
        if show.contains("place")
            && let Some(s) = c.furniture.first()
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
