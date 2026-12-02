use crate::config::{write_json_atomic, ConfigState, NetworkShareKind};
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use crate::libvlc_engine::{LibVlc, Player, PlayerPhase, PlayerStatus};
use crate::nas_media::{is_video_file, webdav_playback, webdav_target};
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
pub struct PlaybackRequest {
    source_id: String,
    item_id: String,
    path: String,
    title: String,
    resume_seconds: f64,
    bounds: VideoBounds,
}

struct VideoSource {
    target: String,
    local: bool,
    relay: Option<JoinHandle<()>>,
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
                .map(|s| s.url.clone());
            (share, server)
        };
        if let Some(share) = share {
            if share.kind == NetworkShareKind::WebDav {
                let url = webdav_target(&share, &request.path)?;
                if !is_video_file(url.path()) {
                    return Err("请选择 WebDAV 共享中的视频".into());
                }
                let (target, relay) = webdav_playback(url, share.username, share.password).await?;
                return Ok(Self {
                    target,
                    local: false,
                    relay: Some(relay),
                });
            }
            let root = tokio::fs::canonicalize(&share.path)
                .await
                .map_err(|_| "无法读取 SMB 共享")?;
            let path = tokio::fs::canonicalize(&request.path)
                .await
                .map_err(|_| "无法读取影片文件")?;
            if !path.starts_with(root) || !is_video_file(&request.path) || !path.is_file() {
                return Err("请选择 SMB 共享中的视频".into());
            }
            return Ok(Self {
                target: vlc_path(&path),
                local: true,
                relay: None,
            });
        }
        let server = server.ok_or("找不到影视来源")?;
        let base = reqwest::Url::parse(&server).map_err(|_| "无效的媒体服务器地址")?;
        let url = reqwest::Url::parse(&request.path).map_err(|_| "无效的视频地址")?;
        if !matches!(url.scheme(), "http" | "https") || url.origin() != base.origin() {
            return Err("视频地址与媒体服务器不同源".into());
        }
        Ok(Self {
            target: url.into(),
            local: false,
            relay: None,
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

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct WatchProgress {
    seconds: f64,
    updated_at: u64,
}

struct WatchHistory {
    path: PathBuf,
    entries: Mutex<HashMap<String, WatchProgress>>,
}

impl WatchHistory {
    fn new(directory: &Path) -> Self {
        let path = directory.join("media-watch-progress.json");
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    fn save(&self, key: &str, seconds: f64) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|e| e.to_string())?;
        if entries
            .get(key)
            .is_some_and(|previous| (previous.seconds - seconds).abs() < 0.05)
        {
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
}

struct PlaybackSession {
    // Stop and release the decoder before destroying its HWND or relay.
    player: Player,
    surface: VideoSurface,
    _source: VideoSource,
    key: String,
    position: Option<f64>,
    last_saved: Instant,
}

impl PlaybackSession {
    fn poll(&mut self) -> PlayerStatus {
        let status = self.player.status();
        match status.phase {
            PlayerPhase::Ended => self.position = Some(0.0),
            PlayerPhase::Playing | PlayerPhase::Paused => {
                if let Some(seconds) = status.seconds.filter(|&seconds| seconds > 0.0) {
                    self.position = Some(seconds);
                }
            }
            _ => {}
        }
        status
    }

    fn remember(&self, history: &WatchHistory) -> Result<(), String> {
        if let Some(position) = self.position {
            history.save(&self.key, position)?;
        }
        Ok(())
    }
}

pub struct MediaPlayerState {
    serial: tokio::sync::Mutex<()>,
    session: Mutex<Option<PlaybackSession>>,
    history: WatchHistory,
}

impl MediaPlayerState {
    pub fn new(directory: &Path) -> Self {
        Self {
            serial: tokio::sync::Mutex::new(()),
            session: Mutex::new(None),
            history: WatchHistory::new(directory),
        }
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
    if state.session.lock().map_err(|e| e.to_string())?.is_some() {
        return Err("已有影片正在播放".into());
    }
    let source = VideoSource::resolve(&request, &app.state::<ConfigState>()).await?;
    let key = serde_json::to_string(&("media", &request.source_id, &request.item_id))
        .map_err(|e| e.to_string())?;
    let resume = state
        .history
        .entries
        .lock()
        .map_err(|e| e.to_string())?
        .get(&key)
        .map_or(request.resume_seconds, |progress| progress.seconds)
        .max(0.0);
    let library = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("resources/libvlc/libvlc.dll");
    let surface = VideoSurface::create(&app, request.bounds).await?;
    let session = tauri::async_runtime::spawn_blocking(move || {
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
            position: None,
            last_saved: Instant::now(),
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    *state.session.lock().map_err(|e| e.to_string())? = Some(session);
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
    if session.last_saved.elapsed() >= Duration::from_secs(5) {
        session.last_saved = Instant::now();
        if let Err(error) = session.remember(&state.history) {
            eprintln!("{error}");
        }
    }
    Ok(Some(status))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayerAction {
    Pause,
    Seek,
    SeekRelative,
    Subtitles,
    Audio,
}

#[tauri::command]
pub fn media_player_control(
    state: State<'_, MediaPlayerState>,
    action: PlayerAction,
    value: Option<f64>,
) -> Result<Option<String>, String> {
    let session = state.session.lock().map_err(|e| e.to_string())?;
    let session = session.as_ref().ok_or("影片尚未开始播放")?;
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
        PlayerAction::Subtitles => return Ok(session.player.cycle_track(true)),
        PlayerAction::Audio => return Ok(session.player.cycle_track(false)),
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
        let result = session.remember(&state.history);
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

pub fn remember_before_exit(app: &AppHandle) {
    let state = app.state::<MediaPlayerState>();
    if let Ok(mut session) = state.session.lock() {
        if let Some(session) = session.as_mut() {
            session.poll();
            if let Err(error) = session.remember(&state.history) {
                eprintln!("{error}");
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_progress_reopens_with_the_last_position_and_can_record_completion() {
        let dir = tempfile::tempdir().unwrap();
        let key = r#"["media","share","movie.mp4"]"#;
        WatchHistory::new(dir.path()).save(key, 65.8).unwrap();
        let restarted = WatchHistory::new(dir.path());
        assert_eq!(restarted.entries.lock().unwrap()[key].seconds, 65.8);
        restarted.save(key, 0.0).unwrap();
        assert_eq!(
            WatchHistory::new(dir.path()).entries.lock().unwrap()[key].seconds,
            0.0
        );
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
