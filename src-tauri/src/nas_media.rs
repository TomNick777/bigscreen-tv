use crate::config::{ConfigState, NetworkShare, NetworkShareKind};
use axum::{
    body::Body,
    http::{header, HeaderMap, Method, StatusCode},
    response::Response,
    routing::get,
    Router,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub resume_seconds: f64,
    pub stream_url: String,
    pub item_type: String,
    pub updated_at: i64,
    pub series_title: Option<String>,
    pub series_id: Option<String>,
    pub season_number: Option<u32>,
    pub episode_number: Option<u32>,
    pub episode_title: Option<String>,
    pub duration_seconds: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub video_size: Option<VideoSize>,
    pub poster_title: Option<String>,
    pub poster_year: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoSize {
    pub width: u32,
    pub height: u32,
}

impl VideoSize {
    pub(crate) fn new(width: u32, height: u32) -> Option<Self> {
        (width > 0 && height > 0).then_some(Self { width, height })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    pub stream_url: Option<String>,
}

pub(crate) fn is_video_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        ".mkv", ".mp4", ".m4v", ".avi", ".mov", ".ts", ".m2ts", ".mpg", ".mpeg", ".webm", ".flv",
        ".wmv", ".rmvb", ".rm",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

pub(crate) fn is_subtitle_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".srt", ".ass", ".ssa", ".vtt", ".sub"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub(crate) fn webdav_target(share: &NetworkShare, target: &str) -> Result<Url, String> {
    let root = Url::parse(&share.path).map_err(|e| e.to_string())?;
    let url = Url::parse(target).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.origin() != root.origin() {
        return Err("WebDAV 目标与共享地址不同源".into());
    }
    Ok(url)
}

fn decoded_webdav_path(url: &Url) -> String {
    let raw = url.path().trim_end_matches('/');
    urlencoding::decode(raw)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.to_owned())
}

fn parse_webdav_xml(xml: &str, directory: &Url) -> Result<Vec<ShareEntry>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let mut base = directory.clone();
    if !base.path().ends_with('/') {
        base.path_segments_mut()
            .map_err(|_| "无效的 WebDAV 目录")?
            .push("");
    }
    let base_decoded = decoded_webdav_path(&base);
    let mut entries = Vec::new();
    for response in doc.descendants().filter(|n| n.has_tag_name("response")) {
        let Some(href) = response
            .children()
            .find(|n| n.has_tag_name("href"))
            .and_then(|n| n.text())
        else {
            continue;
        };
        let Ok(url) = base.join(href.trim()) else {
            continue;
        };
        let decoded = decoded_webdav_path(&url);
        if url.origin() != base.origin() || decoded == base_decoded {
            continue;
        }
        let segment = url
            .path()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("");
        let name = urlencoding::decode(segment)
            .unwrap_or_else(|_| segment.into())
            .into_owned();
        if name.is_empty() {
            continue;
        }
        let is_dir = url.path().ends_with('/')
            || response.descendants().any(|n| n.has_tag_name("collection"));
        let size_bytes = (!is_dir)
            .then(|| {
                response
                    .descendants()
                    .find(|n| n.has_tag_name("getcontentlength"))
                    .and_then(|n| n.text())
                    .and_then(|s| s.trim().parse::<u64>().ok())
            })
            .flatten();
        if is_dir || is_video_file(&name) {
            entries.push(ShareEntry {
                name,
                full_path: url.to_string(),
                is_dir,
                size_bytes,
                stream_url: (!is_dir).then(|| url.to_string()),
            });
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(entries)
}

fn parse_webdav_subtitles(xml: &str, directory: &Url, video_stem: &str) -> Vec<(String, Url)> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    let mut base = directory.clone();
    if !base.path().ends_with('/') {
        if let Ok(mut segs) = base.path_segments_mut() {
            segs.push("");
        }
    }
    let stem_lower = video_stem.to_lowercase();
    let mut found = Vec::new();
    for response in doc.descendants().filter(|n| n.has_tag_name("response")) {
        let Some(href) = response
            .children()
            .find(|n| n.has_tag_name("href"))
            .and_then(|n| n.text())
        else {
            continue;
        };
        let Ok(url) = base.join(href.trim()) else {
            continue;
        };
        if url.origin() != base.origin() || url.path().ends_with('/') {
            continue;
        }
        let segment = url.path().rsplit('/').next().unwrap_or("");
        let name = urlencoding::decode(segment)
            .unwrap_or_else(|_| segment.into())
            .into_owned();
        if !is_subtitle_file(&name) {
            continue;
        }
        let lower = name.to_lowercase();
        if !stem_lower.is_empty() && lower.starts_with(&stem_lower) {
            let ext = name.rsplit('.').next().unwrap_or("srt").to_lowercase();
            found.push((ext, url));
        }
    }
    found.truncate(8);
    found
}

static BROWSE_CLIENTS: LazyLock<Mutex<HashMap<String, reqwest::Client>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static PLAYBACK_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    // Allow cross-origin http/https 302 direct-link redirects (e.g. Alist/OpenList).
    // reqwest automatically strips sensitive headers like Authorization on cross-host redirects.
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if !matches!(attempt.url().scheme(), "http" | "https") || attempt.previous().len() >= 10
            {
                attempt.error("WebDAV 重定向超出允许范围")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .expect("WebDAV playback client")
});

fn webdav_browse_client(url: &Url) -> Result<reqwest::Client, String> {
    let origin_key = url.origin().ascii_serialization();
    if let Ok(guard) = BROWSE_CLIENTS.lock() {
        if let Some(client) = guard.get(&origin_key) {
            return Ok(client.clone());
        }
    }
    let origin = url.origin();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.url().origin() != origin || attempt.previous().len() >= 10 {
                attempt.error("WebDAV 重定向超出允许范围")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    if let Ok(mut guard) = BROWSE_CLIENTS.lock() {
        if guard.len() > 32 {
            guard.clear();
        }
        guard.insert(origin_key, client.clone());
    }
    Ok(client)
}

async fn discover_webdav_subtitles(
    video_url: &Url,
    username: Option<&str>,
    password: Option<&str>,
) -> Vec<(String, Url)> {
    let Ok(parent) = video_url.join("./") else {
        return Vec::new();
    };
    let segment = video_url.path().rsplit('/').next().unwrap_or("");
    let filename = urlencoding::decode(segment)
        .unwrap_or_else(|_| segment.into())
        .into_owned();
    let stem = Path::new(&filename)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if stem.is_empty() {
        return Vec::new();
    }
    let Ok(client) = webdav_browse_client(&parent) else {
        return Vec::new();
    };
    let Ok(method) = reqwest::Method::from_bytes(b"PROPFIND") else {
        return Vec::new();
    };
    let mut req = client.request(method, parent.clone()).header("Depth", "1");
    if let Some(user) = username.filter(|u| !u.is_empty()) {
        req = req.basic_auth(user, password);
    }
    let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_secs(3), req.send()).await else {
        return Vec::new();
    };
    let Ok(resp) = resp.error_for_status() else {
        return Vec::new();
    };
    let dir = resp.url().clone();
    let Ok(xml) = resp.text().await else {
        return Vec::new();
    };
    parse_webdav_subtitles(&xml, &dir, &stem)
}

async fn proxy_upstream(
    client: &reqwest::Client,
    method: Method,
    upstream_url: Url,
    headers: HeaderMap,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<Response, StatusCode> {
    let mut request = client.request(method, upstream_url);
    if let Some(username) = username.filter(|u| !u.is_empty()) {
        request = request.basic_auth(username, password);
    }
    for key in [header::RANGE, header::IF_RANGE] {
        if let Some(value) = headers.get(&key) {
            request = request.header(key, value);
        }
    }
    let upstream = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut response = Response::builder().status(upstream.status());
    for key in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::ETAG,
        header::LAST_MODIFIED,
        header::CONTENT_ENCODING,
    ] {
        if let Some(value) = upstream.headers().get(&key) {
            response = response.header(key, value);
        }
    }
    response
        .body(Body::from_stream(upstream.bytes_stream()))
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

// Keep credentials in the backend and forward range requests for seeking.
pub(crate) async fn webdav_playback(
    url: Url,
    username: Option<String>,
    password: Option<String>,
) -> Result<(String, tokio::task::JoinHandle<()>), String> {
    let (target, _, relay) = start_webdav_relay(url, username, password, Vec::new()).await?;
    Ok((target, relay))
}

pub(crate) async fn webdav_playback_with_subtitles(
    url: Url,
    username: Option<String>,
    password: Option<String>,
) -> Result<(String, Vec<String>, tokio::task::JoinHandle<()>), String> {
    let subtitles =
        discover_webdav_subtitles(&url, username.as_deref(), password.as_deref()).await;
    start_webdav_relay(url, username, password, subtitles).await
}

async fn start_webdav_relay(
    url: Url,
    username: Option<String>,
    password: Option<String>,
    subtitles: Vec<(String, Url)>,
) -> Result<(String, Vec<String>, tokio::task::JoinHandle<()>), String> {
    let client = PLAYBACK_CLIENT.clone();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let base_token = uuid::Uuid::new_v4().to_string();
    let video_path = format!("/{base_token}");
    let mut router = Router::new().route(
        &video_path,
        get({
            let client = client.clone();
            let username = username.clone();
            let password = password.clone();
            move |method: Method, headers: HeaderMap| {
                let client = client.clone();
                let url = url.clone();
                let username = username.clone();
                let password = password.clone();
                async move {
                    proxy_upstream(
                        &client,
                        method,
                        url,
                        headers,
                        username.as_deref(),
                        password.as_deref(),
                    )
                    .await
                }
            }
        }),
    );
    let mut sub_urls = Vec::with_capacity(subtitles.len());
    for (idx, (ext, sub_url)) in subtitles.into_iter().enumerate() {
        let sub_path = format!("/{base_token}/sub/{idx}.{ext}");
        sub_urls.push(format!("http://{address}{sub_path}"));
        router = router.route(
            &sub_path,
            get({
                let client = client.clone();
                let username = username.clone();
                let password = password.clone();
                move |method: Method, headers: HeaderMap| {
                    let client = client.clone();
                    let sub_url = sub_url.clone();
                    let username = username.clone();
                    let password = password.clone();
                    async move {
                        proxy_upstream(
                            &client,
                            method,
                            sub_url,
                            headers,
                            username.as_deref(),
                            password.as_deref(),
                        )
                        .await
                    }
                }
            }),
        );
    }
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((format!("http://{address}{video_path}"), sub_urls, server))
}

#[tauri::command]
pub async fn browse_network_share(
    share_id: String,
    subpath: Option<String>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<ShareEntry>, String> {
    let share = {
        let cfg = cfg_state.0.lock().map_err(|e| e.to_string())?;
        cfg.network_shares
            .iter()
            .find(|s| s.id == share_id)
            .cloned()
            .ok_or_else(|| "Network share not found".to_string())?
    };

    match share.kind {
        NetworkShareKind::Smb => tauri::async_runtime::spawn_blocking(move || {
            crate::smb_connection::connect(&share)?;
            let root = fs::canonicalize(&share.path)
                .map_err(|e| format!("无法读取目录 {}: {e}", share.path))?;
            let target = match subpath {
                Some(ref sub) if !sub.is_empty() => Path::new(&share.path).join(sub),
                _ => Path::new(&share.path).to_path_buf(),
            };
            let canonical_target = fs::canonicalize(&target)
                .map_err(|e| format!("无法读取目录 {}: {e}", target.display()))?;
            if !canonical_target.starts_with(&root) {
                return Err("目标目录超出共享范围".into());
            }
            let read = fs::read_dir(&canonical_target)
                .map_err(|e| format!("无法读取目录 {}: {e}", canonical_target.display()))?;
            let mut entries = Vec::new();
            for entry in read.flatten() {
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                let name = entry.file_name().to_string_lossy().to_string();
                if !is_dir && !is_video_file(&name) {
                    continue;
                }
                let full_path = entry.path().to_string_lossy().to_string();
                entries.push(ShareEntry {
                    name,
                    full_path: full_path.clone(),
                    is_dir,
                    size_bytes: meta.map(|m| m.len()),
                    stream_url: if is_dir { None } else { Some(full_path) },
                });
            }
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
            Ok(entries)
        })
        .await
        .map_err(|error| error.to_string())?,
        NetworkShareKind::WebDav => {
            let target_url = subpath
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| share.path.clone());
            let target_url = webdav_target(&share, &target_url)?;
            let client = webdav_browse_client(&target_url)?;
            let method = reqwest::Method::from_bytes(b"PROPFIND").map_err(|e| e.to_string())?;
            let mut req = client.request(method, target_url).header("Depth", "1");
            if let Some(ref user) = share.username.as_deref().filter(|u| !u.is_empty()) {
                req = req.basic_auth(user, share.password.as_deref());
            }
            let resp = req
                .send()
                .await
                .and_then(|resp| resp.error_for_status())
                .map_err(|e| e.to_string())?;
            let directory = resp.url().clone();
            let xml = resp.text().await.map_err(|e| e.to_string())?;
            parse_webdav_xml(&xml, &directory)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webdav_resolves_directory_entries_and_excludes_self() {
        let directory = Url::parse("https://nas.example/dav/Movies").unwrap();
        let xml = r#"<v:multistatus xmlns:v="DAV:">
            <v:response><v:href>/dav/Movies/</v:href></v:response>
            <v:response><v:href>/dav/Movies/Drama/</v:href></v:response>
            <v:response><v:href>A%20B.mp4?x=1&amp;y=2</v:href></v:response>
            <v:response><v:href>https://nas.example/dav/Movies/C.mkv</v:href><v:propstat><v:prop><v:getcontentlength>4096</v:getcontentlength></v:prop></v:propstat></v:response>
        </v:multistatus>"#;
        let entries = parse_webdav_xml(xml, &directory).unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries[0].is_dir);
        assert_eq!(
            entries[0].full_path,
            "https://nas.example/dav/Movies/Drama/"
        );
        assert_eq!(entries[1].name, "A B.mp4");
        assert_eq!(
            entries[1].stream_url.as_deref(),
            Some("https://nas.example/dav/Movies/A%20B.mp4?x=1&y=2")
        );
        assert_eq!(entries[2].name, "C.mkv");
        assert_eq!(entries[2].size_bytes, Some(4096));
    }

    #[test]
    fn webdav_excludes_cjk_self_directory_regardless_of_percent_encoding_case() {
        let directory = Url::parse("https://nas.example/dav/%E7%94%B5%E5%BD%B1/").unwrap();
        let xml = r#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/dav/%e7%94%b5%e5%bd%b1/</d:href></d:response>
            <d:response><d:href>/dav/%e7%94%b5%e5%bd%b1/%e5%89%a7%e9%9b%86/</d:href></d:response>
            <d:response><d:href>/dav/%e7%94%b5%e5%bd%b1/clip.m4v</d:href></d:response>
        </d:multistatus>"#;
        let entries = parse_webdav_xml(xml, &directory).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "剧集");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "clip.m4v");
    }

    #[tokio::test]
    async fn webdav_playback_authenticates_range_requests() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/movie.mp4",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::AUTHORIZATION], "Basic dTpw");
                assert_eq!(headers[header::RANGE], "bytes=2-4");
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, "bytes 2-4/6")],
                    "cde",
                )
            }),
        );
        let upstream = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let url = Url::parse(&format!("http://{address}/movie.mp4")).unwrap();
        let (local_url, relay) = webdav_playback(url, Some("u".into()), Some("p".into()))
            .await
            .unwrap();
        let response = reqwest::Client::new()
            .get(local_url)
            .header(header::RANGE, "bytes=2-4")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-4/6");
        assert_eq!(response.text().await.unwrap(), "cde");
        relay.abort();
        upstream.abort();
    }
}
