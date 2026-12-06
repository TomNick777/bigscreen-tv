use crate::config::{write_json_atomic, ConfigState, MediaServer, NetworkShareKind};
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use crate::libvlc_engine::{
    path_to_file_uri, LibVlc, Player, PlayerChapter, PlayerPhase, PlayerStatus, PlayerTrack,
    PlayerTrackList, TrackKind,
};
use crate::nas_media::{is_subtitle_file, is_video_file, webdav_playback_with_subtitles, webdav_target};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{sync::oneshot, task::JoinHandle};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SetWindowPos, HWND_TOP, SWP_NOACTIVATE, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOACTIVATE, WS_VISIBLE,
};

static LIBVLC: OnceLock<Result<LibVlc, String>> = OnceLock::new();

#[derive(Clone, Copy, Deserialize)]
pub struct VideoBounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

struct VideoSurface {
    app: AppHandle,
    hwnd: usize,
}

impl VideoSurface {
    async fn create(app: &AppHandle, bounds: VideoBounds) -> Result<Self, String> {
        let (send, receive) = oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let result = (|| {
                let window = handle.get_webview_window("main").ok_or("主界面未就绪")?;
                let parent = HWND(window.hwnd().map_err(|e| e.to_string())?.0.cast());
                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE,
                        w!("STATIC"),
                        w!(""),
                        WS_CHILD
                            | WS_CLIPCHILDREN
                            | WS_CLIPSIBLINGS
                            | WS_DISABLED
                            | WS_VISIBLE
                            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(4), // SS_BLACKRECT
                        bounds.x,
                        bounds.y,
                        bounds.width.max(1),
                        bounds.height.max(1),
                        parent,
                        None,
                        None,
                        None,
                    )
                }
                .map_err(|e| format!("无法创建视频画面：{e}"))?;
                Ok::<_, String>(Self {
                    app: handle,
                    hwnd: hwnd.0 as usize,
                })
            })();
            let _ = send.send(result);
        })
        .map_err(|e| e.to_string())?;
        receive.await.map_err(|_| "无法创建视频画面")?
    }

    fn resize(&self, bounds: VideoBounds) -> Result<(), String> {
        let hwnd = self.hwnd;
        self.app
            .run_on_main_thread(move || unsafe {
                let _ = SetWindowPos(
                    HWND(hwnd as _),
                    HWND_TOP,
                    bounds.x,
                    bounds.y,
                    bounds.width.max(1),
                    bounds.height.max(1),
                    SWP_NOACTIVATE,
                );
            })
            .map_err(|e| e.to_string())
    }
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        let hwnd = self.hwnd;
        let _ = self.app.run_on_main_thread(move || unsafe {
            let _ = DestroyWindow(HWND(hwnd as _));
        });
    }
}

#[derive(Deserialize)]
struct PlaybackReplacement {
    item_id: String,
    ended_only: bool,
}

#[derive(Deserialize)]
pub struct PlaybackRequest {
    source_id: String,
    item_id: String,
    path: String,
    title: String,
    resume_seconds: f64,
    replacement: Option<PlaybackReplacement>,
    is_episode: Option<bool>,
    series_key: Option<String>,
    bounds: VideoBounds,
}

struct ServerPlaybackTarget {
    server: MediaServer,
    item_id: String,
    last_reported: Instant,
}

struct VideoSource {
    target: String,
    local: bool,
    relay: Option<JoinHandle<()>>,
    external_subtitles: Vec<String>,
    server: Option<MediaServer>,
}

fn find_local_subtitles(video_path: &Path) -> Vec<String> {
    let Some(parent) = video_path.parent() else {
        return Vec::new();
    };
    let stem = video_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut found = Vec::new();
    let mut scan_dir = |dir: &Path, match_any: bool| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if !is_subtitle_file(&name) {
                continue;
            }
            let matches_stem = !stem.is_empty()
                && (name.starts_with(&stem)
                    || path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase().contains(&stem))
                        .unwrap_or(false));
            if matches_stem || match_any {
                if let Some(uri) = path_to_file_uri(&path) {
                    if !found.contains(&uri) {
                        found.push(uri);
                    }
                }
            }
        }
    };
    scan_dir(parent, false);
    for sub_dir in ["Subs", "Subtitles", "subs", "subtitles"] {
        let candidate = parent.join(sub_dir);
        if candidate.is_dir() {
            scan_dir(&candidate, true);
        }
    }
    found.truncate(12);
    found
}

impl VideoSource {
    async fn resolve(request: &PlaybackRequest, state: &ConfigState) -> Result<Self, String> {
        let (share, server) = {
            let cfg = state.0.lock().map_err(|e| e.to_string())?;
            let share = cfg
                .network_shares
                .iter()
                .find(|s| s.id == request.source_id)
                .cloned();
            let server = cfg
                .media_servers
                .iter()
                .find(|s| s.id == request.source_id)
                .cloned();
            (share, server)
        };
        if let Some(share) = share {
            if share.kind == NetworkShareKind::WebDav {
                let url = webdav_target(&share, &request.path)?;
                if !is_video_file(url.path()) {
                    return Err("请选择 WebDAV 共享中的视频".into());
                }
                let (target, external_subtitles, relay) =
                    webdav_playback_with_subtitles(url, share.username, share.password).await?;
                return Ok(Self {
                    target,
                    local: false,
                    relay: Some(relay),
                    external_subtitles,
                    server: None,
                });
            }
            let req_path = request.path.clone();
            let (path, external_subtitles) = tokio::task::spawn_blocking(move || {
                crate::smb_connection::connect(&share)?;
                let root =
                    std::fs::canonicalize(&share.path).map_err(|_| "无法读取 SMB 共享".to_owned())?;
                let path =
                    std::fs::canonicalize(&req_path).map_err(|_| "无法读取影片文件".to_owned())?;
                if !path.starts_with(&root) || !is_video_file(&req_path) || !path.is_file() {
                    return Err("请选择 SMB 共享中的视频".to_owned());
                }
                let subs = find_local_subtitles(&path);
                Ok::<_, String>((path, subs))
            })
            .await
            .map_err(|error| error.to_string())??;
            return Ok(Self {
                target: vlc_path(&path),
                local: true,
                relay: None,
                external_subtitles,
                server: None,
            });
        }
        let server = server.ok_or("找不到影视来源")?;
        let base = reqwest::Url::parse(&server.url).map_err(|_| "无效的媒体服务器地址")?;
        let url = reqwest::Url::parse(&request.path).map_err(|_| "无效的视频地址")?;
        if !matches!(url.scheme(), "http" | "https") || url.origin() != base.origin() {
            return Err("视频地址与媒体服务器不同源".into());
        }
        let external_subtitles =
            crate::media_server::external_subtitles(&server, &request.item_id).await;
        Ok(Self {
            target: url.into(),
            local: false,
            relay: None,
            external_subtitles,
            server: Some(server),
        })
    }
}

impl Drop for VideoSource {
    fn drop(&mut self) {
        if let Some(relay) = &self.relay {
            relay.abort();
        }
    }
}

fn vlc_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

pub(crate) fn is_near_completion(position: f64, duration: Option<f64>) -> bool {
    duration.is_some_and(|d| {
        d.is_finite()
            && position.is_finite()
            && d >= 120.0
            && (position / d >= 0.92 || (d - position) <= 90.0)
    })
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct WatchProgress {
    seconds: f64,
    updated_at: u64,
    #[serde(default)]
    played: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_episode: Option<bool>,
}

struct WatchHistory {
    path: PathBuf,
    entries: Mutex<HashMap<String, WatchProgress>>,
}

impl WatchHistory {
    fn new(directory: &Path) -> Self {
        let path = directory.join("media-watch-progress.json");
        let mut entries: HashMap<String, WatchProgress> = std::fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        // Earlier versions wrote a zero position when playback ended.
        for progress in entries.values_mut() {
            progress.played |= progress.seconds == 0.0;
        }
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    fn save(
        &self,
        key: &str,
        seconds: f64,
        played: bool,
        is_episode: Option<bool>,
    ) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|e| e.to_string())?;
        let previous = entries.get(key);
        let played = played || previous.is_some_and(|progress| progress.played);
        let is_episode = is_episode.or_else(|| previous.and_then(|progress| progress.is_episode));
        if previous.is_some_and(|progress| {
            progress.played == played
                && progress.is_episode == is_episode
                && (progress.seconds - seconds).abs() < 0.05
        }) {
            return Ok(());
        }
        let updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let previous = entries.insert(
            key.to_owned(),
            WatchProgress {
                seconds,
                updated_at,
                played,
                is_episode,
            },
        );
        if let Err(error) = write_json_atomic(&self.path, &*entries) {
            if let Some(previous) = previous {
                entries.insert(key.to_owned(), previous);
            } else {
                entries.remove(key);
            }
            return Err(format!("无法保存播放进度：{error}"));
        }
        Ok(())
    }

    fn export(&self) -> HashMap<String, WatchProgress> {
        self.entries.lock().unwrap().clone()
    }

    fn merge(&self, incoming: &HashMap<String, WatchProgress>) -> Result<bool, String> {
        if incoming.is_empty() {
            return Ok(false);
        }
        let mut entries = self.entries.lock().map_err(|e| e.to_string())?;
        let mut changed = false;
        for (key, remote) in incoming {
            match entries.get_mut(key) {
                None => {
                    entries.insert(key.clone(), *remote);
                    changed = true;
                }
                Some(local) => {
                    let merged_played = local.played || remote.played;
                    let merged_episode = local.is_episode.or(remote.is_episode);
                    if remote.updated_at > local.updated_at {
                        local.seconds = remote.seconds;
                        local.updated_at = remote.updated_at;
                        local.played = merged_played;
                        local.is_episode = merged_episode;
                        changed = true;
                    } else if local.played != merged_played || local.is_episode != merged_episode {
                        local.played = merged_played;
                        local.is_episode = merged_episode;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            write_json_atomic(&self.path, &*entries)
                .map_err(|e| format!("无法保存同步的播放进度：{e}"))?;
        }
        Ok(changed)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct TrackPreference {
    disabled: bool,
    name: String,
    language: Option<String>,
}

fn language_key(language: &str) -> String {
    let lower = language.to_ascii_lowercase().replace('_', "-");
    match lower.as_str() {
        "zho" | "chi" => "zh",
        "jpn" => "ja",
        "eng" => "en",
        "kor" => "ko",
        "fra" | "fre" => "fr",
        "deu" | "ger" => "de",
        "spa" => "es",
        "por" => "pt",
        "rus" => "ru",
        "zh-cn" | "zh-sg" => "zh-hans",
        "zh-tw" | "zh-hk" | "zh-mo" => "zh-hant",
        _ => &lower,
    }
    .to_owned()
}

impl TrackPreference {
    fn from_track(track: &PlayerTrack) -> Self {
        Self {
            disabled: track.id < 0,
            name: track.name.clone(),
            language: track.language.as_deref().map(language_key),
        }
    }

    fn matching_id(&self, tracks: &[PlayerTrack]) -> Option<i32> {
        if self.disabled {
            return tracks
                .iter()
                .find(|track| track.id == -1)
                .map(|track| track.id);
        }
        tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.id >= 0)
            .filter_map(|(index, track)| {
                let actual = track.language.as_deref().map(language_key);
                let same_name = self.name.eq_ignore_ascii_case(&track.name);
                let score = match (&self.language, &actual) {
                    (Some(wanted), Some(actual)) if wanted == actual => {
                        if same_name {
                            3
                        } else {
                            1
                        }
                    }
                    (None, _) | (_, None) if same_name => 2,
                    _ => return None,
                };
                Some((track.id, (score, std::cmp::Reverse(index))))
            })
            .max_by_key(|(_, score)| *score)
            .map(|(id, _)| id)
    }
}

type TrackPreferences = [Option<TrackPreference>; 2];

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedTracks {
    defaults: TrackPreferences,
    titles: HashMap<String, TrackPreferences>,
}

struct PlaybackSession {
    // Stop and release the decoder before destroying its HWND or relay.
    player: Player,
    surface: VideoSurface,
    _source: VideoSource,
    key: String,
    is_episode: Option<bool>,
    position: Option<f64>,
    duration: Option<f64>,
    last_saved: Instant,
    ended: bool,
    completion_saved: bool,
    track_key: String,
    pending_tracks: [Vec<TrackPreference>; 2],
    pending_subtitles: Vec<String>,
    server_report: Option<ServerPlaybackTarget>,
}

impl PlaybackSession {
    fn attach_pending_subtitles(&mut self) {
        if self.pending_subtitles.is_empty() {
            return;
        }
        let uris = std::mem::take(&mut self.pending_subtitles);
        for uri in uris {
            let _ = self.player.add_subtitle_uri(&uri, false);
        }
    }

    fn poll(&mut self) -> PlayerStatus {
        let mut status = self.player.status();
        if let Some(duration) = status.duration.filter(|&d| d > 0.0) {
            self.duration = Some(duration);
        }
        if self.ended {
            status.phase = PlayerPhase::Ended;
            return status;
        }
        match status.phase {
            PlayerPhase::Ended => self.ended = true,
            PlayerPhase::Playing | PlayerPhase::Paused => {
                self.attach_pending_subtitles();
                if let Some(seconds) = status.seconds.filter(|&seconds| seconds > 0.0) {
                    self.position = Some(seconds);
                }
            }
            _ => {}
        }
        status
    }

    fn is_completed(&self, allow_near_end: bool) -> bool {
        self.ended
            || (allow_near_end
                && self
                    .position
                    .is_some_and(|pos| is_near_completion(pos, self.duration)))
    }

    fn remember(&self, history: &WatchHistory, allow_near_end: bool) -> Result<(), String> {
        if self.is_completed(allow_near_end) {
            history.save(&self.key, 0.0, true, self.is_episode)?;
        } else if let Some(position) = self.position {
            history.save(&self.key, position, false, self.is_episode)?;
        }
        Ok(())
    }

    fn dispatch_server_report(&mut self, paused: bool, stopped: bool, allow_near_end: bool) {
        let finished = self.is_completed(allow_near_end);
        let position = if finished {
            self.duration.or(self.position).unwrap_or(0.0)
        } else {
            self.position.unwrap_or(0.0)
        };
        let duration = self.duration;
        let Some(report) = self.server_report.as_mut() else {
            return;
        };
        if !stopped && !finished && report.last_reported.elapsed() < Duration::from_secs(15) {
            return;
        }
        report.last_reported = Instant::now();
        let server = report.server.clone();
        let item_id = report.item_id.clone();
        tauri::async_runtime::spawn(async move {
            crate::media_server::report_playback_progress(
                server, item_id, position, duration, paused, finished, stopped,
            )
            .await;
        });
    }

    fn apply_track_preference(&mut self, kind: TrackKind, list: &mut PlayerTrackList) {
        let pending = &mut self.pending_tracks[kind.index()];
        if let Some(id) = pending
            .iter()
            .find_map(|preference| preference.matching_id(&list.items))
        {
            if id == list.selected || self.player.select_track(kind, id) {
                list.selected = id;
                pending.clear();
            }
        }
    }

    fn tracks_both(&mut self) -> (PlayerTrackList, PlayerTrackList) {
        self.attach_pending_subtitles();
        let (mut audio, mut subtitles) = self.player.tracks_both();
        self.apply_track_preference(TrackKind::Audio, &mut audio);
        self.apply_track_preference(TrackKind::Subtitles, &mut subtitles);
        (audio, subtitles)
    }
}

pub struct MediaPlayerState {
    serial: tokio::sync::Mutex<()>,
    session: Mutex<Option<PlaybackSession>>,
    history: WatchHistory,
    tracks_path: PathBuf,
    tracks: Mutex<SavedTracks>,
}

impl MediaPlayerState {
    pub fn new(directory: &Path) -> Self {
        let tracks_path = directory.join("media-track-preferences.json");
        let tracks = std::fs::read(&tracks_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            serial: tokio::sync::Mutex::new(()),
            session: Mutex::new(None),
            history: WatchHistory::new(directory),
            tracks_path,
            tracks: Mutex::new(tracks),
        }
    }

    pub(crate) fn export_watch_progress(&self) -> HashMap<String, WatchProgress> {
        self.history.export()
    }

    pub(crate) fn merge_watch_progress(
        &self,
        incoming: &HashMap<String, WatchProgress>,
    ) -> Result<bool, String> {
        self.history.merge(incoming)
    }

    fn remember_track(
        &self,
        key: &str,
        kind: TrackKind,
        track: &PlayerTrack,
        default_for_all: bool,
    ) -> Result<(), String> {
        let mut saved = self.tracks.lock().map_err(|e| e.to_string())?;
        let mut updated = saved.clone();
        let choices = if default_for_all {
            &mut updated.defaults
        } else {
            updated.titles.entry(key.to_owned()).or_default()
        };
        choices[kind.index()] = Some(TrackPreference::from_track(track));
        write_json_atomic(&self.tracks_path, &updated)
            .map_err(|error| format!("无法保存播放偏好：{error}"))?;
        *saved = updated;
        Ok(())
    }
}

#[tauri::command]
pub fn media_watch_progress(
    state: State<'_, MediaPlayerState>,
) -> Result<HashMap<String, WatchProgress>, String> {
    Ok(state
        .history
        .entries
        .lock()
        .map_err(|e| e.to_string())?
        .clone())
}

#[tauri::command]
pub async fn media_player_open(app: AppHandle, request: PlaybackRequest) -> Result<(), String> {
    let state = app.state::<MediaPlayerState>();
    let _serial = state.serial.lock().await;
    let replacement_key = request
        .replacement
        .as_ref()
        .map(|replacement| {
            serde_json::to_string(&("media", &request.source_id, &replacement.item_id))
        })
        .transpose()
        .map_err(|e| e.to_string())?;
    {
        let session = state.session.lock().map_err(|e| e.to_string())?;
        match (session.as_ref(), replacement_key.as_ref()) {
            (Some(current), Some(key)) if &current.key == key => {
                if request
                    .replacement
                    .as_ref()
                    .is_some_and(|replacement| replacement.ended_only)
                    && !current.ended
                {
                    return Err("当前剧集尚未播放结束".into());
                }
            }
            (Some(_), _) => return Err("当前播放内容已变化".into()),
            (None, Some(_)) => return Err("播放器已关闭，请从片库重新打开".into()),
            (None, None) => {}
        }
    }
    let mut source = VideoSource::resolve(&request, &app.state::<ConfigState>()).await?;
    let key = serde_json::to_string(&("media", &request.source_id, &request.item_id))
        .map_err(|e| e.to_string())?;
    let track_key = serde_json::to_string(&(
        &request.source_id,
        &request.series_key,
        request.series_key.is_none().then_some(&request.item_id),
    ))
    .map_err(|e| e.to_string())?;
    let pending_tracks = {
        let saved = state.tracks.lock().map_err(|e| e.to_string())?;
        TrackKind::ALL.map(|kind| {
            let index = kind.index();
            saved
                .titles
                .get(&track_key)
                .and_then(|choices| choices[index].clone())
                .into_iter()
                .chain(saved.defaults[index].clone())
                .collect()
        })
    };
    let resume = {
        let entries = state.history.entries.lock().map_err(|e| e.to_string())?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        match entries.get(&key) {
            Some(progress)
                if source.server.is_some()
                    && request.resume_seconds > progress.seconds + 15.0
                    && now_ms.saturating_sub(progress.updated_at) > 60_000 =>
            {
                request.resume_seconds
            }
            Some(progress) => progress.seconds,
            None => request.resume_seconds,
        }
        .max(0.0)
    };
    let library = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("resources/libvlc/libvlc.dll");
    let surface = VideoSurface::create(&app, request.bounds).await?;
    let resume_previous_on_failure = {
        let mut current = state.session.lock().map_err(|e| e.to_string())?;
        if let Some(current) = current.as_mut() {
            let status = current.poll();
            current.remember(&state.history, true)?;
            current.dispatch_server_report(true, true, true);
            let was_playing = status.phase == PlayerPhase::Playing;
            if was_playing {
                current.player.set_paused(true);
            }
            was_playing
        } else {
            false
        }
    };
    let pending_subtitles = std::mem::take(&mut source.external_subtitles);
    let server_report = source.server.take().map(|server| ServerPlaybackTarget {
        server,
        item_id: request.item_id.clone(),
        last_reported: Instant::now() - Duration::from_secs(15),
    });
    let opened = tauri::async_runtime::spawn_blocking(move || {
        let lib = LIBVLC
            .get_or_init(|| LibVlc::load(&library))
            .as_ref()
            .map_err(Clone::clone)?;
        let player = Player::start(lib, &source.target, source.local, surface.hwnd, resume)?;
        Ok::<_, String>(PlaybackSession {
            player,
            surface,
            _source: source,
            key,
            is_episode: request.is_episode,
            position: None,
            duration: None,
            last_saved: Instant::now(),
            ended: false,
            completion_saved: false,
            track_key,
            pending_tracks,
            pending_subtitles,
            server_report,
        })
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|result| result);
    let session = match opened {
        Ok(session) => session,
        Err(error) => {
            if resume_previous_on_failure {
                if let Some(previous) = state.session.lock().map_err(|e| e.to_string())?.as_ref() {
                    previous.player.set_paused(false);
                }
            }
            return Err(error);
        }
    };
    let previous = state
        .session
        .lock()
        .map_err(|e| e.to_string())?
        .replace(session);
    if let Some(previous) = previous {
        tauri::async_runtime::spawn_blocking(move || drop(previous))
            .await
            .map_err(|e| e.to_string())?;
    }
    *app.state::<GamepadState>()
        .mode
        .lock()
        .map_err(|e| e.to_string())? = InputMode::MediaPlayer;
    *app.state::<ProcessTracker>()
        .active
        .lock()
        .map_err(|e| e.to_string())? = Some(ActiveAppInfo {
        name: request.title,
        kind: "media-player".into(),
        pid: None,
        steam: None,
    });
    Ok(())
}

#[tauri::command]
pub fn media_player_resize(
    state: State<'_, MediaPlayerState>,
    bounds: VideoBounds,
) -> Result<(), String> {
    if let Some(session) = state.session.lock().map_err(|e| e.to_string())?.as_ref() {
        session.surface.resize(bounds)?;
    }
    Ok(())
}

#[tauri::command]
pub fn media_player_status(
    state: State<'_, MediaPlayerState>,
) -> Result<Option<PlayerStatus>, String> {
    let mut session = state.session.lock().map_err(|e| e.to_string())?;
    let Some(session) = session.as_mut() else {
        return Ok(None);
    };
    let status = session.poll();
    if (session.ended && !session.completion_saved)
        || (!session.ended && session.last_saved.elapsed() >= Duration::from_secs(5))
    {
        session.last_saved = Instant::now();
        match session.remember(&state.history, false) {
            Ok(()) => session.completion_saved = session.ended,
            Err(error) => eprintln!("{error}"),
        }
    }
    if matches!(
        status.phase,
        PlayerPhase::Playing | PlayerPhase::Paused | PlayerPhase::Ended
    ) {
        session.dispatch_server_report(
            status.phase == PlayerPhase::Paused,
            session.ended,
            session.ended,
        );
    }
    Ok(Some(status))
}

#[tauri::command]
pub fn media_player_set_rate(
    state: State<'_, MediaPlayerState>,
    rate: f32,
) -> Result<f32, String> {
    if !rate.is_finite() {
        return Err("无效的播放倍速".into());
    }
    let mut session = state.session.lock().map_err(|e| e.to_string())?;
    let session = session
        .as_mut()
        .filter(|session| !session.ended)
        .ok_or("影片尚未开始播放")?;
    session.player.set_rate(rate)
}

#[derive(Serialize)]
pub struct PlayerOptions {
    audio: PlayerTrackList,
    subtitles: PlayerTrackList,
    chapters: Vec<PlayerChapter>,
}

#[tauri::command]
pub fn media_player_options(
    state: State<'_, MediaPlayerState>,
) -> Result<Option<PlayerOptions>, String> {
    let mut session = state.session.lock().map_err(|e| e.to_string())?;
    Ok(session
        .as_mut()
        .filter(|session| !session.ended)
        .map(|session| {
            let (audio, subtitles) = session.tracks_both();
            PlayerOptions {
                audio,
                subtitles,
                chapters: session.player.chapters(),
            }
        }))
}

#[tauri::command]
pub fn media_player_select_track(
    state: State<'_, MediaPlayerState>,
    kind: TrackKind,
    track_id: i32,
    default_for_all: bool,
) -> Result<(), String> {
    let mut session = state.session.lock().map_err(|e| e.to_string())?;
    let session = session
        .as_mut()
        .filter(|session| !session.ended)
        .ok_or("影片尚未开始播放")?;
    let list = session.player.tracks(kind);
    let track = list
        .items
        .iter()
        .find(|track| track.id == track_id)
        .ok_or("找不到所选轨道")?;
    if list.selected != track_id && !session.player.select_track(kind, track_id) {
        return Err("无法切换轨道".into());
    }
    session.pending_tracks[kind.index()].clear();
    state.remember_track(&session.track_key, kind, track, default_for_all)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerAction {
    Pause,
    Seek,
    SeekRelative,
    Subtitles,
    Audio,
    SkipCredits,
}

#[tauri::command]
pub fn media_player_control(
    state: State<'_, MediaPlayerState>,
    action: PlayerAction,
    value: Option<f64>,
) -> Result<Option<String>, String> {
    let mut session = state.session.lock().map_err(|e| e.to_string())?;
    let session = session.as_mut().ok_or("影片尚未开始播放")?;
    if session.ended {
        return Ok(None);
    }
    match action {
        PlayerAction::Pause => session.player.pause(),
        PlayerAction::Seek | PlayerAction::SeekRelative => {
            let status = session.player.status();
            let mut seconds = value
                .filter(|value| value.is_finite())
                .ok_or("无效的播放时间")?;
            if matches!(action, PlayerAction::SeekRelative) {
                seconds += status.seconds.unwrap_or_default();
            }
            session
                .player
                .seek(seconds.max(0.0).min(status.duration.unwrap_or(f64::MAX)));
        }
        PlayerAction::Subtitles | PlayerAction::Audio => {
            let kind = if matches!(action, PlayerAction::Audio) {
                TrackKind::Audio
            } else {
                TrackKind::Subtitles
            };
            let list = session.player.tracks(kind);
            let next = list
                .items
                .iter()
                .position(|track| track.id == list.selected)
                .and_then(|index| list.items.get(index + 1))
                .or_else(|| list.items.first());
            if let Some(track) = next.filter(|track| session.player.select_track(kind, track.id)) {
                session.pending_tracks[kind.index()].clear();
                state.remember_track(&session.track_key, kind, track, false)?;
                return Ok(Some(track.name.clone()));
            }
        }
        PlayerAction::SkipCredits => {
            let status = session.player.status();
            let Some(duration) = status.duration else {
                return Err("暂时无法确认片尾结束时间".into());
            };
            if !status.seekable
                || !matches!(status.phase, PlayerPhase::Playing | PlayerPhase::Paused)
                || !value.is_some_and(|end| end.is_finite() && (duration - end).abs() <= 1.0)
            {
                return Err("片尾标记与当前影片不匹配".into());
            }
            session.player.set_paused(true);
            session.ended = true;
            session.remember(&state.history, true)?;
            session.dispatch_server_report(true, true, true);
            session.completion_saved = true;
        }
    }
    Ok(None)
}

#[tauri::command]
pub async fn media_player_close(app: AppHandle) -> Result<(), String> {
    let state = app.state::<MediaPlayerState>();
    let _serial = state.serial.lock().await;
    let session = state.session.lock().map_err(|e| e.to_string())?.take();
    let result = if let Some(mut session) = session {
        session.poll();
        let result = session.remember(&state.history, true);
        session.dispatch_server_report(true, true, true);
        tauri::async_runtime::spawn_blocking(move || drop(session))
            .await
            .map_err(|e| e.to_string())?;
        result
    } else {
        Ok(())
    };
    if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
        if *mode == InputMode::MediaPlayer {
            *mode = InputMode::UiNav;
        }
    }
    if let Ok(mut active) = app.state::<ProcessTracker>().active.lock() {
        if active
            .as_ref()
            .is_some_and(|info| info.kind == "media-player")
        {
            *active = None;
        }
    }
    let _ = crate::windows_sys::toggle_overlay(app.clone(), Some(false));
    let _ = app.emit_to("main", "media:closed", ());
    result
}

/// Synchronously closes an active player session when hiding BigScreen to the system tray.
pub fn close_for_tray(app: &AppHandle) {
    let state = app.state::<MediaPlayerState>();
    let taken = state.session.lock().ok().and_then(|mut s| s.take());
    let Some(mut session) = taken else {
        return;
    };
    session.poll();
    if let Err(error) = session.remember(&state.history, true) {
        eprintln!("{error}");
    }
    session.dispatch_server_report(true, true, true);
    tauri::async_runtime::spawn_blocking(move || drop(session));
    if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
        if *mode == InputMode::MediaPlayer {
            *mode = InputMode::UiNav;
        }
    }
    if let Ok(mut active) = app.state::<ProcessTracker>().active.lock() {
        if active
            .as_ref()
            .is_some_and(|info| info.kind == "media-player")
        {
            *active = None;
        }
    }
    let _ = app.emit_to("main", "media:closed", ());
}

pub fn remember_before_exit(app: &AppHandle) {
    let state = app.state::<MediaPlayerState>();
    if let Ok(mut session) = state.session.lock() {
        if let Some(session) = session.as_mut() {
            session.poll();
            if let Err(error) = session.remember(&state.history, true) {
                eprintln!("{error}");
            }
            session.dispatch_server_report(true, true, true);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_language_and_subtitle_variant_when_track_ids_change() {
        let preferred = TrackPreference::from_track(&PlayerTrack {
            id: 3,
            name: "简体".into(),
            language: Some("chi".into()),
        });
        let tracks = [
            PlayerTrack {
                id: 3,
                name: "英语".into(),
                language: Some("eng".into()),
            },
            PlayerTrack {
                id: 6,
                name: "繁體".into(),
                language: Some("zho".into()),
            },
            PlayerTrack {
                id: 7,
                name: "简体".into(),
                language: Some("zh".into()),
            },
        ];
        assert_eq!(preferred.matching_id(&tracks), Some(7));
        assert_eq!(preferred.matching_id(&tracks[..1]), None);
        let disabled = PlayerTrack {
            id: -1,
            name: "关闭字幕".into(),
            language: None,
        };
        let preference = TrackPreference::from_track(&disabled);
        assert_eq!(preference.matching_id(&[disabled]), Some(-1));
    }

    #[test]
    fn track_defaults_and_title_choices_survive_restart_independently() {
        let directory = tempfile::tempdir().unwrap();
        let state = MediaPlayerState::new(directory.path());
        let default = PlayerTrack {
            id: 1,
            name: "英语".into(),
            language: Some("eng".into()),
        };
        let title = PlayerTrack {
            id: 2,
            name: "日语".into(),
            language: Some("jpn".into()),
        };
        state
            .remember_track("series", TrackKind::Audio, &default, true)
            .unwrap();
        state
            .remember_track("series", TrackKind::Audio, &title, false)
            .unwrap();
        let restarted = MediaPlayerState::new(directory.path());
        let saved = restarted.tracks.lock().unwrap();
        assert_eq!(
            saved.defaults[0].as_ref().unwrap().language.as_deref(),
            Some("en")
        );
        assert_eq!(
            saved.titles["series"][0]
                .as_ref()
                .unwrap()
                .language
                .as_deref(),
            Some("ja")
        );
    }

    #[test]
    fn watch_progress_reopens_with_the_last_position_and_can_record_completion() {
        let dir = tempfile::tempdir().unwrap();
        let key = r#"["media","share","movie.mp4"]"#;
        WatchHistory::new(dir.path())
            .save(key, 65.8, false, Some(false))
            .unwrap();
        let restarted = WatchHistory::new(dir.path());
        assert_eq!(restarted.entries.lock().unwrap()[key].seconds, 65.8);
        assert!(!restarted.entries.lock().unwrap()[key].played);
        restarted.save(key, 0.0, true, Some(false)).unwrap();
        let completed = WatchHistory::new(dir.path()).entries.lock().unwrap()[key];
        assert_eq!(completed.seconds, 0.0);
        assert!(completed.played);
        restarted.save(key, 32.0, false, Some(false)).unwrap();
        let replay = WatchHistory::new(dir.path()).entries.lock().unwrap()[key];
        assert_eq!(replay.seconds, 32.0);
        assert!(replay.played);
    }

    #[test]
    fn auto_marks_watched_near_end_only_for_long_videos() {
        assert!(!is_near_completion(50.0, Some(60.0)));
        assert!(!is_near_completion(1000.0, Some(3600.0)));
        assert!(is_near_completion(3320.0, Some(3600.0))); // > 92%
        assert!(is_near_completion(1420.0, Some(1500.0))); // <= 90s remaining
        assert!(!is_near_completion(100.0, None));
    }

    #[test]
    fn legacy_watch_progress_preserves_resume_and_completion() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("media-watch-progress.json"),
            r#"{"finished":{"seconds":0.0,"updated_at":10},"partial":{"seconds":65.8,"updated_at":20}}"#,
        )
        .unwrap();
        let history = WatchHistory::new(dir.path());
        let entries = history.entries.lock().unwrap();
        assert!(entries["finished"].played);
        assert!(!entries["partial"].played);
        assert_eq!(entries["partial"].seconds, 65.8);
    }

    #[test]
    fn converts_verbatim_smb_paths_for_libvlc() {
        assert_eq!(
            vlc_path(Path::new(r"\\?\UNC\nas\movie\片名.mkv")),
            r"\\nas\movie\片名.mkv"
        );
        assert_eq!(
            vlc_path(Path::new(r"\\?\D:\movie\片名.mkv")),
            r"D:\movie\片名.mkv"
        );
    }
}
