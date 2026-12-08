use crate::config::{app_data_dir, save_config_to_disk, write_json_atomic, ConfigState, SharedConfig};
use crate::games::ProcessTracker;
use crate::peer_tls::{self, PeerConnInfo, PeerIdentity};
use crate::streaming::{
    self, MoonlightClient, StreamHost, StreamHostHealth, StreamLaunch, StreamLaunchError, StreamSession,
};
use crate::tailscale::{self, Connection};
use axum::extract::{DefaultBodyLimit, Extension, Path as AxumPath, Request, State as AxumState};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{stream, StreamExt};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::net::TcpListener;
use tokio::sync::{watch, Notify};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;
use uuid::Uuid;

const PEER_SERVICE_TYPE: &str = "_bigscreen._tcp.local.";
const NVSTREAM_SERVICE_TYPE: &str = "_nvstream._tcp.local.";
const DEFAULT_PEER_PORT: u16 = 47890;
const TRUST_REQUEST_TTL_SECS: i64 = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub node_id: String,
    pub device_name: String,
    pub last_ip: String,
    pub last_port: u16,
    pub mac: Option<String>,
    /// Pinned SHA-256 hex fingerprint of the peer's TLS certificate.
    #[serde(default)]
    pub cert_fingerprint: String,
    /// Token sent when calling this peer
    pub outbound_token: String,
    /// Token required when this peer calls us
    pub inbound_token: String,
    pub trusted_at: i64,
    #[serde(default)]
    pub last_synced_at: Option<i64>,
    #[serde(default)]
    pub stream_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerStore {
    pub node_id: String,
    pub device_name: String,
    #[serde(default)]
    pub trusted_peers: Vec<TrustedPeer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct PeerView {
    pub node_id: String,
    pub device_name: String,
    pub ip: String,
    pub port: u16,
    pub mac: Option<String>,
    pub connection: Connection,
    pub host_enabled: bool,
    pub online: bool,
    pub trusted: bool,
    pub stream_only: bool,
    /// Directional streaming authorization is independent from legacy peer
    /// metadata. Discovery, names, IPs, and old peer tokens never grant it.
    pub stream_authorized: bool,
    pub stream_block_reason: String,
    pub version: Option<String>,
    pub shared_rev: Option<u64>,
    pub last_synced_at: Option<i64>,
}

fn stream_access(trusted: bool, online: bool, host_enabled: bool) -> (bool, String) {
    if !trusted {
        return (false, "尚未互信，点击「连接」并由对方确认即可开始串流".to_string());
    }
    if !online {
        return (false, "设备当前离线".to_string());
    }
    if !host_enabled {
        return (false, "对方尚未开启“允许被串流”".to_string());
    }
    (true, "已通过加密互信连接，可直接串流与同步".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingTrustRequest {
    pub request_id: String,
    pub from_node_id: String,
    pub from_device_name: String,
    pub from_ip: String,
    pub from_port: u16,
    pub from_mac: Option<String>,
    #[serde(default)]
    pub code: String,
    pub created_at: i64,
    #[serde(default)]
    pub stream_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrustResultEvent {
    pub request_id: String,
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
    #[serde(default)]
    pub media_manual_matches: HashMap<String, crate::media_details::MediaMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_scrape_results: Option<String>,
    #[serde(default)]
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
    Preparing,
    Accepted { peer_token: String },
    Rejected,
}

#[derive(Debug, Clone)]
struct InboundTrustEntry {
    request: PendingTrustRequest,
    offered_token: String,
    offered_cert_fingerprint: String,
    decision: TrustDecision,
}

pub struct PeerState {
    inner: Arc<PeerInner>,
}

struct PeerInner {
    store_path: PathBuf,
    identity: PeerIdentity,
    store: Mutex<PeerStore>,
    discovered: Mutex<BTreeMap<String, DiscoveredPeer>>,
    tailnet: Mutex<TailnetDiscovery>,
    tailnet_refresh: Notify,
    fullname_to_node: Mutex<HashMap<String, String>>,
    inbound_trust: Mutex<HashMap<String, InboundTrustEntry>>,
    revoked_peers: Mutex<std::collections::HashSet<String>>,
    last_auto_sync: Mutex<HashMap<String, i64>>,
    control_port: Mutex<u16>,
    lan_ip: Mutex<Option<Ipv4Addr>>,
    mac_address: Mutex<Option<String>>,
    mdns: Mutex<Option<ServiceDaemon>>,
    nvstream_hosts: Mutex<BTreeMap<Ipv4Addr, streaming::DiscoveredHost>>,
    nvstream_fullname_to_ips: Mutex<HashMap<String, Vec<Ipv4Addr>>>,
    nvstream_browsing: AtomicBool,
}

#[derive(Clone, PartialEq, Eq)]
struct TailnetPeer {
    device: DiscoveredPeer,
    fingerprint: String,
    connection: Connection,
    missed_probe: bool,
}

struct TailnetDiscovery {
    status: tailscale::Status,
    network: tailscale::Network,
    devices: BTreeMap<String, TailnetPeer>,
}

impl Default for TailnetDiscovery {
    fn default() -> Self {
        Self {
            status: tailscale::Status::Disabled,
            network: tailscale::Network::default(),
            devices: BTreeMap::new(),
        }
    }
}

impl TailnetDiscovery {
    fn trusted_device(&self, peer: &TrustedPeer) -> Option<&TailnetPeer> {
        self.devices.get(&peer.node_id).filter(|device| {
            device
                .fingerprint
                .eq_ignore_ascii_case(&peer.cert_fingerprint)
        })
    }

    fn trusted_endpoint(&self, peer: &TrustedPeer) -> Option<(String, u16)> {
        if let Some(remote) = self.trusted_device(peer) {
            return Some((remote.device.ip.clone(), remote.device.port));
        }
        let remembered_ip = peer.last_ip.parse::<Ipv4Addr>().ok()?;
        // Every caller authenticates the stored device certificate on this route.
        (matches!(self.status, tailscale::Status::Connected { .. })
            && peer.last_port == DEFAULT_PEER_PORT
            && !peer.cert_fingerprint.trim().is_empty()
            && self.network.peers.contains_key(&remembered_ip))
        .then(|| (peer.last_ip.clone(), peer.last_port))
    }

    fn replace_devices(&mut self, mut devices: BTreeMap<String, TailnetPeer>) -> bool {
        let responding_ips: HashSet<_> = devices.values()
            .map(|peer| peer.device.ip.clone())
            .collect();
        for (node_id, peer) in &self.devices {
            let still_on_tailnet = peer.device.ip.parse::<Ipv4Addr>().is_ok_and(|ip| {
                self.network.peers.contains_key(&ip)
            });
            // One delayed probe should not hide a device on a slow relay. Stream
            // requests still check current permissions over pinned TLS.
            if still_on_tailnet && !peer.missed_probe && !responding_ips.contains(&peer.device.ip) {
                devices.entry(node_id.clone()).or_insert_with(|| TailnetPeer {
                    missed_probe: true,
                    ..peer.clone()
                });
            }
        }
        let changed = self.devices != devices;
        self.devices = devices;
        changed
    }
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

impl PeerState {
    pub fn new() -> Self {
        let data_dir = app_data_dir();
        let store_path = data_dir.join("peer_state.json");
        let store = load_or_create_store(&store_path);
        let identity_path = data_dir.join("peer_identity.json");
        let identity = PeerIdentity::load_or_create(&identity_path, &store.node_id)
            .expect("failed to initialize BigScreen peer TLS identity");
        let lan_ip = detect_lan_ipv4();
        let mac_address = lan_ip.and_then(detect_mac_for_ipv4);
        Self {
            inner: Arc::new(PeerInner {
                store_path,
                identity,
                store: Mutex::new(store),
                discovered: Mutex::new(BTreeMap::new()),
                tailnet: Mutex::new(TailnetDiscovery::default()),
                tailnet_refresh: Notify::new(),
                fullname_to_node: Mutex::new(HashMap::new()),
                inbound_trust: Mutex::new(HashMap::new()),
                revoked_peers: Mutex::new(std::collections::HashSet::new()),
                last_auto_sync: Mutex::new(HashMap::new()),
                control_port: Mutex::new(0),
                lan_ip: Mutex::new(lan_ip),
                mac_address: Mutex::new(mac_address),
                mdns: Mutex::new(None),
                nvstream_hosts: Mutex::new(BTreeMap::new()),
                nvstream_fullname_to_ips: Mutex::new(HashMap::new()),
                nvstream_browsing: AtomicBool::new(false),
            }),
        }
    }

    pub fn is_nvstream_browsing(&self) -> bool {
        self.inner.nvstream_browsing.load(Ordering::Acquire)
    }

    pub fn discovered_streaming_hosts(&self) -> Vec<streaming::DiscoveredHost> {
        self.inner
            .nvstream_hosts
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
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
        let tailnet = self.inner.tailnet.lock().unwrap();
        let revoked = self.inner.revoked_peers.lock().unwrap();
        let mut by_id: BTreeMap<String, PeerView> = BTreeMap::new();

        for peer in &store.trusted_peers {
            let remote = tailnet.trusted_device(peer);
            let lan = discovered.get(&peer.node_id);
            let live = lan.or_else(|| remote.map(|device| &device.device));
            let connection = if lan.is_some() {
                Connection::Lan
            } else if let Some(remote) = remote {
                remote.connection
            } else if peer.last_ip.parse().is_ok_and(tailscale::is_shared_ipv4) {
                Connection::Tailscale
            } else {
                Connection::Lan
            };
            let host_enabled = live.map(|d| d.host_enabled).unwrap_or(false);
            let pinned_trust = !peer.cert_fingerprint.trim().is_empty();
            let (stream_authorized, stream_block_reason) = if revoked.contains(&peer.node_id) {
                (false, "对方已拒绝互信访问".to_string())
            } else {
                stream_access(pinned_trust, live.is_some(), host_enabled)
            };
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
                    mac: if connection == Connection::Lan {
                        live.and_then(|d| d.mac.clone()).or_else(|| peer.mac.clone())
                    } else {
                        None
                    },
                    connection,
                    host_enabled,
                    online: live.is_some(),
                    trusted: pinned_trust,
                    stream_only: peer.stream_only,
                    stream_authorized,
                    stream_block_reason,
                    version: live.map(|d| d.version.clone()),
                    shared_rev: live.map(|d| d.shared_rev),
                    last_synced_at: peer.last_synced_at,
                },
            );
        }

        let lan = discovered.iter().map(|(id, peer)| (id, peer, Connection::Lan));
        let remote = tailnet.devices.iter()
            .map(|(id, peer)| (id, &peer.device, peer.connection));
        for (node_id, live, connection) in lan.chain(remote) {
            if !by_id.contains_key(node_id) {
                let (stream_authorized, stream_block_reason) =
                    stream_access(false, true, live.host_enabled);
                by_id.insert(
                    node_id.clone(),
                    PeerView {
                        node_id: node_id.clone(),
                        device_name: live.device_name.clone(),
                        ip: live.ip.clone(),
                        port: live.port,
                        mac: live.mac.clone(),
                        connection,
                        host_enabled: live.host_enabled,
                        online: true,
                        trusted: false,
                        stream_only: false,
                        stream_authorized,
                        stream_block_reason,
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

    pub(crate) fn refresh_tailscale(&self, app: &AppHandle, enabled: bool) {
        let status = if enabled {
            tailscale::Status::Checking
        } else {
            tailscale::Status::Disabled
        };
        let (status_changed, devices_removed) = {
            let mut tailnet = self.inner.tailnet.lock().unwrap();
            let changes = (tailnet.status != status, !tailnet.devices.is_empty());
            *tailnet = TailnetDiscovery { status, ..TailnetDiscovery::default() };
            changes
        };
        self.inner.tailnet_refresh.notify_one();
        if status_changed {
            let _ = app.emit("tailscale:status", ());
        }
        if devices_removed {
            let _ = app.emit("peer:updated", ());
        }
    }

    pub(crate) fn tailscale_status(&self) -> tailscale::Status {
        self.inner.tailnet.lock().unwrap().status.clone()
    }

    pub fn pending_requests(&self) -> Vec<PendingTrustRequest> {
        let now = now_unix();
        let mut map = self.inner.inbound_trust.lock().unwrap();
        map.retain(|_, entry| {
            matches!(entry.decision, TrustDecision::Preparing)
                || now - entry.request.created_at <= TRUST_REQUEST_TTL_SECS
        });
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
        _shared_rev: u64,
        _shared_updated_at: i64,
    ) {
        let daemon = self.inner.mdns.lock().unwrap().clone();
        if let Some(daemon) = daemon {
            let port = *self.inner.control_port.lock().unwrap();
            if port > 0 {
                let _ = register_mdns_service(&daemon, &self.inner, port, host_enabled);
            }
        }
    }

    pub fn push_shared_config_to_peers(&self, app: AppHandle) {
        let inner = self.inner.clone();
        let peers: Vec<TrustedPeer> = {
            let store = inner.store.lock().unwrap();
            let discovered = inner.discovered.lock().unwrap();
            store
                .trusted_peers
                .iter()
                .filter(|p| {
                    !p.stream_only && !p.cert_fingerprint.trim().is_empty() && discovered.contains_key(&p.node_id)
                })
                .cloned()
                .collect()
        };
        if peers.is_empty() {
            return;
        }
        tauri::async_runtime::spawn(async move {
            for peer in peers {
                let _ = sync_with_peer_once(&app, &inner, &peer, false).await;
            }
        });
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
    let scraper = app.state::<crate::media_scrape::MediaScraper>();
    let media_manual_matches = scraper.export_manual_matches();
    let media_scrape_results = scraper.export_scrape_results()?;
    let media_watch_progress = app
        .state::<crate::media_player::MediaPlayerState>()
        .export_watch_progress();
    let cfg_state = app.state::<ConfigState>();
    let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    Ok(SharedConfigEnvelope {
        rev: cfg.shared_config_rev,
        updated_at: cfg.shared_config_updated_at,
        source_node_id: node_id,
        device_name,
        shared: cfg.shared_profile(),
        media_manual_matches,
        media_scrape_results,
        media_watch_progress,
    })
}

fn merge_media_extras(
    app: &AppHandle,
    envelope: &SharedConfigEnvelope,
    prefer_incoming: bool,
) -> Result<(bool, bool), String> {
    let scraper = app.state::<crate::media_scrape::MediaScraper>();
    let manual_changed =
        scraper.merge_manual_matches(&envelope.media_manual_matches, prefer_incoming)?;
    let scrape_changed = scraper.merge_scrape_results(envelope.media_scrape_results.as_deref())?;
    let progress_changed = app
        .state::<crate::media_player::MediaPlayerState>()
        .merge_watch_progress(&envelope.media_watch_progress)?;
    if manual_changed {
        let _ = app.emit("settings:changed", ());
    }
    if progress_changed {
        let _ = app.emit("media:progress-updated", ());
    }
    Ok((manual_changed || scrape_changed, progress_changed))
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
    let (rescan, host_enabled, rev, _updated_at, changed) = {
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

    let (matches_changed, progress_changed) = merge_media_extras(app, envelope, true)?;
    let any_changed = changed || matches_changed || progress_changed;

    mark_peer_synced(inner, &envelope.source_node_id);

    if rescan {
        app.state::<crate::media_scrape::MediaScraper>().rescan();
    }

    let daemon = inner.mdns.lock().unwrap().clone();
    if let Some(daemon) = daemon {
        let port = *inner.control_port.lock().unwrap();
        if port > 0 {
            let _ = register_mdns_service(&daemon, inner, port, host_enabled);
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
    if peer.stream_only {
        return Err(format!("{} 尚未允许共享配置", peer.device_name));
    }
    if peer.cert_fingerprint.trim().is_empty() {
        return Err(format!("与 {} 的互信缺少加密证书绑定，请重新发送邀请", peer.device_name));
    }
    let (ip, port) = preferred_peer_endpoint(inner, peer)?;
    let envelope = build_local_envelope(app, inner)?;
    let client = inner
        .identity
        .build_pinned_client(&peer.cert_fingerprint, Duration::from_secs(6))?;

    let url = format!("https://{ip}:{port}/peer/v1/config/sync");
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
                merge_media_extras(app, remote_env, false)?;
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
                let (m, p) = merge_media_extras(app, remote_env, false)?;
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
    let host_label: String = node_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let host_fqdn = format!("bigscreen-{host_label}.local.");
    let host_flag = if host_enabled { "1" } else { "0" };
    // Discovery only supplies candidates and a minimum capability summary.
    // MAC addresses, config revisions, local paths, and secrets remain local.
    let props = [
        ("v", "1"),
        ("id", node_id.as_str()),
        ("name", device_name.as_str()),
        ("host", host_flag),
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

#[derive(Clone, Copy)]
struct PeerLocalAddress(IpAddr);

async fn peer_network_guard(
    Extension(conn): Extension<PeerConnInfo>,
    local: Option<Extension<PeerLocalAddress>>,
    server: Option<Extension<HttpServerState>>,
    request: Request,
    next: Next,
) -> Response {
    let source = conn.addr.ip();
    let destination = local.map(|Extension(local)| local.0);
    let allowed = if tailscale::is_shared_ipv4(source)
        || destination.is_some_and(tailscale::is_shared_ipv4)
    {
        destination.zip(server).is_some_and(|(destination, Extension(server))| {
            server.inner.tailnet.lock().unwrap().network.admits(source, destination)
        })
    } else {
        is_lan_ip(source)
    };
    if !allowed {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !discovery_request(request.method(), request.uri().path()) && conn.cert_fingerprint.is_none()
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

async fn handle_info(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
) -> impl IntoResponse {
    let host_enabled = state
        .app
        .state::<ConfigState>()
        .0
        .lock()
        .map(|c| c.host_enabled)
        .unwrap_or(false);
    let peer_state = state.app.state::<PeerState>();
    let mut info = peer_state.local_info(host_enabled);
    if tailscale::is_shared_ipv4(conn.addr.ip()) {
        info.ip = None;
        info.mac = None;
    }
    Json(info)
}

#[derive(Deserialize)]
struct InboundTrustPayload {
    request_id: String,
    node_id: String,
    device_name: String,
    port: u16,
    mac: Option<String>,
    #[serde(default)]
    code: String,
    offered_token: String,
    #[serde(default)]
    stream_only: bool,
}

#[derive(Serialize)]
struct InboundTrustResponse {
    status: String,
    request_id: String,
}

async fn handle_trust_request(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    Json(payload): Json<InboundTrustPayload>,
) -> Response {
    let Some(cert_fingerprint) = conn.cert_fingerprint else {
        return (StatusCode::UNAUTHORIZED, "missing client TLS certificate").into_response();
    };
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
        from_ip: conn.addr.ip().to_string(),
        from_port: payload.port,
        from_mac: if tailscale::is_shared_ipv4(conn.addr.ip()) {
            None
        } else {
            payload.mac
        },
        code: payload.code,
        created_at: now_unix(),
        stream_only: payload.stream_only,
    };

    {
        let mut map = state.inner.inbound_trust.lock().unwrap();
        let now = now_unix();
        map.retain(|_, entry| {
            matches!(entry.decision, TrustDecision::Preparing)
                || now - entry.request.created_at <= TRUST_REQUEST_TTL_SECS
        });
        if map.contains_key(&payload.request_id) || map.len() >= 32 {
            return (StatusCode::TOO_MANY_REQUESTS, "too many device requests").into_response();
        }
        map.insert(
            payload.request_id.clone(),
            InboundTrustEntry {
                request: req.clone(),
                offered_token: payload.offered_token,
                offered_cert_fingerprint: cert_fingerprint,
                decision: TrustDecision::Pending,
            },
        );
    }

    if req.stream_only {
        if let Some(main) = state.app.get_webview_window("main") {
            if main.is_visible().is_ok_and(|visible| !visible) {
                let _ = main.show();
            }
            let _ = main.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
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
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    AxumPath(request_id): AxumPath<String>,
    request: Request,
) -> Response {
    let Some(cert_fingerprint) = conn.cert_fingerprint else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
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
    if bearer.is_empty()
        || entry.offered_token != bearer
        || entry.offered_cert_fingerprint != cert_fingerprint
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !matches!(entry.decision, TrustDecision::Preparing)
        && now_unix() - entry.request.created_at > TRUST_REQUEST_TTL_SECS
    {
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
        TrustDecision::Preparing => TrustStatusResponse {
            status: "preparing".to_string(),
            peer_token: None,
            device_name: None,
            mac: None,
        },
        TrustDecision::Accepted { peer_token } => {
            let device_name = state.inner.store.lock().unwrap().device_name.clone();
            let mac = if tailscale::is_shared_ipv4(conn.addr.ip()) {
                None
            } else {
                state.inner.mac_address.lock().unwrap().clone()
            };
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

fn authenticate_trusted_peer(
    inner: &PeerInner,
    conn: &PeerConnInfo,
    headers: &axum::http::HeaderMap,
) -> Option<TrustedPeer> {
    let cert_fp = conn.cert_fingerprint.as_deref()?;
    if cert_fp.is_empty() {
        return None;
    }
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
        .find(|peer| {
            !peer.cert_fingerprint.is_empty()
                && peer.cert_fingerprint == cert_fp
                && peer.inbound_token == bearer
        })
        .cloned()
}

async fn handle_ping(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    request: Request,
) -> Response {
    if authenticate_trusted_peer(&state.inner, &conn, request.headers()).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let managed_engine_running = state.app.state::<crate::host_engine::HostEngineState>()
        .managed_process_running().await;
    let host_enabled = state.app.state::<ConfigState>().0.lock().unwrap().host_enabled;
    let store = state.inner.store.lock().unwrap();
    Json(serde_json::json!({
        "ok": true,
        "node_id": store.node_id,
        "device_name": store.device_name,
        "host_enabled": host_enabled,
        "managed_engine_running": managed_engine_running,
    }))
    .into_response()
}

async fn handle_get_shared_config(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    request: Request,
) -> Response {
    let Some(caller) = authenticate_trusted_peer(&state.inner, &conn, request.headers()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if caller.stream_only {
        return StatusCode::FORBIDDEN.into_response();
    }
    match build_local_envelope(&state.app, &state.inner) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

async fn handle_sync_shared_config(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SharedConfigSyncRequest>,
) -> Response {
    let Some(caller) = authenticate_trusted_peer(&state.inner, &conn, &headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if caller.stream_only {
        return StatusCode::FORBIDDEN.into_response();
    }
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
            if let Err(error) = merge_media_extras(&state.app, &incoming, false) {
                return (StatusCode::INTERNAL_SERVER_ERROR, error).into_response();
            }
            return Json(SharedConfigSyncResponse {
                status: "local_newer".to_string(),
                local_envelope: Some(local_env),
            })
            .into_response();
        }
        EnvelopeOrdering::Equal => {
            if let Err(error) = merge_media_extras(&state.app, &incoming, false) {
                return (StatusCode::INTERNAL_SERVER_ERROR, error).into_response();
            }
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

async fn handle_prepare_stream_pair(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if authenticate_trusted_peer(&state.inner, &conn, &headers).is_none() {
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
        return (StatusCode::FORBIDDEN, "对方尚未开启“允许被串流”").into_response();
    }
    let engine = state.app.state::<crate::host_engine::HostEngineState>();
    if !engine.managed_process_running().await {
        match engine.ensure_running(&state.app).await {
            Ok(status) if status.managed_by_us => {}
            Ok(_) => return (
                StatusCode::BAD_GATEWAY,
                "检测到系统级 Apollo/Sunshine 服务占用了 47990 端口，无法使用本机托管凭据自动配对。请在串流页点击「接管串流服务」。",
            ).into_response(),
            Err(error) => return (StatusCode::BAD_GATEWAY, error).into_response(),
        }
    }
    engine
        .clear_pending_pairings_for_ip(&conn.addr.ip().to_string())
        .await;
    Json(serde_json::json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
struct SubmitStreamPinPayload {
    pin: String,
}

async fn handle_submit_stream_pin(
    Extension(conn): Extension<PeerConnInfo>,
    AxumState(state): AxumState<HttpServerState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<SubmitStreamPinPayload>,
) -> Response {
    let Some(caller) = authenticate_trusted_peer(&state.inner, &conn, &headers) else {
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
        return (StatusCode::FORBIDDEN, "对方尚未开启“允许被串流”").into_response();
    }
    let engine = state.app.state::<crate::host_engine::HostEngineState>();
    match engine
        .submit_local_pin(
            &state.app,
            &payload.pin,
            &caller.device_name,
            Some(&conn.addr.ip().to_string()),
        )
        .await
    {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e).into_response(),
    }
}

fn discovery_request(method: &axum::http::Method, path: &str) -> bool {
    method == axum::http::Method::GET && path == "/peer/v1/info"
}

async fn serve_tls_router(listener: TcpListener, acceptor: TlsAcceptor, router: Router) {
    loop {
        let Ok((tcp_stream, remote_addr)) = listener.accept().await else {
            continue;
        };
        if !is_lan_ip(remote_addr.ip()) && !tailscale::is_shared_ipv4(remote_addr.ip()) {
            continue;
        }
        let Ok(local_addr) = tcp_stream.local_addr() else {
            continue;
        };
        let acceptor = acceptor.clone();
        let router = router.clone();
        tokio::spawn(async move {
            let handshake = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(tcp_stream));
            let Ok(Ok(tls_stream)) = handshake.await else {
                return;
            };
            let cert_fingerprint = tls_stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(|cert| peer_tls::cert_fingerprint_hex(cert.as_ref()));
            let conn_info = PeerConnInfo {
                addr: remote_addr,
                cert_fingerprint,
            };
            let io = TokioIo::new(tls_stream);
            let service = service_fn(move |req: hyper::Request<Incoming>| {
                let router = router.clone();
                let conn_info = conn_info.clone();
                async move {
                    let (parts, body) = req.into_parts();
                    let mut axum_req = Request::from_parts(parts, axum::body::Body::new(body));
                    axum_req.extensions_mut().insert(conn_info);
                    axum_req.extensions_mut().insert(PeerLocalAddress(local_addr.ip()));
                    router.oneshot(axum_req).await
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });
    }
}

async fn probe_tailnet_device(ip: Ipv4Addr, connection: Connection) -> Option<TailnetPeer> {
    let timeout = Duration::from_secs(if connection == Connection::TailscaleRelay { 8 } else { 3 });
    let (client, fingerprint) = PeerIdentity::build_discovery_client(timeout).ok()?;
    let info: LocalPeerInfo = client
        .get(format!("https://{ip}:{DEFAULT_PEER_PORT}/peer/v1/info"))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    let fingerprint = fingerprint.lock().ok()?.clone()?;
    if info.port != DEFAULT_PEER_PORT || Uuid::parse_str(&info.node_id).is_err() {
        return None;
    }
    Some(TailnetPeer {
        device: DiscoveredPeer {
            node_id: info.node_id,
            device_name: info.device_name,
            ip: ip.to_string(),
            port: DEFAULT_PEER_PORT,
            mac: None,
            host_enabled: info.host_enabled,
            version: info.version,
            shared_rev: 0,
            shared_updated_at: 0,
            last_seen: 0,
        },
        fingerprint,
        connection,
        missed_probe: false,
    })
}

async fn update_tailnet(app: &AppHandle, inner: &PeerInner) {
    if !app.state::<ConfigState>().0.lock().unwrap().tailscale_streaming {
        return;
    }
    let result = if *inner.control_port.lock().unwrap() == DEFAULT_PEER_PORT {
        tailscale::read_network().await
    } else {
        Err(tailscale::Status::PortUnavailable)
    };
    let (status, network) = match result {
        Ok(network) => {
            let ip = network.local_ips[0];
            let ipv6 = network.local_ipv6;
            (tailscale::Status::Connected { ip, ipv6 }, network)
        }
        Err(status) => (status, tailscale::Network::default()),
    };
    let targets = network.peers.clone();
    let (status_changed, devices_removed) = {
        let mut tailnet = inner.tailnet.lock().unwrap();
        if tailnet.status == tailscale::Status::Disabled {
            return;
        }
        let changed = tailnet.status != status;
        let previous_count = tailnet.devices.len();
        tailnet.status = status;
        tailnet.network = network;
        tailnet.devices.retain(|_, peer| {
            peer.device.ip.parse::<Ipv4Addr>().is_ok_and(|ip| targets.contains_key(&ip))
        });
        (changed, tailnet.devices.len() != previous_count)
    };
    if status_changed {
        let _ = app.emit("tailscale:status", ());
    }
    if devices_removed {
        let _ = app.emit("peer:updated", ());
    }
    let local_node_id = inner.store.lock().unwrap().node_id.clone();
    let devices: BTreeMap<_, _> = stream::iter(targets)
        .map(|(ip, connection)| probe_tailnet_device(ip, connection))
        .buffer_unordered(16)
        .filter_map(|result| async { result })
        .filter(|peer| std::future::ready(peer.device.node_id != local_node_id))
        .map(|peer| (peer.device.node_id.clone(), peer))
        .collect()
        .await;
    let changed = {
        let mut tailnet = inner.tailnet.lock().unwrap();
        if tailnet.status == tailscale::Status::Disabled {
            return;
        }
        tailnet.replace_devices(devices)
    };
    if changed {
        let _ = app.emit("peer:updated", ());
    }
}

async fn watch_tailnet(app: AppHandle, inner: Arc<PeerInner>) {
    loop {
        tokio::select! {
            biased;
            _ = inner.tailnet_refresh.notified() => continue,
            _ = update_tailnet(&app, &inner) => {}
        }
        tokio::select! {
            _ = inner.tailnet_refresh.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(10)) => {},
        }
    }
}

pub fn start(app: AppHandle) {
    let peer_state = app.state::<PeerState>();
    let inner = peer_state.inner.clone();

    tauri::async_runtime::spawn(async move {
        let tls_config = match inner.identity.server_config() {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("Failed to build peer TLS server config: {e}");
                return;
            }
        };
        let tls_acceptor = TlsAcceptor::from(tls_config);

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

        let host_enabled = app
            .state::<ConfigState>()
            .0
            .lock()
            .map(|c| c.host_enabled)
            .unwrap_or(false);

        if let Some(daemon) = (!crate::acceptance::tailscale_only())
            .then(ServiceDaemon::new)
            .and_then(Result::ok)
        {
            let _ = register_mdns_service(&daemon, &inner, port, host_enabled);
            *inner.mdns.lock().unwrap() = Some(daemon.clone());

            // Watchdog: refresh mDNS advertisement if LAN IP changes (e.g. after sleep/wake or Wi-Fi reconnect)
            let watch_inner = inner.clone();
            let watch_app = app.clone();
            let watch_daemon = daemon.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(45)).await;
                    let current_ip = detect_lan_ipv4();
                    let prev_ip = *watch_inner.lan_ip.lock().unwrap();
                    if current_ip.is_some() && current_ip != prev_ip {
                        let host_enabled = watch_app
                            .state::<ConfigState>()
                            .0
                            .lock()
                            .map(|c| c.host_enabled)
                            .unwrap_or(false);
                        let _ = register_mdns_service(&watch_daemon, &watch_inner, port, host_enabled);
                        let _ = watch_app.emit("peer:updated", ());
                    }
                }
            });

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

                                // Auto-sync shared config when a mutually trusted peer comes online
                                let trusted_peer = {
                                    let store = browse_inner.store.lock().unwrap();
                                    store
                                        .trusted_peers
                                        .iter()
                                        .find(|p| {
                                            p.node_id == node_id
                                                && !p.stream_only
                                                && !p.cert_fingerprint.trim().is_empty()
                                        })
                                        .cloned()
                                };
                                if let Some(trusted_peer) = trusted_peer {
                                    let auto_sync = browse_app
                                        .state::<ConfigState>()
                                        .0
                                        .lock()
                                        .map(|c| c.auto_sync_config)
                                        .unwrap_or(true);
                                    if auto_sync {
                                        let now = now_unix();
                                        let should_sync = {
                                            let mut last = browse_inner.last_auto_sync.lock().unwrap();
                                            let prev = last.get(&node_id).copied().unwrap_or(0);
                                            if now - prev >= 15 {
                                                last.insert(node_id.clone(), now);
                                                true
                                            } else {
                                                false
                                            }
                                        };
                                        if should_sync {
                                            let sync_app = browse_app.clone();
                                            let sync_inner = browse_inner.clone();
                                            tauri::async_runtime::spawn(async move {
                                                let _ = sync_with_peer_once(
                                                    &sync_app,
                                                    &sync_inner,
                                                    &trusted_peer,
                                                    false,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                }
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

            if let Ok(nv_receiver) = daemon.browse(NVSTREAM_SERVICE_TYPE) {
                inner.nvstream_browsing.store(true, Ordering::Release);
                let nv_inner = inner.clone();
                let nv_app = app.clone();
                tauri::async_runtime::spawn(async move {
                    while let Ok(event) = nv_receiver.recv_async().await {
                        match event {
                            ServiceEvent::ServiceResolved(service) => {
                                let local_addresses: HashSet<IpAddr> = if_addrs::get_if_addrs()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|iface| iface.ip())
                                    .collect();
                                let name = service
                                    .fullname
                                    .strip_suffix(NVSTREAM_SERVICE_TYPE)
                                    .unwrap_or(&service.fullname)
                                    .trim_end_matches('.')
                                    .to_string();
                                let mut added_ips = Vec::new();
                                let mut changed = false;
                                let snapshot = {
                                    let mut hosts = nv_inner.nvstream_hosts.lock().unwrap();
                                    for ip in service.get_addresses_v4() {
                                        if !ip.is_loopback()
                                            && !local_addresses.contains(&IpAddr::V4(ip))
                                        {
                                            added_ips.push(ip);
                                            let entry = streaming::DiscoveredHost {
                                                name: name.clone(),
                                                ip: ip.to_string(),
                                            };
                                            if hosts.get(&ip) != Some(&entry) {
                                                hosts.insert(ip, entry);
                                                changed = true;
                                            }
                                        }
                                    }
                                    if changed {
                                        Some(hosts.values().cloned().collect::<Vec<_>>())
                                    } else {
                                        None
                                    }
                                };
                                if !added_ips.is_empty() {
                                    nv_inner
                                        .nvstream_fullname_to_ips
                                        .lock()
                                        .unwrap()
                                        .insert(service.fullname.clone(), added_ips);
                                }
                                if let Some(list) = snapshot {
                                    let _ = nv_app.emit("streaming:hosts-updated", list);
                                }
                            }
                            ServiceEvent::ServiceRemoved(_, fullname) => {
                                let removed_ips = nv_inner
                                    .nvstream_fullname_to_ips
                                    .lock()
                                    .unwrap()
                                    .remove(&fullname);
                                if let Some(ips) = removed_ips {
                                    let snapshot = {
                                        let mut hosts = nv_inner.nvstream_hosts.lock().unwrap();
                                        let mut changed = false;
                                        for ip in ips {
                                            if hosts.remove(&ip).is_some() {
                                                changed = true;
                                            }
                                        }
                                        if changed {
                                            Some(hosts.values().cloned().collect::<Vec<_>>())
                                        } else {
                                            None
                                        }
                                    };
                                    if let Some(list) = snapshot {
                                        let _ = nv_app.emit("streaming:hosts-updated", list);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    nv_inner.nvstream_browsing.store(false, Ordering::Release);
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
            .route("/peer/v1/stream/prepare-pair", post(handle_prepare_stream_pair))
            .route("/peer/v1/stream/submit-pin", post(handle_submit_stream_pin))
            .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
            .layer(middleware::from_fn(peer_network_guard))
            .layer(Extension(server_state.clone()))
            .with_state(server_state);

        app.state::<PeerState>().refresh_tailscale(
            &app,
            app.state::<ConfigState>().0.lock().unwrap().tailscale_streaming,
        );
        tauri::async_runtime::spawn(watch_tailnet(app, inner));
        serve_tls_router(listener, tls_acceptor, router).await;
    });
}

#[tauri::command]
pub fn get_tailscale_status(refresh: bool, peer_state: State<'_, PeerState>) -> tailscale::Status {
    if refresh {
        peer_state.inner.tailnet_refresh.notify_one();
    }
    peer_state.tailscale_status()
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

pub(crate) fn update_local_device_name_with_state(
    name: String,
    peer_state: &PeerState,
    cfg_state: &ConfigState,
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
pub fn update_local_device_name(
    name: String,
    peer_state: State<'_, PeerState>,
    cfg_state: State<'_, ConfigState>,
) -> Result<LocalPeerInfo, String> {
    update_local_device_name_with_state(name, &peer_state, &cfg_state)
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

pub(crate) async fn request_peer_trust_with_state(
    app: AppHandle,
    node_id: String,
    device_name: String,
    ip: String,
    port: u16,
    mac: Option<String>,
    stream_only: bool,
    peer_state: &PeerState,
) -> Result<String, String> {
    let target_ip = ip.parse::<IpAddr>().map_err(|_| "设备地址无效".to_string())?;
    let remote_fingerprint = if tailscale::is_shared_ipv4(target_ip) {
        let tailnet = peer_state.inner.tailnet.lock().unwrap();
        Some(tailnet.devices.get(&node_id)
            .filter(|device| device.device.ip == ip && device.device.port == port)
            .ok_or("Tailscale 设备已离线，请刷新设备列表后重试")?
            .fingerprint.clone())
    } else if is_lan_ip(target_ip) {
        None
    } else {
        return Err("请选择局域网或 Tailscale 中发现的设备".into());
    };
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

    let identity = &peer_state.inner.identity;
    let (invite_client, captured_fp) = if let Some(fingerprint) = &remote_fingerprint {
        (identity.build_pinned_client(fingerprint, Duration::from_secs(6))?, None)
    } else {
        let (client, captured) = identity.build_tofu_client(Duration::from_secs(6))?;
        (client, Some(captured))
    };

    let req_url = format!("https://{ip}:{port}/peer/v1/trust/request");
    invite_client
        .post(&req_url)
        .json(&serde_json::json!({
            "request_id": request_id,
            "node_id": local.0,
            "device_name": local.1,
            "port": local.2,
            "mac": if remote_fingerprint.is_some() { None } else { local.3 },
            "code": "",
            "offered_token": offered_token,
            "stream_only": stream_only,
        }))
        .send()
        .await
        .map_err(|e| format!("无法连接目标设备：{e}"))?
        .error_for_status()
        .map_err(|e| format!("目标设备拒绝了连接邀请：{e}"))?;

    let remote_fp = remote_fingerprint
        .or_else(|| captured_fp.and_then(|capture| capture.lock().unwrap().clone()))
        .ok_or_else(|| "未能获取目标设备的加密证书指纹".to_string())?;

    let pinned_client = peer_state
        .inner
        .identity
        .build_pinned_client(&remote_fp, Duration::from_secs(6))?;

    let inner = peer_state.inner.clone();
    let poll_app = app.clone();
    let status_url = format!("https://{ip}:{port}/peer/v1/trust/status/{request_id}");
    let result_request_id = request_id.clone();
    tauri::async_runtime::spawn(async move {
        let mut remaining_polls: u32 = 60;
        let mut preparing_extended = false;
        while remaining_polls > 0 {
            remaining_polls -= 1;
            tokio::time::sleep(Duration::from_secs(2)).await;
            let resp = match pinned_client
                .get(&status_url)
                .header(header::AUTHORIZATION, format!("Bearer {offered_token}"))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r,
                Ok(r) if r.status() == StatusCode::NOT_FOUND || r.status() == StatusCode::GONE => {
                    let _ = poll_app.emit(
                        "peer:trust-result",
                        TrustResultEvent {
                            request_id: result_request_id,
                            node_id,
                            device_name: device_name.clone(),
                            accepted: false,
                            message: format!("{device_name} 的连接邀请已过期或取消，请重试"),
                        },
                    );
                    return;
                }
                _ => continue,
            };
            let Ok(body) = resp.json::<serde_json::Value>().await else {
                continue;
            };
            match body["status"].as_str() {
                Some("preparing") => {
                    if !preparing_extended {
                        preparing_extended = true;
                        remaining_polls = remaining_polls.max(90);
                    }
                }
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
                            cert_fingerprint: remote_fp.clone(),
                            outbound_token: peer_token.to_string(),
                            inbound_token: offered_token.clone(),
                            trusted_at: now_unix(),
                            last_synced_at: None,
                            stream_only,
                        };
                        let persisted = {
                            let mut store = inner.store.lock().unwrap();
                            let mut updated = store.clone();
                            updated.trusted_peers.retain(|p| p.node_id != node_id);
                            updated.trusted_peers.push(trusted_peer.clone());
                            save_store(&inner.store_path, &updated).map(|()| *store = updated)
                        };
                        if let Err(error) = persisted {
                            let _ = poll_app.emit("peer:trust-result", TrustResultEvent {
                                request_id: result_request_id,
                                node_id,
                                device_name: remote_name,
                                accepted: false,
                                message: format!("无法保存设备授权：{error}"),
                            });
                            return;
                        }
                        inner.revoked_peers.lock().unwrap().remove(&node_id);
                        let _ = poll_app.emit(
                            "peer:trust-result",
                            TrustResultEvent {
                                request_id: result_request_id,
                                node_id,
                                device_name: remote_name.clone(),
                                accepted: true,
                                message: if stream_only {
                                    format!("{remote_name} 已允许串流")
                                } else {
                                    format!("已与 {remote_name} 建立双向互信")
                                },
                            },
                        );
                        let _ = poll_app.emit("peer:updated", ());
                        let auto_sync = poll_app
                            .state::<ConfigState>()
                            .0
                            .lock()
                            .map(|c| c.auto_sync_config)
                            .unwrap_or(true);
                        if auto_sync && !stream_only {
                            let _ = sync_with_peer_once(&poll_app, &inner, &trusted_peer, false).await;
                        }
                    }
                    return;
                }
                Some("rejected") => {
                    let _ = poll_app.emit(
                        "peer:trust-result",
                        TrustResultEvent {
                            request_id: result_request_id,
                            node_id,
                            device_name: device_name.clone(),
                            accepted: false,
                            message: format!("{device_name} 拒绝了连接邀请"),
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
                request_id: result_request_id,
                node_id,
                device_name: device_name.clone(),
                accepted: false,
                message: format!("等待 {device_name} 确认超时"),
            },
        );
    });

    Ok(request_id)
}

#[tauri::command]
pub async fn request_peer_trust(
    app: AppHandle,
    node_id: String,
    device_name: String,
    ip: String,
    port: u16,
    mac: Option<String>,
    stream_only: Option<bool>,
    peer_state: State<'_, PeerState>,
) -> Result<String, String> {
    request_peer_trust_with_state(app, node_id, device_name, ip, port, mac, stream_only.unwrap_or(false), &peer_state).await
}

pub(crate) fn respond_peer_trust_with_state(
    app: &AppHandle,
    request_id: String,
    accept: bool,
    peer_state: &PeerState,
) -> Result<(), String> {
    {
        let mut map = peer_state.inner.inbound_trust.lock().map_err(|e| e.to_string())?;
        let entry = map.get_mut(&request_id).ok_or("该连接邀请已过期或不存在")?;
        let is_preparing = matches!(entry.decision, TrustDecision::Preparing);
        if (!is_preparing && now_unix() - entry.request.created_at > TRUST_REQUEST_TTL_SECS)
            || !(matches!(entry.decision, TrustDecision::Pending) || is_preparing)
        {
            return Err("该连接邀请已处理或过期".to_string());
        }

        if accept {
            let req = &entry.request;
            let inbound_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let mut store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
            let mut updated = store.clone();
            updated.trusted_peers.retain(|peer| peer.node_id != req.from_node_id);
            updated.trusted_peers.push(TrustedPeer {
                node_id: req.from_node_id.clone(),
                device_name: req.from_device_name.clone(),
                last_ip: req.from_ip.clone(),
                last_port: req.from_port,
                mac: req.from_mac.clone(),
                cert_fingerprint: entry.offered_cert_fingerprint.clone(),
                outbound_token: entry.offered_token.clone(),
                inbound_token: inbound_token.clone(),
                trusted_at: now_unix(),
                last_synced_at: None,
                stream_only: req.stream_only,
            });
            save_store(&peer_state.inner.store_path, &updated)?;
            *store = updated;
            peer_state.inner.revoked_peers.lock().unwrap().remove(&req.from_node_id);
            entry.decision = TrustDecision::Accepted { peer_token: inbound_token };
        } else {
            entry.decision = TrustDecision::Rejected;
        }
    }

    let _ = app.emit("peer:updated", ());
    Ok(())
}

pub(crate) async fn respond_peer_trust_for_app(
    app: &AppHandle,
    request_id: String,
    accept: bool,
) -> Result<(), String> {
    let peer_state = app.state::<PeerState>();
    let request = peer_state.pending_requests().into_iter()
        .find(|req| req.request_id == request_id)
        .ok_or("该连接邀请已处理或过期")?;
    if accept && request.stream_only {
        {
            let mut map = peer_state.inner.inbound_trust.lock().map_err(|e| e.to_string())?;
            if let Some(entry) = map.get_mut(&request_id) {
                entry.decision = TrustDecision::Preparing;
            }
        }
        if let Err(err) = crate::host_engine::prepare_host_for_stream_request(app).await {
            if let Ok(mut map) = peer_state.inner.inbound_trust.lock() {
                if let Some(entry) = map.get_mut(&request_id) {
                    entry.decision = TrustDecision::Pending;
                    entry.request.created_at = now_unix();
                }
            }
            return Err(err);
        }
        if let Ok(mut map) = peer_state.inner.inbound_trust.lock() {
            if let Some(entry) = map.get_mut(&request_id) {
                entry.request.created_at = now_unix();
            }
        }
    }
    respond_peer_trust_with_state(app, request_id, accept, &peer_state)
}

#[tauri::command]
pub async fn respond_peer_trust(
    app: AppHandle,
    request_id: String,
    accept: bool,
) -> Result<(), String> {
    respond_peer_trust_for_app(&app, request_id, accept).await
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
    peer_state.inner.revoked_peers.lock().unwrap().remove(&node_id);
    save_store(&peer_state.inner.store_path, &snapshot)?;
    let _ = app.emit("peer:updated", ());
    Ok(())
}

pub(crate) async fn sync_peer_config_with_state(
    app: &AppHandle,
    node_id: String,
    peer_state: &PeerState,
) -> Result<PeerSyncResult, String> {
    let peer = {
        let store = peer_state.inner.store.lock().map_err(|e| e.to_string())?;
        store
            .trusted_peers
            .iter()
            .find(|p| p.node_id == node_id)
            .cloned()
            .ok_or_else(|| "未找到该互信设备".to_string())?
    };
    sync_with_peer_once(app, &peer_state.inner, &peer, true).await
}

#[tauri::command]
pub async fn sync_peer_config(
    app: AppHandle,
    node_id: String,
    peer_state: State<'_, PeerState>,
) -> Result<PeerSyncResult, String> {
    sync_peer_config_with_state(&app, node_id, &peer_state).await
}

fn resolve_trusted_peer_endpoint(
    inner: &PeerInner,
    node_id: &str,
) -> Result<(TrustedPeer, String, u16), StreamPeerError> {
    let peer = {
        let store = inner.store.lock().map_err(|e| StreamPeerError::Rejected(e.to_string()))?;
        store
            .trusted_peers
            .iter()
            .find(|p| p.node_id == node_id && !p.cert_fingerprint.trim().is_empty())
            .cloned()
            .ok_or_else(|| StreamPeerError::Rejected("请先与该设备建立互信".into()))?
    };
    let (ip, port) = preferred_peer_endpoint(inner, &peer).map_err(StreamPeerError::Unreachable)?;
    Ok((peer, ip, port))
}

fn preferred_peer_endpoint(inner: &PeerInner, peer: &TrustedPeer) -> Result<(String, u16), String> {
    if peer.last_ip == "127.0.0.1" {
        return Ok((peer.last_ip.clone(), peer.last_port));
    }
    if let Some(lan) = inner.discovered.lock().unwrap().get(&peer.node_id) {
        return Ok((lan.ip.clone(), lan.port));
    }
    if let Some(endpoint) = inner.tailnet.lock().unwrap().trusted_endpoint(peer) {
        return Ok(endpoint);
    }
    if peer.last_ip.parse().is_ok_and(tailscale::is_shared_ipv4) {
        return Err(format!("Tailscale 暂未发现 {}，请确认两台电脑已加入同一网络并开启跨网串流", peer.device_name));
    }
    Ok((peer.last_ip.clone(), peer.last_port))
}

fn generate_four_digit_pin() -> String {
    let bytes = *Uuid::new_v4().as_bytes();
    let num = u16::from_le_bytes([bytes[0], bytes[1]]) % 10_000;
    format!("{num:04}")
}

fn format_peer_connect_error(device_name: &str, err: impl std::fmt::Display) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("fingerprint mismatch") || lower.contains("invalidcertificate") {
        return format!(
            "对方设备（{device_name}）的加密证书已变更，请先解除互信后重新连接"
        );
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return format!(
            "连接 {device_name} 超时，请检查局域网或 Tailscale 连接及防火墙"
        );
    }
    if lower.contains("connection refused")
        || lower.contains("connect error")
        || lower.contains("host unreachable")
        || lower.contains("network unreachable")
    {
        return format!(
            "无法连接 {device_name}，请确认对方已打开 BigScreen TV 并检查网络连接"
        );
    }
    format!("连接 {device_name} 失败：{raw}")
}

fn stream_peer_transport_error(error: &reqwest::Error) -> bool {
    use std::error::Error;
    use std::io::ErrorKind::*;

    let mut transport = error.is_timeout() || error.is_connect();
    let mut source = error.source();
    while let Some(cause) = source {
        if cause.is::<rustls::Error>() {
            return false;
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            transport |= matches!(io.kind(), ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof | TimedOut);
        }
        if let Some(http) = cause.downcast_ref::<hyper::Error>() {
            transport |= http.is_closed() || http.is_incomplete_message();
        }
        source = cause.source();
    }
    transport
}

#[derive(Debug)]
enum StreamPeerError {
    Unreachable(String),
    Rejected(String),
}

impl StreamPeerError {
    fn from_request(device_name: &str, error: reqwest::Error) -> Self {
        let message = format_peer_connect_error(device_name, &error);
        if stream_peer_transport_error(&error) {
            Self::Unreachable(message)
        } else {
            Self::Rejected(message)
        }
    }
}

impl From<StreamPeerError> for String {
    fn from(error: StreamPeerError) -> Self {
        match error {
            StreamPeerError::Unreachable(message) | StreamPeerError::Rejected(message) => message,
        }
    }
}

#[derive(Clone, Copy)]
enum StreamPeerProbe {
    Connect,
    Recover,
    LanBeforeTailscale,
}

impl StreamPeerProbe {
    fn timeout(self, over_tailscale: bool) -> Duration {
        Duration::from_secs(match self {
            Self::Connect => 20,
            // A new TLS connection over a relay can take several round trips before the ping arrives.
            Self::Recover if over_tailscale => 6,
            Self::Recover | Self::LanBeforeTailscale => 2,
        })
    }
}

async fn ping_stream_peer(
    request: reqwest::RequestBuilder,
    timeout: Duration,
    over_tailscale: bool,
) -> Result<reqwest::Response, reqwest::Error> {
    let started = tokio::time::Instant::now();
    let retry = (over_tailscale && timeout > Duration::from_secs(2))
        .then(|| request.try_clone())
        .flatten();
    match request.timeout(timeout).send().await {
        Err(error) if stream_peer_transport_error(&error) => {
            let remaining = timeout.saturating_sub(started.elapsed());
            match retry {
                Some(retry) if remaining >= Duration::from_millis(500) => {
                    retry.timeout(remaining).send().await
                }
                _ => Err(error),
            }
        }
        result => result,
    }
}

struct StreamPeerStatus {
    ip: String,
    base: String,
    host_enabled: bool,
    engine_was_running: bool,
}

enum StreamPeerReply {
    Status(StreamPeerStatus),
    Revoked,
}

async fn probe_stream_endpoint(
    client: &reqwest::Client,
    peer: &TrustedPeer,
    ip: &str,
    port: u16,
    probe: StreamPeerProbe,
) -> Result<StreamPeerReply, StreamPeerError> {
    let base = format!("https://{ip}:{port}/peer/v1");
    let over_tailscale = ip.parse().is_ok_and(tailscale::is_shared_ipv4);
    let timeout = probe.timeout(over_tailscale);
    let request_error = |error| StreamPeerError::from_request(&peer.device_name, error);
    let request = client.get(format!("{base}/ping")).bearer_auth(&peer.outbound_token);
    let response = ping_stream_peer(request, timeout, over_tailscale).await.map_err(request_error)?;
    match response.status() {
        StatusCode::UNAUTHORIZED => return Ok(StreamPeerReply::Revoked),
        StatusCode::FORBIDDEN => {
            return Err(StreamPeerError::Unreachable(format!(
                "{} 拒绝通过地址 {ip} 访问控制服务",
                peer.device_name
            )));
        }
        _ => {}
    }
    let ping = response.error_for_status().map_err(request_error)?
        .json::<serde_json::Value>().await.map_err(request_error)?;
    let host_enabled = if let Some(enabled) = ping["host_enabled"].as_bool() {
        enabled
    } else {
        // Older hosts exposed the flag only on their discovery endpoint.
        client.get(format!("{base}/info")).timeout(timeout).send().await
            .and_then(|response| response.error_for_status()).map_err(request_error)?
            .json::<LocalPeerInfo>().await.map_err(request_error)?.host_enabled
    };
    Ok(StreamPeerReply::Status(StreamPeerStatus {
        ip: ip.to_owned(),
        base,
        host_enabled,
        engine_was_running: ping["managed_engine_running"].as_bool().unwrap_or(false),
    }))
}

fn stream_route_error(lan: StreamPeerError, tailscale: StreamPeerError) -> StreamPeerError {
    match (lan, tailscale) {
        (rejection @ StreamPeerError::Rejected(_), StreamPeerError::Unreachable(_)) => rejection,
        (_, tailscale) => tailscale,
    }
}

async fn race_stream_routes<Alternate>(
    lan: impl std::future::Future<Output = Result<StreamPeerReply, StreamPeerError>>,
    start_tailscale: impl FnOnce() -> Alternate,
) -> Result<StreamPeerReply, StreamPeerError>
where
    Alternate: std::future::Future<Output = Result<StreamPeerReply, StreamPeerError>>,
{
    tokio::pin!(lan);
    tokio::select! {
        biased;
        reply = &mut lan => return match reply {
            Ok(reply) => Ok(reply),
            Err(lan_error) => start_tailscale().await.map_err(|error| stream_route_error(lan_error, error)),
        },
        _ = tokio::time::sleep(Duration::from_millis(250)) => {}
    }
    let tailscale = start_tailscale();
    tokio::pin!(tailscale);
    // Only the selected response can proceed from the authorization check to pairing or launch.
    tokio::select! {
        biased;
        reply = &mut lan => match reply {
            Ok(reply) => Ok(reply),
            Err(lan_error) => tailscale.await.map_err(|error| stream_route_error(lan_error, error)),
        },
        reply = &mut tailscale => match reply {
            Ok(reply) => Ok(reply),
            Err(tail_error) => lan.await.map_err(|error| stream_route_error(error, tail_error)),
        },
    }
}

struct AuthorizedStreamPeer {
    peer: TrustedPeer,
    ip: String,
    base: String,
    client: reqwest::Client,
    engine_was_running: bool,
    has_alternate_route: bool,
}

impl AuthorizedStreamPeer {
    fn into_stream_host(self) -> StreamHost {
        StreamHost {
            address: self.ip,
            health: Some(StreamHostHealth {
                client: self.client,
                ping_url: format!("{}/ping", self.base),
                token: self.peer.outbound_token,
                engine_was_running: self.engine_was_running,
                has_alternate_route: self.has_alternate_route,
            }),
        }
    }

    async fn ensure_engine_ready(&self) -> Result<(), StreamPeerError> {
        if streaming::is_gamestream_listening(&self.ip).await {
            return Ok(());
        }
        let response = self.client
            .post(format!("{}/stream/prepare-pair", self.base))
            .bearer_auth(&self.peer.outbound_token)
            .send()
            .await
            .map_err(|error| StreamPeerError::from_request(&self.peer.device_name, error))?;
        let status = response.status();
        if status.is_success() {
            return if streaming::is_gamestream_listening(&self.ip).await {
                Ok(())
            } else {
                Err(StreamPeerError::Unreachable(format!("{} 的 GameStream 端口尚未就绪", self.peer.device_name)))
            };
        }
        let message = response.text().await.unwrap_or_default();
        let message = if message.trim().is_empty() {
            format!("{} 的主机串流服务未就绪（{status}）", self.peer.device_name)
        } else {
            message.trim().to_owned()
        };
        Err(StreamPeerError::Rejected(message))
    }
}

fn choose_stream_endpoints(
    preferred: (String, u16),
    alternate: Option<(String, u16)>,
    failed_media_ip: Option<&str>,
) -> Option<((String, u16), Option<(String, u16)>)> {
    let alternate = alternate.filter(|(ip, _)| Some(ip.as_str()) != failed_media_ip);
    if Some(preferred.0.as_str()) == failed_media_ip {
        alternate.map(|endpoint| (endpoint, None))
    } else {
        Some((preferred, alternate))
    }
}

async fn authorize_stream_peer(
    app: &AppHandle,
    inner: &PeerInner,
    node_id: &str,
    probe: StreamPeerProbe,
    failed_media_ip: Option<&str>,
    on_stage: impl Fn(&str, &str),
) -> Result<AuthorizedStreamPeer, StreamPeerError> {
    let (peer, ip, port) = resolve_trusted_peer_endpoint(inner, node_id)?;
    let pinned_client = inner
        .identity
        .build_pinned_client(&peer.cert_fingerprint, Duration::from_secs(20))
        .map_err(StreamPeerError::Rejected)?;
    // A cached Moonlight pairing can outlive BigScreen trust and host permission.
    // Check both on the pinned peer before using even an existing pairing.
    let alternate = inner.tailnet.lock().unwrap().trusted_endpoint(&peer)
        .filter(|(remote_ip, _)| ip != "127.0.0.1" && remote_ip != &ip);
    let ((ip, port), alternate) = choose_stream_endpoints((ip, port), alternate, failed_media_ip)
        .ok_or_else(|| StreamPeerError::Rejected("当前连接未收到视频，且没有可用的备用地址。".into()))?;
    let has_alternate_route = alternate.is_some();
    let reply = if let Some((remote_ip, remote_port)) = alternate {
        race_stream_routes(
            probe_stream_endpoint(&pinned_client, &peer, &ip, port, StreamPeerProbe::LanBeforeTailscale),
            || {
                on_stage("host_check", "正在检查 Tailscale 路径…");
                probe_stream_endpoint(&pinned_client, &peer, &remote_ip, remote_port, probe)
            },
        ).await?
    } else {
        probe_stream_endpoint(&pinned_client, &peer, &ip, port, probe).await?
    };
    let StreamPeerReply::Status(status) = reply else {
        if inner.revoked_peers.lock().unwrap().insert(node_id.to_string()) {
            let _ = app.emit("peer:updated", ());
        }
        return Err(StreamPeerError::Rejected("对方已拒绝互信访问".into()));
    };
    let mut peers_changed = inner.revoked_peers.lock().unwrap().remove(node_id);
    {
        let mut discovered = inner.discovered.lock().unwrap();
        if let Some(entry) = discovered.get_mut(node_id) {
            peers_changed |= entry.host_enabled != status.host_enabled;
            entry.host_enabled = status.host_enabled;
        }
        let mut tailnet = inner.tailnet.lock().unwrap();
        if let Some(entry) = tailnet.devices.get_mut(node_id) {
            if entry.fingerprint.eq_ignore_ascii_case(&peer.cert_fingerprint) {
                peers_changed |= entry.device.host_enabled != status.host_enabled;
                entry.device.host_enabled = status.host_enabled;
            }
        }
    }
    if peers_changed {
        let _ = app.emit("peer:updated", ());
    }
    if !status.host_enabled {
        return Err(StreamPeerError::Rejected("对方尚未开启“允许被串流”".into()));
    }
    Ok(AuthorizedStreamPeer {
        peer,
        ip: status.ip,
        base: status.base,
        client: pinned_client,
        engine_was_running: status.engine_was_running,
        has_alternate_route,
    })
}

async fn prepare_stream_peer(
    app: &AppHandle,
    inner: &PeerInner,
    node_id: &str,
    cancel_rx: &mut watch::Receiver<u64>,
    failed_media_ip: Option<&str>,
    on_stage: &impl Fn(&str, &str),
) -> Result<AuthorizedStreamPeer, String> {
    tokio::select! {
        biased;
        _ = cancel_rx.changed() => Err("已取消串流连接".into()),
        prepared = async {
            let probe = if failed_media_ip.is_some() { StreamPeerProbe::Recover } else { StreamPeerProbe::Connect };
            let authorized = authorize_stream_peer(app, inner, node_id, probe, failed_media_ip, on_stage).await?;
            authorized.ensure_engine_ready().await?;
            Ok(authorized)
        } => prepared,
    }
}

async fn get_peer_stream_apps(
    authorized: &AuthorizedStreamPeer,
    moonlight: &MoonlightClient,
    mut cancel_rx: Option<&mut watch::Receiver<u64>>,
    on_stage: &impl Fn(&str, &str),
) -> Result<Vec<String>, String> {
    let ip = &authorized.ip;
    on_stage("app_list", "主机已授权，正在读取串流应用…");
    match streaming::list_apps_cancelable(moonlight, ip, cancel_rx.as_deref_mut()).await {
        Ok(apps) => return Ok(apps),
        Err(err) if err == "已取消串流连接" => return Err(err),
        Err(err) if !streaming::moonlight_requires_pairing(&err) => {
            match tokio::time::timeout(
                Duration::from_secs(5),
                streaming::list_apps_cancelable(moonlight, ip, cancel_rx.as_deref_mut()),
            ).await {
                Ok(Ok(apps)) => return Ok(apps),
                // A temporary app list failure does not invalidate a saved pairing.
                Ok(Err(retry)) if streaming::moonlight_requires_pairing(&retry) => {}
                Ok(Err(retry)) => return Err(retry),
                Err(_) => return Err(err),
            }
        }
        Err(_) => {}
    }

    pair_peer_with_retry(authorized, moonlight, cancel_rx, on_stage).await
}

async fn pair_peer_with_retry(
    authorized: &AuthorizedStreamPeer,
    moonlight: &MoonlightClient,
    mut cancel_rx: Option<&mut watch::Receiver<u64>>,
    on_stage: &impl Fn(&str, &str),
) -> Result<Vec<String>, String> {
    moonlight.set_pairing_route(&authorized.ip)?;
    on_stage("pairing", "正在为 Moonlight 和主机配对…");
    let retry_message = match pair_moonlight_peer(authorized, moonlight, cancel_rx.as_deref_mut()).await {
        Ok(apps) => return Ok(apps),
        Err(PairAttemptError::IncorrectPin) => {
            // Moonlight 6.2.0 can reject a valid PIN when the derived binary key
            // contains a NUL. A new pairing attempt uses a fresh salt and PIN.
            "主机配对校验失败，正在自动重试…"
        }
        Err(PairAttemptError::HostStillUnpaired) => "主机仍未确认本次配对，正在自动重试…",
        Err(error) => return Err(error.into()),
    };
    on_stage("pairing", retry_message);
    pair_moonlight_peer(authorized, moonlight, cancel_rx).await.map_err(Into::into)
}

enum PairAttemptError {
    IncorrectPin,
    HostStillUnpaired,
    Failed(String),
}

impl From<String> for PairAttemptError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<PairAttemptError> for String {
    fn from(error: PairAttemptError) -> Self {
        match error {
            PairAttemptError::IncorrectPin => "Moonlight 配对校验失败，请重试".into(),
            PairAttemptError::HostStillUnpaired => "主机仍未确认 Moonlight 配对，请重试".into(),
            PairAttemptError::Failed(message) => message,
        }
    }
}

async fn pair_moonlight_peer(
    authorized: &AuthorizedStreamPeer,
    moonlight: &MoonlightClient,
    mut cancel_rx: Option<&mut watch::Receiver<u64>>,
) -> Result<Vec<String>, PairAttemptError> {
    let AuthorizedStreamPeer { peer, ip, base, client: pinned_client, .. } = authorized;
    let pin = generate_four_digit_pin();
    let prepare_url = format!("{base}/stream/prepare-pair");

    // Clear any stale pending pairing session from an earlier failed attempt (Error 409).
    let prep = pinned_client
        .post(&prepare_url)
        .header(header::AUTHORIZATION, format!("Bearer {}", peer.outbound_token))
        .send()
        .await
        .map_err(|error| String::from(StreamPeerError::from_request(&peer.device_name, error)))?;
    let status = prep.status();
    if !status.is_success() {
        let text = prep.text().await.unwrap_or_default();
        return Err(if text.trim().is_empty() {
            format!("{} 未批准本次自动配对（{status}）", peer.device_name)
        } else {
            text.trim().to_owned()
        }.into());
    }

    let fresh_pairing = !moonlight.has_saved_pairing(ip);
    let mut pair_cmd = moonlight.command();
    pair_cmd
        .args(["pair", "--pin", &pin, "--", ip])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        pair_cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = pair_cmd
        .spawn()
        .map_err(|e| format!("无法启动 Moonlight 自动配对：{e}"))?;

    let stderr_tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let (request_started_tx, mut request_started) = watch::channel(false);
    let (pin_rejected_tx, mut pin_rejected) = watch::channel(false);
    if let Some(stderr) = child.stderr.take() {
        let tail_sink = stderr_tail.clone();
        tauri::async_runtime::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let mut reader = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.ends_with(" - Qt Critical: Incorrect PIN") {
                    let _ = pin_rejected_tx.send(true);
                }
                if trimmed.contains(" - Qt Info: Executing request:")
                    && trimmed.contains("&phrase=getservercert&")
                {
                    let _ = request_started_tx.send(true);
                }
                if let Ok(mut buf) = tail_sink.lock() {
                    if buf.len() >= 10 {
                        buf.remove(0);
                    }
                    let diagnostic = if trimmed.contains("Executing request:") {
                        trimmed.split_once('?').map_or(trimmed, |(url, _)| url)
                    } else {
                        trimmed
                    };
                    buf.push(diagnostic.to_string());
                }
            }
        });
    }

    let format_stderr = |sink: &Arc<Mutex<Vec<String>>>| -> String {
        let lines = sink.lock().map(|b| b.clone()).unwrap_or_default();
        if lines.is_empty() {
            String::new()
        } else {
            format!(" [Moonlight: {}]", lines.join(" | "))
        }
    };

    // Apollo needs the waiting HTTP request before it can return the certificate.
    // Observe Moonlight's request before the first 800 ms PIN submission delay.
    // Custom Moonlight builds can omit the diagnostic, so bound the wait.
    let request = tokio::time::timeout(Duration::from_secs(5), async {
        let _ = request_started.wait_for(|started| *started).await;
    });
    if let Some(rx) = cancel_rx.as_deref_mut() {
        tokio::select! {
            biased;
            _ = rx.changed() => {
                let _ = child.kill().await;
                return Err("已取消串流连接".to_string().into());
            }
            _ = request => {}
        }
    } else {
        let _ = request.await;
    }

    let submit_url = format!("{base}/stream/submit-pin");
    let mut last_submit_err = String::new();
    let mut submitted = false;
    for _ in 0..20 {
        if let Some(rx) = cancel_rx.as_deref_mut() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(800)) => {}
                _ = rx.changed() => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err("已取消串流连接".to_string().into());
                }
            }
        } else {
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        if let Ok(Some(status)) = child.try_wait() {
            last_submit_err = format!("Moonlight 配对进程提前退出（退出码 {status}）");
            break;
        }
        match pinned_client
            .post(&submit_url)
            .header(header::AUTHORIZATION, format!("Bearer {}", peer.outbound_token))
            .json(&serde_json::json!({ "pin": pin }))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                submitted = true;
                break;
            }
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                last_submit_err = format!("{status}: {text}");
                if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
                    break;
                }
            }
            Err(e) => {
                last_submit_err = e.to_string();
            }
        }
    }

    if !submitted {
        let _ = child.kill().await;
        let _ = child.wait().await;
        return Err(format!(
            "自动串流配对未能提交到 {}（{}）。请确认对方已开启「允许被串流」且 Apollo 运行中。{}",
            peer.device_name,
            last_submit_err,
            format_stderr(&stderr_tail)
        ).into());
    }

    // Wait for new credentials to reach disk before another CLI process opens
    // the profile. Repairs can retain the same certificate, so verify those
    // with an authenticated app list request.
    let confirm = async {
        let mut detail = "Moonlight 配对进程提前退出".to_string();
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            if fresh_pairing {
                if moonlight.has_saved_pairing(ip) {
                    return Ok(None);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            } else {
                tokio::time::sleep(Duration::from_millis(800)).await;
                match streaming::list_apps_cancelable(moonlight, ip, None).await {
                    Ok(apps) => return Ok(Some(apps)),
                    Err(error) => detail = error,
                }
            }
        }
        Err(detail)
    };
    let cancelled = async {
        match cancel_rx.as_deref_mut() {
            Some(rx) => { let _ = rx.changed().await; }
            None => std::future::pending::<()>().await,
        }
    };
    let result = tokio::select! {
        biased;
        _ = cancelled => {
            let _ = child.kill().await;
            return Err("已取消串流连接".to_string().into());
        }
        true = async { pin_rejected.wait_for(|rejected| *rejected).await.is_ok() } => {
            streaming::close_moonlight_process(&mut child, Duration::from_millis(1500)).await;
            return Err(PairAttemptError::IncorrectPin);
        }
        result = tokio::time::timeout(Duration::from_secs(20), confirm) => result,
    };
    match result {
        Ok(Ok(apps)) => {
            streaming::close_moonlight_process(&mut child, Duration::from_millis(1500)).await;
            match apps {
                Some(apps) => Ok(apps),
                // The local certificate only proves Moonlight saved its side.
                // Retry a fresh PIN once if the authenticated list still
                // explicitly reports that the host has no pairing.
                None => streaming::list_apps_cancelable(moonlight, ip, cancel_rx).await.map_err(|error| {
                    if streaming::moonlight_requires_pairing(&error) {
                        PairAttemptError::HostStillUnpaired
                    } else {
                        error.into()
                    }
                }),
            }
        }
        failure => {
            let _ = child.kill().await;
            let detail = failure.ok().and_then(Result::err)
                .unwrap_or_else(|| "等待 Moonlight 保存配对超时".into());
            Err(format!("未能确认与 {} 的串流配对：{detail}{}", peer.device_name, format_stderr(&stderr_tail)).into())
        }
    }
}

pub(crate) async fn fetch_peer_stream_apps_for_app(
    app: &AppHandle,
    node_id: &str,
) -> Result<Vec<String>, String> {
    let peer_state = app.state::<PeerState>();
    let cfg_state = app.state::<ConfigState>();
    let session = app.state::<StreamSession>();
    let _guard = session
        .0
        .try_lock()
        .map_err(|_| "请先结束当前串流或配对".to_string())?;
    let mut cancel_rx = session.subscribe_cancel();
    let moonlight = MoonlightClient::new(&cfg_state, Some(node_id))?;
    let authorized = prepare_stream_peer(app, &peer_state.inner, node_id, &mut cancel_rx, None, &|_, _| {}).await?;
    get_peer_stream_apps(&authorized, &moonlight, Some(&mut cancel_rx), &|_, _| {}).await
}

#[tauri::command]
pub async fn fetch_peer_stream_apps(
    app: AppHandle,
    node_id: String,
) -> Result<Vec<String>, String> {
    fetch_peer_stream_apps_for_app(&app, &node_id).await
}

pub(crate) async fn connect_peer_stream_for_app(
    app: &AppHandle,
    node_id: &str,
    app_name: Option<String>,
    attempt_id: Option<u32>,
) -> Result<bool, String> {
    let peer_state = app.state::<PeerState>();
    let cfg_state = app.state::<ConfigState>();
    let tracker = app.state::<ProcessTracker>();
    let session = app.state::<StreamSession>();
    let report = streaming::StreamReport { app, attempt_id };
    let _guard = session
        .0
        .try_lock()
        .map_err(|_| "已有串流或配对正在运行，请先结束当前会话".to_string())?;
    let mut cancel_rx = session.subscribe_cancel();
    report.emit(node_id, &app_name, "tools", "正在检查 Moonlight…", false);
    let moonlight = MoonlightClient::new(&cfg_state, Some(node_id))?;

    let on_stage = |stage: &str, message: &str| report.emit(node_id, &app_name, stage, message, false);
    let publish_apps = |apps: Vec<String>| {
        let _ = app.emit("stream:apps", serde_json::json!({ "node_id": node_id, "apps": apps }));
    };
    on_stage("host_check", "正在检查主机授权与串流服务…");
    let mut peer = prepare_stream_peer(app, &peer_state.inner, node_id, &mut cancel_rx, None, &on_stage).await?;
    let mut can_repair_pairing = moonlight.has_saved_pairing(&peer.ip);
    if !can_repair_pairing {
        publish_apps(get_peer_stream_apps(&peer, &moonlight, Some(&mut cancel_rx), &on_stage).await?);
    }

    let launch = StreamLaunch {
        event_host: node_id,
        app_name: app_name.clone().or_else(|| Some("Desktop".to_string())),
        moonlight: &moonlight,
        cfg_state: &cfg_state,
        tracker: &tracker,
        report,
    };
    let mut failed_media_ip = None::<String>;
    let mut retry = streaming::StreamRetryState::default();
    loop {
        let find_host = || async {
            let prepare = async {
                let peer = authorize_stream_peer(app, &peer_state.inner, node_id, StreamPeerProbe::Recover, failed_media_ip.as_deref(), |_, _| {}).await?;
                peer.ensure_engine_ready().await?;
                Ok(peer.into_stream_host())
            };
            match prepare.await {
                Ok(host) => Ok(Some(host)),
                Err(StreamPeerError::Unreachable(_)) => Ok(None),
                Err(StreamPeerError::Rejected(message)) => Err(message),
            }
        };
        match launch.run(&peer.into_stream_host(), &mut cancel_rx, &mut retry, find_host).await {
            Err(StreamLaunchError::VideoPathFailed(ip)) if failed_media_ip.is_none() => {
                on_stage("route_fallback", "当前连接未收到视频，正在尝试备用连接…");
                failed_media_ip = Some(ip);
                peer = prepare_stream_peer(app, &peer_state.inner, node_id, &mut cancel_rx, failed_media_ip.as_deref(), &on_stage).await?;
                can_repair_pairing = true;
            }
            Err(StreamLaunchError::PairingRequired) if can_repair_pairing => {
                peer = prepare_stream_peer(app, &peer_state.inner, node_id, &mut cancel_rx, failed_media_ip.as_deref(), &on_stage).await?;
                publish_apps(pair_peer_with_retry(&peer, &moonlight, Some(&mut cancel_rx), &on_stage).await?);
                can_repair_pairing = false;
            }
            result => return result.map_err(Into::into),
        }
    }
}

#[tauri::command]
pub async fn connect_peer_stream(
    app: AppHandle,
    node_id: String,
    app_name: Option<String>,
    attempt_id: Option<u32>,
) -> Result<bool, String> {
    connect_peer_stream_for_app(&app, &node_id, app_name, attempt_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_endpoint_is_distinct_from_authenticated_routes() {
        use axum::http::Method;
        assert!(discovery_request(&Method::GET, "/peer/v1/info"));
        for path in [
            "/peer/v1/config/shared",
            "/peer/v1/config/sync",
            "/peer/v1/trust/request",
            "/peer/v1/trust/status/example",
            "/peer/v1/ping",
            "/peer/v1/stream/prepare-pair",
            "/peer/v1/stream/submit-pin",
        ] {
            assert!(!discovery_request(&Method::GET, path));
            assert!(!discovery_request(&Method::POST, path));
        }
    }

    #[test]
    fn generates_four_digit_numeric_pin() {
        for _ in 0..20 {
            let pin = generate_four_digit_pin();
            assert_eq!(pin.len(), 4);
            assert!(pin.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn stream_access_requires_mutual_trust_and_host_ready() {
        assert!(!stream_access(false, true, true).0);
        assert!(!stream_access(true, false, true).0);
        assert!(!stream_access(true, true, false).0);
        assert!(stream_access(true, true, true).0);
    }

    #[test]
    fn tailnet_peers_survive_one_missed_probe_and_remember_only_current_members() {
        let ip = Ipv4Addr::new(100, 64, 0, 2);
        let mut discovery = TailnetDiscovery {
            status: tailscale::Status::Connected { ip: Ipv4Addr::new(100, 64, 0, 1), ipv6: None },
            network: tailscale::Network {
                local_ips: vec![Ipv4Addr::new(100, 64, 0, 1)],
                local_ipv6: None,
                peers: BTreeMap::from([(ip, Connection::TailscaleRelay)]),
            },
            devices: BTreeMap::new(),
        };
        let peer = TrustedPeer {
            node_id: "ramas".into(),
            device_name: "Ramas".into(),
            last_ip: ip.to_string(),
            last_port: DEFAULT_PEER_PORT,
            mac: None,
            cert_fingerprint: "pinned-peer-cert".into(),
            outbound_token: "outbound".into(),
            inbound_token: "inbound".into(),
            trusted_at: 0,
            last_synced_at: None,
            stream_only: true,
        };
        let device = TailnetPeer {
            device: DiscoveredPeer {
                node_id: peer.node_id.clone(),
                device_name: peer.device_name.clone(),
                ip: peer.last_ip.clone(),
                port: peer.last_port,
                mac: None,
                host_enabled: true,
                version: "0.1.9".into(),
                shared_rev: 0,
                shared_updated_at: 0,
                last_seen: 0,
            },
            fingerprint: peer.cert_fingerprint.clone(),
            connection: Connection::TailscaleRelay,
            missed_probe: false,
        };
        discovery.replace_devices(BTreeMap::from([(peer.node_id.clone(), device)]));
        discovery.replace_devices(BTreeMap::new());
        assert!(discovery.trusted_device(&peer).is_some());
        discovery.replace_devices(BTreeMap::new());
        assert!(discovery.trusted_device(&peer).is_none());
        assert_eq!(discovery.trusted_endpoint(&peer), Some((ip.to_string(), DEFAULT_PEER_PORT)));
        discovery.network.peers.remove(&ip);
        assert!(discovery.trusted_endpoint(&peer).is_none());
    }

    #[tokio::test]
    async fn verified_lan_denial_does_not_start_a_tailscale_probe() {
        let started = AtomicBool::new(false);
        let reply = race_stream_routes(std::future::ready(Ok(StreamPeerReply::Revoked)), || {
            started.store(true, Ordering::Relaxed);
            std::future::ready(Err(StreamPeerError::Unreachable("unused".into())))
        }).await.unwrap();
        assert!(matches!(reply, StreamPeerReply::Revoked));
        assert!(!started.load(Ordering::Relaxed));
    }

    #[test]
    fn failed_media_route_is_excluded_even_when_it_would_win_the_probe() {
        let lan = ("192.168.1.20".to_string(), DEFAULT_PEER_PORT);
        let tail = ("100.64.0.20".to_string(), DEFAULT_PEER_PORT);
        assert_eq!(
            choose_stream_endpoints(lan.clone(), Some(tail.clone()), Some(&lan.0)),
            Some((tail.clone(), None)),
        );
        assert_eq!(
            choose_stream_endpoints(lan.clone(), Some(tail.clone()), Some(&tail.0)),
            Some((lan.clone(), None)),
        );
        assert_eq!(choose_stream_endpoints(lan.clone(), None, Some(&lan.0)), None);
    }

    #[tokio::test]
    async fn authenticated_alternate_route_wins_while_lan_is_still_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let server_id = PeerIdentity::load_or_create(&dir.path().join("server.json"), "node-b").unwrap();
        let client_id = PeerIdentity::load_or_create(&dir.path().join("client.json"), "node-a").unwrap();
        let expected_client = client_id.fingerprint().to_owned();
        let router = |delay| {
            let expected_client = expected_client.clone();
            Router::new().route("/peer/v1/ping", get(move |Extension(conn): Extension<PeerConnInfo>, headers: axum::http::HeaderMap| {
                let authenticated = conn.cert_fingerprint.as_deref() == Some(expected_client.as_str())
                    && headers.get(header::AUTHORIZATION).is_some_and(|value| value == "Bearer race-test");
                async move {
                    if !authenticated {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    tokio::time::sleep(delay).await;
                    Json(serde_json::json!({ "host_enabled": true, "managed_engine_running": true })).into_response()
                }
            }))
        };
        let lan = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let tail = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let lan_port = lan.local_addr().unwrap().port();
        let tail_port = tail.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(server_id.server_config().unwrap());
        let lan_task = tokio::spawn(serve_tls_router(lan, acceptor.clone(), router(Duration::from_secs(3))));
        let tail_task = tokio::spawn(serve_tls_router(tail, acceptor, router(Duration::ZERO)));
        let peer = TrustedPeer {
            node_id: "node-b".into(),
            device_name: "Test host".into(),
            last_ip: "127.0.0.1".into(),
            last_port: lan_port,
            mac: None,
            cert_fingerprint: server_id.fingerprint().into(),
            outbound_token: "race-test".into(),
            inbound_token: "unused".into(),
            trusted_at: 0,
            last_synced_at: None,
            stream_only: true,
        };
        let client = client_id.build_pinned_client(&peer.cert_fingerprint, Duration::from_secs(20)).unwrap();
        let reply = tokio::time::timeout(Duration::from_millis(1250), race_stream_routes(
            probe_stream_endpoint(&client, &peer, "127.0.0.1", lan_port, StreamPeerProbe::LanBeforeTailscale),
            || probe_stream_endpoint(&client, &peer, "127.0.0.1", tail_port, StreamPeerProbe::Connect),
        )).await;
        lan_task.abort();
        tail_task.abort();
        let StreamPeerReply::Status(status) = reply.unwrap().unwrap() else {
            panic!("The alternate route did not authenticate");
        };
        assert_eq!(status.base, format!("https://127.0.0.1:{tail_port}/peer/v1"));
        assert!(status.host_enabled && status.engine_was_running);
    }

    #[tokio::test]
    async fn recovery_accepts_a_slow_authenticated_tailscale_response() {
        let dir = tempfile::tempdir().unwrap();
        let server_id = PeerIdentity::load_or_create(&dir.path().join("server.json"), "node-b").unwrap();
        let client_id = PeerIdentity::load_or_create(&dir.path().join("client.json"), "node-a").unwrap();
        let expected_client = client_id.fingerprint().to_owned();
        let router = Router::new().route("/peer/v1/ping", get(move |Extension(conn): Extension<PeerConnInfo>, headers: axum::http::HeaderMap| {
            let authenticated = conn.cert_fingerprint.as_deref() == Some(expected_client.as_str())
                && headers.get(axum::http::header::AUTHORIZATION).is_some_and(|value| value == "Bearer recovery-test");
            async move {
                if !authenticated {
                    return StatusCode::UNAUTHORIZED;
                }
                tokio::time::sleep(Duration::from_millis(2_200)).await;
                StatusCode::OK
            }
        }));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(server_id.server_config().unwrap());
        let task = tokio::spawn(serve_tls_router(listener, acceptor, router));
        let client = client_id.build_pinned_client(server_id.fingerprint(), Duration::from_secs(20)).unwrap();
        let request = client.get(format!("https://127.0.0.1:{port}/peer/v1/ping"))
            .bearer_auth("recovery-test");
        let result = ping_stream_peer(request, StreamPeerProbe::Recover.timeout(true), true).await;
        task.abort();
        assert_eq!(result.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn mtls_server_pins_and_authenticates_peer_identities() {
        let dir = tempfile::tempdir().unwrap();
        let server_id = PeerIdentity::load_or_create(&dir.path().join("server.json"), "node-b").unwrap();
        let client_id = PeerIdentity::load_or_create(&dir.path().join("client.json"), "node-a").unwrap();
        let rogue_id = PeerIdentity::load_or_create(&dir.path().join("rogue.json"), "node-c").unwrap();

        let expected_client_fp = client_id.fingerprint().to_string();
        let router = Router::new()
            .route(
                "/peer/v1/ping",
                get(move |Extension(conn): Extension<PeerConnInfo>| {
                    let expected = expected_client_fp.clone();
                    async move {
                        if conn.cert_fingerprint.as_deref() == Some(expected.as_str()) {
                            StatusCode::OK
                        } else {
                            StatusCode::UNAUTHORIZED
                        }
                    }
                }),
            )
            .layer(middleware::from_fn(peer_network_guard));

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(server_id.server_config().unwrap());
        let server_task = tokio::spawn(serve_tls_router(listener, acceptor, router));

        let url = format!("https://127.0.0.1:{port}/peer/v1/ping");

        // 1. TOFU client captures server fingerprint and presents client cert
        let (tofu_client, captured) = client_id.build_tofu_client(Duration::from_secs(5)).unwrap();
        let resp = tofu_client.get(&url).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let captured_fp = captured.lock().unwrap().clone().unwrap();
        assert_eq!(captured_fp, server_id.fingerprint());

        // 2. Pinned client succeeds with matching server fingerprint
        let pinned_client = client_id
            .build_pinned_client(&captured_fp, Duration::from_secs(5))
            .unwrap();
        let resp = pinned_client.get(&url).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // 3. Untrusted client cert is rejected with 401
        let rogue_client = rogue_id
            .build_pinned_client(&captured_fp, Duration::from_secs(5))
            .unwrap();
        let resp = rogue_client.get(&url).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 4. Wrong pinned server fingerprint fails TLS handshake
        let wrong_pin = client_id
            .build_pinned_client(&"0".repeat(64), Duration::from_secs(5))
            .unwrap();
        assert!(wrong_pin.get(&url).send().await.is_err());

        server_task.abort();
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
            media_scrape_results: None,
            media_watch_progress: HashMap::new(),
        };
        let remote_empty = SharedConfigEnvelope {
            rev: 0,
            updated_at: 0,
            source_node_id: "node-b".into(),
            device_name: "Device B".into(),
            shared: SharedConfig::default(),
            media_manual_matches: HashMap::new(),
            media_scrape_results: None,
            media_watch_progress: HashMap::new(),
        };
        assert_eq!(compare_envelopes(&remote_empty, &local), EnvelopeOrdering::LocalNewer);
        assert_eq!(compare_envelopes(&local, &remote_empty), EnvelopeOrdering::RemoteNewer);
    }

    #[tokio::test]
    async fn two_node_mtls_trust_and_bearer_auth_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let node_a_id = PeerIdentity::load_or_create(&dir.path().join("id_a.json"), "node-a").unwrap();
        let node_b_id = PeerIdentity::load_or_create(&dir.path().join("id_b.json"), "node-b").unwrap();
        let rogue_id = PeerIdentity::load_or_create(&dir.path().join("id_r.json"), "node-r").unwrap();

        let store_b = PeerStore {
            node_id: "node-b".into(),
            device_name: "Node B".into(),
            trusted_peers: vec![TrustedPeer {
                node_id: "node-a".into(),
                device_name: "Node A".into(),
                last_ip: "127.0.0.1".into(),
                last_port: 47890,
                mac: None,
                cert_fingerprint: node_a_id.fingerprint().to_string(),
                outbound_token: "tok-a-in".into(),
                inbound_token: "tok-b-in".into(),
                trusted_at: now_unix(),
                last_synced_at: None,
                stream_only: false,
            }],
        };

        let inner_b = Arc::new(PeerInner {
            store_path: dir.path().join("store_b.json"),
            store: Mutex::new(store_b),
            identity: node_b_id.clone(),
            discovered: Mutex::new(BTreeMap::new()),
            tailnet: Mutex::new(TailnetDiscovery::default()),
            tailnet_refresh: Notify::new(),
            fullname_to_node: Mutex::new(HashMap::new()),
            inbound_trust: Mutex::new(HashMap::new()),
            revoked_peers: Mutex::new(std::collections::HashSet::new()),
            mdns: Mutex::new(None),
            control_port: Mutex::new(0),
            lan_ip: Mutex::new(None),
            mac_address: Mutex::new(None),
            last_auto_sync: Mutex::new(HashMap::new()),
            nvstream_hosts: Mutex::new(BTreeMap::new()),
            nvstream_fullname_to_ips: Mutex::new(HashMap::new()),
            nvstream_browsing: AtomicBool::new(false),
        });

        let router_inner = inner_b.clone();
        let router = Router::new()
            .route(
                "/peer/v1/ping",
                get(move |Extension(conn): Extension<PeerConnInfo>, headers: axum::http::HeaderMap| {
                    let inner = router_inner.clone();
                    async move {
                        if authenticate_trusted_peer(&inner, &conn, &headers).is_some() {
                            StatusCode::OK
                        } else {
                            StatusCode::UNAUTHORIZED
                        }
                    }
                }),
            )
            .layer(middleware::from_fn(peer_network_guard));

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = TlsAcceptor::from(node_b_id.server_config().unwrap());
        let server_task = tokio::spawn(serve_tls_router(listener, acceptor, router));

        let url = format!("https://127.0.0.1:{port}/peer/v1/ping");
        let (tofu_a, captured) = node_a_id.build_tofu_client(Duration::from_secs(5)).unwrap();
        let resp = tofu_a
            .get(&url)
            .header(header::AUTHORIZATION, "Bearer tok-b-in")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let fp_b = captured.lock().unwrap().clone().unwrap();
        assert_eq!(fp_b, node_b_id.fingerprint());

        let pinned_a = node_a_id.build_pinned_client(&fp_b, Duration::from_secs(5)).unwrap();
        // Valid cert + valid bearer token -> 200 OK
        assert_eq!(
            pinned_a
                .get(&url)
                .header(header::AUTHORIZATION, "Bearer tok-b-in")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        // Valid cert + wrong bearer token -> 401
        assert_eq!(
            pinned_a
                .get(&url)
                .header(header::AUTHORIZATION, "Bearer wrong-token")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        // Rogue cert + valid bearer token -> 401
        let rogue_client = rogue_id.build_pinned_client(&fp_b, Duration::from_secs(5)).unwrap();
        assert_eq!(
            rogue_client
                .get(&url)
                .header(header::AUTHORIZATION, "Bearer tok-b-in")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );

        server_task.abort();
    }

    #[test]
    fn directional_stream_access_blocks_untrusted_offline_or_host_disabled() {
        assert!(!stream_access(false, true, true).0);
        assert!(!stream_access(true, false, true).0);
        assert!(!stream_access(true, true, false).0);
        assert!(stream_access(true, true, true).0);

        let dir = tempfile::tempdir().unwrap();
        let id = PeerIdentity::load_or_create(&dir.path().join("id.json"), "node-a").unwrap();
        let inner = PeerInner {
            store_path: dir.path().join("store.json"),
            store: Mutex::new(PeerStore {
                node_id: "node-a".into(),
                device_name: "Node A".into(),
                trusted_peers: Vec::new(),
            }),
            identity: id,
            discovered: Mutex::new(BTreeMap::new()),
            tailnet: Mutex::new(TailnetDiscovery::default()),
            tailnet_refresh: Notify::new(),
            fullname_to_node: Mutex::new(HashMap::new()),
            inbound_trust: Mutex::new(HashMap::new()),
            revoked_peers: Mutex::new(std::collections::HashSet::new()),
            mdns: Mutex::new(None),
            control_port: Mutex::new(0),
            lan_ip: Mutex::new(None),
            mac_address: Mutex::new(None),
            last_auto_sync: Mutex::new(HashMap::new()),
            nvstream_hosts: Mutex::new(BTreeMap::new()),
            nvstream_fullname_to_ips: Mutex::new(HashMap::new()),
            nvstream_browsing: AtomicBool::new(false),
        };
        assert!(resolve_trusted_peer_endpoint(&inner, "unknown-node").is_err());
    }

    #[test]
    fn revoked_peer_blocks_stream_authorized_in_list_views() {
        let dir = tempfile::tempdir().unwrap();
        let id = PeerIdentity::load_or_create(&dir.path().join("id.json"), "node-a").unwrap();
        let mut discovered_map = BTreeMap::new();
        discovered_map.insert(
            "node-b".to_string(),
            DiscoveredPeer {
                node_id: "node-b".into(),
                device_name: "Node B".into(),
                ip: "192.168.1.20".into(),
                port: 47890,
                mac: None,
                host_enabled: true,
                version: "0.1.9".into(),
                shared_rev: 1,
                shared_updated_at: 1,
                last_seen: 1,
            },
        );
        let state = PeerState {
            inner: Arc::new(PeerInner {
                store_path: dir.path().join("store.json"),
                identity: id,
                store: Mutex::new(PeerStore {
                    node_id: "node-a".into(),
                    device_name: "Node A".into(),
                    trusted_peers: vec![TrustedPeer {
                        node_id: "node-b".into(),
                        device_name: "Node B".into(),
                        last_ip: "192.168.1.20".into(),
                        last_port: 47890,
                        mac: None,
                        cert_fingerprint: "fp-b".into(),
                        outbound_token: "tok-out".into(),
                        inbound_token: "tok-in".into(),
                        trusted_at: 1,
                        last_synced_at: None,
                stream_only: false,
                    }],
                }),
                discovered: Mutex::new(discovered_map),
                tailnet: Mutex::new(TailnetDiscovery::default()),
                tailnet_refresh: Notify::new(),
                fullname_to_node: Mutex::new(HashMap::new()),
                inbound_trust: Mutex::new(HashMap::new()),
                revoked_peers: Mutex::new(std::collections::HashSet::from(["node-b".to_string()])),
                last_auto_sync: Mutex::new(HashMap::new()),
                control_port: Mutex::new(0),
                lan_ip: Mutex::new(None),
                mac_address: Mutex::new(None),
                mdns: Mutex::new(None),
                nvstream_hosts: Mutex::new(BTreeMap::new()),
                nvstream_fullname_to_ips: Mutex::new(HashMap::new()),
                nvstream_browsing: AtomicBool::new(false),
            }),
        };
        let views = state.list_views();
        assert_eq!(views.len(), 1);
        assert!(!views[0].stream_authorized);
        assert_eq!(views[0].stream_block_reason, "对方已拒绝互信访问");
    }

    #[test]
    fn formats_peer_connection_errors_into_actionable_chinese() {
        let cert_err = format_peer_connect_error("书房主机", "peer TLS certificate fingerprint mismatch");
        assert!(cert_err.contains("书房主机"));
        assert!(cert_err.contains("解除互信"));

        let timeout_err = format_peer_connect_error("书房主机", "operation timed out");
        assert!(timeout_err.contains("超时"));

        let conn_err = format_peer_connect_error("书房主机", "tcp connect error: connection refused");
        assert!(conn_err.contains("无法连接"));
    }

    #[test]
    fn preparing_trust_request_is_not_expired_by_pending_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let id = PeerIdentity::load_or_create(&dir.path().join("id.json"), "node-a").unwrap();
        let mut inbound = HashMap::new();
        inbound.insert(
            "req-1".to_string(),
            InboundTrustEntry {
                request: PendingTrustRequest {
                    request_id: "req-1".into(),
                    from_node_id: "node-b".into(),
                    from_device_name: "TV".into(),
                    from_ip: "192.168.1.9".into(),
                    from_port: 47890,
                    from_mac: None,
                    code: String::new(),
                    created_at: now_unix() - TRUST_REQUEST_TTL_SECS - 30,
                    stream_only: true,
                },
                offered_token: "tok".into(),
                offered_cert_fingerprint: "fp".into(),
                decision: TrustDecision::Preparing,
            },
        );
        let state = PeerState {
            inner: Arc::new(PeerInner {
                store_path: dir.path().join("store.json"),
                identity: id,
                store: Mutex::new(PeerStore {
                    node_id: "node-a".into(),
                    device_name: "Host".into(),
                    trusted_peers: Vec::new(),
                }),
                discovered: Mutex::new(BTreeMap::new()),
                tailnet: Mutex::new(TailnetDiscovery::default()),
                tailnet_refresh: Notify::new(),
                fullname_to_node: Mutex::new(HashMap::new()),
                inbound_trust: Mutex::new(inbound),
                revoked_peers: Mutex::new(HashSet::new()),
                last_auto_sync: Mutex::new(HashMap::new()),
                control_port: Mutex::new(0),
                lan_ip: Mutex::new(None),
                mac_address: Mutex::new(None),
                mdns: Mutex::new(None),
                nvstream_hosts: Mutex::new(BTreeMap::new()),
                nvstream_fullname_to_ips: Mutex::new(HashMap::new()),
                nvstream_browsing: AtomicBool::new(false),
            }),
        };
        assert!(state.pending_requests().is_empty());
        assert!(state.inner.inbound_trust.lock().unwrap().contains_key("req-1"));
    }
}
