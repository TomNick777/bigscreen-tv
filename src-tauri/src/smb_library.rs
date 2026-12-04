use crate::config::{ConfigState, NetworkShareKind};
use crate::media_scrape::MediaScraper;
use crate::nas_media::{is_video_file, webdav_playback, webdav_target, MediaItem, VideoSize};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};
use tokio::{process::Command, sync::Semaphore, time::timeout};

static VIDEO_PROCESSES: Semaphore = Semaphore::const_new(3);

static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?x)[\s.\[(（]+((?:19|20)\d\d)(?:[\s.\])）]|$).*").unwrap());
static EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:S(\d{1,3})[ ._-]*E(\d{1,4})|第\s*(\d{1,4})\s*[集话話])").unwrap());
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:(?:season[ ._-]*|s|第\s*)(\d+)(?:\s*季)?|第.+季|specials)$").unwrap());
static NUMBERED_EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:ep?[ ._-]*)?(\d{1,4})(?:[ ._-]+|$)").unwrap());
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

pub(crate) fn series_folder(directory: &Path) -> Option<&Path> {
    if directory.file_name().is_some_and(|name| SEASON.is_match(&name.to_string_lossy())) {
        directory.parent()
    } else {
        Some(directory)
    }
}

pub(crate) fn scan(root: &Path) -> Result<Vec<MediaItem>, String> {
    let mut pending = vec![(root.to_owned(), None)];
    let mut items = Vec::new();
    while let Some((dir, inherited_art)) = pending.pop() {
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
        let (inherited_poster, inherited_backdrop) = inherited_art.unwrap_or_default();
        let folder_poster = artwork(&files, "poster")
            .or_else(|| artwork(&files, "folder"))
            .or(inherited_poster);
        let folder_backdrop = artwork(&files, "fanart")
            .or_else(|| artwork(&files, "backdrop"))
            .or(inherited_backdrop);
        for child in children {
            let season = child
                .file_name()
                .is_some_and(|n| SEASON.is_match(&n.to_string_lossy()));
            pending.push((
                child,
                season.then(|| (folder_poster.clone(), folder_backdrop.clone())),
            ));
        }
        for (path, updated_at) in videos {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let folder_name = dir.file_name().unwrap_or_default().to_string_lossy();
            let folder_season = SEASON.captures(&folder_name);
            let ep = EPISODE.captures(&stem);
            let episode = ep.is_some() || folder_season.is_some();
            let season_number = ep.as_ref().and_then(|ep| ep.get(1)?.as_str().parse().ok())
                .or_else(|| folder_season.as_ref().and_then(|season| season.get(1)?.as_str().parse().ok()))
                .or_else(|| folder_name.eq_ignore_ascii_case("specials").then_some(0))
                .or_else(|| (episode && folder_season.is_none()).then_some(1));
            let numbered = folder_season.as_ref().and_then(|_| NUMBERED_EPISODE.captures(&stem));
            let episode_number = ep.as_ref().and_then(|ep| ep.get(2).or_else(|| ep.get(3))?.as_str().parse().ok())
                .or_else(|| numbered.as_ref().and_then(|number| number.get(1)?.as_str().parse().ok()));
            let (mut poster_title, mut poster_year) = title_year(&stem);
            let mut series_id = None;
            if episode {
                let folder = series_folder(&dir);
                let from_folder = folder
                    .and_then(Path::file_name)
                    .map(|s| title_year(&s.to_string_lossy()))
                    .filter(|(s, y)| !s.is_empty() && (folder_season.is_some() || y.is_some()));
                if from_folder.is_some() {
                    series_id = folder.map(|folder| folder.to_string_lossy().into_owned());
                }
                let from_stem = ep
                    .as_ref()
                    .and_then(|ep| ep.get(0))
                    .map(|m| title_year(&stem[..m.start()]))
                    .filter(|(s, _)| !s.is_empty());
                if let Some((s, y)) = from_folder.or(from_stem) {
                    poster_title = s;
                    poster_year = y;
                }
            }
            let file_poster = || artwork(&files, &format!("{stem}-poster")).or_else(|| artwork(&files, &stem));
            let poster_url = if episode { folder_poster.clone().or_else(file_poster) } else { file_poster().or_else(|| folder_poster.clone()) }
                .map(|path| path.to_string_lossy().into_owned());
            let thumbnail_url = episode.then(|| artwork(&files, &format!("{stem}-thumb")).or_else(|| artwork(&files, &stem)))
                .flatten().map(|path| path.to_string_lossy().into_owned());
            let backdrop_url = artwork(&files, &format!("{stem}-fanart"))
                .or_else(|| artwork(&files, &format!("{stem}-backdrop")))
                .or_else(|| folder_backdrop.clone())
                .map(|p| p.to_string_lossy().into_owned());
            let stream_url = path.to_string_lossy().into_owned();
            let episode_title = episode.then(|| {
                let suffix = ep.as_ref().or(numbered.as_ref()).and_then(|number| number.get(0))
                    .map(|number| &stem[number.end()..]).unwrap_or(&stem);
                let title = RELEASE.replace(suffix, "").replace('.', " ");
                let title = title.trim_matches([' ', '-', '_', '[', ']']);
                if title.is_empty() {
                    episode_number.map_or_else(|| stem.to_string(), |number| format!("第 {number} 集"))
                } else {
                    title.to_owned()
                }
            });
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
                series_id,
                season_number,
                episode_number,
                episode_title,
                duration_seconds: None,
                thumbnail_url,
                video_size: None,
                poster_title: Some(poster_title),
                poster_year,
                poster_url,
                stream_url,
                updated_at,
                overview: None,
                backdrop_url,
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
    let share = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.network_shares
            .iter()
            .find(|s| s.id == share_id && matches!(s.kind, NetworkShareKind::Smb))
            .cloned()
            .ok_or("找不到 SMB 共享")?
    };
    let handle = app.clone();
    let mut items = tauri::async_runtime::spawn_blocking(move || {
        crate::smb_connection::connect(&share)?;
        let items = scan(Path::new(&share.path))?;
        for path in items
            .iter()
            .flat_map(|it| [&it.poster_url, &it.backdrop_url, &it.thumbnail_url].into_iter().flatten())
            .collect::<HashSet<_>>()
        {
            handle.asset_protocol_scope()
                .allow_file(path)
                .map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(items)
    })
    .await
    .map_err(|e| e.to_string())??;
    app.state::<MediaScraper>().apply_artwork(&share_id, &mut items);
    Ok(items)
}

#[tauri::command]
pub async fn media_frame(
    app: AppHandle,
    path: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<String, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let path = smb_video_path(&path, &cfg_state).await?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|e| e.to_string())?;
    let mut hash = DefaultHasher::new();
    (path.as_os_str(), meta.len(), meta.modified().ok()).hash(&mut hash);
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("media-frames-v2");
    let image = cache.join(format!("{:016x}.jpg", hash.finish()));
    if !image.is_file() {
        let _permit = VIDEO_PROCESSES.acquire().await.map_err(|e| e.to_string())?;
        if !image.is_file() {
            tokio::fs::create_dir_all(&cache)
                .await
                .map_err(|e| e.to_string())?;
            let frame = match extract_frame(&path, "300").await {
                Ok(frame) => frame,
                Err(_) => extract_frame(&path, "0").await?,
            };
            let mut temp = tempfile::NamedTempFile::new_in(&cache).map_err(|e| e.to_string())?;
            std::io::Write::write_all(&mut temp, &frame).map_err(|e| e.to_string())?;
            temp.persist(&image).map_err(|e| e.to_string())?;
        }
    }
    app.asset_protocol_scope()
        .allow_file(&image)
        .map_err(|e| e.to_string())?;
    Ok(image.to_string_lossy().into_owned())
}

async fn smb_video_path(path: &str, cfg_state: &ConfigState) -> Result<PathBuf, String> {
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
    Ok(path)
}

fn video_command(exe: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

async fn extract_frame(path: &Path, seek: &str) -> Result<Vec<u8>, String> {
    let mut cmd = video_command("ffmpeg");
    cmd.args(["-nostdin", "-loglevel", "error", "-ss", seek, "-i"])
        .arg(path)
        .args([
            "-map", "0:V:0", "-frames:v", "1", "-vf", "scale=480:-2",
            "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1",
        ]);
    let output = timeout(Duration::from_secs(12), cmd.output())
        .await
        .map_err(|_| "生成缩略图超时")?
        .map_err(|e| e.to_string())?;
    if output.status.success() && !output.stdout.is_empty() {
        Ok(output.stdout)
    } else {
        Err("未能提取视频帧".into())
    }
}

async fn probe_video(path: &std::ffi::OsStr) -> Option<VideoSize> {
    #[derive(serde::Deserialize)]
    struct Probe {
        streams: Vec<VideoSize>,
    }

    let mut cmd = video_command("ffprobe");
    cmd.args([
        "-v", "error", "-select_streams", "V:0", "-show_entries", "stream=width,height",
        "-of", "json", "-i",
    ]).arg(path);
    let output = timeout(Duration::from_secs(10), cmd.output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let result: Probe = serde_json::from_slice(&output.stdout).ok()?;
    let size = result.streams.first()?;
    VideoSize::new(size.width, size.height)
}

#[tauri::command]
pub async fn probe_file_video(
    path: String,
    webdav_share_id: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Option<VideoSize>, String> {
    let _permit = VIDEO_PROCESSES.acquire().await.map_err(|e| e.to_string())?;
    let Some(id) = webdav_share_id else {
        let path = smb_video_path(&path, &cfg_state).await?;
        return Ok(probe_video(path.as_os_str()).await);
    };
    let share = cfg_state.0.lock().map_err(|e| e.to_string())?
        .network_shares.iter()
        .find(|s| s.id == id && s.kind == NetworkShareKind::WebDav)
        .cloned()
        .ok_or("找不到 WebDAV 共享")?;
    let url = webdav_target(&share, &path)?;
    if !is_video_file(url.path()) {
        return Err("无法读取此文件的视频分辨率".into());
    }
    let (target, task) = webdav_playback(url, share.username, share.password).await?;
    let result = probe_video(std::ffi::OsStr::new(&target)).await;
    task.abort();
    Ok(result)
}
