use crate::config::{save_config_to_disk, ConfigState, CustomGame};
use crate::gamepad::{GamepadState, InputMode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveAppInfo {
    pub name: String,
    /// "web-viewer" | "external" | "media-player" | "moonlight" | "steam"
    pub kind: String,
    pub pid: Option<u32>,
    #[serde(skip)]
    pub(crate) steam: Option<SteamSession>,
}

#[derive(Debug, Clone)]
pub(crate) struct SteamSession {
    app_id: u32,
    launched_at: Instant,
    seen_running: bool,
}

impl SteamSession {
    fn has_exited(&mut self, running: Option<bool>, now: Instant) -> bool {
        if running == Some(true) {
            self.seen_running = true;
            return false;
        }
        if self.seen_running {
            return running == Some(false);
        }
        // Steam may still be starting, asking for sign-in, or preparing the game.
        now.duration_since(self.launched_at) >= Duration::from_secs(120)
    }
}

#[cfg(windows)]
fn steam_running(app_id: u32) -> Option<bool> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let subkey: Vec<u16> = format!("Software\\Valve\\Steam\\Apps\\{app_id}\0")
        .encode_utf16()
        .collect();
    let mut running = 0_u32;
    let mut size = std::mem::size_of_val(&running) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            w!("Running"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut running as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        Some(running != 0)
    } else if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Some(false)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn steam_running(_app_id: u32) -> Option<bool> {
    None
}

#[derive(Default)]
pub struct ProcessTracker {
    pub active: Mutex<Option<ActiveAppInfo>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub source: String, // "steam" | "custom"
    pub launch_target: String,
    pub args: Option<String>,
    pub cover_url: Option<String>,
    pub last_played_at: Option<u64>,
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;

    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        ok && code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
fn is_pid_alive(_pid: u32) -> bool {
    true
}

pub fn start_process_watcher(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(1500));
        let exited = {
            let tracker = app.state::<ProcessTracker>();
            let mut guard = match tracker.active.lock() {
                Ok(g) => g,
                Err(_) => continue,
            };
            let exited = guard.as_mut().is_some_and(|info| {
                if let Some(session) = info.steam.as_mut() {
                    session.has_exited(steam_running(session.app_id), Instant::now())
                } else {
                    info.pid.is_some_and(|pid| !is_pid_alive(pid))
                }
            });
            if exited {
                *guard = None;
            }
            exited
        };

        if exited {
            if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
                *mode = InputMode::UiNav;
            }
            let _ = app.emit("game:exited", ());
            if let Some(main) = app.get_webview_window("main") {
                let _ = main.show();
                let _ = main.set_focus();
            }
        }
    });
}

#[cfg(windows)]
fn get_steam_path() -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let subkey: Vec<u16> = "Software\\Valve\\Steam\0".encode_utf16().collect();
    let value: Vec<u16> = "SteamPath\0".encode_utf16().collect();
    let mut buf = vec![0u16; 512];
    let mut size = (buf.len() * 2) as u32;

    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        );
        if status.is_ok() {
            let len = (size as usize / 2).saturating_sub(1);
            let s = String::from_utf16_lossy(&buf[..len]);
            let p = PathBuf::from(s);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn get_steam_path() -> Option<PathBuf> {
    None
}

fn extract_vdf_value(line: &str, key: &str) -> Option<String> {
    let trimmed = line.trim();
    let prefix = format!("\"{key}\"");
    if !trimmed.starts_with(&prefix) {
        return None;
    }
    let rest = trimmed[prefix.len()..].trim();
    if rest.starts_with('"') && rest.ends_with('"') && rest.len() >= 2 {
        return Some(rest[1..rest.len() - 1].replace("\\\\", "\\"));
    }
    None
}

fn find_steam_cover_url(steam_root: &Path, appid: &str) -> Option<String> {
    let cache = steam_root.join("appcache").join("librarycache");
    let app_dir = cache.join(appid);
    let mut directories = vec![app_dir.clone()];
    if let Ok(entries) = fs::read_dir(&app_dir) {
        // Current Steam clients store each artwork variant under its content hash.
        directories.extend(
            entries
                .flatten()
                .filter_map(|entry| entry.file_type().ok()?.is_dir().then(|| entry.path())),
        );
    }
    for file in [
        "library_600x900.jpg",
        "library_600x900_2x.jpg",
        "library_header.jpg",
        "header.jpg",
    ] {
        let legacy = cache.join(format!("{appid}_{file}"));
        for path in directories.iter().map(|dir| dir.join(file)).chain([legacy]) {
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() < 8_000_000) {
                return Some(path.to_string_lossy().to_string());
            }
        }
    }
    Some(format!(
        "https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/library_600x900_2x.jpg"
    ))
}

pub(crate) fn collect_steam_games_with_cache(include_covers: bool) -> (Vec<GameEntry>, Option<PathBuf>) {
    let mut games = Vec::new();
    let mut cover_cache_dir = None;

    if let Some(steam_root) = get_steam_path() {
        let cache = steam_root.join("appcache").join("librarycache");
        if include_covers && cache.is_dir() {
            cover_cache_dir = Some(cache);
        }
        let mut seen_app_ids = HashSet::new();
        let mut library_dirs: HashSet<PathBuf> = HashSet::new();
        library_dirs.insert(steam_root.clone());

        let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(vdf) = fs::read_to_string(&vdf_path) {
            for line in vdf.lines() {
                if let Some(p) = extract_vdf_value(line, "path") {
                    library_dirs.insert(PathBuf::from(p));
                }
            }
        }

        for lib in library_dirs {
            let steamapps = lib.join("steamapps");
            let Ok(entries) = fs::read_dir(&steamapps) else {
                continue;
            };
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with("appmanifest_") && fname.ends_with(".acf") {
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        let mut appid = None;
                        let mut name = None;
                        let mut last_played_at = None;
                        for line in content.lines() {
                            if appid.is_none() {
                                appid = extract_vdf_value(line, "appid");
                            }
                            if let Some(time) = extract_vdf_value(line, "LastPlayed") {
                                last_played_at = time.parse::<u64>().ok().filter(|&t| t > 0);
                            }
                            if name.is_none() {
                                name = extract_vdf_value(line, "name");
                            }
                        }
                        if let (Some(id), Some(title)) = (appid, name) {
                            if id == "228980" || !seen_app_ids.insert(id.clone()) {
                                continue;
                            }
                            let cover_url = if include_covers {
                                find_steam_cover_url(&steam_root, &id)
                            } else {
                                None
                            };
                            games.push(GameEntry {
                                id: format!("steam_{id}"),
                                name: title,
                                source: "steam".to_string(),
                                launch_target: format!("steam://rungameid/{id}"),
                                args: None,
                                cover_url,
                                last_played_at,
                            });
                        }
                    }
                }
            }
        }
    }

    (games, cover_cache_dir)
}

pub(crate) fn collect_steam_games(include_covers: bool) -> Vec<GameEntry> {
    collect_steam_games_with_cache(include_covers).0
}

fn allow_local_cover_asset(app: &AppHandle, cover_url: Option<&str>) {
    let Some(raw) = cover_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return;
    }
    let path = Path::new(raw);
    if path.is_file() {
        let _ = app.asset_protocol_scope().allow_file(path);
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CustomGameArgsInput {
    Text(String),
    List(Vec<String>),
}

impl CustomGameArgsInput {
    fn into_normalized(self) -> Option<String> {
        match self {
            Self::Text(s) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            Self::List(items) => {
                let joined = items
                    .into_iter()
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                (!joined.is_empty()).then_some(joined)
            }
        }
    }
}

fn normalize_opt_string(input: Option<String>) -> Option<String> {
    input.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

#[tauri::command]
pub async fn scan_steam_games(
    app: AppHandle,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<GameEntry>, String> {
    let (mut games, cover_cache_dir) =
        tokio::task::spawn_blocking(|| collect_steam_games_with_cache(true))
            .await
            .map_err(|e| format!("扫描游戏失败：{e}"))?;

    if let Some(cache_dir) = cover_cache_dir {
        let _ = app.asset_protocol_scope().allow_directory(&cache_dir, true);
    }

    if let Ok(cfg) = cfg_state.0.lock() {
        for cg in &cfg.custom_games {
            allow_local_cover_asset(&app, cg.cover_url.as_deref());
            games.push(GameEntry {
                id: cg.id.clone(),
                name: cg.name.clone(),
                source: "custom".to_string(),
                launch_target: cg.exe_path.clone(),
                args: cg.args.clone(),
                cover_url: cg.cover_url.clone(),
                last_played_at: None,
            });
        }
    }

    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(games)
}

#[tauri::command]
pub fn add_custom_game(
    app: AppHandle,
    name: String,
    exe_path: String,
    args: Option<CustomGameArgsInput>,
    cover_url: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<CustomGame, String> {
    let name = name.trim().to_string();
    let exe_path = exe_path.trim().to_string();
    if name.is_empty() || exe_path.is_empty() {
        return Err("游戏名称和可执行文件路径不能为空".into());
    }
    let cover_url = normalize_opt_string(cover_url);
    allow_local_cover_asset(&app, cover_url.as_deref());
    let game = CustomGame {
        id: format!(
            "custom_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ),
        name,
        exe_path,
        args: args.and_then(CustomGameArgsInput::into_normalized),
        cover_url,
    };
    {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.custom_games.push(game.clone());
        save_config_to_disk(&cfg)?;
    }
    crate::host_engine::schedule_apps_refresh(&app);
    Ok(game)
}

#[tauri::command]
pub fn update_custom_game(
    app: AppHandle,
    id: String,
    name: String,
    exe_path: String,
    args: Option<CustomGameArgsInput>,
    cover_url: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<CustomGame, String> {
    let name = name.trim().to_string();
    let exe_path = exe_path.trim().to_string();
    if name.is_empty() || exe_path.is_empty() {
        return Err("游戏名称和可执行文件路径不能为空".into());
    }
    let cover_url = normalize_opt_string(cover_url);
    allow_local_cover_asset(&app, cover_url.as_deref());
    let updated = {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        let target = cfg
            .custom_games
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| "未找到该自定义游戏".to_string())?;
        target.name = name;
        target.exe_path = exe_path;
        target.args = args.and_then(CustomGameArgsInput::into_normalized);
        target.cover_url = cover_url;
        let snapshot = target.clone();
        save_config_to_disk(&cfg)?;
        snapshot
    };
    crate::host_engine::schedule_apps_refresh(&app);
    Ok(updated)
}

#[tauri::command]
pub fn remove_custom_game(
    app: AppHandle,
    id: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<(), String> {
    {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.custom_games.retain(|g| g.id != id);
        cfg.favorite_games.retain(|fav| fav != &id);
        save_config_to_disk(&cfg)?;
    }
    crate::host_engine::schedule_apps_refresh(&app);
    Ok(())
}

fn toggle_favorite_in_list(favorites: &mut Vec<String>, game_id: &str) {
    if let Some(pos) = favorites.iter().position(|id| id == game_id) {
        favorites.remove(pos);
    } else if !game_id.trim().is_empty() {
        favorites.push(game_id.to_string());
    }
}

#[tauri::command]
pub fn toggle_favorite_game(
    game_id: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<String>, String> {
    let trimmed = game_id.trim();
    if trimmed.is_empty() {
        return Err("无效的游戏标识".into());
    }
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    toggle_favorite_in_list(&mut cfg.favorite_games, trimmed);
    save_config_to_disk(&cfg)?;
    Ok(cfg.favorite_games.clone())
}

fn custom_game_command(executable: &str, args: Option<&str>) -> std::process::Command {
    let mut cmd = std::process::Command::new(executable);
    if let Some(parent) = Path::new(executable).parent().filter(|p| p.is_dir()) {
        cmd.current_dir(parent);
    }
    if let Some(args) = args.map(str::trim).filter(|s| !s.is_empty()) {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::raw_arg(&mut cmd, args);
        #[cfg(not(windows))]
        cmd.args(args.split_whitespace());
    }
    cmd
}

fn validate_custom_executable(launch_target: &str) -> Result<(), String> {
    let trimmed = launch_target.trim();
    if trimmed.is_empty() {
        return Err("游戏可执行文件路径为空".into());
    }
    let path = Path::new(trimmed);
    // Only enforce existence check when the target specifies a path with separators or extension.
    if (trimmed.contains('\\') || trimmed.contains('/') || path.extension().is_some()) && !path.is_file() {
        return Err(format!("找不到游戏可执行文件：{trimmed}"));
    }
    Ok(())
}

#[tauri::command]
pub fn launch_game(
    name: String,
    source: String,
    launch_target: String,
    args: Option<String>,
    tracker: State<'_, ProcessTracker>,
    gamepad: State<'_, GamepadState>,
) -> Result<(), String> {
    if source == "steam" || launch_target.starts_with("steam://") {
        let app_id = launch_target
            .strip_prefix("steam://rungameid/")
            .and_then(|id| id.parse::<u32>().ok())
            .ok_or("无效的 Steam 游戏编号")?;
        let steam = get_steam_path().ok_or("找不到 Steam 安装目录")?;
        std::process::Command::new(steam.join("steam.exe"))
            .args(["-applaunch", &app_id.to_string()])
            .spawn()
            .map_err(|e| format!("无法启动 Steam 游戏：{e}"))?;
        let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
        *g = Some(ActiveAppInfo {
            name,
            kind: "steam".to_string(),
            pid: None,
            steam: Some(SteamSession {
                app_id,
                launched_at: Instant::now(),
                seen_running: false,
            }),
        });
        if let Ok(mut mode) = gamepad.mode.lock() {
            *mode = InputMode::PassThrough;
        }
        return Ok(());
    }

    validate_custom_executable(&launch_target)?;
    let child = custom_game_command(&launch_target, args.as_deref())
        .spawn()
        .map_err(|e| format!("无法启动游戏 {launch_target}：{e}"))?;

    let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
    *g = Some(ActiveAppInfo {
        name,
        kind: "external".to_string(),
        pid: Some(child.id()),
        steam: None,
    });
    if let Ok(mut mode) = gamepad.mode.lock() {
        *mode = InputMode::PassThrough;
    }
    Ok(())
}

#[tauri::command]
pub fn get_active_app(tracker: State<'_, ProcessTracker>) -> Option<ActiveAppInfo> {
    tracker.active.lock().ok()?.clone()
}

#[tauri::command]
pub async fn terminate_active_app(
    app: AppHandle,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    let media_playing = tracker.active.lock().map_err(|e| e.to_string())?
        .as_ref().is_some_and(|info| info.kind == "media-player");
    if media_playing {
        return crate::media_player::media_player_close(app).await;
    }
    let stopped_kind = {
        let mut active = tracker.active.lock().map_err(|e| e.to_string())?;
        if active.as_ref().is_some_and(|info| info.kind == "moonlight") {
            app.state::<crate::streaming::StreamSession>().cancel();
            Some("moonlight".to_string())
        } else {
            if let Some(info) = active.as_ref() {
                if info.steam.is_some() {
                    return Err("请在 Steam 游戏内退出".into());
                }
                if info.kind == "web-viewer" {
                    if let Some(view) = app.get_webview("web-viewer") {
                        view.close().map_err(|e| e.to_string())?;
                    }
                }
                #[cfg(windows)]
                if let Some(pid) = info.pid {
                    if is_pid_alive(pid) {
                        let status = std::process::Command::new("taskkill")
                            .args(["/PID", &pid.to_string(), "/T", "/F"])
                            .output()
                            .map_err(|e| e.to_string())?
                            .status;
                        if !status.success() && is_pid_alive(pid) {
                            return Err(format!("无法结束{}（{}）", info.name, status));
                        }
                    }
                }
            }
            active.take().map(|info| info.kind)
        }
    };

    if stopped_kind.as_deref() == Some("moonlight") {
        // A successful stop must release the session before a new stream can start.
        let session = app.state::<crate::streaming::StreamSession>();
        let _finished = tokio::time::timeout(std::time::Duration::from_secs(10), session.0.lock())
            .await
            .map_err(|_| "等待 Moonlight 串流结束超时".to_string())?;
    } else if stopped_kind.as_deref() == Some("web-viewer") {
        let _ = app.emit("web-viewer:closed", ());
    } else if matches!(stopped_kind.as_deref(), Some("external") | Some("steam")) {
        let _ = app.emit("game:exited", ());
    }

    if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
        *mode = InputMode::UiNav;
    }

    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.set_focus();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn quoted_profile_path_reaches_child_as_one_argument() {
        let script = std::env::temp_dir().join(format!("{}.ps1", uuid::Uuid::new_v4()));
        fs::write(&script, "$args | ConvertTo-Json -Compress").unwrap();
        let args = format!(
            r#"-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{}" --profile "D:\TV Profiles\Living Room""#,
            script.display()
        );
        let result = custom_game_command("powershell.exe", Some(&args)).output();
        fs::remove_file(&script).unwrap();
        let result = result.unwrap();
        assert!(result.status.success());
        let argv: Vec<String> = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(argv, ["--profile", r"D:\TV Profiles\Living Room"]);
    }

    #[test]
    fn steam_waits_for_start_and_detects_exit() {
        let now = Instant::now();
        let mut session = SteamSession {
            app_id: 1,
            launched_at: now,
            seen_running: false,
        };
        assert!(!session.has_exited(Some(false), now));
        assert!(!session.has_exited(Some(true), now));
        let later = now + Duration::from_secs(121);
        assert!(!session.has_exited(None, later));
        assert!(session.has_exited(Some(false), later));
        let mut cancelled = SteamSession {
            app_id: 2,
            launched_at: now,
            seen_running: false,
        };
        assert!(cancelled.has_exited(Some(false), later));
    }

    #[test]
    fn custom_game_command_uses_executable_parent_as_working_dir() {
        let dir = tempfile::tempdir().unwrap();
        let fake_exe = dir.path().join("game.exe");
        fs::write(&fake_exe, b"").unwrap();
        let cmd = custom_game_command(&fake_exe.to_string_lossy(), Some("--windowed"));
        assert_eq!(cmd.get_current_dir(), Some(dir.path()));
    }

    #[test]
    fn steam_cover_returns_raw_local_path_without_base64() {
        let dir = tempfile::tempdir().unwrap();
        let cover = dir
            .path()
            .join("appcache")
            .join("librarycache")
            .join("1091500")
            .join("library_600x900.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]).unwrap();

        let found = find_steam_cover_url(dir.path(), "1091500").unwrap();
        assert!(!found.starts_with("data:"));
        assert_eq!(PathBuf::from(&found), cover);

        let fallback = find_steam_cover_url(dir.path(), "999999").unwrap();
        assert!(fallback.starts_with("https://cdn.cloudflare.steamstatic.com/steam/apps/999999/"));
    }

    #[test]
    fn toggles_favorite_game_ids_and_validates_missing_exe() {
        let mut favs = Vec::new();
        toggle_favorite_in_list(&mut favs, "steam_123");
        assert_eq!(favs, vec!["steam_123"]);
        toggle_favorite_in_list(&mut favs, "steam_123");
        assert!(favs.is_empty());

        assert!(validate_custom_executable(r"Z:\definitely\missing\game.exe").is_err());
    }
}
