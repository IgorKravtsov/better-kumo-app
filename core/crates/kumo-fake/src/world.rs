//! What the fake Kumospace knows: one space with its Floors and rooms, the people in it, and
//! the chat's conversations. Tests build one (or take [`World::default`]), change it through
//! [`crate::Fake`]'s methods, and read it back to check what the app did.

use std::collections::BTreeMap;

use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct Space {
    /// The URL name (`kumospace.com/<name>`).
    pub name: String,
    pub uid: String,
    pub display_name: String,
}

/// The signed-in account.
#[derive(Debug, Clone)]
pub struct Account {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone)]
pub struct Floor {
    pub id: String,
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub rooms: Vec<Room>,
}

#[derive(Debug, Clone)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Room {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

#[derive(Debug, Clone)]
pub struct Person {
    /// The census key and entity id.
    pub key: String,
    /// The Firebase uid: Sendbird's user id too.
    pub uid: String,
    pub name: String,
    /// The Floor they are on; `None` while connected but on no Floor yet.
    pub floor: Option<String>,
    pub x: f64,
    pub y: f64,
    pub availability: String,
    pub message: String,
    pub emoji: Option<String>,
    pub hand_raised: bool,
}

impl Person {
    pub fn new(key: &str, uid: &str, name: &str) -> Self {
        Self {
            key: key.into(),
            uid: uid.into(),
            name: name.into(),
            floor: None,
            x: 0.0,
            y: 0.0,
            availability: "available".into(),
            message: String::new(),
            emoji: None,
            hand_raised: false,
        }
    }

    pub fn on(mut self, floor: &str, x: f64, y: f64) -> Self {
        self.floor = Some(floor.into());
        self.x = x;
        self.y = y;
        self
    }

    pub fn status(mut self, availability: &str) -> Self {
        self.availability = availability.into();
        self
    }
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub url: String,
    pub name: String,
    /// `user` (a direct message), `group_dms` or `custom` (a channel).
    pub custom_type: String,
    /// Members' uids.
    pub members: Vec<String>,
    pub messages: Vec<Message>,
    /// When the signed-in user last read it (ms).
    pub read_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub id: i64,
    /// The sender's uid.
    pub sender: String,
    pub text: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub parent_id: Option<i64>,
    /// Reaction key → uids.
    pub reactions: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct World {
    pub space: Space,
    pub account: Account,
    /// You: `me.uid` is the account's.
    pub me: Person,
    pub others: Vec<Person>,
    pub floors: Vec<Floor>,
    pub channels: Vec<Channel>,
    pub(crate) next_id: i64,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Default for World {
    /// A small office: the "Main" Floor with three rooms, Amy and Bob in Rose Office, Cleo
    /// focusing in Oak Room, Dan away on "Second" Floor; a direct message from Amy and the
    /// `general` channel.
    fn default() -> Self {
        let room = |id: &str, name: &str, x: f64, y: f64| Room {
            id: id.into(),
            name: name.into(),
            x,
            y,
            width: 600.0,
            height: 450.0,
        };
        let floors = vec![
            Floor {
                id: "main".into(),
                name: "Main".into(),
                width: 2400.0,
                height: 1600.0,
                rooms: vec![
                    room("rose", "Rose Office", 200.0, 150.0),
                    room("oak", "Oak Room", 900.0, 150.0),
                    room("lounge", "Lounge", 900.0, 1000.0),
                ],
            },
            Floor {
                id: "second".into(),
                name: "Second".into(),
                width: 2000.0,
                height: 1400.0,
                rooms: vec![room("pine", "Pine Room", 200.0, 150.0)],
            },
        ];
        let space = Space {
            name: "e2e-office".into(),
            uid: "e2e".into(),
            display_name: "E2E Office".into(),
        };
        let me = Person::new("me", "u-me", "Test User");
        let others = vec![
            Person::new("amy", "u-amy", "Amy Lee").on("main", 400.0, 350.0),
            Person::new("bob", "u-bob", "Bob Stone").on("main", 520.0, 380.0),
            Person::new("cleo", "u-cleo", "Cleo Park")
                .on("main", 1150.0, 350.0)
                .status("focusing"),
            Person::new("dan", "u-dan", "Dan Ruiz")
                .on("second", 400.0, 400.0)
                .status("away"),
        ];
        let start = now_ms() - 3_600_000;
        let mut world = Self {
            space,
            account: Account {
                email: "test@e2e.invalid".into(),
                password: "e2e-password".into(),
            },
            me,
            others,
            floors,
            channels: Vec::new(),
            next_id: 1000,
        };
        let dm = world.dm_url("u-amy");
        world.channels.push(Channel {
            url: dm.clone(),
            name: String::new(),
            custom_type: "user".into(),
            members: vec!["u-me".into(), "u-amy".into()],
            messages: Vec::new(),
            read_at: start + 60_000,
            created_at: start,
        });
        world.channels.push(Channel {
            url: format!("{}_custom_general", world.space.uid),
            name: format!("general | {}", world.space.display_name),
            custom_type: "custom".into(),
            members: vec![
                "u-me".into(),
                "u-amy".into(),
                "u-bob".into(),
                "u-cleo".into(),
            ],
            messages: Vec::new(),
            read_at: now_ms(),
            created_at: start,
        });
        world.add_message(
            &dm,
            "u-amy",
            "Morning! Did you see the release notes?",
            start,
            None,
        );
        world.add_message(&dm, "u-me", "Not yet, reading now", start + 30_000, None);
        world.add_message(
            &dm,
            "u-amy",
            "Ping me when you're done",
            start + 120_000,
            None,
        );
        let general = format!("{}_custom_general", world.space.uid);
        world.add_message(
            &general,
            "u-bob",
            "Standup in 10 minutes",
            start + 10_000,
            None,
        );
        world
    }
}

impl World {
    /// The direct message's URL with `uid`, as Kumospace names it.
    pub fn dm_url(&self, uid: &str) -> String {
        let mut uids = [self.me.uid.as_str(), uid];
        uids.sort();
        format!("{}_{}_{}", self.space.uid, uids[0], uids[1])
    }

    pub fn everyone(&self) -> impl Iterator<Item = &Person> {
        std::iter::once(&self.me).chain(self.others.iter())
    }

    pub fn person(&self, key_or_uid: &str) -> Option<&Person> {
        self.everyone()
            .find(|p| p.key == key_or_uid || p.uid == key_or_uid)
    }

    pub fn person_mut(&mut self, key_or_uid: &str) -> Option<&mut Person> {
        if self.me.key == key_or_uid || self.me.uid == key_or_uid {
            return Some(&mut self.me);
        }
        self.others
            .iter_mut()
            .find(|p| p.key == key_or_uid || p.uid == key_or_uid)
    }

    pub fn floor(&self, id: &str) -> Option<&Floor> {
        self.floors.iter().find(|f| f.id == id)
    }

    pub fn room(&self, id: &str) -> Option<(&Floor, &Room)> {
        self.floors
            .iter()
            .find_map(|f| f.rooms.iter().find(|r| r.id == id).map(|r| (f, r)))
    }

    pub fn room_of(&self, person: &Person) -> Option<&Room> {
        let floor = self.floor(person.floor.as_deref()?)?;
        floor.rooms.iter().find(|r| r.contains(person.x, person.y))
    }

    pub fn channel(&self, url: &str) -> Option<&Channel> {
        self.channels.iter().find(|c| c.url == url)
    }

    pub(crate) fn channel_mut(&mut self, url: &str) -> Option<&mut Channel> {
        self.channels.iter_mut().find(|c| c.url == url)
    }

    pub fn add_message(
        &mut self,
        url: &str,
        sender: &str,
        text: &str,
        at: i64,
        parent: Option<i64>,
    ) -> Option<Message> {
        self.next_id += 1;
        let message = Message {
            id: self.next_id,
            sender: sender.into(),
            text: text.into(),
            created_at: at,
            updated_at: at,
            parent_id: parent,
            reactions: BTreeMap::new(),
        };
        let channel = self.channel_mut(url)?;
        channel.messages.push(message.clone());
        Some(message)
    }

    // ---- The wire forms of the office (Kumospace's WebSocket) ----

    pub(crate) fn config_json(&self) -> Value {
        let mut roles = serde_json::Map::new();
        roles.insert(self.me.uid.clone(), json!("owner"));
        for p in &self.others {
            roles.insert(p.uid.clone(), json!("member"));
        }
        json!({
            "uid": self.space.uid,
            "name": self.space.name,
            "displayName": self.space.display_name,
            "ownerId": self.me.uid,
            "userRoles": roles,
            "rooms": self.floors.iter().map(|f| json!({
                "id": f.id, "displayName": f.name, "width": f.width, "height": f.height,
                "audioRange": 400
            })).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn census_entry(&self, p: &Person) -> Value {
        json!({
            "firebaseUid": p.uid,
            "name": p.name,
            "userStatus": {"availability": p.availability, "message": p.message},
            "zoneId": self.room_of(p).map(|r| r.id.clone()),
            "roomName": p.floor,
            "isSelf": p.key == self.me.key,
        })
    }

    pub(crate) fn census_json(&self) -> Value {
        Value::Object(
            self.everyone()
                .map(|p| (p.key.clone(), self.census_entry(p)))
                .collect(),
        )
    }

    pub(crate) fn entity_json(&self, p: &Person) -> Value {
        json!({
            "id": p.key,
            "type": "user",
            "name": p.name,
            "firebaseUid": p.uid,
            "x": p.x,
            "y": p.y,
            "zoneId": self.room_of(p).map(|r| r.id.clone()),
            "roomName": p.floor,
            "userStatus": {"availability": p.availability, "message": p.message},
            "self": p.key == self.me.key,
            "emoji": p.emoji,
            "handRaisedTimestamp": p.hand_raised.then(|| now_ms() as f64),
        })
    }

    pub(crate) fn entities_json(&self, floor: &str) -> Value {
        Value::Array(
            self.everyone()
                .filter(|p| p.floor.as_deref() == Some(floor))
                .map(|p| self.entity_json(p))
                .collect(),
        )
    }

    pub(crate) fn zones_json(&self, floor: &str) -> Value {
        let created: serde_json::Map<String, Value> = self
            .floor(floor)
            .map(|f| {
                f.rooms
                    .iter()
                    .map(|r| {
                        (
                            r.id.clone(),
                            json!({
                                "id": r.id, "x": r.x, "y": r.y, "width": r.width,
                                "height": r.height, "displayName": r.name, "status": "open",
                                "type": "office", "wallSegments": []
                            }),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        json!({ "created": created })
    }

    // ---- Sendbird's wire forms ----

    pub(crate) fn sb_user(&self, uid: &str) -> Value {
        let name = self.person(uid).map_or(uid, |p| p.name.as_str());
        json!({"user_id": uid, "nickname": name, "profile_url": ""})
    }

    pub(crate) fn sb_message(&self, channel: &Channel, m: &Message) -> Value {
        let replies: Vec<&Message> = channel
            .messages
            .iter()
            .filter(|r| r.parent_id == Some(m.id))
            .collect();
        json!({
            "message_id": m.id,
            "type": "MESG",
            "channel_url": channel.url,
            "channel_type": "group",
            "message": m.text,
            "user": self.sb_user(&m.sender),
            "created_at": m.created_at,
            "updated_at": if m.updated_at == m.created_at { 0 } else { m.updated_at },
            "custom_type": "",
            "data": "",
            "parent_message_id": m.parent_id.unwrap_or(0),
            "thread_info": {
                "reply_count": replies.len(),
                "last_replied_at": replies.iter().map(|r| r.created_at).max().unwrap_or(0),
            },
            "reactions": m.reactions.iter().map(|(key, uids)| json!({
                "key": key, "user_ids": uids, "updated_at": m.updated_at
            })).collect::<Vec<_>>(),
        })
    }

    pub fn unread(&self, channel: &Channel) -> usize {
        channel
            .messages
            .iter()
            .filter(|m| m.parent_id.is_none() && m.sender != self.me.uid)
            .filter(|m| m.created_at > channel.read_at)
            .count()
    }

    pub(crate) fn sb_channel(&self, c: &Channel) -> Value {
        let last = c.messages.iter().rfind(|m| m.parent_id.is_none());
        json!({
            "channel_url": c.url,
            "name": c.name,
            "cover_url": "",
            "custom_type": c.custom_type,
            "data": "",
            "freeze": false,
            "created_at": c.created_at / 1000,
            "member_count": c.members.len(),
            "unread_message_count": self.unread(c),
            "unread_mention_count": 0,
            "last_message": last.map(|m| self.sb_message(c, m)),
            "members": c.members.iter().map(|uid| {
                let mut u = self.sb_user(uid);
                u["is_online"] = json!(true);
                u["state"] = json!("joined");
                u
            }).collect::<Vec<_>>(),
            "metadata": {"spaceUid": self.space.uid},
        })
    }
}
