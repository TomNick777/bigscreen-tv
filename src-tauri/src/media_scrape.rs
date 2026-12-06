use crate::config::{write_json_atomic, ConfigState, NetworkShare, NetworkShareKind};
use crate::media_details::{
    read_nfo_file, scrape_season, scrape_title, EpisodeMetadata, FileMediaTarget, MediaMetadata,
    ScrapeStatus, TitleQuery,
};
use crate::nas_media::MediaItem;
use crate::smb_library;
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;

const SCAN_INTERVAL: Duration = Duration::from_secs(5 * 60);
const RETRY_DELAY: u64 = 15 * 60;
const DAY: u64 = 24 * 60 * 60;
const MAX_SHARED_SCRAPE_BYTES: u64 = 32 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(600);

fn write_json_compact_atomic(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&mut temporary, value)?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Cache {
    titles: HashMap<String, SavedTitle>,
    seasons: HashMap<String, SavedSeason>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedTitle {
    info: Option<MediaMetadata>,
    status: ScrapeStatus,
    retry_at: u64,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct SavedSeason {
    episodes: HashMap<u32, EpisodeMetadata>,
    attempted: HashSet<u32>,
    status: Option<ScrapeStatus>,
    retry_at: u64,
}

impl SavedSeason {
    fn needs_scrape(&self, numbers: &HashSet<u32>, now: u64) -> bool {
        let complete = |number| {
            self.episodes
                .get(number)
                .is_some_and(|episode| episode.title.is_some() && episode.thumbnail_url.is_some())
        };
        if numbers.iter().all(complete) {
            return false;
        }
        now >= self.retry_at
            || (!matches!(self.status, Some(ScrapeStatus::Retry))
                && numbers
                    .iter()
                    .any(|number| !self.attempted.contains(number) && !complete(number)))
    }
}

struct ScrapeJob {
    query: TitleQuery,
    manual_id: Option<u64>,
    seasons: HashMap<u32, HashSet<u32>>,
}

#[derive(Clone, Default, Serialize)]
pub struct ScrapeProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    share_id: Option<String>,
    files: usize,
    total: usize,
    completed: usize,
    matched: usize,
    unmatched: usize,
    retry: usize,
    running: bool,
    needs_key: bool,
    scan_failed: bool,
    revision: u64,
    #[serde(skip)]
    catalog_signature: Option<u64>,
}

pub struct MediaScraper {
    path: PathBuf,
    cache: Mutex<Cache>,
    manual_path: PathBuf,
    manual_matches: Mutex<HashMap<String, MediaMetadata>>,
    nfo_keys: Mutex<HashMap<String, String>>,
    progress: Mutex<HashMap<String, ScrapeProgress>>,
    revision: AtomicU64,
    dirty: AtomicBool,
    wake: Notify,
}

impl MediaScraper {
    pub fn new(directory: &Path) -> Self {
        let path = directory.join("media-scrape-v1.json");
        let cache = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let manual_path = directory.join("media-manual-matches.json");
        let manual_matches = std::fs::read(&manual_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            cache: Mutex::new(cache),
            manual_path,
            manual_matches: Mutex::new(manual_matches),
            nfo_keys: Mutex::default(),
            progress: Mutex::default(),
            revision: AtomicU64::new(0),
            dirty: AtomicBool::new(false),
            wake: Notify::new(),
        }
    }

    pub(crate) fn manual_match(&self, target: &FileMediaTarget) -> Option<MediaMetadata> {
        self.manual_matches
            .lock()
            .unwrap()
            .get(&target.key())
            .cloned()
    }

    pub(crate) fn export_manual_matches(&self) -> HashMap<String, MediaMetadata> {
        self.manual_matches.lock().unwrap().clone()
    }

    pub(crate) fn export_scrape_results(&self) -> Result<Option<String>, String> {
        let mut results = self.cache.lock().map_err(|e| e.to_string())?.clone();
        results.titles.retain(|_, title| title.info.is_some());
        results.seasons.retain(|_, season| !season.episodes.is_empty());
        if results.titles.is_empty() && results.seasons.is_empty() {
            return Ok(None);
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut encoder, &results).map_err(|e| e.to_string())?;
        Ok(Some(
            STANDARD.encode(encoder.finish().map_err(|e| e.to_string())?),
        ))
    }

    pub(crate) fn merge_scrape_results(&self, encoded: Option<&str>) -> Result<bool, String> {
        let Some(encoded) = encoded else {
            return Ok(false);
        };
        let compressed = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        GzDecoder::new(compressed.as_slice())
            .take(MAX_SHARED_SCRAPE_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        if data.len() as u64 > MAX_SHARED_SCRAPE_BYTES {
            return Err("同步的自动刮削结果过大".into());
        }
        let incoming: Cache = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        let mut cache = self.cache.lock().map_err(|e| e.to_string())?;
        let mut merged = cache.clone();
        let mut changed = false;
        for (key, title) in incoming.titles {
            if title.info.is_some()
                && !merged
                    .titles
                    .get(&key)
                    .is_some_and(|saved| saved.info.is_some())
            {
                merged.titles.insert(key, title);
                changed = true;
            }
        }
        for (key, season) in incoming.seasons {
            let saved = merged.seasons.entry(key).or_default();
            for (number, episode) in season.episodes {
                let local = saved.episodes.entry(number).or_default();
                let previous = local.clone();
                local.title = local.title.take().or(episode.title);
                local.overview = local.overview.take().or(episode.overview);
                local.duration_seconds = local.duration_seconds.or(episode.duration_seconds);
                local.thumbnail_url = local.thumbnail_url.take().or(episode.thumbnail_url);
                if *local != previous {
                    saved.status = Some(ScrapeStatus::Matched);
                    changed = true;
                }
            }
        }
        if changed {
            *cache = merged.clone();
            drop(cache);
            write_json_compact_atomic(&self.path, &merged)
                .map_err(|e| format!("无法保存同步的自动刮削结果：{e}"))?;
            self.revision.fetch_add(1, Ordering::Relaxed);
            self.rescan();
        }
        Ok(changed)
    }

    pub(crate) fn merge_manual_matches(
        &self,
        incoming: &HashMap<String, MediaMetadata>,
        prefer_incoming: bool,
    ) -> Result<bool, String> {
        if incoming.is_empty() {
            return Ok(false);
        }
        let mut matches = self.manual_matches.lock().map_err(|e| e.to_string())?;
        let mut changed = false;
        for (key, value) in incoming {
            let should_update = match matches.get(key) {
                None => true,
                Some(existing) if prefer_incoming => {
                    serde_json::to_value(existing).ok() != serde_json::to_value(value).ok()
                }
                Some(_) => false,
            };
            if should_update {
                matches.insert(key.clone(), value.clone());
                changed = true;
            }
        }
        if changed {
            write_json_atomic(&self.manual_path, &*matches)
                .map_err(|e| format!("无法保存同步的手动刮削结果：{e}"))?;
            self.revision.fetch_add(1, Ordering::Relaxed);
            self.rescan();
        }
        Ok(changed)
    }

    pub(crate) fn save_manual_match(
        &self,
        target: &FileMediaTarget,
        info: MediaMetadata,
    ) -> Result<(), String> {
        let mut matches = self.manual_matches.lock().map_err(|e| e.to_string())?;
        let key = target.key();
        let previous = matches.insert(key.clone(), info);
        if let Err(error) = write_json_atomic(&self.manual_path, &*matches) {
            if let Some(previous) = previous {
                matches.insert(key, previous);
            } else {
                matches.remove(&key);
            }
            return Err(format!("无法保存手动刮削结果：{error}"));
        }
        self.revision.fetch_add(1, Ordering::Relaxed);
        self.rescan();
        Ok(())
    }

    pub(crate) fn title(&self, query: &TitleQuery) -> (Option<MediaMetadata>, ScrapeStatus) {
        self.cache
            .lock()
            .unwrap()
            .titles
            .get(&query.cache_key())
            .map(|saved| (saved.info.clone(), saved.status))
            .unwrap_or((None, ScrapeStatus::Pending))
    }

    pub(crate) fn season(
        &self,
        id: u64,
        season: u32,
    ) -> (HashMap<u32, EpisodeMetadata>, ScrapeStatus) {
        self.cache
            .lock()
            .unwrap()
            .seasons
            .get(&format!("{id}:{season}"))
            .map(|saved| {
                (
                    saved.episodes.clone(),
                    saved.status.unwrap_or(ScrapeStatus::Pending),
                )
            })
            .unwrap_or((HashMap::new(), ScrapeStatus::Pending))
    }

    pub(crate) fn apply_artwork(&self, source_id: &str, items: &mut [MediaItem]) {
        let cache = self.cache.lock().unwrap();
        let manual_matches = self.manual_matches.lock().unwrap();
        let nfo_keys = self.nfo_keys.lock().unwrap();
        let local = MediaMetadata::default();
        for item in items {
            let series = item.series_title.is_some();
            let query = TitleQuery::new(
                &local,
                item.poster_title.as_deref().unwrap_or(&item.title),
                item.poster_year.as_deref(),
                series,
            );
            let target = FileMediaTarget::for_item(source_id, item);
            let target_key = target.key();
            let info = manual_matches
                .get(&target_key)
                .or_else(|| {
                    nfo_keys
                        .get(&target_key)
                        .and_then(|cache_key| cache.titles.get(cache_key))
                        .and_then(|saved| saved.info.as_ref())
                })
                .or_else(|| {
                    cache
                        .titles
                        .get(&query.cache_key())
                        .and_then(|saved| saved.info.as_ref())
                });
            if let Some(info) = info {
                if item.poster_url.is_none() {
                    item.poster_url.clone_from(&info.poster_url);
                }
                if item.backdrop_url.is_none() {
                    item.backdrop_url.clone_from(&info.backdrop_url);
                }
                if item.overview.is_none() {
                    item.overview.clone_from(&info.overview);
                }
                if item.poster_year.is_none() {
                    item.poster_year.clone_from(&info.year);
                }
                if let Some(localized) = info.title.as_deref().map(str::trim).filter(|t| !t.is_empty())
                {
                    if series {
                        item.series_title = Some(localized.to_owned());
                    } else {
                        item.title = localized.to_owned();
                    }
                }
            }
        }
    }

    fn update_progress(&self, id: &str, progress: &ScrapeProgress) -> ScrapeProgress {
        let mut with_meta = progress.clone();
        with_meta.share_id = Some(id.to_owned());
        with_meta.revision = self.revision.load(Ordering::Relaxed);
        self.progress
            .lock()
            .unwrap()
            .insert(id.to_owned(), with_meta.clone());
        with_meta
    }

    pub(crate) fn rescan(&self) {
        smb_library::invalidate_scan_cache(None);
        self.wake.notify_one();
    }

    /// Clones cache snapshot out of mutex before writing compact JSON to disk,
    /// avoiding holding the cache lock across disk fsync.
    fn persist(&self) -> Result<(), String> {
        let snapshot = self.cache.lock().map_err(|e| e.to_string())?.clone();
        write_json_compact_atomic(&self.path, &snapshot).map_err(|e| e.to_string())?;
        self.dirty.store(false, Ordering::Relaxed);
        Ok(())
    }

    async fn title_job(&self, key: &str, job: ScrapeJob) -> (ScrapeStatus, bool) {
        let cache_key = job.query.cache_key();
        let cached = self
            .cache
            .lock()
            .unwrap()
            .titles
            .get(&cache_key)
            .filter(|saved| now() < saved.retry_at)
            .map(|saved| {
                (
                    saved.info.as_ref().and_then(|info| info.tmdb_id),
                    saved.status,
                )
            });
        let mut changed = false;
        let (id, status) = if let Some(id) = job.manual_id {
            (Some(id), ScrapeStatus::Matched)
        } else if let Some(cached) = cached {
            cached
        } else {
            changed = true;
            let (info, status, retry_at) = match scrape_title(&job.query, key).await {
                Ok(Some(info)) => (Some(info), ScrapeStatus::Matched, u64::MAX),
                Ok(None) => (None, ScrapeStatus::Unmatched, now() + 7 * DAY),
                Err(_) => (None, ScrapeStatus::Retry, now() + RETRY_DELAY),
            };
            let id = info.as_ref().and_then(|info| info.tmdb_id);
            let mut cache = self.cache.lock().unwrap();
            if let Some(saved) = cache
                .titles
                .get(&cache_key)
                .filter(|saved| saved.info.is_some())
            {
                (
                    saved.info.as_ref().and_then(|info| info.tmdb_id),
                    saved.status,
                )
            } else {
                cache.titles.insert(
                    cache_key,
                    SavedTitle {
                        info,
                        status,
                        retry_at,
                    },
                );
                (id, status)
            }
        };
        let Some(id) = id else {
            return (status, changed);
        };
        let mut has_retry = false;
        for (season, numbers) in job.seasons {
            let season_key = format!("{id}:{season}");
            let cached = self
                .cache
                .lock()
                .unwrap()
                .seasons
                .get(&season_key)
                .filter(|saved| !saved.needs_scrape(&numbers, now()))
                .and_then(|saved| saved.status);
            if let Some(status) = cached {
                has_retry |= matches!(status, ScrapeStatus::Retry);
                continue;
            }
            let result = scrape_season(key, id, season).await;
            let mut cache = self.cache.lock().unwrap();
            let saved = cache.seasons.entry(season_key).or_default();
            let (status, retry_at) = match result {
                Ok(Some(episodes)) => {
                    saved.episodes.extend(episodes);
                    (ScrapeStatus::Matched, now() + DAY)
                }
                Ok(None) => (ScrapeStatus::Unmatched, now() + DAY),
                Err(_) => {
                    has_retry = true;
                    (ScrapeStatus::Retry, now() + RETRY_DELAY)
                }
            };
            saved.attempted.extend(numbers);
            saved.status = Some(status);
            saved.retry_at = retry_at;
            changed = true;
        }
        (
            if has_retry {
                ScrapeStatus::Retry
            } else {
                status
            },
            changed,
        )
    }

    async fn scrape_share(
        &self,
        app: &AppHandle,
        share: &NetworkShare,
        key: Option<&str>,
    ) -> Result<(), String> {
        if !matches!(share.kind, NetworkShareKind::Smb) {
            return Ok(());
        }
        let share_config = share.clone();
        let source_id = share.id.clone();
        let manual_ids: HashMap<String, u64> = self
            .manual_matches
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(key, info)| Some((key.clone(), info.tmdb_id?)))
            .collect();
        let result = tokio::task::spawn_blocking(move || {
            let snapshot = smb_library::cached_scan(&share_config, false)?;
            build_jobs(
                Path::new(&share_config.path),
                &source_id,
                &snapshot.items,
                &snapshot.nfo_paths,
                &manual_ids,
            )
        })
        .await
        .map_err(|e| e.to_string())?;
        let (files, signature, jobs, discovered_nfo_keys) = match result {
            Ok(result) => result,
            Err(error) => {
                let emitted = self.update_progress(
                    &share.id,
                    &ScrapeProgress {
                        scan_failed: true,
                        ..Default::default()
                    },
                );
                let _ = app.emit_to("main", "media:scrape-progress", emitted);
                return Err(error);
            }
        };
        if !discovered_nfo_keys.is_empty() {
            self.nfo_keys.lock().unwrap().extend(discovered_nfo_keys);
        }
        let previous = self
            .progress
            .lock()
            .unwrap()
            .get(&share.id)
            .and_then(|progress| progress.catalog_signature);
        if previous.is_some_and(|previous| previous != signature) {
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
        let mut progress = ScrapeProgress {
            files,
            total: jobs.len(),
            catalog_signature: Some(signature),
            needs_key: key.is_none(),
            running: key.is_some() && !jobs.is_empty(),
            ..Default::default()
        };
        let emitted = self.update_progress(&share.id, &progress);
        let _ = app.emit_to("main", "media:scrape-progress", emitted);
        let Some(key) = key else { return Ok(()) };
        let mut jobs = stream::iter(jobs)
            .map(|job| self.title_job(key, job))
            .buffer_unordered(3);
        let mut dirty = 0;
        let mut persist_error = None;
        let mut last_emit = Instant::now();
        while let Some((status, changed)) = jobs.next().await {
            if changed {
                dirty += 1;
                self.dirty.store(true, Ordering::Relaxed);
                self.revision.fetch_add(1, Ordering::Relaxed);
            }
            match status {
                ScrapeStatus::Matched => progress.matched += 1,
                ScrapeStatus::Unmatched => progress.unmatched += 1,
                ScrapeStatus::Retry => progress.retry += 1,
                _ => {}
            }
            progress.completed += 1;
            let emitted = self.update_progress(&share.id, &progress);
            if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                let _ = app.emit_to("main", "media:scrape-progress", emitted);
                last_emit = Instant::now();
            }
            if dirty >= 12 {
                persist_error = tokio::task::block_in_place(|| self.persist()).err();
                dirty = 0;
            }
        }
        if self.dirty.load(Ordering::Relaxed) {
            persist_error = tokio::task::block_in_place(|| self.persist()).err();
        }
        progress.running = false;
        let emitted = self.update_progress(&share.id, &progress);
        let _ = app.emit_to("main", "media:scrape-progress", emitted);
        persist_error.map_or(Ok(()), Err)
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn build_jobs(
    root: &Path,
    source_id: &str,
    items: &[MediaItem],
    nfo_paths: &HashMap<String, PathBuf>,
    manual_ids: &HashMap<String, u64>,
) -> Result<(usize, u64, Vec<ScrapeJob>, HashMap<String, String>), String> {
    let canonical_root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let mut jobs: Vec<ScrapeJob> = Vec::new();
    let mut queries = HashMap::new();
    let mut series_folders = HashMap::new();
    let mut nfo_keys = HashMap::new();
    let mut signature = DefaultHasher::new();
    for item in items {
        (
            &item.id,
            item.updated_at,
            &item.poster_url,
            &item.backdrop_url,
            &item.thumbnail_url,
        )
            .hash(&mut signature);
        let series = item.series_title.is_some();
        // A series folder's NFO applies to all seasons in that folder.
        let folder = series
            .then(|| {
                Path::new(&item.stream_url)
                    .parent()
                    .and_then(smb_library::series_folder)
            })
            .flatten();
        let existing = folder.and_then(|folder| series_folders.get(folder).copied());
        let index = existing.unwrap_or_else(|| {
            // Only open & parse NFO files that were actually observed during the single SMB scan.
            let local = nfo_paths
                .get(&item.id)
                .and_then(|path| read_nfo_file(&canonical_root, path, series))
                .unwrap_or_default();
            let query = TitleQuery::new(
                &local,
                item.poster_title.as_deref().unwrap_or(&item.title),
                item.poster_year.as_deref(),
                series,
            );
            let target_key = FileMediaTarget::for_item(source_id, item).key();
            if local.tmdb_id.is_some() || local.title.is_some() || local.year.is_some() {
                nfo_keys.insert(target_key.clone(), query.cache_key());
            }
            let manual_id = manual_ids.get(&target_key).copied();
            let index = *queries
                .entry((query.cache_key(), manual_id))
                .or_insert_with(|| {
                    jobs.push(ScrapeJob {
                        query,
                        manual_id,
                        seasons: HashMap::new(),
                    });
                    jobs.len() - 1
                });
            if let Some(folder) = folder {
                // Only trust the folder grouping when the catalog identifies it as a show.
                if item.series_id.is_some() {
                    series_folders.insert(folder, index);
                }
            }
            index
        });
        if let (Some(season), Some(number)) = (item.season_number, item.episode_number) {
            jobs[index]
                .seasons
                .entry(season)
                .or_default()
                .insert(number);
        }
    }
    Ok((items.len(), signature.finish(), jobs, nfo_keys))
}

#[cfg(test)]
fn prepare_jobs(
    root: &Path,
    source_id: &str,
    manual_ids: &HashMap<String, u64>,
) -> Result<(usize, u64, Vec<ScrapeJob>), String> {
    let (items, nfo_paths) = smb_library::scan_with_nfo(root)?;
    let (files, sig, jobs, _) = build_jobs(root, source_id, &items, &nfo_paths, manual_ids)?;
    Ok((files, sig, jobs))
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let scraper = app.state::<MediaScraper>();
        loop {
            let config = app.state::<ConfigState>().0.lock().unwrap().clone();
            let revision = scraper.revision.load(Ordering::Relaxed);
            let key = config
                .tmdb_api_key
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty());
            for share in &config.network_shares {
                if let Err(error) = scraper.scrape_share(&app, share, key).await {
                    eprintln!("SMB 媒体刮削暂时无法完成：{error}");
                }
            }
            if config.auto_sync_config && scraper.revision.load(Ordering::Relaxed) != revision {
                app.state::<crate::peer::PeerState>()
                    .push_shared_config_to_peers(app.clone());
            }
            tokio::select! {
                _ = tokio::time::sleep(SCAN_INTERVAL) => {},
                _ = scraper.wake.notified() => {},
            }
        }
    });
}

#[tauri::command]
pub fn media_scrape_progress(
    share_id: String,
    scraper: State<'_, MediaScraper>,
) -> Option<ScrapeProgress> {
    let mut progress = scraper.progress.lock().unwrap().get(&share_id)?.clone();
    progress.share_id = Some(share_id);
    progress.revision = scraper.revision.load(Ordering::Relaxed);
    Some(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_successful_scrapes_from_another_device_after_restart() {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source = MediaScraper::new(source_dir.path());
        let target = MediaScraper::new(target_dir.path());
        source.cache.lock().unwrap().titles.extend([
            (
                "matched".into(),
                SavedTitle {
                    info: Some(MediaMetadata {
                        tmdb_id: Some(42),
                        ..Default::default()
                    }),
                    status: ScrapeStatus::Matched,
                    retry_at: u64::MAX,
                },
            ),
            (
                "retry".into(),
                SavedTitle {
                    info: None,
                    status: ScrapeStatus::Retry,
                    retry_at: 100,
                },
            ),
        ]);
        source.cache.lock().unwrap().seasons.insert(
            "42:1".into(),
            SavedSeason {
                episodes: HashMap::from([(
                    1,
                    EpisodeMetadata {
                        title: Some("Episode 1".into()),
                        thumbnail_url: Some("https://image.tmdb.org/t/p/w300/frame.jpg".into()),
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            },
        );
        target.cache.lock().unwrap().seasons.insert(
            "42:1".into(),
            SavedSeason {
                episodes: HashMap::from([(
                    1,
                    EpisodeMetadata {
                        title: Some("Local title".into()),
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            },
        );

        let payload = source.export_scrape_results().unwrap();
        assert!(target.merge_scrape_results(payload.as_deref()).unwrap());
        assert!(!target.merge_scrape_results(payload.as_deref()).unwrap());

        let restarted = MediaScraper::new(target_dir.path());
        let cache = restarted.cache.lock().unwrap();
        assert_eq!(
            cache.titles["matched"].info.as_ref().unwrap().tmdb_id,
            Some(42)
        );
        assert!(!cache.titles.contains_key("retry"));
        let season = &cache.seasons["42:1"];
        assert_eq!(season.episodes[&1].title.as_deref(), Some("Local title"));
        assert!(!season.needs_scrape(&HashSet::from([1]), 100));
    }

    #[test]
    fn manual_match_survives_restart_and_only_affects_the_selected_movie() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["one", "two"] {
            let folder = dir.path().join(folder);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("Same Name (2026).mp4"), b"").unwrap();
        }
        let mut items = smb_library::scan(dir.path()).unwrap();
        assert_eq!(items.len(), 2);
        let target = FileMediaTarget::for_item("share", &items[0]);
        let poster = "https://image.tmdb.org/t/p/w780/selected.jpg";
        MediaScraper::new(dir.path())
            .save_manual_match(
                &target,
                MediaMetadata {
                    tmdb_id: Some(42),
                    title: Some("中文片名".into()),
                    poster_url: Some(poster.into()),
                    ..MediaMetadata::default()
                },
            )
            .unwrap();

        let scraper = MediaScraper::new(dir.path());
        assert_eq!(scraper.manual_match(&target).unwrap().tmdb_id, Some(42));
        scraper.apply_artwork("share", &mut items);
        assert_eq!(items[0].poster_url.as_deref(), Some(poster));
        assert_eq!(items[0].title, "中文片名");
        assert_eq!(items[0].poster_title.as_deref(), Some("Same Name"));
        assert!(items[1].poster_url.is_none());

        let (_, _, jobs) =
            prepare_jobs(dir.path(), "share", &HashMap::from([(target.key(), 42)])).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(
            jobs.iter().filter(|job| job.manual_id == Some(42)).count(),
            1
        );
    }

    #[test]
    fn apply_artwork_hits_nfo_tmdbid_cache_and_localizes_title() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("The.Matrix.1999.2160p.mkv");
        let nfo = dir.path().join("The.Matrix.1999.2160p.nfo");
        std::fs::write(&movie, b"").unwrap();
        std::fs::write(&nfo, r#"<movie><uniqueid type="tmdb">603</uniqueid></movie>"#).unwrap();

        let (mut items, nfo_paths) = smb_library::scan_with_nfo(dir.path()).unwrap();
        assert_eq!(items.len(), 1);
        assert!(nfo_paths.contains_key(&items[0].id));

        let (_, _, jobs, discovered_nfo_keys) =
            build_jobs(dir.path(), "share", &items, &nfo_paths, &HashMap::new()).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].query.cache_key(), "movie:603");

        let scraper = MediaScraper::new(dir.path());
        scraper.nfo_keys.lock().unwrap().extend(discovered_nfo_keys);
        scraper.cache.lock().unwrap().titles.insert(
            "movie:603".into(),
            SavedTitle {
                info: Some(MediaMetadata {
                    tmdb_id: Some(603),
                    title: Some("黑客帝国".into()),
                    poster_url: Some("https://image.tmdb.org/t/p/w780/matrix.jpg".into()),
                    ..Default::default()
                }),
                status: ScrapeStatus::Matched,
                retry_at: u64::MAX,
            },
        );
        scraper.apply_artwork("share", &mut items);
        assert_eq!(items[0].title, "黑客帝国");
        assert_eq!(items[0].poster_title.as_deref(), Some("The Matrix"));
        assert_eq!(
            items[0].poster_url.as_deref(),
            Some("https://image.tmdb.org/t/p/w780/matrix.jpg")
        );
    }

    #[test]
    fn incremental_scan_fetches_a_new_episode_only_when_data_is_missing() {
        let mut season = SavedSeason {
            episodes: HashMap::from([(
                1,
                EpisodeMetadata {
                    title: Some("First episode".into()),
                    thumbnail_url: Some("https://image.tmdb.org/t/p/w500/first.jpg".into()),
                    ..EpisodeMetadata::default()
                },
            )]),
            attempted: HashSet::from([1]),
            status: Some(ScrapeStatus::Matched),
            retry_at: 100,
        };
        assert!(!season.needs_scrape(&HashSet::from([1]), 101));
        assert!(season.needs_scrape(&HashSet::from([1, 2]), 50));
        season.attempted.insert(2);
        assert!(!season.needs_scrape(&HashSet::from([1, 2]), 50));
        assert!(season.needs_scrape(&HashSet::from([1, 2]), 101));
        season.status = Some(ScrapeStatus::Retry);
        assert!(!season.needs_scrape(&HashSet::from([1, 2, 3]), 50));
    }
}
