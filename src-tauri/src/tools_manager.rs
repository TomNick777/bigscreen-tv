use crate::config::{app_data_dir, save_config_to_disk, ConfigState};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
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

    for dir in extra_dirs {
        for exe in exe_names {
            let candidate = dir.join(exe);
            if candidate.exists() {
                return Some(candidate.to_string_lossy().to_string());
            }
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

    None
}

#[tauri::command]
pub fn detect_tools(cfg_state: State<'_, ConfigState>) -> Result<Vec<ToolStatus>, String> {
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    let tools = inspect_tools(&cfg.tools);
    if let Some(moonlight) = tools.iter().find(|t| t.id == "moonlight") {
        cfg.tools.moonlight_path = moonlight.path.clone();
    }
    if let Some(apollo) = tools.iter().find(|t| t.id == "apollo") {
        cfg.tools.apollo_path = apollo.path.clone();
    }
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

pub fn bundled_streaming_root() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidates = [
        exe_dir.join("resources").join("streaming"),
        exe_dir.join("streaming"),
        exe_dir.join("..").join("..").join("resources").join("streaming"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

pub fn inspect_tools(paths: &crate::config::ToolPaths) -> Vec<ToolStatus> {
    let mut moonlight_dirs = Vec::new();
    let mut apollo_dirs = Vec::new();
    if let Some(root) = bundled_streaming_root() {
        moonlight_dirs.push(root.join("moonlight"));
        apollo_dirs.push(root.join("apollo"));
    }
    moonlight_dirs.push(PathBuf::from(r"C:\Program Files\Moonlight Game Streaming Project"));
    moonlight_dirs.push(PathBuf::from(r"C:\Program Files (x86)\Moonlight Game Streaming Project"));
    let moonlight = detect_single_tool(
        paths.moonlight_path.as_ref(),
        &["Moonlight.exe", "moonlight.exe"],
        &moonlight_dirs,
    );
    apollo_dirs.push(PathBuf::from(r"C:\Program Files\Apollo"));
    apollo_dirs.push(PathBuf::from(r"C:\Program Files\Sunshine"));
    let apollo = detect_single_tool(
        paths.apollo_path.as_ref(),
        &["sunshine.exe", "Sunshine.exe"],
        &apollo_dirs,
    );
    vec![
        ToolStatus {
            id: "moonlight".to_string(),
            name: "Moonlight (串流客户端)".to_string(),
            installed: moonlight.is_some(),
            path: moonlight,
        },
        ToolStatus {
            id: "apollo".to_string(),
            name: "Apollo (串流主机引擎 / Sunshine)".to_string(),
            installed: apollo.is_some(),
            path: apollo,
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

fn extract_release_assets_from_html(html: &str, repo: &str) -> Vec<(String, String)> {
    let prefix = format!("/{repo}/releases/download/");
    let mut results = Vec::new();
    let mut search = html;
    while let Some(pos) = search.find(&prefix) {
        let rest = &search[pos..];
        let end = rest
            .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r'))
            .unwrap_or(rest.len());
        let rel = &rest[..end];
        if let Some(name) = rel.rsplit('/').next().filter(|n| !n.is_empty()) {
            let url = format!("https://github.com{rel}");
            if !results.iter().any(|(_, existing)| existing == &url) {
                results.push((name.to_string(), url));
            }
        }
        search = &rest[end..];
    }
    results
}

async fn list_github_release_assets(repo: &str) -> Result<Vec<(String, String)>, String> {
    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    if let Ok(resp) = github_download(&api_url, Duration::from_secs(12)).await {
        if let Ok(release) = resp.json::<serde_json::Value>().await {
            if let Some(assets) = release["assets"].as_array() {
                let list: Vec<(String, String)> = assets
                    .iter()
                    .filter_map(|a| {
                        Some((
                            a["name"].as_str()?.to_string(),
                            a["browser_download_url"].as_str()?.to_string(),
                        ))
                    })
                    .collect();
                if !list.is_empty() {
                    return Ok(list);
                }
            }
        }
    }

    // Fallback to GitHub web release page (avoids anonymous API 60 req/hr rate limit)
    let latest_url = format!("https://github.com/{repo}/releases/latest");
    let latest_resp = github_download(&latest_url, Duration::from_secs(15))
        .await
        .map_err(|e| format!("无法查询 GitHub 发布版本（{repo}）：{e}"))?;
    let final_url = latest_resp.url().to_string();
    let tag = final_url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && *s != "latest")
        .ok_or_else(|| format!("无法解析 {repo} 最新版本标签"))?
        .to_string();
    let expanded_url = format!("https://github.com/{repo}/releases/expanded_assets/{tag}");
    let html = github_download(&expanded_url, Duration::from_secs(15))
        .await
        .map_err(|e| format!("无法读取 {repo} 附件列表：{e}"))?
        .text()
        .await
        .map_err(|e| format!("读取 {repo} 附件页面失败：{e}"))?;
    let assets = extract_release_assets_from_html(&html, repo);
    if assets.is_empty() {
        return Err(format!("未在 {repo} ({tag}) 中找到任何发布附件"));
    }
    Ok(assets)
}

fn match_portable_zip_asset(tool: &str, assets: &[(String, String)]) -> Option<String> {
    if tool == "apollo" {
        let is_win_x64_zip = |name: &str| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".zip")
                && !lower.contains("arm64")
                && !lower.contains("aarch64")
                && (lower.contains("windows") || lower.contains("win"))
                && (lower.contains("amd64") || lower.contains("x64") || lower.contains("x86_64"))
        };
        assets
            .iter()
            .find(|(name, _)| {
                let lower = name.to_ascii_lowercase();
                is_win_x64_zip(name) && (lower.contains("portable") || lower.contains("lite"))
            })
            .or_else(|| assets.iter().find(|(name, _)| is_win_x64_zip(name)))
            .map(|(_, url)| url.clone())
    } else {
        assets
            .iter()
            .find(|(name, _)| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with(".zip")
                    && lower.contains("portable")
                    && lower.contains("x64")
                    && !lower.contains("arm64")
            })
            .map(|(_, url)| url.clone())
    }
}

#[tauri::command]
pub async fn download_tool(
    app: AppHandle,
    tool: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<String, String> {
    let (repos, target_exe): (&[&str], &str) = match tool.as_str() {
        "moonlight" => (&["moonlight-stream/moonlight-qt"], "Moonlight.exe"),
        "apollo" => {
            return Err("请使用串流页的「一键完成本机准备」或从 github.com/ClassicOldSong/Apollo/releases 安装。".into())
        }
        _ => return Err(format!("Unsupported tool: {tool}")),
    };

    let mut download_url = None;
    let mut last_error = None;
    for repo in repos {
        match list_github_release_assets(repo).await {
            Ok(assets) => {
                if let Some(url) = match_portable_zip_asset(&tool, &assets) {
                    download_url = Some(url);
                    break;
                }
            }
            Err(err) => {
                last_error = Some(err);
            }
        }
    }
    let download_url = download_url.ok_or_else(|| {
        last_error.unwrap_or_else(|| format!("未找到适用于 Windows x64 的 {tool} 便携压缩包"))
    })?;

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
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("下载中断：{}", e.without_url()))?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        downloaded += bytes.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(100) || total.is_some_and(|t| downloaded >= t) {
            last_emit = Instant::now();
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
    let target_exe_owned = target_exe.to_string();
    let exe_path = tauri::async_runtime::spawn_blocking(move || {
        let payload = staging.path().join("payload");
        fs::create_dir(&payload).map_err(|e| e.to_string())?;
        let zip_file = fs::File::open(&archive_path).map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| e.to_string())?;
        archive.extract(&payload).map_err(|e| e.to_string())?;
        let exe = find_exe_recursive(&payload, &target_exe_owned, 0)
            .ok_or_else(|| format!("解压成功但未找到 {target_exe_owned}"))?;
        let relative = exe.strip_prefix(&payload).map_err(|e| e.to_string())?;
        fs::create_dir_all(&tools_dir).map_err(|e| e.to_string())?;
        let installed = tools_dir.join(uuid::Uuid::new_v4().to_string());
        fs::rename(&payload, &installed).map_err(|e| e.to_string())?;
        prune_old_tool_dirs(&tools_dir, &installed);
        Ok::<_, String>(installed.join(relative).to_string_lossy().into_owned())
    }).await.map_err(|e| e.to_string())??;

    {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        if tool == "apollo" {
            cfg.tools.apollo_path = Some(exe_path.clone());
        } else {
            cfg.tools.moonlight_path = Some(exe_path.clone());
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

fn prune_old_tool_dirs(tools_dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(tools_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path != keep && path.is_dir() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_sunshine_windows_amd64_lite_and_moonlight_portable_zips() {
        let sunshine_assets = vec![
            (
                "Sunshine-Windows-ARM64-lite.zip".into(),
                "https://github.com/LizardByte/Sunshine/releases/download/v1/Sunshine-Windows-ARM64-lite.zip".into(),
            ),
            (
                "Sunshine-Windows-AMD64-lite.zip".into(),
                "https://github.com/LizardByte/Sunshine/releases/download/v1/Sunshine-Windows-AMD64-lite.zip".into(),
            ),
        ];
        assert_eq!(
            match_portable_zip_asset("apollo", &sunshine_assets).as_deref(),
            Some("https://github.com/LizardByte/Sunshine/releases/download/v1/Sunshine-Windows-AMD64-lite.zip")
        );

        let apollo_only_exe = vec![(
            "Apollo-0.4.6.exe".into(),
            "https://github.com/ClassicOldSong/Apollo/releases/download/v0.4.6/Apollo-0.4.6.exe".into(),
        )];
        assert_eq!(match_portable_zip_asset("apollo", &apollo_only_exe), None);

        let moonlight_assets = vec![
            (
                "MoonlightPortable-arm64-6.2.0.zip".into(),
                "https://github.com/moonlight-stream/moonlight-qt/releases/download/v6.2.0/MoonlightPortable-arm64-6.2.0.zip".into(),
            ),
            (
                "MoonlightPortable-x64-6.2.0.zip".into(),
                "https://github.com/moonlight-stream/moonlight-qt/releases/download/v6.2.0/MoonlightPortable-x64-6.2.0.zip".into(),
            ),
        ];
        assert_eq!(
            match_portable_zip_asset("moonlight", &moonlight_assets).as_deref(),
            Some("https://github.com/moonlight-stream/moonlight-qt/releases/download/v6.2.0/MoonlightPortable-x64-6.2.0.zip")
        );
    }

    #[test]
    fn extracts_release_assets_from_github_expanded_html() {
        let html = r#"<a href="/LizardByte/Sunshine/releases/download/v2026/Sunshine-Windows-AMD64-lite.zip">zip</a>"#;
        let assets = extract_release_assets_from_html(html, "LizardByte/Sunshine");
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].0, "Sunshine-Windows-AMD64-lite.zip");
        assert_eq!(
            assets[0].1,
            "https://github.com/LizardByte/Sunshine/releases/download/v2026/Sunshine-Windows-AMD64-lite.zip"
        );
    }

    #[test]
    fn prunes_previous_tool_install_directories() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old-version");
        let keep = dir.path().join("new-version");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&keep).unwrap();
        fs::write(old.join("stale.bin"), b"old").unwrap();
        fs::write(keep.join("fresh.bin"), b"new").unwrap();

        prune_old_tool_dirs(dir.path(), &keep);

        assert!(!old.exists());
        assert!(keep.join("fresh.bin").is_file());
    }
}
