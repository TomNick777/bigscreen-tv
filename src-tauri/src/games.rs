use crate::config::{save_config_to_disk, ConfigState, CustomGame};
use crate::gamepad::{GamepadState, InputMode};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveAppInfo {
    pub name: String,
    /// "web-viewer" | "external" | "mpv" | "moonlight" | "steam"
    pub kind: String,
    pub pid: Option<u32>,
}

#[derive(Default)]
pub struct ProcessTracker {
    pub active: Mutex<Option<ActiveAppInfo>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub source: String, // "steam" | "nvidia" | "custom"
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
            if let Some(ref info) = *guard {
                if let Some(pid) = info.pid {
                    if !is_pid_alive(pid) {
                        *guard = None;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        };

        if exited {
            if let Ok(mut mode) = app.state::<GamepadState>().mode.lock() {
                *mode = InputMode::UiNav;
            }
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
    if let Ok(entries) = fs::read_dir(app_dir) {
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
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 4_000_000) {
                if let Ok(bytes) = fs::read(path) {
                    if bytes.starts_with(&[0xff, 0xd8]) {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                        return Some(format!("data:image/jpeg;base64,{b64}"));
                    }
                }
            }
        }
    }
    Some(format!(
        "https://cdn.cloudflare.steamstatic.com/steam/apps/{appid}/library_600x900_2x.jpg"
    ))
}

fn add_nvidia_games(games: &mut Vec<GameEntry>, storage: &Path) {
    let Ok(file) = fs::File::open(storage) else {
        return;
    };
    let Ok(data) = serde_json::from_reader::<_, serde_json::Value>(std::io::BufReader::new(file))
    else {
        return;
    };
    let Some(entries) = data["Applications"].as_array() else {
        return;
    };
    let mut known_paths: HashSet<String> = games
        .iter()
        .map(|g| g.launch_target.to_lowercase())
        .collect();
    for entry in entries {
        let app = &entry["Application"];
        if app["IsCreativeApplication"] == true
            || (app["IsOpsSupported"] != true && app["IsStreamingSupported"] != true)
        {
            continue;
        }
        let (Some(id), Some(name), Some(root), Some(files)) = (
            entry["LocalId"].as_u64(),
            app["DisplayName"].as_str(),
            app["InstallDirectory"].as_str(),
            app["ImageFiles"].as_array(),
        ) else {
            continue;
        };
        if name.trim().is_empty()
            || games
                .iter()
                .any(|g| g.source == "steam" && g.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        // Launch an installed executable directly. LaunchCmd may contain a shell script.
        let install_dir = Path::new(root);
        let Some(path) = files
            .iter()
            .filter_map(|p| p.as_str())
            .map(Path::new)
            .find(|p| {
                p.is_absolute()
                    && p.starts_with(install_dir)
                    && p.is_file()
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
        else {
            continue;
        };
        if known_paths.contains(&path.to_string_lossy().to_lowercase()) {
            continue;
        }
        let launcher = path.with_file_name(format!(
            "{} Launcher.exe",
            path.file_stem().unwrap_or_default().to_string_lossy()
        ));
        let path = if app["Version"] == "battlenet" && launcher.is_file() {
            launcher.as_path()
        } else {
            path
        };
        let target = path.to_string_lossy().into_owned();
        if known_paths.insert(target.to_lowercase()) {
            games.push(GameEntry {
                id: format!("nvidia_{id}"),
                name: name.to_string(),
                source: "nvidia".to_string(),
                launch_target: target,
                args: None,
                cover_url: None,
                last_played_at: None,
            });
        }
    }
}

#[tauri::command]
pub fn scan_steam_games(cfg_state: State<'_, ConfigState>) -> Result<Vec<GameEntry>, String> {
    let mut games = Vec::new();

    if let Some(steam_root) = get_steam_path() {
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
                            let cover_url = find_steam_cover_url(&steam_root, &id);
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

    if let Ok(cfg) = cfg_state.0.lock() {
        for cg in &cfg.custom_games {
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

    if let Some(local) = dirs::data_local_dir() {
        add_nvidia_games(
            &mut games,
            &local.join("NVIDIA Corporation/NVIDIA App/NvBackend/ApplicationStorage.json"),
        );
    }

    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(games)
}

#[tauri::command]
pub fn add_custom_game(
    name: String,
    exe_path: String,
    args: Option<String>,
    cover_url: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<CustomGame, String> {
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
        args,
        cover_url,
    };
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    cfg.custom_games.push(game.clone());
    save_config_to_disk(&cfg)?;
    Ok(game)
}

#[tauri::command]
pub fn remove_custom_game(id: String, cfg_state: State<'_, ConfigState>) -> Result<(), String> {
    let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
    cfg.custom_games.retain(|g| g.id != id);
    save_config_to_disk(&cfg)?;
    Ok(())
}

#[tauri::command]
pub fn launch_game(
    name: String,
    source: String,
    launch_target: String,
    args: Option<String>,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    if source == "steam" || launch_target.starts_with("steam://") {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "start", "", &launch_target])
                .spawn()
                .map_err(|e| format!("Failed to launch Steam game: {e}"))?;
        }
        let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
        *g = Some(ActiveAppInfo {
            name,
            kind: "steam".to_string(),
            pid: None,
        });
        return Ok(());
    }

    let mut cmd = std::process::Command::new(&launch_target);
    if source == "nvidia" {
        if let Some(dir) = Path::new(&launch_target).parent() {
            cmd.current_dir(dir);
        }
    }
    if let Some(ref a) = args {
        let parts: Vec<&str> = a.split_whitespace().collect();
        cmd.args(parts);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch {launch_target}: {e}"))?;

    let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
    *g = Some(ActiveAppInfo {
        name,
        kind: "external".to_string(),
        pid: Some(child.id()),
    });
    Ok(())
}

#[tauri::command]
pub fn get_active_app(tracker: State<'_, ProcessTracker>) -> Option<ActiveAppInfo> {
    let mut guard = tracker.active.lock().ok()?;
    if let Some(ref info) = *guard {
        if let Some(pid) = info.pid {
            if !is_pid_alive(pid) {
                *guard = None;
                return None;
            }
        }
    }
    guard.clone()
}

#[tauri::command]
pub fn terminate_active_app(
    app: AppHandle,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    if let Some(win) = app.get_webview("web-viewer") {
        let _ = win.close();
    }

    let active_opt = {
        let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
        g.take()
    };

    if let Some(info) = active_opt {
        if let Some(pid) = info.pid {
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .output();
            }
        }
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
