use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    pub tv_monitor_name: Option<String>,
    pub tv_audio_device_id: Option<String>,
    pub auto_switch_on_launch: bool,
    pub restore_on_exit: bool,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            tv_monitor_name: None,
            tv_audio_device_id: None,
            auto_switch_on_launch: true,
            restore_on_exit: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ToolPaths {
    pub moonlight_path: Option<String>,
    pub mpv_path: Option<String>,
    pub wiliwili_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomGame {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub args: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamingHost {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub mac: String,
    pub moonlight_host: String,
    #[serde(default)]
    pub apps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaServerKind {
    Jellyfin,
    Emby,
    Plex,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaServer {
    pub id: String,
    pub kind: MediaServerKind,
    pub name: String,
    pub url: String,
    pub api_key: String,
    pub user_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkShareKind {
    Smb,
    WebDav,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetworkShare {
    pub id: String,
    pub kind: NetworkShareKind,
    pub name: String,
    pub path: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamingQuality {
    pub resolution: String,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl Default for StreamingQuality {
    fn default() -> Self {
        Self {
            resolution: "1920x1080".to_string(),
            fps: 60,
            bitrate_kbps: 40000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub display_settings: DisplaySettings,
    pub tools: ToolPaths,
    pub custom_games: Vec<CustomGame>,
    pub streaming_hosts: Vec<StreamingHost>,
    pub media_servers: Vec<MediaServer>,
    pub network_shares: Vec<NetworkShare>,
    pub tmdb_api_key: Option<String>,
    /// "web" | "wiliwili"
    pub bilibili_mode: String,
    pub ui_sounds: bool,
    /// "default" | "liquid-glass"
    pub theme: String,
    pub streaming_quality: StreamingQuality,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            display_settings: DisplaySettings::default(),
            tools: ToolPaths::default(),
            custom_games: Vec::new(),
            streaming_hosts: Vec::new(),
            media_servers: Vec::new(),
            network_shares: Vec::new(),
            tmdb_api_key: None,
            bilibili_mode: "web".to_string(),
            ui_sounds: true,
            theme: "default".to_string(),
            streaming_quality: StreamingQuality::default(),
        }
    }
}

pub struct ConfigState(pub Mutex<AppConfig>);

pub fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("BigScreen");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn config_file_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn load_config_from_disk() -> AppConfig {
    let path = config_file_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&raw) {
            return cfg;
        }
    }
    let cfg = AppConfig::default();
    let _ = save_config_to_disk(&cfg);
    cfg
}

pub fn save_config_to_disk(cfg: &AppConfig) -> Result<(), String> {
    let path = config_file_path();
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_config(state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    let guard = state.0.lock().map_err(|e| e.to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
pub fn save_config(
    config: AppConfig,
    previous: Option<AppConfig>,
    state: State<'_, ConfigState>,
    scraper: State<'_, crate::media_scrape::MediaScraper>,
) -> Result<AppConfig, String> {
    let mut guard = state.0.lock().map_err(|e| e.to_string())?;
    let config = match previous {
        Some(previous) => {
            let mut current = serde_json::to_value(&*guard).map_err(|e| e.to_string())?;
            let previous = serde_json::to_value(previous).map_err(|e| e.to_string())?;
            let next = serde_json::to_value(config).map_err(|e| e.to_string())?;
            merge_changes(&mut current, &previous, &next)?;
            serde_json::from_value(current).map_err(|e| e.to_string())?
        }
        None => config,
    };
    save_config_to_disk(&config)?;
    let rescan = guard.network_shares != config.network_shares || guard.tmdb_api_key != config.tmdb_api_key;
    *guard = config.clone();
    if rescan {
        scraper.rescan();
    }
    Ok(config)
}

pub fn merge_changes(current: &mut Value, previous: &Value, next: &Value) -> Result<(), String> {
    if previous == next || current == next {
        return Ok(());
    }
    if let (Value::Object(current), Value::Object(previous), Value::Object(next)) =
        (&mut *current, previous, next)
    {
        for (key, value) in next {
            if let (Some(existing), Some(original)) = (current.get_mut(key), previous.get(key)) {
                merge_changes(existing, original, value)?;
            }
        }
        return Ok(());
    }
    if current != previous {
        return Err("该设置已在另一台设备上修改，请重试。".into());
    }
    *current = next.clone();
    Ok(())
}
