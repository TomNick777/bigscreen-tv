use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State};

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
    pub apollo_path: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaServerKind {
    Jellyfin,
    Emby,
    Plex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamingQuality {
    pub resolution: String,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl Default for StreamingQuality {
    fn default() -> Self {
        Self {
            resolution: "auto".to_string(),
            fps: 0,
            bitrate_kbps: 0,
        }
    }
}

/// Subset of AppConfig synchronized across mutually trusted BigScreen peers over mTLS.
/// Hardware/machine-specific fields (display_settings, tools, custom_games,
/// launch_mode, host_enabled, auto_sync_config) remain strictly local.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedConfig {
    pub media_servers: Vec<MediaServer>,
    pub network_shares: Vec<NetworkShare>,
    pub tmdb_api_key: Option<String>,
    pub ui_sounds: bool,
    pub theme: String,
    pub home_layout: String,
    pub streaming_quality: StreamingQuality,
}

impl Default for SharedConfig {
    fn default() -> Self {
        Self {
            media_servers: Vec::new(),
            network_shares: Vec::new(),
            tmdb_api_key: None,
            ui_sounds: true,
            theme: "default".to_string(),
            home_layout: "ps5".to_string(),
            streaming_quality: StreamingQuality::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub display_settings: DisplaySettings,
    pub tools: ToolPaths,
    pub custom_games: Vec<CustomGame>,
    #[serde(default)]
    pub favorite_games: Vec<String>,
    pub streaming_hosts: Vec<StreamingHost>,
    pub media_servers: Vec<MediaServer>,
    pub network_shares: Vec<NetworkShare>,
    pub tmdb_api_key: Option<String>,
    pub ui_sounds: bool,
    /// "default" | "liquid-glass"
    pub theme: String,
    /// "ps5" | "shelves"
    pub home_layout: String,
    pub streaming_quality: StreamingQuality,
    /// "tv" | "tray"
    pub launch_mode: String,
    pub host_enabled: bool,
    pub tailscale_streaming: bool,
    pub auto_sync_config: bool,
    pub shared_config_rev: u64,
    pub shared_config_updated_at: i64,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            display_settings: DisplaySettings::default(),
            tools: ToolPaths::default(),
            custom_games: Vec::new(),
            favorite_games: Vec::new(),
            streaming_hosts: Vec::new(),
            media_servers: Vec::new(),
            network_shares: Vec::new(),
            tmdb_api_key: None,
            ui_sounds: true,
            theme: "default".to_string(),
            home_layout: "ps5".to_string(),
            streaming_quality: StreamingQuality::default(),
            launch_mode: "tv".to_string(),
            host_enabled: false,
            tailscale_streaming: false,
            auto_sync_config: true,
            shared_config_rev: 0,
            shared_config_updated_at: 0,
        }
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl AppConfig {
    pub fn shared_profile(&self) -> SharedConfig {
        SharedConfig {
            media_servers: self.media_servers.clone(),
            network_shares: self.network_shares.clone(),
            tmdb_api_key: self.tmdb_api_key.clone(),
            ui_sounds: self.ui_sounds,
            theme: self.theme.clone(),
            home_layout: self.home_layout.clone(),
            streaming_quality: self.streaming_quality.clone(),
        }
    }

    pub fn has_meaningful_shared_config(&self) -> bool {
        self.shared_profile() != SharedConfig::default()
    }

    pub fn bump_shared_revision(&mut self, baseline_rev: u64) {
        self.shared_config_rev = self.shared_config_rev.max(baseline_rev).saturating_add(1);
        self.shared_config_updated_at = now_unix_ms();
    }

    pub fn apply_shared_profile(&mut self, shared: &SharedConfig, rev: u64, updated_at: i64) -> bool {
        let changed = self.shared_profile() != *shared;
        self.media_servers = shared.media_servers.clone();
        self.network_shares = shared.network_shares.clone();
        self.tmdb_api_key = shared.tmdb_api_key.clone();
        self.ui_sounds = shared.ui_sounds;
        self.theme = shared.theme.clone();
        self.home_layout = shared.home_layout.clone();
        self.streaming_quality = shared.streaming_quality.clone();
        self.shared_config_rev = rev;
        self.shared_config_updated_at = updated_at;
        changed
    }
}

pub struct ConfigState(pub Mutex<AppConfig>);

pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = crate::acceptance::directory() {
        return dir;
    }
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("BigScreen");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn config_file_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn load_config_from_disk() -> Result<AppConfig, String> {
    let mut cfg = read_config(&config_file_path())?;
    if cfg.shared_config_rev == 0 && cfg.has_meaningful_shared_config() {
        cfg.shared_config_rev = 1;
        cfg.shared_config_updated_at = now_unix_ms();
        let _ = save_config_to_disk(&cfg);
    }
    Ok(cfg)
}

fn read_config(path: &Path) -> Result<AppConfig, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            format!("配置文件格式错误：{}\n{e}\n请修复该文件，或将它改名后重新启动。", path.display())
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(AppConfig::default()),
        Err(e) => Err(format!("无法读取配置文件 {}：{e}", path.display())),
    }
}

pub fn save_config_to_disk(cfg: &AppConfig) -> Result<(), String> {
    write_json_atomic(&config_file_path(), cfg).map_err(|e| e.to_string())
}

pub(crate) fn write_json_atomic(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    write_json_atomic_inner(path, value, true)
}

pub(crate) fn write_json_compact_atomic(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    write_json_atomic_inner(path, value, false)
}

fn write_json_atomic_inner(path: &Path, value: &impl Serialize, pretty: bool) -> std::io::Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    if pretty {
        serde_json::to_writer_pretty(&mut temporary, value)?;
    } else {
        serde_json::to_writer(&mut temporary, value)?;
    }
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

#[tauri::command]
pub fn get_config(state: State<'_, ConfigState>) -> Result<AppConfig, String> {
    let guard = state.0.lock().map_err(|e| e.to_string())?;
    Ok(guard.clone())
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    config: AppConfig,
    previous: Option<AppConfig>,
    state: State<'_, ConfigState>,
    scraper: State<'_, crate::media_scrape::MediaScraper>,
    peer_state: State<'_, crate::peer::PeerState>,
) -> Result<AppConfig, String> {
    let mut guard = state.0.lock().map_err(|e| e.to_string())?;
    let mut config = match previous {
        Some(previous) => {
            let mut current = serde_json::to_value(&*guard).map_err(|e| e.to_string())?;
            let previous = serde_json::to_value(previous).map_err(|e| e.to_string())?;
            let next = serde_json::to_value(config).map_err(|e| e.to_string())?;
            merge_changes(&mut current, &previous, &next)?;
            serde_json::from_value(current).map_err(|e| e.to_string())?
        }
        None => config,
    };
    let shared_changed = guard.shared_profile() != config.shared_profile();
    if shared_changed {
        config.bump_shared_revision(guard.shared_config_rev);
    } else {
        // Keep current backend revision metadata intact
        config.shared_config_rev = guard.shared_config_rev;
        config.shared_config_updated_at = guard.shared_config_updated_at;
    }
    save_config_to_disk(&config)?;
    let rescan = guard.network_shares != config.network_shares || guard.tmdb_api_key != config.tmdb_api_key;
    let host_changed = guard.host_enabled != config.host_enabled;
    let tailscale_changed = guard.tailscale_streaming != config.tailscale_streaming;
    *guard = config.clone();
    drop(guard);
    if rescan {
        scraper.rescan();
    }
    if tailscale_changed {
        peer_state.refresh_tailscale(&app, config.tailscale_streaming);
    }
    if host_changed {
        peer_state.refresh_mdns_registration(config.host_enabled);
    }
    if shared_changed && config.auto_sync_config {
        peer_state.push_shared_config_to_peers(app);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_invalid_config_and_replaces_existing_valid_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut config = read_config(&path).unwrap();
        fs::write(&path, b"{").unwrap();
        assert!(read_config(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{");
        write_json_atomic(&path, &config).unwrap();
        config.ui_sounds = false;
        write_json_atomic(&path, &config).unwrap();
        assert!(!read_config(&path).unwrap().ui_sounds);
    }

    #[test]
    fn applying_shared_profile_syncs_media_and_preserves_local_only_settings() {
        let mut local = AppConfig::default();
        local.launch_mode = "tray".into();
        local.host_enabled = true;
        local.display_settings.tv_monitor_name = Some("DISPLAY2".into());
        local.tools.moonlight_path = Some("C:\\Moonlight.exe".into());

        let mut remote_shared = SharedConfig::default();
        remote_shared.tmdb_api_key = Some("shared-tmdb-key".into());
        remote_shared.network_shares.push(NetworkShare {
            id: "share".into(),
            kind: NetworkShareKind::Smb,
            name: "NAS Media".into(),
            path: "\\\\192.168.1.2\\movies".into(),
            username: Some("media".into()),
            password: Some("secret".into()),
        });
        remote_shared.home_layout = "shelves".into();
        remote_shared.streaming_quality.fps = 120;

        let fields = serde_json::to_value(local.shared_profile()).unwrap();
        for key in ["tools", "custom_games", "display_settings", "launch_mode", "host_enabled"] {
            assert!(fields.get(key).is_none());
        }
        let changed = local.apply_shared_profile(&remote_shared, 5, 1_700_000_000_000);
        assert!(changed);
        assert_eq!(local.tmdb_api_key.as_deref(), Some("shared-tmdb-key"));
        assert_eq!(local.network_shares.len(), 1);
        assert_eq!(local.network_shares[0].path, "\\\\192.168.1.2\\movies");
        assert_eq!(local.home_layout, "shelves");
        assert_eq!(local.streaming_quality.fps, 120);
        assert_eq!(local.shared_config_rev, 5);
        // Local-only fields untouched
        assert_eq!(local.launch_mode, "tray");
        assert!(local.host_enabled);
        assert_eq!(local.display_settings.tv_monitor_name.as_deref(), Some("DISPLAY2"));
        assert_eq!(local.tools.moonlight_path.as_deref(), Some("C:\\Moonlight.exe"));
    }

    #[test]
    fn favorite_games_defaults_empty_and_round_trips() {
        let legacy: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(legacy.favorite_games.is_empty());

        let mut cfg = AppConfig::default();
        cfg.favorite_games = vec!["steam_1091500".into(), "custom_1".into()];
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.favorite_games, vec!["steam_1091500", "custom_1"]);
    }
}
