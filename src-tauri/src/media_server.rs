use crate::config::{ConfigState, MediaServer, MediaServerKind};
use crate::media_details::{rows, text, CastMember, MediaMetadata};
use crate::nas_media::{MediaItem, VideoSize};
use reqwest::RequestBuilder;
use serde::Serialize;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::State;
use urlencoding::encode;

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .expect("HTTP client")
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

fn request(server: &MediaServer, path: &str) -> RequestBuilder {
    let request = CLIENT
        .get(format!("{}{path}", server.url.trim_end_matches('/')))
        .header("Accept", "application/json");
    match server.kind {
        MediaServerKind::Plex => request.header("X-Plex-Token", &server.api_key),
        _ => request.header("X-Emby-Token", &server.api_key),
    }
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

#[tauri::command]
pub async fn fetch_media_items(
    server_id: String,
    catalog: Option<bool>,
    cfg_state: State<'_, ConfigState>,
) -> Result<Vec<MediaItem>, String> {
    let server = server_config(&server_id, &cfg_state)?;
    let catalog = catalog.unwrap_or(false);
    if matches!(server.kind, MediaServerKind::Plex) {
        let libraries = json(request(&server, "/library/sections")).await?;
        let mut items = Vec::new();
        for section in rows(&libraries["MediaContainer"]["Directory"]).take(3) {
            let Some(key) = plex_key(&section["key"]) else {
                continue;
            };
            let result = json(
                request(&server, &format!("/library/sections/{}/all", encode(&key)))
                    .query(&[("X-Plex-Container-Size", "40")]),
            )
            .await;
            if let Ok(result) = result {
                items.extend(
                    rows(&result["MediaContainer"]["Metadata"])
                        .filter_map(|item| plex_item(&server, item))
                        .filter(|item| {
                            !item.stream_url.is_empty() || (catalog && item.item_type == "show")
                        }),
                );
            }
        }
        return Ok(items);
    }

    let user = user_id(&server)?;
    let items_request = |types: &str| {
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
            ("Limit", "60"),
        ])
    };
    if !catalog {
        let result = json(items_request("Movie,Episode")).await?;
        return Ok(rows(&result["Items"])
            .filter_map(|item| jellyfin_item(&server, item))
            .collect());
    }
    let (library, resume) = tokio::join!(
        json(items_request("Movie,Series")),
        json(items_request("Movie,Episode").query(&[("Filters", "IsResumable")])),
    );
    let mut items: Vec<_> = rows(&library?["Items"])
        .filter_map(|item| jellyfin_item(&server, item))
        .collect();
    if let Ok(resume) = resume {
        for item in rows(&resume["Items"]).filter_map(|item| jellyfin_item(&server, item)) {
            if item.resume_seconds > 10.0 && !items.iter().any(|existing| existing.id == item.id) {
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
                .collect(),
            ..MediaMetadata::default()
        },
        episodes,
        item: (!series).then(|| jellyfin_item(&server, &item)).flatten(),
    })
}
