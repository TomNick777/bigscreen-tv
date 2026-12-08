use crate::config::{app_data_dir, write_json_atomic, ConfigState, CustomGame};
use crate::games::{collect_steam_games, GameEntry};
use crate::tools_manager;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::process::{Child, Command};
use uuid::Uuid;

const WEB_UI_PORT: u16 = 47990;
// Apollo's action bits (list, view, launch) and five input bits.
const APOLLO_PLAYBACK_PERMISSIONS: u32 = 0x0700_1f00;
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
    pin_lock: tokio::sync::Mutex<()>,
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
    steam_games: &[GameEntry],
    tailscale_streaming: bool,
) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建主机引擎目录：{e}"))?;
    let apps_path = dir.join("apps.json");
    let state_path = dir.join("sunshine_state.json");
    let key_path = dir.join("sunshine.key");
    let cert_path = dir.join("sunshine.cert");
    let conf_path = dir.join("sunshine.conf");
    let log_path = dir.join("sunshine.log");

    let mut seen_names = HashSet::from(["desktop".to_string(), "current display".to_string()]);
    let mut apps = vec![
        serde_json::json!({
            "name": "Desktop",
            "image-path": "desktop.png",
            "virtual-display": true,
        }),
        serde_json::json!({
            "name": "Current Display",
            "image-path": "desktop.png",
            "virtual-display": false,
        }),
    ];
    for game in custom_games {
        let trimmed = game.name.trim();
        if trimmed.is_empty() || !seen_names.insert(trimmed.to_lowercase()) {
            continue;
        }
        let cmd = match &game.args {
            Some(args) if !args.trim().is_empty() => format!("\"{}\" {}", game.exe_path, args.trim()),
            _ => format!("\"{}\"", game.exe_path),
        };
        let working_dir = Path::new(&game.exe_path)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        apps.push(serde_json::json!({
            "name": trimmed,
            "cmd": cmd,
            "working-dir": working_dir,
            "virtual-display": true,
        }));
    }
    for game in steam_games {
        let trimmed = game.name.trim();
        if trimmed.is_empty() || !seen_names.insert(trimmed.to_lowercase()) {
            continue;
        }
        apps.push(serde_json::json!({
            "name": trimmed,
            "detached": [format!("cmd /c start \"\" \"{}\"", game.launch_target)],
            "auto-detach": true,
            "virtual-display": true,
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
    let address_family = if tailscale_streaming { "both" } else { "ipv4" };
    let conf_content = format!(
        "sunshine_name = {name}\n\
         origin_web_ui_allowed = pc\n\
         upnp = disabled\n\
         address_family = {address_family}\n\
         wan_encryption_mode = 2\n\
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
    pub(crate) async fn managed_process_running(&self) -> bool {
        let mut child = self.child.lock().await;
        if child.as_mut().is_some_and(|process| matches!(process.try_wait(), Ok(None))) {
            return true;
        }
        *child = None;
        false
    }

    pub async fn status(&self, app: &AppHandle) -> HostEngineStatus {
        let enabled = app
            .state::<ConfigState>()
            .0
            .lock()
            .map(|c| c.host_enabled)
            .unwrap_or(false);
        let apollo_path = find_apollo_exe(app);
        let managed_by_us = self.managed_process_running().await;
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
            "未安装 Apollo 主机引擎，请点击「一键完成本机准备」自动安装".to_string()
        })?;

        let dir = engine_dir();
        let creds = load_or_create_creds(&dir)?;

        let (device_name, custom_games, tailscale_streaming) = {
            let peer_info = app.state::<crate::peer::PeerState>().local_info(true);
            let (games, tailscale_streaming) = app
                .state::<ConfigState>()
                .0
                .lock()
                .map(|cfg| (cfg.custom_games.clone(), cfg.tailscale_streaming))
                .unwrap_or_default();
            (peer_info.device_name, games, tailscale_streaming)
        };
        let steam_games = tokio::task::spawn_blocking(|| collect_steam_games(false))
            .await
            .unwrap_or_default();
        let (conf_path, state_path) =
            write_isolated_config(&dir, &device_name, &custom_games, &steam_games, tailscale_streaming)?;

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
            let status = tokio::time::timeout(Duration::from_secs(30), init_cmd.status())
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
            let exited = {
                let mut guard = self.child.lock().await;
                if let Some(child) = guard.as_mut() {
                    if !matches!(child.try_wait(), Ok(None)) {
                        *guard = None;
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            };
            if exited {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        // Wait briefly for Apollo's GameStream HTTP port (47989) to also start listening
        // before reporting the host engine ready for pairing/streaming.
        if is_web_ui_listening().await {
            for _ in 0..15 {
                let gs_ready = tokio::time::timeout(
                    Duration::from_millis(300),
                    tokio::net::TcpStream::connect(("127.0.0.1", 47989)),
                )
                .await
                .map(|res| res.is_ok())
                .unwrap_or(false);
                if gs_ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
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

    pub async fn refresh_apps(&self, app: &AppHandle) -> Result<(), String> {
        let _op = self.op_lock.lock().await;
        let (host_enabled, custom_games, tailscale_streaming) = {
            let cfg_state = app.state::<ConfigState>();
            let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
            (cfg.host_enabled, cfg.custom_games.clone(), cfg.tailscale_streaming)
        };
        let managed = {
            let mut guard = self.child.lock().await;
            match guard.as_mut().map(|c| c.try_wait()) {
                Some(Ok(None)) => true,
                Some(_) => {
                    *guard = None;
                    false
                }
                None => false,
            }
        };
        if !host_enabled && !managed {
            return Ok(());
        }
        let device_name = app.state::<crate::peer::PeerState>().local_info(host_enabled).device_name;
        let steam_games = tokio::task::spawn_blocking(|| collect_steam_games(false))
            .await
            .unwrap_or_default();
        let dir = engine_dir();
        write_isolated_config(&dir, &device_name, &custom_games, &steam_games, tailscale_streaming)?;
        Ok(())
    }

    async fn build_web_ui_auth_cookie(client: &reqwest::Client, creds: &ManagedCreds) -> Option<String> {
        let login_url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/login");
        let resp = client
            .post(&login_url)
            .json(&serde_json::json!({
                "username": creds.username,
                "password": creds.password,
            }))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let cookies: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|val| val.to_str().ok())
            .filter_map(|raw| raw.split(';').next().map(str::trim))
            .filter(|kv| !kv.is_empty())
            .map(str::to_string)
            .collect();
        if cookies.is_empty() {
            None
        } else {
            Some(cookies.join("; "))
        }
    }

    fn apply_web_ui_auth(
        req: reqwest::RequestBuilder,
        creds: &ManagedCreds,
        session_cookie: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let req = req.basic_auth(&creds.username, Some(&creds.password));
        if let Some(cookie) = session_cookie {
            req.header(reqwest::header::COOKIE, cookie)
        } else {
            req
        }
    }

    async fn apollo_clients(
        client: &reqwest::Client,
        creds: &ManagedCreds,
        session_cookie: Option<&str>,
    ) -> Result<Option<Vec<serde_json::Value>>, String> {
        let url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/clients/list");
        let response = Self::apply_web_ui_auth(client.get(url), creds, session_cookie)
            .send()
            .await
            .map_err(|e| format!("无法读取已配对设备：{e}"))?;
        if matches!(response.status(), reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED) {
            return Ok(None);
        }
        let body: serde_json::Value = response
            .error_for_status()
            .map_err(|e| format!("无法读取已配对设备：{e}"))?
            .json()
            .await
            .map_err(|e| format!("无法解析已配对设备：{e}"))?;
        Ok(body["named_certs"].as_array().cloned())
    }

    async fn authorize_apollo_playback(
        client: &reqwest::Client,
        creds: &ManagedCreds,
        session_cookie: Option<&str>,
        pairing_name: &str,
        device_name: &str,
    ) -> Result<(), String> {
        let mut device = tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                let devices = Self::apollo_clients(client, creds, session_cookie)
                    .await?
                    .ok_or_else(|| "主机暂时无法列出已配对设备".to_string())?;
                if let Some(device) = devices.into_iter().find(|device| device["name"] == pairing_name) {
                    return Ok::<_, String>(device);
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .map_err(|_| "已提交 PIN，但未等到该设备完成配对".to_string())??;
        device["name"] = device_name.into();
        device["perm"] = APOLLO_PLAYBACK_PERMISSIONS.into();
        let url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/clients/update");
        let response: serde_json::Value = Self::apply_web_ui_auth(client.post(url), creds, session_cookie)
            .json(&device)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("设备已配对，无法设置开播权限：{e}"))?
            .json()
            .await
            .map_err(|e| format!("无法确认设备开播权限：{e}"))?;
        if response["status"].as_bool() != Some(true) {
            return Err("设备已配对，但主机未授予开播权限".into());
        }
        Ok(())
    }

    /// Clears any stale pending pairing sessions for `caller_ip` on newer Sunshine
    /// hosts (`GET /api/pin` + `DELETE /api/pin`) so a new `moonlight pair` never
    /// hits HTTP 409 ("A pairing session with this uniqueid already exists").
    pub async fn clear_pending_pairings_for_ip(&self, caller_ip: &str) {
        let _pin = self.pin_lock.lock().await;
        if !self.managed_process_running().await {
            return;
        }
        let dir = engine_dir();
        let Ok(creds) = load_or_create_creds(&dir) else {
            return;
        };
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(4))
            .build()
        else {
            return;
        };
        let session_cookie = Self::build_web_ui_auth_cookie(&client, &creds).await;
        let url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/pin");
        let Ok(resp) = Self::apply_web_ui_auth(client.get(&url), &creds, session_cookie.as_deref())
            .send()
            .await
        else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(body) = resp.json::<serde_json::Value>().await else {
            return;
        };
        let Some(pairings) = body["pairings"].as_array() else {
            return;
        };
        for item in pairings {
            let addr = item["address"].as_str().unwrap_or("");
            let matches_ip = addr.is_empty()
                || addr == caller_ip
                || addr.ends_with(&format!(":{caller_ip}"));
            if matches_ip {
                if let Some(id) = item["id"].as_str() {
                    let _ = Self::apply_web_ui_auth(
                        client.delete(&url),
                        &creds,
                        session_cookie.as_deref(),
                    )
                    .json(&serde_json::json!({ "pairing_id": id }))
                    .send()
                    .await;
                }
            }
        }
    }

    /// Submits a one-time 4-digit Moonlight pairing PIN to the locally managed
    /// Apollo/Sunshine Web UI (`127.0.0.1:47990/api/pin`). Supports both Apollo
    /// (`{pin, name}`) and newer Sunshine (`GET /api/pin` -> `{pairing_id, pin, name}`).
    pub async fn submit_local_pin(
        &self,
        app: &AppHandle,
        pin: &str,
        client_name: &str,
        caller_ip: Option<&str>,
    ) -> Result<(), String> {
        if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err("配对 PIN 必须为 4 位数字".into());
        }
        if caller_ip.is_some() && !self.managed_process_running().await {
            self.ensure_running(app).await?;
        }
        let _pin = self.pin_lock.lock().await;
        if !self.managed_process_running().await {
            return Err(
                "检测到系统级 Apollo/Sunshine 服务占用了 47990 端口，无法使用本机托管凭据自动配对。请在串流页点击「接管串流服务」。"
                    .into(),
            );
        }
        let dir = engine_dir();
        let creds = load_or_create_creds(&dir)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| format!("无法创建本地主机引擎客户端：{e}"))?;

        let safe_name = if client_name.trim().is_empty() {
            "BigScreen".to_string()
        } else {
            client_name.trim().chars().take(64).collect()
        };

        let session_cookie = Self::build_web_ui_auth_cookie(&client, &creds).await;
        let url = format!("https://127.0.0.1:{WEB_UI_PORT}/api/pin");

        // Check if this host implements Sunshine's `GET /api/pin` (which requires `pairing_id`).
        let pairing_id: Option<String> = match Self::apply_web_ui_auth(
            client.get(&url),
            &creds,
            session_cookie.as_deref(),
        )
        .send()
        .await
        {
            Ok(resp) if resp.status().is_success() => {
                let body: serde_json::Value = resp
                    .json()
                    .await
                    .map_err(|e| format!("解析待配对列表失败：{e}"))?;
                let pairings = body["pairings"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let picked = pairings
                    .iter()
                    .find(|item| {
                        let addr = item["address"].as_str().unwrap_or("");
                        caller_ip.is_some_and(|ip| addr == ip || addr.ends_with(&format!(":{ip}")))
                    })
                    .or_else(|| {
                        (pairings.len() == 1
                            && (caller_ip.is_none()
                                || pairings[0]["address"].as_str().unwrap_or("").is_empty()))
                        .then(|| &pairings[0])
                    })
                    .and_then(|item| item["id"].as_str())
                    .map(str::to_string);
                match picked {
                    Some(id) => Some(id),
                    None if caller_ip.is_none() && pairings.len() > 1 => {
                        return Err("当前有多个设备等待配对，请只保留 iPhone 的配对请求。".into());
                    }
                    None => {
                        return Err("主机尚未收到客户端配对握手，请稍候重试".into());
                    }
                }
            }
            _ => None,
        };

        let apollo_pairing = pairing_id.is_none()
            && Self::apollo_clients(&client, &creds, session_cookie.as_deref())
                .await?
                .is_some();
        // Apollo applies the submitted name only to the client completing this PIN exchange.
        let pairing_name = if apollo_pairing {
            Uuid::new_v4().simple().to_string()
        } else {
            safe_name.clone()
        };
        let payload = if let Some(ref id) = pairing_id {
            serde_json::json!({
                "pairing_id": id,
                "pin": pin,
                "name": pairing_name,
            })
        } else {
            serde_json::json!({
                "pin": pin,
                "name": pairing_name,
            })
        };

        let resp = Self::apply_web_ui_auth(client.post(&url), &creds, session_cookie.as_deref())
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("无法连接本地 Apollo/Sunshine 配对接口：{e}"))?;

        let status = resp.status();
        let body_text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("本地主机引擎拒绝了配对请求 ({status})：{body_text}"));
        }

        let body: serde_json::Value = serde_json::from_str(&body_text)
            .map_err(|e| format!("解析配对响应失败：{e}"))?;
        let ok = body["status"].as_bool().unwrap_or(false)
            || body["status"]
                .as_str()
                .map(|s| s.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
        if !ok {
            return Err(format!(
                "主机引擎未确认配对请求（{body_text}），请确认客户端正在等待配对"
            ));
        }
        if apollo_pairing {
            Self::authorize_apollo_playback(
                &client,
                &creds,
                session_cookie.as_deref(),
                &pairing_name,
                &safe_name,
            )
            .await?;
        }
        Ok(())
    }
}

pub fn schedule_apps_refresh(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let engine = handle.state::<HostEngineState>();
        let _ = engine.refresh_apps(&handle).await;
    });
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

pub(crate) async fn submit_manual_streaming_pin_for_app(app: &AppHandle, pin: &str) -> Result<(), String> {
    let host_enabled = app.state::<ConfigState>().0.lock()
        .map_err(|error| error.to_string())?.host_enabled;
    if !host_enabled {
        return Err("请先开启本机的「允许被串流」。".into());
    }
    let engine = app.state::<HostEngineState>();
    if !engine.managed_process_running().await {
        return Err("请先启动 BigScreen 托管的主机引擎，再在 iPhone 上发起配对。".into());
    }
    engine.submit_local_pin(app, pin, "iPhone", None).await
}

#[tauri::command]
pub async fn submit_manual_streaming_pin(app: AppHandle, pin: String) -> Result<(), String> {
    submit_manual_streaming_pin_for_app(&app, &pin).await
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

fn find_bundled_installer(file_name: &str) -> Option<PathBuf> {
    let root = tools_manager::bundled_streaming_root()?;
    let candidate = root.join("installers").join(file_name);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(windows)]
fn launch_installer(path: &Path) -> Result<(), String> {
    std::process::Command::new("cmd")
        .args(["/c", "start", "", &path.to_string_lossy()])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法启动内置安装程序：{e}"))
}

#[cfg(not(windows))]
fn launch_installer(_path: &Path) -> Result<(), String> {
    Err("仅 Windows 支持运行驱动安装程序".into())
}

#[cfg(windows)]
fn build_one_click_setup_script(
    bigscreen_exe: &Path,
    apollo_installer: Option<&Path>,
    vigem_installer: Option<&Path>,
    need_apollo: bool,
    need_vigem: bool,
) -> String {
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let mut lines = vec![
        "$ErrorActionPreference = 'Continue'".to_string(),
        "$failed = 0".to_string(),
    ];
    if need_apollo {
        if let Some(apollo) = apollo_installer {
            lines.push(format!(
                "$p = Start-Process -FilePath '{}' -ArgumentList '/S' -Wait -PassThru -NoNewWindow; if ($p.ExitCode -ne 0) {{ $failed = $p.ExitCode }}",
                esc(apollo)
            ));
        }
    }
    // Stop and disable conflicting system Apollo/Sunshine services so BigScreen
    // manages its isolated host instance with its own credentials and apps.json.
    for svc in ["ApolloService", "SunshineService"] {
        lines.push(format!("sc.exe stop {svc} 2>$null | Out-Null"));
        lines.push(format!("sc.exe config {svc} start= disabled 2>$null | Out-Null"));
    }
    lines.push("Get-Process -Name 'sunshine' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue".to_string());

    if need_vigem {
        if let Some(vigem) = vigem_installer {
            lines.push(format!(
                "$p = Start-Process -FilePath '{}' -ArgumentList '/quiet','/norestart' -Wait -PassThru -NoNewWindow; if ($p.ExitCode -ne 0 -and $p.ExitCode -ne 3010) {{ $failed = $p.ExitCode }}",
                esc(vigem)
            ));
        }
    }

    // Add idempotent Windows Defender Firewall rules for LAN discovery, mTLS control, and streaming.
    let exe_str = esc(bigscreen_exe);
    lines.push(format!(
        "netsh advfirewall firewall delete rule name='BigScreen TV Peer Control' 2>$null | Out-Null; \
         netsh advfirewall firewall add rule name='BigScreen TV Peer Control' dir=in action=allow program='{exe_str}' enable=yes profile=private,domain | Out-Null"
    ));
    lines.push(
        "netsh advfirewall firewall delete rule name='BigScreen TV mDNS' 2>$null | Out-Null; \
         netsh advfirewall firewall add rule name='BigScreen TV mDNS' dir=in action=allow protocol=UDP localport=5353 enable=yes profile=private,domain | Out-Null"
            .to_string(),
    );
    lines.push(
        "netsh advfirewall firewall delete rule name='BigScreen TV Streaming TCP' 2>$null | Out-Null; \
         netsh advfirewall firewall add rule name='BigScreen TV Streaming TCP' dir=in action=allow protocol=TCP localport=47984-47990,48010 enable=yes profile=private,domain | Out-Null"
            .to_string(),
    );
    lines.push(
        "netsh advfirewall firewall delete rule name='BigScreen TV Streaming UDP' 2>$null | Out-Null; \
         netsh advfirewall firewall add rule name='BigScreen TV Streaming UDP' dir=in action=allow protocol=UDP localport=47998-48010 enable=yes profile=private,domain | Out-Null"
            .to_string(),
    );
    lines.push("exit $failed".to_string());
    lines.join("\r\n")
}

#[tauri::command]
pub async fn setup_local_streaming_environment(
    app: AppHandle,
) -> Result<HostEngineStatus, String> {
    setup_streaming_environment(&app).await
}

pub(crate) async fn prepare_host_for_stream_request(app: &AppHandle) -> Result<(), String> {
    let engine = app.state::<HostEngineState>();
    let status = engine.status(app).await;
    if status.enabled && status.running && status.managed_by_us {
        return Ok(());
    }

    // A previously prepared host may have been paused. Reuse the installed
    // components when Apollo + ViGEmBus are ready and port 47990 isn't occupied
    // by an unmanaged service, matching StreamingView's readiness check.
    let environment = inspect_host_environment();
    if status.installed
        && environment.vigembus_installed
        && (!status.running || status.managed_by_us)
    {
        engine.ensure_running(app).await?;
        enable_stream_host(app, false)?;
    } else {
        setup_streaming_environment(app).await?;
    }
    Ok(())
}

fn enable_stream_host(app: &AppHandle, configure_tray: bool) -> Result<(), String> {
    let cfg_state = app.state::<ConfigState>();
    let (revision, updated_at) = {
        let mut cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        let mut updated = cfg.clone();
        updated.host_enabled = true;
        if configure_tray {
            updated.launch_mode = "tray".to_string();
            let detected = tools_manager::inspect_tools(&cfg.tools);
            if let Some(moonlight) = detected.iter().find(|tool| tool.id == "moonlight") {
                updated.tools.moonlight_path = moonlight.path.clone();
            }
            if let Some(apollo) = detected.iter().find(|tool| tool.id == "apollo") {
                updated.tools.apollo_path = apollo.path.clone();
            }
        }
        crate::config::save_config_to_disk(&updated)?;
        *cfg = updated;
        (cfg.shared_config_rev, cfg.shared_config_updated_at)
    };
    app.state::<crate::peer::PeerState>().refresh_mdns_registration(true, revision, updated_at);
    let _ = app.emit("settings:changed", ());
    let _ = app.emit("peer:updated", ());
    Ok(())
}

async fn setup_streaming_environment(app: &AppHandle) -> Result<HostEngineStatus, String> {
    #[cfg(not(windows))]
    {
        let _ = app;
        return Err("仅 Windows 支持一键环境准备".into());
    }

    #[cfg(windows)]
    {
        let env_before = inspect_host_environment();
        let apollo_installed = find_apollo_exe(app).is_some();
        let need_apollo = !apollo_installed || !env_before.vdd_installed;
        let need_vigem = !env_before.vigembus_installed;

        let apollo_installer = find_bundled_installer("Apollo-0.4.6.exe");
        let vigem_installer = find_bundled_installer("ViGEmBus_1.22.0_x64_x86_arm64.exe");

        if need_apollo && apollo_installer.is_none() && !apollo_installed {
            return Err("未找到内置 Apollo 安装程序，请重新安装最新版 BigScreen TV。".into());
        }
        if need_vigem && vigem_installer.is_none() {
            return Err("未找到内置 ViGEmBus 虚拟手柄驱动安装程序，请重新安装最新版 BigScreen TV。".into());
        }

        let current_exe = std::env::current_exe()
            .map_err(|e| format!("无法获取 BigScreen 程序路径：{e}"))?;
        let script_text = build_one_click_setup_script(
            &current_exe,
            apollo_installer.as_deref(),
            vigem_installer.as_deref(),
            need_apollo,
            need_vigem,
        );

        let script_path = std::env::temp_dir().join(format!(
            "bigscreen-setup-{}.ps1",
            Uuid::new_v4().simple()
        ));
        fs::write(&script_path, script_text)
            .map_err(|e| format!("无法写入环境配置脚本：{e}"))?;

        let esc_script = script_path.to_string_lossy().replace('\'', "''");
        let ps_cmd = format!(
            "$p = Start-Process -FilePath 'powershell.exe' \
             -ArgumentList @('-NoProfile','-ExecutionPolicy','Bypass','-WindowStyle','Hidden','-File','{esc_script}') \
             -Verb RunAs -Wait -PassThru; exit $p.ExitCode"
        );
        let status = tokio::task::spawn_blocking(move || {
            let mut cmd = std::process::Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", &ps_cmd]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.status()
        })
        .await
        .map_err(|e| format!("执行环境准备任务失败：{e}"))?
        .map_err(|e| format!("无法拉起管理员授权窗口：{e}"))?;

        let _ = fs::remove_file(&script_path);

        if !status.success() {
            return Err("未完成管理员授权或安装被取消，请重试。".into());
        }

        let _ = win_env::write_auto_start(true, true);
        let engine = app.state::<HostEngineState>();
        engine.ensure_running(app).await?;
        enable_stream_host(app, true)?;
        let host_status = engine.status(app).await;
        Ok(host_status)
    }
}

#[tauri::command]
pub async fn install_vigembus_driver() -> Result<String, String> {
    let installer = find_bundled_installer("ViGEmBus_1.22.0_x64_x86_arm64.exe")
        .ok_or_else(|| "未找到内置 ViGEmBus 安装程序，请从 github.com/nefarius/ViGEmBus/releases 手动安装。".to_string())?;
    launch_installer(&installer)?;
    Ok("已启动内置 ViGEmBus 虚拟手柄驱动安装程序，请在弹出的窗口中完成安装".into())
}

#[tauri::command]
pub async fn install_apollo_service_and_vdd() -> Result<String, String> {
    let installer = find_bundled_installer("Apollo-0.4.6.exe")
        .ok_or_else(|| "未找到内置 Apollo 安装程序，请从 github.com/ClassicOldSong/Apollo/releases 手动安装。".to_string())?;
    launch_installer(&installer)?;
    Ok("已启动内置 Apollo 主机与虚拟显示器安装程序，请在弹出的窗口中完成安装".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_installer_lookup_returns_none_for_missing_file() {
        assert!(find_bundled_installer("nonexistent-installer.exe").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn one_click_setup_script_disables_conflicting_services_and_adds_firewall_rules() {
        let script = build_one_click_setup_script(
            Path::new(r"D:\Program Files\BigScreen TV\bigscreen-tv.exe"),
            Some(Path::new(r"D:\Program Files\BigScreen TV\resources\streaming\installers\Apollo-0.4.6.exe")),
            Some(Path::new(r"D:\Program Files\BigScreen TV\resources\streaming\installers\ViGEmBus_1.22.0_x64_x86_arm64.exe")),
            true,
            true,
        );
        assert!(script.contains("Apollo-0.4.6.exe"));
        assert!(script.contains("'/S'"));
        assert!(script.contains("ViGEmBus_1.22.0_x64_x86_arm64.exe"));
        assert!(script.contains("sc.exe config ApolloService start= disabled"));
        assert!(script.contains("sc.exe config SunshineService start= disabled"));
        assert!(script.contains("BigScreen TV Peer Control"));
        assert!(script.contains("localport=5353"));
        assert!(script.contains("localport=47984-47990"));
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
        let game = CustomGame {
            id: "g1".into(),
            name: "Elden Ring".into(),
            exe_path: r"D:\Games\EldenRing\eldenring.exe".into(),
            args: Some("--fullscreen".into()),
            cover_url: None,
        };
        let games = [
            CustomGame { name: "current display".into(), ..game.clone() },
            game,
        ];
        let steam_games = vec![GameEntry {
            id: "steam_1091500".into(),
            name: "Cyberpunk 2077".into(),
            source: "steam".into(),
            launch_target: "steam://rungameid/1091500".into(),
            args: None,
            cover_url: None,
            last_played_at: None,
        }];
        let (conf_path, _) =
            write_isolated_config(dir.path(), "Study-PC", &games, &steam_games, false).unwrap();
        let conf = fs::read_to_string(&conf_path).unwrap();
        assert!(conf.contains("sunshine_name = Study-PC"));
        assert!(conf.contains("origin_web_ui_allowed = pc"));
        assert!(conf.contains("apps.json"));
        assert!(conf.lines().any(|line| line == "address_family = ipv4"));

        let apps_raw = fs::read_to_string(dir.path().join("apps.json")).unwrap();
        let apps_json: serde_json::Value = serde_json::from_str(&apps_raw).unwrap();
        let arr = apps_json["apps"].as_array().unwrap();
        assert_eq!(arr.len(), 4);
        assert_eq!(arr[0]["name"], "Desktop");
        assert_eq!(arr[0]["virtual-display"], true);
        assert_eq!(arr[1]["name"], "Current Display");
        assert_eq!(arr[1]["virtual-display"], false);
        assert!(arr[1]["cmd"].is_null());
        assert_eq!(arr[2]["name"], "Elden Ring");
        assert_eq!(arr[3]["name"], "Cyberpunk 2077");
        assert_eq!(
            arr[3]["detached"][0],
            "cmd /c start \"\" \"steam://rungameid/1091500\""
        );
    }

    #[test]
    fn tailscale_streaming_serves_games_over_both_address_families() {
        let dir = tempfile::tempdir().unwrap();
        let (conf_path, _) = write_isolated_config(dir.path(), "Study-PC", &[], &[], true).unwrap();
        let conf = fs::read_to_string(conf_path).unwrap();
        assert!(conf.lines().any(|line| line == "address_family = both"));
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
