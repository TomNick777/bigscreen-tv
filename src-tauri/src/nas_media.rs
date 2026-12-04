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
use std::fs;
use std::path::Path;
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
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
        ".mkv", ".mp4", ".avi", ".mov", ".ts", ".m2ts", ".webm", ".flv", ".wmv",
    ]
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

fn parse_webdav_xml(xml: &str, directory: &Url) -> Result<Vec<ShareEntry>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
    let mut base = directory.clone();
    if !base.path().ends_with('/') {
        base.path_segments_mut()
            .map_err(|_| "无效的 WebDAV 目录")?
            .push("");
    }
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
        let path = url.path().trim_end_matches('/');
        if url.origin() != base.origin() || path == base.path().trim_end_matches('/') {
            continue;
        }
        let segment = path.rsplit('/').next().unwrap_or("");
        let name = urlencoding::decode(segment)
            .unwrap_or_else(|_| segment.into())
            .into_owned();
        let is_dir = url.path().ends_with('/')
            || response.descendants().any(|n| n.has_tag_name("collection"));
        if is_dir || is_video_file(&name) {
            entries.push(ShareEntry {
                name,
                full_path: url.to_string(),
                is_dir,
                size_bytes: None,
                stream_url: (!is_dir).then(|| url.to_string()),
            });
        }
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
    Ok(entries)
}

fn webdav_client(origin: &Url) -> Result<reqwest::Client, String> {
    let origin = origin.origin();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.url().origin() != origin || attempt.previous().len() >= 10 {
                attempt.error("WebDAV 重定向超出允许范围")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())
}

// Keep credentials in the backend and forward range requests for seeking.
pub(crate) async fn webdav_playback(
    url: Url,
    username: Option<String>,
    password: Option<String>,
) -> Result<(String, tokio::task::JoinHandle<()>), String> {
    let client = webdav_client(&url)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| e.to_string())?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let router = Router::new().route(
        &path,
        get(move |method: Method, headers: HeaderMap| {
            let mut request = client.request(method, url.clone());
            if let Some(username) = &username {
                request = request.basic_auth(username, password.as_deref());
            }
            for key in [header::RANGE, header::IF_RANGE] {
                if let Some(value) = headers.get(&key) {
                    request = request.header(key, value);
                }
            }
            async move {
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
        }),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((format!("http://{address}{path}"), server))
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
            let target = match subpath {
                Some(ref sub) if !sub.is_empty() => Path::new(&share.path).join(sub),
                _ => Path::new(&share.path).to_path_buf(),
            };
            let read = fs::read_dir(&target)
                .map_err(|e| format!("无法读取目录 {}: {e}", target.display()))?;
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
        }).await.map_err(|error| error.to_string())?,
        NetworkShareKind::WebDav => {
            let target_url = subpath
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| share.path.clone());
            let target_url = webdav_target(&share, &target_url)?;
            let client = webdav_client(&target_url)?;
            let method = reqwest::Method::from_bytes(b"PROPFIND").map_err(|e| e.to_string())?;
            let mut req = client.request(method, target_url).header("Depth", "1");
            if let Some(ref user) = share.username {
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
            <v:response><v:href>https://nas.example/dav/Movies/C.mkv</v:href></v:response>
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
