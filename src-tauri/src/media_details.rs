use crate::config::{ConfigState, NetworkShare, NetworkShareKind};
use crate::media_artwork::{tmdb_image, tmdb_match, tmdb_request, CLIENT};
use crate::media_scrape::MediaScraper;
use crate::nas_media::{is_video_file, webdav_target, MediaItem};
use roxmltree::Node;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use tauri::State;

const MAX_CAST_MEMBERS: usize = 15;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MediaMetadata {
    pub title: Option<String>,
    pub overview: Option<String>,
    pub year: Option<String>,
    pub duration_seconds: Option<u32>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub directors: Vec<String>,
    pub cast: Vec<CastMember>,
    pub poster_url: Option<String>,
    pub backdrop_url: Option<String>,
    pub tmdb_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrape_status: Option<ScrapeStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrapeStatus {
    Pending,
    Matched,
    Unmatched,
    Retry,
    NeedsKey,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CastMember {
    pub name: String,
    pub role: Option<String>,
    pub image_url: Option<String>,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub struct EpisodeMetadata {
    pub title: Option<String>,
    pub overview: Option<String>,
    pub duration_seconds: Option<u32>,
    pub thumbnail_url: Option<String>,
}

#[derive(Deserialize)]
pub struct FileEpisode {
    id: String,
    episode_number: Option<u32>,
}

#[derive(Serialize)]
pub struct FileEpisodeDetails {
    episodes: HashMap<String, EpisodeMetadata>,
    status: Option<ScrapeStatus>,
}

pub(crate) fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn get_child<'a, 'input>(node: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(tag))
}

fn node_text(node: Node<'_, '_>) -> Option<String> {
    node.text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn child_text(node: Node<'_, '_>, tag: &str) -> Option<String> {
    get_child(node, tag).and_then(node_text)
}

fn online_image(uri: String) -> Option<String> {
    (uri.starts_with("https://") || uri.starts_with("http://")).then_some(uri)
}

fn read_nfo(root: &Path, path: &Path, content_tag: &str) -> Option<MediaMetadata> {
    let path = fs::canonicalize(path).ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let mut xml = String::new();
    fs::File::open(path)
        .ok()?
        .take(1_048_576)
        .read_to_string(&mut xml)
        .ok()?;
    let document = roxmltree::Document::parse(&xml).ok()?;
    let node = document.root_element();
    if !node.has_tag_name(content_tag) {
        return None;
    }
    let nodes = |tag| node.children().filter(move |child| child.has_tag_name(tag));
    let rating = get_child(node, "ratings")
        .and_then(|ratings| {
            let mut ratings = ratings
                .children()
                .filter(|rating| rating.has_tag_name("rating"));
            let first = ratings.next()?;
            let rating = if first.attribute("default") == Some("true") {
                first
            } else {
                ratings
                    .find(|rating| rating.attribute("default") == Some("true"))
                    .unwrap_or(first)
            };
            let value = child_text(rating, "value")?.parse::<f64>().ok()?;
            let max = rating
                .attribute("max")
                .and_then(|max| max.parse::<f64>().ok())
                .unwrap_or(10.0);
            (max > 0.0).then_some(value * 10.0 / max)
        })
        .or_else(|| child_text(node, "rating")?.parse().ok())
        .filter(|rating| (0.0..=10.0).contains(rating) && *rating > 0.0);
    Some(MediaMetadata {
        title: child_text(node, "title"),
        overview: child_text(node, "plot"),
        year: child_text(node, "year").or_else(|| {
            child_text(node, "premiered")
                .map(|date| date.split('-').next().unwrap_or_default().to_owned())
        }),
        duration_seconds: child_text(node, "runtime")
            .and_then(|minutes| minutes.parse::<u32>().ok()?.checked_mul(60)),
        rating,
        genres: nodes("genre").filter_map(node_text).collect(),
        directors: nodes("director").filter_map(node_text).collect(),
        cast: nodes("actor")
            .filter_map(|actor| {
                Some(CastMember {
                    name: child_text(actor, "name")?,
                    role: child_text(actor, "role"),
                    image_url: child_text(actor, "thumb").and_then(online_image),
                })
            })
            .take(MAX_CAST_MEMBERS)
            .collect(),
        poster_url: nodes("thumb")
            .filter(|thumb| {
                thumb
                    .attribute("aspect")
                    .is_none_or(|aspect| matches!(aspect, "poster" | "thumb"))
            })
            .find_map(|thumb| node_text(thumb).and_then(online_image)),
        backdrop_url: get_child(node, "fanart")
            .and_then(|node| child_text(node, "thumb"))
            .and_then(online_image),
        tmdb_id: nodes("uniqueid")
            .find(|id| id.attribute("type") == Some("tmdb"))
            .and_then(node_text)
            .or_else(|| child_text(node, "tmdbid"))
            .and_then(|id| id.parse().ok()),
        ..MediaMetadata::default()
    })
}

pub(crate) fn read_nfo_file(root: &Path, path: &Path, series: bool) -> Option<MediaMetadata> {
    read_nfo(root, path, if series { "tvshow" } else { "movie" })
}

pub(crate) fn local_nfo(root: &Path, file: &str, series: bool) -> Option<MediaMetadata> {
    let file = Path::new(file);
    if !is_video_file(file.to_str()?) {
        return None;
    }
    let parent = file.parent()?;
    if series {
        let folder = crate::smb_library::series_folder(parent)?;
        read_nfo(root, &folder.join("tvshow.nfo"), "tvshow")
    } else {
        read_nfo(root, &file.with_extension("nfo"), "movie")
            .or_else(|| read_nfo(root, &parent.join("movie.nfo"), "movie"))
    }
}

fn source_config(
    share_id: Option<&str>,
    state: &ConfigState,
) -> Result<(Option<PathBuf>, Option<String>), String> {
    let cfg = state.0.lock().map_err(|error| error.to_string())?;
    let root = share_id
        .map(|id| {
            cfg.network_shares
                .iter()
                .find(|share| share.id == id && matches!(share.kind, NetworkShareKind::Smb))
                .map(|share| PathBuf::from(&share.path))
                .ok_or("找不到 SMB 共享")
        })
        .transpose()?;
    Ok((
        root,
        cfg.tmdb_api_key
            .clone()
            .filter(|key| !key.trim().is_empty()),
    ))
}

async fn tmdb_json(key: &str, path: &str, append: Option<&str>) -> Result<Option<Value>, String> {
    let mut request = tmdb_request(&CLIENT, key.trim(), path).query(&[("language", "zh-CN")]);
    if let Some(append) = append {
        request = request.query(&[("append_to_response", append)]);
    }
    tmdb_response(request).await
}

async fn tmdb_response(request: reqwest::RequestBuilder) -> Result<Option<Value>, String> {
    let retry = request.try_clone();
    let mut response = request.send().await;
    let transient = match &response {
        Ok(response) => response.status().is_server_error(),
        Err(error) => error.is_connect() || error.is_timeout(),
    };
    if let (true, Some(retry)) = (transient, retry) {
        response = retry.send().await;
    }
    let response = response.map_err(|_| "TMDB 连接失败，请重试")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    response
        .error_for_status()
        .map_err(|error| format!("TMDB 请求失败（{}）", error.status().unwrap()))?
        .json()
        .await
        .map(Some)
        .map_err(|_| "TMDB 返回了无法读取的资料".to_owned())
}

/// Splits bilingual names like "盗梦空间 Inception" -> ("Inception", Some("盗梦空间")).
fn lookup_titles(title: &str) -> (&str, Option<&str>) {
    let trimmed = title.trim();
    let Some((localized, alternate)) = trimmed.split_once(char::is_whitespace) else {
        return (trimmed, None);
    };
    let alternate = alternate.trim();
    if !localized.is_ascii()
        && alternate.is_ascii()
        && alternate.starts_with(|ch: char| ch.is_ascii_alphabetic())
    {
        return (alternate, Some(localized.trim()));
    }
    (trimmed, None)
}

#[derive(Serialize)]
pub(crate) struct TitleQuery {
    title: String,
    year: Option<String>,
    series: bool,
    id: Option<u64>,
    #[serde(skip)]
    fallback_title: Option<String>,
}

impl TitleQuery {
    pub(crate) fn new(
        local: &MediaMetadata,
        title: &str,
        year: Option<&str>,
        series: bool,
    ) -> Self {
        let base = local.title.as_deref().unwrap_or(title);
        let (primary, fallback) = lookup_titles(base);
        Self {
            title: primary.to_owned(),
            year: local.year.clone().or_else(|| year.map(str::to_owned)),
            series,
            id: local.tmdb_id,
            fallback_title: fallback
                .filter(|f| !f.is_empty() && *f != primary)
                .map(str::to_owned),
        }
    }

    pub(crate) fn cache_key(&self) -> String {
        if let Some(id) = self.id {
            format!("{}:{id}", if self.series { "tv" } else { "movie" })
        } else {
            serde_json::to_string(self).expect("title query contains strings and numbers")
        }
    }
}

#[derive(Deserialize)]
pub struct FileMediaTarget {
    source_id: String,
    path: String,
    title: String,
    year: Option<String>,
    series: bool,
    series_id: Option<String>,
}

impl FileMediaTarget {
    pub(crate) fn for_item(source_id: &str, item: &MediaItem) -> Self {
        Self {
            source_id: source_id.to_owned(),
            path: item.stream_url.clone(),
            title: item.poster_title.as_ref().unwrap_or(&item.title).clone(),
            year: item.poster_year.clone(),
            series: item.series_title.is_some(),
            series_id: item.series_id.clone(),
        }
    }

    pub(crate) fn key(&self) -> String {
        let group = match (self.series, self.series_id.as_deref()) {
            (false, _) => ("movie", self.path.as_str(), None),
            (true, Some(id)) => ("series_id", id, None),
            (true, None) => ("series_title", self.title.trim(), self.year.as_deref()),
        };
        serde_json::to_string(&(&self.source_id, group)).expect("media key contains strings")
    }

    fn source(&self, state: &ConfigState) -> Result<(NetworkShare, Option<String>), String> {
        let cfg = state.0.lock().map_err(|e| e.to_string())?;
        let share = cfg
            .network_shares
            .iter()
            .find(|share| share.id == self.source_id)
            .cloned()
            .ok_or("找不到影视共享")?;
        let key = cfg.tmdb_api_key.clone().filter(|key| !key.trim().is_empty());
        Ok((share, key))
    }

    async fn local_metadata(
        &self,
        share: NetworkShare,
        validate_path: bool,
    ) -> Result<MediaMetadata, String> {
        if share.kind == NetworkShareKind::WebDav {
            if validate_path && !is_video_file(webdav_target(&share, &self.path)?.path()) {
                return Err("请选择 WebDAV 共享中的视频".into());
            }
            return Ok(MediaMetadata::default());
        }
        let path = self.path.clone();
        let series = self.series;
        tokio::task::spawn_blocking(move || {
            crate::smb_connection::connect(&share)?;
            let root = fs::canonicalize(&share.path);
            if validate_path {
                let root = root.as_ref().map_err(|_| "无法读取 SMB 共享")?;
                let file = fs::canonicalize(&path).map_err(|_| "无法读取影片文件")?;
                if !file.starts_with(root) || !file.is_file() || !is_video_file(&path) {
                    return Err("请选择 SMB 共享中的视频".to_owned());
                }
            }
            Ok(root
                .ok()
                .and_then(|root| local_nfo(&root, &path, series))
                .unwrap_or_default())
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[derive(Serialize)]
pub struct TmdbSearchResult {
    id: u64,
    title: String,
    original_title: Option<String>,
    release_date: Option<String>,
    overview: Option<String>,
    poster_url: Option<String>,
}

#[tauri::command]
pub async fn search_manual_media(
    query: String,
    series: bool,
    state: State<'_, ConfigState>,
) -> Result<Vec<TmdbSearchResult>, String> {
    let (_, key) = source_config(None, &state)?;
    let key = key.ok_or("请先在设置中配置 TMDB API Key")?;
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let (kind, title, original, date) = if series {
        ("tv", "name", "original_name", "first_air_date")
    } else {
        ("movie", "title", "original_title", "release_date")
    };
    let request = tmdb_request(&CLIENT, key.trim(), &format!("search/{kind}")).query(&[
        ("language", "zh-CN"),
        ("query", query),
        ("include_adult", "false"),
    ]);
    let data = tmdb_response(request).await?.ok_or("TMDB 暂时无法搜索")?;
    Ok(rows(&data["results"])
        .filter_map(|item| {
            Some(TmdbSearchResult {
                id: item["id"].as_u64()?,
                title: text(&item[title]).or_else(|| text(&item[original]))?,
                original_title: text(&item[original]),
                release_date: text(&item[date]),
                overview: text(&item["overview"]),
                poster_url: tmdb_image(&item["poster_path"], "w185"),
            })
        })
        .collect())
}

#[tauri::command]
pub async fn apply_manual_media_match(
    target: FileMediaTarget,
    tmdb_id: u64,
    state: State<'_, ConfigState>,
    scraper: State<'_, MediaScraper>,
) -> Result<MediaMetadata, String> {
    let (share, key) = target.source(&state)?;
    let key = key.ok_or("请先在设置中配置 TMDB API Key")?;
    let local = target.local_metadata(share, true).await?;
    let info = scrape_title_by_id(&key, tmdb_id, target.series)
        .await?
        .ok_or("TMDB 中找不到所选条目")?;
    scraper.save_manual_match(&target, info.clone())?;
    Ok(manual_metadata(info, local))
}

fn manual_metadata(remote: MediaMetadata, local: MediaMetadata) -> MediaMetadata {
    let mut info = merge_metadata(remote, local);
    info.scrape_status = Some(ScrapeStatus::Matched);
    info
}

#[tauri::command]
pub async fn fetch_file_details(
    target: FileMediaTarget,
    state: State<'_, ConfigState>,
    scraper: State<'_, MediaScraper>,
) -> Result<MediaMetadata, String> {
    let (share, key) = target.source(&state)?;
    let smb = share.kind == NetworkShareKind::Smb;
    let local = target.local_metadata(share, false).await?;
    if let Some(remote) = scraper.manual_match(&target) {
        return Ok(manual_metadata(remote, local));
    }
    let query = TitleQuery::new(&local, &target.title, target.year.as_deref(), target.series);
    let (remote, status) = match key {
        Some(_) if smb => scraper.title(&query),
        Some(key) => match scrape_title(&query, &key).await {
            Ok(Some(remote)) => (Some(remote), ScrapeStatus::Matched),
            Ok(None) => (None, ScrapeStatus::Unmatched),
            Err(_) => (None, ScrapeStatus::Retry),
        },
        None => {
            let cached = scraper.title(&query);
            let status = if cached.0.is_some() {
                ScrapeStatus::Matched
            } else {
                ScrapeStatus::NeedsKey
            };
            (cached.0, status)
        }
    };
    let mut info = merge_metadata(local, remote.unwrap_or_default());
    if info.title.as_ref().is_some_and(|name| name.is_ascii())
        && !target.title.is_ascii()
        && query.title == target.title.trim()
    {
        info.title = Some(target.title);
    }
    info.scrape_status = Some(status);
    Ok(info)
}

fn merge_metadata(local: MediaMetadata, remote: MediaMetadata) -> MediaMetadata {
    MediaMetadata {
        title: local.title.or(remote.title),
        overview: local.overview.or(remote.overview),
        year: local.year.or(remote.year),
        duration_seconds: local.duration_seconds.or(remote.duration_seconds),
        rating: local.rating.or(remote.rating),
        genres: if local.genres.is_empty() {
            remote.genres
        } else {
            local.genres
        },
        directors: if local.directors.is_empty() {
            remote.directors
        } else {
            local.directors
        },
        cast: if local.cast.is_empty() {
            remote.cast
        } else {
            local.cast
        },
        poster_url: local.poster_url.or(remote.poster_url),
        backdrop_url: local.backdrop_url.or(remote.backdrop_url),
        tmdb_id: local.tmdb_id.or(remote.tmdb_id),
        scrape_status: None,
    }
}

async fn match_tmdb_title_with_year_flex(
    key: &str,
    title: &str,
    year: Option<&str>,
    series: bool,
) -> Result<Option<Value>, String> {
    let mut row = tmdb_match(&CLIENT, key, title, year, series).await?;
    if let Some(year_num) = year
        .and_then(|year| year.parse::<u32>().ok())
        .filter(|_| row.is_none())
    {
        // The file may use a festival or regional release year. Still require a unique/clear match.
        let date = if series {
            "first_air_date"
        } else {
            "release_date"
        };
        row = tmdb_match(&CLIENT, key, title, None, series)
            .await?
            .filter(|row| {
                row[date]
                    .as_str()
                    .and_then(|date| date.split('-').next())
                    .and_then(|year| year.parse::<u32>().ok())
                    .is_some_and(|listed_year| listed_year.abs_diff(year_num) == 1)
            });
    }
    Ok(row)
}

pub(crate) async fn scrape_title(
    query: &TitleQuery,
    key: &str,
) -> Result<Option<MediaMetadata>, String> {
    let series = query.series;
    let id = match query.id {
        Some(id) => Some(id),
        None => {
            let year = query.year.as_deref();
            let mut row = match_tmdb_title_with_year_flex(key, &query.title, year, series).await?;
            if row.is_none() {
                if let Some(fallback) = query.fallback_title.as_deref() {
                    row = match_tmdb_title_with_year_flex(key, fallback, year, series).await?;
                }
            }
            row.and_then(|row| row["id"].as_u64())
        }
    };
    match id {
        Some(id) => scrape_title_by_id(key, id, series).await,
        None => Ok(None),
    }
}

async fn scrape_title_by_id(
    key: &str,
    id: u64,
    series: bool,
) -> Result<Option<MediaMetadata>, String> {
    let kind = if series { "tv" } else { "movie" };
    let credits_field = if series {
        "aggregate_credits"
    } else {
        "credits"
    };
    let Some(row) = tmdb_json(key, &format!("{kind}/{id}"), Some(credits_field)).await? else {
        return Ok(None);
    };
    let credits = &row[credits_field];
    Ok(Some(MediaMetadata {
        tmdb_id: Some(id),
        title: text(&row[if series { "name" } else { "title" }]),
        overview: text(&row["overview"]),
        year: release_year(&row[if series {
            "first_air_date"
        } else {
            "release_date"
        }]),
        duration_seconds: duration(&row["runtime"]),
        rating: row["vote_average"].as_f64().filter(|rating| *rating > 0.0),
        poster_url: tmdb_image(&row["poster_path"], "w780"),
        backdrop_url: tmdb_image(&row["backdrop_path"], "w1280"),
        genres: rows(&row["genres"])
            .filter_map(|genre| text(&genre["name"]))
            .collect(),
        directors: rows(&credits["crew"])
            .filter(|person| {
                person["job"] == "Director"
                    || rows(&person["jobs"]).any(|job| job["job"] == "Director")
            })
            .filter_map(|person| text(&person["name"]))
            .collect(),
        cast: rows(&credits["cast"])
            .filter_map(|actor| {
                Some(CastMember {
                    name: text(&actor["name"])?,
                    role: text(&actor["character"]).or_else(|| {
                        rows(&actor["roles"]).find_map(|role| text(&role["character"]))
                    }),
                    image_url: tmdb_image(&actor["profile_path"], "w185"),
                })
            })
            .take(MAX_CAST_MEMBERS)
            .collect(),
        ..MediaMetadata::default()
    }))
}

fn release_year(value: &Value) -> Option<String> {
    text(value).and_then(|date| date.split('-').next().map(str::to_owned))
}

fn duration(minutes: &Value) -> Option<u32> {
    u32::try_from(minutes.as_u64()?).ok()?.checked_mul(60)
}

pub(crate) async fn scrape_season(
    key: &str,
    id: u64,
    season: u32,
) -> Result<Option<HashMap<u32, EpisodeMetadata>>, String> {
    let Some(data) = tmdb_json(key, &format!("tv/{id}/season/{season}"), None).await? else {
        return Ok(None);
    };
    let episodes = data["episodes"].as_array().ok_or("TMDB 未返回单集资料")?;
    Ok(Some(
        episodes
            .iter()
            .filter_map(|row| {
                let number = u32::try_from(row["episode_number"].as_u64()?).ok()?;
                Some((
                    number,
                    EpisodeMetadata {
                        title: text(&row["name"]),
                        overview: text(&row["overview"]),
                        duration_seconds: duration(&row["runtime"]),
                        thumbnail_url: tmdb_image(&row["still_path"], "w500"),
                    },
                ))
            })
            .collect(),
    ))
}

#[tauri::command]
pub async fn fetch_file_episodes(
    share_id: Option<String>,
    files: Vec<FileEpisode>,
    season: Option<u32>,
    tmdb_id: Option<u64>,
    state: State<'_, ConfigState>,
    scraper: State<'_, MediaScraper>,
) -> Result<FileEpisodeDetails, String> {
    let (root, key) = source_config(share_id.as_deref(), &state)?;
    let local = tauri::async_runtime::spawn_blocking(move || {
        let root = root.and_then(|root| fs::canonicalize(root).ok());
        files
            .into_iter()
            .map(|file| {
                let nfo = root.as_ref().and_then(|root| {
                    read_nfo(
                        root,
                        &Path::new(&file.id).with_extension("nfo"),
                        "episodedetails",
                    )
                });
                (file, nfo)
            })
            .collect::<Vec<_>>()
    });
    let online = async {
        let (Some(id), Some(season)) = (tmdb_id, season) else {
            return (HashMap::new(), None);
        };
        if share_id.is_some() {
            let (episodes, status) = scraper.season(id, season);
            let status = if key.is_none() && matches!(status, ScrapeStatus::Pending) {
                if episodes.is_empty() {
                    ScrapeStatus::NeedsKey
                } else {
                    ScrapeStatus::Matched
                }
            } else {
                status
            };
            return (episodes, Some(status));
        }
        let Some(key) = key else {
            return (HashMap::new(), None);
        };
        match scrape_season(&key, id, season).await {
            Ok(Some(episodes)) => (episodes, Some(ScrapeStatus::Matched)),
            Ok(None) => (HashMap::new(), Some(ScrapeStatus::Unmatched)),
            Err(_) => (HashMap::new(), Some(ScrapeStatus::Retry)),
        }
    };
    let (local, online) = tokio::join!(local, online);
    let local = local.map_err(|error| error.to_string())?;
    let (online, status) = online;
    let mut episodes = HashMap::new();
    for (file, nfo) in local {
        let nfo = nfo.unwrap_or_default();
        let fallback = file
            .episode_number
            .and_then(|number| online.get(&number))
            .cloned()
            .unwrap_or_default();
        episodes.insert(
            file.id,
            EpisodeMetadata {
                title: nfo.title.or(fallback.title),
                overview: nfo.overview.or(fallback.overview),
                duration_seconds: nfo.duration_seconds.or(fallback.duration_seconds),
                thumbnail_url: nfo.poster_url.or(fallback.thumbnail_url),
            },
        );
    }
    Ok(FileEpisodeDetails { episodes, status })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_title_keeps_localized_fallback() {
        assert_eq!(lookup_titles("盗梦空间 Inception"), ("Inception", Some("盗梦空间")));
        assert_eq!(
            lookup_titles("复仇者联盟4 Endgame"),
            ("Endgame", Some("复仇者联盟4"))
        );
        assert_eq!(lookup_titles("流浪地球 2"), ("流浪地球 2", None));
        let query = TitleQuery::new(&MediaMetadata::default(), "复仇者联盟4 Endgame", Some("2019"), false);
        assert_eq!(query.title, "Endgame");
        assert_eq!(query.fallback_title.as_deref(), Some("复仇者联盟4"));
    }
}
