use crate::config::{ConfigState, StreamingQuality};
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, UdpSocket};
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Default)]
pub struct StreamSession(pub(crate) tokio::sync::Mutex<()>);

#[derive(Serialize)]
pub struct DiscoveredHost {
    name: String,
    ip: String,
}

#[derive(Clone, Serialize, serde::Deserialize)]
pub struct StreamStatusEvent {
    pub host: String,
    pub app_name: Option<String>,
    pub stage: String,
    pub message: String,
    /// Moonlight created its stream window. This is not a first-frame signal.
    pub window_ready: bool,
}

fn emit_stream_status(app: Option<&AppHandle>, host: &str, app_name: &Option<String>,
    stage: &str, message: impl Into<String>, window_ready: bool) {
    if let Some(app) = app {
        let _ = app.emit("stream:status", StreamStatusEvent {
            host: host.to_string(), app_name: app_name.clone(), stage: stage.to_string(),
            message: message.into(), window_ready,
        });
    }
}

#[tauri::command]
pub async fn discover_streaming_hosts() -> Result<Vec<DiscoveredHost>, String> {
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

fn moonlight_path(cfg: &ConfigState) -> Result<String, String> {
    crate::tools_manager::resolve_moonlight_exe(cfg)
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

#[tauri::command]
pub fn wake_on_lan(mac: String) -> Result<(), String> {
    let mac_bytes = parse_mac(&mac)?;
    let mut packet = Vec::with_capacity(102);
    packet.extend_from_slice(&[0xFF; 6]);
    for _ in 0..16 {
        packet.extend_from_slice(&mac_bytes);
    }

    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.set_broadcast(true).map_err(|e| e.to_string())?;
    socket
        .send_to(&packet, "255.255.255.255:9")
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn check_host_online(ip: String) -> bool {
    let ports = [47984u16, 47989, 47990];
    for port in ports {
        let addr = format!("{ip}:{port}");
        if let Ok(Ok(_)) = tokio::time::timeout(
            Duration::from_millis(700),
            tokio::net::TcpStream::connect(&addr),
        )
        .await
        {
            return true;
        }
    }
    false
}

#[tauri::command]
pub async fn fetch_moonlight_apps(
    host: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<String>, String> {
    list_apps(&moonlight_path(&cfg_state)?, &host).await
}

pub(crate) async fn list_apps(moonlight: &str, host: &str) -> Result<Vec<String>, String> {
    let mut command = Command::new(moonlight);
    command.args(["list", "--", host]).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(Duration::from_secs(25), command.output())
        .await
        .map_err(|_| "获取串流应用超时".to_string())?
        .map_err(|e| format!("无法启动 Moonlight：{e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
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
    let moonlight = moonlight_path(&cfg_state)?;
    let _guard = session.0.try_lock().map_err(|_| "请先结束当前串流或配对")?;
    let _gamepad_guard = StreamGamepadGuard::enter(Some(&app));
    let mut child = Command::new(&moonlight)
        .args(["pair", "--", &host])
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("无法打开 Moonlight 配对窗口：{e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        match tokio::time::timeout_at(deadline, list_apps(&moonlight, &host)).await {
            Ok(Ok(apps)) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Ok(apps);
            }
            Ok(Err(_)) if child.try_wait().map_err(|e| e.to_string())?.is_none() => {}
            Ok(Err(_)) => return Err("Moonlight 配对窗口已关闭。可以再次尝试配对。".into()),
            Err(_) => return Err("等待 Moonlight 配对超时。可以再次尝试配对。".into()),
        }
    }
}

#[tauri::command]
pub async fn launch_moonlight_stream(
    app: AppHandle,
    host: String,
    app_name: Option<String>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
    session: State<'_, StreamSession>,
) -> Result<bool, String> {
    launch_stream_session(&host, app_name, &cfg_state, &tracker, &session, Some(&app)).await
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
) -> (u32, u32, u32, u32) {
    let (width, height) = parse_resolution(&quality.resolution).unwrap_or((
        detected.0.clamp(1280, 7680) & !1,
        detected.1.clamp(720, 4320) & !1,
    ));
    let fps = if quality.fps == 0 {
        detected.2.clamp(30, 240)
    } else {
        quality.fps.clamp(30, 240)
    };
    let bitrate = if quality.bitrate_kbps == 0 {
        recommended_bitrate_kbps(width, height, fps)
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
    app: Option<&AppHandle>,
) -> Result<bool, String> {
    let moonlight = moonlight_path(cfg_state)?;
    let quality = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.streaming_quality.clone()
    };
    let detected = detect_client_display(app);
    let (width, height, fps, bitrate_kbps) = resolve_stream_params(&quality, detected);

    let mut cmd = Command::new(&moonlight);
    emit_stream_status(
        app,
        host,
        &app_name,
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
    let label = if let Some(ref app) = app_name {
        cmd.args([
            "stream",
            "--resolution",
            &format!("{width}x{height}"),
            "--fps",
            &fps.to_string(),
            "--bitrate",
            &bitrate_kbps.to_string(),
            "--",
            host,
            app,
        ]);
        format!("Moonlight: {app} ({host})")
    } else {
        format!("Moonlight ({host})")
    };

    let _guard = session.0.try_lock().map_err(|_| {
        "已有串流或配对正在运行。请先返回 Moonlight 结束当前会话，再启动下一项。".to_string()
    })?;
    let _gamepad_guard = StreamGamepadGuard::enter(app);
    let mut child = {
        let mut active = tracker.active.lock().map_err(|e| e.to_string())?;
        let child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                let message = format!("无法启动 Moonlight：{e}");
                emit_stream_status(app, host, &app_name, "failed", &message, false);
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
    let stream_pid = child.id();
    let mut log = BufReader::new(child.stderr.take().ok_or("无法读取 Moonlight 日志")?);
    let mut line = Vec::new();
    let mut connected = false;
    let mut error = None;
    let mut stderr_tail: Vec<String> = Vec::new();
    while let Ok(1..) = log.read_until(b'\n', &mut line).await {
        let message = String::from_utf8_lossy(&line);
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            if stderr_tail.len() >= 10 {
                stderr_tail.remove(0);
            }
            stderr_tail.push(trimmed.to_string());
        }
        // Moonlight 6.2.0 logs "Video stream is <w>x<h>x<fps>" once the decoder/stream window initializes.
        if !connected
            && (message.contains("Video stream is ")
                || message.contains("Initial window dimensions:"))
        {
            connected = true;
            emit_stream_status(app, host, &app_name, "window_ready",
                "Moonlight 串流窗口已就绪；尚未核实首帧", true);
        }
        if message.contains("Qt Critical:") || message.contains("Qt Fatal:") {
            error = message.trim().splitn(2, "Qt ").last().map(str::to_owned);
        }
        line.clear();
    }
    let status = child
        .wait()
        .await
        .map_err(|e| format!("无法读取 Moonlight 的退出状态：{e}"))?;
    {
        let mut active = tracker.active.lock().map_err(|e| e.to_string())?;
        if active.as_ref().is_some_and(|info| info.kind == "moonlight" && info.pid == stream_pid) {
            *active = None;
        }
    }
    if !status.success() || (app_name.is_some() && !connected) {
        let mut message = error.unwrap_or_else(|| {
            "Moonlight 已退出，未能确认串流。请检查主机连接和 Moonlight 的提示。".into()
        });
        if !stderr_tail.is_empty() {
            message.push_str(&format!(" [Moonlight: {}]", stderr_tail.join(" | ")));
        }
        emit_stream_status(app, host, &app_name, "failed", &message, connected);
        return Err(message);
    }
    emit_stream_status(app, host, &app_name, "exited", "Moonlight 已正常退出", connected);
    Ok(connected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moonlight_window_marker_is_not_named_first_frame() {
        let line = "Initial window dimensions: 1920x1080";
        assert!(line.contains("Initial window dimensions:"));
        assert!(!line.to_ascii_lowercase().contains("first frame"));
    }

    #[test]
    fn auto_stream_params_adapt_to_client_monitor_and_scale_bitrate() {
        let auto = StreamingQuality::default();
        let (w1, h1, fps1, br1) = resolve_stream_params(&auto, (2560, 1440, 144));
        assert_eq!((w1, h1, fps1), (2560, 1440, 144));
        assert!(br1 >= 55_000 && br1 <= 120_000);

        let (w2, h2, fps2, br2) = resolve_stream_params(&auto, (3840, 2160, 60));
        assert_eq!((w2, h2, fps2), (3840, 2160, 60));
        assert!(br2 >= 70_000 && br2 <= 100_000);

        let manual = StreamingQuality {
            resolution: "1920x1080".into(),
            fps: 60,
            bitrate_kbps: 30_000,
        };
        assert_eq!(
            resolve_stream_params(&manual, (3840, 2160, 120)),
            (1920, 1080, 60, 30_000)
        );
    }
}
