use crate::config::{save_config_to_disk, ConfigState};
use crate::games::ProcessTracker;
use crate::host_engine::HostEngineState;
use crate::peer::{
    connect_peer_stream_for_app, fetch_peer_stream_apps_for_app, request_peer_trust_with_state,
    respond_peer_trust_for_app, sync_peer_config_with_state, update_local_device_name_with_state,
    PeerState,
};
use crate::streaming::StreamStatusEvent;
use axum::extract::State as AxumState;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Listener, Manager, WebviewWindow};
use tokio::net::TcpListener;
use uuid::Uuid;

// The runner checks these capability markers before starting older installed binaries.
const RUN_ID: &str = "BIGSCREEN_ACCEPTANCE_ISOLATED_V1";
const STREAMING_MODE: &str = "BIGSCREEN_ACCEPTANCE_STREAMING_V1";

pub fn directory() -> Option<PathBuf> {
    let id = Uuid::parse_str(&std::env::var(RUN_ID).ok()?).ok()?;
    Some(std::env::temp_dir().join(format!("bigscreen-acceptance-{id}")))
}

pub fn streaming_enabled() -> bool {
    directory().is_some() && std::env::var(STREAMING_MODE).ok().as_deref() == Some("1")
}

pub fn tailscale_only() -> bool {
    streaming_enabled() && std::env::var("BIGSCREEN_ACCEPTANCE_TAILSCALE_ONLY_V1").is_ok_and(|value| value == "1")
}

#[tauri::command]
pub fn main_ui_ready(window: WebviewWindow) -> Result<(), String> {
    let Some(dir) = directory() else { return Ok(()) };
    if window.label() != "main" || !window.is_visible().map_err(|e| e.to_string())? {
        return Err("Main window is not visible".into());
    }
    #[cfg(windows)]
    {
        let signal = serde_json::json!({
            "pid": std::process::id(),
            "hwnd": window.hwnd().map_err(|e| e.to_string())?.0 as usize,
            "commit": option_env!("BIGSCREEN_BUILD_COMMIT")
        });
        crate::config::write_json_atomic(&dir.join("ready.json"), &signal)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Clone)]
struct ControlState {
    app: AppHandle,
    token: String,
    stream_events: Arc<Mutex<Vec<StreamStatusEvent>>>,
    last_stream_error: Arc<Mutex<Option<String>>>,
}

fn authorized(headers: &HeaderMap, expected: &str) -> bool {
    let Some(raw) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    raw.strip_prefix("Bearer ").map(str::trim) == Some(expected)
}

fn err_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({ "error": msg.into() }))).into_response()
}

async fn handle_status(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (host_enabled, theme) = state
        .app
        .state::<ConfigState>()
        .0
        .lock()
        .map(|c| (c.host_enabled, c.theme.clone()))
        .unwrap_or((false, String::new()));
    let peer_state = state.app.state::<PeerState>();
    let local_peer = peer_state.local_info(host_enabled);
    let peers = peer_state.list_views();
    let pending_trust = peer_state.pending_requests();
    let host_engine = state.app.state::<HostEngineState>().status(&state.app).await;
    let active_app = state
        .app
        .state::<ProcessTracker>()
        .active
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let stream_events = state
        .stream_events
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default();
    let last_stream_error = state
        .last_stream_error
        .lock()
        .ok()
        .and_then(|g| g.clone());

    Json(serde_json::json!({
        "local_peer": local_peer,
        "tailscale": peer_state.tailscale_status(),
        "host_engine": host_engine,
        "peers": peers,
        "pending_trust": pending_trust,
        "active_app": active_app,
        "stream_events": stream_events,
        "last_stream_error": last_stream_error,
        "theme": theme,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct HostEnablePayload {
    enabled: bool,
}

async fn handle_host_enable(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<HostEnablePayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (shared_rev, shared_updated_at) = {
        let cfg_state = state.app.state::<ConfigState>();
        let mut cfg = match cfg_state.0.lock() {
            Ok(c) => c,
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
        cfg.host_enabled = payload.enabled;
        if let Err(e) = save_config_to_disk(&cfg) {
            return err_response(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
        (cfg.shared_config_rev, cfg.shared_config_updated_at)
    };
    state
        .app
        .state::<PeerState>()
        .refresh_mdns_registration(payload.enabled, shared_rev, shared_updated_at);

    let engine = state.app.state::<HostEngineState>();
    if payload.enabled {
        match engine.ensure_running(&state.app).await {
            Ok(status) => Json(status).into_response(),
            Err(e) => err_response(StatusCode::BAD_GATEWAY, e),
        }
    } else {
        engine.stop().await;
        Json(engine.status(&state.app).await).into_response()
    }
}

#[derive(Deserialize)]
struct ThemePayload {
    theme: String,
}

async fn handle_set_theme(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<ThemePayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (host_enabled, shared_rev, shared_updated_at) = {
        let cfg_state = state.app.state::<ConfigState>();
        let mut cfg = match cfg_state.0.lock() {
            Ok(c) => c,
            Err(e) => return err_response(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        };
        cfg.theme = payload.theme;
        let baseline = cfg.shared_config_rev;
        cfg.bump_shared_revision(baseline);
        if let Err(e) = save_config_to_disk(&cfg) {
            return err_response(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
        (
            cfg.host_enabled,
            cfg.shared_config_rev,
            cfg.shared_config_updated_at,
        )
    };
    state
        .app
        .state::<PeerState>()
        .refresh_mdns_registration(host_enabled, shared_rev, shared_updated_at);
    Json(serde_json::json!({ "ok": true, "shared_config_rev": shared_rev })).into_response()
}

#[derive(Deserialize)]
struct DeviceNamePayload {
    name: String,
}

async fn handle_device_name(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<DeviceNamePayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let peer_state = state.app.state::<PeerState>();
    let cfg_state = state.app.state::<ConfigState>();
    match update_local_device_name_with_state(payload.name, &peer_state, &cfg_state) {
        Ok(info) => Json(info).into_response(),
        Err(e) => err_response(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct TrustRequestPayload {
    node_id: String,
    device_name: String,
    ip: String,
    port: u16,
    #[serde(default)]
    stream_only: bool,
}

async fn handle_trust_request(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<TrustRequestPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let peer_state = state.app.state::<PeerState>();
    match request_peer_trust_with_state(
        state.app.clone(),
        payload.node_id,
        payload.device_name,
        payload.ip,
        payload.port,
        None,
        payload.stream_only,
        &peer_state,
    )
    .await
    {
        Ok(request_id) => Json(serde_json::json!({ "request_id": request_id })).into_response(),
        Err(e) => err_response(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct TrustRespondPayload {
    request_id: String,
    accept: bool,
}

async fn handle_trust_respond(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<TrustRespondPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match respond_peer_trust_for_app(&state.app, payload.request_id, payload.accept).await {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => err_response(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct NodeIdPayload {
    node_id: String,
}

async fn handle_config_sync(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<NodeIdPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let peer_state = state.app.state::<PeerState>();
    match sync_peer_config_with_state(&state.app, payload.node_id, &peer_state).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => err_response(StatusCode::BAD_GATEWAY, e),
    }
}

async fn handle_remove_trust(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<NodeIdPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match crate::peer::remove_trusted_peer(
        state.app.clone(), payload.node_id, state.app.state::<PeerState>(),
    ) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn handle_stream_apps(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<NodeIdPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match fetch_peer_stream_apps_for_app(&state.app, &payload.node_id).await {
        Ok(apps) => Json(serde_json::json!({ "apps": apps })).into_response(),
        Err(e) => err_response(StatusCode::BAD_GATEWAY, e),
    }
}

#[derive(Deserialize)]
struct ManualPinPayload {
    pin: String,
}

async fn handle_manual_streaming_pin(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<ManualPinPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match crate::host_engine::submit_manual_streaming_pin_for_app(&state.app, &payload.pin).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(message) => err_response(StatusCode::BAD_REQUEST, message),
    }
}

#[derive(Deserialize)]
struct StreamStartPayload {
    node_id: String,
    app_name: Option<String>,
}

async fn handle_stream_start(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
    Json(payload): Json<StreamStartPayload>,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Ok(mut events) = state.stream_events.lock() {
        events.clear();
    }
    if let Ok(mut err) = state.last_stream_error.lock() {
        *err = None;
    }
    let app = state.app.clone();
    let last_err = state.last_stream_error.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = connect_peer_stream_for_app(&app, &payload.node_id, payload.app_name, None).await
        {
            if let Ok(mut guard) = last_err.lock() {
                *guard = Some(e);
            }
        }
    });
    Json(serde_json::json!({ "started": true })).into_response()
}

async fn handle_stream_stop(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let tracker = state.app.state::<ProcessTracker>();
    let pid = tracker.active.lock().ok().and_then(|g| {
        g.as_ref().filter(|info| info.kind == "moonlight").and_then(|info| info.pid)
    });
    if pid.is_some() {
        if let Err(e) = crate::games::terminate_active_app(state.app.clone(), tracker).await {
            return err_response(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    }
    Json(serde_json::json!({ "stopped": true, "pid": pid })).into_response()
}

async fn handle_shutdown(
    AxumState(state): AxumState<ControlState>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let app = state.app.clone();
    tauri::async_runtime::spawn(async move {
        app.state::<HostEngineState>().stop().await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        crate::windows_sys::exit_to_desktop(app);
    });
    Json(serde_json::json!({ "shutting_down": true })).into_response()
}

pub fn start_streaming_control_server(app: AppHandle) {
    let Some(dir) = directory() else {
        return;
    };
    let token = Uuid::new_v4().simple().to_string();
    let stream_events = Arc::new(Mutex::new(Vec::new()));
    let last_stream_error = Arc::new(Mutex::new(None));

    let events_sink = stream_events.clone();
    app.listen("stream:status", move |event| {
        if let Ok(parsed) = serde_json::from_str::<StreamStatusEvent>(event.payload()) {
            if matches!(
                parsed.stage.as_str(),
                "app_list" | "pairing" | "launching" | "waiting_video" | "window_ready"
                | "retry" | "reconnect" | "exited" | "failed"
            ) {
                if let Ok(mut list) = events_sink.lock() {
                    list.push(parsed);
                }
            }
        }
    });

    let control_state = ControlState {
        app,
        token: token.clone(),
        stream_events,
        last_stream_error,
    };

    tauri::async_runtime::spawn(async move {
        let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            return;
        };
        let meta = serde_json::json!({
            "pid": std::process::id(),
            "port": addr.port(),
            "token": token,
        });
        if crate::config::write_json_atomic(&dir.join("control.json"), &meta).is_err() {
            return;
        }

        let router = Router::new()
            .route("/control/v1/status", get(handle_status))
            .route("/control/v1/host-enable", post(handle_host_enable))
            .route("/control/v1/device-name", post(handle_device_name))
            .route("/control/v1/config/theme", post(handle_set_theme))
            .route("/control/v1/trust/request", post(handle_trust_request))
            .route("/control/v1/trust/respond", post(handle_trust_respond))
            .route("/control/v1/config/sync", post(handle_config_sync))
            .route("/control/v1/trust/remove", post(handle_remove_trust))
            .route("/control/v1/stream/apps", post(handle_stream_apps))
            .route("/control/v1/stream/manual-pin", post(handle_manual_streaming_pin))
            .route("/control/v1/stream/start", post(handle_stream_start))
            .route("/control/v1/stream/stop", post(handle_stream_stop))
            .route("/control/v1/shutdown", post(handle_shutdown))
            .with_state(control_state);

        let _ = axum::serve(listener, router).await;
    });
}
