//! Sendbird's chat: its WebSocket (`/sendbird-ws/?…`, frames `CODE{json}\n`) and REST API
//! (`/sendbird/v3/…`), for the account's conversations in the world.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::rest::SENDBIRD_SESSION;
use crate::{Shared, now_ms};

type S = State<Arc<Shared>>;
type Q = Query<HashMap<String, String>>;

const SESSION_KEY: &str = "fake-sendbird-key";

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/sendbird-ws", get(upgrade))
        .route("/sendbird-ws/", get(upgrade))
        .route("/sendbird/v3/users/{user}/my_group_channels", get(channels))
        .route(
            "/sendbird/v3/users/{user}/my_group_channels/changelogs",
            get(empty_changelog),
        )
        .route(
            "/sendbird/v3/users/{user}/unread_message_count",
            get(unread_count),
        )
        .route("/sendbird/v3/group_channels/{channel}", get(channel))
        .route(
            "/sendbird/v3/group_channels/{channel}/messages",
            get(messages),
        )
        .route(
            "/sendbird/v3/group_channels/{channel}/messages/changelogs",
            get(empty_changelog),
        )
        .route(
            "/sendbird/v3/group_channels/{channel}/messages/mark_as_read",
            put(mark_read),
        )
        .route(
            "/sendbird/v3/group_channels/{channel}/messages/{id}",
            axum::routing::delete(delete_message),
        )
        .route(
            "/sendbird/v3/group_channels/{channel}/messages/{id}/reactions",
            post(add_reaction).delete(remove_reaction),
        )
        .with_state(shared)
}

// ---- WebSocket ----

async fn upgrade(State(shared): S, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    // The token travels as the subprotocol (`{"token": …}`, URI-encoded); the client needs the
    // same protocol echoed back.
    let Some(protocol) = headers
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !protocol.contains(SENDBIRD_SESSION) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.protocols([protocol])
        .on_upgrade(move |socket| serve(shared, socket))
}

async fn serve(shared: Arc<Shared>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let login = shared.world(|w| {
        json!({
            "user_id": w.me.uid, "nickname": w.me.name, "key": SESSION_KEY, "ekey": "fake-ekey",
            "ping_interval": 15, "pong_timeout": 5, "login_ts": now_ms(),
        })
    });
    let _ = tx.send(format!("LOGI{login}\n"));
    shared
        .sendbird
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
        for line in text.split('\n').filter(|l| l.len() >= 4) {
            let (code, rest) = line.split_at(4);
            let Ok(payload) = serde_json::from_str::<Value>(rest) else {
                continue;
            };
            shared.note(&shared.sendbird_frames, (code.to_string(), payload.clone()));
            if let Some((code, reply)) = answer(&shared, code, &payload) {
                let _ = tx.send(format!("{code}{reply}\n"));
            }
        }
    }
    writer.abort();
    shared.changed.notify_waiters();
}

/// `EROR` for a request the fake could not carry out, as Sendbird answers one.
fn error(req_id: &str, code: i64, message: &str) -> Option<(String, Value)> {
    Some((
        "EROR".into(),
        json!({"req_id": req_id, "code": code, "message": message}),
    ))
}

/// The frame answering one the app sent, if it wants one.
fn answer(shared: &Shared, code: &str, p: &Value) -> Option<(String, Value)> {
    let req_id = p["req_id"].as_str().unwrap_or_default().to_string();
    let channel = p["channel_url"].as_str().unwrap_or_default().to_string();
    match code {
        "PING" => Some(("PONG".into(), json!({"id": p["id"], "ts": now_ms()}))),
        "MESG" => {
            let parent = p["parent_message_id"].as_i64().filter(|id| *id > 0);
            let sent = shared.update(|w| {
                let me = w.me.uid.clone();
                let m = w.add_message(&channel, &me, p["message"].as_str()?, now_ms(), parent)?;
                // Sending marks the conversation read, as Sendbird does.
                w.channel_mut(&channel)?.read_at = m.created_at;
                let c = w.channel(&channel)?;
                Some(w.sb_message(c, &m))
            });
            let Some(mut out) = sent else {
                return error(&req_id, 400201, "Channel not found");
            };
            if let Some(parent) = parent {
                shared.thread_changed(&channel, parent);
            }
            out["req_id"] = json!(req_id);
            Some(("MESG".into(), out))
        }
        "MEDI" => {
            let edited = shared.update(|w| {
                let id = p["msg_id"].as_i64().or_else(|| p["message_id"].as_i64())?;
                let c = w.channel_mut(&channel)?;
                let m = c.messages.iter_mut().find(|m| m.id == id)?;
                if let Some(text) = p["message"].as_str() {
                    m.text = text.into();
                }
                m.updated_at = now_ms();
                let m = m.clone();
                let c = w.channel(&channel)?;
                Some(w.sb_message(c, &m))
            });
            let Some(mut out) = edited else {
                return error(&req_id, 400201, "Message not found");
            };
            out["req_id"] = json!(req_id);
            Some(("MEDI".into(), out))
        }
        "READ" => {
            let ts = now_ms();
            let uid = shared.update(|w| {
                if let Some(c) = w.channel_mut(&channel) {
                    c.read_at = ts;
                }
                w.me.uid.clone()
            });
            Some((
                "READ".into(),
                json!({"req_id": req_id, "channel_url": channel, "ts": ts,
                    "user": {"user_id": uid}}),
            ))
        }
        // Typing: nothing to keep.
        "TPST" | "TPEN" => None,
        _ => {
            shared.unhandled(format!("sendbird {code}"));
            if req_id.is_empty() {
                None
            } else {
                error(&req_id, 500901, "Not served by kumo-fake")
            }
        }
    }
}

// ---- REST ----

fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get("session-key")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|k| k == SESSION_KEY)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": true, "code": 400302, "message": "Invalid session key"})),
    )
        .into_response()
}

fn not_found() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": true, "code": 400201, "message": "Channel not found"})),
    )
        .into_response()
}

async fn channels(State(shared): S, headers: HeaderMap, Query(q): Q) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let unread_only = q
        .get("unread_filter")
        .is_some_and(|f| f == "unread_message");
    let list = shared.world(|w| {
        w.channels
            .iter()
            .filter(|c| c.members.contains(&w.me.uid))
            .filter(|c| !unread_only || w.unread(c) > 0)
            .map(|c| w.sb_channel(c))
            .collect::<Vec<_>>()
    });
    Json(json!({ "channels": list, "next": "" })).into_response()
}

async fn channel(State(shared): S, headers: HeaderMap, Path(url): Path<String>) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    match shared.world(|w| w.channel(&url).map(|c| w.sb_channel(c))) {
        Some(c) => Json(c).into_response(),
        None => not_found(),
    }
}

/// `message_ts` with `prev_limit` before and `next_limit` after it; a thread's replies with
/// `parent_message_id`; top-level messages only unless `include_reply_type` says otherwise.
async fn messages(
    State(shared): S,
    headers: HeaderMap,
    Path(url): Path<String>,
    Query(q): Q,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let num = |k: &str, d: i64| q.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
    let ts = num("message_ts", i64::MAX);
    let prev = num("prev_limit", 20).max(0) as usize;
    let next = num("next_limit", 0).max(0) as usize;
    let parent = q
        .get("parent_message_id")
        .and_then(|v| v.parse::<i64>().ok());
    let all_replies = q.get("include_reply_type").is_some_and(|t| t == "all");
    let include = q.get("include").is_none_or(|v| v != "false");
    let page = shared.world(|w| {
        let c = w.channel(&url)?;
        let wanted: Vec<_> = c
            .messages
            .iter()
            .filter(|m| match parent {
                Some(p) => m.parent_id == Some(p),
                None => all_replies || m.parent_id.is_none(),
            })
            .collect();
        // The anchor comes on top of both limits, as Sendbird returns it.
        let before: Vec<_> = wanted.iter().filter(|m| m.created_at < ts).collect();
        let anchor = wanted.iter().filter(|m| include && m.created_at == ts);
        let after = wanted.iter().filter(|m| m.created_at > ts).take(next);
        let before = &before[before.len().saturating_sub(prev)..];
        Some(
            before
                .iter()
                .copied()
                .chain(anchor)
                .chain(after)
                .map(|m| w.sb_message(c, m))
                .collect::<Vec<_>>(),
        )
    });
    match page {
        Some(list) => Json(json!({ "messages": list })).into_response(),
        None => not_found(),
    }
}

async fn empty_changelog(headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    Json(json!({"updated": [], "deleted": [], "has_more": false, "next": ""})).into_response()
}

async fn unread_count(State(shared): S, headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let n: usize = shared.world(|w| w.channels.iter().map(|c| w.unread(c)).sum());
    Json(json!({ "unread_count": n })).into_response()
}

async fn mark_read(State(shared): S, headers: HeaderMap, Path(url): Path<String>) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let found = shared.update(|w| {
        let c = w.channel_mut(&url)?;
        c.read_at = now_ms();
        Some(())
    });
    match found {
        Some(()) => Json(json!({})).into_response(),
        None => not_found(),
    }
}

async fn delete_message(
    State(shared): S,
    headers: HeaderMap,
    Path((url, id)): Path<(String, i64)>,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let gone = shared.update(|w| {
        let c = w.channel_mut(&url)?;
        let i = c.messages.iter().position(|m| m.id == id)?;
        c.messages.remove(i);
        Some(())
    });
    match gone {
        Some(()) => {
            shared.sendbird_send("DELM", &json!({"channel_url": url, "msg_id": id}));
            Json(json!({})).into_response()
        }
        None => not_found(),
    }
}

fn react(shared: &Shared, url: &str, id: i64, key: &str, added: bool) -> Option<Value> {
    shared.update(|w| {
        let me = w.me.uid.clone();
        let c = w.channel_mut(url)?;
        let m = c.messages.iter_mut().find(|m| m.id == id)?;
        let users = m.reactions.entry(key.to_string()).or_default();
        users.retain(|u| *u != me);
        if added {
            users.push(me.clone());
        }
        if users.is_empty() {
            m.reactions.remove(key);
        }
        m.updated_at = now_ms();
        Some(json!({
            "channel_url": url, "msg_id": id, "reaction": key, "user_id": me,
            "operation": if added { "ADD" } else { "DELETE" }, "success": true,
            "updated_at": m.updated_at,
        }))
    })
}

async fn add_reaction(
    State(shared): S,
    headers: HeaderMap,
    Path((url, id)): Path<(String, i64)>,
    Json(body): Json<Value>,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let key = body["reaction"].as_str().unwrap_or_default().to_string();
    match react(&shared, &url, id, &key, true) {
        Some(event) => {
            shared.sendbird_send("MRCT", &event);
            Json(event).into_response()
        }
        None => not_found(),
    }
}

async fn remove_reaction(
    State(shared): S,
    headers: HeaderMap,
    Path((url, id)): Path<(String, i64)>,
    Query(q): Q,
) -> Response {
    if !authorized(&headers) {
        return unauthorized();
    }
    let key = q.get("reaction").cloned().unwrap_or_default();
    match react(&shared, &url, id, &key, false) {
        Some(event) => {
            shared.sendbird_send("MRCT", &event);
            Json(event).into_response()
        }
        None => not_found(),
    }
}
