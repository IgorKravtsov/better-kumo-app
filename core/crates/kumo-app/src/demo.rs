//! Offline Floor for development: `KUMO_DEMO_FLOOR=<dir> kumo` draws a Floor from JSON dumps of
//! the Kumospace desktop app's Redux store (`space.spaceConfig`, `space.zones`,
//! `space.furniture`, `users.usersMap`, as `kumo-cdp.mjs state <path>` prints them), without
//! signing in or connecting. Nothing is sent anywhere.

use std::path::Path;

use kumo_core::ClientOp;
use kumo_core::chat::{ChannelRow, MemberRow, MessageRow, MessageState, ReactionRow};
use kumo_core::space::SpaceState;
use kumo_core::ws::{Command, ServerOp};
use serde_json::{Value, json};

pub const ENV: &str = "KUMO_DEMO_FLOOR";

pub fn dir() -> Option<std::path::PathBuf> {
    std::env::var_os(ENV).map(Into::into)
}

fn read(dir: &Path, name: &str) -> Value {
    std::fs::read_to_string(dir.join(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn op(name: &str, data: Value) -> Option<ServerOp> {
    ServerOp::parse(&json!({"op": name, "data": data}).to_string()).ok()
}

pub fn load(dir: &Path) -> SpaceState {
    let mut state = SpaceState {
        connected: true,
        ..SpaceState::default()
    };
    let users = read(dir, "usersMap.json");
    let entities: Vec<Value> = users
        .as_object()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    let census: serde_json::Map<String, Value> = entities
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?.to_string(), e.clone())))
        .collect();
    let furniture: Vec<Value> = read(dir, "furniture.json")
        .as_object()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    let ops = [
        op("config", read(dir, "spaceConfig.json")),
        op("census", Value::Object(census)),
        op("entities", Value::Array(entities)),
        op("zones", json!({"created": read(dir, "zones.json")})),
        op("furniture", json!({"furniture": furniture})),
    ];
    for op in ops.into_iter().flatten() {
        state.apply(op);
    }
    state
}

/// Plays the server's part for what the user does on the demo Floor: Doors open and close,
/// hands go up, follows start and stop, and walking jumps to the spot. Returns whether the
/// office changed.
pub fn echo(state: &mut SpaceState, op: &ClientOp) -> bool {
    let me = state.map.self_id.clone().unwrap_or_default();
    match op {
        ClientOp::OpenDoor(d) | ClientOp::CloseDoor(d) => {
            let open = matches!(op, ClientOp::OpenDoor(_));
            let inside = state.map.me().and_then(|a| a.zone_id.as_deref()) == Some(&d.zone_id);
            if open && !inside {
                // A knock: nobody is behind a demo Door.
                return false;
            }
            if let Some(z) = std::sync::Arc::make_mut(&mut state.map.zones).get_mut(&d.zone_id) {
                z.open = open;
            }
            if let Some(z) = state.zones.get_mut(&d.zone_id) {
                z.open = open;
            }
            true
        }
        ClientOp::SetHandRaised { is_hand_raised } => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.hand_raised = *is_hand_raised)
            .is_some(),
        ClientOp::Command(Command::FollowUser { user_id }) => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.following = Some(user_id.clone()))
            .is_some(),
        ClientOp::Command(Command::StopFollowing { .. }) => state
            .map
            .avatars
            .get_mut(&me)
            .map(|a| a.following = None)
            .is_some(),
        ClientOp::Command(Command::RemoveFollower { user_id }) => state
            .map
            .avatars
            .get_mut(user_id)
            .map(|a| a.following = None)
            .is_some(),
        ClientOp::Command(Command::Destination(p)) => {
            let zone = state.map.zone_at(p.x(), p.y()).map(|z| z.id.clone());
            state
                .map
                .avatars
                .get_mut(&me)
                .map(|a| {
                    (a.x, a.y) = (p.x(), p.y());
                    a.zone_id = zone;
                })
                .is_some()
        }
        _ => false,
    }
}

/// A made-up chat for screenshots and UI work. No real people or messages.
pub const SELF_ID: &str = "demo-me";

fn member(id: &str, name: &str) -> MemberRow {
    MemberRow {
        user_id: id.into(),
        nickname: name.into(),
        profile_url: String::new(),
        is_online: true,
    }
}

pub fn channels() -> Vec<ChannelRow> {
    let me = member(SELF_ID, "You");
    let ch = |url: &str,
              kind: &str,
              title: &str,
              unread: u64,
              mentions: u64,
              at: i64,
              members: Vec<MemberRow>| ChannelRow {
        url: url.into(),
        custom_type: kind.into(),
        raw_name: title.into(),
        title: title.into(),
        cover_url: String::new(),
        member_count: members.len() as u64,
        unread,
        mentions,
        frozen: false,
        last_message_id: 0,
        last_message_at: at,
        last_message_text: String::new(),
        last_sender_name: String::new(),
        members,
    };
    let now = kumo_core::http::now_ms() as i64;
    vec![
        ch(
            "demo-general",
            "custom",
            "general",
            3,
            0,
            now - 60_000,
            vec![
                me.clone(),
                member("a", "Avery Quinn"),
                member("b", "Rowan Park"),
            ],
        ),
        ch(
            "demo-design",
            "custom",
            "design",
            0,
            0,
            now - 3_600_000,
            vec![me.clone(), member("a", "Avery Quinn")],
        ),
        ch(
            "demo-launch",
            "custom",
            "launch-week",
            5,
            1,
            now - 120_000,
            vec![me.clone(), member("b", "Rowan Park")],
        ),
        ch(
            "demo-random",
            "custom",
            "random",
            0,
            0,
            now - 86_400_000,
            vec![me.clone()],
        ),
        ch(
            "demo-avery",
            "user",
            "Avery Quinn",
            1,
            0,
            now - 30_000,
            vec![me.clone(), member("a", "Avery Quinn")],
        ),
        ch(
            "demo-rowan",
            "user",
            "Rowan Park",
            0,
            0,
            now - 7_200_000,
            vec![me.clone(), member("b", "Rowan Park")],
        ),
        ch(
            "demo-sam",
            "user",
            "Sam Okafor",
            0,
            0,
            now - 90_000_000,
            vec![me, member("c", "Sam Okafor")],
        ),
    ]
}

pub fn messages(url: &str) -> Vec<MessageRow> {
    let now = kumo_core::http::now_ms() as i64;
    let msg = |id: i64,
               ago_min: i64,
               sender: &str,
               name: &str,
               text: &str,
               reactions: Vec<ReactionRow>,
               replies: u64| MessageRow {
        channel_url: url.into(),
        id,
        state: MessageState::Sent,
        kind: "user".into(),
        created_at: now - ago_min * 60_000,
        updated_at: 0,
        sender_id: sender.into(),
        sender_name: name.into(),
        sender_avatar: String::new(),
        text: text.into(),
        parent_id: 0,
        reply_count: replies,
        reactions,
        file_url: String::new(),
        file_name: String::new(),
        file_type: String::new(),
    };
    let r = |key: &str, ids: &[&str]| ReactionRow {
        key: key.into(),
        user_ids: ids.iter().map(|s| s.to_string()).collect(),
    };
    vec![
        msg(
            1,
            1500,
            "b",
            "Rowan Park",
            "Morning! Standup moved to **10:30** today.",
            vec![],
            0,
        ),
        msg(
            2,
            1498,
            "a",
            "Avery Quinn",
            "Thanks — I'll be in the *Rose Office* after that.",
            vec![r("👍", &["b", SELF_ID])],
            0,
        ),
        msg(
            3,
            42,
            "a",
            "Avery Quinn",
            "New build is up. Release notes: https://example.com/notes",
            vec![],
            2,
        ),
        msg(
            4,
            41,
            "a",
            "Avery Quinn",
            "Can someone check the `kumo-app` memory numbers on Windows?",
            vec![],
            0,
        ),
        msg(
            5,
            12,
            SELF_ID,
            "You",
            "On it. ~170 MB on a full floor on macOS, will compare.",
            vec![r("🎉", &["a", "b"]), r("❤️", &["a"])],
            0,
        ),
        msg(
            6,
            3,
            "b",
            "Rowan Park",
            "Nice. Let's demo it in the launch-week sync ✨",
            vec![],
            0,
        ),
    ]
}

pub fn replies(url: &str, parent: i64) -> Vec<MessageRow> {
    let mut rows: Vec<MessageRow> = messages(url).into_iter().take(2).collect();
    for (i, r) in rows.iter_mut().enumerate() {
        r.id = 100 + i as i64;
        r.parent_id = parent;
        r.reactions.clear();
    }
    rows[0].text = "Looks great — the map feels instant now.".into();
    rows[1].text = "Agreed. Shipping it to the team tomorrow.".into();
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_dumped_floor() {
        let dir = std::env::temp_dir().join(format!("kumo-demo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = |n: &str, v: Value| std::fs::write(dir.join(n), v.to_string()).unwrap();
        w(
            "spaceConfig.json",
            json!({"uid": "s", "rooms": [{"id": "f1", "displayName": "F", "width": 100, "height": 100}]}),
        );
        w(
            "zones.json",
            json!({"z1": {"id": "z1", "x": 0, "y": 0, "width": 50, "height": 50, "displayName": "Room"}}),
        );
        w(
            "furniture.json",
            json!({"d": {"id": "d", "x": 10, "y": 10, "imageUrl": "https://a/d.png"}}),
        );
        w(
            "usersMap.json",
            json!({"me": {"id": "me", "type": "user", "self": true, "name": "Me", "x": 5, "y": 5, "roomName": "f1", "zoneId": "z1"}}),
        );
        let s = load(&dir);
        assert_eq!(s.map.current_floor().unwrap().name, "F");
        assert_eq!(s.map.zones.len(), 1);
        assert_eq!(s.map.furniture.len(), 1);
        assert_eq!(s.me().unwrap().name, "Me");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn echoes_doors_hands_and_follows() {
        use kumo_core::ws::DoorData;
        let mut s = SpaceState::default();
        for (name, data) in [
            (
                "zones",
                json!({"created": {"z1": {"id": "z1", "x": 0, "y": 0, "width": 50, "height": 50,
                    "wallSegments": [{"id": "w1", "x": 25, "y": 50, "width": 20, "height": 10,
                        "behavior": {"type": "door"}}]}}}),
            ),
            (
                "entities",
                json!([{"id": "me", "type": "user", "self": true, "x": 5, "y": 5, "roomName": "f1", "zoneId": "z1"},
                       {"id": "amy", "type": "user", "x": 90, "y": 90, "roomName": "f1", "followingUserId": "me"}]),
            ),
        ] {
            s.apply(op(name, data).unwrap());
        }
        let door = DoorData {
            room_id: "f1".into(),
            zone_id: "z1".into(),
            wall_segment_id: "w1".into(),
        };
        assert!(echo(&mut s, &ClientOp::CloseDoor(door.clone())));
        assert!(!s.map.zones["z1"].open);
        assert!(echo(&mut s, &ClientOp::OpenDoor(door.clone())));
        assert!(s.map.zones["z1"].open);
        assert!(echo(
            &mut s,
            &ClientOp::SetHandRaised {
                is_hand_raised: true
            }
        ));
        assert!(s.map.me().unwrap().hand_raised);
        assert!(echo(
            &mut s,
            &ClientOp::Command(Command::RemoveFollower {
                user_id: "amy".into()
            })
        ));
        assert!(s.map.followers().is_empty());
        let out = kumo_core::ws::Position::new(80.0, 80.0).unwrap();
        assert!(echo(&mut s, &ClientOp::Command(Command::Destination(out))));
        assert_eq!(s.map.me().unwrap().zone_id, None);
        assert!(
            !echo(&mut s, &ClientOp::OpenDoor(door)),
            "from outside it knocks"
        );
    }
}
