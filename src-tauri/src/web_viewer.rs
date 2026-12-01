use crate::config::ConfigState;
use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use crate::windows_sys::move_window_to_monitor;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

#[derive(Default)]
pub struct WebViewerState(tokio::sync::Mutex<()>);

const YOUTUBE_TV_UA: &str = "Mozilla/5.0 (SMART-TV; LINUX; Tizen 6.5) AppleWebKit/537.36 (KHTML, like Gecko) 85.0.4183.93/6.5 TV Safari/537.36";

const BILIBILI_INIT_SCRIPT: &str = r#"
  window.addEventListener('DOMContentLoaded', () => {
    const style = document.createElement('style');
    style.textContent = `
      ::-webkit-scrollbar { width: 8px; height: 8px; }
      ::-webkit-scrollbar-thumb { background: rgba(255,255,255,0.25); border-radius: 4px; }
      #bs-tv-pill {
        position: fixed; bottom: 24px; right: 24px; z-index: 2147483647;
        padding: 10px 18px; border-radius: 999px;
        background: rgba(12, 16, 26, 0.85); color: #f1f5f9;
        border: 1px solid rgba(255,255,255,0.18); backdrop-filter: blur(12px);
        font: 600 13px/1.4 "Microsoft YaHei UI", sans-serif;
        pointer-events: none; transition: opacity 0.6s ease;
        box-shadow: 0 8px 24px rgba(0,0,0,0.45);
      }
    `;
    document.head.appendChild(style);

    const pill = document.createElement('div');
    pill.id = 'bs-tv-pill';
    pill.textContent = '手柄模式：左摇杆光标 · 右摇杆滚轮 · A 点击 · B 后退 · X 全屏 · Y 虚拟键盘 · Home 菜单';
    document.body.appendChild(pill);
    setTimeout(() => { pill.style.opacity = '0'; }, 7000);
  });

  window.addEventListener('keydown', (e) => {
    const tag = document.activeElement?.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA') return;
    if (e.key === 'f' || e.key === 'F') {
      const fsBtn = document.querySelector('.bpx-player-ctrl-full, .bilibili-player-video-btn-fullscreen');
      if (fsBtn) fsBtn.click();
    }
  });
"#;

async fn launch_web_viewer(
    app: &AppHandle,
    url: &str,
    title: &str,
    user_agent: Option<&str>,
    init_script: Option<&str>,
    mode: InputMode,
) -> Result<(), String> {
    let state = app.state::<WebViewerState>();
    let _launch = state.0.lock().await;
    if app.get_webview_window("web-viewer").is_some() {
        close_web_viewer(app.clone())?;
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.get_webview_window("web-viewer").is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .map_err(|_| "上一个视频窗口关闭超时".to_string())?;
    }

    let parsed = url.parse().map_err(|e| format!("Invalid URL: {e}"))?;
    let mut builder = WebviewWindowBuilder::new(app, "web-viewer", WebviewUrl::External(parsed))
        .title(title)
        .visible(false)
        .decorations(false)
        .focused(true);

    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    if let Some(script) = init_script {
        builder = builder.initialization_script(script);
    }

    let win = builder.build().map_err(|e| e.to_string())?;

    let tv_mon = app
        .state::<ConfigState>()
        .0
        .lock()
        .ok()
        .and_then(|c| c.display_settings.tv_monitor_name.clone());
    if let Err(error) = move_window_to_monitor(app, "web-viewer", tv_mon.as_deref())
        .and_then(|()| win.show().map_err(|err| err.to_string()))
    {
        let _ = win.close();
        return Err(error);
    }
    let _ = win.set_focus();

    if let Ok(mut g) = app.state::<GamepadState>().mode.lock() {
        *g = mode;
    }

    if let Ok(mut tracker) = app.state::<ProcessTracker>().active.lock() {
        *tracker = Some(ActiveAppInfo {
            name: title.to_string(),
            kind: "web-viewer".to_string(),
            pid: None,
        });
    }

    Ok(())
}

#[tauri::command]
pub async fn open_youtube_tv(app: AppHandle) -> Result<(), String> {
    launch_web_viewer(
        &app,
        "https://www.youtube.com/tv",
        "YouTube TV",
        Some(YOUTUBE_TV_UA),
        None,
        InputMode::YoutubeTv,
    )
    .await
}

#[tauri::command]
pub fn open_wiliwili_direct(
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    let wili_path = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tools
        .wiliwili_path
        .clone()
        .ok_or_else(|| "未检测到 wiliwili.exe，请先在设置页下载便携版".to_string())?;

    let child = std::process::Command::new(&wili_path)
        .spawn()
        .map_err(|e| format!("Failed to launch wiliwili: {e}"))?;
    let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
    *g = Some(ActiveAppInfo {
        name: "wiliwili (Bilibili)".to_string(),
        kind: "external".to_string(),
        pid: Some(child.id()),
    });
    Ok(())
}

#[tauri::command]
pub async fn open_bilibili(
    app: AppHandle,
    cfg_state: State<'_, ConfigState>,
    tracker: State<'_, ProcessTracker>,
) -> Result<(), String> {
    let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?.clone();
    if cfg.bilibili_mode == "wiliwili" {
        if let Some(ref wili_path) = cfg.tools.wiliwili_path {
            if std::path::Path::new(wili_path).exists() {
                let child = std::process::Command::new(wili_path)
                    .spawn()
                    .map_err(|e| format!("Failed to launch wiliwili: {e}"))?;
                let mut g = tracker.active.lock().map_err(|e| e.to_string())?;
                *g = Some(ActiveAppInfo {
                    name: "wiliwili (Bilibili)".to_string(),
                    kind: "external".to_string(),
                    pid: Some(child.id()),
                });
                return Ok(());
            }
        }
    }

    launch_web_viewer(
        &app,
        "https://www.bilibili.com",
        "哔哩哔哩 Bilibili",
        None,
        Some(BILIBILI_INIT_SCRIPT),
        InputMode::VirtualMouse,
    )
    .await
}

#[tauri::command]
pub fn close_web_viewer(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("web-viewer") {
        win.close().map_err(|err| err.to_string())?;
    }
    if let Ok(mut g) = app.state::<GamepadState>().mode.lock() {
        *g = InputMode::UiNav;
    }
    if let Ok(mut tracker) = app.state::<ProcessTracker>().active.lock() {
        if tracker
            .as_ref()
            .map(|a| a.kind == "web-viewer")
            .unwrap_or(false)
        {
            *tracker = None;
        }
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.set_focus();
    }
    Ok(())
}
