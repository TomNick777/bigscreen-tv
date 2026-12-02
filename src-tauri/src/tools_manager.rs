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
    let _ = save_config_to_disk(&cfg);
    Ok(tools)
}

pub fn resolve_moonlight_exe(cfg_state: &ConfigState) -> Result<String, String> {
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    if let Some(path) = cfg.tools.moonlight_path.as_ref() {
        if Path::new(path).exists() {
            return Ok(path.clone());
        }
    }
    let detected = inspect_tools(&cfg.tools)
        .into_iter()
        .find(|t| t.id == "moonlight")
        .and_then(|t| t.path);
    if let Some(path) = detected {
        cfg.tools.moonlight_path = Some(path.clone());
        let _ = save_config_to_disk(&cfg);
        return Ok(path);
    }
    Err("未检测到 Moonlight 串流客户端，请先在「设置 → 集成工具」中检测或一键下载 Moonlight".into())
}

pub fn inspect_tools(paths: &crate::config::ToolPaths) -> Vec<ToolStatus> {
    let moonlight_dirs = vec![
        PathBuf::from(r"C:\Program Files\Moonlight Game Streaming Project"),
        PathBuf::from(r"C:\Program Files (x86)\Moonlight Game Streaming Project"),
    ];
    let moonlight = detect_single_tool(
        paths.moonlight_path.as_ref(),
        &["Moonlight.exe", "moonlight.exe"],
        &moonlight_dirs,
    );
    vec![ToolStatus {
        id: "moonlight".to_string(),
        name: "Moonlight (局域网串流)".to_string(),
        installed: moonlight.is_some(),
        path: moonlight,
    }]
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
    if tool != "moonlight" {
        return Err(format!("Unsupported tool: {tool}"));
    }
    let api_url = "https://api.github.com/repos/moonlight-stream/moonlight-qt/releases/latest";
    let release: serde_json::Value = github_download(api_url, Duration::from_secs(12))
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
            let name = a["name"].as_str()?.to_ascii_lowercase();
            if name.contains("portable") && name.contains("x64") && name.ends_with(".zip") {
                a["browser_download_url"].as_str().map(|s| s.to_string())
            } else {
                None
            }
        })
        .ok_or_else(|| format!("未找到适用于 Windows x64 的 {tool} 便携压缩包"))?;

    let data_dir = app_data_dir();
    let staging = tempfile::tempdir_in(&data_dir).map_err(|e| e.to_string())?;
    let archive_path = staging.path().join("tool.zip");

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
        let zip_file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| e.to_string())?;
        archive.extract(&payload).map_err(|e| e.to_string())?;
        let exe = find_exe_recursive(&payload, "Moonlight.exe", 0)
            .ok_or("解压成功但未找到 Moonlight.exe")?;
        let relative = exe.strip_prefix(&payload).map_err(|e| e.to_string())?;
        fs::create_dir_all(&tools_dir).map_err(|e| e.to_string())?;
        let installed = tools_dir.join(uuid::Uuid::new_v4().to_string());
        fs::rename(&payload, &installed).map_err(|e| e.to_string())?;
        Ok::<_, String>(installed.join(relative).to_string_lossy().into_owned())
    }).await.map_err(|e| e.to_string())??;

    {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.tools.moonlight_path = Some(exe_path.clone());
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
