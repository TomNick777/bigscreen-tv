use crate::config::{ConfigState, NetworkShareKind};
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use tauri::{AppHandle, Manager, State};

const MPV_PIPE_PATH: &str = r"\\.\pipe\bigscreen-mpv";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub resume_seconds: f64,
    pub stream_url: String,
    pub item_type: String,
    pub updated_at: i64,
    pub series_title: Option<String>,
    pub series_id: Option<String>,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub episode_title: Option<String>,
    pub duration_seconds: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub poster_title: Option<String>,
    pub poster_year: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    pub stream_url: Option<String>,
}

pub(crate) fn is_video_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".mkv", ".mp4", ".avi", ".mov", ".ts", ".m2ts", ".webm", ".flv", ".wmv"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn parse_webdav_xml(xml: &str, base_url: &str, current_path: &str) -> Vec<ShareEntry> {
    let mut entries = Vec::new();
    let mut cursor = xml;
    let normalized_current = current_path.trim_end_matches('/');

    while let Some(start) = cursor.find("<d:response>").or_else(|| cursor.find("<D:response>")).or_else(|| cursor.find("<response>")) {
        let rest = &cursor[start..];
        let end = rest
            .find("</d:response>")
            .or_else(|| rest.find("</D:response>"))
            .or_else(|| rest.find("</response>"))
            .unwrap_or(rest.len());
        let block = &rest[..end];
        cursor = &rest[end..];

        let href = extract_xml_tag(block, "href").unwrap_or_default();
        if href.is_empty() {
            continue;
        }
        let decoded = urlencoding::decode(&href)
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| href.clone());
        let trimmed_href = decoded.trim_end_matches('/');
        if trimmed_href.is_empty() || trimmed_href == normalized_current {
            continue;
        }

        let is_dir = block.contains("collection") || href.ends_with('/');
        let name = trimmed_href
            .rsplit('/')
            .next()
            .unwrap_or(trimmed_href)
            .to_string();

        if !is_dir && !is_video_file(&name) {
            continue;
        }

        let full = if href.starts_with("http://") || href.starts_with("https://") {
            href
        } else {
            let root = base_url.trim_end_matches('/');
            format!("{root}/{}", href.trim_start_matches('/'))
        };

        entries.push(ShareEntry {
            name,
            full_path: full.clone(),
            is_dir,
            size_bytes: None,
            stream_url: if is_dir { None } else { Some(full) },
        });
    }

    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    entries
}

fn extract_xml_tag(block: &str, tag: &str) -> Option<String> {
    for prefix in [format!("<d:{tag}>"), format!("<D:{tag}>"), format!("<{tag}>")] {
        if let Some(s) = block.find(&prefix) {
            let after = &block[s + prefix.len()..];
            let close = format!("</{}", &prefix[1..]);
            if let Some(e) = after.find(&close) {
                return Some(after[..e].trim().to_string());
            }
        }
    }
    None
}

#[tauri::command]
pub async fn browse_network_share(
    share_id: String,
    subpath: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<ShareEntry>, String> {
    let share = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.network_shares
            .iter()
            .find(|s| s.id == share_id)
            .cloned()
            .ok_or_else(|| "Network share not found".to_string())?
    };

    match share.kind {
        NetworkShareKind::Smb => {
            let target = match subpath {
                Some(ref sub) if !sub.is_empty() => Path::new(&share.path).join(sub),
                _ => Path::new(&share.path).to_path_buf(),
            };
            let read = fs::read_dir(&target)
                .map_err(|e| format!("无法读取目录 {}: {e}", target.display()))?;
            let mut entries = Vec::new();
            for entry in read.flatten() {
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                let name = entry.file_name().to_string_lossy().to_string();
                if !is_dir && !is_video_file(&name) {
                    continue;
                }
                let full_path = entry.path().to_string_lossy().to_string();
                entries.push(ShareEntry {
                    name,
                    full_path: full_path.clone(),
                    is_dir,
                    size_bytes: meta.map(|m| m.len()),
                    stream_url: if is_dir { None } else { Some(full_path) },
                });
            }
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
            Ok(entries)
        }
        NetworkShareKind::WebDav => {
            let target_url = subpath
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| share.path.clone());
            let client = reqwest::Client::new();
            let method = reqwest::Method::from_bytes(b"PROPFIND").map_err(|e| e.to_string())?;
            let mut req = client
                .request(method, &target_url)
                .header("Depth", "1");
            if let Some(ref user) = share.username {
                req = req.basic_auth(user, share.password.as_deref());
            }
            let resp = req.send().await.map_err(|e| e.to_string())?;
            let xml = resp.text().await.map_err(|e| e.to_string())?;
            Ok(parse_webdav_xml(&xml, &share.path, &target_url))
        }
    }
}

#[tauri::command]
pub fn play_with_mpv(
    app: AppHandle,
    url_or_path: String,
    title: String,
    start_seconds: Option<f64>,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    let mpv = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tools
        .mpv_path
        .clone()
        .ok_or_else(|| "未配置 mpv 播放器路径，请先在设置中检测或下载便携版".to_string())?;

    let mut cmd = Command::new(&mpv);
    cmd.args([
        "--fs",
        "--hwdec=auto",
        &format!("--input-ipc-server={MPV_PIPE_PATH}"),
        &format!("--force-media-title={title}"),
    ]);
    if let Some(sec) = start_seconds {
        if sec > 5.0 {
            cmd.arg(format!("--start={sec:.1}"));
        }
    }
    cmd.arg(&url_or_path);

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch mpv: {e}"))?;

    if let Ok(mut g) = tracker.active.lock() {
        *g = Some(ActiveAppInfo {
            name: format!("mpv: {title}"),
            kind: "mpv".to_string(),
            pid: Some(child.id()),
        });
    }
    if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
        *mode = InputMode::MpvPlayer;
    }
    Ok(())
}

pub fn send_mpv_ipc(command: serde_json::Value) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .open(MPV_PIPE_PATH)
        .map_err(|e| format!("无法连接 mpv IPC 管道: {e}"))?;
    let payload = serde_json::json!({ "command": command });
    writeln!(file, "{}", payload).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn mpv_command(app: AppHandle, command: serde_json::Value) -> Result<(), String> {
    let is_quit = command
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        == Some("quit");

    let res = send_mpv_ipc(command);

    if is_quit {
        if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
            *mode = InputMode::UiNav;
        }
        if let Ok(mut tracker) = app.state::<ProcessTracker>().active.lock() {
            *tracker = None;
        }
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.show();
            let _ = main.set_focus();
        }
    }
    res
}
