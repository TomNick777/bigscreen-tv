use crate::config::ConfigState;
use crate::games::{ActiveAppInfo, ProcessTracker};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::process::Stdio;
use std::time::Duration;
use tauri::State;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Default)]
pub struct StreamSession(pub(crate) tokio::sync::Mutex<()>);

#[derive(Serialize)]
pub struct DiscoveredHost {
    name: String,
    ip: String,
}

#[tauri::command]
pub async fn discover_streaming_hosts() -> Result<Vec<DiscoveredHost>, String> {
    const SERVICE: &str = "_nvstream._tcp.local.";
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
                        if !ip.is_loopback() {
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
    let output = tokio::time::timeout(Duration::from_secs(15), command.output())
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
    host: String,
    pin: String,
    cfg_state: State<'_, ConfigState>,
    session: State<'_, StreamSession>,
) -> Result<(), String> {
    if pin.len() != 4 || !pin.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("请输入 4 位配对码".into());
    }
    let _guard = session
        .0
        .try_lock()
        .map_err(|_| "请先结束当前串流或配对".to_string())?;
    let moonlight = moonlight_path(&cfg_state)?;
    let mut command = Command::new(&moonlight);
    command
        .args(["pair", "--pin", &pin, "--", &host])
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(120), command.status())
        .await
        .map_err(|_| "配对超时，请在主机确认 PIN 后重试".to_string())?
        .map_err(|e| format!("无法启动 Moonlight 配对：{e}"))?;
    if !status.success() || list_apps(&moonlight, &host).await.is_err() {
        return Err(
            "配对未完成。如果主机已有待处理请求，请在 Sunshine 的 PIN 页面完成或取消该请求。"
                .into(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn launch_moonlight_stream(
    host: String,
    app_name: Option<String>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
    session: State<'_, StreamSession>,
) -> Result<bool, String> {
    launch_stream_session(&host, app_name, &cfg_state, &tracker, &session).await
}

pub(crate) async fn launch_stream_session(
    host: &str,
    app_name: Option<String>,
    cfg_state: &ConfigState,
    tracker: &ProcessTracker,
    session: &StreamSession,
) -> Result<bool, String> {
    let moonlight = moonlight_path(cfg_state)?;
    let quality = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.streaming_quality.clone()
    };

    let mut cmd = Command::new(&moonlight);
    let label = if let Some(ref app) = app_name {
        let res_flag = match quality.resolution.as_str() {
            "3840x2160" | "4k" => "--4K",
            "2560x1440" | "1440p" => "--1440",
            _ => "--1080",
        };
        cmd.args([
            "stream",
            res_flag,
            "--fps",
            &quality.fps.to_string(),
            "--bitrate",
            &quality.bitrate_kbps.to_string(),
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
    let mut child = {
        let mut active = tracker.active.lock().map_err(|e| e.to_string())?;
        let child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("无法启动 Moonlight：{e}"))?;
        *active = Some(ActiveAppInfo {
            name: label,
            kind: "moonlight".to_string(),
            pid: child.id(),
            steam: None,
        });
        child
    };
    let mut log = BufReader::new(child.stderr.take().ok_or("无法读取 Moonlight 日志")?);
    let mut line = Vec::new();
    let mut connected = false;
    let mut error = None;
    while let Ok(1..) = log.read_until(b'\n', &mut line).await {
        let message = String::from_utf8_lossy(&line);
        // Moonlight creates the SDL stream window after LiStartConnection succeeds.
        connected |= message.contains("Initial window dimensions:");
        if message.contains("Qt Critical:") || message.contains("Qt Fatal:") {
            error = message.trim().splitn(2, "Qt ").last().map(str::to_owned);
        }
        line.clear();
    }
    let status = child
        .wait()
        .await
        .map_err(|e| format!("无法读取 Moonlight 的退出状态：{e}"))?;
    if !status.success() || (app_name.is_some() && !connected) {
        return Err(error.unwrap_or_else(|| {
            "Moonlight 已退出，未能确认串流。请检查主机连接和 Moonlight 的提示。".into()
        }));
    }
    Ok(connected)
}
