use crate::config::{app_data_dir, write_json_atomic, ConfigState, CustomGame};
use crate::tools_manager;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};
use tokio::process::{Child, Command};
use uuid::Uuid;

const WEB_UI_PORT: u16 = 47990;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManagedCreds {
    username: String,
    password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostEngineStatus {
    pub enabled: bool,
    pub installed: bool,
    pub running: bool,
    pub managed_by_us: bool,
    pub apollo_path: Option<String>,
    pub web_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostEnvironmentStatus {
    pub vigembus_installed: bool,
    pub vdd_installed: bool,
    pub vdd_name: Option<String>,
    pub service_registered: bool,
    pub auto_start_enabled: bool,
    pub auto_start_tray: bool,
}

#[derive(Default)]
pub struct HostEngineState {
    op_lock: tokio::sync::Mutex<()>,
    child: tokio::sync::Mutex<Option<Child>>,
}

fn engine_dir() -> PathBuf {
    let dir = app_data_dir().join("host-engine");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn format_conf_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn load_or_create_creds(dir: &Path) -> Result<ManagedCreds, String> {
    let path = dir.join("managed_creds.json");
    match fs::read(&path) {
        Ok(bytes) => {
            if let Ok(creds) = serde_json::from_slice::<ManagedCreds>(&bytes) {
                if !creds.username.is_empty() && !creds.password.is_empty() {
                    return Ok(creds);
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("无法读取主机引擎凭据：{e}")),
    }
    let creds = ManagedCreds {
        username: "bigscreen".to_string(),
        password: Uuid::new_v4().simple().to_string(),
    };
    write_json_atomic(&path, &creds).map_err(|e| format!("无法保存主机引擎凭据：{e}"))?;
    Ok(creds)
}

fn write_isolated_config(
    dir: &Path,
    device_name: &str,
    custom_games: &[CustomGame],
) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建主机引擎目录：{e}"))?;
    let apps_path = dir.join("apps.json");
    let state_path = dir.join("sunshine_state.json");
    let key_path = dir.join("sunshine.key");
    let cert_path = dir.join("sunshine.cert");
    let conf_path = dir.join("sunshine.conf");
    let log_path = dir.join("sunshine.log");

    let mut apps = vec![serde_json::json!({
        "name": "Desktop",
        "image-path": "desktop.png",
    })];
    for game in custom_games {
        let cmd = match &game.args {
            Some(args) if !args.trim().is_empty() => format!("\"{}\" {}", game.exe_path, args.trim()),
            _ => format!("\"{}\"", game.exe_path),
        };
        let working_dir = Path::new(&game.exe_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        apps.push(serde_json::json!({
            "name": game.name,
            "cmd": cmd,
            "working-dir": working_dir,
        }));
    }
    let apps_doc = serde_json::json!({
        "env": {
            "PATH": "$(PATH):$(HOME)/.local/bin"
        },
        "apps": apps,
    });
    write_json_atomic(&apps_path, &apps_doc).map_err(|e| format!("无法写入 apps.json：{e}"))?;

    let sanitized_name: String = device_name
        .chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect();
    let conf_content = format!(
        "sunshine_name = {name}\n\
         origin_web_ui_allowed = pc\n\
         file_apps = {apps}\n\
         credentials_file = {state}\n\
         file_state = {state}\n\
         pkey = {key}\n\
         cert = {cert}\n\
         log_path = {log}\n",
        name = sanitized_name,
        apps = format_conf_path(&apps_path),
        state = format_conf_path(&state_path),
        key = format_conf_path(&key_path),
        cert = format_conf_path(&cert_path),
        log = format_conf_path(&log_path),
    );
    fs::write(&conf_path, conf_content).map_err(|e| format!("无法写入 sunshine.conf：{e}"))?;
    Ok((conf_path, state_path))
}

async fn is_web_ui_listening() -> bool {
    tokio::time::timeout(
        Duration::from_millis(500),
        tokio::net::TcpStream::connect(("127.0.0.1", WEB_UI_PORT)),
    )
    .await
    .map(|res| res.is_ok())
    .unwrap_or(false)
}

fn find_apollo_exe(app: &AppHandle) -> Option<String> {
    let cfg_state = app.state::<ConfigState>();
    let paths = cfg_state
        .0
        .lock()
        .map(|c| c.tools.clone())
        .unwrap_or_default();
    tools_manager::inspect_tools(&paths)
        .into_iter()
        .find(|t| t.id == "apollo")
        .and_then(|t| t.path)
}

impl HostEngineState {
    pub async fn status(&self, app: &AppHandle) -> HostEngineStatus {
        let enabled = app
            .state::<ConfigState>()
            .0
            .lock()
            .map(|c| c.host_enabled)
            .unwrap_or(false);
        let apollo_path = find_apollo_exe(app);
        let managed_by_us = {
            let mut guard = self.child.lock().await;
            if let Some(child) = guard.as_mut() {
                match child.try_wait() {
                    Ok(None) => true,
                    _ => {
                        *guard = None;
                        false
                    }
                }
            } else {
                false
            }
        };
        let running = managed_by_us || is_web_ui_listening().await;
        HostEngineStatus {
            enabled,
            installed: apollo_path.is_some(),
            running,
            managed_by_us,
            apollo_path,
            web_port: WEB_UI_PORT,
        }
    }

    pub async fn ensure_running(&self, app: &AppHandle) -> Result<HostEngineStatus, String> {
        let _op = self.op_lock.lock().await;
        let apollo_exe = find_apollo_exe(app).ok_or_else(|| {
            "未安装 Apollo 主机引擎，请从 Apollo 官方发布页手动安装".to_string()
        })?;

        let dir = engine_dir();
        let creds = load_or_create_creds(&dir)?;

        let (device_name, custom_games) = {
            let peer_info = app.state::<crate::peer::PeerState>().local_info(true);
            let games = app
                .state::<ConfigState>()
                .0
                .lock()
                .map(|c| c.custom_games.clone())
                .unwrap_or_default();
            (peer_info.device_name, games)
        };
        let (conf_path, state_path) = write_isolated_config(&dir, &device_name, &custom_games)?;

        let mut guard = self.child.lock().await;
        if let Some(child) = guard.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                drop(guard);
                return Ok(self.status(app).await);
            }
            *guard = None;
        }

        // If an external Apollo/Sunshine instance is already listening on 47990, don't double-spawn
        if is_web_ui_listening().await {
            drop(guard);
            return Ok(self.status(app).await);
        }

        // Initialize credentials on first launch if state file does not exist
        if !state_path.exists() {
            let mut init_cmd = Command::new(&apollo_exe);
            init_cmd
                .arg(&conf_path)
                .args(["--creds", &creds.username, &creds.password])
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(parent) = Path::new(&apollo_exe).parent() {
                init_cmd.current_dir(parent);
            }
            #[cfg(windows)]
            init_cmd.creation_flags(CREATE_NO_WINDOW);
            init_cmd.kill_on_drop(true);
            let status = tokio::time::timeout(Duration::from_secs(10), init_cmd.status())
                .await.map_err(|_| "初始化主机凭据超时".to_string())?
                .map_err(|e| format!("无法初始化主机凭据：{e}"))?;
            if !status.success() || !state_path.is_file() {
                return Err("主机凭据初始化失败。".into());
            }
        }

        let mut cmd = Command::new(&apollo_exe);
        cmd.arg(&conf_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(parent) = Path::new(&apollo_exe).parent() {
            cmd.current_dir(parent);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd
            .spawn()
            .map_err(|e| format!("无法启动 Apollo 主机引擎：{e}"))?;
        *guard = Some(child);
        drop(guard);

        for _ in 0..20 {
            if is_web_ui_listening().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }

        let current = self.status(app).await;
        if !current.running {
            let log_hint = fs::read_to_string(dir.join("sunshine.log"))
                .ok()
                .and_then(|text| {
                    text.lines()
                        .rev()
                        .find(|line| line.contains("Error:") || line.contains("Fatal:"))
                        .map(|line| format!("（{}）", line.trim()))
                })
                .unwrap_or_default();
            return Err(format!(
                "Apollo/Sunshine 主机引擎未能监听端口 47990，请检查防火墙或是否已有系统 Sunshine 实例占用{log_hint}"
            ));
        }
        Ok(current)
    }

    pub async fn stop(&self) {
        let _op = self.op_lock.lock().await;
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    pub async fn approve_pin(&self, pin: &str, client_name: &str) -> Result<(), String> {
        if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err("无效的 4 位配对 PIN".into());
        }
        let dir = engine_dir();
        let creds = load_or_create_creds(&dir)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|e| e.to_string())?;

        let url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/pin");
        let resp = client
            .post(&url)
            .basic_auth(&creds.username, Some(&creds.password))
            .json(&serde_json::json!({
                "pin": pin,
                "name": client_name,
            }))
            .send()
            .await
            .map_err(|e| format!("无法联系本机 Apollo PIN 接口：{e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            if status == reqwest::StatusCode::UNAUTHORIZED {
                return Err(
                    "目标主机 47990 端口正由系统已有的 Sunshine/Apollo 占用，无法自动提交配对 PIN。请先停止系统 Sunshine 服务后由 BigScreen 托管，或在「串流主机」页手动输入 PIN 配对。"
                        .into(),
                );
            }
            let text = resp.text().await.unwrap_or_default();
            return Err(format!("Apollo PIN 确认失败 ({status}): {}", text.trim()));
        }
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        if body.get("status").and_then(|v| v.as_bool()) == Some(false) {
            return Err("Apollo 尚未收到对应的配对请求或 PIN 不匹配".into());
        }
        Ok(())
    }

    pub fn list_configured_app_names(app: &AppHandle) -> Vec<String> {
        let mut names = vec!["Desktop".to_string()];
        if let Ok(cfg) = app.state::<ConfigState>().0.lock() {
            for game in &cfg.custom_games {
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&game.name)) {
                    names.push(game.name.clone());
                }
            }
        }
        names
    }
}

pub fn stop_managed_blocking(app: &AppHandle) {
    let state = app.state::<HostEngineState>();
    if let Ok(mut guard) = state.child.try_lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.start_kill();
        }
    };
}

#[tauri::command]
pub async fn get_host_engine_status(
    app: AppHandle,
    engine: State<'_, HostEngineState>,
) -> Result<HostEngineStatus, String> {
    Ok(engine.status(&app).await)
}

#[tauri::command]
pub async fn start_host_engine(
    app: AppHandle,
    engine: State<'_, HostEngineState>,
) -> Result<HostEngineStatus, String> {
    engine.ensure_running(&app).await
}

#[tauri::command]
pub async fn stop_host_engine(
    app: AppHandle,
    engine: State<'_, HostEngineState>,
) -> Result<HostEngineStatus, String> {
    engine.stop().await;
    Ok(engine.status(&app).await)
}

fn format_auto_start_command(exe_path: &Path, tray_mode: bool) -> String {
    if tray_mode {
        format!("\"{}\" --tray", exe_path.display())
    } else {
        format!("\"{}\"", exe_path.display())
    }
}

#[cfg(windows)]
mod win_env {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_VALUE_NAME: &str = "BigScreenTV";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn hklm_service_exists(service_name: &str) -> bool {
        let subkey = to_wide(&format!(r"SYSTEM\CurrentControlSet\Services\{service_name}"));
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if status.is_ok() {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            true
        } else {
            false
        }
    }

    pub fn read_auto_start() -> (bool, bool) {
        let subkey = to_wide(RUN_KEY);
        let val_name = to_wide(RUN_VALUE_NAME);
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if status.is_err() {
            return (false, false);
        }
        let mut buf = [0u8; 1024];
        let mut len = buf.len() as u32;
        let mut kind = REG_VALUE_TYPE::default();
        let query = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if query.is_err() || len < 2 {
            return (false, false);
        }
        let words: Vec<u16> = buf[..len as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&w| w != 0)
            .collect();
        let cmd = String::from_utf16_lossy(&words);
        let is_tray = cmd.contains("--tray") || cmd.contains("--minimized");
        (!cmd.trim().is_empty(), is_tray)
    }

    pub fn write_auto_start(enabled: bool, tray_mode: bool) -> Result<(), String> {
        let subkey = to_wide(RUN_KEY);
        let val_name = to_wide(RUN_VALUE_NAME);
        let mut hkey = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        }
        .ok()
        .map_err(|e| format!("无法打开 Windows 启动项注册表：{e}"))?;

        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("无法获取当前程序路径：{e}"))?;
            let value_str = format_auto_start_command(&exe, tray_mode);
            let wide = to_wide(&value_str);
            let bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
            };
            unsafe {
                RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes))
            }
            .ok()
            .map_err(|e| format!("写入开机自启失败：{e}"))
        } else {
            let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr())) };
            Ok(())
        };

        unsafe {
            let _ = RegCloseKey(hkey);
        }
        result
    }
}

#[cfg(not(windows))]
mod win_env {
    pub fn hklm_service_exists(_service_name: &str) -> bool {
        false
    }
    pub fn read_auto_start() -> (bool, bool) {
        (false, false)
    }
    pub fn write_auto_start(_enabled: bool, _tray_mode: bool) -> Result<(), String> {
        Err("仅 Windows 支持开机自启设置".into())
    }
}

pub fn inspect_host_environment() -> HostEnvironmentStatus {
    let vigembus_installed = win_env::hklm_service_exists("ViGEmBus");
    let vdd_candidates = [
        ("SudoVDA", "Apollo SudoVDA"),
        ("MttVDD", "Virtual Display Driver (MttVDD)"),
        ("IddSampleDriver", "IDD Virtual Display"),
    ];
    let detected_vdd = vdd_candidates
        .iter()
        .find(|(key, _)| win_env::hklm_service_exists(key))
        .map(|(_, label)| (*label).to_string());
    let service_registered =
        win_env::hklm_service_exists("SunshineService") || win_env::hklm_service_exists("ApolloService");
    let (auto_start_enabled, auto_start_tray) = win_env::read_auto_start();

    HostEnvironmentStatus {
        vigembus_installed,
        vdd_installed: detected_vdd.is_some(),
        vdd_name: detected_vdd,
        service_registered,
        auto_start_enabled,
        auto_start_tray,
    }
}

#[tauri::command]
pub fn get_host_environment() -> Result<HostEnvironmentStatus, String> {
    Ok(inspect_host_environment())
}

#[tauri::command]
pub fn set_windows_auto_start(
    enabled: bool,
    tray_mode: bool,
) -> Result<HostEnvironmentStatus, String> {
    win_env::write_auto_start(enabled, tray_mode)?;
    Ok(inspect_host_environment())
}

#[tauri::command]
pub async fn install_vigembus_driver() -> Result<String, String> {
    Err("请从 github.com/nefarius/ViGEmBus/releases 手动安装驱动。".into())
}

#[tauri::command]
pub async fn install_apollo_service_and_vdd() -> Result<String, String> {
    Err("请从 github.com/ClassicOldSong/Apollo/releases 手动安装 Apollo。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn installers_require_manual_installation() {
        assert!(install_vigembus_driver().await.is_err());
        assert!(install_apollo_service_and_vdd().await.is_err());
    }

    #[test]
    fn persists_managed_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_creds(dir.path()).unwrap();
        assert_eq!(first.username, "bigscreen");
        assert_eq!(first.password.len(), 32);
        let second = load_or_create_creds(dir.path()).unwrap();
        assert_eq!(first.password, second.password);
    }

    #[test]
    fn writes_isolated_sunshine_conf_and_apps_json() {
        let dir = tempfile::tempdir().unwrap();
        let games = vec![CustomGame {
            id: "g1".into(),
            name: "Elden Ring".into(),
            exe_path: r"D:\Games\EldenRing\eldenring.exe".into(),
            args: Some("--fullscreen".into()),
            cover_url: None,
        }];
        let (conf_path, _) = write_isolated_config(dir.path(), "Study-PC", &games).unwrap();
        let conf = fs::read_to_string(&conf_path).unwrap();
        assert!(conf.contains("sunshine_name = Study-PC"));
        assert!(conf.contains("origin_web_ui_allowed = pc"));
        assert!(conf.contains("apps.json"));

        let apps_raw = fs::read_to_string(dir.path().join("apps.json")).unwrap();
        let apps_json: serde_json::Value = serde_json::from_str(&apps_raw).unwrap();
        let arr = apps_json["apps"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["name"], "Desktop");
        assert_eq!(arr[1]["name"], "Elden Ring");
    }

    #[test]
    fn formats_auto_start_command_with_optional_tray_flag() {
        let exe = Path::new(r"D:\Program Files\BigScreen TV\bigscreen-tv.exe");
        assert_eq!(
            format_auto_start_command(exe, false),
            r#""D:\Program Files\BigScreen TV\bigscreen-tv.exe""#
        );
        assert_eq!(
            format_auto_start_command(exe, true),
            r#""D:\Program Files\BigScreen TV\bigscreen-tv.exe" --tray"#
        );
    }
}
