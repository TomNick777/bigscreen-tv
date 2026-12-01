use crate::config::{ConfigState, NetworkShareKind};
use crate::nas_media::{is_video_file, MediaItem};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?x)[\s.\[(（]+((?:19|20)\d\d)(?:[\s.\])）]|$).*").unwrap());
static EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:S\d{1,3}[ ._-]*E\d{1,4}|第\s*\d+\s*[集话話])").unwrap());
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:season[ ._-]*\d+|s\d+|第.+季|specials)$").unwrap());
static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[ ._-]+(?:2160p|1080p|720p|bluray|blu-ray|web-dl|webrip|remux)\b.*").unwrap()
});

fn title_year(name: &str) -> (String, Option<String>) {
    let year = YEAR.captures(name);
    let title = year
        .as_ref()
        .and_then(|c| c.get(0))
        .map_or(name, |m| &name[..m.start()]);
    let title = RELEASE.replace(title, "").replace('.', " ");
    (
        title.trim_matches([' ', '-', '_']).to_owned(),
        year.map(|c| c[1].to_owned()),
    )
}

fn artwork(files: &HashMap<String, PathBuf>, stem: &str) -> Option<PathBuf> {
    ["jpg", "jpeg", "png", "webp"].iter().find_map(|ext| {
        files
            .get(&format!("{}.{ext}", stem.to_lowercase()))
            .cloned()
    })
}

fn scan(root: &Path) -> Result<Vec<MediaItem>, String> {
    let mut pending = vec![(root.to_owned(), None::<PathBuf>)];
    let mut items = Vec::new();
    while let Some((dir, inherited_poster)) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if dir == root => {
                return Err(format!("无法读取 SMB 共享 {}：{error}", dir.display()))
            }
            Err(_) => continue,
        };
        let mut files = HashMap::new();
        let mut children = Vec::new();
        let mut videos = Vec::new();
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            // A junction can point back into the same library or outside the configured share.
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                if !name.starts_with(['.', '#', '$', '@'])
                    && !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "extras" | "extrafanart" | "trailers" | "system volume information"
                    )
                {
                    children.push(entry.path());
                }
            } else if is_video_file(&name) {
                let updated = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                videos.push((entry.path(), updated));
            } else {
                files.insert(name.to_lowercase(), entry.path());
            }
        }
        let folder_art = artwork(&files, "poster")
            .or_else(|| artwork(&files, "folder"))
            .or(inherited_poster);
        for child in children {
            let season = child
                .file_name()
                .is_some_and(|n| SEASON.is_match(&n.to_string_lossy()));
            pending.push((child, if season { folder_art.clone() } else { None }));
        }
        for (path, updated_at) in videos {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let season_dir = dir
                .file_name()
                .is_some_and(|n| SEASON.is_match(&n.to_string_lossy()));
            let ep = EPISODE.find(&stem);
            let episode = ep.is_some() || season_dir;
            let (mut poster_title, mut poster_year) = title_year(&stem);
            if episode {
                let folder = if season_dir {
                    dir.parent()
                } else {
                    Some(dir.as_path())
                };
                let from_folder = folder
                    .and_then(Path::file_name)
                    .map(|s| title_year(&s.to_string_lossy()));
                let from_stem = ep
                    .as_ref()
                    .map(|m| title_year(&stem[..m.start()]))
                    .filter(|(s, _)| !s.is_empty());
                if let Some((s, y)) = from_folder
                    .filter(|(s, y)| !s.is_empty() && (season_dir || y.is_some()))
                    .or(from_stem)
                {
                    poster_title = s;
                    poster_year = y;
                }
            }
            let poster_url = artwork(&files, &format!("{stem}-poster"))
                .or_else(|| artwork(&files, &stem))
                .or_else(|| folder_art.clone())
                .map(|p| p.to_string_lossy().into_owned());
            let stream_url = path.to_string_lossy().into_owned();
            items.push(MediaItem {
                id: stream_url.clone(),
                title: if episode && !stem.contains(&poster_title) {
                    format!("{poster_title} · {stem}")
                } else if episode {
                    stem.into_owned()
                } else {
                    poster_title.clone()
                },
                series_title: episode.then(|| poster_title.clone()),
                poster_title: Some(poster_title),
                poster_year,
                poster_url,
                stream_url,
                updated_at,
                overview: None,
                backdrop_url: None,
                resume_seconds: 0.0,
                item_type: if episode { "Episode" } else { "Movie" }.into(),
            });
        }
    }
    items.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(items)
}

#[tauri::command]
pub async fn fetch_smb_media(
    app: AppHandle,
    share_id: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<MediaItem>, String> {
    let root = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.network_shares
            .iter()
            .find(|s| s.id == share_id && matches!(s.kind, NetworkShareKind::Smb))
            .map(|s| PathBuf::from(&s.path))
            .ok_or("找不到 SMB 共享")?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let items = scan(&root)?;
        for path in items
            .iter()
            .filter_map(|it| it.poster_url.as_ref())
            .collect::<HashSet<_>>()
        {
            app.asset_protocol_scope()
                .allow_file(path)
                .map_err(|e| e.to_string())?;
        }
        Ok(items)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn lookup_media_poster(
    title: String,
    year: Option<String>,
    episode: bool,
) -> Result<Option<String>, String> {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .user_agent("BigScreenTV/0.1 (desktop media library)")
            .timeout(Duration::from_secs(6))
            .build()
            .expect("HTTP client")
    });
    let kind = if episode { "电视剧" } else { "电影" };
    let mut candidates = vec![title.clone(), format!("{title} ({kind})")];
    if let Some(y) = &year {
        candidates.push(format!("{title} ({y}年{kind})"));
    }
    let names = candidates.join("|");
    let pages: serde_json::Value = CLIENT
        .get("https://zh.wikipedia.org/w/api.php")
        .query(&[
            ("action", "query"),
            ("prop", "pageimages|description"),
            ("pilicense", "any"),
            ("pithumbsize", "480"),
            ("redirects", "1"),
            ("converttitles", "1"),
            ("format", "json"),
            ("formatversion", "2"),
            ("titles", names.as_str()),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let Some(rows) = pages["query"]["pages"].as_array() else {
        return Err("海报服务暂时不可用".into());
    };
    let markers: &[&str] = if episode {
        &["剧", "劇", "电视", "電視", "動畫", "动画", "影集", "series"]
    } else {
        &["电影", "電影", "動畫片", "动画片", "film"]
    };
    let mut best = None;
    for page in rows {
        let detail = format!(
            "{} {}",
            page["title"].as_str().unwrap_or_default(),
            page["description"].as_str().unwrap_or_default()
        );
        if !markers.iter().any(|word| detail.contains(word)) {
            continue;
        }
        let thumbnail = &page["thumbnail"];
        let Some(url) = thumbnail["source"].as_str() else {
            continue;
        };
        if !url.starts_with("https://")
            || thumbnail["width"].as_i64() >= thumbnail["height"].as_i64()
        {
            continue;
        }
        let exact_year = year.as_ref().is_some_and(|y| detail.contains(y));
        if exact_year {
            return Ok(Some(url.to_owned()));
        }
        static DATED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(19|20)\d{2}").unwrap());
        if year.is_some() && DATED.is_match(&detail) {
            continue;
        }
        best = Some(url.to_owned());
    }
    Ok(best)
}

#[tauri::command]
pub async fn media_frame(
    app: AppHandle,
    path: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<String, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::process::Stdio;
    let roots: Vec<_> = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .network_shares
        .iter()
        .filter(|s| matches!(s.kind, NetworkShareKind::Smb))
        .map(|s| PathBuf::from(&s.path))
        .collect();
    let path = tokio::fs::canonicalize(path)
        .await
        .map_err(|e| e.to_string())?;
    let mut allowed = false;
    for root in roots {
        if let Ok(root) = tokio::fs::canonicalize(root).await {
            if path.starts_with(root) {
                allowed = true;
                break;
            }
        }
    }
    if !allowed || !is_video_file(&path.to_string_lossy()) {
        return Err("视频不在已绑定的 SMB 媒体库内".into());
    }
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| e.to_string())?;
    let mut hash = DefaultHasher::new();
    (path.as_os_str(), meta.len(), meta.modified().ok()).hash(&mut hash);
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("media-frames");
    let image = cache.join(format!("{:016x}.jpg", hash.finish()));
    if !image.is_file() {
        tokio::fs::create_dir_all(&cache)
            .await
            .map_err(|e| e.to_string())?;
        let mut cmd = tokio::process::Command::new("ffmpeg");
        cmd.creation_flags(0x08000000)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .args(["-nostdin", "-loglevel", "error", "-ss", "3", "-i"])
            .arg(&path)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                "scale=480:-2",
                "-f",
                "image2pipe",
                "-c:v",
                "mjpeg",
                "pipe:1",
            ]);
        let output = tokio::time::timeout(Duration::from_secs(12), cmd.output())
            .await
            .map_err(|_| "生成缩略图超时")?
            .map_err(|e| e.to_string())?;
        if !output.status.success() || output.stdout.is_empty() {
            return Err("未能提取视频帧".into());
        }
        tokio::fs::write(&image, output.stdout)
            .await
            .map_err(|e| e.to_string())?;
    }
    app.asset_protocol_scope()
        .allow_file(&image)
        .map_err(|e| e.to_string())?;
    Ok(image.to_string_lossy().into_owned())
}
