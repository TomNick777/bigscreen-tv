use crate::config::{ConfigState, MediaServer, MediaServerKind};
use crate::media_details::{rows, text, CastMember, MediaMetadata};
use crate::nas_media::{MediaItem, VideoSize};
use reqwest::RequestBuilder;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::State;
use urlencoding::encode;

const MAX_CAST_MEMBERS: usize = 15;
const PLEX_PAGE_SIZE: usize = 200;
const PLEX_MAX_SECTION_ITEMS: usize = 600;
const JELLYFIN_PAGE_SIZE: usize = 250;
const JELLYFIN_MAX_CATALOG_ITEMS: usize = 1000;

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .expect("HTTP client")
});

static FAST_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("Fast HTTP client")
});

fn server_config(id: &str, state: &ConfigState) -> Result<MediaServer, String> {
    state
        .0
        .lock()
        .map_err(|error| error.to_string())?
        .media_servers
        .iter()
        .find(|server| server.id == id)
        .cloned()
        .ok_or_else(|| "找不到媒体服务器".to_owned())
}

fn user_id(server: &MediaServer) -> Result<&str, String> {
    server
        .user_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| "Jellyfin/Emby 需要填写 User ID".to_owned())
}

fn request_with(client: &reqwest::Client, server: &MediaServer, path: &str) -> RequestBuilder {
    let request = client
        .get(format!("{}{path}", server.url.trim_end_matches('/')))
        .header("Accept", "application/json");
    match server.kind {
        MediaServerKind::Plex => request
            .header("X-Plex-Token", &server.api_key)
            .header("X-Plex-Client-Identifier", "bigscreen-tv")
            .header("X-Plex-Product", "BigScreen TV"),
        _ => request.header("X-Emby-Token", &server.api_key),
    }
}

fn request(server: &MediaServer, path: &str) -> RequestBuilder {
    request_with(&CLIENT, server, path)
}

async fn json(request: RequestBuilder) -> Result<Value, String> {
    request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("媒体服务器请求失败：{}", error.without_url()))?
        .json()
        .await
        .map_err(|_| "媒体服务器返回了无法读取的数据".to_owned())
}

fn linked_url(server: &MediaServer, path: &str) -> Option<String> {
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let (parameter, separator) = (
        if matches!(server.kind, MediaServerKind::Plex) {
            "X-Plex-Token"
        } else {
            "api_key"
        },
        if path.contains('?') { '&' } else { '?' },
    );
    Some(format!(
        "{}{path}{separator}{parameter}={}",
        server.url.trim_end_matches('/'),
        encode(&server.api_key)
    ))
}

fn unsigned(value: &Value) -> Option<u32> {
    let number = value.as_u64().or_else(|| value.as_str()?.parse().ok())?;
    number.try_into().ok()
}

fn is_plex_video_section(section: &Value) -> bool {
    matches!(section["type"].as_str(), Some("movie" | "show"))
}

fn extract_jellyfin_subtitles(server: &MediaServer, item_id: &str, item: &Value) -> Vec<String> {
    let mut urls = Vec::new();
    let media_source = &item["MediaSources"][0];
    let source_id = text(&media_source["Id"]).unwrap_or_else(|| item_id.to_owned());
    let streams = if media_source["MediaStreams"].is_array() {
        &media_source["MediaStreams"]
    } else {
        &item["MediaStreams"]
    };
    for stream in rows(streams) {
        if stream["Type"] != "Subtitle" || stream["IsExternal"] != true {
            continue;
        }
        let delivery = stream["DeliveryUrl"]
            .as_str()
            .filter(|path| path.starts_with('/'))
            .map(str::to_owned)
            .or_else(|| {
                let index = unsigned(&stream["Index"])?;
                let codec = stream["Codec"]
                    .as_str()
                    .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric()))
                    .unwrap_or("srt");
                Some(format!(
                    "/Videos/{}/{}/Subtitles/{index}/0/Stream.{codec}",
                    encode(item_id),
                    encode(&source_id)
                ))
            });
        if let Some(url) = delivery.and_then(|path| linked_url(server, &path)) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls.truncate(12);
    urls
}

fn extract_plex_subtitles(server: &MediaServer, data: &Value) -> Vec<String> {
    let mut urls = Vec::new();
    for stream in rows(&data["MediaContainer"]["Metadata"][0]["Media"][0]["Part"][0]["Stream"]) {
        if unsigned(&stream["streamType"]) != Some(3) {
            continue;
        }
        if let Some(key) = stream["key"].as_str().filter(|path| path.starts_with('/')) {
            if let Some(url) = linked_url(server, key) {
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
        }
    }
    urls.truncate(12);
    urls
}

pub(crate) async fn external_subtitles(server: &MediaServer, item_id: &str) -> Vec<String> {
    let id = encode(item_id);
    match server.kind {
        MediaServerKind::Plex => {
            let Ok(data) =
                json(request_with(&FAST_CLIENT, server, &format!("/library/metadata/{id}"))).await
            else {
                return Vec::new();
            };
            extract_plex_subtitles(server, &data)
        }
        MediaServerKind::Jellyfin | MediaServerKind::Emby => {
            let Ok(user) = user_id(server) else {
                return Vec::new();
            };
            let req = if matches!(server.kind, MediaServerKind::Jellyfin) {
                request_with(&FAST_CLIENT, server, &format!("/Items/{id}")).query(&[("UserId", user)])
            } else {
                request_with(
                    &FAST_CLIENT,
                    server,
                    &format!("/Users/{}/Items/{id}", encode(user)),
                )
            };
            let Ok(item) = json(req).await else {
                return Vec::new();
            };
            extract_jellyfin_subtitles(server, item_id, &item)
        }
    }
}

pub(crate) async fn report_playback_progress(
    server: MediaServer,
    item_id: String,
    position_seconds: f64,
    duration_seconds: Option<f64>,
    paused: bool,
    finished: bool,
    stopped: bool,
) {
    let base = server.url.trim_end_matches('/');
    let id = encode(&item_id);
    match server.kind {
        MediaServerKind::Plex => {
            let state = if stopped {
                "stopped"
            } else if paused {
                "paused"
            } else {
                "playing"
            };
            let time_ms = (position_seconds.max(0.0) * 1000.0).round() as u64;
            let dur_ms = (duration_seconds.unwrap_or(0.0).max(0.0) * 1000.0).round() as u64;
            let _ = request_with(&FAST_CLIENT, &server, "/:/timeline")
                .query(&[
                    ("ratingKey", item_id.as_str()),
                    ("key", &format!("/library/metadata/{item_id}")),
                    ("state", state),
                    ("time", &time_ms.to_string()),
                    ("duration", &dur_ms.to_string()),
                ])
                .send()
                .await;
            if finished {
                let _ = request_with(&FAST_CLIENT, &server, "/:/scrobble")
                    .query(&[
                        ("key", item_id.as_str()),
                        ("identifier", "com.plexapp.plugins.library"),
                    ])
                    .send()
                    .await;
            }
        }
        MediaServerKind::Jellyfin | MediaServerKind::Emby => {
            let ticks = (position_seconds.max(0.0) * 10_000_000.0).round() as u64;
            let endpoint = if stopped {
                "/Sessions/Playing/Stopped"
            } else {
                "/Sessions/Playing/Progress"
            };
            let auth = r#"MediaBrowser Client="BigScreen TV", Device="Windows", DeviceId="bigscreen-tv", Version="0.1.9""#;
            let _ = FAST_CLIENT
                .post(format!("{base}{endpoint}"))
                .header("X-Emby-Token", &server.api_key)
                .header("X-Emby-Authorization", auth)
                .json(&json!({
                    "ItemId": item_id,
                    "PositionTicks": ticks,
                    "IsPaused": paused,
                    "PlayMethod": "DirectStream",
                }))
                .send()
                .await;
            if finished {
                if let Ok(user) = user_id(&server) {
                    let _ = FAST_CLIENT
                        .post(format!("{base}/Users/{}/PlayedItems/{id}", encode(user)))
                        .header("X-Emby-Token", &server.api_key)
                        .header("X-Emby-Authorization", auth)
                        .send()
                        .await;
                }
            }
        }
    }
}

#[derive(Serialize)]
pub struct MediaSegment {
    kind: &'static str,
    start: f64,
    end: f64,
}

fn segment(kind: &str, start: f64, end: f64) -> Option<MediaSegment> {
    let kind = match kind {
        "Intro" | "intro" => "intro",
        "Outro" | "credits" => "outro",
        _ => return None,
    };
    (start.is_finite() && end.is_finite() && start >= 0.0 && end > start).then_some(MediaSegment {
        kind,
        start,
        end,
    })
}

fn time_seconds(value: &Value, scale: f64) -> Option<f64> {
    Some(
        value
            .as_f64()
            .or_else(|| value.as_str()?.parse::<f64>().ok())?
            / scale,
    )
}

fn emby_segments(item: &Value) -> Vec<MediaSegment> {
    let mut chapters: Vec<_> = rows(&item["Chapters"])
        .filter_map(|chapter| Some((time_seconds(&chapter["StartPositionTicks"], 1e7)?, chapter)))
        .collect();
    chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut intro_start = None;
    let mut segments = Vec::new();
    for (index, &(start, chapter)) in chapters.iter().enumerate() {
        match chapter["MarkerType"].as_str() {
            Some("IntroStart") => intro_start = Some(start),
            Some("IntroEnd") => {
                if let Some(intro) = intro_start
                    .take()
                    .and_then(|intro| segment("Intro", intro, start))
                {
                    segments.push(intro);
                }
            }
            Some("CreditsStart") => {
                let end = chapters[index + 1..]
                    .iter()
                    .find(|(seconds, chapter)| {
                        *seconds > start && chapter["MarkerType"] != "CreditsStart"
                    })
                    .map(|(seconds, _)| *seconds)
                    .or_else(|| time_seconds(&item["RunTimeTicks"], 1e7));
                if let Some(outro) = end.and_then(|end| segment("Outro", start, end)) {
                    segments.push(outro);
                }
            }
            _ => {}
        }
    }
    segments
}

#[tauri::command]
pub async fn fetch_media_segments(
    server_id: String,
    item_id: String,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<MediaSegment>, String> {
    let server = server_config(&server_id, &cfg_state)?;
    let id = encode(&item_id);
    match server.kind {
        MediaServerKind::Jellyfin => {
            let data = json(request(&server, &format!("/MediaSegments/{id}"))).await?;
            Ok(rows(&data["Items"])
                .filter_map(|row| {
                    segment(
                        row["Type"].as_str()?,
                        time_seconds(&row["StartTicks"], 1e7)?,
                        time_seconds(&row["EndTicks"], 1e7)?,
                    )
                })
                .collect())
        }
        MediaServerKind::Emby => {
            let user = encode(user_id(&server)?);
            let item = json(request(&server, &format!("/Users/{user}/Items/{id}"))).await?;
            Ok(emby_segments(&item))
        }
        MediaServerKind::Plex => {
            let data = json(
                request(&server, &format!("/library/metadata/{id}"))
                    .query(&[("includeMarkers", "1")]),
            )
            .await?;
            Ok(rows(&data["MediaContainer"]["Metadata"][0]["Marker"])
                .filter_map(|row| {
                    segment(
                        row["type"].as_str()?,
                        time_seconds(&row["startTimeOffset"], 1000.0)?,
                        time_seconds(&row["endTimeOffset"], 1000.0)?,
                    )
                })
                .collect())
        }
    }
}

fn year(value: &Value) -> Option<String> {
    unsigned(value).map(|year| year.to_string())
}

fn timestamp(value: &Value) -> i64 {
    value
        .as_str()
        .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |date| date.timestamp())
}

fn jellyfin_image(server: &MediaServer, id: &str, kind: &str, width: u16) -> Option<String> {
    linked_url(
        server,
        &format!("/Items/{}/Images/{kind}?maxWidth={width}", encode(id)),
    )
}

fn jellyfin_item(server: &MediaServer, item: &Value) -> Option<MediaItem> {
    let id = text(&item["Id"])?;
    let title = text(&item["Name"]).unwrap_or_else(|| "未命名影片".to_owned());
    let item_type = text(&item["Type"]).unwrap_or_else(|| "Video".to_owned());
    let is_episode = item_type == "Episode";
    let series_id = text(&item["SeriesId"]);
    let series_title = text(&item["SeriesName"]);
    let poster_title = if is_episode {
        series_title.clone()
    } else {
        Some(title.clone())
    };
    let poster_id = series_id.as_deref().unwrap_or(&id);
    let art_id = item["ParentBackdropItemId"].as_str().unwrap_or(poster_id);
    let video_size = rows(&item["MediaStreams"])
        .chain(rows(&item["MediaSources"][0]["MediaStreams"]))
        .filter(|stream| stream["Type"] == "Video" && stream["IsExternal"] != true)
        .find_map(|stream| {
            VideoSize::new(unsigned(&stream["Width"])?, unsigned(&stream["Height"])?)
        });
    let episode_image = if item["ImageTags"]["Primary"].is_null()
        && !item["ImageTags"]["Thumb"].is_null()
    {
        "Thumb"
    } else {
        "Primary"
    };
    Some(MediaItem {
        poster_url: jellyfin_image(server, poster_id, "Primary", 600),
        backdrop_url: jellyfin_image(server, art_id, "Backdrop", 1280),
        thumbnail_url: is_episode
            .then(|| jellyfin_image(server, &id, episode_image, 480))
            .flatten(),
        video_size,
        stream_url: if matches!(item_type.as_str(), "Movie" | "Episode" | "Video") {
            linked_url(
                server,
                &format!("/Videos/{}/stream?static=true", encode(&id)),
            )
            .unwrap_or_default()
        } else {
            String::new()
        },
        id,
        title,
        item_type,
        series_title,
        series_id,
        poster_title,
        poster_year: (!is_episode)
            .then(|| year(&item["ProductionYear"]))
            .flatten(),
        overview: text(&item["Overview"]),
        resume_seconds: item["UserData"]["PlaybackPositionTicks"]
            .as_f64()
            .unwrap_or_default()
            / 10_000_000.0,
        updated_at: timestamp(&item["DateCreated"]),
        season_number: unsigned(&item["ParentIndexNumber"]),
        episode_number: unsigned(&item["IndexNumber"]),
        episode_title: None,
        duration_seconds: item["RunTimeTicks"]
            .as_u64()
            .and_then(|ticks| (ticks / 10_000_000).try_into().ok()),
    })
}

fn plex_key(value: &Value) -> Option<String> {
    text(value).or_else(|| value.as_u64().map(|id| id.to_string()))
}

fn plex_item(server: &MediaServer, item: &Value) -> Option<MediaItem> {
    let id = plex_key(&item["ratingKey"])?;
    let title = text(&item["title"]).unwrap_or_else(|| "未命名影片".to_owned());
    let item_type = text(&item["type"])?;
    if !matches!(item_type.as_str(), "movie" | "show" | "episode") {
        return None;
    }
    let series_title = text(&item["grandparentTitle"]);
    let episode = item_type == "episode";
    let poster_title = if episode {
        series_title.clone()
    } else {
        Some(title.clone())
    };
    let asset = |field: &str| {
        item[field]
            .as_str()
            .and_then(|path| linked_url(server, path))
    };
    let media = &item["Media"][0];
    Some(MediaItem {
        id,
        title,
        item_type,
        series_title,
        series_id: plex_key(&item["grandparentRatingKey"]),
        poster_title,
        poster_year: year(&item[if episode { "grandparentYear" } else { "year" }]),
        poster_url: asset(if episode { "grandparentThumb" } else { "thumb" }),
        backdrop_url: asset("art").or_else(|| asset("grandparentArt")),
        thumbnail_url: episode.then(|| asset("thumb")).flatten(),
        video_size: unsigned(&media["width"])
            .zip(unsigned(&media["height"]))
            .and_then(|(width, height)| VideoSize::new(width, height)),
        stream_url: media["Part"][0]["key"]
            .as_str()
            .and_then(|path| linked_url(server, path))
            .unwrap_or_default(),
        overview: text(&item["summary"]),
        resume_seconds: item["viewOffset"].as_f64().unwrap_or_default() / 1000.0,
        updated_at: item["updatedAt"]
            .as_i64()
            .or_else(|| item["addedAt"].as_i64())
            .unwrap_or_default(),
        season_number: unsigned(&item["parentIndex"]),
        episode_number: unsigned(&item["index"]),
        episode_title: None,
        duration_seconds: unsigned(&item["duration"]).map(|ms| ms / 1000),
    })
}

async fn fetch_plex_continue_watching(server: &MediaServer) -> Vec<MediaItem> {
    let data = match json(request(server, "/hubs/continueWatching")).await {
        Ok(data) => data,
        Err(_) => match json(request(server, "/library/onDeck")).await {
            Ok(data) => data,
            Err(_) => return Vec::new(),
        },
    };
    rows(&data["MediaContainer"]["Metadata"])
        .filter_map(|item| plex_item(server, item))
        .filter(|item| !item.stream_url.is_empty() && item.resume_seconds > 10.0)
        .collect()
}

#[tauri::command]
pub async fn fetch_media_items(
    server_id: String,
    catalog: Option<bool>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<MediaItem>, String> {
    let server = server_config(&server_id, &cfg_state)?;
    let catalog = catalog.unwrap_or(false);
    if matches!(server.kind, MediaServerKind::Plex) {
        let (libraries, resume_items) = tokio::join!(
            json(request(&server, "/library/sections")),
            async {
                if catalog {
                    fetch_plex_continue_watching(&server).await
                } else {
                    Vec::new()
                }
            }
        );
        let libraries = libraries?;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let page_size = if catalog { PLEX_PAGE_SIZE } else { 40 };
        let max_per_section = if catalog { PLEX_MAX_SECTION_ITEMS } else { 40 };
        for section in rows(&libraries["MediaContainer"]["Directory"])
            .filter(|section| is_plex_video_section(section))
        {
            let Some(key) = plex_key(&section["key"]) else {
                continue;
            };
            let mut start = 0usize;
            while start < max_per_section {
                let result = json(
                    request(&server, &format!("/library/sections/{}/all", encode(&key))).query(&[
                        ("X-Plex-Container-Start", start.to_string()),
                        ("X-Plex-Container-Size", page_size.to_string()),
                    ]),
                )
                .await;
                let Ok(result) = result else {
                    break;
                };
                let container = &result["MediaContainer"];
                let batch = rows(&container["Metadata"]).collect::<Vec<_>>();
                let count = batch.len();
                for raw in batch {
                    if let Some(item) = plex_item(&server, raw) {
                        if (!item.stream_url.is_empty() || (catalog && item.item_type == "show"))
                            && seen.insert(item.id.clone())
                        {
                            items.push(item);
                        }
                    }
                }
                let total = container["totalSize"].as_u64().map(|v| v as usize);
                start += count;
                if count < page_size || total.is_some_and(|t| start >= t) {
                    break;
                }
            }
        }
        for item in resume_items {
            if seen.insert(item.id.clone()) {
                items.push(item);
            }
        }
        return Ok(items);
    }

    let user = user_id(&server)?;
    let items_request = |types: &str, start_index: usize, limit: usize| {
        let request = if matches!(server.kind, MediaServerKind::Jellyfin) {
            request(&server, "/Items").query(&[("UserId", user)])
        } else {
            request(&server, &format!("/Users/{}/Items", encode(user)))
        };
        request.query(&[
            ("Recursive", "true"),
            ("IncludeItemTypes", types),
            ("Fields", "Overview,DateCreated,MediaStreams"),
            ("EnableUserData", "true"),
            ("SortBy", "DateCreated"),
            ("SortOrder", "Descending"),
            ("StartIndex", &start_index.to_string()),
            ("Limit", &limit.to_string()),
        ])
    };
    if !catalog {
        let result = json(items_request("Movie,Episode", 0, 60)).await?;
        return Ok(rows(&result["Items"])
            .filter_map(|item| jellyfin_item(&server, item))
            .collect());
    }
    let (first_page, resume) = tokio::join!(
        json(items_request("Movie,Series", 0, JELLYFIN_PAGE_SIZE)),
        json(items_request("Movie,Episode", 0, 40).query(&[("Filters", "IsResumable")])),
    );
    let first_page = first_page?;
    let total = first_page["TotalRecordCount"]
        .as_u64()
        .map(|v| v as usize)
        .unwrap_or(0);
    let mut items: Vec<_> = rows(&first_page["Items"])
        .filter_map(|item| jellyfin_item(&server, item))
        .collect();
    let mut seen: HashSet<String> = items.iter().map(|item| item.id.clone()).collect();
    let mut offset = rows(&first_page["Items"]).count();
    while offset < total.min(JELLYFIN_MAX_CATALOG_ITEMS) && offset >= JELLYFIN_PAGE_SIZE {
        let Ok(page) = json(items_request("Movie,Series", offset, JELLYFIN_PAGE_SIZE)).await else {
            break;
        };
        let batch_len = rows(&page["Items"]).count();
        if batch_len == 0 {
            break;
        }
        for item in rows(&page["Items"]).filter_map(|item| jellyfin_item(&server, item)) {
            if seen.insert(item.id.clone()) {
                items.push(item);
            }
        }
        offset += batch_len;
        if batch_len < JELLYFIN_PAGE_SIZE {
            break;
        }
    }
    if let Ok(resume) = resume {
        for item in rows(&resume["Items"]).filter_map(|item| jellyfin_item(&server, item)) {
            if item.resume_seconds > 10.0 && seen.insert(item.id.clone()) {
                items.push(item);
            }
        }
    }
    Ok(items)
}

#[derive(Serialize)]
pub struct ServerDetails {
    info: MediaMetadata,
    episodes: Option<Vec<MediaItem>>,
    item: Option<MediaItem>,
}

#[tauri::command]
pub async fn fetch_media_details(
    server_id: String,
    item_id: String,
    series: bool,
    cfg_state: State<'_, ConfigState>,
) -> Result<ServerDetails, String> {
    let server = server_config(&server_id, &cfg_state)?;
    let id = encode(&item_id);
    if matches!(server.kind, MediaServerKind::Plex) {
        let (details, episodes) = tokio::join!(
            json(request(&server, &format!("/library/metadata/{id}"))),
            async {
                if !series {
                    return None;
                }
                let data = json(request(
                    &server,
                    &format!("/library/metadata/{id}/allLeaves"),
                ))
                .await
                .ok()?;
                Some(
                    rows(&data["MediaContainer"]["Metadata"])
                        .filter_map(|item| plex_item(&server, item))
                        .filter(|item| !item.stream_url.is_empty())
                        .collect(),
                )
            }
        );
        let details = details?;
        let item = &details["MediaContainer"]["Metadata"][0];
        let asset = |value: &Value| value.as_str().and_then(|path| linked_url(&server, path));
        return Ok(ServerDetails {
            info: MediaMetadata {
                title: text(&item["title"]),
                overview: text(&item["summary"]),
                year: year(&item["year"]),
                duration_seconds: (!series)
                    .then(|| unsigned(&item["duration"]).map(|ms| ms / 1000))
                    .flatten(),
                poster_url: asset(&item["thumb"]),
                backdrop_url: asset(&item["art"]),
                rating: item["audienceRating"]
                    .as_f64()
                    .or_else(|| item["rating"].as_f64()),
                genres: rows(&item["Genre"])
                    .filter_map(|row| text(&row["tag"]))
                    .collect(),
                directors: rows(&item["Director"])
                    .filter_map(|row| text(&row["tag"]))
                    .collect(),
                cast: rows(&item["Role"])
                    .filter_map(|row| {
                        Some(CastMember {
                            name: text(&row["tag"])?,
                            role: text(&row["role"]),
                            image_url: asset(&row["thumb"]),
                        })
                    })
                    .take(MAX_CAST_MEMBERS)
                    .collect(),
                ..MediaMetadata::default()
            },
            episodes,
            item: (!series).then(|| plex_item(&server, item)).flatten(),
        });
    }
    let user = user_id(&server)?;
    let details_request = if matches!(server.kind, MediaServerKind::Jellyfin) {
        request(&server, &format!("/Items/{id}")).query(&[("UserId", user)])
    } else {
        request(&server, &format!("/Users/{}/Items/{id}", encode(user)))
    };
    let (details, episodes) = tokio::join!(json(details_request), async {
        if !series {
            return None;
        }
        let data = json(request(&server, &format!("/Shows/{id}/Episodes")).query(&[
            ("UserId", user),
            ("Fields", "Overview,MediaStreams"),
            ("IsMissing", "false"),
        ]))
        .await
        .ok()?;
        Some(
            rows(&data["Items"])
                .filter_map(|item| jellyfin_item(&server, item))
                .collect(),
        )
    });
    let item = details?;
    let filtered_people =
        |kind: &'static str| rows(&item["People"]).filter(move |person| person["Type"] == kind);
    Ok(ServerDetails {
        info: MediaMetadata {
            title: text(&item["Name"]),
            overview: text(&item["Overview"]),
            year: year(&item["ProductionYear"]),
            duration_seconds: (!series)
                .then(|| {
                    item["RunTimeTicks"]
                        .as_u64()
                        .and_then(|ticks| (ticks / 10_000_000).try_into().ok())
                })
                .flatten(),
            poster_url: jellyfin_image(&server, &item_id, "Primary", 780),
            backdrop_url: jellyfin_image(&server, &item_id, "Backdrop", 1280),
            rating: item["CommunityRating"].as_f64(),
            genres: rows(&item["Genres"]).filter_map(text).collect(),
            directors: filtered_people("Director")
                .filter_map(|person| text(&person["Name"]))
                .collect(),
            cast: filtered_people("Actor")
                .filter_map(|person| {
                    Some(CastMember {
                        name: text(&person["Name"])?,
                        role: text(&person["Role"]),
                        image_url: person["Id"]
                            .as_str()
                            .and_then(|id| jellyfin_image(&server, id, "Primary", 220)),
                    })
                })
                .take(MAX_CAST_MEMBERS)
                .collect(),
            ..MediaMetadata::default()
        },
        episodes,
        item: (!series).then(|| jellyfin_item(&server, &item)).flatten(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_server(kind: MediaServerKind) -> MediaServer {
        MediaServer {
            id: "s1".into(),
            kind,
            name: "Test".into(),
            url: "http://192.168.1.10:8096".into(),
            api_key: "token123".into(),
            user_id: Some("u1".into()),
        }
    }

    #[test]
    fn filters_plex_sections_to_video_only() {
        assert!(is_plex_video_section(&json!({"type": "movie", "key": "1"})));
        assert!(is_plex_video_section(&json!({"type": "show", "key": "2"})));
        assert!(!is_plex_video_section(&json!({"type": "artist", "key": "3"})));
        assert!(!is_plex_video_section(&json!({"type": "photo", "key": "4"})));
    }

    #[test]
    fn extracts_external_subtitles_for_jellyfin_and_plex() {
        let jf = test_server(MediaServerKind::Jellyfin);
        let jf_item = json!({
            "MediaSources": [{
                "Id": "src1",
                "MediaStreams": [
                    {"Type": "Subtitle", "IsExternal": false, "Index": 2, "Codec": "subrip"},
                    {"Type": "Subtitle", "IsExternal": true, "Index": 3, "Codec": "ass", "DeliveryUrl": "/Videos/item1/src1/Subtitles/3/0/Stream.ass"},
                    {"Type": "Subtitle", "IsExternal": true, "Index": 4, "Codec": "srt"}
                ]
            }]
        });
        let subs = extract_jellyfin_subtitles(&jf, "item1", &jf_item);
        assert_eq!(subs.len(), 2);
        assert!(subs[0].ends_with("/Stream.ass?api_key=token123"));
        assert!(subs[1].ends_with("/Subtitles/4/0/Stream.srt?api_key=token123"));

        let plex = test_server(MediaServerKind::Plex);
        let plex_data = json!({
            "MediaContainer": {
                "Metadata": [{
                    "Media": [{
                        "Part": [{
                            "Stream": [
                                {"streamType": 1},
                                {"streamType": 3, "key": "/library/streams/99"}
                            ]
                        }]
                    }]
                }]
            }
        });
        let plex_subs = extract_plex_subtitles(&plex, &plex_data);
        assert_eq!(
            plex_subs,
            vec!["http://192.168.1.10:8096/library/streams/99?X-Plex-Token=token123"]
        );
    }
}
