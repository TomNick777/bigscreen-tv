use crate::gamepad::{GamepadState, InputMode};
use crate::windows_sys;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

const SESSION_DURATION: Duration = Duration::from_secs(15 * 60);

const VIRTUAL_INTERFACE_PATTERNS: &[&str] = &[
    "vethernet",
    "wsl",
    "hyper-v",
    "docker",
    "tailscale",
    "wireguard",
    "clash",
    "mihomo",
    "sing-box",
    "wintun",
    "openvpn",
    "nordlynx",
    "vmware",
    "virtualbox",
    "vbox",
    "zerotier",
    "radmin",
    "hamachi",
    "loopback",
    "npcap",
    "bluetooth",
    "teredo",
    "isatap",
];

#[derive(Default)]
pub struct MobileRemote(Mutex<Option<Session>>);

struct Session {
    token: String,
    expires: Instant,
    _stop: oneshot::Sender<()>,
}

impl Session {
    fn is_active(&self, token: &str) -> bool {
        self.token == token && Instant::now() < self.expires
    }
}

#[derive(Clone)]
struct Server {
    app: AppHandle,
    allowed_hosts: Arc<HashSet<String>>,
    token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    url: String,
    expires_at: u128,
}

fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if VIRTUAL_INTERFACE_PATTERNS
        .iter()
        .any(|pat| lower.contains(pat))
    {
        return true;
    }
    lower == "tun"
        || lower == "tap"
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.contains(" tun")
        || lower.contains(" tap")
}

fn lan_rank(ip: Ipv4Addr) -> (bool, bool, Ipv4Addr) {
    let first = ip.octets()[0];
    (first != 192, first != 10, ip)
}

fn select_lan_address(
    candidates: &[(String, Ipv4Addr)],
    route_ip: Option<Ipv4Addr>,
) -> Result<Ipv4Addr, String> {
    let mut physical: Vec<Ipv4Addr> = candidates
        .iter()
        .filter(|(name, _)| !is_virtual_interface(name))
        .map(|(_, ip)| *ip)
        .collect();
    if let Some(route) = route_ip {
        if physical.contains(&route) {
            return Ok(route);
        }
    }
    physical.sort_by_key(|ip| lan_rank(*ip));
    if let Some(ip) = physical.into_iter().next() {
        return Ok(ip);
    }

    let mut fallback: Vec<Ipv4Addr> = candidates.iter().map(|(_, ip)| *ip).collect();
    if let Some(route) = route_ip {
        if fallback.contains(&route) {
            return Ok(route);
        }
    }
    fallback.sort_by_key(|ip| lan_rank(*ip));
    fallback
        .into_iter()
        .next()
        .ok_or_else(|| "请先将电脑连入局域网。".into())
}

fn lan_candidates() -> Result<(Ipv4Addr, Vec<Ipv4Addr>), String> {
    let candidates: Vec<(String, Ipv4Addr)> = if_addrs::get_if_addrs()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(address) if address.ip.is_private() && address.prefixlen < 32 => {
                Some((interface.name, address.ip))
            }
            _ => None,
        })
        .collect();

    let route_ip = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .ok()
        .and_then(|socket| {
            socket.connect((Ipv4Addr::new(1, 1, 1, 1), 53)).ok()?;
            match socket.local_addr().ok()? {
                std::net::SocketAddr::V4(route) => Some(*route.ip()),
                _ => None,
            }
        });

    let primary = select_lan_address(&candidates, route_ip)?;
    let all_ips = candidates.into_iter().map(|(_, ip)| ip).collect();
    Ok((primary, all_ips))
}

fn is_valid_host_and_origin(
    allowed_hosts: &HashSet<String>,
    host: Option<&str>,
    origin: Option<&str>,
) -> Result<(), StatusCode> {
    let Some(host) = host.filter(|h| allowed_hosts.contains(*h)) else {
        return Err(StatusCode::MISDIRECTED_REQUEST);
    };
    if let Some(origin) = origin {
        if origin.strip_prefix("http://") != Some(host) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}

pub fn stop_if_active(app: &AppHandle) {
    let stopped = app
        .state::<MobileRemote>()
        .0
        .lock()
        .ok()
        .and_then(|mut session| session.take())
        .is_some();
    if stopped {
        let _ = app.emit_to("main", "mobile-remote:stopped", ());
    }
}

#[tauri::command]
pub async fn start_mobile_remote(app: AppHandle) -> Result<Pairing, String> {
    let (primary_ip, all_ips) = lan_candidates()?;
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let address = format!("{primary_ip}:{port}");

    let mut allowed_hosts = HashSet::new();
    allowed_hosts.insert(address.clone());
    for ip in all_ips {
        allowed_hosts.insert(format!("{ip}:{port}"));
    }
    allowed_hosts.insert(format!("{}:{port}", Ipv4Addr::LOCALHOST));

    let token = Uuid::new_v4().simple().to_string();
    let (stop, stopped) = oneshot::channel();
    let server = Server {
        app: app.clone(),
        allowed_hosts: Arc::new(allowed_hosts),
        token: token.clone(),
    };
    let router = Router::new()
        .route("/remote", get(page))
        .route("/assets/{name}", get(asset))
        .route(
            "/api/remote",
            get(|| async { StatusCode::NO_CONTENT }).post(control),
        )
        .layer(DefaultBodyLimit::max(2048))
        .layer(middleware::from_fn_with_state(
            server.clone(),
            guard_request,
        ))
        .with_state(server);

    let expires = Instant::now() + SESSION_DURATION;
    *app.state::<MobileRemote>()
        .0
        .lock()
        .map_err(|error| error.to_string())? = Some(Session {
        token: token.clone(),
        expires,
        _stop: stop,
    });

    let cleanup_app = app.clone();
    let cleanup_token = token.clone();
    tauri::async_runtime::spawn(async move {
        let expired = tokio::select! {
            _ = stopped => false,
            _ = tokio::time::sleep_until(expires.into()) => true,
            _ = axum::serve(listener, router) => false,
        };
        if expired {
            let cleared = cleanup_app
                .state::<MobileRemote>()
                .0
                .lock()
                .ok()
                .is_some_and(|mut slot| {
                    if slot.as_ref().is_some_and(|s| s.token == cleanup_token) {
                        slot.take();
                        true
                    } else {
                        false
                    }
                });
            if cleared {
                let _ = cleanup_app.emit_to("main", "mobile-remote:stopped", ());
            }
        }
    });

    Ok(Pairing {
        url: format!("http://{address}/remote#{token}"),
        expires_at: (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            + SESSION_DURATION)
            .as_millis(),
    })
}

#[tauri::command]
pub fn stop_mobile_remote(
    token: String,
    state: tauri::State<'_, MobileRemote>,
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
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if let Err(status) = is_valid_host_and_origin(&server.allowed_hosts, host, origin) {
        return status.into_response();
    }
    if request.uri().path().starts_with("/api/") {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        let authorized = {
            let state = server.app.state::<MobileRemote>();
            let guard = state.0.lock().ok();
            guard.is_some_and(|session| {
                session.as_ref().is_some_and(|session| {
                    token == Some(server.token.as_str()) && session.is_active(&server.token)
                })
            })
        };
        if !authorized {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
            .parse()
            .unwrap(),
    );
    response
}

fn web_asset(app: &AppHandle, path: &str) -> Response {
    match app.asset_resolver().get(path.to_owned()) {
        Some(asset) => ([(header::CONTENT_TYPE, asset.mime_type)], asset.bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn page(State(server): State<Server>) -> Response {
    web_asset(&server.app, "mobile-remote.html")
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum RemoteAction {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Home,
    Games,
    Streaming,
    Media,
    Video,
    Search { query: String },
    PlayPause,
    VolumeDown,
    VolumeUp,
}

impl<'de> Deserialize<'de> for RemoteAction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RawRemoteAction {
            action: String,
            query: Option<String>,
        }

        let raw = RawRemoteAction::deserialize(deserializer)?;
        if raw.action == "search" {
            let query = raw
                .query
                .ok_or_else(|| serde::de::Error::missing_field("query"))?;
            return Ok(RemoteAction::Search { query });
        }
        if raw.query.is_some() {
            return Err(serde::de::Error::unknown_field("query", &["action"]));
        }
        match raw.action.as_str() {
            "up" => Ok(RemoteAction::Up),
            "down" => Ok(RemoteAction::Down),
            "left" => Ok(RemoteAction::Left),
            "right" => Ok(RemoteAction::Right),
            "confirm" => Ok(RemoteAction::Confirm),
            "back" => Ok(RemoteAction::Back),
            "home" => Ok(RemoteAction::Home),
            "games" => Ok(RemoteAction::Games),
            "streaming" => Ok(RemoteAction::Streaming),
            "media" => Ok(RemoteAction::Media),
            "video" => Ok(RemoteAction::Video),
            "play_pause" => Ok(RemoteAction::PlayPause),
            "volume_down" => Ok(RemoteAction::VolumeDown),
            "volume_up" => Ok(RemoteAction::VolumeUp),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &[
                    "up",
                    "down",
                    "left",
                    "right",
                    "confirm",
                    "back",
                    "home",
                    "games",
                    "streaming",
                    "media",
                    "video",
                    "search",
                    "play_pause",
                    "volume_down",
                    "volume_up",
                ],
            )),
        }
    }
}

async fn control(
    State(server): State<Server>,
    Json(mut action): Json<RemoteAction>,
) -> Result<StatusCode, (StatusCode, &'static str)> {
    use RemoteAction::*;
    let app = &server.app;
    let unavailable = (
        StatusCode::CONFLICT,
        "请在电视上打开 BigScreen TV 对应页面。",
    );
    let failed = (StatusCode::INTERNAL_SERVER_ERROR, "电视暂时无法执行操作。");

    {
        let remote = app.state::<MobileRemote>();
        let session = remote.0.lock().map_err(|_| failed)?;
        if !session
            .as_ref()
            .is_some_and(|session| session.is_active(&server.token))
        {
            return Err((StatusCode::UNAUTHORIZED, "遥控会话已结束。"));
        }
    }

    if let Search { query } = &mut action {
        *query = query.trim().to_owned();
        if query.is_empty() || query.chars().count() > 120 || query.chars().any(char::is_control) {
            return Err((StatusCode::BAD_REQUEST, "请输入 1–120 个字符的片名。"));
        }
    }

    let main = app.get_webview_window("main").ok_or(unavailable)?;
    if !main.is_visible().unwrap_or(false) || main.is_minimized().unwrap_or(true) {
        return Err(unavailable);
    }

    if matches!(action, VolumeDown | VolumeUp) {
        let delta = if matches!(action, VolumeUp) {
            0.05
        } else {
            -0.05
        };
        windows_sys::adjust_master_volume(delta).map_err(|_| failed)?;
        return Ok(StatusCode::NO_CONTENT);
    }

    if windows_sys::is_overlay_visible()
        && app
            .get_webview_window("overlay")
            .is_some_and(|window| window.is_visible().unwrap_or(false))
    {
        return Err((StatusCode::CONFLICT, "请先关闭电视上的控制中心。"));
    }

    let mode = {
        *app.state::<GamepadState>()
            .mode
            .lock()
            .map_err(|_| failed)?
    };

    match mode {
        InputMode::UiNav if matches!(action, PlayPause) => {
            return Err((StatusCode::CONFLICT, "当前没有正在播放的影片。"));
        }
        InputMode::UiNav => {
            app.emit_to("main", "remote:action", action)
                .map_err(|_| failed)?;
        }
        InputMode::MediaPlayer => {
            let player_action = match action {
                PlayPause => "play_pause",
                Up => "up",
                Down => "down",
                Left => "seek_back",
                Right => "seek_forward",
                Confirm => "pause",
                Back => "close",
                _ => {
                    return Err((
                        StatusCode::CONFLICT,
                        "请先按返回退出播放，再切换电视页面。",
                    ));
                }
            };
            app.emit_to("main", "media:action", player_action)
                .map_err(|_| failed)?;
        }
        InputMode::BiliPlayer => match action {
            Up => crate::gamepad::send_named_key("up"),
            Down => crate::gamepad::send_named_key("down"),
            Left => crate::gamepad::send_named_key("left"),
            Right => crate::gamepad::send_named_key("right"),
            PlayPause => crate::gamepad::send_named_key("space"),
            Confirm => crate::gamepad::send_named_key("enter"),
            Back => {
                crate::web_viewer::close_web_viewer(app.clone()).map_err(|_| failed)?;
            }
            Home | Games | Streaming | Media | Video | Search { .. } => {
                crate::web_viewer::close_web_viewer(app.clone()).map_err(|_| failed)?;
                app.emit_to("main", "remote:action", action)
                    .map_err(|_| failed)?;
            }
            VolumeDown | VolumeUp => unreachable!(),
        },
        _ => return Err(unavailable),
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_lan_address_skips_virtual_adapters_even_when_default_route() {
        let candidates = vec![
            ("vEthernet (WSL)".to_string(), Ipv4Addr::new(172, 24, 16, 1)),
            ("Tailscale".to_string(), Ipv4Addr::new(10, 0, 0, 2)),
            ("WLAN".to_string(), Ipv4Addr::new(192, 168, 1, 88)),
        ];
        let picked = select_lan_address(&candidates, Some(Ipv4Addr::new(172, 24, 16, 1))).unwrap();
        assert_eq!(picked, Ipv4Addr::new(192, 168, 1, 88));
    }

    #[test]
    fn select_lan_address_uses_physical_route_when_multiple_physical_nics() {
        let candidates = vec![
            ("Ethernet".to_string(), Ipv4Addr::new(192, 168, 50, 12)),
            ("WLAN".to_string(), Ipv4Addr::new(10, 10, 0, 5)),
        ];
        let picked = select_lan_address(&candidates, Some(Ipv4Addr::new(10, 10, 0, 5))).unwrap();
        assert_eq!(picked, Ipv4Addr::new(10, 10, 0, 5));
    }

    #[test]
    fn select_lan_address_errors_when_no_private_interface() {
        assert!(select_lan_address(&[], None).is_err());
    }

    #[test]
    fn host_and_origin_guard_allows_any_local_lan_nic_and_blocks_foreign_hosts() {
        let allowed: HashSet<String> = [
            "192.168.1.88:54321".to_string(),
            "10.0.0.5:54321".to_string(),
        ]
        .into_iter()
        .collect();

        assert!(is_valid_host_and_origin(
            &allowed,
            Some("192.168.1.88:54321"),
            Some("http://192.168.1.88:54321")
        )
        .is_ok());
        assert!(is_valid_host_and_origin(&allowed, Some("10.0.0.5:54321"), None).is_ok());
        assert_eq!(
            is_valid_host_and_origin(&allowed, Some("evil.example:54321"), None),
            Err(StatusCode::MISDIRECTED_REQUEST)
        );
        assert_eq!(
            is_valid_host_and_origin(
                &allowed,
                Some("192.168.1.88:54321"),
                Some("http://10.0.0.5:54321")
            ),
            Err(StatusCode::FORBIDDEN)
        );
    }

    #[test]
    fn remote_action_parses_video_and_rejects_unknown_fields() {
        let video: RemoteAction = serde_json::from_str(r#"{"action":"video"}"#).unwrap();
        assert_eq!(video, RemoteAction::Video);
        let search: RemoteAction =
            serde_json::from_str(r#"{"action":"search","query":"沙丘"}"#).unwrap();
        assert_eq!(
            search,
            RemoteAction::Search {
                query: "沙丘".to_string()
            }
        );
        assert!(
            serde_json::from_str::<RemoteAction>(r#"{"action":"video","extra":true}"#).is_err()
        );
    }

    #[test]
    fn session_is_active_respects_token_and_expiry() {
        let (tx, _rx) = oneshot::channel();
        let active = Session {
            token: "abc".into(),
            expires: Instant::now() + Duration::from_secs(60),
            _stop: tx,
        };
        assert!(active.is_active("abc"));
        assert!(!active.is_active("wrong"));

        let (tx2, _rx2) = oneshot::channel();
        let expired = Session {
            token: "abc".into(),
            expires: Instant::now() - Duration::from_secs(1),
            _stop: tx2,
        };
        assert!(!expired.is_active("abc"));
    }
}
