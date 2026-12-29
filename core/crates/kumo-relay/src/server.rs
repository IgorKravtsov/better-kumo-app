use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use kumo_core::desktop::{
    AgentsRequest, DesktopCall, DesktopState, DeviceRequest, FloorRequest, FollowRequest, Handoff,
    JoinPersonRequest, LeaseRequest, MediaRequest, MirroringRequest, MoveRequest, NearbyChat,
    NearbyChatRequest, NotificationsRequest, NtfyRequest, NudgeRequest, OkReply, RELAY_API,
    RelayError, RelayStatus, StatusRequest, ViewingRequest, WebhookInfo, WebhookRequest,
    ZoneRequest, routes,
};
use kumo_core::ws::{ClientOp, Command, JoinData, UserStatusChange};
use serde::de::DeserializeOwned;

use crate::Relay;
use crate::desktop::{NotInCall, StaleLease};
use crate::devices::Device;

#[derive(Clone)]
struct AppState {
    relay: Arc<Relay>,
    secret: Arc<String>,
    config: Arc<crate::Config>,
    codes: Arc<std::sync::Mutex<CachedCodes>>,
}

type CachedCodes = Option<(
    Vec<crate::network::PairAddress>,
    Vec<crate::pair_page::PairCode>,
)>;

pub fn router(relay: Arc<Relay>, config: crate::Config) -> Router {
    let state = AppState {
        secret: Arc::new(config.secret.clone()),
        relay,
        config: Arc::new(config),
        codes: Arc::default(),
    };
    Router::new()
        .route(routes::PAIR, get(pair_page))
        .route("/settings", get(settings_page))
        .route("/settings/ui.css", get(ui_css))
        .route(
            "/settings/meetings",
            get(meetings_settings).put(put_meetings_settings),
        )
        .route(
            "/settings/meetings/module",
            post(install_meetings_module).delete(remove_meetings_module),
        )
        .route(
            "/settings/meetings/recording",
            post(start_meeting).delete(stop_meeting),
        )
        .route("/settings/meetings/recording/pause", post(pause_meeting))
        .route("/settings/meetings/recording/resume", post(resume_meeting))
        .route("/settings/meetings/note", post(add_meeting_note))
        .route("/settings/meetings/continue", post(continue_meeting))
        .route(
            "/settings/meetings/transcription/pause",
            post(pause_transcription).delete(resume_transcription),
        )
        .route(
            "/settings/meetings/transcription/stop",
            post(stop_all_transcriptions),
        )
        .route("/settings/meetings/folder", post(choose_meetings_folder))
        .route("/settings/meetings/folder/open", post(open_meetings_folder))
        .route("/settings/meetings/list", get(meeting_list))
        .route(
            "/settings/meetings/transcribe",
            post(transcribe_meetings).delete(stop_transcribing_meeting),
        )
        .route("/settings/meetings/open", post(open_meeting))
        .route("/settings/meetings/title", post(title_meeting))
        .route("/settings/meetings/label", post(label_meeting))
        .route("/settings/meetings/delete", post(delete_meeting))
        .route("/settings/storage", get(storage).put(put_storage))
        .route(
            "/settings/storage/audio",
            axum::routing::delete(delete_audio),
        )
        .route("/settings/report", post(report_problem))
        .route("/settings/report/log", get(report_log))
        .route(routes::DIAGNOSTICS, get(diagnostics))
        .route("/settings/mcp", get(mcp_setup))
        .route("/settings/mcp/outdated", get(mcp_outdated))
        .route("/settings/pair", get(pair_codes).post(open_pairing))
        .route("/settings/ai-note", get(ai_note).put(put_ai_note))
        .route(
            "/settings/auto-update",
            get(auto_update).put(put_auto_update),
        )
        .route("/settings/agents", get(agents).put(put_agents))
        .route(
            "/settings/desktop",
            get(desktop_switches).put(put_desktop_switches),
        )
        .route("/settings/watch", get(watch_list).put(put_watch_list))
        .route("/settings/watch/people", get(watch_people))
        .route("/settings/watch/places", get(watch_places))
        .route(routes::EVENTS, get(events))
        .route(routes::WEBHOOKS, get(list_webhooks))
        .route(routes::WEBHOOK, put(put_webhook).delete(delete_webhook))
        .route(routes::STATUS, get(status))
        .route(routes::MIRRORING, put(set_mirroring))
        .route(routes::AGENTS, put(set_agents))
        .route(routes::NTFY, put(set_ntfy))
        .route(routes::NOTIFICATIONS, put(set_notifications))
        .route(routes::VIEWING, put(set_viewing))
        .route(routes::PHONE_ACTIVITY, post(phone_activity))
        .route(routes::DEVICE, put(put_device).delete(delete_device))
        .route(routes::TEST, post(test))
        .route(routes::DESKTOP, get(desktop_state))
        .route(routes::MOVE, post(desktop_move))
        .route(routes::ZONE, post(desktop_zone))
        .route(routes::FLOOR, post(desktop_floor))
        .route(routes::FOLLOW, post(desktop_follow))
        .route(routes::AVAILABILITY, post(desktop_status))
        .route(routes::MEDIA, post(desktop_media))
        .route(routes::NUDGE, post(desktop_nudge))
        .route(routes::JOIN_PERSON, post(desktop_join_person))
        .route(routes::CALL, get(desktop_call))
        .route(routes::HANDOFF, post(desktop_handoff))
        .route(routes::RECLAIM, post(desktop_reclaim))
        .route(routes::LEASE, post(desktop_lease))
        .route(routes::HOME, post(desktop_home))
        .route(
            routes::NEARBY_CHAT,
            get(desktop_nearby_chat).post(desktop_send_nearby),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            note_paired_phone,
        ))
        .with_state(state)
}

async fn note_paired_phone(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    // Compared until the first phone of this run, and while one is needed to leave loopback.
    let from_phone = (s.relay.waiting_for_phone() || !s.relay.phone_seen())
        && !peer.ip().to_canonical().is_loopback()
        && authorized(request.headers(), &s.secret).is_ok();
    let response = next.run(request).await;
    if from_phone {
        s.relay.phone_reached(peer.ip(), &s.secret);
    }
    response
}

type LocalResult<T> = Result<T, (StatusCode, String)>;

fn local_page(peer: &std::net::SocketAddr, headers: &HeaderMap, page: &str) -> LocalResult<()> {
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    let local_host = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    if !peer.ip().to_canonical().is_loopback() || !local_host {
        return Err((
            StatusCode::FORBIDDEN,
            format!("open this page on the computer itself: http://127.0.0.1:<port>{page}"),
        ));
    }
    Ok(())
}

/// Browsers send port 80 without `:80`.
fn same_page_origin(origin: &str, port: u16) -> bool {
    let bare = |host: &str| port == 80 && origin == format!("http://{host}");
    ["127.0.0.1", "localhost"]
        .iter()
        .any(|host| origin == format!("http://{host}:{port}") || bare(host))
}

/// Another website must not show these pages in a frame and steer a click on them.
const NO_FRAMES: [(axum::http::header::HeaderName, &str); 2] = [
    (
        axum::http::header::CONTENT_SECURITY_POLICY,
        "frame-ancestors 'none'",
    ),
    (axum::http::header::X_FRAME_OPTIONS, "DENY"),
];

fn local_call(peer: &std::net::SocketAddr, headers: &HeaderMap, port: u16) -> LocalResult<()> {
    local_page(peer, headers, "/settings")?;
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let from_page = header("x-better-kumo") == Some("settings");
    let origin_ok = header("origin").is_none_or(|origin| same_page_origin(origin, port));
    if !from_page || !origin_ok {
        return Err((
            StatusCode::FORBIDDEN,
            "only the settings page may do this".into(),
        ));
    }
    Ok(())
}

async fn pair_page(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<(
    [(axum::http::header::HeaderName, &'static str); 2],
    axum::response::Html<String>,
)> {
    local_page(&peer, &headers, "/pair")?;
    // Opening it takes the Relay onto the network, so another website must not do it by sending
    // the browser here; the tray app and a typed address send `none`.
    let fetch_site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
    if fetch_site.is_some_and(|site| !matches!(site, "none" | "same-origin")) {
        return Err((
            StatusCode::FORBIDDEN,
            "open the pairing page from Better Kumo's menu".into(),
        ));
    }
    s.relay.open_for_pairing(&s.config).await;
    let addresses = s.relay.pair_addresses(s.config.port());
    Ok((
        NO_FRAMES,
        axum::response::Html(crate::pair_page::render_for(&s.config, &addresses)),
    ))
}

type PairReply = (
    [(axum::http::header::HeaderName, &'static str); 1],
    Json<serde_json::Value>,
);

/// The codes hold the secret, so no cache may keep them. Their QR images are rendered again only
/// when the addresses change, since Settings polls this.
fn pair_reply(s: &AppState) -> PairReply {
    let port = s.config.port();
    let addresses = s.relay.pair_addresses(port);
    let codes = {
        let mut cached = s
            .codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &*cached {
            Some((shown, codes)) if *shown == addresses => codes.clone(),
            _ => {
                let codes = crate::pair_page::codes_for(&s.config, &addresses);
                *cached = Some((addresses, codes.clone()));
                codes
            }
        }
    };
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "codes": codes,
            // Addresses a phone could use; with none of them in `codes`, the Relay could not listen there.
            "addresses": crate::network::pair_addresses(port).len(),
            "phone_seen": s.relay.phone_seen(),
            "phones": s.relay.status().phones,
        })),
    )
}

async fn pair_codes(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<PairReply> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(pair_reply(&s))
}

/// Taking the Relay onto the network is a POST the page sends only on the user's request: a
/// navigation from another website can neither send it nor its custom header.
async fn open_pairing(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<PairReply> {
    local_call(&peer, &headers, s.config.port())?;
    s.relay.open_for_pairing(&s.config).await;
    Ok(pair_reply(&s))
}

async fn ui_css(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<(
    [(axum::http::header::HeaderName, &'static str); 1],
    &'static str,
)> {
    local_page(&peer, &headers, "/settings")?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
        crate::UI_CSS,
    ))
}

async fn settings_page(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<(
    [(axum::http::header::HeaderName, &'static str); 2],
    axum::response::Html<&'static str>,
)> {
    local_page(&peer, &headers, "/settings")?;
    Ok((NO_FRAMES, axum::response::Html(settings_html())))
}

/// The Settings page as the app this Relay runs in names itself: Kumo runs it inside itself and
/// has its own settings, Better Kumo's tray menu has the rest. The iPhone app stays Better Kumo.
fn settings_html() -> &'static str {
    static PAGE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        page_for(
            include_str!("settings.html"),
            crate::mcp_setup::runs_in_kumo(),
        )
    });
    &PAGE
}

/// Where Kumo's page says more than its name in place of Better Kumo's.
const IN_KUMO: [(&str, &str); 5] = [
    (
        "<h2>Meetings need the Kumospace desktop app</h2>",
        "<h2>Meetings need Kumo in the office</h2>",
    ),
    (
        "Recordings need the Kumospace desktop app on this computer.",
        "Recordings need Kumo in the office.",
    ),
    (
        "The Kumospace status and the setup guide are in Better Kumo's Settings window: its menu → <b>Settings…</b>",
        "Start at login and updates are in Kumo itself: <b>Settings</b> → <b>This computer</b>.",
    ),
    (
        "Needs Better Kumo installed there; the command uses the kumo-mcp inside the app (installed with Homebrew, plain <code>kumo-mcp</code> works too).",
        "Needs Kumo installed there; the command uses the kumo-mcp inside the app.",
    ),
    (
        "the APT package puts kumo-mcp on the PATH; from the tarball, use the kumo-mcp next to better-kumo.",
        "the APT package puts kumo-mcp in <code>/usr/lib/kumo</code>; from the tarball, use the kumo-mcp next to kumo.",
    ),
];

/// The iPhone app is Better Kumo whichever desktop app runs the Relay.
const PHONE_APP: &str = "on iPhone in Better Kumo";

fn page_for(html: &str, kumo: bool) -> String {
    if !kumo {
        return html.to_owned();
    }
    let page = IN_KUMO.iter().fold(html.to_owned(), |page, (from, to)| {
        page.replacen(from, to, 1)
    });
    page.split(PHONE_APP)
        .map(|part| part.replace("Better Kumo", "Kumo"))
        .collect::<Vec<_>>()
        .join(PHONE_APP)
}

#[derive(serde::Serialize)]
struct MeetingsSettings {
    available: bool,
    recording: bool,
    paused: bool,
    transcription_paused: bool,
    summary: String,
    status: Option<kumo_meetings::MeetingsStatus>,
    config: Option<kumo_meetings::MeetingsConfig>,
    folder: String,
    default_folder: String,
    title_key_saved: bool,
}

fn meetings_body(relay: &Relay) -> MeetingsSettings {
    let status = relay.meetings();
    let config = relay.meetings_config();
    MeetingsSettings {
        available: status.is_some(),
        recording: relay.meeting_recording(),
        paused: relay.meeting_paused(),
        transcription_paused: relay.transcription_paused(),
        summary: status
            .as_ref()
            .map(|s| s.summary(kumo_core::platform::now_ms() as i64))
            .unwrap_or_default(),
        folder: config
            .as_ref()
            .map(|c| c.folder().display().to_string())
            .unwrap_or_default(),
        default_folder: kumo_meetings::MeetingsConfig::default()
            .folder()
            .display()
            .to_string(),
        status,
        title_key_saved: config.as_ref().is_some_and(|c| !c.title.api_key.is_empty()),
        config: config.map(|mut c| {
            c.transcriber = None;
            c.title.api_key.clear();
            c
        }),
    }
}

fn rejected(e: anyhow::Error) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, format!("{e:#}"))
}

async fn meetings_settings(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn put_meetings_settings(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let config: kumo_meetings::MeetingsConfig = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad settings: {e}")))?;
    s.relay.set_meetings_config(config).map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

#[derive(serde::Serialize)]
struct StorageSettings {
    logs: crate::diagnostics::LogsConfig,
    log_bytes: u64,
    log_folder: String,
    audio: Option<kumo_meetings::AudioUsage>,
    /// The folder `audio` was counted in; a delete names it and fails if it changed.
    audio_folder: Option<String>,
}

async fn storage_body(relay: &Arc<Relay>) -> LocalResult<Json<StorageSettings>> {
    let relay = relay.clone();
    tokio::task::spawn_blocking(move || {
        let log = crate::diagnostics::log_path();
        Json(StorageSettings {
            logs: relay.logs_config(),
            log_bytes: crate::diagnostics::log_bytes(&log),
            log_folder: log
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            audio: relay.meeting_audio_usage(),
            audio_folder: relay
                .meetings_config()
                .map(|c| c.folder().display().to_string()),
        })
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn storage(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<StorageSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    storage_body(&s.relay).await
}

async fn put_storage(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<StorageSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let logs: crate::diagnostics::LogsConfig = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad settings: {e}")))?;
    s.relay.set_logs_config(logs).map_err(rejected)?;
    storage_body(&s.relay).await
}

#[derive(serde::Deserialize)]
struct AudioTarget {
    folder: std::path::PathBuf,
}

#[derive(serde::Serialize)]
struct Deleted {
    deleted: usize,
    #[serde(flatten)]
    storage: StorageSettings,
}

async fn delete_audio(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    axum::extract::Query(target): axum::extract::Query<AudioTarget>,
) -> LocalResult<Json<Deleted>> {
    local_call(&peer, &headers, s.config.port())?;
    let deleted = s
        .relay
        .delete_meeting_audio(target.folder)
        .await
        .map_err(rejected)?;
    let Json(storage) = storage_body(&s.relay).await?;
    Ok(Json(Deleted { deleted, storage }))
}

#[derive(serde::Serialize)]
struct ReportLog {
    log: String,
}

/// The excerpt to show before the person chooses to include it.
async fn report_log(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<ReportLog>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(ReportLog {
        log: s.relay.redacted_log().await,
    }))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct ReportRequest {
    title: String,
    description: String,
    /// Exactly what the page showed and the person chose to include; empty for none.
    log: String,
}

async fn report_problem(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<StatusCode> {
    local_call(&peer, &headers, s.config.port())?;
    let request: ReportRequest = if body.is_empty() {
        ReportRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad report: {e}")))?
    };
    if request.log.len() > 1_000_000 {
        return Err((StatusCode::BAD_REQUEST, "the log is too long".into()));
    }
    if request.title.len() + request.description.len() > 100_000 {
        return Err((
            StatusCode::BAD_REQUEST,
            "the description is too long".into(),
        ));
    }
    tokio::task::spawn_blocking(move || {
        crate::open_problem_report(&request.title, &request.description, &request.log)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn diagnostics(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<kumo_core::desktop::Diagnostics>, ApiError> {
    authorized(&headers, &s.secret)?;
    let log = s.relay.redacted_log().await;
    Ok(Json(kumo_core::desktop::Diagnostics {
        version: env!("CARGO_PKG_VERSION").into(),
        os: crate::diagnostics::os(),
        log,
    }))
}

async fn meeting_list(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(listed(&s.relay).await?))
}

async fn listed(relay: &Arc<Relay>) -> LocalResult<Vec<kumo_meetings::MeetingEntry>> {
    let relay = relay.clone();
    tokio::task::spawn_blocking(move || relay.meeting_list())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))
}

#[derive(serde::Deserialize)]
struct NamedMeeting {
    name: String,
}

async fn transcribe_meetings(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    if body.is_empty() {
        s.relay.transcribe_pending_meetings().map_err(rejected)?;
    } else {
        let NamedMeeting { name } = serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
        s.relay.transcribe_meeting(&name).map_err(rejected)?;
    }
    Ok(Json(listed(&s.relay).await?))
}

async fn title_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let NamedMeeting { name } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    s.relay.title_meeting(&name).map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

#[derive(serde::Deserialize)]
struct LabeledMeeting {
    name: String,
    #[serde(default)]
    label: String,
}

async fn label_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let LabeledMeeting { name, label } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    s.relay.label_meeting(&name, &label).map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

async fn stop_transcribing_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let NamedMeeting { name } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    s.relay
        .stop_meeting_transcription(&name)
        .map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

async fn delete_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let NamedMeeting { name } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.delete_meeting(&name))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

#[derive(serde::Deserialize)]
struct OpenMeeting {
    name: String,
    #[serde(default)]
    folder: bool,
}

async fn open_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<StatusCode> {
    local_call(&peer, &headers, s.config.port())?;
    let OpenMeeting { name, folder } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.open_meeting(&name, folder))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn open_meetings_folder(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<StatusCode> {
    local_call(&peer, &headers, s.config.port())?;
    if s.relay.meetings_folder().is_none() {
        return Err((
            StatusCode::CONFLICT,
            "meetings need the Kumospace app or Kumo".into(),
        ));
    }
    let relay = s.relay.clone();
    // The folder can be on a network drive that stalls.
    tokio::task::spawn_blocking(move || relay.open_meetings_folder())
        .await
        .map_err(|e| rejected(anyhow::anyhow!("{e}")))?
        .map_err(rejected)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mcp_setup(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<McpSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let setup = tokio::task::spawn_blocking(|| {
        let mut setup = crate::mcp_setup::current();
        crate::mcp_setup::probe(&mut setup.remote);
        setup
    })
    .await
    .unwrap_or_else(|_| crate::mcp_setup::current());
    Ok(Json(McpSettings {
        setup,
        outdated: s.relay.stale_mcp().map(|m| m.notice()),
    }))
}

/// Just the stale kumo-mcp notice, cheap enough for the page to poll while AI agents is open.
async fn mcp_outdated(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<serde_json::Value>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(serde_json::json!({
        "outdated": s.relay.stale_mcp().map(|m| m.notice()),
    })))
}

#[derive(serde::Serialize)]
struct McpSettings {
    #[serde(flatten)]
    setup: crate::mcp_setup::McpSetup,
    /// Set while an AI agent still runs a kumo-mcp older than this Relay.
    outdated: Option<String>,
}

#[derive(serde::Serialize)]
struct AiNoteSettings {
    #[serde(flatten)]
    note: kumo_core::desktop::AiNote,
    default_text: &'static str,
}

fn ai_note_body(note: kumo_core::desktop::AiNote) -> Json<AiNoteSettings> {
    Json(AiNoteSettings {
        note,
        default_text: kumo_core::desktop::DEFAULT_AI_NOTE,
    })
}

async fn ai_note(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<AiNoteSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(ai_note_body(s.relay.ai_note()))
}

async fn put_ai_note(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<AiNoteSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let update: AiNoteUpdate = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad AI note: {e}")))?;
    if update
        .exclude
        .iter()
        .flatten()
        .any(|who| who.user_id.trim().is_empty())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "bad AI note: every excluded person needs a user_id".into(),
        ));
    }
    let note = kumo_core::desktop::AiNote {
        enabled: update.enabled,
        text: update.text,
        exclude: Vec::new(),
    };
    let relay = s.relay.clone();
    let cannot = |e: String| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot save the AI note: {e}"),
        )
    };
    let saved = tokio::task::spawn_blocking(move || relay.set_ai_note(note, update.exclude))
        .await
        .map_err(|e| cannot(e.to_string()))?
        .map_err(|e| cannot(e.to_string()))?;
    Ok(ai_note_body(saved))
}

/// The page sends `exclude` only when the list was edited, so a stale list never overwrites a
/// newer one.
#[derive(serde::Deserialize)]
struct AiNoteUpdate {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    text: String,
    exclude: Option<Vec<kumo_core::events::Who>>,
}

#[derive(serde::Serialize)]
struct AutoUpdateSettings {
    enabled: bool,
    available: Option<bool>,
}

fn auto_update_body(relay: &Relay) -> Json<AutoUpdateSettings> {
    Json(AutoUpdateSettings {
        enabled: relay.auto_update().enabled,
        available: relay.auto_update_support(),
    })
}

async fn auto_update(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<AutoUpdateSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(auto_update_body(&s.relay))
}

async fn put_auto_update(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<AutoUpdateSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let setting: kumo_core::desktop::AutoUpdate = serde_json::from_slice(&body).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("bad auto-update setting: {e}"),
        )
    })?;
    if s.relay.auto_update_support() != Some(true) {
        return Err((
            StatusCode::CONFLICT,
            "this Better Kumo cannot update itself".into(),
        ));
    }
    s.relay.set_auto_update(setting.enabled).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot save the auto-update setting: {e}"),
        )
    })?;
    Ok(auto_update_body(&s.relay))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AgentsSetting {
    enabled: bool,
}

async fn agents(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<AgentsSetting>> {
    local_call(&peer, &headers, s.config.port())?;
    let relay = s.relay.clone();
    // The file can be on a home directory mounted over the network.
    let enabled = tokio::task::spawn_blocking(move || relay.agents_enabled())
        .await
        .map_err(|e| rejected(anyhow::anyhow!("{e}")))?;
    Ok(Json(AgentsSetting { enabled }))
}

async fn put_agents(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<AgentsSetting>> {
    local_call(&peer, &headers, s.config.port())?;
    let setting: AgentsSetting = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad agents setting: {e}")))?;
    let relay = s.relay.clone();
    let enabled = tokio::task::spawn_blocking(move || {
        relay.set_agents(setting.enabled)?;
        kumo_core::Result::Ok(relay.agents_enabled())
    })
    .await
    .map_err(|e| rejected(anyhow::anyhow!("{e}")))?
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot save the agents setting: {e}"),
        )
    })?;
    Ok(Json(AgentsSetting { enabled }))
}

#[derive(serde::Serialize)]
struct DesktopSwitchesBody {
    start_at_login: bool,
    keep_kumospace_open: bool,
}

#[derive(serde::Deserialize)]
struct DesktopSwitchesUpdate {
    start_at_login: Option<bool>,
    keep_kumospace_open: Option<bool>,
}

fn desktop_switches_of(relay: &Relay) -> LocalResult<std::sync::Arc<dyn crate::DesktopSwitches>> {
    relay.desktop_switches().cloned().ok_or((
        StatusCode::NOT_FOUND,
        "these settings belong to the Better Kumo app".into(),
    ))
}

/// Start at login asks the system (AppleScript on macOS), so it runs off the async workers.
async fn apply_desktop_switches(
    switches: std::sync::Arc<dyn crate::DesktopSwitches>,
    update: DesktopSwitchesUpdate,
) -> LocalResult<Json<DesktopSwitchesBody>> {
    tokio::task::spawn_blocking(move || {
        let failed = |what: &str, e: anyhow::Error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("cannot change {what}: {e:#}"),
            )
        };
        if let Some(on) = update.start_at_login {
            switches
                .set_start_at_login(on)
                .map_err(|e| failed("Start at login", e))?;
        }
        if let Some(on) = update.keep_kumospace_open {
            switches
                .set_keep_kumospace_open(on)
                .map_err(|e| failed("Keep Kumospace open", e))?;
        }
        Ok(Json(DesktopSwitchesBody {
            start_at_login: switches.start_at_login(),
            keep_kumospace_open: switches.keep_kumospace_open(),
        }))
    })
    .await
    .map_err(|e| rejected(anyhow::anyhow!("{e}")))?
}

async fn desktop_switches(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<DesktopSwitchesBody>> {
    local_call(&peer, &headers, s.config.port())?;
    let no_change = DesktopSwitchesUpdate {
        start_at_login: None,
        keep_kumospace_open: None,
    };
    apply_desktop_switches(desktop_switches_of(&s.relay)?, no_change).await
}

async fn put_desktop_switches(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<DesktopSwitchesBody>> {
    local_call(&peer, &headers, s.config.port())?;
    let update: DesktopSwitchesUpdate = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad setting: {e}")))?;
    apply_desktop_switches(desktop_switches_of(&s.relay)?, update).await
}

async fn watch_list(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<kumo_core::events::WatchRules>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(s.relay.watch_rules()))
}

async fn put_watch_list(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<kumo_core::events::WatchRules>> {
    local_call(&peer, &headers, s.config.port())?;
    let rules: kumo_core::events::WatchRules = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad watch rules: {e}")))?;
    let unknown = rules
        .rules
        .iter()
        .any(|r| r.kinds.contains(&kumo_core::events::EventKind::Other));
    if unknown {
        let known = kumo_core::events::EventKind::ALL
            .map(|k| k.name())
            .join(", ");
        return Err((
            StatusCode::BAD_REQUEST,
            format!("bad watch rules: unknown event kind, expected one of {known}"),
        ));
    }
    let saved = s.relay.set_watch_rules(&rules).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot save the watch rules: {e}"),
        )
    })?;
    Ok(Json(saved))
}

#[derive(serde::Deserialize)]
struct PeopleQuery {
    #[serde(default)]
    q: String,
}

async fn watch_people(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<PeopleQuery>,
) -> LocalResult<Json<Vec<kumo_core::events::Who>>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(s.relay.find_people(&query.q)))
}

async fn watch_places(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<crate::desktop::Places>> {
    local_call(&peer, &headers, s.config.port())?;
    Ok(Json(s.relay.places()))
}

#[derive(serde::Deserialize)]
struct EventsQuery {
    boot: Option<String>,
    after: Option<u64>,
    #[serde(default)]
    wait: u64,
}

async fn events(
    State(s): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<EventsQuery>,
) -> Result<Json<kumo_core::events::EventsPage>, ApiError> {
    authorized(&headers, &s.secret)?;
    if let Some(agent) = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
    {
        s.relay.saw_mcp(agent);
    }
    Ok(Json(
        s.relay
            .events(
                query.boot.as_deref(),
                query.after,
                std::time::Duration::from_secs(query.wait),
            )
            .await,
    ))
}

#[derive(serde::Serialize)]
struct ChosenFolder {
    folder: Option<String>,
}

async fn choose_meetings_folder(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<ChosenFolder>> {
    local_call(&peer, &headers, s.config.port())?;
    let start = s
        .relay
        .meetings_config()
        .map(|c| c.folder())
        .unwrap_or_else(|| kumo_meetings::MeetingsConfig::default().folder());
    let chosen = crate::folder_picker::choose_folder(&start)
        .await
        .map_err(rejected)?;
    Ok(Json(ChosenFolder {
        folder: chosen.map(|p| p.display().to_string()),
    }))
}

async fn install_meetings_module(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    s.relay.install_meetings_module().map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn start_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    s.relay.start_meeting_now().map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn stop_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    s.relay.stop_meeting_now();
    Ok(Json(meetings_body(&s.relay)))
}

/// Closing WAVs and writing files: off the async workers.
async fn meetings_action(
    s: &AppState,
    peer: &std::net::SocketAddr,
    headers: &HeaderMap,
    action: fn(&Relay) -> anyhow::Result<()>,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(peer, headers, s.config.port())?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || action(&relay))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn pause_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    meetings_action(&s, &peer, &headers, Relay::pause_meeting_recording).await
}

async fn resume_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    meetings_action(&s, &peer, &headers, Relay::resume_meeting_recording).await
}

#[derive(serde::Deserialize)]
struct PauseLength {
    #[serde(rename = "for", default)]
    length: kumo_meetings::PauseFor,
}

/// An empty body pauses until resumed; `{"for": "one_hour"}` and the like for a while.
async fn pause_transcription(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let length = if body.is_empty() {
        kumo_meetings::PauseFor::UntilResumed
    } else {
        serde_json::from_slice::<PauseLength>(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?
            .length
    };
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.pause_transcription_for(length))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn stop_all_transcriptions(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.stop_all_transcriptions())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

async fn resume_transcription(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    meetings_action(&s, &peer, &headers, Relay::resume_transcription).await
}

#[derive(serde::Deserialize)]
struct MeetingNote {
    text: String,
}

async fn add_meeting_note(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    let MeetingNote { text } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.add_meeting_note(&text))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

async fn continue_meeting(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> LocalResult<Json<Vec<kumo_meetings::MeetingEntry>>> {
    local_call(&peer, &headers, s.config.port())?;
    let NamedMeeting { name } = serde_json::from_slice(&body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("bad request: {e}")))?;
    let relay = s.relay.clone();
    tokio::task::spawn_blocking(move || relay.continue_meeting(&name))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(rejected)?;
    Ok(Json(listed(&s.relay).await?))
}

async fn remove_meetings_module(
    State(s): State<AppState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: HeaderMap,
) -> LocalResult<Json<MeetingsSettings>> {
    local_call(&peer, &headers, s.config.port())?;
    s.relay.remove_meetings_module().await.map_err(rejected)?;
    Ok(Json(meetings_body(&s.relay)))
}

struct ApiError(RelayError);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, self.0.to_string()).into_response()
    }
}

impl From<RelayError> for ApiError {
    fn from(e: RelayError) -> Self {
        ApiError(e)
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| ApiError(RelayError::rejected_body(&e)))
}

fn authorized(headers: &HeaderMap, secret: &str) -> Result<(), ApiError> {
    // `Config::load` refuses a blank secret; this also guards configs built any other way.
    if !crate::config::has_secret(secret) {
        return Err(ApiError(RelayError::Unauthorized));
    }
    let given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let matches = bool::from(subtle::ConstantTimeEq::ct_eq(
        given.as_bytes(),
        secret.as_bytes(),
    ));
    if matches {
        Ok(())
    } else {
        Err(ApiError(RelayError::Unauthorized))
    }
}

async fn status_body(relay: &Relay) -> Json<RelayStatus> {
    let my_status = relay.my_status().await;
    let status = relay.status();
    Json(RelayStatus {
        uid: status.uid,
        mirroring: status.mirroring,
        chat_online: status.chat_online,
        ntfy: status.ntfy,
        apns: status.apns,
        phones: u32::try_from(status.phones).unwrap_or(u32::MAX),
        desktop_connected: status.desktop_connected,
        ntfy_topic: status.ntfy_topic,
        ntfy_server: status.ntfy_server,
        notifications: status.notifications,
        my_status,
        api: RELAY_API,
        version: Some(env!("CARGO_PKG_VERSION").into()),
        agents: Some(relay.agents_enabled()),
        idle_seconds: crate::idle::idle_seconds(),
        phone_idle_seconds: relay.phone_idle_seconds(),
        stale_kumo_mcp: status.stale_mcp.map(|s| s.version),
    })
}

async fn status(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    Ok(status_body(&s.relay).await)
}

async fn set_ntfy(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    let request: NtfyRequest = parse(&body)?;
    let current = s.relay.status().ntfy_server;
    let target = request.target(current.as_deref())?;
    s.relay.set_ntfy(target).map_err(|e| {
        ApiError(RelayError::Unavailable(format!(
            "cannot save ntfy settings: {e}"
        )))
    })?;
    Ok(status_body(&s.relay).await)
}

async fn set_mirroring(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    let request: MirroringRequest = parse(&body)?;
    s.relay.set_mirroring(request.enabled);
    Ok(status_body(&s.relay).await)
}

async fn set_agents(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    let request: AgentsRequest = parse(&body)?;
    s.relay.set_agents(request.enabled).map_err(|e| {
        ApiError(RelayError::Unavailable(format!(
            "cannot save the AI agents setting: {e}"
        )))
    })?;
    Ok(status_body(&s.relay).await)
}

async fn set_notifications(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    let request: NotificationsRequest = parse(&body)?;
    s.relay.set_notifications(&request);
    Ok(status_body(&s.relay).await)
}

async fn set_viewing(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<OkReply> {
    authorized(&headers, &s.secret)?;
    let request: ViewingRequest = parse(&body)?;
    s.relay.set_viewing(request.channel_url);
    Ok(Json(OkReply::OK))
}

async fn phone_activity(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<OkReply> {
    authorized(&headers, &s.secret)?;
    s.relay.note_phone_activity();
    Ok(Json(OkReply::OK))
}

async fn list_webhooks(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Vec<WebhookInfo>> {
    authorized(&headers, &s.secret)?;
    Ok(Json(s.relay.webhooks.list()))
}

async fn put_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<WebhookInfo> {
    authorized(&headers, &s.secret)?;
    let request: WebhookRequest = parse(&body)?;
    Ok(Json(s.relay.webhooks.register(&id, request)?))
}

async fn delete_webhook(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    authorized(&headers, &s.secret)?;
    s.relay.webhooks.remove(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_device(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
    body: Bytes,
) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    if token.len() < 32 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError(RelayError::Rejected("bad device token".into())));
    }
    let request: DeviceRequest = parse(&body)?;
    s.relay.devices.upsert(Device {
        token,
        name: request.name,
        enabled: request.enabled,
        registered_at: kumo_core::platform::now_ms(),
    });
    Ok(status_body(&s.relay).await)
}

async fn delete_device(
    State(s): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Result<StatusCode, ApiError> {
    authorized(&headers, &s.secret)?;
    if s.relay.devices.remove(&token) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(RelayError::NotFound("unknown device".into())))
    }
}

async fn test(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<RelayStatus> {
    authorized(&headers, &s.secret)?;
    s.relay.send_test_alert().await;
    Ok(status_body(&s.relay).await)
}

fn desktop(s: &AppState, headers: &HeaderMap) -> Result<Arc<crate::desktop::Desktop>, ApiError> {
    authorized(headers, &s.secret)?;
    s.relay.desktop.clone().ok_or(ApiError(RelayError::NotFound(
        "desktop bridge is disabled".into(),
    )))
}

fn fail(e: anyhow::Error) -> ApiError {
    if e.downcast_ref::<StaleLease>().is_some() {
        return ApiError(RelayError::StaleLease);
    }
    if e.downcast_ref::<NotInCall>().is_some() {
        return ApiError(RelayError::NotInCall);
    }
    ApiError(RelayError::Unavailable(e.to_string()))
}

async fn send_then_state(d: &crate::desktop::Desktop, op: ClientOp) -> ApiResult<DesktopState> {
    d.send(&op).await.map_err(fail)?;
    after(d).await
}

async fn after(d: &crate::desktop::Desktop) -> ApiResult<DesktopState> {
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    d.state().await.map(Json).map_err(fail)
}

async fn desktop_state(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    d.state().await.map(Json).map_err(fail)
}

async fn desktop_move(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let spot: MoveRequest = parse(&body)?;
    send_then_state(&d, ClientOp::Command(Command::Destination(spot))).await
}

async fn desktop_zone(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: ZoneRequest = parse(&body)?;
    send_then_state(
        &d,
        ClientOp::Command(Command::NavigateToZone {
            zone_id: request.zone_id,
        }),
    )
    .await
}

async fn desktop_floor(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: FloorRequest = parse(&body)?;
    send_then_state(
        &d,
        ClientOp::Join(JoinData {
            room_name: Some(request.floor_id),
            ..JoinData::default()
        }),
    )
    .await
}

async fn desktop_follow(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: FollowRequest = parse(&body)?;
    let command = match request.user_id {
        Some(user_id) => Command::FollowUser { user_id },
        None => Command::stop_following(),
    };
    send_then_state(&d, ClientOp::Command(command)).await
}

async fn desktop_status(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: StatusRequest = parse(&body)?;
    let message = match request.message {
        Some(message) => message,
        // setUserStatus always sets the message too, so keeping it means resending it.
        None => match d.state().await.map_err(fail)?.me {
            Some(me) => me.message,
            None => {
                return Err(ApiError(RelayError::Unavailable(
                    "the current status message is unknown".into(),
                )));
            }
        },
    };
    let change = UserStatusChange {
        availability: request.availability,
        message,
        set_by: None,
    };
    send_then_state(&d, ClientOp::SetUserStatus(change)).await
}

async fn desktop_media(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: MediaRequest = parse(&body)?;
    d.media(request).await.map_err(fail)?;
    after(&d).await
}

async fn desktop_nudge(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<OkReply> {
    let d = desktop(&s, &headers)?;
    let request: NudgeRequest = parse(&body)?;
    d.send(&ClientOp::Nudge {
        user_id: request.user_id,
    })
    .await
    .map_err(fail)?;
    Ok(Json(OkReply::OK))
}

async fn desktop_call(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<DesktopCall> {
    let d = desktop(&s, &headers)?;
    d.call_info().await.map(Json).map_err(fail)
}

async fn desktop_handoff(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Handoff> {
    let d = desktop(&s, &headers)?;
    // Not cancelled when the phone gives up: a failed handoff must still give the call back.
    let handoff = tokio::spawn(async move { d.handoff().await })
        .await
        .map_err(|e| fail(anyhow::anyhow!("handoff: {e}")))?
        .map_err(fail)?;
    s.relay.note_phone_activity();
    Ok(Json(handoff))
}

async fn desktop_lease(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<OkReply> {
    let d = desktop(&s, &headers)?;
    let request: LeaseRequest = parse(&body)?;
    d.renew(&request.lease_id)
        .map_err(|_| ApiError(RelayError::StaleLease))?;
    s.relay.note_phone_activity();
    Ok(Json(OkReply::OK))
}

async fn desktop_reclaim(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<OkReply> {
    let d = desktop(&s, &headers)?;
    let request: LeaseRequest = parse(&body)?;
    // Before the reclaim: the phone ended its call even if giving it back to the desktop then fails.
    s.relay.note_phone_activity();
    d.reclaim(&request.lease_id).await.map_err(fail)?;
    Ok(Json(OkReply::OK))
}

async fn desktop_join_person(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    let request: JoinPersonRequest = parse(&body)?;
    d.join_person(&request.user_id).await.map_err(fail)?;
    after(&d).await
}

async fn desktop_home(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<DesktopState> {
    let d = desktop(&s, &headers)?;
    d.go_home().await.map_err(fail)?;
    after(&d).await
}

async fn desktop_nearby_chat(
    State(s): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<NearbyChat> {
    let d = desktop(&s, &headers)?;
    d.nearby_chat().await.map(Json).map_err(fail)
}

async fn desktop_send_nearby(
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<OkReply> {
    let d = desktop(&s, &headers)?;
    let request: NearbyChatRequest = parse(&body)?;
    d.send_nearby(request.text()?).await.map_err(fail)?;
    Ok(Json(OkReply::OK))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_meeting_opens_its_transcript_or_its_folder() {
        use std::path::PathBuf;
        let meeting = |transcript: Option<&str>| kumo_meetings::MeetingEntry {
            name: "m".into(),
            title: None,
            label: None,
            naming: false,
            dir: PathBuf::from("/m"),
            started_ms: 0,
            ended_ms: 0,
            zones: vec![],
            people: vec![],
            state: kumo_meetings::MeetingState::Done,
            transcript: transcript.map(PathBuf::from),
            percent: None,
            can_continue: false,
        };
        let target = crate::meeting_target;
        assert_eq!(
            target(meeting(Some("/m/t.md")), false),
            PathBuf::from("/m/t.md")
        );
        assert_eq!(target(meeting(Some("/m/t.md")), true), PathBuf::from("/m"));
        assert_eq!(target(meeting(None), false), PathBuf::from("/m"));
        let old: super::OpenMeeting = serde_json::from_str(r#"{"name":"m"}"#).unwrap();
        assert_eq!(
            target(meeting(Some("/m/t.md")), old.folder),
            PathBuf::from("/m/t.md")
        );
    }

    #[test]
    fn port_80_origins_come_without_the_port() {
        assert!(super::same_page_origin("http://127.0.0.1", 80));
        assert!(super::same_page_origin("http://127.0.0.1:80", 80));
        assert!(super::same_page_origin("http://localhost:8787", 8787));
        assert!(!super::same_page_origin("http://127.0.0.1", 8787));
        assert!(!super::same_page_origin(
            "http://127.0.0.1.evil.example",
            80
        ));
    }

    use super::*;

    #[test]
    fn inside_kumo_the_settings_page_names_kumo() {
        let html = include_str!("settings.html");
        for (from, _) in super::IN_KUMO {
            assert!(html.contains(from), "no longer on the page: {from}");
        }
        assert_eq!(super::page_for(html, false), html);
        let kumo = super::page_for(html, true);
        assert!(kumo.contains("<title>Kumo settings</title>"));
        assert!(kumo.contains(r"%LOCALAPPDATA%\Programs\Kumo</code>"));
        // Only the phone app is still Better Kumo.
        assert_eq!(kumo.matches("Better Kumo").count(), 1);
        assert!(kumo.contains(super::PHONE_APP));
    }

    fn bearer(token: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(token) = token {
            headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        }
        headers
    }

    #[test]
    fn a_blank_secret_never_authorizes() {
        for secret in ["", " ", "\t"] {
            for token in [None, Some(""), Some(secret), Some("anything")] {
                assert!(
                    authorized(&bearer(token), secret).is_err(),
                    "{secret:?} {token:?}"
                );
            }
        }
    }

    #[test]
    fn only_the_exact_secret_authorizes() {
        let secret = "secret-0123456789abcdef";
        assert!(authorized(&bearer(Some(secret)), secret).is_ok());
        assert!(authorized(&bearer(None), secret).is_err());
        assert!(authorized(&bearer(Some("")), secret).is_err());
        assert!(authorized(&bearer(Some("secret-0123456789abcdeF")), secret).is_err());
        assert!(authorized(&bearer(Some("secret-0123456789abcde")), secret).is_err());
    }
}
