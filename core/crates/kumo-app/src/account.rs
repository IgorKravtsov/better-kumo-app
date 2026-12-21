//! The roadmap's D4 account work: editing your profile and photo, your calendar on the Floor
//! (meetings on people, reminders that take you to the room), inviting people, the space's
//! Settings and Privacy, and letting people in. The wire formats live in `kumo_core::{profile,
//! calendar, admin}`; this is the app's state and behaviour around them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use web_time::Instant;

use iced::Task;
use iced::widget::image::Handle;
use kumo_core::ClientOp;
use kumo_core::admin::{self, InviteExpiry, InvitePlace, Privacy, SpaceSettings};
use kumo_core::calendar::{self, CalendarEvent, CensusCalendarEvent, MeetingTarget};
use kumo_core::profile::{self, UserProfile};
use kumo_core::space::SpaceState;
use kumo_core::ws::{AccessDecision, Command, UserUpdate};
use serde_json::Value;

use crate::app::{App, Main, Message, PromptKind, Screen};

/// The largest photo Kumo opens (the web client refuses links over 5 MB; files are not
/// limited there, but a phone's photo is well under this).
const PHOTO_MAX_BYTES: u64 = 25 * 1024 * 1024;
/// The photo is kept at most this big while it is cropped.
const CROP_SOURCE: u32 = 1024;
/// The crop preview's side.
pub const PREVIEW_SIDE: u32 = 200;

#[derive(Debug, Clone)]
pub enum Msg {
    Name(String),
    Job(String),
    Phone(String),
    About(String),
    SaveProfile,
    ProfileSaved(Result<Option<String>, String>),
    PickPhoto,
    PhotoPath(Result<Option<PathBuf>, String>),
    PhotoLoaded(Result<Arc<image::RgbaImage>, String>),
    CropX(f32),
    CropY(f32),
    CropZoom(f32),
    CropCancel,
    CropSave,
    PhotoSaved(Result<String, String>),
    CalendarTick,
    CalendarLoaded(Result<Option<Vec<Value>>, String>),
    /// The space they were asked for, and the answer.
    TimeZonesLoaded(String, Result<HashMap<String, jiff::tz::TimeZone>, String>),
    SpaceName(String),
    SpaceAbout(String),
    SpacePrivacy(Privacy),
    SpacePassword(String),
    /// The Guest List (or single sign-on's bypass list) as typed: one address a line.
    GuestList(String),
    GuestsPresent(bool),
    DesktopOnly(bool),
    SaveSpace,
    SpaceSaved(Result<(), String>),
    InviteEmails(String),
    SendInvites,
    /// "Upload .csv": a file of addresses to invite.
    PickCsv,
    CsvPicked(Result<Option<PathBuf>, String>),
    InvitesSent(Result<usize, String>),
    LinkExpiry(InviteExpiry),
    LinkPlace(PlaceKind),
    MakeLink,
    LinkMade(Result<String, String>),
    CopyLink,
    /// Answers someone waiting at the door (census key).
    Access(String, AccessDecision),
}

impl From<Msg> for Message {
    fn from(m: Msg) -> Self {
        Message::Account(m)
    }
}

/// The profile form; `saved` is what the server has, to tell edits apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileDraft {
    pub name: String,
    pub job: String,
    pub phone: String,
    pub about: String,
    saved: [String; 4],
    pub busy: bool,
    pub error: Option<String>,
}

impl ProfileDraft {
    fn fields(&self) -> [String; 4] {
        [
            self.name.clone(),
            self.job.clone(),
            self.phone.clone(),
            self.about.clone(),
        ]
    }

    pub fn dirty(&self) -> bool {
        self.fields() != self.saved
    }

    fn of(office: &SpaceState, fallback_name: Option<&str>) -> Self {
        let name = office
            .me()
            .map(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .or(fallback_name.map(String::from))
            .unwrap_or_default();
        let p = office
            .self_uid
            .as_ref()
            .and_then(|uid| office.profiles.get(uid))
            .cloned()
            .unwrap_or_default();
        let mut d = Self {
            name,
            job: p.job_title.unwrap_or_default(),
            phone: p.phone_number.unwrap_or_default(),
            about: p.description.unwrap_or_default(),
            ..Self::default()
        };
        d.saved = d.fields();
        d
    }

    fn profile(&self) -> UserProfile {
        let f = |s: &str| Some(s.trim().to_string());
        UserProfile {
            phone_number: f(&self.phone),
            job_title: f(&self.job),
            description: f(&self.about),
        }
    }
}

/// A photo being cropped square: the crop's centre (0–1 of the free room) and zoom (1 = the
/// largest square that fits, as the web client starts).
pub struct Crop {
    source: Arc<image::RgbaImage>,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    pub preview: Handle,
    pub busy: bool,
}

impl Crop {
    pub fn new(source: Arc<image::RgbaImage>) -> Self {
        let mut c = Self {
            source,
            x: 0.5,
            y: 0.5,
            zoom: 1.0,
            preview: Handle::from_rgba(1, 1, vec![0; 4]),
            busy: false,
        };
        c.refresh();
        c
    }

    /// The square in source pixels: left, top, side.
    fn rect(&self) -> (u32, u32, u32) {
        let (w, h) = self.source.dimensions();
        let side =
            ((w.min(h) as f32 / self.zoom.clamp(1.0, 4.0)).round() as u32).clamp(1, w.min(h));
        let left = ((w - side) as f32 * self.x.clamp(0.0, 1.0)).round() as u32;
        let top = ((h - side) as f32 * self.y.clamp(0.0, 1.0)).round() as u32;
        (left, top, side)
    }

    fn render(&self, out: u32) -> image::RgbaImage {
        let (left, top, side) = self.rect();
        let square =
            image::imageops::crop_imm(self.source.as_ref(), left, top, side, side).to_image();
        image::imageops::resize(&square, out, out, image::imageops::FilterType::CatmullRom)
    }

    fn refresh(&mut self) {
        let img = self.render(PREVIEW_SIDE);
        self.preview = Handle::from_rgba(PREVIEW_SIDE, PREVIEW_SIDE, img.into_raw());
    }

    /// The upload: 320 × 320 JPEG, as the web client's canvas.
    pub fn jpeg(&self) -> Result<(Vec<u8>, Handle), String> {
        let img = self.render(profile::PHOTO_SIDE);
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
        let side = profile::PHOTO_SIDE;
        Ok((out, Handle::from_rgba(side, side, img.into_raw())))
    }
}

/// Opens a photo for cropping: decoded already shrunk, at most 1024 px on a side.
pub fn load_photo(path: &std::path::Path) -> Result<Arc<image::RgbaImage>, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > PHOTO_MAX_BYTES {
        return Err("That photo is over 25 MB".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let img = crate::images::decode_scaled(&bytes, (CROP_SOURCE, CROP_SOURCE))
        .map_err(|_| "Kumo can open JPEG, PNG, WebP and GIF photos".to_string())?;
    let img = if img.width().max(img.height()) > CROP_SOURCE {
        image::DynamicImage::ImageRgba8(img)
            .thumbnail(CROP_SOURCE, CROP_SOURCE)
            .into_rgba8()
    } else {
        img
    };
    Ok(Arc::new(img))
}

/// Where an invite link leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaceKind {
    #[default]
    Lobby,
    Floor,
    Room,
}

impl PlaceKind {
    pub const ALL: [PlaceKind; 3] = [Self::Lobby, Self::Floor, Self::Room];
}

impl std::fmt::Display for PlaceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Lobby => "Lobby",
            Self::Floor => "Current Floor",
            Self::Room => "Current room",
        })
    }
}

/// Settings and Privacy as edited, plus the invite forms.
#[derive(Debug, Clone, Default)]
pub struct AdminDraft {
    pub settings: SpaceSettings,
    pub was: Option<Privacy>,
    pub password: String,
    /// The Guest List as typed (`settings.guest_list` is parsed from it).
    pub guest_list: String,
    pub busy: bool,
    pub error: Option<String>,
    pub emails: String,
    pub inviting: bool,
    pub invite_error: Option<String>,
    pub expiry: InviteExpiry,
    pub place: PlaceKind,
    pub link: Option<String>,
    pub linking: bool,
    loaded: SpaceSettings,
}

impl AdminDraft {
    /// The privacy kinds offered for the space as loaded (see `SpaceSettings::choices`).
    pub fn loaded_choices(&self, my_email: Option<&str>) -> Vec<Privacy> {
        self.loaded.choices(my_email)
    }

    pub fn dirty(&self) -> bool {
        self.settings != self.loaded || !self.password.is_empty()
    }

    fn load(&mut self, s: &SpaceSettings) {
        if self.busy || self.dirty() {
            return;
        }
        self.settings = s.clone();
        self.loaded = s.clone();
        self.was = s.privacy;
        self.guest_list = s.guest_list.join(", ");
    }
}

/// Your calendar as the Floor sees it.
#[derive(Debug, Clone, Default)]
pub struct CalendarState {
    /// `None` until the first answer; `Some(false)` when no calendar is connected.
    pub connected: Option<bool>,
    pub events: Vec<CalendarEvent>,
    raw: Vec<Value>,
    uploaded: Option<Vec<Value>>,
    sent: Option<Option<CensusCalendarEvent>>,
    announced: Vec<String>,
    fetched: Option<Instant>,
    loading: bool,
}

impl CalendarState {
    /// After a reconnect the server has forgotten what was sent.
    pub fn forget_sent(&mut self) {
        self.uploaded = None;
        self.sent = None;
    }
}

#[derive(Default)]
pub struct Account {
    pub profile: ProfileDraft,
    pub crop: Option<Crop>,
    /// The photo just uploaded, shown until the census brings its URL.
    pub photo: Option<Handle>,
    pub admin: AdminDraft,
    pub calendar: CalendarState,
    pub time_zones: TimeZones,
}

/// Members' time zones by Firebase uid, for the local time on their cards.
#[derive(Default)]
pub struct TimeZones {
    pub by_uid: HashMap<String, jiff::tz::TimeZone>,
    fetched: Option<Instant>,
}

/// How often members' time zones are fetched again (they change when someone travels).
const TIME_ZONES_REFRESH: Duration = Duration::from_secs(30 * 60);

impl Account {
    /// Fills the forms from the office when Settings opens (keeping unsaved edits).
    pub fn open(&mut self, office: &SpaceState, fallback_name: Option<&str>) {
        if !self.profile.busy && !self.profile.dirty() {
            self.profile = ProfileDraft::of(office, fallback_name);
        }
        self.admin.load(&office.settings);
    }
}

fn space_ready(m: &Main) -> bool {
    m.office.connected && m.office.me().is_some()
}

impl App {
    pub fn update_account(&mut self, msg: Msg) -> Task<Message> {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let a = &mut m.account;
        match msg {
            Msg::Name(s) => a.profile.name = s,
            Msg::Job(s) => a.profile.job = s,
            Msg::Phone(s) => a.profile.phone = s,
            Msg::About(s) => a.profile.about = s.chars().take(profile::ABOUT_MAX).collect(),
            Msg::SaveProfile => {
                let p = &mut a.profile;
                let name = match profile::check_name(&p.name) {
                    Ok(n) => n,
                    Err(e) => {
                        p.error = Some(e.into());
                        return Task::none();
                    }
                };
                let fields = p.profile();
                if let Err(e) = fields.check() {
                    p.error = Some(e.into());
                    return Task::none();
                }
                p.error = None;
                p.busy = true;
                let renamed = (name != p.saved[0]).then_some(name);
                let fut = backend.save_profile(m.space.name.clone(), renamed.clone(), fields);
                return Task::perform(fut, move |r| {
                    Msg::ProfileSaved(r.map(|()| renamed.clone())).into()
                });
            }
            Msg::ProfileSaved(Ok(renamed)) => {
                let p = &mut a.profile;
                p.busy = false;
                p.name = p.name.trim().to_string();
                p.saved = p.fields();
                let fields = p.profile();
                if let Some(name) = &renamed {
                    backend.send(ClientOp::UpdateUser(UserUpdate {
                        display_name: Some(name.clone()),
                        avatar_url: None,
                    }));
                }
                if backend.is_demo() {
                    let uid = m.office.self_uid.clone().unwrap_or_default();
                    backend.demo_edit(|s| {
                        Arc::make_mut(&mut s.profiles).insert(uid, fields);
                    });
                }
                self.toast("Profile saved", "");
            }
            Msg::ProfileSaved(Err(e)) => {
                a.profile.busy = false;
                a.profile.error = Some(e);
            }
            Msg::PickPhoto => return crate::pick::image().map(|r| Msg::PhotoPath(r).into()),
            Msg::PhotoPath(Ok(Some(path))) => return open_photo(path),
            Msg::PhotoPath(Ok(None)) => {}
            Msg::PhotoPath(Err(e)) | Msg::PhotoLoaded(Err(e)) => {
                self.toast("Could not open the photo", e);
            }
            Msg::PhotoLoaded(Ok(img)) => a.crop = Some(Crop::new(img)),
            Msg::CropX(v) | Msg::CropY(v) | Msg::CropZoom(v) if a.crop.is_some() => {
                let c = a.crop.as_mut().expect("checked");
                match msg {
                    Msg::CropX(_) => c.x = v,
                    Msg::CropY(_) => c.y = v,
                    _ => c.zoom = v,
                }
                c.refresh();
            }
            Msg::CropCancel => a.crop = None,
            Msg::CropSave => {
                let Some(c) = a.crop.as_mut().filter(|c| !c.busy) else {
                    return Task::none();
                };
                match c.jpeg() {
                    Ok((jpeg, handle)) => {
                        c.busy = true;
                        a.photo = Some(handle);
                        return Task::perform(backend.upload_avatar(jpeg), |r| {
                            Msg::PhotoSaved(r).into()
                        });
                    }
                    Err(e) => self.toast("Could not crop the photo", e),
                }
            }
            Msg::PhotoSaved(Ok(url)) => {
                a.crop = None;
                if !url.is_empty() {
                    backend.send(ClientOp::UpdateUser(UserUpdate {
                        display_name: None,
                        avatar_url: Some(url),
                    }));
                }
                self.toast("Photo updated", "");
            }
            Msg::PhotoSaved(Err(e)) => {
                a.photo = None;
                if let Some(c) = &mut a.crop {
                    c.busy = false;
                }
                self.toast("Could not upload the photo", e);
            }
            Msg::CalendarTick => {
                let z = &mut a.time_zones;
                // Not for guests: `userRoles` is assumed (unverified) to refuse them.
                let zones = if m.space.guest.is_none()
                    && z.fetched.is_none_or(|t| t.elapsed() >= TIME_ZONES_REFRESH)
                {
                    z.fetched = Some(Instant::now());
                    let space = m.space.name.clone();
                    Task::perform(backend.member_time_zones(space.clone()), move |r| {
                        Msg::TimeZonesLoaded(space.clone(), r).into()
                    })
                } else {
                    Task::none()
                };
                let c = &mut a.calendar;
                let stale = c
                    .fetched
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(calendar::REFRESH_SECS));
                if stale && !c.loading {
                    c.loading = true;
                    c.fetched = Some(Instant::now());
                    let calendar =
                        Task::perform(backend.calendar_today(), |r| Msg::CalendarLoaded(r).into());
                    return Task::batch([zones, calendar]);
                }
                self.calendar_step();
                return zones;
            }
            // An answer for the space left behind is dropped.
            Msg::TimeZonesLoaded(space, _) if space != m.space.name => {}
            Msg::TimeZonesLoaded(_, result) => match result {
                Ok(zones) => a.time_zones.by_uid = zones,
                // Kept; the next refresh tries again.
                Err(e) => eprintln!("time zones: {e}"),
            },
            Msg::CalendarLoaded(result) => {
                let c = &mut a.calendar;
                c.loading = false;
                match result {
                    Ok(Some(raw)) => {
                        c.connected = Some(true);
                        c.events = raw
                            .iter()
                            .filter_map(|e| serde_json::from_value(e.clone()).ok())
                            .collect();
                        c.raw = raw;
                    }
                    Ok(None) => {
                        c.connected = Some(false);
                        c.events.clear();
                        c.raw.clear();
                    }
                    // Kept as it was; tried again at the next refresh.
                    Err(_) => {}
                }
                self.calendar_step();
            }
            Msg::SpaceName(s) => a.admin.settings.display_name = s,
            Msg::SpaceAbout(s) => a.admin.settings.description = s,
            Msg::SpacePrivacy(p) => a.admin.settings.privacy = Some(p),
            Msg::GuestList(text) => {
                a.admin.settings.guest_list = text
                    .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                    .map(|e| e.trim().trim_matches(|c| c == '<' || c == '>'))
                    .filter(|e| !e.is_empty())
                    .map(String::from)
                    .collect();
                a.admin.guest_list = text;
            }
            Msg::SpacePassword(s) => a.admin.password = s,
            Msg::GuestsPresent(on) => a.admin.settings.allow_guests_present = on,
            Msg::DesktopOnly(on) => a.admin.settings.require_desktop_app = on,
            Msg::SaveSpace => {
                let d = &mut a.admin;
                let email = backend.session().and_then(|s| s.email);
                match d.settings.body(&d.loaded, &d.password, email.as_deref()) {
                    Ok(body) => {
                        d.busy = true;
                        d.error = None;
                        return Task::perform(
                            backend.save_space(m.space.name.clone(), body),
                            |r| Msg::SpaceSaved(r).into(),
                        );
                    }
                    Err(e) => d.error = Some(e),
                }
            }
            Msg::SpaceSaved(Ok(())) => {
                let d = &mut a.admin;
                d.busy = false;
                d.password.clear();
                d.was = d.settings.privacy;
                d.loaded = d.settings.clone();
                if backend.is_demo() {
                    let s = d.settings.clone();
                    backend.demo_edit(|state| state.settings = s);
                }
                self.toast("Space settings saved", "");
            }
            Msg::SpaceSaved(Err(e)) => {
                a.admin.busy = false;
                a.admin.error = Some(e);
            }
            Msg::InviteEmails(s) => {
                a.admin.emails = s;
                a.admin.invite_error = None;
            }
            Msg::SendInvites => {
                let d = &mut a.admin;
                match admin::parse_emails(&d.emails) {
                    Ok(list) if list.is_empty() => {}
                    Ok(list) => {
                        d.inviting = true;
                        d.invite_error = None;
                        return Task::perform(
                            backend.invite(m.space.name.clone(), list, false),
                            |r| Msg::InvitesSent(r).into(),
                        );
                    }
                    Err(bad) => {
                        d.invite_error =
                            Some(format!("\u{201c}{bad}\u{201d} is not an email address"))
                    }
                }
            }
            Msg::PickCsv => return crate::pick::csv().map(|r| Msg::CsvPicked(r).into()),
            Msg::CsvPicked(Ok(None)) => {}
            Msg::CsvPicked(Err(e)) => a.admin.invite_error = Some(e),
            Msg::CsvPicked(Ok(Some(path))) => {
                let d = &mut a.admin;
                let read = std::fs::read(&path)
                    .map_err(|e| e.to_string())
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                match read.and_then(|csv| admin::parse_csv_emails(&csv)) {
                    Ok(list) => {
                        d.inviting = true;
                        d.invite_error = None;
                        return Task::perform(
                            backend.invite(m.space.name.clone(), list, true),
                            |r| Msg::InvitesSent(r).into(),
                        );
                    }
                    Err(bad) => {
                        d.invite_error = Some(format!(
                            "This file doesn\u{2019}t look valid (\u{201c}{bad}\u{201d}). Save a list \
                             of addresses, one a line, or a spreadsheet with the address as its \
                             only column, as .csv."
                        ))
                    }
                }
            }
            Msg::InvitesSent(Ok(n)) => {
                a.admin.inviting = false;
                a.admin.emails.clear();
                let who = if n == 1 { "person" } else { "people" };
                self.toast(format!("Invite sent to {n} {who}"), "");
            }
            Msg::InvitesSent(Err(e)) => {
                a.admin.inviting = false;
                a.admin.invite_error = Some(e);
            }
            Msg::LinkExpiry(e) => {
                a.admin.expiry = e;
                a.admin.link = None;
            }
            Msg::LinkPlace(p) => {
                a.admin.place = p;
                a.admin.link = None;
            }
            Msg::MakeLink => {
                let floor = m.office.map.current_floor_id().map(String::from);
                let zone = m.office.self_zone_id.clone();
                let place = match a.admin.place {
                    PlaceKind::Lobby => InvitePlace::default(),
                    PlaceKind::Floor => InvitePlace { floor, zone: None },
                    PlaceKind::Room => InvitePlace { floor, zone },
                };
                match admin::invitation_body(&m.space.name, a.admin.expiry, &place) {
                    None => a.admin.link = Some(admin::open_link(&m.space.name, &place)),
                    Some(body) => {
                        a.admin.linking = true;
                        return Task::perform(backend.invite_link(body), |r| {
                            Msg::LinkMade(r).into()
                        });
                    }
                }
            }
            Msg::LinkMade(r) => {
                a.admin.linking = false;
                match r {
                    Ok(link) => a.admin.link = Some(link),
                    Err(e) => self.toast("Could not make the link", e),
                }
            }
            Msg::CopyLink => {
                if let Some(link) = a.admin.link.clone() {
                    self.toast("Invite link copied", "");
                    return iced::clipboard::write(link);
                }
            }
            Msg::Access(key, decision) => {
                let name = m
                    .office
                    .person(&key)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                backend.send(ClientOp::HandlePendingAccessRequest {
                    action: decision,
                    user_id: key.clone(),
                });
                if backend.is_demo() {
                    backend.demo_edit(|s| match decision {
                        AccessDecision::Approve => {
                            if let Some(p) = s.people.get_mut(&key) {
                                p.pending = false;
                            }
                        }
                        AccessDecision::Deny => {
                            s.people.remove(&key);
                        }
                    });
                }
                match decision {
                    AccessDecision::Approve => self.toast(format!("Let {name} in"), ""),
                    AccessDecision::Deny => self.toast(format!("Turned {name} away"), ""),
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// Sends what changed about your calendar and announces meetings about to start.
    fn calendar_step(&mut self) {
        let backend = self.backend.clone();
        let email = backend
            .session()
            .and_then(|s| s.email)
            .map(|e| e.to_lowercase())
            .or_else(|| backend.is_demo().then(|| crate::demo::EMAIL.to_string()));
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if m.account.calendar.connected != Some(true) || !space_ready(m) {
            return;
        }
        let c = &mut m.account.calendar;
        if c.uploaded.as_ref() != Some(&c.raw) {
            backend.send(ClientOp::UploadSelfCalendar {
                events: c.raw.clone(),
            });
            c.uploaded = Some(c.raw.clone());
            if backend.is_demo() {
                let uid = m.office.self_uid.clone().unwrap_or_default();
                let events = c.events.clone();
                backend.demo_edit(|s| {
                    Arc::make_mut(&mut s.shared_calendar).insert(uid, events);
                });
            }
        }
        let now = jiff::Timestamp::now();
        let emails: Vec<String> = email.into_iter().collect();
        let current = calendar::current_event(&c.events, &emails, now);
        let mine = m.office.me().and_then(|p| p.calendar_event.clone());
        if current != mine && c.sent.as_ref() != Some(&current) {
            backend.send(ClientOp::SetCensusCalendarEvent {
                calendar_event: current.clone(),
            });
            c.sent = Some(current.clone());
            if backend.is_demo() {
                let me = m.office.me().map(|p| p.key.clone()).unwrap_or_default();
                backend.demo_edit(|s| {
                    if let Some(p) = s.people.get_mut(&me) {
                        p.calendar_event = current;
                    }
                });
            }
        }
        let uid = m.office.self_uid.clone().unwrap_or_default();
        let ids: Vec<String> = c.events.iter().map(|e| e.id.clone()).collect();
        c.announced.retain(|id| ids.contains(id));
        let due: Vec<CalendarEvent> = calendar::due(&c.events, &uid, now, &c.announced)
            .into_iter()
            .cloned()
            .collect();
        let tz = jiff::tz::TimeZone::system();
        let floor = m.office.map.current_floor_id().map(String::from);
        let mut notices = Vec::new();
        for e in due {
            m.account.calendar.announced.push(e.id.clone());
            let title = e.title_for(None);
            let line = e.reminder_line(now, &tz);
            let target = e.target(&m.space.name, floor.as_deref());
            // Opened later, maybe from another Floor: its Floor is kept.
            let action = crate::inbox::Action::Meeting {
                event: e.id.clone(),
                target: e.target(&m.space.name, None).map(Into::into),
                ends: e.end().map(|t| t.as_millisecond()),
            };
            let key = format!("meeting:{}:{}", e.id, e.start_time);
            m.push_prompt(
                PromptKind::Meeting {
                    line: line.clone(),
                    target,
                },
                e.id.clone(),
                title.clone(),
            );
            notices.push((format!("\u{1f4c5} {title}"), line, action, key));
        }
        for (title, line, action, key) in notices {
            // Kept for days: "(in 4m)" would soon be wrong.
            let body = match line.find(" (") {
                Some(i) if let Some(j) = line[i..].find(')') => {
                    format!("{}{}", &line[..i], &line[i + j + 1..])
                }
                _ => line.clone(),
            };
            let new = crate::inbox::Item::new(title, action).body(body).key(key);
            self.notify_logged(line, false, new);
        }
    }

    /// "Go to Room", "Go to" or "Join Meeting" on a meeting reminder.
    pub fn go_to_meeting(&mut self, target: MeetingTarget) {
        let backend = self.backend.clone();
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        match target {
            MeetingTarget::Zone { floor, zone } => {
                let walk = ClientOp::Command(Command::NavigateToZone { zone_id: zone });
                m.moved_by_user();
                m.follow();
                match floor {
                    Some(f) => m.join_floor(&backend, f, None, Some(walk)),
                    None => backend.send(walk),
                }
            }
            MeetingTarget::Floor(f) => {
                m.moved_by_user();
                m.join_floor(&backend, f, None, None);
            }
            MeetingTarget::KumospaceUrl(url) | MeetingTarget::Video(url) => {
                crate::web_link::open(&url);
            }
        }
    }
}

fn open_photo(path: PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            crate::os::blocking(move || load_photo(&path))
                .await
                .map_err(|e| e.to_string())?
        },
        |r| Msg::PhotoLoaded(r).into(),
    )
}

/// A dropped file while Settings is open becomes the photo to crop.
pub fn dropped_photo(path: PathBuf) -> Task<Message> {
    open_photo(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32) -> Arc<image::RgbaImage> {
        Arc::new(image::RgbaImage::from_fn(w, h, |x, _| {
            image::Rgba([(x % 256) as u8, 0, 0, 255])
        }))
    }

    #[test]
    fn crops_the_largest_centred_square_first() {
        let c = Crop::new(img(400, 200));
        assert_eq!(c.rect(), (100, 0, 200));
        let mut c = c;
        c.x = 0.0;
        c.zoom = 2.0;
        assert_eq!(c.rect(), (0, 50, 100));
        c.x = 1.0;
        c.y = 1.0;
        assert_eq!(c.rect(), (300, 100, 100));
    }

    #[test]
    fn uploads_a_320_jpeg() {
        let c = Crop::new(img(640, 480));
        let (jpeg, _) = c.jpeg().unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 320));
        assert_eq!(
            image::guess_format(&jpeg).unwrap(),
            image::ImageFormat::Jpeg
        );
    }

    #[test]
    fn profile_draft_tracks_edits() {
        let mut office = SpaceState {
            self_uid: Some("u0".into()),
            ..SpaceState::default()
        };
        Arc::make_mut(&mut office.profiles).insert(
            "u0".into(),
            UserProfile {
                job_title: Some("PM".into()),
                ..UserProfile::default()
            },
        );
        let mut d = ProfileDraft::of(&office, Some("Amy"));
        assert_eq!((d.name.as_str(), d.job.as_str()), ("Amy", "PM"));
        assert!(!d.dirty());
        d.about = "Hello".into();
        assert!(d.dirty());
        assert_eq!(d.profile().description.as_deref(), Some("Hello"));
    }
}
