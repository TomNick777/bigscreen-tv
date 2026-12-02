use crate::config::{app_data_dir, save_config_to_disk, write_json_atomic, ConfigState, SharedConfig};
use crate::games::ProcessTracker;
use crate::host_engine::HostEngineState;
use crate::streaming::{self, StreamSession};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, Request, State as AxumState};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::net::TcpListener;
use uuid::Uuid;

const PEER_SERVICE_TYPE: &str = "_bigscreen._tcp.local.";
const DEFAULT_PEER_PORT: u16 = 47890;
const TRUST_REQUEST_TTL_SECS: i64 = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub node_id: String,
    pub device_name: String,
    pub last_ip: String,
    pub last_port: u16,
    pub mac: Option<String>,
    /// Token sent when calling this peer
    pub outbound_token: String,
    /// Token required when this peer calls us
    pub inbound_token: String,
    pub trusted_at: i64,
    #[serde(default)]
    pub last_synced_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerStore {
    pub node_id: String,
    pub device_name: String,
    #[serde(default)]
    pub trusted_peers: Vec<TrustedPeer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub node_id: String,
    pub device_name: String,
    pub ip: String,
    pub port: u16,
    pub mac: Option<String>,
    pub host_enabled: bool,
    pub version: String,
    pub shared_rev: u64,
    pub shared_updated_at: i64,
    pub last_seen: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalPeerInfo {
    pub node_id: String,
    pub device_name: String,
    pub ip: Option<String>,
    pub port: u16,
    pub mac: Option<String>,
    pub host_enabled: bool,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerView {
    pub node_id: String,
    pub device_name: String,
    pub ip: String,
    pub port: u16,
    pub mac: Option<String>,
    pub host_enabled: bool,
    pub online: bool,
    pub trusted: bool,
    pub version: Option<String>,
    pub shared_rev: Option<u64>,
    pub last_synced_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingTrustRequest {
    pub request_id: String,
    pub from_node_id: String,
    pub from_device_name: String,
    pub from_ip: String,
    pub from_port: u16,
    pub from_mac: Option<String>,
    pub code: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrustResultEvent {
    pub node_id: String,
    pub device_name: String,
    pub accepted: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedConfigEnvelope {
    pub rev: u64,
    pub updated_at: i64,
    pub source_node_id: String,
    pub device_name: String,
    pub shared: SharedConfig,
    #[serde(skip)]
    pub media_manual_matches: HashMap<String, crate::media_details::MediaMetadata>,
    #[serde(skip)]
    pub media_watch_progress: HashMap<String, crate::media_player::WatchProgress>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SharedConfigSyncRequest {
    #[serde(default)]
    force: bool,
    envelope: SharedConfigEnvelope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SharedConfigSyncResponse {
    status: String,
    local_envelope: Option<SharedConfigEnvelope>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigSyncedEvent {
    pub from_node_id: String,
    pub from_device_name: String,
    pub rev: u64,
    pub direction: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PeerSyncResult {
    pub node_id: String,
    pub device_name: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone)]
enum TrustDecision {
    Pending,
    Accepted { peer_token: String },
    Rejected,
}

#[derive(Debug, Clone)]
struct InboundTrustEntry {
    request: PendingTrustRequest,
    offered_token: String,
    decision: TrustDecision,
}

pub struct PeerState {
    inner: Arc<PeerInner>,
}

struct PeerInner {
    store_path: PathBuf,
    store: Mutex<PeerStore>,
    discovered: Mutex<BTreeMap<String, DiscoveredPeer>>,
    fullname_to_node: Mutex<HashMap<String, String>>,
    inbound_trust: Mutex<HashMap<String, InboundTrustEntry>>,
    control_port: Mutex<u16>,
    lan_ip: Mutex<Option<Ipv4Addr>>,
    mac_address: Mutex<Option<String>>,
    mdns: Mutex<Option<ServiceDaemon>>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "BigScreen-PC".to_string())
}

fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .ok()?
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
            if let Ok(SocketAddr::V4(route)) = socket.local_addr() {
                if addresses.contains(route.ip()) {
                    return Some(*route.ip());
                }
            }
        }
    }
    addresses.sort_by_key(|ip| (ip.octets()[0] != 192, *ip));
    addresses.into_iter().next()
}

#[cfg(windows)]
fn detect_mac_for_ipv4(ip: Ipv4Addr) -> Option<String> {
    use windows::Win32::NetworkManagement::IpHelper::SendARP;

    let dest = u32::from_ne_bytes(ip.octets());
    let mut mac = [0u8; 8];
    let mut len: u32 = 6;
    let status = unsafe { SendARP(dest, 0, mac.as_mut_ptr() as *mut _, &mut len) };
    if status == 0 && len == 6 {
        Some(format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
        ))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn detect_mac_for_ipv4(_ip: Ipv4Addr) -> Option<String> {
    None
}

fn load_or_create_store(path: &Path) -> PeerStore {
    match fs::read(path) {
        Ok(bytes) => {
            if let Ok(store) = serde_json::from_slice::<PeerStore>(&bytes) {
                if !store.node_id.trim().is_empty() {
                    return store;
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => {}
    }
    let store = PeerStore {
        node_id: Uuid::new_v4().to_string(),
        device_name: default_device_name(),
        trusted_peers: Vec::new(),
    };
    let _ = write_json_atomic(path, &store);
    store
}

fn save_store(path: &Path, store: &PeerStore) -> Result<(), String> {
    write_json_atomic(path, store).map_err(|e| format!("保存设备互信状态失败：{e}"))
}

fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

fn generate_six_digit_code() -> String {
    let bytes = *Uuid::new_v4().as_bytes();
    let num = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 1_000_000;
    format!("{num:06}")
}

impl PeerState {
    pub fn new() -> Self {
        let store_path = app_data_dir().join("peer_state.json");
        let store = load_or_create_store(&store_path);
        let lan_ip = detect_lan_ipv4();
        let mac_address = lan_ip.and_then(detect_mac_for_ipv4);
        Self {
            inner: Arc::new(PeerInner {
                store_path,
                store: Mutex::new(store),
                discovered: Mutex::new(BTreeMap::new()),
                fullname_to_node: Mutex::new(HashMap::new()),
                inbound_trust: Mutex::new(HashMap::new()),
                control_port: Mutex::new(0),
                lan_ip: Mutex::new(lan_ip),
                mac_address: Mutex::new(mac_address),
                mdns: Mutex::new(None),
            }),
        }
    }

    pub fn local_info(&self, host_enabled: bool) -> LocalPeerInfo {
        let store = self.inner.store.lock().unwrap();
        let port = *self.inner.control_port.lock().unwrap();
        let ip = self.inner.lan_ip.lock().unwrap().map(|v| v.to_string());
        let mac = self.inner.mac_address.lock().unwrap().clone();
        LocalPeerInfo {
            node_id: store.node_id.clone(),
            device_name: store.device_name.clone(),
            ip,
            port,
            mac,
            host_enabled,
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    pub fn list_views(&self) -> Vec<PeerView> {
        let store = self.inner.store.lock().unwrap();
        let discovered = self.inner.discovered.lock().unwrap();
        let mut by_id: BTreeMap<String, PeerView> = BTreeMap::new();

        for peer in &store.trusted_peers {
            let live = discovered.get(&peer.node_id);
            by_id.insert(
                peer.node_id.clone(),
                PeerView {
                    node_id: peer.node_id.clone(),
                    device_name: live
                        .map(|d| d.device_name.clone())
                        .unwrap_or_else(|| peer.device_name.clone()),
                    ip: live
                        .map(|d| d.ip.clone())
                        .unwrap_or_else(|| peer.last_ip.clone()),
                    port: live.map(|d| d.port).unwrap_or(peer.last_port),
                    mac: live.and_then(|d| d.mac.clone()).or_else(|| peer.mac.clone()),
                    host_enabled: live.map(|d| d.host_enabled).unwrap_or(false),
                    online: live.is_some(),
                    trusted: true,
                    version: live.map(|d| d.version.clone()),
                    shared_rev: live.map(|d| d.shared_rev),
                    last_synced_at: peer.last_synced_at,
                },
            );
        }

        for (node_id, live) in discovered.iter() {
            if !by_id.contains_key(node_id) {
                by_id.insert(
                    node_id.clone(),
                    PeerView {
                        node_id: node_id.clone(),
                        device_name: live.device_name.clone(),
                        ip: live.ip.clone(),
                        port: live.port,
                        mac: live.mac.clone(),
                        host_enabled: live.host_enabled,
                        online: true,
                        trusted: false,
                        version: Some(live.version.clone()),
                        shared_rev: Some(live.shared_rev),
                        last_synced_at: None,
                    },
                );
            }
        }

        let mut list: Vec<PeerView> = by_id.into_values().collect();
        list.sort_by(|a, b| {
            b.trusted
                .cmp(&a.trusted)
                .then(b.online.cmp(&a.online))
                .then(a.device_name.cmp(&b.device_name))
        });
        list
    }

    pub fn pending_requests(&self) -> Vec<PendingTrustRequest> {
        let now = now_unix();
        let mut map = self.inner.inbound_trust.lock().unwrap();
        map.retain(|_, entry| now - entry.request.created_at <= TRUST_REQUEST_TTL_SECS);
        let mut items: Vec<PendingTrustRequest> = map
            .values()
            .filter(|e| matches!(e.decision, TrustDecision::Pending))
            .map(|e| e.request.clone())
            .collect();
        items.sort_by_key(|r| r.created_at);
        items
    }

    pub fn refresh_mdns_registration(
        &self,
        host_enabled: bool,
        shared_rev: u64,
        shared_updated_at: i64,
    ) {
        let daemon = self.inner.mdns.lock().unwrap().clone();
        if let Some(daemon) = daemon {
            let port = *self.inner.control_port.lock().unwrap();
            if port > 0 {
                let _ = register_mdns_service(
                    &daemon,
                    &self.inner,
                    port,
                    host_enabled,
                    shared_rev,
                    shared_updated_at,
                );
            }
        }
    }

    pub fn push_shared_config_to_peers(&self, _app: AppHandle) {
        // No authenticated transport is available for background sync.

    }
}

fn is_remote_newer(
    remote_rev: u64,
    remote_updated_at: i64,
    remote_node_id: &str,
    local_rev: u64,
    local_updated_at: i64,
    local_node_id: &str,
) -> bool {
    (remote_rev, remote_updated_at, remote_node_id) > (local_rev, local_updated_at, local_node_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnvelopeOrdering {
    RemoteNewer,
    LocalNewer,
    Equal,
}

fn shared_is_populated(shared: &SharedConfig) -> bool {
    *shared != SharedConfig::default()
}

fn compare_envelopes(remote: &SharedConfigEnvelope, local: &SharedConfigEnvelope) -> EnvelopeOrdering {
    if remote.rev == 0 && local.rev == 0 {
        let remote_has = shared_is_populated(&remote.shared);
        let local_has = shared_is_populated(&local.shared);
        match (remote_has, local_has) {
            (true, false) => return EnvelopeOrdering::RemoteNewer,
            (false, true) => return EnvelopeOrdering::LocalNewer,
            (false, false) => return EnvelopeOrdering::Equal,
            (true, true) => {}
        }
    }
    if is_remote_newer(
        remote.rev,
        remote.updated_at,
        &remote.source_node_id,
        local.rev,
        local.updated_at,
        &local.source_node_id,
    ) {
        EnvelopeOrdering::RemoteNewer
    } else if is_remote_newer(
        local.rev,
        local.updated_at,
        &local.source_node_id,
        remote.rev,
        remote.updated_at,
        &remote.source_node_id,
    ) {
        EnvelopeOrdering::LocalNewer
    } else {
        EnvelopeOrdering::Equal
    }
}

fn build_local_envelope(app: &AppHandle, inner: &PeerInner) -> Result<SharedConfigEnvelope, String> {
    let (node_id, device_name) = {
        let store = inner.store.lock().map_err(|e| e.to_string())?;
        (store.node_id.clone(), store.device_name.clone())
    };
    let cfg_state = app.state::<ConfigState>();
    let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    let media_manual_matches = app
        .state::<crate::media_scrape::MediaScraper>()
        .export_manual_matches();
    let media_watch_progress = app
        .state::<crate::media_player::MediaPlayerState>()
        .export_watch_progress();
    Ok(SharedConfigEnvelope {
        rev: cfg.shared_config_rev,
        updated_at: cfg.shared_config_updated_at,
        source_node_id: node_id,
        device_name,
        shared: cfg.shared_profile(),
        media_manual_matches,
        media_watch_progress,
    })
}

fn merge_media_extras(
    app: &AppHandle,
    envelope: &SharedConfigEnvelope,
    prefer_incoming: bool,
) -> Result<(bool, bool), String> {
    let manual_changed = app
        .state::<crate::media_scrape::MediaScraper>()
        .merge_manual_matches(&envelope.media_manual_matches, prefer_incoming)?;
    let progress_changed = app
        .state::<crate::media_player::MediaPlayerState>()
        .merge_watch_progress(&envelope.media_watch_progress)?;
    if manual_changed {
        let _ = app.emit("settings:changed", ());
    }
    if progress_changed {
        let _ = app.emit("media:closed", ());
    }
    Ok((manual_changed, progress_changed))
}

fn mark_peer_synced(inner: &PeerInner, node_id: &str) {
    let snapshot = {
        let mut store = inner.store.lock().unwrap();
        if let Some(peer) = store.trusted_peers.iter_mut().find(|p| p.node_id == node_id) {
            peer.last_synced_at = Some(now_unix());
            Some(store.clone())
        } else {
            None
        }
    };
    if let Some(store) = snapshot {
        let _ = save_store(&inner.store_path, &store);
    }
}

fn apply_remote_envelope(
    app: &AppHandle,
    inner: &PeerInner,
    envelope: &SharedConfigEnvelope,
    direction: &str,
) -> Result<bool, String> {
    let (rescan, host_enabled, rev, updated_at, changed) = {
        let cfg_state = app.state::<ConfigState>();
        let mut guard = cfg_state.0.lock().map_err(|e| e.to_string())?;
        let mut next = guard.clone();
        let applied_rev = if envelope.rev == 0 && shared_is_populated(&envelope.shared) {
            1
        } else {
            envelope.rev
        };
        let changed = next.apply_shared_profile(&envelope.shared, applied_rev, envelope.updated_at);
        let rescan =
            guard.network_shares != next.network_shares || guard.tmdb_api_key != next.tmdb_api_key;
        save_config_to_disk(&next)?;
        let host_enabled = next.host_enabled;
        let rev = next.shared_config_rev;
        let updated_at = next.shared_config_updated_at;
        *guard = next;
        (rescan, host_enabled, rev, updated_at, changed)
    };

    let (manual_changed, progress_changed) = merge_media_extras(app, envelope, true)?;
    let any_changed = changed || manual_changed || progress_changed;

    mark_peer_synced(inner, &envelope.source_node_id);

    if rescan {
        app.state::<crate::media_scrape::MediaScraper>().rescan();
    }

    let daemon = inner.mdns.lock().unwrap().clone();
    if let Some(daemon) = daemon {
        let port = *inner.control_port.lock().unwrap();
        if port > 0 {
            let _ = register_mdns_service(&daemon, inner, port, host_enabled, rev, updated_at);
        }
    }

    if changed {
        let _ = app.emit("settings:changed", ());
    }
    if any_changed {
        let _ = app.emit(
            "peer:config-synced",
            ConfigSyncedEvent {
                from_node_id: envelope.source_node_id.clone(),
                from_device_name: envelope.device_name.clone(),
                rev,
                direction: direction.to_string(),
            },
        );
    }
    let _ = app.emit("peer:updated", ());
    Ok(any_changed)
}

async fn sync_with_peer_once(
    app: &AppHandle,
    inner: &PeerInner,
    peer: &TrustedPeer,
    force: bool,
) -> Result<PeerSyncResult, String> {
    require_secure_transport()?;
    let (ip, port) = {
        let discovered = inner.discovered.lock().unwrap();
        if let Some(live) = discovered.get(&peer.node_id) {
            (live.ip.clone(), live.port)
        } else {
            (peer.last_ip.clone(), peer.last_port)
        }
    };
    let envelope = build_local_envelope(app, inner)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("http://{ip}:{port}/peer/v1/config/sync");
    let resp = client
        .post(&url)
        .header(header::AUTHORIZATION, format!("Bearer {}", peer.outbound_token))
        .json(&SharedConfigSyncRequest { force, envelope })
        .send()
        .await
        .map_err(|e| format!("无法连接 {}：{e}", peer.device_name))?
        .error_for_status()
        .map_err(|e| format!("{} 拒绝了同步请求：{e}", peer.device_name))?
        .json::<SharedConfigSyncResponse>()
        .await
        .map_err(|e| format!("解析同步响应失败：{e}"))?;

    match resp.status.as_str() {
        "applied" => {
            if let Some(remote_env) = resp.local_envelope.as_ref() {
                let _ = merge_media_extras(app, remote_env, false);
            }
            mark_peer_synced(inner, &peer.node_id);
            let _ = app.emit("peer:updated", ());
            Ok(PeerSyncResult {
                node_id: peer.node_id.clone(),
                device_name: peer.device_name.clone(),
                status: "pushed".to_string(),
                message: format!("已将本机共享与影视配置同步到 {}", peer.device_name),
            })
        }
        "local_newer" => {
            let allow_pull = force
                || app
                    .state::<ConfigState>()
                    .0
                    .lock()
                    .map(|c| c.auto_sync_config)
                    .unwrap_or(true);
            if allow_pull {
                if let Some(remote_env) = resp.local_envelope {
                    apply_remote_envelope(app, inner, &remote_env, "pulled")?;
                    return Ok(PeerSyncResult {
                        node_id: peer.node_id.clone(),
                        device_name: peer.device_name.clone(),
                        status: "pulled".to_string(),
                        message: format!("已从 {} 同步最新共享与影视配置", peer.device_name),
                    });
                }
            }
            Ok(PeerSyncResult {
                node_id: peer.node_id.clone(),
                device_name: peer.device_name.clone(),
                status: "skipped".to_string(),
                message: format!("{} 存在较新配置，但本机未开启自动同步", peer.device_name),
            })
        }
        "disabled" => Ok(PeerSyncResult {
            node_id: peer.node_id.clone(),
            device_name: peer.device_name.clone(),
            status: "remote_disabled".to_string(),
            message: format!("{} 已关闭自动同步", peer.device_name),
        }),
        _ => {
            let extras_changed = if let Some(remote_env) = resp.local_envelope.as_ref() {
                let (m, p) = merge_media_extras(app, remote_env, false).unwrap_or((false, false));
                m || p
            } else {
                false
            };
            mark_peer_synced(inner, &peer.node_id);
            let _ = app.emit("peer:updated", ());
            Ok(PeerSyncResult {
                node_id: peer.node_id.clone(),
                device_name: peer.device_name.clone(),
                status: if extras_changed {
                    "pulled".to_string()
                } else {
                    "up_to_date".to_string()
                },
                message: if extras_changed {
                    format!("已从 {} 合并最新影视匹配与观看进度", peer.device_name)
                } else {
                    format!("与 {} 的共享与影视配置已是最新", peer.device_name)
                },
            })
        }
    }
}

fn register_mdns_service(
    daemon: &ServiceDaemon,
    inner: &PeerInner,
    port: u16,
    host_enabled: bool,
    shared_rev: u64,
    shared_updated_at: i64,
) -> Result<(), String> {
    let ip = detect_lan_ipv4().or_else(|| *inner.lan_ip.lock().unwrap());
    let Some(ip) = ip else {
        return Ok(());
    };
    *inner.lan_ip.lock().unwrap() = Some(ip);
    if inner.mac_address.lock().unwrap().is_none() {
        *inner.mac_address.lock().unwrap() = detect_mac_for_ipv4(ip);
    }

    let (node_id, device_name) = {
        let store = inner.store.lock().unwrap();
        (store.node_id.clone(), store.device_name.clone())
    };
    let mac = inner
        .mac_address
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_default();

    let host_label: String = node_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let host_fqdn = format!("bigscreen-{host_label}.local.");
    let host_flag = if host_enabled { "1" } else { "0" };
    let rev_str = shared_rev.to_string();
    let ts_str = shared_updated_at.to_string();
    let props = [
        ("v", "1"),
        ("id", node_id.as_str()),
        ("name", device_name.as_str()),
        ("mac", mac.as_str()),
        ("host", host_flag),
        ("rev", rev_str.as_str()),
        ("ts", ts_str.as_str()),
        ("ver", env!("CARGO_PKG_VERSION")),
    ];

    let info = ServiceInfo::new(
        PEER_SERVICE_TYPE,
        &node_id,
        &host_fqdn,
        IpAddr::V4(ip),
        port,
        &props[..],
    )
    .map_err(|e| e.to_string())?;
    daemon.register(info).map_err(|e| e.to_string())
}

#[derive(Clone)]
struct HttpServerState {
    app: AppHandle,
    inner: Arc<PeerInner>,
}

async fn lan_only_guard(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    if !is_lan_ip(addr.ip()) || request.headers().contains_key(header::AUTHORIZATION)
        || !discovery_request(request.method(), request.uri().path()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

async fn handle_info(AxumState(state): AxumState<HttpServerState>) -> impl IntoResponse {
    let host_enabled = state
        .app
        .state::<ConfigState>()
        .0
        .lock()
        .map(|c| c.host_enabled)
        .unwrap_or(false);
    let peer_state = state.app.state::<PeerState>();
    Json(peer_state.local_info(host_enabled))
}

#[derive(Deserialize)]
struct InboundTrustPayload {
    request_id: String,
    node_id: String,
    device_name: String,
    port: u16,
    mac: Option<String>,
    code: String,
    offered_token: String,
}

#[derive(Serialize)]
struct InboundTrustResponse {
    status: String,
    request_id: String,
}

async fn handle_trust_request(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    AxumState(state): AxumState<HttpServerState>,
    Json(payload): Json<InboundTrustPayload>,
) -> Response {
    if payload.code.len() != 6 || !payload.code.bytes().all(|b| b.is_ascii_digit()) {
        return (StatusCode::BAD_REQUEST, "invalid confirmation code").into_response();
    }
    if payload.offered_token.len() < 16 || payload.node_id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "invalid trust payload").into_response();
    }
    let local_node_id = state.inner.store.lock().unwrap().node_id.clone();
    if payload.node_id == local_node_id {
        return (StatusCode::BAD_REQUEST, "cannot pair with self").into_response();
    }

    let req = PendingTrustRequest {
        request_id: payload.request_id.clone(),
        from_node_id: payload.node_id,
        from_device_name: payload.device_name,
        from_ip: addr.ip().to_string(),
        from_port: payload.port,
        from_mac: payload.mac,
        code: payload.code,
        created_at: now_unix(),
    };

    {
        let mut map = state.inner.inbound_trust.lock().unwrap();
        let now = now_unix();
        map.retain(|_, entry| now - entry.request.created_at <= TRUST_REQUEST_TTL_SECS);
        map.insert(
            payload.request_id.clone(),
            InboundTrustEntry {
                request: req.clone(),
                offered_token: payload.offered_token,
                decision: TrustDecision::Pending,
            },
        );
    }

    let _ = state.app.emit("peer:trust-request", &req);
    let _ = state.app.emit("peer:updated", ());

    (
        StatusCode::OK,
        Json(InboundTrustResponse {
            status: "pending".to_string(),
            request_id: payload.request_id,
        }),
    )
        .into_response()
}

#[derive(Serialize)]
struct TrustStatusResponse {
    status: String,
    peer_token: Option<String>,
    device_name: Option<String>,
    mac: Option<String>,
}

async fn handle_trust_status(
    AxumState(state): AxumState<HttpServerState>,
    AxumPath(request_id): AxumPath<String>,
    request: Request,
) -> Response {
    let bearer = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");

    let mut map = state.inner.inbound_trust.lock().unwrap();
    let Some(entry) = map.get(&request_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if bearer.is_empty() || entry.offered_token != bearer {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if now_unix() - entry.request.created_at > TRUST_REQUEST_TTL_SECS {
        map.remove(&request_id);
        return StatusCode::GONE.into_response();
    }

    let resp = match &entry.decision {
        TrustDecision::Pending => TrustStatusResponse {
            status: "pending".to_string(),
            peer_token: None,
            device_name: None,
            mac: None,
        },
        TrustDecision::Accepted { peer_token } => {
            let device_name = state.inner.store.lock().unwrap().device_name.clone();
            let mac = state.inner.mac_address.lock().unwrap().clone();
            TrustStatusResponse {
                status: "accepted".to_string(),
                peer_token: Some(peer_token.clone()),
                device_name: Some(device_name),
                mac,
            }
        }
        TrustDecision::Rejected => TrustStatusResponse {
            status: "rejected".to_string(),
            peer_token: None,
            device_name: None,
            mac: None,
        },
    };
    Json(resp).into_response()
}

fn authenticate_trusted_peer(inner: &PeerInner, headers: &axum::http::HeaderMap) -> Option<TrustedPeer> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if bearer.is_empty() {
        return None;
    }
    let store = inner.store.lock().unwrap();
    store
        .trusted_peers
        .iter()
        .find(|peer| peer.inbound_token == bearer)
        .cloned()
}

async fn handle_ping(AxumState(state): AxumState<HttpServerState>, request: Request) -> Response {
    if authenticate_trusted_peer(&state.inner, request.headers()).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let store = state.inner.store.lock().unwrap();
    Json(serde_json::json!({
        "ok": true,
        "node_id": store.node_id,
        "device_name": store.device_name,
    }))
    .into_response()
}

async fn handle_get_shared_config(
    AxumState(state): AxumState<HttpServerState>,
    request: Request,
) -> Response {
    if authenticate_trusted_peer(&state.inner, request.headers()).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match build_local_envelope(&state.app, &state.inner) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn handle_sync_shared_config(
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SharedConfigSyncRequest>,
) -> Response {
    let Some(caller) = authenticate_trusted_peer(&state.inner, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let (local_env, auto_sync_enabled) = {
        let env = match build_local_envelope(&state.app, &state.inner) {
            Ok(env) => env,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        };
        let auto = state
            .app
            .state::<ConfigState>()
            .0
            .lock()
            .map(|c| c.auto_sync_config)
            .unwrap_or(true);
        (env, auto)
    };

    if !payload.force && !auto_sync_enabled {
        return Json(SharedConfigSyncResponse {
            status: "disabled".to_string(),
            local_envelope: None,
        })
        .into_response();
    }

    let incoming = payload.envelope;
    match compare_envelopes(&incoming, &local_env) {
        EnvelopeOrdering::RemoteNewer => {
            let mut normalized = incoming;
            normalized.source_node_id = caller.node_id;
            if normalized.device_name.trim().is_empty() {
                normalized.device_name = caller.device_name;
            }
            return match apply_remote_envelope(&state.app, &state.inner, &normalized, "received") {
                Ok(_) => Json(SharedConfigSyncResponse {
                    status: "applied".to_string(),
                    local_envelope: Some(local_env),
                })
                .into_response(),
                Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
            };
        }
        EnvelopeOrdering::LocalNewer => {
            let _ = merge_media_extras(&state.app, &incoming, false);
            return Json(SharedConfigSyncResponse {
                status: "local_newer".to_string(),
                local_envelope: Some(local_env),
            })
            .into_response();
        }
        EnvelopeOrdering::Equal => {
            let _ = merge_media_extras(&state.app, &incoming, false);
            mark_peer_synced(&state.inner, &caller.node_id);
            let _ = state.app.emit("peer:updated", ());
            Json(SharedConfigSyncResponse {
                status: "up_to_date".to_string(),
                local_envelope: Some(local_env),
            })
            .into_response()
        }
    }
}

async fn handle_stream_prepare(
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if authenticate_trusted_peer(&state.inner, &headers).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let host_enabled = state
        .app
        .state::<ConfigState>()
        .0
        .lock()
        .map(|c| c.host_enabled)
        .unwrap_or(false);
    if !host_enabled {
        return (
            StatusCode::CONFLICT,
            "目标设备尚未开启「允许被其他设备串流」",
        )
            .into_response();
    }
    let engine = state.app.state::<HostEngineState>();
    if let Err(err) = engine.ensure_running(&state.app).await {
        return (StatusCode::SERVICE_UNAVAILABLE, err).into_response();
    }
    let apps = HostEngineState::list_configured_app_names(&state.app);
    let device_name = state.inner.store.lock().unwrap().device_name.clone();
    Json(serde_json::json!({
        "ready": true,
        "device_name": device_name,
        "apps": apps,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SubmitPinPayload {
    pin: String,
    client_name: String,
}

async fn handle_stream_submit_pin(
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SubmitPinPayload>,
) -> Response {
    let Some(caller) = authenticate_trusted_peer(&state.inner, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let host_enabled = state
        .app
        .state::<ConfigState>()
        .0
        .lock()
        .map(|c| c.host_enabled)
        .unwrap_or(false);
    if !host_enabled {
        return (
            StatusCode::CONFLICT,
            "目标设备尚未开启「允许被其他设备串流」",
        )
            .into_response();
    }
    let client_name = if payload.client_name.trim().is_empty() {
        caller.device_name
    } else {
        payload.client_name
    };
    let engine = state.app.state::<HostEngineState>();
    match engine.approve_pin(&payload.pin, &client_name).await {
        Ok(()) => Json(serde_json::json!({ "paired": true })).into_response(),
        Err(err) => (StatusCode::BAD_GATEWAY, err).into_response(),
    }
}

// Discovery is public. Device control requires authenticated encryption.
pub(crate) fn require_secure_transport() -> Result<(), String> {
    Err("安全连接尚不可用，请使用 Moonlight 手动配对。".into())
}

fn discovery_request(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::GET && path == "/peer/v1/info"
}

pub fn start(app: AppHandle) {
    let peer_state = app.state::<PeerState>();
    let inner = peer_state.inner.clone();

    tauri::async_runtime::spawn(async move {
        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, DEFAULT_PEER_PORT)).await {
            Ok(l) => l,
            Err(_) => match TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("Failed to bind peer control server: {e}");
                    return;
                }
            },
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(_) => return,
        };
        *inner.control_port.lock().unwrap() = port;

        let (host_enabled, shared_rev, shared_updated_at) = app
            .state::<ConfigState>()
            .0
            .lock()
            .map(|c| (c.host_enabled, c.shared_config_rev, c.shared_config_updated_at))
            .unwrap_or((false, 0, 0));

        if let Ok(daemon) = ServiceDaemon::new() {
            let _ = register_mdns_service(
                &daemon,
                &inner,
                port,
                host_enabled,
                shared_rev,
                shared_updated_at,
            );
            *inner.mdns.lock().unwrap() = Some(daemon.clone());

            if let Ok(receiver) = daemon.browse(PEER_SERVICE_TYPE) {
                let browse_inner = inner.clone();
                let browse_app = app.clone();
                tauri::async_runtime::spawn(async move {
                    while let Ok(event) = receiver.recv_async().await {
                        match event {
                            ServiceEvent::ServiceResolved(service) => {
                                let local_id = browse_inner.store.lock().unwrap().node_id.clone();
                                let node_id = service
                                    .get_property_val_str("id")
                                    .unwrap_or_default()
                                    .to_string();
                                if node_id.is_empty() || node_id == local_id {
                                    continue;
                                }
                                let Some(ip) = service
                                    .get_addresses_v4()
                                    .into_iter()
                                    .find(|addr| !addr.is_loopback())
                                else {
                                    continue;
                                };
                                let device_name = service
                                    .get_property_val_str("name")
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("BigScreen-PC")
                                    .to_string();
                                let mac = service
                                    .get_property_val_str("mac")
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string);
                                let host_enabled =
                                    service.get_property_val_str("host") == Some("1");
                                let version = service
                                    .get_property_val_str("ver")
                                    .unwrap_or("unknown")
                                    .to_string();
                                let shared_rev = service
                                    .get_property_val_str("rev")
                                    .and_then(|s| s.parse::<u64>().ok())
                                    .unwrap_or(0);
                                let shared_updated_at = service
                                    .get_property_val_str("ts")
                                    .and_then(|s| s.parse::<i64>().ok())
                                    .unwrap_or(0);

                                let peer = DiscoveredPeer {
                                    node_id: node_id.clone(),
                                    device_name: device_name.clone(),
                                    ip: ip.to_string(),
                                    port: service.get_port(),
                                    mac: mac.clone(),
                                    host_enabled,
                                    version,
                                    shared_rev,
                                    shared_updated_at,
                                    last_seen: now_unix(),
                                };
                                browse_inner
                                    .discovered
                                    .lock()
                                    .unwrap()
                                    .insert(node_id.clone(), peer);
                                browse_inner
                                    .fullname_to_node
                                    .lock()
                                    .unwrap()
                                    .insert(service.fullname.clone(), node_id.clone());

                                let _ = browse_app.emit("peer:updated", ());
                            }
                            ServiceEvent::ServiceRemoved(_, fullname) => {
                                let removed_node = browse_inner
                                    .fullname_to_node
                                    .lock()
                                    .unwrap()
                                    .remove(&fullname);
                                if let Some(node_id) = removed_node {
                                    browse_inner.discovered.lock().unwrap().remove(&node_id);
                                    let _ = browse_app.emit("peer:updated", ());
                                }
                            }
                            _ => {}
                        }
                    }
                });
            }
        }

        let server_state = HttpServerState {
            app: app.clone(),
            inner: inner.clone(),
        };
        let router = Router::new()
            .route("/peer/v1/info", get(handle_info))
            .route("/peer/v1/trust/request", post(handle_trust_request))
            .route("/peer/v1/trust/status/{request_id}", get(handle_trust_status))
            .route("/peer/v1/ping", get(handle_ping))
            .route("/peer/v1/config/shared", get(handle_get_shared_config))
            .route("/peer/v1/config/sync", post(handle_sync_shared_config))
            .route("/peer/v1/stream/prepare", post(handle_stream_prepare))
            .route("/peer/v1/stream/submit-pin", post(handle_stream_submit_pin))
            .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
            .layer(middleware::from_fn(lan_only_guard))
            .with_state(server_state);

        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
}

#[tauri::command]
pub fn get_local_peer_info(
    peer_state: State<'_, PeerState>,
    cfg_state: State<'_, ConfigState>,
) -> Result<LocalPeerInfo, String> {
    let host_enabled = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .host_enabled;
    Ok(peer_state.local_info(host_enabled))
}

#[tauri::command]
pub fn update_local_device_name(
    name: String,
    peer_state: State<'_, PeerState>,
    cfg_state: State<'_, ConfigState>,
) -> Result<LocalPeerInfo, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("设备名称不能为空".into());
    }
    let snapshot = {
        let mut store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
        store.device_name = trimmed.to_string();
        store.clone()
    };
    save_store(&peer_state.inner.store_path, &snapshot)?;
    let (host_enabled, shared_rev, shared_updated_at) = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        (
            cfg.host_enabled,
            cfg.shared_config_rev,
            cfg.shared_config_updated_at,
        )
    };
    peer_state.refresh_mdns_registration(host_enabled, shared_rev, shared_updated_at);
    Ok(peer_state.local_info(host_enabled))
}

#[tauri::command]
pub fn list_peers(peer_state: State<'_, PeerState>) -> Result<Vec<PeerView>, String> {
    Ok(peer_state.list_views())
}

#[tauri::command]
pub fn get_pending_trust_requests(
    peer_state: State<'_, PeerState>,
) -> Result<Vec<PendingTrustRequest>, String> {
    Ok(peer_state.pending_requests())
}

#[tauri::command]
pub async fn request_peer_trust(
    app: AppHandle,
    node_id: String,
    device_name: String,
    ip: String,
    port: u16,
    mac: Option<String>,
    peer_state: State<'_, PeerState>,
) -> Result<String, String> {
    require_secure_transport()?;
    let local = {
        let store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
        let local_port = *peer_state.inner.control_port.lock().map_err(|e| e.to_string())?;
        let local_mac = peer_state
            .inner
            .mac_address
            .lock()
            .map_err(|e| e.to_string())?
            .clone();
        (
            store.node_id.clone(),
            store.device_name.clone(),
            local_port,
            local_mac,
        )
    };
    let request_id = Uuid::new_v4().to_string();
    let offered_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let code = generate_six_digit_code();

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|e| e.to_string())?;

    let req_url = format!("http://{ip}:{port}/peer/v1/trust/request");
    client
        .post(&req_url)
        .json(&serde_json::json!({
            "request_id": request_id,
            "node_id": local.0,
            "device_name": local.1,
            "port": local.2,
            "mac": local.3,
            "code": code,
            "offered_token": offered_token,
        }))
        .send()
        .await
        .map_err(|e| format!("无法连接目标设备：{e}"))?
        .error_for_status()
        .map_err(|e| format!("目标设备拒绝了信任请求：{e}"))?;

    let inner = peer_state.inner.clone();
    let poll_app = app.clone();
    let status_url = format!("http://{ip}:{port}/peer/v1/trust/status/{request_id}");
    tauri::async_runtime::spawn(async move {
        for _ in 0..45 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let resp = match client
                .get(&status_url)
                .header(header::AUTHORIZATION, format!("Bearer {offered_token}"))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r,
                _ => continue,
            };
            let Ok(body) = resp.json::<serde_json::Value>().await else {
                continue;
            };
            match body["status"].as_str() {
                Some("accepted") => {
                    if let Some(peer_token) = body["peer_token"].as_str() {
                        let remote_name = body["device_name"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&device_name)
                            .to_string();
                        let remote_mac = body["mac"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or(mac.clone());
                        let trusted_peer = TrustedPeer {
                            node_id: node_id.clone(),
                            device_name: remote_name.clone(),
                            last_ip: ip.clone(),
                            last_port: port,
                            mac: remote_mac,
                            outbound_token: peer_token.to_string(),
                            inbound_token: offered_token.clone(),
                            trusted_at: now_unix(),
                            last_synced_at: None,
                        };
                        let snapshot = {
                            let mut store = inner.store.lock().unwrap();
                            store.trusted_peers.retain(|p| p.node_id != node_id);
                            store.trusted_peers.push(trusted_peer.clone());
                            store.clone()
                        };
                        let _ = save_store(&inner.store_path, &snapshot);
                        let _ = poll_app.emit(
                            "peer:trust-result",
                            TrustResultEvent {
                                node_id,
                                device_name: remote_name.clone(),
                                accepted: true,
                                message: format!("已与 {remote_name} 建立互信"),
                            },
                        );
                        let _ = poll_app.emit("peer:updated", ());
                        let auto_sync = poll_app
                            .state::<ConfigState>()
                            .0
                            .lock()
                            .map(|c| c.auto_sync_config)
                            .unwrap_or(true);
                        if auto_sync {
                            let _ = sync_with_peer_once(&poll_app, &inner, &trusted_peer, false).await;
                        }
                    }
                    return;
                }
                Some("rejected") => {
                    let _ = poll_app.emit(
                        "peer:trust-result",
                        TrustResultEvent {
                            node_id,
                            device_name: device_name.clone(),
                            accepted: false,
                            message: format!("{device_name} 拒绝了信任请求"),
                        },
                    );
                    return;
                }
                _ => {}
            }
        }
        let _ = poll_app.emit(
            "peer:trust-result",
            TrustResultEvent {
                node_id,
                device_name: device_name.clone(),
                accepted: false,
                message: format!("等待 {device_name} 确认超时"),
            },
        );
    });

    Ok(code)
}

#[tauri::command]
pub fn respond_peer_trust(
    app: AppHandle,
    request_id: String,
    accept: bool,
    peer_state: State<'_, PeerState>,
) -> Result<(), String> {
    require_secure_transport()?;
    let entry_info = {
        let mut map = peer_state
            .inner
            .inbound_trust
            .lock()
            .map_err(|e| e.to_string())?;
        let entry = map
            .get_mut(&request_id)
            .ok_or_else(|| "该信任请求已过期或不存在".to_string())?;
        if accept {
            let inbound_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            entry.decision = TrustDecision::Accepted {
                peer_token: inbound_token.clone(),
            };
            Some((
                entry.request.clone(),
                entry.offered_token.clone(),
                inbound_token,
            ))
        } else {
            entry.decision = TrustDecision::Rejected;
            None
        }
    };

    if let Some((req, outbound_token, inbound_token)) = entry_info {
        let snapshot = {
            let mut store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
            store
                .trusted_peers
                .retain(|p| p.node_id != req.from_node_id);
            store.trusted_peers.push(TrustedPeer {
                node_id: req.from_node_id,
                device_name: req.from_device_name,
                last_ip: req.from_ip,
                last_port: req.from_port,
                mac: req.from_mac,
                outbound_token,
                inbound_token,
                trusted_at: now_unix(),
                last_synced_at: None,
            });
            store.clone()
        };
        save_store(&peer_state.inner.store_path, &snapshot)?;
    }

    let _ = app.emit("peer:updated", ());
    Ok(())
}

#[tauri::command]
pub fn remove_trusted_peer(
    app: AppHandle,
    node_id: String,
    peer_state: State<'_, PeerState>,
) -> Result<(), String> {
    let snapshot = {
        let mut store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
        store.trusted_peers.retain(|p| p.node_id != node_id);
        store.clone()
    };
    save_store(&peer_state.inner.store_path, &snapshot)?;
    let _ = app.emit("peer:updated", ());
    Ok(())
}

#[tauri::command]
pub async fn sync_peer_config(
    app: AppHandle,
    node_id: String,
    peer_state: State<'_, PeerState>,
) -> Result<PeerSyncResult, String> {
    require_secure_transport()?;
    let peer = {
        let store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
        store
            .trusted_peers
            .iter()
            .find(|p| p.node_id == node_id)
            .cloned()
            .ok_or_else(|| "未找到该互信设备".to_string())?
    };
    sync_with_peer_once(&app, &peer_state.inner, &peer, true).await
}

fn generate_four_digit_pin() -> String {
    let bytes = *Uuid::new_v4().as_bytes();
    let num = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 10_000;
    format!("{num:04}")
}

fn resolve_trusted_peer_endpoint(
    inner: &PeerInner,
    node_id: &str,
) -> Result<(TrustedPeer, String, u16), String> {
    let peer = {
        let store = inner.store.lock().map_err(|e| e.to_string())?;
        store
            .trusted_peers
            .iter()
            .find(|p| p.node_id == node_id)
            .cloned()
            .ok_or_else(|| "请先与该设备建立互信".to_string())?
    };
    let (ip, port) = {
        let discovered = inner.discovered.lock().map_err(|e| e.to_string())?;
        if let Some(live) = discovered.get(node_id) {
            (live.ip.clone(), live.port)
        } else {
            (peer.last_ip.clone(), peer.last_port)
        }
    };
    Ok((peer, ip, port))
}

async fn ensure_peer_ready_and_paired(
    inner: &PeerInner,
    node_id: &str,
    moonlight: &str,
) -> Result<(String, Vec<String>), String> {
    let (peer, ip, port) = resolve_trusted_peer_endpoint(inner, node_id)?;
    let local_name = inner
        .store
        .lock()
        .map_err(|e| e.to_string())?
        .device_name
        .clone();

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;

    // 1. Ensure target peer's managed Apollo host is running
    let prepare_url = format!("http://{ip}:{port}/peer/v1/stream/prepare");
    let prepare_resp = client
        .post(&prepare_url)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", peer.outbound_token),
        )
        .send()
        .await
        .map_err(|e| format!("无法连接 {}：{e}", peer.device_name))?;
    if !prepare_resp.status().is_success() {
        let text = prepare_resp.text().await.unwrap_or_default();
        return Err(if text.trim().is_empty() {
            format!("{} 无法启动串流主机引擎", peer.device_name)
        } else {
            text.trim().to_string()
        });
    }

    // 2. If Moonlight is already paired with this IP, return app list directly
    if let Ok(apps) = streaming::list_apps(moonlight, &ip).await {
        return Ok((ip, apps));
    }

    // 3. Otherwise perform PIN-free automatic pairing
    let pin = generate_four_digit_pin();
    let mut pair_cmd = tokio::process::Command::new(moonlight);
    pair_cmd
        .args(["pair", "--pin", &pin, "--", &ip])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = pair_cmd
        .spawn()
        .map_err(|e| format!("无法启动 Moonlight 自动配对：{e}"))?;

    let submit_url = format!("http://{ip}:{port}/peer/v1/stream/submit-pin");
    let mut submitted = false;
    let mut last_err = String::new();
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_millis(600)).await;
        if let Ok(Some(exit_status)) = child.try_wait() {
            if !exit_status.success() {
                let mut err_buf = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    use tokio::io::AsyncReadExt;
                    let _ = stderr.read_to_string(&mut err_buf).await;
                }
                let detail = err_buf.trim();
                return Err(if detail.is_empty() {
                    format!(
                        "Moonlight 无法连接到 {} ({ip}:47989)，请检查目标主机防火墙是否放行 Sunshine/Apollo",
                        peer.device_name
                    )
                } else {
                    format!("Moonlight 自动配对退出：{detail}")
                });
            }
            submitted = true;
            break;
        }
        match client
            .post(&submit_url)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", peer.outbound_token),
            )
            .json(&serde_json::json!({
                "pin": pin,
                "client_name": local_name,
            }))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                submitted = true;
                break;
            }
            Ok(resp) => {
                last_err = resp.text().await.unwrap_or_default();
            }
            Err(err) => {
                last_err = err.to_string();
            }
        }
    }

    if !submitted {
        let _ = child.kill().await;
        return Err(format!(
            "免 PIN 自动配对未能提交到 {}：{}",
            peer.device_name,
            if last_err.trim().is_empty() {
                "Apollo 未响应配对请求"
            } else {
                last_err.trim()
            }
        ));
    }

    let status = tokio::time::timeout(Duration::from_secs(25), child.wait())
        .await
        .map_err(|_| "自动配对等待超时".to_string())?
        .map_err(|e| format!("无法等待 Moonlight 配对结果：{e}"))?;
    if !status.success() {
        return Err(format!("Moonlight 与 {} 自动配对未完成，请重试", peer.device_name));
    }

    let apps = streaming::list_apps(moonlight, &ip)
        .await
        .map_err(|e| format!("自动配对完成但读取应用列表失败：{e}"))?;
    Ok((ip, apps))
}

#[tauri::command]
pub async fn fetch_peer_stream_apps(
    node_id: String,
    peer_state: State<'_, PeerState>,
    cfg_state: State<'_, ConfigState>,
    session: State<'_, StreamSession>,
) -> Result<Vec<String>, String> {
    require_secure_transport()?;
    let moonlight = crate::tools_manager::resolve_moonlight_exe(&cfg_state)?;
    let _guard = session
        .0
        .try_lock()
        .map_err(|_| "请先结束当前串流或配对".to_string())?;
    let (_, apps) = ensure_peer_ready_and_paired(&peer_state.inner, &node_id, &moonlight).await?;
    Ok(apps)
}

#[tauri::command]
pub async fn connect_peer_stream(
    node_id: String,
    app_name: Option<String>,
    peer_state: State<'_, PeerState>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
    session: State<'_, StreamSession>,
) -> Result<bool, String> {
    require_secure_transport()?;
    let moonlight = crate::tools_manager::resolve_moonlight_exe(&cfg_state)?;

    let ip = {
        let _guard = session
            .0
            .try_lock()
            .map_err(|_| "已有串流或配对正在运行，请先结束当前会话".to_string())?;
        let (ip, _) = ensure_peer_ready_and_paired(&peer_state.inner, &node_id, &moonlight).await?;
        ip
    };

    let target_app = app_name.or_else(|| Some("Desktop".to_string()));
    streaming::launch_stream_session(&ip, target_app, &cfg_state, &tracker, &session).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_is_discovery_only() {
        use axum::http::Method;
        assert!(require_secure_transport().is_err());
        assert!(discovery_request(&Method::GET, "/peer/v1/info"));
        for path in ["/peer/v1/config/shared", "/peer/v1/config/sync", "/peer/v1/trust/request",
                     "/peer/v1/trust/status/example", "/peer/v1/stream/submit-pin"] {
            assert!(!discovery_request(&Method::GET, path));
            assert!(!discovery_request(&Method::POST, path));
        }
    }

    #[test]
    fn generates_six_digit_numeric_code() {
        for _ in 0..20 {
            let code = generate_six_digit_code();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn persists_and_reloads_peer_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("peer_state.json");
        let first = load_or_create_store(&path);
        assert!(!first.node_id.is_empty());
        let second = load_or_create_store(&path);
        assert_eq!(first.node_id, second.node_id);
    }

    #[test]
    fn accepts_only_lan_and_loopback_ips() {
        assert!(is_lan_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))));
        assert!(is_lan_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        assert!(is_lan_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_lan_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    }

    #[test]
    fn orders_shared_config_revisions_deterministically() {
        assert!(is_remote_newer(2, 100, "a", 1, 999, "z"));
        assert!(!is_remote_newer(1, 999, "z", 2, 100, "a"));
        assert!(is_remote_newer(2, 200, "a", 2, 100, "z"));
        assert!(is_remote_newer(2, 200, "b", 2, 200, "a"));
        assert!(!is_remote_newer(2, 200, "a", 2, 200, "a"));
    }

    #[test]
    fn empty_rev_zero_peer_never_overwrites_populated_rev_zero_peer() {
        let mut populated_shared = SharedConfig::default();
        populated_shared.theme = "light".into();
        let local = SharedConfigEnvelope {
            rev: 0,
            updated_at: 0,
            source_node_id: "node-a".into(),
            device_name: "Device A".into(),
            shared: populated_shared,
            media_manual_matches: HashMap::new(),
            media_watch_progress: HashMap::new(),
        };
        let remote_empty = SharedConfigEnvelope {
            rev: 0,
            updated_at: 0,
            source_node_id: "node-b".into(),
            device_name: "Device B".into(),
            shared: SharedConfig::default(),
            media_manual_matches: HashMap::new(),
            media_watch_progress: HashMap::new(),
        };
        assert_eq!(compare_envelopes(&remote_empty, &local), EnvelopeOrdering::LocalNewer);
        assert_eq!(compare_envelopes(&local, &remote_empty), EnvelopeOrdering::RemoteNewer);
    }
}
