use crate::config::{ConfigState, MediaServerKind, NetworkShareKind};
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

#[tauri::command]
pub async fn fetch_media_items(
    server_id: String,
    parent_id: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<MediaItem>, String> {
    let _ = parent_id;
    let server = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.media_servers
            .iter()
            .find(|s| s.id == server_id)
            .cloned()
            .ok_or_else(|| "Media server not found".to_string())?
    };

    let base = server.url.trim_end_matches('/').to_string();
    let client = reqwest::Client::new();

    match server.kind {
        MediaServerKind::Jellyfin | MediaServerKind::Emby => {
            let user_id = server
                .user_id
                .clone()
                .filter(|u| !u.is_empty())
                .ok_or_else(|| "Jellyfin/Emby 需要填写 User ID".to_string())?;

            let url = format!(
                "{base}/Users/{user_id}/Items?Recursive=true&IncludeItemTypes=Movie,Episode&Fields=Overview,UserData,DateCreated&SortBy=DateCreated&SortOrder=Descending&Limit=60"
            );
            let resp = client
                .get(&url)
                .header("X-Emby-Token", &server.api_key)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| e.to_string())?;

            let json: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
            let items = json["Items"].as_array().cloned().unwrap_or_default();

            let mut out = Vec::new();
            for it in items {
                let id = it["Id"].as_str().unwrap_or_default().to_string();
                if id.is_empty() {
                    continue;
                }
                let title = it["Name"].as_str().unwrap_or("Untitled").to_string();
                let item_type = it["Type"].as_str().unwrap_or("Video");
                let series_title = it["SeriesName"].as_str().map(str::to_owned);
                let poster_title = match item_type {
                    "Episode" => series_title.clone(),
                    "Movie" => Some(title.clone()),
                    _ => None,
                };
                let poster_year = (item_type == "Movie")
                    .then(|| it["ProductionYear"].as_u64())
                    .flatten()
                    .map(|year| year.to_string());
                let overview = it["Overview"].as_str().map(|s| s.to_string());
                let ticks = it["UserData"]["PlaybackPositionTicks"].as_f64().unwrap_or(0.0);
                let resume_seconds = ticks / 10_000_000.0;
                let poster_url = Some(format!("{base}/Items/{id}/Images/Primary?maxWidth=480"));
                let backdrop_url = Some(format!("{base}/Items/{id}/Images/Backdrop?maxWidth=1280"));
                let stream_url = format!(
                    "{base}/Videos/{id}/stream?static=true&api_key={}",
                    urlencoding::encode(&server.api_key)
                );
                out.push(MediaItem {
                    id,
                    title,
                    overview,
                    poster_url,
                    backdrop_url,
                    resume_seconds,
                    stream_url,
                    updated_at: it["DateCreated"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map_or(0, |d| d.timestamp()),
                    series_title,
                    poster_title,
                    poster_year,
                    item_type: item_type.to_owned(),
                });
            }
            Ok(out)
        }
        MediaServerKind::Plex => {
            let sec_url = format!("{base}/library/sections?X-Plex-Token={}", urlencoding::encode(&server.api_key));
            let sec_resp = client
                .get(&sec_url)
                .header("Accept", "application/json")
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let sec_json: serde_json::Value = sec_resp.json().await.map_err(|e| e.to_string())?;
            let dirs = sec_json["MediaContainer"]["Directory"]
                .as_array()
                .cloned()
                .unwrap_or_default();

            let mut out = Vec::new();
            for d in dirs.iter().take(3) {
                let Some(key) = d["key"].as_str() else {
                    continue;
                };
                let items_url = format!(
                    "{base}/library/sections/{key}/all?X-Plex-Container-Size=40&X-Plex-Token={}",
                    urlencoding::encode(&server.api_key)
                );
                let Ok(r) = client
                    .get(&items_url)
                    .header("Accept", "application/json")
                    .send()
                    .await
                else {
                    continue;
                };
                let Ok(j) = r.json::<serde_json::Value>().await else {
                    continue;
                };
                for m in j["MediaContainer"]["Metadata"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    let rating_key = m["ratingKey"].as_str().unwrap_or_default().to_string();
                    let title = m["title"].as_str().unwrap_or("Untitled").to_string();
                    let item_type = m["type"].as_str().unwrap_or("movie");
                    let series_title = m["grandparentTitle"].as_str().map(str::to_owned);
                    let poster_title = match item_type {
                        "movie" | "show" => Some(title.clone()),
                        "episode" => series_title.clone(),
                        _ => None,
                    };
                    let poster_year = if item_type == "episode" {
                        m["grandparentYear"].as_u64()
                    } else {
                        m["year"].as_u64()
                    }.map(|year| year.to_string());
                    let overview = m["summary"].as_str().map(|s| s.to_string());
                    let thumb = m["thumb"].as_str().map(|t| {
                        format!("{base}{t}?X-Plex-Token={}", urlencoding::encode(&server.api_key))
                    });
                    let art = m["art"].as_str().map(|t| {
                        format!("{base}{t}?X-Plex-Token={}", urlencoding::encode(&server.api_key))
                    });
                    let part_key = m["Media"][0]["Part"][0]["key"].as_str().unwrap_or_default();
                    let stream_url = if part_key.is_empty() {
                        String::new()
                    } else {
                        format!("{base}{part_key}?X-Plex-Token={}", urlencoding::encode(&server.api_key))
                    };
                    let view_offset = m["viewOffset"].as_f64().unwrap_or(0.0) / 1000.0;
                    if !stream_url.is_empty() {
                        out.push(MediaItem {
                            id: rating_key,
                            title,
                            overview,
                            poster_url: thumb,
                            backdrop_url: art,
                            resume_seconds: view_offset,
                            stream_url,
                            updated_at: m["updatedAt"].as_i64().or_else(|| m["addedAt"].as_i64()).unwrap_or_default(),
                            series_title,
                            poster_title,
                            poster_year,
                            item_type: item_type.to_owned(),
                        });
                    }
                }
            }
            Ok(out)
        }
    }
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
