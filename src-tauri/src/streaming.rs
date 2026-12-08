use crate::config::{app_data_dir, ConfigState, StreamingQuality};
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use crate::tailscale::{self, Connection};
use futures_util::future::select_ok;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::future::Future;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

pub struct StreamSession(pub(crate) tokio::sync::Mutex<()>, watch::Sender<u64>);

impl Default for StreamSession {
    fn default() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self(tokio::sync::Mutex::new(()), tx)
    }
}

impl StreamSession {
    pub fn cancel(&self) {
        self.1.send_modify(|gen| *gen = gen.wrapping_add(1));
    }

    pub(crate) fn subscribe_cancel(&self) -> watch::Receiver<u64> {
        let mut rx = self.1.subscribe();
        rx.borrow_and_update();
        rx
    }
}

#[tauri::command]
pub fn cancel_stream_attempt(session: State<'_, StreamSession>) {
    session.cancel();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredHost {
    pub name: String,
    pub ip: String,
}

#[derive(Clone, Serialize, serde::Deserialize)]
pub struct StreamStatusEvent {
    pub attempt_id: Option<u32>,
    pub host: String,
    pub app_name: Option<String>,
    pub stage: String,
    pub message: String,
    /// Moonlight created its stream window. This is not a first-frame signal.
    pub window_ready: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct StreamReport<'a> {
    pub app: &'a AppHandle,
    pub attempt_id: Option<u32>,
}

impl StreamReport<'_> {
    pub(crate) fn emit(self, host: &str, app_name: &Option<String>, stage: &str, message: impl Into<String>, window_ready: bool) {
        let _ = self.app.emit("stream:status", StreamStatusEvent {
            attempt_id: self.attempt_id,
            host: host.to_string(), app_name: app_name.clone(), stage: stage.to_string(),
            message: message.into(), window_ready,
        });
    }
}

#[tauri::command]
pub async fn discover_streaming_hosts(
    peer_state: State<'_, crate::peer::PeerState>,
) -> Result<Vec<DiscoveredHost>, String> {
    if peer_state.is_nvstream_browsing() {
        return Ok(peer_state.discovered_streaming_hosts());
    }
    discover_streaming_hosts_oneshot().await
}

async fn discover_streaming_hosts_oneshot() -> Result<Vec<DiscoveredHost>, String> {
    const SERVICE: &str = "_nvstream._tcp.local.";
    let local_addresses: HashSet<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| interface.ip())
        .collect();
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    let result = async {
        let receiver = daemon.browse(SERVICE).map_err(|e| e.to_string())?;
        let mut hosts = BTreeMap::new();
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            while let Ok(event) = receiver.recv_async().await {
                if let ServiceEvent::ServiceResolved(service) = event {
                    let name = service
                        .fullname
                        .strip_suffix(SERVICE)
                        .unwrap_or(&service.fullname)
                        .trim_end_matches('.');
                    for ip in service.get_addresses_v4() {
                        if !ip.is_loopback() && !local_addresses.contains(&IpAddr::V4(ip)) {
                            hosts.insert(
                                ip,
                                DiscoveredHost {
                                    name: name.into(),
                                    ip: ip.to_string(),
                                },
                            );
                        }
                    }
                }
            }
        })
        .await;
        Ok(hosts.into_values().collect())
    }
    .await;
    let _ = daemon.shutdown();
    result
}

pub(crate) struct MoonlightClient {
    executable: String,
    profile: Option<PathBuf>,
}

impl MoonlightClient {
    pub(crate) fn new(cfg: &ConfigState, node_id: Option<&str>) -> Result<Self, String> {
        let executable = crate::tools_manager::resolve_moonlight_exe(cfg)?;
        let profile = if let Some(node_id) = node_id {
            let device_id = uuid::Uuid::parse_str(node_id)
                .map_err(|_| "串流主机的设备标识无效".to_string())?;
            let directory = app_data_dir().join("moonlight").join(device_id.to_string());
            prepare_moonlight_profile(&directory)
                .map_err(|e| format!("无法准备 Moonlight 设备配对目录：{e}"))?;
            Some(directory)
        } else {
            None
        };
        Ok(Self { executable, profile })
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        // Moonlight 6.2.0 selects portable settings from the working directory.
        if let Some(profile) = &self.profile {
            command.current_dir(profile);
        }
        command
    }

    pub(crate) fn has_saved_pairing(&self, host: &str) -> bool {
        self.profile.as_ref()
            .and_then(|profile| fs::read_to_string(moonlight_settings_path(profile)).ok())
            .is_some_and(|settings| moonlight_saved_pairing(&settings, host))
    }

    fn command_for_route(
        &self,
        host: &str,
        english_diagnostics: bool,
    ) -> Result<(Command, Option<tempfile::TempDir>), String> {
        let mut command = self.command();
        let result = (|| {
            let Some(profile) = &self.profile else { return Ok(None) };
            let settings = fs::read_to_string(moonlight_settings_path(profile))?;
            let settings = match moonlight_settings_for_route(&settings, host, true)? {
                Some(settings) => settings,
                None if english_diagnostics => settings,
                None => return Ok(None),
            };
            let settings = if english_diagnostics {
                moonlight_cli_diagnostics_settings(&settings)
            } else {
                settings
            };
            let route = tempfile::tempdir_in(profile)?;
            prepare_moonlight_profile(route.path())?;
            fs::write(moonlight_settings_path(route.path()), settings)?;
            command.current_dir(route.path());
            Ok::<_, io::Error>(Some(route))
        })().map_err(|error| format!("无法为 Moonlight 准备串流地址：{error}"))?;
        Ok((command, result))
    }

    pub(crate) fn set_pairing_route(&self, host: &str) -> Result<(), String> {
        (|| {
            let Some(profile) = &self.profile else { return Ok(()) };
            let path = moonlight_settings_path(profile);
            let settings = fs::read_to_string(&path)?;
            if let Some(settings) = moonlight_settings_for_route(&settings, host, false)? {
                let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
                temporary.write_all(settings.as_bytes())?;
                temporary.as_file().sync_all()?;
                temporary.persist(&path).map_err(|error| error.error)?;
            }
            Ok::<_, io::Error>(())
        })().map_err(|error| format!("无法更新 Moonlight 配对地址：{error}"))
    }
}

fn moonlight_settings_path(profile: &std::path::Path) -> PathBuf {
    profile.join("Moonlight Game Streaming Project").join("Moonlight.ini")
}

fn moonlight_cli_diagnostics_settings(settings: &str) -> String {
    // Moonlight 6.2.0 stores LANG_EN as 1. Only automate the CLI in English
    // because its translated "unpaired" text is the only pairing signal.
    let mut result = String::with_capacity(settings.len() + 22);
    let mut in_general = false;
    let mut found_general = false;
    for line in settings.lines() {
        if line.trim_start().starts_with('[') {
            in_general = line.trim() == "[General]";
        }
        if in_general && line.trim_start().starts_with("language=") {
            continue;
        }
        result.push_str(line);
        result.push('\n');
        if line.trim() == "[General]" {
            found_general = true;
            result.push_str("language=1\n");
        }
    }
    if !found_general {
        result.insert_str(0, "[General]\nlanguage=1\n");
    }
    result
}

fn moonlight_host_array(lines: &[&str]) -> Option<(std::ops::Range<usize>, usize)> {
    let hosts = |section: &str| {
        let start = lines.iter().position(|line| line.trim() == section)? + 1;
        let end = lines[start..].iter().position(|line| line.trim_start().starts_with('['))
            .map_or(lines.len(), |count| start + count);
        let block = &lines[start..end];
        let size = block.iter().find_map(|line| line.trim().strip_prefix("size=")?.parse::<usize>().ok())?;
        (size > 0).then_some((start..end, size))
    };
    // QSettings reads a non-empty backup before the primary array.
    hosts("[hostsbackup]").or_else(|| hosts("[hosts]"))
}

fn moonlight_host_entries<'a>(
    block: &[&'a str],
    size: usize,
    host: &str,
) -> BTreeMap<&'a str, (bool, bool)> {
    let mut saved_hosts = BTreeMap::<&str, (bool, bool)>::new();
    for line in block {
        let Some((key, value)) = line.trim().split_once('=') else { continue };
        let Some((index, field)) = key.split_once('\\') else { continue };
        if !index.parse::<usize>().is_ok_and(|index| (1..=size).contains(&index)) {
            continue;
        }
        match field {
            "manualaddress" | "localaddress" | "remoteaddress" | "ipv6address"
                if value.trim_matches('"') == host => saved_hosts.entry(index).or_default().0 = true,
            "srvcert" if value.contains("-----BEGIN CERTIFICATE-----") => {
                saved_hosts.entry(index).or_default().1 = true;
            }
            _ => {}
        }
    }
    saved_hosts
}

fn moonlight_settings_for_route(settings: &str, host: &str, isolate_host: bool) -> io::Result<Option<String>> {
    if host.parse::<IpAddr>().is_err() {
        return Ok(None);
    }
    let lines: Vec<&str> = settings.lines().collect();
    let Some((range, size)) = moonlight_host_array(&lines) else { return Ok(None) };
    let block = &lines[range.clone()];
    let saved_hosts = moonlight_host_entries(block, size, host);
    let paired: Vec<_> = saved_hosts.into_iter().filter(|(_, (_, certificate))| *certificate).collect();
    let selected = match paired.as_slice() {
        [] => return Ok(None),
        [(index, _)] => *index,
        _ => {
            let mut matches = paired.iter().filter(|(_, (address, _))| *address);
            match (matches.next(), matches.next()) {
                (Some((index, _)), None) => *index,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "多个已配对主机使用同一串流配置")),
            }
        }
    };
    let is_route_field = |field: &str| matches!(field,
        "manualaddress" | "localaddress" | "remoteaddress" | "ipv6address"
        | "manualport" | "localport" | "remoteport" | "ipv6port"
    );
    let is_selected_route = |line: &&str| {
        line.trim().split_once('\\').is_some_and(|(index, entry)| {
            index == selected && entry.split_once('=').is_some_and(|(field, _)| is_route_field(field))
        })
    };
    if !isolate_host {
        let mut updated = lines[..range.start].join("\n");
        updated.push('\n');
        for line in block.iter().filter(|line| !is_selected_route(line)) {
            updated.push_str(line);
            updated.push('\n');
        }
        updated.push_str(&format!("{selected}\\manualaddress={host}\n{selected}\\manualport=47989\n"));
        updated.push_str(&lines[range.end..].join("\n"));
        return Ok(Some(updated));
    }

    let mut result = String::new();
    let mut old_hosts = false;
    for line in lines.iter().copied() {
        if line.trim_start().starts_with('[') {
            old_hosts = matches!(line.trim(), "[hosts]" | "[hostsbackup]");
        }
        if !old_hosts {
            result.push_str(line);
            result.push('\n');
        }
    }
    result.push_str("\n[hosts]\nsize=1\n");
    for line in block {
        let Some((index, entry)) = line.trim().split_once('\\') else { continue };
        let Some((field, _)) = entry.split_once('=') else { continue };
        if index == selected && !is_route_field(field) {
            result.push_str("1\\");
            result.push_str(entry);
            result.push('\n');
        }
    }
    result.push_str(&format!("1\\manualaddress={host}\n1\\manualport=47989\n"));
    Ok(Some(result))
}

fn moonlight_saved_pairing(settings: &str, host: &str) -> bool {
    let lines: Vec<&str> = settings.lines().collect();
    let Some((range, size)) = moonlight_host_array(&lines) else { return false };
    moonlight_host_entries(&lines[range], size, host)
        .into_values()
        .any(|(address, certificate)| address && certificate)
}

pub(crate) async fn close_moonlight_process(child: &mut tokio::process::Child, grace: Duration) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
        };

        unsafe extern "system" fn close_owned_window(window: HWND, pid: LPARAM) -> BOOL {
            let mut owner = 0;
            unsafe {
                GetWindowThreadProcessId(window, Some(&mut owner));
                if owner == pid.0 as u32 && IsWindowVisible(window).as_bool() {
                    let _ = PostMessageW(window, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            true.into()
        }

        unsafe {
            let _ = EnumWindows(Some(close_owned_window), LPARAM(pid as isize));
        }
        if matches!(
            tokio::time::timeout(grace, child.wait()).await,
            Ok(Ok(_))
        ) {
            return;
        }
    }
    let _ = child.kill().await;
}

fn prepare_moonlight_profile(directory: &std::path::Path) -> io::Result<()> {
    let settings = moonlight_settings_path(directory);
    fs::create_dir_all(settings.parent().unwrap())?;
    match fs::OpenOptions::new().write(true).create_new(true).open(settings) {
        // BigScreen already selected the address of the authenticated host.
        Ok(mut file) => file.write_all(b"[General]\nmdns=false\ndetectnetblocking=false\n")?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error),
    }
    fs::OpenOptions::new().create(true).write(true).truncate(false)
        .open(directory.join("portable.dat"))?;
    Ok(())
}

fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let cleaned: String = mac.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if cleaned.len() != 12 {
        return Err("MAC address must contain 12 hex digits".to_string());
    }
    let mut bytes = [0u8; 6];
    for i in 0..6 {
        bytes[i] = u8::from_str_radix(&cleaned[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("Invalid MAC hex: {e}"))?;
    }
    Ok(bytes)
}

fn build_magic_packet(mac_bytes: [u8; 6]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(102);
    packet.extend_from_slice(&[0xFF; 6]);
    for _ in 0..16 {
        packet.extend_from_slice(&mac_bytes);
    }
    packet
}

fn subnet_broadcast(ip: Ipv4Addr, netmask: Ipv4Addr) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) | !u32::from(netmask))
}

fn lan_broadcast_targets() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_private() && !v4.ip.is_loopback() && v4.prefixlen < 32 {
                    let bcast = v4
                        .broadcast
                        .unwrap_or_else(|| subnet_broadcast(v4.ip, v4.netmask));
                    if seen.insert((v4.ip, bcast)) {
                        targets.push((v4.ip, bcast));
                    }
                }
            }
        }
    }
    targets
}

#[tauri::command]
pub fn wake_on_lan(mac: String) -> Result<(), String> {
    let mac_bytes = parse_mac(&mac)?;
    let packet = build_magic_packet(mac_bytes);
    let mut sent_any = false;
    let mut last_err: Option<String> = None;

    for (local_ip, bcast_ip) in lan_broadcast_targets() {
        match UdpSocket::bind((local_ip, 0)) {
            Ok(socket) => {
                if let Err(e) = socket.set_broadcast(true) {
                    last_err = Some(e.to_string());
                    continue;
                }
                for port in [9u16, 7u16] {
                    match socket.send_to(&packet, (bcast_ip, port)) {
                        Ok(_) => sent_any = true,
                        Err(e) => last_err = Some(e.to_string()),
                    }
                }
            }
            Err(e) => last_err = Some(e.to_string()),
        }
    }

    match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        Ok(socket) => {
            if socket.set_broadcast(true).is_ok() {
                if socket.send_to(&packet, (Ipv4Addr::BROADCAST, 9)).is_ok() {
                    sent_any = true;
                }
            }
        }
        Err(e) => last_err = Some(e.to_string()),
    }

    if sent_any {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| "无法发送网络唤醒魔术包".into()))
    }
}

async fn probe_tcp_port(ip: &str, port: u16) -> Result<(), ()> {
    let addr = format!("{ip}:{port}");
    match tokio::time::timeout(
        Duration::from_millis(700),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    {
        Ok(Ok(_)) => Ok(()),
        _ => Err(()),
    }
}

pub(crate) async fn is_host_stream_reachable(ip: &str) -> bool {
    let probes = [47984u16, 47989, 47990]
        .into_iter()
        .map(|port| Box::pin(probe_tcp_port(ip, port)));
    select_ok(probes).await.is_ok()
}

pub(crate) async fn is_gamestream_listening(ip: &str) -> bool {
    probe_tcp_port(ip, 47989).await.is_ok()
}

#[tauri::command]
pub async fn check_host_online(ip: String) -> bool {
    is_host_stream_reachable(&ip).await
}

#[tauri::command]
pub async fn fetch_moonlight_apps(
    host: String,
    cfg_state: State<'_, ConfigState>,
    session: State<'_, StreamSession>,
) -> Result<Vec<String>, String> {
    let mut cancel_rx = session.subscribe_cancel();
    list_apps_cancelable(&MoonlightClient::new(&cfg_state, None)?, &host, Some(&mut cancel_rx)).await
}

pub(crate) async fn list_apps_cancelable(
    moonlight: &MoonlightClient,
    host: &str,
    cancel: Option<&mut watch::Receiver<u64>>,
) -> Result<Vec<String>, String> {
    let (mut command, _route_profile) = moonlight.command_for_route(host, true)?;
    command
        .args(["list", "--", host])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let child = command
        .spawn()
        .map_err(|e| format!("无法启动 Moonlight：{e}"))?;

    let output = match cancel {
        Some(rx) => {
            tokio::select! {
                res = tokio::time::timeout(Duration::from_secs(25), child.wait_with_output()) => {
                    res.map_err(|_| "获取串流应用超时".to_string())?
                        .map_err(|e| format!("无法启动 Moonlight：{e}"))?
                }
                _ = rx.changed() => {
                    return Err("已取消串流连接".into());
                }
            }
        }
        None => tokio::time::timeout(Duration::from_secs(25), child.wait_with_output())
            .await
            .map_err(|_| "获取串流应用超时".to_string())?
            .map_err(|e| format!("无法启动 Moonlight：{e}"))?,
    };

    let stdout = decode_moonlight_list_output(&output.stdout);
    let stderr = decode_moonlight_list_output(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "Moonlight list failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let apps: Vec<String> = stdout
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("Connecting") && !l.starts_with("Fetching"))
        .collect();
    Ok(apps)
}

fn decode_moonlight_list_output(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.into();
    }
    #[cfg(windows)]
    if let Some(text) = decode_windows_code_page(bytes, windows::Win32::Globalization::CP_ACP) {
        return text.into();
    }
    String::from_utf8_lossy(bytes)
}

#[cfg(windows)]
fn decode_windows_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    use windows::Win32::Globalization::{MultiByteToWideChar, MB_ERR_INVALID_CHARS};

    // Qt's qPrintable uses the active Windows code page for CLI messages.
    let length = unsafe { MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, None) };
    if length == 0 {
        return None;
    }
    let mut utf16 = vec![0; length as usize];
    let written = unsafe { MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, Some(&mut utf16)) };
    (written == length).then(|| String::from_utf16_lossy(&utf16))
}

#[tauri::command]
pub async fn pair_moonlight_host(
    _host: String,
    _pin: String,
    _cfg_state: State<'_, ConfigState>,
    _session: State<'_, StreamSession>,
) -> Result<(), String> {
    Err("BigScreen 内配对保持停用：当前上游没有可供本应用核验并持久绑定主机证书的免 PIN 授权接口。请先在 Moonlight 官方客户端完成配对。".into())
}

/// Let Moonlight show its own PIN and complete its native pairing flow.
#[tauri::command]
pub async fn open_moonlight_pairing(
    app: AppHandle,
    host: String,
    cfg_state: State<'_, ConfigState>,
    session: State<'_, StreamSession>,
) -> Result<Vec<String>, String> {
    let moonlight = MoonlightClient::new(&cfg_state, None)?;
    let _guard = session.0.try_lock().map_err(|_| "请先结束当前串流或配对")?;
    let mut cancel_rx = session.subscribe_cancel();
    let _gamepad_guard = StreamGamepadGuard::enter(Some(&app));
    let mut child = moonlight.command()
        .args(["pair", "--", &host])
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("无法打开 Moonlight 配对窗口：{e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = cancel_rx.changed() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("已取消配对".into());
            }
            _ = tokio::time::sleep_until(deadline) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("等待 Moonlight 配对超时。可以再次尝试配对。".into());
            }
        }
        let child_exited = child.try_wait().map_err(|e| e.to_string())?.is_some();
        match tokio::time::timeout_at(
            deadline,
            list_apps_cancelable(&moonlight, &host, Some(&mut cancel_rx)),
        )
        .await
        {
            Ok(Ok(apps)) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Ok(apps);
            }
            Ok(Err(e)) if e == "已取消串流连接" => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("已取消配对".into());
            }
            Ok(Err(_)) if !child_exited && child.try_wait().map_err(|e| e.to_string())?.is_none() => {}
            Ok(Err(_)) => return Err("Moonlight 配对窗口已关闭。可以再次尝试配对。".into()),
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err("等待 Moonlight 配对超时。可以再次尝试配对。".into());
            }
        }
    }
}

#[tauri::command]
pub async fn launch_moonlight_stream(
    app: AppHandle,
    host: String,
    app_name: Option<String>,
    attempt_id: Option<u32>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
    session: State<'_, StreamSession>,
) -> Result<bool, String> {
    launch_stream_session(&host, app_name, &cfg_state, &tracker, &session, StreamReport { app: &app, attempt_id }).await
}

fn parse_resolution(spec: &str) -> Option<(u32, u32)> {
    let lower = spec.trim().to_ascii_lowercase();
    match lower.as_str() {
        "" | "auto" => None,
        "4k" => Some((3840, 2160)),
        "1440p" | "2k" => Some((2560, 1440)),
        "1080p" => Some((1920, 1080)),
        _ => {
            let (w, h) = lower.split_once('x')?;
            let w: u32 = w.trim().parse().ok()?;
            let h: u32 = h.trim().parse().ok()?;
            if w >= 640 && h >= 480 {
                Some((w & !1, h & !1))
            } else {
                None
            }
        }
    }
}

fn recommended_bitrate_kbps(width: u32, height: u32, fps: u32) -> u32 {
    // LAN H.265/HEVC/AV1 target: ~25 Mbps at 1080p60, ~45 Mbps at 1440p60,
    // ~75 Mbps at 1440p120, ~80 Mbps at 4K60, ~120 Mbps at 4K120.
    let pixels_per_sec = (width as f64) * (height as f64) * (fps as f64);
    let baseline_1080p60 = 1920.0 * 1080.0 * 60.0;
    let ratio = (pixels_per_sec / baseline_1080p60).max(0.5);
    let kbps = (25_000.0 * ratio.powf(0.84)).round() as u32;
    let rounded = ((kbps + 2500) / 5000) * 5000;
    rounded.clamp(15_000, 150_000)
}

fn resolve_stream_params(
    quality: &StreamingQuality,
    detected: (u32, u32, u32),
    connection: Connection,
) -> (u32, u32, u32, u32) {
    let limits = match connection {
        Connection::TailscaleRelay => Some((1280, 720, 8_000)),
        Connection::Tailscale => Some((1920, 1080, 12_000)),
        Connection::Lan | Connection::TailscaleDirect => None,
    };
    let monitor_size = (
        detected.0.clamp(1280, 7680) & !1,
        detected.1.clamp(720, 4320) & !1,
    );
    let (width, height) = parse_resolution(&quality.resolution).unwrap_or_else(|| {
        limits.map_or(monitor_size, |(max_width, max_height, _)| {
            let (width, height) = monitor_size;
            let (max_width, max_height) = if width < height {
                (max_height, max_width)
            } else {
                (max_width, max_height)
            };
            let scale = (f64::from(max_width) / f64::from(width))
                .min(f64::from(max_height) / f64::from(height))
                .min(1.0);
            (
                ((f64::from(width) * scale) as u32 & !1).max(640),
                ((f64::from(height) * scale) as u32 & !1).max(480),
            )
        })
    });
    let fps = if quality.fps == 0 {
        let max_fps = if limits.is_some() { 60 } else { 240 };
        detected.2.clamp(30, max_fps)
    } else {
        quality.fps.clamp(30, 240)
    };
    let bitrate = if quality.bitrate_kbps == 0 {
        let recommended = recommended_bitrate_kbps(width, height, fps);
        limits.map_or(recommended, |(_, _, max_bitrate)| recommended.min(max_bitrate))
    } else {
        quality.bitrate_kbps.clamp(5_000, 150_000)
    };
    (width, height, fps, bitrate)
}

#[cfg(windows)]
fn detect_monitor_refresh_hz(device_name: Option<&str>) -> Option<u32> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };

    let wide: Option<Vec<u16>> = device_name
        .filter(|s| !s.is_empty())
        .map(|s| s.encode_utf16().chain(Some(0)).collect());
    let name_ptr = wide
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(name_ptr, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() };
    if ok && dm.dmDisplayFrequency >= 30 && dm.dmDisplayFrequency <= 480 {
        Some(dm.dmDisplayFrequency)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn detect_monitor_refresh_hz(_device_name: Option<&str>) -> Option<u32> {
    None
}

fn detect_client_display(app: Option<&AppHandle>) -> (u32, u32, u32) {
    let monitor = app.and_then(|handle| {
        handle
            .get_webview_window("main")
            .and_then(|win| win.current_monitor().ok().flatten())
            .or_else(|| handle.primary_monitor().ok().flatten())
    });
    if let Some(m) = monitor {
        let size = m.size();
        let w = (size.width).clamp(1280, 7680) & !1;
        let h = (size.height).clamp(720, 4320) & !1;
        let hz = detect_monitor_refresh_hz(m.name().map(|s| s.as_str()))
            .or_else(|| detect_monitor_refresh_hz(None))
            .unwrap_or(60)
            .clamp(30, 240);
        return (w, h, hz);
    }
    (1920, 1080, 60)
}

struct StreamGamepadGuard<'a> {
    app: Option<&'a AppHandle>,
}

impl<'a> StreamGamepadGuard<'a> {
    fn enter(app: Option<&'a AppHandle>) -> Self {
        if let Some(handle) = app {
            if let Ok(mut mode) = handle.state::<GamepadState>().mode.lock() {
                *mode = InputMode::PassThrough;
            }
        }
        Self { app }
    }
}

impl Drop for StreamGamepadGuard<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.app {
            if let Ok(mut mode) = handle.state::<GamepadState>().mode.lock() {
                *mode = InputMode::UiNav;
            }
            if let Some(main) = handle.get_webview_window("main") {
                let _ = main.show();
                let _ = main.set_focus();
            }
        }
    }
}

pub(crate) async fn launch_stream_session(
    host: &str,
    app_name: Option<String>,
    cfg_state: &ConfigState,
    tracker: &ProcessTracker,
    session: &StreamSession,
    report: StreamReport<'_>,
) -> Result<bool, String> {
    let _guard = session.0.try_lock().map_err(|_| {
        "已有串流或配对正在运行。请先返回 Moonlight 结束当前会话，再启动下一项。".to_string()
    })?;
    let mut cancel_rx = session.subscribe_cancel();
    let moonlight = MoonlightClient::new(cfg_state, None)?;
    let direct_host = || StreamHost { address: host.to_owned(), health: None };
    StreamLaunch {
        event_host: host,
        app_name,
        moonlight: &moonlight,
        cfg_state,
        tracker,
        report,
    }
    .run(&direct_host(), &mut cancel_rx, &mut StreamRetryState::default(), || async {
        Ok(is_gamestream_listening(host).await.then(direct_host))
    })
    .await.map_err(Into::into)
}

pub(crate) struct StreamLaunch<'a> {
    pub event_host: &'a str,
    pub app_name: Option<String>,
    pub moonlight: &'a MoonlightClient,
    pub cfg_state: &'a ConfigState,
    pub tracker: &'a ProcessTracker,
    pub report: StreamReport<'a>,
}

pub(crate) struct StreamHost {
    pub address: String,
    pub health: Option<StreamHostHealth>,
}

pub(crate) struct StreamHostHealth {
    pub client: reqwest::Client,
    pub ping_url: String,
    pub token: String,
    pub engine_was_running: bool,
    pub has_alternate_route: bool,
}

#[derive(Default)]
pub(crate) struct StreamRetryState {
    retried_startup: bool,
    recovered_stream: bool,
}

impl StreamHostHealth {
    async fn wait_for_stopped_engine(&self) {
        #[derive(Deserialize)]
        struct EngineStatus {
            managed_engine_running: Option<bool>,
        }

        let mut was_running = self.engine_was_running;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let response = self.client.get(&self.ping_url)
                .bearer_auth(&self.token)
                .timeout(Duration::from_secs(2))
                .send().await.and_then(|response| response.error_for_status());
            let Ok(response) = response else { continue };
            let Ok(status) = response.json::<EngineStatus>().await else { continue };
            match status.managed_engine_running {
                Some(false) if was_running => return,
                Some(true) => was_running = true,
                Some(false) => {}
                // Older peers can still be monitored via their GameStream socket.
                None => std::future::pending::<()>().await,
            }
        }
    }
}

enum StreamEnd {
    Closed(bool),
    HostLookupFailed,
    PairingRequired,
    VideoPathFailed,
    Interrupted(String),
}

pub(crate) enum StreamLaunchError {
    PairingRequired,
    VideoPathFailed(String),
    Failed(String),
}

impl From<String> for StreamLaunchError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<StreamLaunchError> for String {
    fn from(error: StreamLaunchError) -> Self {
        match error {
            StreamLaunchError::PairingRequired => "Moonlight 与主机的配对已失效，请重试".into(),
            StreamLaunchError::VideoPathFailed(_) => "Moonlight 未收到视频画面，请检查连接后重试".into(),
            StreamLaunchError::Failed(message) => message,
        }
    }
}

pub(crate) fn moonlight_requires_pairing(message: &str) -> bool {
    ["has not been paired", "未配对", "未配對"]
        .into_iter()
        .any(|text| message.contains(text))
}

fn moonlight_host_lookup_failed(line: &str, host: &str) -> bool {
    let Some((_, message)) = line.split_once(" - Qt Critical: ") else {
        return false;
    };
    ["Failed to connect to ", "无法连接到 ", "無法連線到 "]
        .into_iter()
        .any(|prefix| message.strip_prefix(prefix) == Some(host))
}

fn moonlight_network_termination(line: &str) -> Option<i32> {
    let (_, code) = line.split_once(" - SDL Error (0): Connection terminated: ")?;
    match code.trim().parse().ok()? {
        code @ (-1 | -100 | -101 | 10053 | 10054 | 10051 | 10060 | 10065) => Some(code),
        _ => None,
    }
}

fn moonlight_video_start_failed(code: i32) -> bool {
    // ML_ERROR_NO_VIDEO_TRAFFIC and ML_ERROR_NO_VIDEO_FRAME are reported before a full frame arrives.
    matches!(code, -100 | -101)
}

fn moonlight_media_failure_before_diagnostics(line: &str) -> bool {
    let Some((_, message)) = line.split_once(" - SDL Info (0): ") else { return false };
    matches!(message,
        "RTSP request timed out"
        | "RTSP OPTIONS request failed: 10060"
        | "Terminating connection due to lack of video traffic"
        | "Terminating connection due to lack of a successful video frame"
    )
}

async fn wait_for_closed_host_listener(host: &str) {
    let mut was_open = false;
    let mut previous_refused = false;
    loop {
        tokio::time::sleep(Duration::from_millis(750)).await;
        let probe = tokio::net::TcpStream::connect((host, 47989));
        // Windows can take over two seconds to report refusal, even on loopback.
        let refused = match tokio::time::timeout(Duration::from_secs(3), probe).await {
            Ok(Ok(_)) => {
                was_open = true;
                false
            }
            Ok(Err(error)) => error.kind() == io::ErrorKind::ConnectionRefused,
            Err(_) => false,
        };
        // Refusal confirms the host answered and its GameStream listener is closed.
        // An unreachable or slow host can still recover inside Moonlight's session.
        if was_open && refused && previous_refused {
            return;
        }
        previous_refused = refused;
    }
}

impl StreamLaunch<'_> {
    fn emit(&self, stage: &str, message: impl Into<String>, window_ready: bool) {
        self.report.emit(
            self.event_host,
            &self.app_name,
            stage,
            message,
            window_ready,
        );
    }

    pub(crate) async fn run<F>(
        &self,
        host: &StreamHost,
        cancel: &mut watch::Receiver<u64>,
        retry: &mut StreamRetryState,
        mut find_host: impl FnMut() -> F,
    ) -> Result<bool, StreamLaunchError>
    where
        F: Future<Output = Result<Option<StreamHost>, String>>,
    {
        let mut next_host = None;
        loop {
            let current = next_host.as_ref().unwrap_or(host);
            let over_tailscale = current.health.is_some()
                && current.address.parse().is_ok_and(crate::tailscale::is_shared_ipv4);
            let startup_timeout = Duration::from_secs(if retry.recovered_stream && !over_tailscale {
                12
            } else {
                45
            });
            let restart = match self.launch_once(current, cancel, startup_timeout).await? {
                StreamEnd::Closed(connected) => return Ok(connected),
                StreamEnd::PairingRequired => return Err(StreamLaunchError::PairingRequired),
                StreamEnd::VideoPathFailed => return Err(StreamLaunchError::VideoPathFailed(current.address.clone())),
                StreamEnd::HostLookupFailed if !retry.retried_startup => {
                    retry.retried_startup = true;
                    if retry.recovered_stream {
                        Ok(("reconnect", "主机刚恢复，正在重试串流连接…".to_string()))
                    } else {
                        Ok(("retry", "Moonlight 连接主机超时，正在自动重试…".to_string()))
                    }
                }
                StreamEnd::HostLookupFailed => Err("Moonlight 仍无法连接主机，请检查网络后重试".into()),
                StreamEnd::Interrupted(reason) if !retry.recovered_stream => {
                    retry.recovered_stream = true;
                    retry.retried_startup = false;
                    Ok(("reconnect", format!("{reason}，正在自动恢复…")))
                }
                StreamEnd::Interrupted(reason) => {
                    Err(format!("恢复后再次中断。{reason}，请检查连接后重试"))
                }
            };
            let (stage, message) = restart.inspect_err(|message| {
                self.emit("failed", message.as_str(), false);
            })?;
            self.emit(stage, message, false);
            let prepare = async {
                loop {
                    if let Some(host) = find_host().await? {
                        return Ok::<_, String>(host);
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            };
            let host = tokio::select! {
                biased;
                _ = cancel.changed() => {
                    self.emit("exited", "已停止串流", false);
                    return Ok(retry.recovered_stream);
                }
                result = tokio::time::timeout(Duration::from_secs(20), prepare) => {
                    result.unwrap_or_else(|_| Err("等待主机恢复超时，请检查连接后重试".into()))
                }
            }.inspect_err(|message| {
                self.emit("failed", message.as_str(), false);
            })?;
            next_host = Some(host);
        }
    }

    async fn launch_once(
        &self,
        host: &StreamHost,
        cancel_rx: &mut watch::Receiver<u64>,
        startup_timeout: Duration,
    ) -> Result<StreamEnd, String> {
        let host_connect = host.address.as_str();
        let quality = {
            let cfg = self.cfg_state.0.lock().map_err(|e| e.to_string())?;
            cfg.streaming_quality.clone()
        };
        let detected = detect_client_display(Some(self.report.app));
        let connection = if quality.fps == 0
            || quality.bitrate_kbps == 0
            || parse_resolution(&quality.resolution).is_none()
        {
            tailscale::stream_connection(host_connect, host.health.is_some()).await
        } else {
            Connection::Lan
        };
        if cancel_rx.has_changed().unwrap_or(false) {
            self.emit("exited", "已停止串流", false);
            return Ok(StreamEnd::Closed(false));
        }
        let (width, height, fps, bitrate_kbps) = resolve_stream_params(&quality, detected, connection);

        let (mut cmd, _route_profile) = self.moonlight.command_for_route(host_connect, false)?;
        self.emit(
            "launching",
            format!(
                "正在启动 Moonlight（{}x{} @ {} FPS · {} Mbps）",
                width,
                height,
                fps,
                bitrate_kbps / 1000
            ),
            false,
        );
        let label = if let Some(app) = &self.app_name {
            cmd.args([
                "stream",
                "--resolution",
                &format!("{width}x{height}"),
                "--fps",
                &fps.to_string(),
                "--bitrate",
                &bitrate_kbps.to_string(),
                "--",
                host_connect,
                app,
            ]);
            format!("Moonlight: {app} ({host_connect})")
        } else {
            format!("Moonlight ({host_connect})")
        };

        let _gamepad_guard = StreamGamepadGuard::enter(Some(self.report.app));
        let mut child = {
            let mut active = self.tracker.active.lock().map_err(|e| e.to_string())?;
            let child = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| {
                    let message = format!("无法启动 Moonlight：{e}");
                    self.emit("failed", &message, false);
                    message
                })?;
            *active = Some(ActiveAppInfo {
                name: label,
                kind: "moonlight".to_string(),
                pid: child.id(),
                steam: None,
            });
            child
        };
        self.emit(
            "waiting_video",
            "Moonlight 已启动，正在等待串流窗口…",
            false,
        );
        let stream_pid = child.id();
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            if let Ok(mut active) = self.tracker.active.lock() {
                if active
                    .as_ref()
                    .is_some_and(|info| info.kind == "moonlight" && info.pid == stream_pid)
                {
                    *active = None;
                }
            }
            let message = "无法读取 Moonlight 日志".to_string();
            self.emit("failed", &message, false);
            return Err(message);
        };
        let mut log = BufReader::new(stderr);
        let mut line = Vec::new();
        let mut connected = false;
        let mut saw_video_stream = false;
        let mut error = None;
        let mut stderr_tail: Vec<String> = Vec::new();
        let startup_deadline = tokio::time::Instant::now() + startup_timeout;
        let mut timed_out = false;
        let mut canceled = false;
        let mut interruption = None;
        let mut host_lookup_failed = false;
        let mut pairing_required = false;
        let mut video_path_failed = false;
        let can_switch_route = host.health.as_ref().is_some_and(|health| health.has_alternate_route);
        let host_stopped = async {
            let Some(health) = &host.health else { return std::future::pending::<&str>().await };
            tokio::select! {
                _ = health.wait_for_stopped_engine() => "主机串流引擎已退出",
                _ = wait_for_closed_host_listener(host_connect) => "主机串流服务已停止响应",
            }
        };
        tokio::pin!(host_stopped);
        loop {
            let read = tokio::select! {
                biased;
                _ = cancel_rx.changed() => {
                    canceled = true;
                    break;
                }
                _ = tokio::time::sleep_until(startup_deadline), if !connected && self.app_name.is_some() => {
                    if can_switch_route {
                        video_path_failed = true;
                        break;
                    }
                    timed_out = true;
                    error = Some("等待 Moonlight 串流窗口超时。".to_string());
                    let _ = child.start_kill();
                    break;
                }
                reason = &mut host_stopped, if saw_video_stream => {
                    interruption = Some(reason.to_string());
                    break;
                }
                read = log.read_until(b'\n', &mut line) => read,
            };
            if !matches!(read, Ok(1..)) {
                break;
            }
            let message = String::from_utf8_lossy(&line);
            let trimmed = message.trim();
            if !trimmed.is_empty() {
                if stderr_tail.len() >= 10 {
                    stderr_tail.remove(0);
                }
                stderr_tail.push(trimmed.to_string());
            }
            // These lines precede Moonlight's external port diagnostics. The managed alternate is reauthorized before use.
            if can_switch_route && moonlight_media_failure_before_diagnostics(trimmed) {
                video_path_failed = true;
                break;
            }
            if message.contains("Video stream is ") {
                saw_video_stream = true;
            }
            // Moonlight 6.2.0 logs "Video stream is <w>x<h>x<fps>" once the decoder/stream window initializes.
            if !connected && (saw_video_stream || message.contains("Initial window dimensions:")) {
                connected = true;
                self.emit(
                    "window_ready",
                    "Moonlight 串流窗口已就绪；尚未核实首帧",
                    true,
                );
            }
            if let Some(code) = moonlight_network_termination(trimmed) {
                if host.health.is_some() && moonlight_video_start_failed(code) {
                    video_path_failed = true;
                    break;
                }
                if saw_video_stream {
                    interruption = Some(format!("串流连接中断（{code}）"));
                    break;
                }
            }
            if !connected
                && host.health.is_some()
                && moonlight_host_lookup_failed(trimmed, host_connect)
            {
                host_lookup_failed = true;
                break;
            }
            if !connected && host.health.is_some()
                && trimmed.split_once(" - Qt Critical: ")
                    .is_some_and(|(_, message)| moonlight_requires_pairing(message))
            {
                pairing_required = true;
                break;
            }
            if message.contains("Qt Critical:") || message.contains("Qt Fatal:") {
                error = message.trim().splitn(2, "Qt ").last().map(str::to_owned);
            }
            line.clear();
        }
        if canceled || video_path_failed {
            // Let the receiver release the host session before a new stream can start.
            let grace = if canceled { Duration::from_secs(3) } else { Duration::from_millis(750) };
            close_moonlight_process(&mut child, grace).await;
        } else if (interruption.is_some() || host_lookup_failed || pairing_required)
            && tokio::time::timeout(Duration::from_millis(750), child.wait()).await.is_err()
        {
            // The CLI can leave an error dialog open after the video session ends.
            let _ = child.start_kill();
        }
        let status = child
            .wait()
            .await
            .map_err(|e| format!("无法读取 Moonlight 的退出状态：{e}"))?;
        {
            let mut active = self.tracker.active.lock().map_err(|e| e.to_string())?;
            if active
                .as_ref()
                .is_some_and(|info| info.kind == "moonlight" && info.pid == stream_pid)
            {
                *active = None;
            }
        }
        if canceled || cancel_rx.has_changed().unwrap_or(false) {
            self.emit("exited", "已停止串流", false);
            return Ok(StreamEnd::Closed(connected));
        }
        if let Some(reason) = interruption {
            return Ok(StreamEnd::Interrupted(reason));
        }
        if host_lookup_failed {
            return Ok(StreamEnd::HostLookupFailed);
        }
        if pairing_required {
            return Ok(StreamEnd::PairingRequired);
        }
        if video_path_failed {
            return Ok(StreamEnd::VideoPathFailed);
        }
        if timed_out
            || !status.success()
            || (self.app_name.is_some() && !connected)
            || (self.app_name.is_some() && !saw_video_stream && error.is_some())
        {
            if host.health.is_none() && connected && !is_gamestream_listening(host_connect).await {
                return Ok(StreamEnd::Interrupted("主机串流服务暂不可达".into()));
            }
            let mut message = error.unwrap_or_else(|| {
                "Moonlight 已退出，未能确认串流。请检查主机连接和 Moonlight 的提示。".into()
            });
            if !stderr_tail.is_empty() {
                message.push_str(&format!(" [Moonlight: {}]", stderr_tail.join(" | ")));
            }
            self.emit("failed", &message, connected);
            return Err(message);
        }
        self.emit("exited", "Moonlight 已正常退出", connected);
        Ok(StreamEnd::Closed(connected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_the_moonlight_language_override_to_cli_diagnostics() {
        let profile = "[General]\nlanguage=9\nmdns=false\n[hosts]\n1\\language=9\n";
        assert_eq!(
            moonlight_cli_diagnostics_settings(profile),
            "[General]\nlanguage=1\nmdns=false\n[hosts]\n1\\language=9\n",
        );
    }

    #[cfg(windows)]
    #[test]
    fn detects_unpaired_in_moonlights_simplified_chinese_windows_output() {
        let diagnostic = decode_windows_code_page(b"Host \xCE\xB4\xC5\xE4\xB6\xD4", 936)
            .expect("valid Windows code page 936 output");
        assert_eq!(diagnostic, "Host 未配对");
        assert!(moonlight_requires_pairing(&diagnostic));
        assert!(!moonlight_requires_pairing("获取串流应用超时"));
    }

    #[test]
    fn saved_pairing_requires_the_address_and_certificate_in_the_same_host() {
        let settings = r"[hosts]
1\manualaddress=100.64.0.2
1\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\nexample)
2\manualaddress=100.64.0.3
2\srvcert=@ByteArray()
size=2
[other]
3\manualaddress=100.64.0.4
3\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\nexample)";
        assert!(moonlight_saved_pairing(settings, "100.64.0.2"));
        assert!(!moonlight_saved_pairing(settings, "100.64.0.3"));
        assert!(!moonlight_saved_pairing(settings, "100.64.0.4"));
        assert!(!moonlight_saved_pairing(settings, "100.64.0.20"));
        assert!(!moonlight_saved_pairing("[General]\nmdns=false", "100.64.0.2"));
    }

    #[test]
    fn moonlight_route_keeps_the_pairing_and_excludes_cached_addresses() {
        let settings = r"[General]
mdns=false
clientkey=@ByteArray(example-client-key)
[hosts]
1\uuid=host-a
1\localaddress=192.168.1.15
1\remoteaddress=100.64.0.20
1\manualaddress=192.168.1.15
1\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\nexample)
size=1";
        let selected = moonlight_settings_for_route(settings, "100.64.0.21", true).unwrap().unwrap();
        assert!(moonlight_saved_pairing(&selected, "100.64.0.21"));
        assert!(selected.contains("clientkey=@ByteArray(example-client-key)"));
        assert!(selected.contains("1\\uuid=host-a"));
        assert!(!selected.contains("192.168.1.15"));
        assert!(!selected.contains("100.64.0.20"));

        let backup = format!("{settings}\n[hostsbackup]\n1\\uuid=other-host\n1\\localaddress=192.168.1.30\n1\\srvcert=@ByteArray(-----BEGIN CERTIFICATE-----\\nbackup)\nsize=1");
        assert!(moonlight_saved_pairing(&backup, "192.168.1.30"));
        assert!(!moonlight_saved_pairing(&backup, "192.168.1.15"));
        let durable = moonlight_settings_for_route(&backup, "100.64.0.21", false).unwrap().unwrap();
        assert!(moonlight_saved_pairing(&durable, "100.64.0.21"));
        assert!(durable.contains("1\\uuid=host-a"));
        assert!(durable.contains("1\\uuid=other-host"));
        assert!(durable.contains("1\\manualaddress=100.64.0.21"));
        assert!(!durable.contains("192.168.1.30"));
    }

    #[test]
    fn recovers_only_from_moonlight_transport_termination() {
        let line = |code| format!("00:00:15 - SDL Error (0): Connection terminated: {code}");
        assert_eq!(moonlight_network_termination(&line(-1)), Some(-1));
        assert_eq!(moonlight_network_termination(&line(10054)), Some(10054));
        assert_eq!(moonlight_network_termination(&line(0)), None);
        assert_eq!(moonlight_network_termination(&line(-103)), None);
        assert_eq!(
            moonlight_network_termination("00:00:15 - Qt Info: Connection terminated: -1"),
            None
        );
    }

    #[test]
    fn only_missing_initial_video_qualifies_for_a_route_switch() {
        for code in [-100, -101] {
            let line = format!("00:00:15 - SDL Error (0): Connection terminated: {code}");
            assert!(moonlight_network_termination(&line).is_some_and(moonlight_video_start_failed));
        }
        for code in [0, -1, -102, -103, 10054] {
            let line = format!("00:00:15 - SDL Error (0): Connection terminated: {code}");
            assert!(!moonlight_network_termination(&line).is_some_and(moonlight_video_start_failed));
        }
    }

    #[test]
    fn media_timeouts_can_switch_routes_before_port_diagnostics() {
        let info = |message| format!("00:00:10 - SDL Info (0): {message}");
        for message in [
            "RTSP request timed out",
            "RTSP OPTIONS request failed: 10060",
            "Terminating connection due to lack of video traffic",
            "Terminating connection due to lack of a successful video frame",
        ] {
            assert!(moonlight_media_failure_before_diagnostics(&info(message)));
        }
        for message in ["Starting RTSP handshake", "RTSP OPTIONS request failed: 401", "Failed to decrypt RTSP response", "Video stream is 1280x720x60"] {
            assert!(!moonlight_media_failure_before_diagnostics(&info(message)));
        }
        assert!(!moonlight_media_failure_before_diagnostics("00:00:10 - Qt Info: RTSP request timed out"));
    }

    #[test]
    fn retries_only_the_cli_host_lookup_failure_for_the_requested_host() {
        let host = "100.64.0.2";
        for message in ["Failed to connect to ", "无法连接到 ", "無法連線到 "] {
            assert!(moonlight_host_lookup_failed(
                &format!("00:00:30 - Qt Critical: {message}{host}"),
                host
            ));
        }
        assert!(!moonlight_host_lookup_failed(
            "00:00:30 - Qt Critical: Failed to connect to 100.64.0.20",
            host
        ));
        assert!(!moonlight_host_lookup_failed(
            "00:00:30 - Qt Warning: Failed to connect to 100.64.0.2",
            host
        ));
        assert!(!moonlight_host_lookup_failed(
            "00:00:30 - Qt Critical: Failed to find application Desktop",
            host
        ));
    }

    #[test]
    fn moonlight_window_marker_is_not_named_first_frame() {
        let line = "Initial window dimensions: 1920x1080";
        assert!(line.contains("Initial window dimensions:"));
        assert!(!line.to_ascii_lowercase().contains("first frame"));
    }

    #[test]
    fn auto_stream_params_adapt_to_client_monitor_and_scale_bitrate() {
        let auto = StreamingQuality::default();
        let (w1, h1, fps1, br1) = resolve_stream_params(&auto, (2560, 1440, 144), Connection::Lan);
        assert_eq!((w1, h1, fps1), (2560, 1440, 144));
        assert!(br1 >= 55_000 && br1 <= 120_000);

        let (w2, h2, fps2, br2) = resolve_stream_params(&auto, (3840, 2160, 60), Connection::TailscaleDirect);
        assert_eq!((w2, h2, fps2), (3840, 2160, 60));
        assert!(br2 >= 70_000 && br2 <= 100_000);

        let manual = StreamingQuality {
            resolution: "1920x1080".into(),
            fps: 60,
            bitrate_kbps: 30_000,
        };
        assert_eq!(
            resolve_stream_params(&manual, (3840, 2160, 120), Connection::TailscaleRelay),
            (1920, 1080, 60, 30_000)
        );
    }

    #[test]
    fn automatic_quality_limits_tailscale_relay_traffic() {
        let monitor = (3840, 2160, 144);
        let auto = StreamingQuality::default();
        assert_eq!(
            resolve_stream_params(&auto, monitor, Connection::TailscaleRelay),
            (1280, 720, 60, 8_000),
        );
        assert_eq!(
            resolve_stream_params(&auto, monitor, Connection::Tailscale),
            (1920, 1080, 60, 12_000),
        );
        let ultrawide = (3440, 1440, 120);
        assert_eq!(
            resolve_stream_params(&auto, ultrawide, Connection::TailscaleRelay),
            (1280, 534, 60, 8_000),
        );
        let custom = StreamingQuality { bitrate_kbps: 20_000, ..auto };
        assert_eq!(
            resolve_stream_params(&custom, monitor, Connection::TailscaleRelay),
            (1280, 720, 60, 20_000),
        );
    }

    #[test]
    fn subnet_broadcast_and_magic_packet_format() {
        assert_eq!(
            subnet_broadcast(Ipv4Addr::new(192, 168, 1, 42), Ipv4Addr::new(255, 255, 255, 0)),
            Ipv4Addr::new(192, 168, 1, 255)
        );
        assert_eq!(
            subnet_broadcast(Ipv4Addr::new(10, 0, 12, 5), Ipv4Addr::new(255, 255, 0, 0)),
            Ipv4Addr::new(10, 0, 255, 255)
        );
        let mac = parse_mac("AA:BB:CC:DD:EE:FF").unwrap();
        let pkt = build_magic_packet(mac);
        assert_eq!(pkt.len(), 102);
        assert_eq!(&pkt[..6], &[0xFF; 6]);
        assert_eq!(&pkt[6..12], &mac);
        assert_eq!(&pkt[96..102], &mac);
    }

    #[tokio::test]
    async fn stream_session_cancel_notifies_active_subscriber() {
        let session = StreamSession::default();
        let mut rx = session.subscribe_cancel();
        session.cancel();
        assert!(tokio::time::timeout(Duration::from_millis(100), rx.changed()).await.is_ok());
    }
}
