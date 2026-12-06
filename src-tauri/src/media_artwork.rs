use crate::config::ConfigState;
use futures_util::{stream, StreamExt};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;
use tauri::State;

pub(crate) static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(concat!(
            "TomNick777/bigscreen-tv/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/TomNick777/bigscreen-tv)"
        ))
        .timeout(Duration::from_secs(6))
        .build()
        .expect("HTTP client")
});

type Lookup = Result<Option<String>, String>;

#[tauri::command]
pub async fn lookup_media_poster(
    title: String,
    year: Option<String>,
    episode: bool,
    excluded_urls: Vec<String>,
    cfg_state: State<'_, ConfigState>,
) -> Lookup {
    let key = cfg_state
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .tmdb_api_key
        .clone();
    resolve_poster(
        &title,
        year.as_deref(),
        episode,
        key.as_deref(),
        &excluded_urls,
    )
    .await
}

async fn resolve_poster(
    title: &str,
    year: Option<&str>,
    episode: bool,
    key: Option<&str>,
    excluded_urls: &[String],
) -> Lookup {
    let title = title.trim();
    if title.is_empty() {
        return Ok(None);
    }

    let mut unavailable = false;
    if let Some(tmdb) = key.map(str::trim).filter(|key| !key.is_empty()) {
        match tmdb_poster(&CLIENT, tmdb, title, year, episode).await {
            Ok(Some(url)) if !excluded_urls.contains(&url) => return Ok(Some(url)),
            Ok(_) => {}
            Err(_) => unavailable = true,
        }
    }

    // Run fallback providers concurrently instead of a slow sequential waterfall.
    let (bangumi, tvmaze, wikipedia) = tokio::join!(
        bangumi_poster(&CLIENT, title, year, episode),
        async {
            if episode {
                tvmaze_poster(&CLIENT, title, year).await
            } else {
                Ok(None)
            }
        },
        wikipedia_poster(&CLIENT, title, year, episode),
    );
    for result in [bangumi, tvmaze, wikipedia] {
        match result {
            Ok(Some(url)) if !excluded_urls.contains(&url) => return Ok(Some(url)),
            Ok(_) => {}
            Err(_) => unavailable = true,
        }
    }
    if unavailable {
        Err("部分图像来源暂时不可用".into())
    } else {
        Ok(None)
    }
}

fn normalized_title(title: &str) -> String {
    title
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn same_title(candidate: &Value, key: &str, title: &str) -> bool {
    candidate[key]
        .as_str()
        .is_some_and(|name| normalized_title(name) == title)
}

fn has_year(date: &Value, year: Option<&str>) -> bool {
    year.is_none_or(|year| date.as_str().and_then(|date| date.split('-').next()) == Some(year))
}

fn unique_poster(mut matches: impl Iterator<Item = Option<String>>) -> Option<String> {
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    first
}

/// Disambiguates multiple exact-title TMDB candidates when one clearly dominates
/// by vote count / popularity (e.g., a major feature film vs an obscure short film).
fn pick_clear_tmdb_winner(mut matches: Vec<&Value>) -> Option<Value> {
    if matches.is_empty() {
        return None;
    }
    if matches.len() == 1 {
        return Some(matches[0].clone());
    }
    matches.sort_by(|a, b| {
        let va = a["vote_count"].as_u64().unwrap_or(0);
        let vb = b["vote_count"].as_u64().unwrap_or(0);
        let pa = a["popularity"].as_f64().unwrap_or(0.0);
        let pb = b["popularity"].as_f64().unwrap_or(0.0);
        vb.cmp(&va).then_with(|| pb.total_cmp(&pa))
    });
    let top = matches[0];
    let second = matches[1];
    let top_votes = top["vote_count"].as_u64().unwrap_or(0);
    let second_votes = second["vote_count"].as_u64().unwrap_or(0);
    if top_votes >= 50 && top_votes >= second_votes.saturating_mul(3) {
        return Some(top.clone());
    }
    let top_pop = top["popularity"].as_f64().unwrap_or(0.0);
    let second_pop = second["popularity"].as_f64().unwrap_or(0.0);
    if top_votes >= 20 && second_votes == 0 && top_pop >= second_pop * 4.0 {
        return Some(top.clone());
    }
    None
}

async fn tmdb_poster(
    client: &reqwest::Client,
    key: &str,
    title: &str,
    year: Option<&str>,
    episode: bool,
) -> Lookup {
    Ok(tmdb_match(client, key, title, year, episode)
        .await?
        .and_then(|row| tmdb_image(&row["poster_path"], "w500")))
}

pub(crate) fn tmdb_request(
    client: &reqwest::Client,
    key: &str,
    path: &str,
) -> reqwest::RequestBuilder {
    let request = client.get(format!("https://api.themoviedb.org/3/{path}"));
    if key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        request.query(&[("api_key", key)])
    } else {
        request.bearer_auth(key)
    }
}

pub(crate) fn tmdb_image(path: &Value, size: &str) -> Option<String> {
    let file = path.as_str()?.strip_prefix('/')?;
    (!file.is_empty()
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.'))
    .then(|| format!("https://image.tmdb.org/t/p/{size}/{file}"))
}

pub(crate) async fn tmdb_match(
    client: &reqwest::Client,
    key: &str,
    title: &str,
    year: Option<&str>,
    episode: bool,
) -> Result<Option<Value>, String> {
    let (kind, name, original_name, date, year_param) = if episode {
        (
            "tv",
            "name",
            "original_name",
            "first_air_date",
            "first_air_date_year",
        )
    } else {
        (
            "movie",
            "title",
            "original_title",
            "release_date",
            "primary_release_year",
        )
    };
    let mut request = tmdb_request(client, key, &format!("search/{kind}")).query(&[
        ("query", title),
        ("language", "zh-CN"),
        ("include_adult", "false"),
    ]);
    if let Some(year) = year {
        request = request.query(&[(year_param, year)]);
    }
    let json = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "TMDB 请求失败")?
        .json::<Value>()
        .await
        .map_err(|_| "TMDB 返回了无法读取的结果")?;
    let title = normalized_title(title);
    let rows = json["results"].as_array().ok_or("TMDB 未返回结果列表")?;
    let candidates: Vec<&Value> = rows.iter().filter(|row| has_year(&row[date], year)).collect();
    let exact: Vec<&Value> = candidates
        .iter()
        .copied()
        .filter(|row| same_title(row, name, &title) || same_title(row, original_name, &title))
        .collect();
    if !exact.is_empty() {
        return Ok(pick_clear_tmdb_winner(exact));
    }

    let alias_field = if episode { "results" } else { "titles" };
    let alias_candidates: Vec<(u64, Value)> = candidates
        .into_iter()
        .take(5)
        .filter_map(|row| Some((row["id"].as_u64()?, row.clone())))
        .collect();
    if alias_candidates.is_empty() {
        return Ok(None);
    }
    let results: Vec<Result<Option<Value>, ()>> = stream::iter(alias_candidates)
        .map(|(id, row)| {
            let title = title.clone();
            async move {
                let aliases: Value =
                    tmdb_request(client, key, &format!("{kind}/{id}/alternative_titles"))
                        .send()
                        .await
                        .and_then(reqwest::Response::error_for_status)
                        .map_err(|_| ())?
                        .json()
                        .await
                        .map_err(|_| ())?;
                Ok(matches_alias(&aliases[alias_field], &title).then_some(row))
            }
        })
        .buffer_unordered(5)
        .collect()
        .await;
    let mut matched_rows = Vec::new();
    let mut succeeded = 0usize;
    for res in results {
        match res {
            Ok(Some(row)) => {
                succeeded += 1;
                matched_rows.push(row);
            }
            Ok(None) => {
                succeeded += 1;
            }
            Err(()) => {}
        }
    }
    if succeeded == 0 {
        return Err("TMDB 别名请求失败".into());
    }
    Ok(pick_clear_tmdb_winner(matched_rows.iter().collect()))
}

fn matches_alias(aliases: &Value, normalized: &str) -> bool {
    aliases.as_array().is_some_and(|aliases| {
        aliases
            .iter()
            .any(|alias| same_title(alias, "title", normalized))
    })
}

async fn tvmaze_poster(client: &reqwest::Client, title: &str, year: Option<&str>) -> Lookup {
    let rows: Vec<Value> = client
        .get("https://api.tvmaze.com/search/shows")
        .query(&[("q", title)])
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "TVmaze 请求失败")?
        .json()
        .await
        .map_err(|_| "TVmaze 返回了无法读取的结果")?;
    let title = normalized_title(title);
    Ok(unique_poster(
        rows.iter()
            .map(|row| &row["show"])
            .filter(|show| has_year(&show["premiered"], year) && same_title(show, "name", &title))
            .map(|show| {
                show["image"]["medium"]
                    .as_str()
                    .filter(|url| url.starts_with("https://static.tvmaze.com/"))
                    .map(str::to_owned)
            }),
    ))
}

async fn bangumi_poster(
    client: &reqwest::Client,
    title: &str,
    year: Option<&str>,
    episode: bool,
) -> Lookup {
    let json: Value = client
        .post("https://api.bgm.tv/v0/search/subjects")
        .query(&[("limit", 20)])
        .json(&serde_json::json!({ "keyword": title, "filter": { "type": [2, 6], "nsfw": false } }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "Bangumi 请求失败")?
        .json()
        .await
        .map_err(|_| "Bangumi 返回了无法读取的结果")?;
    let rows = json["data"].as_array().ok_or("Bangumi 未返回结果列表")?;
    Ok(select_bangumi_poster(rows, title, year, episode))
}

fn select_bangumi_poster(
    rows: &[Value],
    title: &str,
    year: Option<&str>,
    episode: bool,
) -> Option<String> {
    let title = normalized_title(title);
    unique_poster(
        rows.iter()
            .filter(|row| {
                let platform = row["platform"].as_str().unwrap_or_default();
                let is_movie = matches!(platform, "电影" | "劇場版" | "剧场版");
                let is_series = matches!(platform, "TV" | "WEB" | "OVA" | "OAD")
                    || platform.ends_with('剧')
                    || platform.ends_with('劇');
                (if episode { is_series } else { is_movie })
                    && has_year(&row["date"], year)
                    && (same_title(row, "name", &title) || same_title(row, "name_cn", &title))
            })
            .map(|row| {
                row["images"]["medium"]
                    .as_str()
                    .filter(|url| {
                        url.starts_with("https://lain.bgm.tv/") && url.contains("/pic/cover/")
                    })
                    .map(str::to_owned)
            }),
    )
}

async fn wikipedia_poster(
    client: &reqwest::Client,
    title: &str,
    year: Option<&str>,
    episode: bool,
) -> Lookup {
    let kind = if episode { "电视剧" } else { "电影" };
    let mut candidates = vec![title.to_owned(), format!("{title} ({kind})")];
    if let Some(y) = year {
        candidates.push(format!("{title} ({y}年{kind})"));
    }
    let names = candidates.join("|");
    let pages: serde_json::Value = client
        .get("https://zh.wikipedia.org/w/api.php")
        .query(&[
            ("action", "query"),
            ("prop", "pageimages|description"),
            ("pilicense", "any"),
            ("pithumbsize", "480"),
            ("redirects", "1"),
            ("converttitles", "1"),
            ("format", "json"),
            ("formatversion", "2"),
            ("titles", names.as_str()),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let Some(rows) = pages["query"]["pages"].as_array() else {
        return Err("海报服务暂时不可用".into());
    };
    let markers: &[&str] = if episode {
        &["剧", "劇", "电视", "電視", "動畫", "动画", "影集", "series"]
    } else {
        &["电影", "電影", "動畫片", "动画片", "film"]
    };
    let mut best = None;
    for page in rows {
        let detail = format!(
            "{} {}",
            page["title"].as_str().unwrap_or_default(),
            page["description"].as_str().unwrap_or_default()
        );
        if !markers.iter().any(|word| detail.contains(word)) {
            continue;
        }
        let thumbnail = &page["thumbnail"];
        let Some(url) = thumbnail["source"].as_str() else {
            continue;
        };
        if !url.starts_with("https://")
            || thumbnail["width"].as_i64() >= thumbnail["height"].as_i64()
        {
            continue;
        }
        let exact_year = year.is_some_and(|y| detail.contains(y));
        if exact_year {
            return Ok(Some(url.to_owned()));
        }
        static DATED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(19|20)\d{2}").unwrap());
        if year.is_some() && DATED.is_match(&detail) {
            continue;
        }
        best = Some(url.to_owned());
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::{matches_alias, normalized_title, pick_clear_tmdb_winner, select_bangumi_poster};
    use serde_json::json;

    #[test]
    fn verifies_a_returned_series_by_its_listed_alternative_title() {
        let aliases = json!([{"title": "同乐者"}, {"title": "眾生為一"}]);
        assert!(matches_alias(&aliases, &normalized_title("同乐者")));
        assert!(!matches_alias(&aliases, &normalized_title("同乐")));
    }

    #[test]
    fn disambiguates_dominant_tmdb_match_and_keeps_close_remakes_ambiguous() {
        let blockbuster = json!({"id": 100, "vote_count": 4200, "popularity": 85.0});
        let short_film = json!({"id": 200, "vote_count": 12, "popularity": 1.2});
        assert_eq!(
            pick_clear_tmdb_winner(vec![&short_film, &blockbuster])
                .and_then(|v| v["id"].as_u64()),
            Some(100)
        );
        let remake_a = json!({"id": 10, "vote_count": 1200, "popularity": 40.0});
        let remake_b = json!({"id": 11, "vote_count": 800, "popularity": 35.0});
        assert!(pick_clear_tmdb_winner(vec![&remake_a, &remake_b]).is_none());
    }

    #[test]
    fn matches_a_localized_title_by_year_and_media_type() {
        let movie = "https://lain.bgm.tv/pic/cover/m/movie.jpg";
        let series = "https://lain.bgm.tv/pic/cover/m/series.jpg";
        let rows = [
            json!({"name":"One", "name_cn":"同名", "date":"2023-02-01", "platform":"华语剧", "images":{"medium":series}}),
            json!({"name":"Two", "name_cn":"同名", "date":"2023-03-01", "platform":"电影", "images":{"medium":movie}}),
        ];
        assert_eq!(
            select_bangumi_poster(&rows, "同名", Some("2023"), false).as_deref(),
            Some(movie)
        );
        assert_eq!(
            select_bangumi_poster(&rows, "同名", Some("2023"), true).as_deref(),
            Some(series)
        );
        assert_eq!(
            select_bangumi_poster(&rows, "同名", Some("2022"), false),
            None
        );
    }

    #[test]
    fn skips_ambiguous_titles_and_placeholder_images() {
        let rows = [
            json!({"name":"同名", "date":"2023-02-01", "platform":"电影", "images":{"medium":"https://lain.bgm.tv/pic/cover/m/movie.jpg"}}),
            json!({"name":"同名", "date":"2024-02-01", "platform":"剧场版", "images":{"medium":"https://lain.bgm.tv/img/no_icon_subject.png"}}),
        ];
        assert_eq!(select_bangumi_poster(&rows, "同名", None, false), None);
        assert_eq!(
            select_bangumi_poster(&rows, "同名", Some("2024"), false),
            None
        );
    }
}
