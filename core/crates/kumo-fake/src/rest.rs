//! Firebase's sign-in and Kumospace's REST API.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::{LOGIN_TOKEN, Shared};

type S = State<Arc<Shared>>;

pub(crate) const SENDBIRD_SESSION: &str = "fake-sendbird-session";

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/identitytoolkit/v1/{action}", post(identity))
        .route("/securetoken/v1/token", post(refresh))
        .route("/api/v1/spaces", get(spaces))
        .route("/api/v1/users/me/defaultSpace", get(default_space))
        .route("/api/v1/users/me/recentSpaces", get(spaces))
        .route("/api/v1/spaces/{space}", get(space))
        .route("/api/v1/spaces/{space}/chatConfig", get(chat_config))
        .route("/api/v1/spaces/{space}/userRoles", get(user_roles))
        .route("/api/v1/calendar/events", get(empty_list))
        .fallback(unhandled)
        .with_state(shared)
}

fn firebase_error(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": {"code": 400, "message": message}})),
    )
        .into_response()
}

fn signed_in(shared: &Shared) -> Value {
    let (uid, email, name) =
        shared.world(|w| (w.me.uid.clone(), w.account.email.clone(), w.me.name.clone()));
    json!({
        "localId": uid,
        "email": email,
        "displayName": name,
        "idToken": shared.issue_token(),
        "refreshToken": "fake-refresh-token",
        "expiresIn": "3600",
    })
}

async fn identity(
    State(shared): S,
    Path(action): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    match action.as_str() {
        "accounts:signInWithCustomToken" => {
            if body["token"] != LOGIN_TOKEN {
                return firebase_error("INVALID_CUSTOM_TOKEN");
            }
            Json(signed_in(&shared)).into_response()
        }
        "accounts:signInWithPassword" => {
            let ok = shared.world(|w| {
                body["email"] == w.account.email.as_str()
                    && body["password"] == w.account.password.as_str()
            });
            if !ok {
                return firebase_error("INVALID_LOGIN_CREDENTIALS");
            }
            Json(signed_in(&shared)).into_response()
        }
        "accounts:lookup" => {
            if !body["idToken"].as_str().is_some_and(|t| shared.token_ok(t)) {
                return firebase_error("INVALID_ID_TOKEN");
            }
            let user = shared.world(|w| {
                json!({"localId": w.me.uid, "email": w.account.email, "displayName": w.me.name})
            });
            Json(json!({ "users": [user] })).into_response()
        }
        "accounts:update" => Json(json!({})).into_response(),
        _ => {
            shared.unhandled(format!("POST /identitytoolkit/v1/{action}"));
            firebase_error("OPERATION_NOT_ALLOWED")
        }
    }
}

async fn refresh(State(shared): S, Json(body): Json<Value>) -> Response {
    if body["refresh_token"] != "fake-refresh-token" {
        return firebase_error("INVALID_REFRESH_TOKEN");
    }
    let uid = shared.world(|w| w.me.uid.clone());
    Json(json!({
        "id_token": shared.issue_token(),
        "refresh_token": "fake-refresh-token",
        "expires_in": "3600",
        "user_id": uid,
    }))
    .into_response()
}

/// Kumospace's REST API wants a Firebase ID token the fake issued.
fn authorized(shared: &Shared, headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| shared.token_ok(t))
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"message": "Unauthorized"})),
    )
        .into_response()
}

fn space_json(shared: &Shared) -> Value {
    shared.world(|w| {
        json!({
            "name": w.space.name, "uid": w.space.uid, "displayName": w.space.display_name,
            "ownerId": w.me.uid,
        })
    })
}

async fn spaces(State(shared): S, headers: HeaderMap) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    Json(json!([space_json(&shared)])).into_response()
}

async fn default_space(State(shared): S, headers: HeaderMap) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    let name = shared.world(|w| w.space.name.clone());
    Json(json!({ "defaultSpace": name })).into_response()
}

fn known_space(shared: &Shared, space: &str) -> bool {
    shared.world(|w| w.space.name == space)
}

async fn space(State(shared): S, headers: HeaderMap, Path(space): Path<String>) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    if !known_space(&shared, &space) {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(space_json(&shared)).into_response()
}

async fn chat_config(State(shared): S, headers: HeaderMap, Path(space): Path<String>) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    if !known_space(&shared, &space) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let body = shared.world(|w| {
        json!({
            "userId": w.me.uid,
            "sessionToken": SENDBIRD_SESSION,
            "channels": w.channels.iter().filter(|c| w.unread(c) > 0).map(|c| json!({
                "channel_url": c.url, "unread_message_count": w.unread(c),
                "unread_mention_count": 0
            })).collect::<Vec<_>>(),
        })
    });
    Json(body).into_response()
}

async fn user_roles(State(shared): S, headers: HeaderMap, Path(space): Path<String>) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    if !known_space(&shared, &space) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let items = shared.world(|w| {
        w.everyone()
            .map(|p| {
                json!({
                    "userId": p.uid, "displayName": p.name, "avatarUrl": "",
                    "role": if p.key == w.me.key { "owner" } else { "member" },
                })
            })
            .collect::<Vec<_>>()
    });
    let items_len = items.len();
    Json(json!({ "items": items, "metadata": { "count": items_len, "next": null } }))
        .into_response()
}

async fn empty_list(State(shared): S, headers: HeaderMap) -> Response {
    if !authorized(&shared, &headers) {
        return unauthorized();
    }
    Json(json!([])).into_response()
}

async fn unhandled(State(shared): S, method: Method, uri: Uri) -> Response {
    shared.unhandled(format!("{method} {}", uri.path()));
    (
        StatusCode::NOT_FOUND,
        Json(json!({"message": "not in kumo-fake"})),
    )
        .into_response()
}
