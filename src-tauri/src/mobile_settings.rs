use crate::config::{merge_changes, save_config_to_disk, AppConfig, ConfigState};
use crate::{tools_manager, windows_sys};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

const SESSION_DURATION: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub struct MobileSettings(Mutex<Option<Session>>);

struct Session {
    token: String,
    expires: Instant,
    _stop: oneshot::Sender<()>,
}

#[derive(Clone)]
struct Server {
    app: AppHandle,
    address: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    url: String,
    expires_at: u128,
}

fn lan_address() -> Result<Ipv4Addr, String> {
    let mut addresses: Vec<_> = if_addrs::get_if_addrs()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(address) if address.ip.is_private() && address.prefixlen < 32 => {
                Some(address.ip)
            }
            _ => None,
        })
        .collect();
    if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        if socket.connect((Ipv4Addr::new(1, 1, 1, 1), 53)).is_ok() {
            if let Ok(std::net::SocketAddr::V4(route)) = socket.local_addr() {
                if addresses.contains(route.ip()) {
                    return Ok(*route.ip());
                }
            }
        }
    }
    addresses.sort_by_key(|ip| (ip.octets()[0] != 192, *ip));
    addresses
        .into_iter()
        .next()
        .ok_or_else(|| "请先将电脑连入局域网。".into())
}

#[tauri::command]
pub async fn start_mobile_settings(_app: AppHandle) -> Result<Pairing, String> {
    Err("手机扫码设置暂未启用加密传输，请在本机或已互信设备间自动同步设置。".into())
}

#[allow(dead_code)]
async fn _start_mobile_settings_legacy(app: AppHandle) -> Result<Pairing, String> {
    let listener = TcpListener::bind((lan_address()?, 0))
        .await
        .map_err(|error| error.to_string())?;
    let address = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .to_string();
    let token = Uuid::new_v4().simple().to_string();
    let (stop, stopped) = oneshot::channel();
    let server = Server {
        app: app.clone(),
        address: address.clone(),
    };
    let router = Router::new()
        .route("/mobile-settings", get(page))
        .route("/assets/{name}", get(asset))
        .route("/tmdb-logo.svg", get(logo))
        .route("/api/settings", get(settings).put(update_settings))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(middleware::from_fn_with_state(
            server.clone(),
            guard_request,
        ))
        .with_state(server);

    let expires = Instant::now() + SESSION_DURATION;
    let sessions = app.state::<MobileSettings>();
    *sessions.0.lock().map_err(|error| error.to_string())? = Some(Session {
        token: token.clone(),
        expires,
        _stop: stop,
    });
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = stopped => {}
            _ = tokio::time::sleep_until(expires.into()) => {}
            _ = axum::serve(listener, router) => {}
        }
    });

    Ok(Pairing {
        url: format!("http://{address}/mobile-settings#{token}"),
        expires_at: (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            + SESSION_DURATION)
            .as_millis(),
    })
}

#[tauri::command]
pub fn stop_mobile_settings(
    token: String,
    state: tauri::State<'_, MobileSettings>,
) -> Result<(), String> {
    let mut session = state.0.lock().map_err(|error| error.to_string())?;
    if session
        .as_ref()
        .is_some_and(|session| session.token == token)
    {
        session.take();
    }
    Ok(())
}

async fn guard_request(State(server): State<Server>, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if host != Some(server.address.as_str()) {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    if request.uri().path().starts_with("/api/") {
        let token = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        let state = server.app.state::<MobileSettings>();
        let authorized = state.0.lock().ok().is_some_and(|session| {
            session.as_ref().is_some_and(|session| {
                token == Some(session.token.as_str()) && Instant::now() < session.expires
            })
        });
        if !authorized {
            return (
                StatusCode::UNAUTHORIZED,
                "扫码会话已失效，请回到电脑重新扫码。",
            )
                .into_response();
        }
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
    response
}

fn web_asset(app: &AppHandle, path: &str) -> Response {
    match app.asset_resolver().get(path.to_owned()) {
        Some(asset) => ([(header::CONTENT_TYPE, asset.mime_type)], asset.bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn page(State(server): State<Server>) -> Response {
    web_asset(&server.app, "mobile-settings.html")
}

async fn logo(State(server): State<Server>) -> Response {
    web_asset(&server.app, "tmdb-logo.svg")
}

async fn asset(
    State(server): State<Server>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || !(name.ends_with(".js") || name.ends_with(".css"))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    web_asset(&server.app, &format!("assets/{name}"))
}

fn visible_config(config: &AppConfig) -> AppConfig {
    let mut visible = config.clone();
    visible.custom_games.clear();
    visible.streaming_hosts.clear();
    visible.tmdb_api_key = config.tmdb_api_key.as_ref().map(|_| String::new());
    for server in &mut visible.media_servers {
        server.api_key.clear();
    }
    for share in &mut visible.network_shares {
        share.password = None;
    }
    visible
}

type HttpError = (StatusCode, String);

fn server_error(error: impl ToString) -> HttpError {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

async fn settings(State(server): State<Server>) -> Result<impl IntoResponse, HttpError> {
    let state = server.app.state::<ConfigState>();
    let config = {
        let stored = state.0.lock().map_err(server_error)?;
        visible_config(&stored)
    };
    let tools = tools_manager::inspect_tools(&config.tools);
    Ok(Json(serde_json::json!({
        "config": config,
        "displays": windows_sys::get_displays(),
        "audioDevices": windows_sys::get_audio_devices(),
        "tools": tools,
    })))
}

#[derive(Deserialize)]
struct SettingsUpdate {
    previous: AppConfig,
    config: AppConfig,
}

async fn update_settings(
    State(server): State<Server>,
    Json(update): Json<SettingsUpdate>,
) -> Result<Json<AppConfig>, HttpError> {
    let state = server.app.state::<ConfigState>();
    let saved = {
        let mut stored = state.0.lock().map_err(server_error)?;
        let mut visible = serde_json::to_value(visible_config(&stored)).map_err(server_error)?;
        let previous = serde_json::to_value(update.previous).map_err(server_error)?;
        let next = serde_json::to_value(update.config).map_err(server_error)?;
        for key in [
            "display_settings",
            "tools",
            "media_servers",
            "network_shares",
            "tmdb_api_key",
            "ui_sounds",
            "theme",
            "streaming_quality",
        ] {
            merge_changes(&mut visible[key], &previous[key], &next[key])
                .map_err(|error| (StatusCode::CONFLICT, error))?;
        }
        let changed: AppConfig = serde_json::from_value(visible).map_err(server_error)?;
        let mut config = stored.clone();
        config.display_settings = changed.display_settings;
        config.tools = changed.tools;
        config.ui_sounds = changed.ui_sounds;
        config.theme = changed.theme;
        config.streaming_quality = changed.streaming_quality;
        config.tmdb_api_key = match changed.tmdb_api_key {
            Some(key) if key.is_empty() => config.tmdb_api_key,
            key => key,
        };
        config.media_servers = changed.media_servers;
        for item in &mut config.media_servers {
            if let Some(existing) = stored
                .media_servers
                .iter()
                .find(|existing| existing.id == item.id)
            {
                item.api_key.clone_from(&existing.api_key);
            }
        }
        config.network_shares = changed.network_shares;
        for item in &mut config.network_shares {
            if let Some(existing) = stored
                .network_shares
                .iter()
                .find(|existing| existing.id == item.id)
            {
                item.password.clone_from(&existing.password);
            }
        }
        let shared_changed = stored.shared_profile() != config.shared_profile();
        if shared_changed {
            config.bump_shared_revision(stored.shared_config_rev);
        }
        save_config_to_disk(&config).map_err(server_error)?;
        if stored.network_shares != config.network_shares || stored.tmdb_api_key != config.tmdb_api_key {
            server.app.state::<crate::media_scrape::MediaScraper>().rescan();
        }
        *stored = config.clone();
        (config, shared_changed)
    };
    let (saved, shared_changed) = saved;
    if shared_changed {
        let peer_state = server.app.state::<crate::peer::PeerState>();
        peer_state.refresh_mdns_registration(
            saved.host_enabled,
            saved.shared_config_rev,
            saved.shared_config_updated_at,
        );
        if saved.auto_sync_config {
            peer_state.push_shared_config_to_peers(server.app.clone());
        }
    }
    let _ = server.app.emit_to("main", "settings:changed", ());
    Ok(Json(visible_config(&saved)))
}
