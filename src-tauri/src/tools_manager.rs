use crate::config::{app_data_dir, save_config_to_disk, ConfigState};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub tool: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub stage: String,
}

fn find_exe_recursive(dir: &Path, target_name: &str, depth: usize) -> Option<PathBuf> {
    if depth > 4 || !dir.exists() {
        return None;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case(target_name) {
                    return Some(path);
                }
            }
        } else if path.is_dir() {
            if let Some(found) = find_exe_recursive(&path, target_name, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

fn detect_single_tool(configured: Option<&String>, exe_names: &[&str], extra_dirs: &[PathBuf]) -> Option<String> {
    if let Some(p) = configured {
        if Path::new(p).exists() {
            return Some(p.clone());
        }
    }

    let managed_root = app_data_dir().join("tools");
    for exe in exe_names {
        if let Some(found) = find_exe_recursive(&managed_root, exe, 0) {
            return Some(found.to_string_lossy().to_string());
        }
    }

    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            for exe in exe_names {
                let candidate = dir.join(exe);
                if candidate.exists() {
                    return Some(candidate.to_string_lossy().to_string());
                }
            }
        }
    }

    for dir in extra_dirs {
        for exe in exe_names {
            let candidate = dir.join(exe);
            if candidate.exists() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }

    None
}

#[tauri::command]
pub fn detect_tools(cfg_state: State<'_, ConfigState>) -> Result<Vec<ToolStatus>, String> {
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    let tools = inspect_tools(&cfg.tools);
    cfg.tools.moonlight_path = tools[0].path.clone();
    cfg.tools.mpv_path = tools[1].path.clone();
    cfg.tools.wiliwili_path = tools[2].path.clone();
    let _ = save_config_to_disk(&cfg);
    Ok(tools)
}

pub fn inspect_tools(paths: &crate::config::ToolPaths) -> Vec<ToolStatus> {
    let moonlight_dirs = vec![
        PathBuf::from(r"C:\Program Files\Moonlight Game Streaming Project"),
        PathBuf::from(r"C:\Program Files (x86)\Moonlight Game Streaming Project"),
    ];
    let mpv_dirs = vec![
        PathBuf::from(r"C:\Program Files\mpv"),
        PathBuf::from(r"C:\mpv"),
    ];
    let wili_dirs = vec![PathBuf::from(r"C:\Program Files\wiliwili")];

    let moonlight = detect_single_tool(
        paths.moonlight_path.as_ref(),
        &["Moonlight.exe", "moonlight.exe"],
        &moonlight_dirs,
    );
    let mpv = detect_single_tool(paths.mpv_path.as_ref(), &["mpv.exe"], &mpv_dirs);
    let wiliwili =
        detect_single_tool(paths.wiliwili_path.as_ref(), &["wiliwili.exe"], &wili_dirs);

    vec![
        ToolStatus {
            id: "moonlight".to_string(),
            name: "Moonlight (局域网串流)".to_string(),
            installed: moonlight.is_some(),
            path: moonlight,
        },
        ToolStatus {
            id: "mpv".to_string(),
            name: "mpv (NAS 高清硬解播放器)".to_string(),
            installed: mpv.is_some(),
            path: mpv,
        },
        ToolStatus {
            id: "wiliwili".to_string(),
            name: "wiliwili (原生手柄 B站客户端)".to_string(),
            installed: wiliwili.is_some(),
            path: wiliwili,
        },
    ]
}

fn download_client(direct: bool) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("BigScreen-TV/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(8));
    let builder = if direct { builder.no_proxy() } else { builder };
    builder.build().map_err(|e| e.to_string())
}

async fn github_download(url: &str, limit: Duration) -> Result<reqwest::Response, String> {
    let mut errors = Vec::new();
    for direct in [false, true] {
        match download_client(direct)?
            .get(url)
            .timeout(limit)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        {
            Ok(response) => return Ok(response),
            Err(error) => errors.push(error.without_url().to_string()),
        }
    }
    Err(errors.join(" / "))
}

#[tauri::command]
pub async fn download_tool(
    app: AppHandle,
    tool: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<String, String> {
    let (repo, asset_match, exe_name): (&str, fn(&str) -> bool, &str) = match tool.as_str() {
        "moonlight" => (
            "moonlight-stream/moonlight-qt",
            |name| {
                let l = name.to_lowercase();
                l.contains("portable") && l.contains("x64") && l.ends_with(".zip")
            },
            "Moonlight.exe",
        ),
        "wiliwili" => (
            "xfangfang/wiliwili",
            |name| {
                let l = name.to_lowercase();
                l.contains("windows") && l.contains("x86_64") && l.ends_with(".zip")
            },
            "wiliwili.exe",
        ),
        "mpv" => (
            "shinchiro/mpv-winbuild-cmake",
            |name| {
                let l = name.to_lowercase();
                l.starts_with("mpv-x86_64") && !l.contains("v3") && (l.ends_with(".7z") || l.ends_with(".zip"))
            },
            "mpv.exe",
        ),
        _ => return Err(format!("Unsupported tool: {tool}")),
    };

    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let release: serde_json::Value = github_download(&api_url, Duration::from_secs(12))
        .await
        .map_err(|e| format!("无法查询 GitHub 发布版本：{e}"))?
        .json()
        .await
        .map_err(|_| "无法读取 GitHub 发布信息")?;

    let assets = release["assets"]
        .as_array()
        .ok_or_else(|| "GitHub release assets not found".to_string())?;
    let download_url = assets
        .iter()
        .find_map(|a| {
            let name = a["name"].as_str()?;
            if asset_match(name) {
                a["browser_download_url"].as_str().map(|s| s.to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| format!("未找到适用于 Windows x64 的 {tool} 便携压缩包"))?;

    let is_7z = download_url.to_lowercase().ends_with(".7z");
    let data_dir = app_data_dir();
    let staging = tempfile::tempdir_in(&data_dir).map_err(|e| e.to_string())?;
    let archive_path = staging.path().join(if is_7z { "tool.7z" } else { "tool.zip" });

    let resp = github_download(&download_url, Duration::from_secs(300))
        .await
        .map_err(|e| format!("无法下载 GitHub 压缩包：{e}"))?;
    let total = resp.content_length();
    let mut stream = resp.bytes_stream();
    let mut file = fs::File::create(&archive_path).map_err(|e| e.to_string())?;
    let mut downloaded: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("下载中断：{}", e.without_url()))?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        downloaded += bytes.len() as u64;
        let _ = app.emit(
            "tool:download-progress",
            DownloadProgress {
                tool: tool.clone(),
                downloaded,
                total,
                stage: "downloading".to_string(),
            },
        );
    }
    drop(file);

    let _ = app.emit(
        "tool:download-progress",
        DownloadProgress {
            tool: tool.clone(),
            downloaded,
            total,
            stage: "extracting".to_string(),
        },
    );

    let tools_dir = data_dir.join("tools").join(&tool);
    let exe_path = tauri::async_runtime::spawn_blocking(move || {
        let payload = staging.path().join("payload");
        fs::create_dir(&payload).map_err(|e| e.to_string())?;
        if is_7z {
            use std::os::windows::process::CommandExt;
            let status = std::process::Command::new("tar.exe")
                .creation_flags(0x08000000)
                .arg("-xf").arg(&archive_path)
                .arg("-C").arg(&payload)
                .status()
                .map_err(|e| format!("无法调用 tar.exe 解压 7z：{e}"))?;
            if !status.success() {
                return Err(format!("解压 7z 压缩包失败（{status}）"));
            }
        } else {
            let zip_file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
            let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| e.to_string())?;
            archive.extract(&payload).map_err(|e| e.to_string())?;
        }
        let exe = find_exe_recursive(&payload, exe_name, 0)
            .ok_or_else(|| format!("解压成功但未找到 {exe_name}"))?;
        let relative = exe.strip_prefix(&payload).map_err(|e| e.to_string())?;
        fs::create_dir_all(&tools_dir).map_err(|e| e.to_string())?;
        let installed = tools_dir.join(uuid::Uuid::new_v4().to_string());
        fs::rename(&payload, &installed).map_err(|e| e.to_string())?;
        Ok::<_, String>(installed.join(relative).to_string_lossy().into_owned())
    }).await.map_err(|e| e.to_string())??;

    {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        match tool.as_str() {
            "moonlight" => cfg.tools.moonlight_path = Some(exe_path.clone()),
            "mpv" => cfg.tools.mpv_path = Some(exe_path.clone()),
            "wiliwili" => cfg.tools.wiliwili_path = Some(exe_path.clone()),
            _ => {}
        }
        save_config_to_disk(&cfg)?;
    }

    let _ = app.emit(
        "tool:download-progress",
        DownloadProgress {
            tool,
            downloaded,
            total,
            stage: "done".to_string(),
        },
    );

    Ok(exe_path)
}
