use crate::config::ConfigState;
use crate::games::{ActiveAppInfo, ProcessTracker};
use std::net::UdpSocket;
use std::process::Command;
use std::time::Duration;
use tauri::State;

fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let cleaned: String = mac
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect();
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
pub fn fetch_moonlight_apps(
    host: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<String>, String> {
    let moonlight = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tools
        .moonlight_path
        .clone()
        .ok_or_else(|| "未配置 Moonlight 客户端路径，请先在设置中检测或下载便携版".to_string())?;

    let output = Command::new(&moonlight)
        .args(["list", &host])
        .output()
        .map_err(|e| format!("Failed to execute Moonlight: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && stdout.trim().is_empty() {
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
pub fn launch_moonlight_stream(
    host: String,
    app_name: Option<String>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    let (moonlight, quality) = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        (
            cfg.tools.moonlight_path.clone().ok_or_else(|| {
                "未配置 Moonlight 客户端路径，请先在设置中检测或下载便携版".to_string()
            })?,
            cfg.streaming_quality.clone(),
        )
    };

    let mut cmd = Command::new(&moonlight);
    let label = if let Some(ref app) = app_name {
        let res_flag = match quality.resolution.as_str() {
            "3840x2160" | "4k" => "4K",
            "2560x1440" | "1440p" => "1440p",
            _ => "1080p",
        };
        cmd.args([
            "stream",
            "--resolution",
            res_flag,
            "--fps",
            &quality.fps.to_string(),
            "--bitrate",
            &quality.bitrate_kbps.to_string(),
            &host,
            app,
        ]);
        format!("Moonlight: {app} ({host})")
    } else {
        format!("Moonlight ({host})")
    };

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch Moonlight: {e}"))?;

    let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
    *g = Some(ActiveAppInfo {
        name: label,
        kind: "moonlight".to_string(),
        pid: Some(child.id()),
        steam: None,
    });

    Ok(())
}
