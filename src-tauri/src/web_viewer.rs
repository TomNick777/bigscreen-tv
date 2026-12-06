use crate::gamepad::{GamepadState, InputMode};
use crate::games::{ActiveAppInfo, ProcessTracker};
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Duration;
use tauri::{
    webview::{NewWindowResponse, WebviewBuilder},
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl,
};
use tokio::sync::OnceCell;

const BILI_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static BILI_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(BILI_USER_AGENT)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("Bilibili HTTP client")
});

static ANON_BUVID3: OnceCell<String> = OnceCell::const_new();

#[derive(Default)]
pub struct WebViewerState(tokio::sync::Mutex<()>);

fn parse_duration_text(text: &str) -> u64 {
    text.trim()
        .split(':')
        .filter_map(|part| part.trim().parse::<u64>().ok())
        .fold(0u64, |sum, n| sum.saturating_mul(60).saturating_add(n))
}

fn normalize_bili_pic(pic: &str) -> String {
    let trimmed = pic.trim();
    if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_owned()
    }
}

fn clean_bili_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn cookie_header_for_url(app: &AppHandle, url: &tauri::Url) -> Result<String, String> {
    let view = app.get_webview("main").ok_or("主界面未就绪")?;
    let cookies = view
        .cookies_for_url(url.clone())
        .map_err(|_| "无法读取应用内登录状态")?;
    Ok(cookies
        .iter()
        .map(|c| format!("{}={}", c.name(), c.value()))
        .collect::<Vec<_>>()
        .join("; "))
}

async fn anonymous_buvid3() -> Option<&'static str> {
    ANON_BUVID3
        .get_or_try_init(|| async {
            let resp: Value = BILI_CLIENT
                .get("https://api.bilibili.com/x/frontend/finger/spi")
                .header("Referer", "https://www.bilibili.com/")
                .send()
                .await
                .map_err(|e| e.to_string())?
                .error_for_status()
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            resp["data"]["b_3"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|s| format!("buvid3={s}"))
                .ok_or_else(|| "missing buvid3".to_owned())
        })
        .await
        .ok()
        .map(String::as_str)
}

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
    open(
        app,
        "https://passport.bilibili.com/login",
        "登录哔哩哔哩",
        InputMode::BiliPlayer,
    )
    .await
}

#[tauri::command]
pub async fn bilibili_feed(
    app: AppHandle,
    feed: String,
    page: u32,
    offset: String,
) -> Result<Value, String> {
    let (endpoint, list_key) = match feed.as_str() {
        "popular" => ("x/web-interface/popular", "list"),
        "recommended" => ("x/web-interface/index/top/feed/rcmd", "item"),
        "following" => ("x/polymer/web-dynamic/v1/feed/all", "items"),
        _ => return Err("未知的视频栏目".into()),
    };
    let url: tauri::Url = format!("https://api.bilibili.com/{endpoint}")
        .parse()
        .map_err(|_| "无效接口")?;
    let mut request = BILI_CLIENT
        .get(url.clone())
        .header("Referer", "https://www.bilibili.com/")
        .header("Origin", "https://www.bilibili.com");
    if feed != "popular" {
        let cookie = cookie_header_for_url(&app, &url)?;
        if !cookie.is_empty() {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
    }
    request = match feed.as_str() {
        "recommended" => request.query(&[("fresh_type", 3), ("ps", 20), ("fresh_idx", page.max(1))]),
        "following" => request.query(&[("type", "video"), ("offset", offset.as_str())]),
        _ => request.query(&[("pn", page.max(1)), ("ps", 20)]),
    };
    let response: Value = request
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    if response["code"].as_i64() == Some(-101) {
        return Ok(json!({"videos": [], "needsLogin": true, "offset": null}));
    }
    if response["code"].as_i64() != Some(0) {
        return Err(response["message"]
            .as_str()
            .unwrap_or("视频暂时不可用")
            .into());
    }
    let data = &response["data"];
    let items = data[list_key].as_array().ok_or("视频列表格式异常")?;
    let mut videos = Vec::new();
    for item in items {
        let modules = &item["modules"];
        let archive = &modules["module_dynamic"]["major"]["archive"];
        let (video, pic, author, duration) = if feed == "following" {
            (
                archive,
                &archive["cover"],
                &modules["module_author"]["name"],
                parse_duration_text(archive["duration_text"].as_str().unwrap_or("")),
            )
        } else {
            (
                item,
                &item["pic"],
                &item["owner"]["name"],
                item["duration"].as_u64().unwrap_or(0),
            )
        };
        if let (Some(bvid), Some(pic_str)) = (
            video["bvid"].as_str().filter(|id| id.starts_with("BV")),
            pic.as_str(),
        ) {
            videos.push(json!({
                "bvid": bvid,
                "title": video["title"],
                "pic": normalize_bili_pic(pic_str),
                "owner": { "name": author },
                "duration": duration,
                "publishedAt": modules["module_author"]["pub_ts"]
                    .as_u64()
                    .or_else(|| item["pubdate"].as_u64())
                    .unwrap_or(0)
            }));
        }
    }
    let next = if data["has_more"].as_bool() == Some(true) {
        data["offset"].as_str()
    } else {
        None
    };
    Ok(json!({"videos": videos, "needsLogin": false, "offset": next}))
}

#[tauri::command]
pub async fn bili_search(
    app: AppHandle,
    query: String,
    page: Option<u32>,
) -> Result<Value, String> {
    let keyword = query.trim();
    if keyword.is_empty() {
        return Ok(json!({"videos": [], "needsLogin": false, "offset": null}));
    }
    let page_num = page.unwrap_or(1).max(1);
    let url: tauri::Url = "https://api.bilibili.com/x/web-interface/search/type"
        .parse()
        .map_err(|_| "无效接口")?;
    let mut request = BILI_CLIENT
        .get(url.clone())
        .header("Referer", "https://search.bilibili.com/")
        .header("Origin", "https://search.bilibili.com")
        .query(&[
            ("search_type", "video"),
            ("keyword", keyword),
            ("page", &page_num.to_string()),
            ("page_size", "20"),
        ]);
    let cookie = cookie_header_for_url(&app, &url).unwrap_or_default();
    if !cookie.is_empty() {
        request = request.header(reqwest::header::COOKIE, cookie);
    } else if let Some(buvid) = anonymous_buvid3().await {
        request = request.header(reqwest::header::COOKIE, buvid);
    }
    let response: Value = request
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    if response["code"].as_i64() != Some(0) {
        return Err(response["message"]
            .as_str()
            .unwrap_or("搜索暂时不可用")
            .into());
    }
    let data = &response["data"];
    let mut videos = Vec::new();
    if let Some(items) = data["result"].as_array() {
        for item in items {
            let Some(bvid) = item["bvid"].as_str().filter(|id| id.starts_with("BV")) else {
                continue;
            };
            let Some(pic_str) = item["pic"].as_str() else {
                continue;
            };
            let title = clean_bili_html(item["title"].as_str().unwrap_or(""));
            let duration = item["duration"]
                .as_str()
                .map(parse_duration_text)
                .or_else(|| item["duration"].as_u64())
                .unwrap_or(0);
            videos.push(json!({
                "bvid": bvid,
                "title": title,
                "pic": normalize_bili_pic(pic_str),
                "owner": { "name": item["author"].as_str().unwrap_or("") },
                "duration": duration,
                "publishedAt": item["pubdate"].as_u64().unwrap_or(0)
            }));
        }
    }
    let total_pages = data["numPages"].as_u64().unwrap_or(1);
    let next = if (page_num as u64) < total_pages {
        Some((page_num + 1).to_string())
    } else {
        None
    };
    Ok(json!({"videos": videos, "needsLogin": false, "offset": next}))
}

#[tauri::command]
pub async fn open_bilibili(app: AppHandle, bvid: String) -> Result<(), String> {
    if bvid.len() != 12
        || !bvid.starts_with("BV")
        || !bvid.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Err("无效的视频编号".into());
    }
    open(
        app,
        &format!("https://www.bilibili.com/video/{bvid}/?autoplay=1"),
        "哔哩哔哩",
        InputMode::BiliPlayer,
    )
    .await
}

#[tauri::command]
pub fn close_web_viewer(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview("web-viewer") {
        win.close().map_err(|err| err.to_string())?;
    }
    if let Ok(mut g) = app.state::<GamepadState>().mode.lock() {
        if *g == InputMode::BiliPlayer {
            *g = InputMode::UiNav;
        }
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
    let _ = app.emit_to("main", "web-viewer:closed", ());
    Ok(())
}

pub fn close_if_open(app: &AppHandle) {
    if app.get_webview("web-viewer").is_some() {
        let _ = close_web_viewer(app.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bilibili_duration_and_cleans_search_markup() {
        assert_eq!(parse_duration_text("12:34"), 754);
        assert_eq!(parse_duration_text("1:02:03"), 3723);
        assert_eq!(parse_duration_text(""), 0);
        assert_eq!(
            clean_bili_html(r#"<em class="keyword">黑神话</em>：悟空 &amp; &quot;实机&quot;"#),
            r#"黑神话：悟空 & "实机""#
        );
        assert_eq!(
            normalize_bili_pic("//i0.hdslb.com/bfs/archive/abc.jpg"),
            "https://i0.hdslb.com/bfs/archive/abc.jpg"
        );
        assert_eq!(
            normalize_bili_pic("http://i0.hdslb.com/bfs/archive/abc.jpg"),
            "https://i0.hdslb.com/bfs/archive/abc.jpg"
        );
    }
}
