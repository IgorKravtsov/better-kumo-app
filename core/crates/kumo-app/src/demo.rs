//! Offline Floor for development: `KUMO_DEMO_FLOOR=<dir> kumo` draws a Floor from JSON dumps of
//! the Kumospace desktop app's Redux store (`space.spaceConfig`, `space.zones`,
//! `space.furniture`, `users.usersMap`, as `kumo-cdp.mjs state <path>` prints them), without
//! signing in or connecting. Nothing is sent anywhere.

use std::path::Path;

use kumo_core::space::SpaceState;
use kumo_core::ws::ServerOp;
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
}
