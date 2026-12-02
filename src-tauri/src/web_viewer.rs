use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use tauri::{
    webview::{NewWindowResponse, WebviewBuilder},
    AppHandle, Manager, PhysicalPosition, WebviewUrl,
};

#[derive(Default)]
pub struct WebViewerState(tokio::sync::Mutex<()>);

async fn open(app: AppHandle, url: &str, title: &str, mode: InputMode) -> Result<(), String> {
    let state = app.state::<WebViewerState>();
    let _launch = state.0.lock().await;
    if let Some(view) = app.get_webview("web-viewer") {
        view.close().map_err(|e| e.to_string())?;
    }
    let window = app.get_window("main").ok_or("主窗口未就绪")?;
    let nav_app = app.clone();
    let popup_app = app.clone();
    let builder = WebviewBuilder::new(
        "web-viewer",
        WebviewUrl::External(url.parse().map_err(|_| "无效的视频地址")?),
    )
    .auto_resize()
    .initialization_script(include_str!("video_view.js"))
    .on_navigation(move |url| {
        if url.scheme() == "bigscreen" {
            let app = nav_app.clone();
            match url.host_str() {
                Some("close") => {
                    tauri::async_runtime::spawn(async move {
                        let _ = close_web_viewer(app);
                    });
                }
                Some("overlay") => {
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::windows_sys::toggle_overlay(app, Some(true));
                    });
                }
                _ => {}
            }
            return false;
        }
        url.scheme() == "https"
    })
    .on_new_window(move |url, _| {
        if url.scheme() == "https" {
            if let Some(view) = popup_app.get_webview("web-viewer") {
                let _ = view.navigate(url);
            }
        }
        NewWindowResponse::Deny
    });
    let size = window.inner_size().map_err(|e| e.to_string())?;
    let view = window
        .add_child(builder, PhysicalPosition::new(0, 0), size)
        .map_err(|e| e.to_string())?;
    view.set_focus().map_err(|e| e.to_string())?;
    *app.state::<GamepadState>()
        .mode
        .lock()
        .map_err(|e| e.to_string())? = mode;
    *app.state::<ProcessTracker>()
        .active
        .lock()
        .map_err(|e| e.to_string())? = Some(ActiveAppInfo {
        name: title.into(),
        kind: "web-viewer".into(),
        pid: None,
        steam: None,
    });
    Ok(())
}

#[tauri::command]
pub async fn open_bilibili_login(app: AppHandle) -> Result<(), String> {
    open(app, "https://passport.bilibili.com/login", "登录哔哩哔哩", InputMode::BiliPlayer).await
}

#[tauri::command]
pub async fn bilibili_feed(app: AppHandle, feed: String, page: u32, offset: String) -> Result<serde_json::Value, String> {
    use serde_json::{json, Value};
    let (endpoint, list_key) = match feed.as_str() {
        "popular" => ("x/web-interface/popular", "list"),
        "recommended" => ("x/web-interface/index/top/feed/rcmd", "item"),
        "following" => ("x/polymer/web-dynamic/v1/feed/all", "items"),
        _ => return Err("未知的视频栏目".into()),
    };
    let url: tauri::Url = format!("https://api.bilibili.com/{endpoint}").parse().map_err(|_| "无效接口")?;
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())?;
    let mut request = client.get(url.clone()).header("Referer", "https://www.bilibili.com/");
    if feed != "popular" {
        let view = app.get_webview("main").ok_or("主界面未就绪")?;
        let cookies = view.cookies_for_url(url).map_err(|_| "无法读取应用内登录状态")?;
        let cookie = cookies.iter().map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; ");
        if !cookie.is_empty() {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
    }
    request = match feed.as_str() {
        "recommended" => request.query(&[("fresh_type", 3), ("ps", 20), ("fresh_idx", page)]),
        "following" => request.query(&[("type", "video"), ("offset", offset.as_str())]),
        _ => request.query(&[("pn", page.max(1)), ("ps", 20)]),
    };
    let response: Value = request.send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    if response["code"].as_i64() == Some(-101) {
        return Ok(json!({"videos": [], "needsLogin": true, "offset": null}));
    }
    if response["code"].as_i64() != Some(0) {
        return Err(response["message"].as_str().unwrap_or("视频暂时不可用").into());
    }
    let data = &response["data"];
    let items = data[list_key].as_array().ok_or("视频列表格式异常")?;
    let mut videos = Vec::new();
    for item in items {
        let modules = &item["modules"];
        let archive = &modules["module_dynamic"]["major"]["archive"];
        let (video, pic, author, duration) = if feed == "following" {
            (archive, &archive["cover"], &modules["module_author"]["name"], archive["duration_text"].as_str().unwrap_or("").split(':')
                .filter_map(|n| n.parse::<u64>().ok()).fold(0u64, |sum, n| sum.saturating_mul(60).saturating_add(n)))
        } else {
            (item, &item["pic"], &item["owner"]["name"], item["duration"].as_u64().unwrap_or(0))
        };
        if video["bvid"].as_str().is_some_and(|id| id.starts_with("BV")) && pic.is_string() {
            videos.push(json!({"bvid":video["bvid"], "title":video["title"], "pic":pic, "owner":{"name":author}, "duration":duration, "publishedAt": modules["module_author"]["pub_ts"].as_u64().or_else(|| item["pubdate"].as_u64()).unwrap_or(0)}));
        }
    }
    let next = if data["has_more"].as_bool() == Some(true) {data["offset"].as_str()} else {None};
    Ok(json!({"videos": videos, "needsLogin": false, "offset":next}))
}

#[tauri::command]
pub async fn open_bilibili(app: AppHandle, bvid: String) -> Result<(), String> {
    if bvid.len() != 12 || !bvid.starts_with("BV") || !bvid.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err("无效的视频编号".into());
    }
    open(app, &format!("https://www.bilibili.com/video/{bvid}/?autoplay=1"), "哔哩哔哩", InputMode::BiliPlayer).await
}

#[tauri::command]
pub fn close_web_viewer(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview("web-viewer") {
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
