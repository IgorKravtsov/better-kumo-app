//! Kumospace's office WebSocket (`/office/<space>?idToken=…`): `{op, data}` frames both ways.
//!
//! On connecting the app hears `config` (the space and its Floors) and `census` (everyone); it
//! then `join`s a Floor and hears that Floor's `entities`, `zones` and `furniture`. Walks,
//! status changes, emoji and hands come back as `entities` (and `census`) updates, as the real
//! server sends them. Everything the app sends is kept for [`crate::Fake::office_ops`].

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::Shared;

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/office/{space}", get(upgrade))
        .with_state(shared)
}

async fn upgrade(
    State(shared): State<Arc<Shared>>,
    Path(space): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
) -> Response {
    let token_ok = query.get("idToken").is_some_and(|t| shared.token_ok(t));
    if !token_ok {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !shared.world(|w| w.space.name == space) {
        return StatusCode::NOT_FOUND.into_response();
    }
    ws.on_upgrade(move |socket| serve(shared, socket))
}

async fn serve(shared: Arc<Shared>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    // A new connection is a fresh arrival: on no Floor until it joins one.
    shared.update(|w| w.me.floor = None);
    let (config, census) = shared.world(|w| (w.config_json(), w.census_json()));
    let hello = [("config", config), ("census", census)];
    for (op, data) in hello {
        let _ = tx.send(json!({ "op": op, "data": data }).to_string());
    }
    shared
        .office
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(tx.clone());
    shared.changed.notify_waiters();
    let writer = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if sink.send(Message::Text(frame.into())).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Text(text) = msg else { continue };
        let Ok(frame) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        shared.note(&shared.office_ops, frame.clone());
        handle(&shared, &tx, &frame);
    }
    writer.abort();
    shared.changed.notify_waiters();
}

fn handle(shared: &Arc<Shared>, tx: &mpsc::UnboundedSender<String>, frame: &Value) {
    let data = &frame["data"];
    match frame["op"].as_str().unwrap_or_default() {
        "join" => join(shared, tx, data),
        "command" => command(shared, data),
        "setUserStatus" => {
            let key = shared.update(|w| {
                if let Some(a) = data["availability"].as_str() {
                    w.me.availability = a.into();
                }
                w.me.message = data["message"].as_str().unwrap_or_default().into();
                w.me.key.clone()
            });
            shared.broadcast_person(&key, None);
        }
        "emote" => {
            let key = shared.update(|w| {
                w.me.emoji = data["emoji"].as_str().map(String::from);
                w.me.key.clone()
            });
            shared.broadcast_person(&key, None);
        }
        "setHandRaised" => {
            let key = shared.update(|w| {
                w.me.hand_raised = data["isHandRaised"].as_bool().unwrap_or(false);
                w.me.key.clone()
            });
            shared.broadcast_person(&key, None);
        }
        // The real server keeps it for colleagues' views; nothing comes back.
        "uploadSelfCalendar" => {}
        op => shared.unhandled(format!("office {op}")),
    }
}

fn send(tx: &mpsc::UnboundedSender<String>, op: &str, data: Value) {
    let _ = tx.send(json!({ "op": op, "data": data }).to_string());
}

fn join(shared: &Arc<Shared>, tx: &mpsc::UnboundedSender<String>, data: &Value) {
    let Some(floor) = data["roomName"].as_str().map(String::from) else {
        return;
    };
    // Frames queued under the lock: a colleague's change right after the join cannot be
    // overwritten by this older snapshot.
    let joined = shared.update(|w| {
        let f = w.floor(&floor)?.clone();
        let target = data["teleportTarget"]["zoneId"]
            .as_str()
            .and_then(|z| f.rooms.iter().find(|r| r.id == z))
            .map(|r| r.center());
        let (x, y) = target
            .or_else(|| {
                Some((
                    data["destination"]["x"].as_f64()?,
                    data["destination"]["y"].as_f64()?,
                ))
            })
            .unwrap_or((f.width / 2.0, f.height / 2.0));
        w.me.floor = Some(floor.clone());
        w.me.x = x;
        w.me.y = y;
        send(tx, "entities", w.entities_json(&floor));
        send(tx, "zones", w.zones_json(&floor));
        send(tx, "furniture", json!({ "furniture": [] }));
        Some((w.me.key.clone(), w.census_entry(&w.me)))
    });
    let Some((key, census)) = joined else {
        send(
            tx,
            "error",
            json!({"code": "ROOM_NOT_FOUND", "message": "No such Floor"}),
        );
        return;
    };
    shared.office_send("census", json!({ key: census }));
}

fn command(shared: &Arc<Shared>, data: &Value) {
    let moved = shared.update(|w| {
        let floor = w.floor(w.me.floor.as_deref()?)?.clone();
        let (x, y) = match data["action"].as_str()? {
            "destination" => (data["x"].as_f64()?, data["y"].as_f64()?),
            "navigateToZone" => floor
                .rooms
                .iter()
                .find(|r| Some(r.id.as_str()) == data["zoneId"].as_str())?
                .center(),
            "navigateToUser" => {
                let p = w.person(data["userId"].as_str()?)?;
                (p.x + 60.0, p.y)
            }
            _ => return None,
        };
        w.me.x = x.clamp(0.0, floor.width);
        w.me.y = y.clamp(0.0, floor.height);
        Some(w.me.key.clone())
    });
    if let Some(key) = moved {
        shared.broadcast_person(&key, None);
    }
}
