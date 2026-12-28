use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Android,
    Ios,
    /// The web and desktop client: it sends no `platform`, and the server answers with the full
    /// Floor (`zones` with geometry, `furniture`, entity positions) instead of mobile's `spaceZones`.
    Web,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Android => "android",
            Platform::Ios => "ios",
            Platform::Web => "web",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectParams {
    pub ws_base_url: String,
    pub space_name: String,
    pub id_token: String,
    pub time_zone: String,
    pub platform: Platform,
    /// Restores your status across a reconnect; see `SpaceConnection::self_entity`.
    pub reconnect_as: Option<String>,
    /// An invitation's id when joining through an invite link (`inviteToken`).
    pub invite_token: Option<String>,
    /// A guest's name (`name`), from the invite link's `firstname` and `lastname`.
    pub name: Option<String>,
}

impl ConnectParams {
    pub fn url(&self) -> Result<Url, url::ParseError> {
        let mut url = Url::parse(&self.ws_base_url)?;
        url.path_segments_mut()
            .map_err(|_| url::ParseError::RelativeUrlWithCannotBeABaseBase)?
            // Not clear(): the base may carry a path (a test server's `/office`).
            .pop_if_empty()
            .push(&self.space_name);
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("timeZone", &self.time_zone)
                .append_pair("idToken", &self.id_token);
            if self.platform != Platform::Web {
                query.append_pair("platform", self.platform.as_str());
            }
            if let Some(token) = &self.invite_token {
                query.append_pair("inviteToken", token);
            }
            if let Some(entity) = &self.reconnect_as {
                // The server decodes it twice, as the web client sends it.
                query.append_pair("reconnectAs", &encode_uri_component(entity));
            }
            if let Some(name) = &self.name {
                query.append_pair("name", name);
            }
        }
        Ok(url)
    }
}

/// JavaScript's `encodeURIComponent`.
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub const CLOSE_CODE_BANNED: u16 = 4000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TeleportTarget {
    User {
        #[serde(rename = "userId")]
        user_id: String,
    },
    Zone {
        #[serde(rename = "zoneId")]
        zone_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidOp {
    #[error("bad position")]
    Position,
    #[error("availability must be available, away or focusing")]
    Availability,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PositionData")]
pub struct Position {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct PositionData {
    x: f64,
    y: f64,
}

impl TryFrom<PositionData> for Position {
    type Error = InvalidOp;

    fn try_from(p: PositionData) -> Result<Self, Self::Error> {
        Position::new(p.x, p.y)
    }
}

impl Position {
    pub fn new(x: f64, y: f64) -> Result<Self, InvalidOp> {
        if x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0 {
            Ok(Self { x, y })
        } else {
            Err(InvalidOp::Position)
        }
    }

    pub fn x(&self) -> f64 {
        self.x
    }

    pub fn y(&self) -> f64 {
        self.y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", try_from = "String")]
pub enum Availability {
    Available,
    Away,
    Focusing,
}

impl Availability {
    pub const ALL: [Availability; 3] = [
        Availability::Available,
        Availability::Away,
        Availability::Focusing,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Availability::Available => "available",
            Availability::Away => "away",
            Availability::Focusing => "focusing",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Availability::Available => "Available",
            Availability::Away => "Away",
            Availability::Focusing => "Focusing",
        }
    }
}

impl TryFrom<String> for Availability {
    type Error = InvalidOp;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl std::str::FromStr for Availability {
    type Err = InvalidOp;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "available" => Ok(Availability::Available),
            "away" => Ok(Availability::Away),
            "focusing" => Ok(Availability::Focusing),
            _ => Err(InvalidOp::Availability),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Command {
    Destination(Position),
    NavigateToZone {
        #[serde(rename = "zoneId")]
        zone_id: String,
    },
    FollowUser {
        #[serde(rename = "userId")]
        user_id: String,
    },
    StopFollowing {
        #[serde(rename = "userId", default)]
        user_id: String,
    },
    /// Stops someone following you ("Unfollow me" on their profile card).
    RemoveFollower {
        #[serde(rename = "userId")]
        user_id: String,
    },
    NavigateToUser {
        #[serde(rename = "userId")]
        user_id: String,
    },
    /// Arrow keys / WASD: `isActive` true on key down, false on key up. The server walks.
    North {
        #[serde(rename = "isActive")]
        is_active: bool,
    },
    South {
        #[serde(rename = "isActive")]
        is_active: bool,
    },
    East {
        #[serde(rename = "isActive")]
        is_active: bool,
    },
    West {
        #[serde(rename = "isActive")]
        is_active: bool,
    },
    /// Stops walking (the web client sends it when the window loses focus).
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    North,
    South,
    East,
    West,
}

impl Command {
    pub fn walk(direction: Direction, is_active: bool) -> Self {
        match direction {
            Direction::North => Command::North { is_active },
            Direction::South => Command::South { is_active },
            Direction::East => Command::East { is_active },
            Direction::West => Command::West { is_active },
        }
    }

    pub fn stop_following() -> Self {
        Command::StopFollowing {
            user_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JoinData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teleport_target: Option<TeleportTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<Position>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// The invitation you came in with, on every `join` (the web client sends it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invite_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionChatData {
    pub message: String,
    pub range: String,
    pub participant_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zone_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserStatusChange {
    pub availability: Availability,
    #[serde(default)]
    pub message: String,
    /// `"idle"` when the app changes the status because nobody is at the computer (as the
    /// official app's census shows it); left out for the user's own changes.
    #[serde(default, rename = "setBy", skip_serializing_if = "Option::is_none")]
    pub set_by: Option<String>,
}

/// A furniture item on a Floor (`roomId` is the Floor, as for Doors).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FurnitureRef {
    pub furniture_id: String,
    pub room_id: String,
}

/// A Door: the Floor (`roomId`, the web client's name for a Floor), the Zone and the wall
/// segment whose `behavior.type` is `door`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorData {
    pub room_id: String,
    pub zone_id: String,
    pub wall_segment_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "data", rename_all = "camelCase")]
pub enum ClientOp {
    Join(JoinData),
    Emote {
        emoji: String,
    },
    Chat(SessionChatData),
    RefreshDailyToken,
    Command(Command),
    SetUserStatus(UserStatusChange),
    Nudge {
        #[serde(rename = "userId")]
        user_id: String,
    },
    /// Opens a closed Door. Sent from outside the room it knocks instead: the server tells the
    /// people inside (`notification` `doorKnock`) and the sender ("You knocked on the Door").
    OpenDoor(DoorData),
    CloseDoor(DoorData),
    SetHandRaised {
        #[serde(rename = "isHandRaised")]
        is_hand_raised: bool,
    },
    /// Asks someone to follow you; they get `notification` `requestFollow {requesterId}`.
    RequestFollow {
        #[serde(rename = "userId")]
        user_id: String,
    },
    /// Tells the space your new name or photo (`{displayName?, avatarUrl?}`).
    UpdateUser(UserUpdate),
    /// Today's events of your connected calendar, as `GET /v1/calendar/events` returned them.
    UploadSelfCalendar {
        events: Vec<serde_json::Value>,
    },
    /// The meeting you are in now; without `calendarEvent` when there is none.
    SetCensusCalendarEvent {
        #[serde(
            rename = "calendarEvent",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        calendar_event: Option<crate::calendar::CensusCalendarEvent>,
    },
    /// Turns your sound off or back on ("Sound" in the dock). The web client sends the current
    /// `soundEnabled` as `isDeafened` (a toggle); the server answers with your entity's new
    /// `soundEnabled`.
    DeafenSelf {
        #[serde(rename = "isDeafened")]
        is_deafened: bool,
    },
    /// Mutes someone's microphone (members and up; "Mute" on a profile card). They get
    /// `hostMute`.
    MuteParticipant {
        /// Their census id.
        #[serde(rename = "mutedId")]
        muted_id: String,
    },
    /// Your connection as the call measures it: `good`, `low` or `very-low`
    /// ([`crate::call::NetworkQuality::wire`]); others see it as your `networkThreshold`.
    SetNetworkThreshold(String),
    /// A click on a sound effect (the server plays it, as `playSound`, to the people near it)
    /// or on a game. Too far away the server answers `error` `NOT_IN_FURNITURE_RANGE`.
    InteractFurniture(FurnitureRef),
    /// A click on a drink or food tray: the item now in your hand (one of the tray's
    /// `allowedDrinks`). Others see it as your entity's `drink`.
    FillDrink {
        #[serde(rename = "drinkType")]
        drink_type: String,
    },
    /// A click on the drink in your hand: one sip or bite of it.
    ConsumeItem,
    /// "Open for everyone nearby": the server sends `openApp {furnitureId}` to the people near
    /// you, whose client opens that furniture's app.
    PushApp(FurnitureRef),
    /// Lets someone waiting at the door in, or not (admins).
    HandlePendingAccessRequest {
        action: AccessDecision,
        /// Their census id.
        #[serde(rename = "userId")]
        user_id: String,
    },
    /// You started presenting (`presenterId`: your census id); the web client sends it once
    /// its screen share runs.
    StartScreenshare(Presenter),
    /// You stopped presenting.
    StopScreenshare(Presenter),
    /// You opened someone's presentation (or turned your pointer on in it): the server sends
    /// you the pointers in it (`cursorPositionV2`, `stampEmoji`).
    JoinScreenshare(Presenter),
    /// You closed someone's presentation.
    LeaveScreenshare(Presenter),
    /// Your pointer on a presentation, as fractions of its width and height; without `x`/`y`
    /// when it left the presentation.
    CursorPosition(crate::space::pointer::CursorData),
    /// An emoji stamped on a presentation.
    StampEmoji(crate::space::pointer::StampData),
}

/// Whose presentation: the presenter's census id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Presenter {
    pub presenter_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessDecision {
    Approve,
    Deny,
}

impl ClientOp {
    pub fn leave() -> Self {
        ClientOp::Join(JoinData::default())
    }

    pub fn to_frame(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserStatus {
    pub availability: Option<String>,
    pub message: Option<String>,
    pub set_by: Option<String>,
    /// When the availability was last changed, in ms since the epoch (the official app's
    /// "You've been away since …").
    pub availability_updated_at: Option<f64>,
}

impl UserStatus {
    pub fn idle(&self) -> bool {
        self.set_by.as_deref() == Some("idle")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CensusUser {
    pub firebase_uid: Option<String>,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub user_status: Option<UserStatus>,
    pub zone_id: Option<String>,
    pub room_name: Option<String>,
    pub is_self: Option<bool>,
    /// `pendingApproval` while the person waits to be let into the space.
    pub connection_status: Option<String>,
    /// The meeting they are in (`setCensusCalendarEvent`); one Kumo cannot read is left out
    /// rather than failing the whole census frame.
    #[serde(default, deserialize_with = "crate::calendar::lenient")]
    pub calendar_event: Option<crate::calendar::CensusCalendarEvent>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub is_deleted: bool,
    #[serde(default, rename = "self")]
    pub is_self: bool,
    pub name: Option<String>,
    pub firebase_uid: Option<String>,
    pub user_status: Option<UserStatus>,
    pub zone_id: Option<String>,
    pub room_name: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub avatar_url: Option<String>,
    /// The emoji reaction over the avatar: absent leaves it as it was, `null` clears it.
    #[serde(default, deserialize_with = "present")]
    pub emoji: Option<Option<String>>,
    /// When the hand went up: absent leaves it as it was; `null` (or 0) means lowered, which
    /// is how the server answers `setHandRaised {isHandRaised: false}`.
    #[serde(default, deserialize_with = "present")]
    pub hand_raised_timestamp: Option<Option<f64>>,
    /// `false` while the person has turned their sound off (deafened).
    pub sound_enabled: Option<bool>,
    /// `good`, `low` or `very-low`, from their call's packet loss.
    pub network_threshold: Option<String>,
    /// Whom this person follows: absent leaves it as it was, `null` means nobody.
    #[serde(default, deserialize_with = "present")]
    pub following_user_id: Option<Option<String>>,
    /// The drink or food in their hand (`{type, remaining}`): absent leaves it as it was,
    /// `null` means none. Read leniently by [`crate::space::Drink::parse`].
    #[serde(default, deserialize_with = "present")]
    pub drink: Option<Option<Value>>,
}

/// A field that may be absent (`None`), `null` (`Some(None)`) or set.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomCredentials {
    pub room_name: Option<String>,
    pub daily_token: Option<String>,
    pub daily_url: Option<String>,
}

/// The server's answer to `refreshDailyToken`: new credentials for the same Floor's call.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyCredentials {
    pub daily_token: Option<String>,
    pub daily_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ServerError {
    pub code: Option<String>,
    pub message: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastStarted {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    pub host_user_id: String,
    #[serde(default)]
    pub presenter_ids: Vec<String>,
    /// `room` (the Floor) or `space`; who sees and hears it.
    #[serde(default)]
    pub range: Option<String>,
    /// The Agora channel carrying its media: every viewer joins it as audience.
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    /// The channel's token. Never logged ([`Debug`] leaves out the app id, channel and token).
    #[serde(default)]
    pub token: Option<String>,
}

impl std::fmt::Debug for BroadcastStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BroadcastStarted")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("host_user_id", &self.host_user_id)
            .field("presenter_ids", &self.presenter_ids)
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OfficeNotification {
    Chat {
        #[serde(default)]
        range: String,
        sender_id: String,
        #[serde(default)]
        sender_name: Option<String>,
        message: String,
    },
    Private {
        sender_id: String,
        #[serde(default)]
        recipient_id: Option<String>,
        #[serde(default)]
        sender_name: Option<String>,
        message: String,
    },
    DoorKnock {
        #[serde(default)]
        sender_id: Option<String>,
        #[serde(default)]
        sender_name: Option<String>,
        /// The Floor, the Zone and the Door knocked on, and the knocker's name.
        #[serde(default)]
        room_id: Option<String>,
        #[serde(default)]
        zone_id: Option<String>,
        #[serde(default)]
        wall_segment_id: Option<String>,
        #[serde(default)]
        user_name: Option<String>,
    },
    RequestFollow {
        requester_id: String,
    },
    Nudge {
        #[serde(default)]
        sender_id: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", content = "data", rename_all = "camelCase")]
pub enum ServerOp {
    Config(Value),
    Census(HashMap<String, Option<CensusUser>>),
    Entities(Vec<Entity>),
    SpaceZones(HashMap<String, Option<Value>>),
    /// Web protocol: the Zones of the current Floor with geometry, as `{created, updated, deleted}`.
    Zones(Value),
    /// Web protocol: every furniture item of the current Floor, `{furniture: [...]}`.
    Furniture(Value),
    Room(RoomCredentials),
    RefreshDailyToken(DailyCredentials),
    Error(ServerError),
    Notification(Value),
    UserSettings(Value),
    HostMute(Option<Value>),
    GuestTimeLimitReached(Option<Value>),
    PlaySound(Value),
    BroadcastStarted(BroadcastStarted),
    BroadcastEnded(Option<Value>),
    /// Everyone's events of today, `{firebaseUid: [event]}`.
    SharedCalendar(Value),
    /// Everyone's profile fields, `{firebaseUid: {phoneNumber, jobTitle, description}}`.
    UserProfiles(Value),
    /// One person's new profile, `{firebaseUid, phoneNumber, jobTitle, description}`.
    UpdateUserProfile(Value),
    /// Someone near you opened a furniture app for everyone (`pushApp`).
    #[serde(rename_all = "camelCase")]
    OpenApp {
        furniture_id: String,
    },
    /// Pointers on presentations you joined: `[{presenterId, userId, cursorPositions}]`.
    CursorPositionV2(Vec<crate::space::pointer::CursorUpdate>),
    /// An emoji stamped on a presentation you joined.
    StampEmoji(crate::space::pointer::Stamp),
    #[serde(skip)]
    Unknown {
        op: String,
    },
}

const KNOWN_SERVER_OPS: &[&str] = &[
    "config",
    "census",
    "entities",
    "spaceZones",
    "zones",
    "furniture",
    "room",
    "refreshDailyToken",
    "error",
    "notification",
    "userSettings",
    "hostMute",
    "guestTimeLimitReached",
    "playSound",
    "broadcastStarted",
    "broadcastEnded",
    "sharedCalendar",
    "userProfiles",
    "updateUserProfile",
    "openApp",
    "cursorPositionV2",
    "stampEmoji",
];

#[derive(Deserialize)]
struct RawFrame {
    op: String,
}

impl ServerOp {
    pub fn parse(frame: &str) -> Result<Self, serde_json::Error> {
        let raw: RawFrame = serde_json::from_str(frame)?;
        if KNOWN_SERVER_OPS.contains(&raw.op.as_str()) {
            serde_json::from_str(frame)
        } else {
            Ok(ServerOp::Unknown { op: raw.op })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_connect_url() {
        let params = ConnectParams {
            ws_base_url: "wss://ws.kumospace.com".into(),
            space_name: "acme-office".into(),
            id_token: "tok".into(),
            time_zone: "Europe/Kyiv".into(),
            platform: Platform::Ios,
            reconnect_as: None,
            invite_token: None,
            name: None,
        };
        assert_eq!(
            params.url().unwrap().as_str(),
            "wss://ws.kumospace.com/acme-office?timeZone=Europe%2FKyiv&idToken=tok&platform=ios"
        );
        let guest = ConnectParams {
            platform: Platform::Web,
            invite_token: Some("inv1".into()),
            name: Some("Amy Lee".into()),
            ..params
        };
        assert_eq!(
            guest.url().unwrap().as_str(),
            "wss://ws.kumospace.com/acme-office?timeZone=Europe%2FKyiv&idToken=tok&inviteToken=inv1&name=Amy+Lee"
        );
        let back = ConnectParams {
            platform: Platform::Web,
            reconnect_as: Some(r#"{"id":"e 1"}"#.into()),
            ..guest.clone()
        };
        let url = back.url().unwrap();
        assert!(
            url.as_str().ends_with(
                "&reconnectAs=%257B%2522id%2522%253A%2522e%25201%2522%257D&name=Amy+Lee"
            ),
            "{url}"
        );
        let once = url
            .query_pairs()
            .find(|(k, _)| k == "reconnectAs")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(once, "%7B%22id%22%3A%22e%201%22%7D");
        for base in ["ws://h:1/office", "ws://h:1/office/"] {
            let at = ConnectParams {
                ws_base_url: base.into(),
                ..back.clone()
            };
            assert_eq!(at.url().unwrap().path(), "/office/acme-office", "{base}");
        }
    }

    #[test]
    fn serializes_client_ops() {
        let join = ClientOp::Join(JoinData {
            room_name: Some("floor-1".into()),
            teleport_target: Some(TeleportTarget::Zone {
                zone_id: "z1".into(),
            }),
            destination: None,
            password: None,
            invite_token: Some("inv1".into()),
        });
        assert_eq!(
            join.to_frame(),
            r#"{"op":"join","data":{"roomName":"floor-1","teleportTarget":{"type":"zone","zoneId":"z1"},"inviteToken":"inv1"}}"#
        );
        assert_eq!(ClientOp::leave().to_frame(), r#"{"op":"join","data":{}}"#);
        assert_eq!(
            ClientOp::RefreshDailyToken.to_frame(),
            r#"{"op":"refreshDailyToken"}"#
        );
    }

    #[test]
    fn call_ops_match_the_web_client() {
        round_trip(
            ClientOp::DeafenSelf { is_deafened: true },
            r#"{"op":"deafenSelf","data":{"isDeafened":true}}"#,
        );
        round_trip(
            ClientOp::MuteParticipant {
                muted_id: "c-amy".into(),
            },
            r#"{"op":"muteParticipant","data":{"mutedId":"c-amy"}}"#,
        );
        round_trip(
            ClientOp::SetNetworkThreshold("very-low".into()),
            r#"{"op":"setNetworkThreshold","data":"very-low"}"#,
        );
        let e: Entity =
            serde_json::from_str(r#"{"id":"c1","soundEnabled":false,"networkThreshold":"low"}"#)
                .unwrap();
        assert_eq!(e.sound_enabled, Some(false));
        assert_eq!(e.network_threshold.as_deref(), Some("low"));
    }

    #[test]
    fn drink_ops_match_the_web_client() {
        round_trip(
            ClientOp::FillDrink {
                drink_type: "coffee".into(),
            },
            r#"{"op":"fillDrink","data":{"drinkType":"coffee"}}"#,
        );
        round_trip(ClientOp::ConsumeItem, r#"{"op":"consumeItem"}"#);
        let e: Entity =
            serde_json::from_str(r#"{"id":"c1","drink":{"type":"beer","remaining":0.6}}"#).unwrap();
        assert_eq!(
            e.drink,
            Some(Some(serde_json::json!({"type": "beer", "remaining": 0.6})))
        );
        let e: Entity = serde_json::from_str(r#"{"id":"c1","drink":null}"#).unwrap();
        assert_eq!(e.drink, Some(None));
        let e: Entity = serde_json::from_str(r#"{"id":"c1"}"#).unwrap();
        assert_eq!(e.drink, None);
    }

    fn round_trip(op: ClientOp, frame: &str) {
        assert_eq!(op.to_frame(), frame);
        assert_eq!(serde_json::from_str::<ClientOp>(frame).unwrap(), op);
    }

    #[test]
    fn round_trips_office_commands() {
        round_trip(
            ClientOp::Command(Command::Destination(Position::new(120.5, 40.0).unwrap())),
            r#"{"op":"command","data":{"action":"destination","x":120.5,"y":40.0}}"#,
        );
        round_trip(
            ClientOp::Command(Command::NavigateToZone {
                zone_id: "z1".into(),
            }),
            r#"{"op":"command","data":{"action":"navigateToZone","zoneId":"z1"}}"#,
        );
        round_trip(
            ClientOp::Command(Command::FollowUser {
                user_id: "c1".into(),
            }),
            r#"{"op":"command","data":{"action":"followUser","userId":"c1"}}"#,
        );
        round_trip(
            ClientOp::Command(Command::stop_following()),
            r#"{"op":"command","data":{"action":"stopFollowing","userId":""}}"#,
        );
        round_trip(
            ClientOp::SetUserStatus(UserStatusChange {
                availability: Availability::Focusing,
                message: "deep work".into(),
                set_by: None,
            }),
            r#"{"op":"setUserStatus","data":{"availability":"focusing","message":"deep work"}}"#,
        );
        round_trip(
            ClientOp::SetUserStatus(UserStatusChange {
                availability: Availability::Away,
                message: String::new(),
                set_by: Some("idle".into()),
            }),
            r#"{"op":"setUserStatus","data":{"availability":"away","message":"","setBy":"idle"}}"#,
        );
        round_trip(
            ClientOp::Nudge {
                user_id: "c1".into(),
            },
            r#"{"op":"nudge","data":{"userId":"c1"}}"#,
        );
        round_trip(
            ClientOp::Join(JoinData {
                room_name: Some("f2".into()),
                destination: Some(Position::new(10.0, 20.0).unwrap()),
                ..JoinData::default()
            }),
            r#"{"op":"join","data":{"roomName":"f2","destination":{"x":10.0,"y":20.0}}}"#,
        );
        round_trip(ClientOp::RefreshDailyToken, r#"{"op":"refreshDailyToken"}"#);
        round_trip(
            ClientOp::Command(Command::walk(Direction::North, true)),
            r#"{"op":"command","data":{"action":"north","isActive":true}}"#,
        );
        round_trip(
            ClientOp::Command(Command::walk(Direction::West, false)),
            r#"{"op":"command","data":{"action":"west","isActive":false}}"#,
        );
        round_trip(
            ClientOp::Command(Command::Cancel),
            r#"{"op":"command","data":{"action":"cancel"}}"#,
        );
    }

    #[test]
    fn round_trips_door_follow_and_hand_ops() {
        let door = DoorData {
            room_id: "f1".into(),
            zone_id: "z1".into(),
            wall_segment_id: "w1".into(),
        };
        round_trip(
            ClientOp::OpenDoor(door.clone()),
            r#"{"op":"openDoor","data":{"roomId":"f1","zoneId":"z1","wallSegmentId":"w1"}}"#,
        );
        round_trip(
            ClientOp::CloseDoor(door),
            r#"{"op":"closeDoor","data":{"roomId":"f1","zoneId":"z1","wallSegmentId":"w1"}}"#,
        );
        round_trip(
            ClientOp::SetHandRaised {
                is_hand_raised: true,
            },
            r#"{"op":"setHandRaised","data":{"isHandRaised":true}}"#,
        );
        round_trip(
            ClientOp::RequestFollow {
                user_id: "c1".into(),
            },
            r#"{"op":"requestFollow","data":{"userId":"c1"}}"#,
        );
        round_trip(
            ClientOp::Command(Command::RemoveFollower {
                user_id: "c1".into(),
            }),
            r#"{"op":"command","data":{"action":"removeFollower","userId":"c1"}}"#,
        );
        round_trip(
            ClientOp::Command(Command::StopFollowing {
                user_id: "c1".into(),
            }),
            r#"{"op":"command","data":{"action":"stopFollowing","userId":"c1"}}"#,
        );
        round_trip(
            ClientOp::Join(JoinData {
                room_name: Some("f2".into()),
                password: Some("hunter2".into()),
                ..JoinData::default()
            }),
            r#"{"op":"join","data":{"roomName":"f2","password":"hunter2"}}"#,
        );
    }

    #[test]
    fn round_trips_furniture_ops() {
        let item = FurnitureRef {
            furniture_id: "f1".into(),
            room_id: "floor1".into(),
        };
        round_trip(
            ClientOp::InteractFurniture(item.clone()),
            r#"{"op":"interactFurniture","data":{"furnitureId":"f1","roomId":"floor1"}}"#,
        );
        round_trip(
            ClientOp::PushApp(item),
            r#"{"op":"pushApp","data":{"furnitureId":"f1","roomId":"floor1"}}"#,
        );
        assert_eq!(
            ServerOp::parse(r#"{"op":"openApp","data":{"furnitureId":"f9"}}"#).unwrap(),
            ServerOp::OpenApp {
                furniture_id: "f9".into()
            }
        );
    }

    #[test]
    fn the_server_answers_a_token_refresh_with_an_op_of_the_same_name() {
        assert_eq!(
            ServerOp::parse(
                r#"{"op":"refreshDailyToken","data":{"dailyToken":"t","dailyUrl":"https://x.daily.co/r"}}"#
            )
            .unwrap(),
            ServerOp::RefreshDailyToken(DailyCredentials {
                daily_token: Some("t".into()),
                daily_url: Some("https://x.daily.co/r".into()),
            })
        );
    }

    #[test]
    fn entities_tell_absent_from_null_hand_and_emoji() {
        let parse = |v: serde_json::Value| serde_json::from_value::<Entity>(v).unwrap();
        let e = parse(serde_json::json!({"id": "a"}));
        assert_eq!((e.hand_raised_timestamp, e.emoji), (None, None));
        let e = parse(serde_json::json!({"id": "a", "handRaisedTimestamp": null, "emoji": null}));
        assert_eq!((e.hand_raised_timestamp, e.emoji), (Some(None), Some(None)));
        let e = parse(serde_json::json!({"id": "a", "handRaisedTimestamp": 1.7e12, "emoji": "👋"}));
        assert_eq!(e.hand_raised_timestamp, Some(Some(1.7e12)));
        assert_eq!(e.emoji, Some(Some("👋".into())));
    }

    #[test]
    fn entities_tell_absent_from_null_following() {
        let parse = |v: serde_json::Value| serde_json::from_value::<Entity>(v).unwrap();
        assert_eq!(
            parse(serde_json::json!({"id": "a"})).following_user_id,
            None
        );
        assert_eq!(
            parse(serde_json::json!({"id": "a", "followingUserId": null})).following_user_id,
            Some(None)
        );
        assert_eq!(
            parse(serde_json::json!({"id": "a", "followingUserId": "b"})).following_user_id,
            Some(Some("b".into()))
        );
    }

    #[test]
    fn web_platform_sends_no_platform() {
        let params = ConnectParams {
            ws_base_url: "wss://ws.kumospace.com".into(),
            space_name: "acme".into(),
            id_token: "tok".into(),
            time_zone: "UTC".into(),
            platform: Platform::Web,
            reconnect_as: None,
            invite_token: None,
            name: None,
        };
        assert_eq!(
            params.url().unwrap().as_str(),
            "wss://ws.kumospace.com/acme?timeZone=UTC&idToken=tok"
        );
    }

    #[test]
    fn rejects_invalid_commands() {
        assert_eq!(Position::new(-1.0, 0.0), Err(InvalidOp::Position));
        assert_eq!(Position::new(f64::NAN, 0.0), Err(InvalidOp::Position));
        assert_eq!("busy".parse::<Availability>(), Err(InvalidOp::Availability));
        assert_eq!("away".parse::<Availability>(), Ok(Availability::Away));
        assert!(
            serde_json::from_str::<ClientOp>(
                r#"{"op":"command","data":{"action":"destination","x":-5,"y":1}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<ClientOp>(r#"{"op":"command","data":{"action":"fly"}}"#)
                .is_err()
        );
    }

    #[test]
    fn parses_server_ops() {
        let census = ServerOp::parse(
            r#"{"op":"census","data":{"u1":{"name":"Amy","userStatus":{"availability":"away"}},"u2":null}}"#,
        )
        .unwrap();
        let ServerOp::Census(map) = census else {
            panic!("expected census")
        };
        assert_eq!(map["u1"].as_ref().unwrap().name.as_deref(), Some("Amy"));
        assert!(map["u2"].is_none());

        let entities = ServerOp::parse(
            r#"{"op":"entities","data":[{"id":"e1","type":"user","self":true,"zoneId":"z1","x":10.5}]}"#,
        )
        .unwrap();
        let ServerOp::Entities(list) = entities else {
            panic!("expected entities")
        };
        assert!(list[0].is_self);

        assert_eq!(
            ServerOp::parse(r#"{"op":"confetti"}"#).unwrap(),
            ServerOp::Unknown {
                op: "confetti".into()
            }
        );
        assert!(matches!(
            ServerOp::parse(r#"{"op":"furniture","data":{"furniture":[]}}"#).unwrap(),
            ServerOp::Furniture(_)
        ));
        assert_eq!(
            ServerOp::parse(r#"{"op":"hostMute"}"#).unwrap(),
            ServerOp::HostMute(None)
        );
    }

    #[test]
    fn parses_broadcast_ops() {
        assert_eq!(
            ServerOp::parse(
                r#"{"op":"broadcastStarted","data":{"id":"b1","type":"screen","hostUserId":"c-amy","presenterIds":["c-amy"],"range":"space"}}"#
            )
            .unwrap(),
            ServerOp::BroadcastStarted(BroadcastStarted {
                id: Some("b1".into()),
                kind: Some("screen".into()),
                host_user_id: "c-amy".into(),
                presenter_ids: vec!["c-amy".into()],
                range: Some("space".into()),
                app_id: None,
                channel: None,
                token: None,
            })
        );
        let ServerOp::BroadcastStarted(b) = ServerOp::parse(
            r#"{"op":"broadcastStarted","data":{"id":"b1","type":"camera","hostUserId":"c-amy","presenterIds":[],"appId":"APP","channel":"ch-1","token":"SECRET"}}"#,
        )
        .unwrap() else {
            panic!("not a broadcast");
        };
        assert_eq!(
            (
                b.app_id.as_deref(),
                b.channel.as_deref(),
                b.token.as_deref()
            ),
            (Some("APP"), Some("ch-1"), Some("SECRET"))
        );
        let shown = format!("{b:?}");
        assert!(!shown.contains("SECRET") && !shown.contains("ch-1") && !shown.contains("APP"));
        assert!(matches!(
            ServerOp::parse(r#"{"op":"broadcastEnded","data":{"broadcastId":"b1"}}"#).unwrap(),
            ServerOp::BroadcastEnded(Some(_))
        ));
    }

    #[test]
    fn parses_office_notifications() {
        let parse = |v: serde_json::Value| serde_json::from_value::<OfficeNotification>(v).unwrap();
        assert_eq!(
            parse(
                serde_json::json!({"type":"chat","range":"space","senderId":"c1","message":"hi","id":"m1"})
            ),
            OfficeNotification::Chat {
                range: "space".into(),
                sender_id: "c1".into(),
                sender_name: None,
                message: "hi".into(),
            }
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"private","senderId":"c1","recipientId":"c-me","message":"psst"})
            ),
            OfficeNotification::Private {
                sender_id: "c1".into(),
                recipient_id: Some("c-me".into()),
                sender_name: None,
                message: "psst".into(),
            }
        );
        assert_eq!(
            parse(serde_json::json!({"type":"doorKnock","senderId":"c1"})),
            OfficeNotification::DoorKnock {
                sender_id: Some("c1".into()),
                sender_name: None,
                room_id: None,
                zone_id: None,
                wall_segment_id: None,
                user_name: None,
            }
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"doorKnock","senderId":"c1","roomId":"f1",
                "zoneId":"z1","wallSegmentId":"w1","userName":"Amy"})
            ),
            OfficeNotification::DoorKnock {
                sender_id: Some("c1".into()),
                sender_name: None,
                room_id: Some("f1".into()),
                zone_id: Some("z1".into()),
                wall_segment_id: Some("w1".into()),
                user_name: Some("Amy".into()),
            }
        );
        assert_eq!(
            parse(serde_json::json!({"type":"requestFollow","requesterId":"c2"})),
            OfficeNotification::RequestFollow {
                requester_id: "c2".into()
            }
        );
        assert_eq!(
            parse(serde_json::json!({"type":"enter","message":"Amy joined the Floor"})),
            OfficeNotification::Other
        );
    }
}
