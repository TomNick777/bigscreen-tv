import React, { useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ArrowLeft, ChevronDown, Film, Folder, Search } from "lucide-react";
import { api, isTauriEnv } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import { mediaKey, withWatchProgress } from "../utils/activity";
import { isEpisode, isSeries, mediaSources, seriesKey, webdavVideo } from "../utils/mediaLibrary";
import type { AppConfig, MediaItem, MediaMetadata, MediaScrapeProgress, ShareEntry, WatchProgress } from "../types";
import { MediaPoster } from "./MediaPoster";
import { FeaturePage } from "./FeaturePage";
import { MediaDetailView, type MediaSelection } from "./MediaDetailView";
import { manualScrapeFocus } from "./ManualMediaScrape";

interface MediaViewProps {
  focusIndex: number;
  config: AppConfig;
  watchProgress: WatchProgress;
  remoteSearch?: { query: string } | null;
  onFocus: (idx: number) => void;
  onBackdropChange: (url: string | null) => void;
  onPlayMedia: (sourceId: string, item: MediaItem) => void;
}

type TypeFilter = "all" | "movie" | "series" | "unwatched";
type SortMode = "recent" | "title";
type ScrapeEvent = MediaScrapeProgress & { share_id?: string };

const INITIAL_CHUNK = 24;
const EXPAND_STEP = 36;
const titleCollator = new Intl.Collator("zh-CN", { numeric: true });

function scrapeSummary(progress: MediaScrapeProgress) {
  if (progress.scan_failed) return "暂时无法扫描共享，后台将重试";
  if (progress.needs_key) return "待刮削 · 请在设置中配置 TMDB";
  if (!progress.total) return "暂无需要刮削的影视";
  return [
    progress.running ? `刮削中 ${progress.completed}/${progress.total} 部` : `已检查 ${progress.total} 部（${progress.files} 个视频）`,
    `已匹配 ${progress.matched} 部`,
    progress.unmatched ? `未匹配 ${progress.unmatched} 部` : null,
    progress.retry ? `待重试 ${progress.retry} 部` : null,
  ].filter(Boolean).join(" · ");
}

function isLocalAssetUrl(url?: string | null) {
  return Boolean(url && /^(asset:|https?:\/\/asset\.localhost\/)/i.test(url));
}

export const MediaView: React.FC<MediaViewProps> = ({
  focusIndex, config, watchProgress, remoteSearch, onFocus, onBackdropChange, onPlayMedia,
}) => {
  const { media_servers, network_shares } = config;
  const sources = useMemo(() => mediaSources({ media_servers, network_shares }), [media_servers, network_shares]);
  const [sourceIndex, setSourceIndex] = useState(0);
  const selected = sources[sourceIndex] ? sourceIndex : 0;
  const source = sources[selected];
  const [items, setItems] = useState<MediaItem[]>([]);
  const [entries, setEntries] = useState<ShareEntry[]>([]);
  const [history, setHistory] = useState<string[]>([]);
  const [detail, setDetail] = useState<{ selection: MediaSelection; focus: number; scrollTop: number; sourceId: string } | null>(null);
  const [manualScrapeOpen, setManualScrapeOpen] = useState(false);
  const returnScroll = useRef<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [scrape, setScrape] = useState<{ sourceId: string; progress: MediaScrapeProgress } | null>(null);
  const refreshedRevision = useRef(new Map<string, number>());
  const smbId = source?.kind === "smb" ? source.id : null;
  const scrapeProgress = smbId === scrape?.sourceId ? scrape?.progress : undefined;
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const lastRemoteSearch = useRef<typeof remoteSearch>(null);
  const pendingSearchFocus = useRef(false);
  const [typeFilter, setTypeFilter] = useState<TypeFilter>("all");
  const [sortMode, setSortMode] = useState<SortMode>("recent");
  const [visibleLimit, setVisibleLimit] = useState(INITIAL_CHUNK);
  const subpath = history[history.length - 1];

  const switchSource = (next: number, keepQuery: boolean) => {
    if (next === selected && !detail && history.length === 0) return;
    setSourceIndex(next);
    setHistory([]);
    setDetail(null);
    setManualScrapeOpen(false);
    if (!keepQuery) setQuery("");
    setTypeFilter("all");
    setVisibleLimit(INITIAL_CHUNK);
    onBackdropChange(null);
    if (keepQuery) pendingSearchFocus.current = true;
  };

  const selectSource = (next: number) => switchSource(next, false);

  const closeDetail = () => {
    returnScroll.current = detail?.scrollTop ?? null;
    setDetail(null);
    setManualScrapeOpen(false);
    onFocus(detail?.focus ?? selected);
  };

  useLayoutEffect(() => {
    if (!remoteSearch || lastRemoteSearch.current === remoteSearch) return;
    lastRemoteSearch.current = remoteSearch;
    returnScroll.current = null;
    setHistory([]);
    setDetail(null);
    setManualScrapeOpen(false);
    setTypeFilter("all");
    setVisibleLimit(INITIAL_CHUNK);
    setQuery(remoteSearch.query);
    pendingSearchFocus.current = true;
    onBackdropChange(null);
  }, [remoteSearch, onBackdropChange]);

  useLayoutEffect(() => {
    if (detail || returnScroll.current === null) return;
    document.querySelector(".tv-content")?.scrollTo(0, returnScroll.current);
    returnScroll.current = null;
  }, [detail]);

  useBackHandler(() => {
    if (detail && manualScrapeOpen) { setManualScrapeOpen(false); onFocus(manualScrapeFocus); return true; }
    if (detail) { closeDetail(); return true; }
    if (history.length > 0) { setHistory(prev => prev.slice(0, -1)); setQuery(""); onFocus(selected); return true; }
    if (query.trim()) { setQuery(""); onFocus(selected); return true; }
    return false;
  });

  useEffect(() => {
    if (!source) return;
    let current = true;
    setLoading(true); setError(""); setItems([]); setEntries([]);
    const request = source.kind === "webdav"
      ? api.browseNetworkShare(source.id, subpath).then(data => { if (current) setEntries(data); })
      : (source.kind === "smb" ? api.fetchSmbMedia(source.id) : api.fetchMediaItems(source.id, true))
          .then(data => { if (current) setItems(data); });
    request.catch(e => { if (current) setError(String(e)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [source, subpath, retry]);

  // Event-driven scrape progress (no 4-second polling loop).
  useEffect(() => {
    if (!smbId) return;
    let current = true;
    void api.mediaScrapeProgress(smbId).then(progress => {
      if (current && progress) setScrape({ sourceId: smbId, progress });
    }).catch(() => {});
    if (!isTauriEnv()) return () => { current = false; };
    const subscription = listen<ScrapeEvent>("media:scrape-progress", event => {
      if (!current) return;
      const progress = event.payload;
      if (!progress.share_id || progress.share_id === smbId) {
        setScrape({ sourceId: smbId, progress });
      }
    });
    return () => {
      current = false;
      void subscription.then(unlisten => unlisten());
    };
  }, [smbId]);

  useEffect(() => {
    if (!smbId || loading || !scrapeProgress?.revision || scrapeProgress.running
        || refreshedRevision.current.get(smbId) === scrapeProgress.revision) return;
    let current = true;
    api.fetchSmbMedia(smbId, true).then(data => {
      if (!current) return;
      refreshedRevision.current.set(smbId, scrapeProgress.revision);
      setItems(data);
    }).catch(() => {});
    return () => { current = false; };
  }, [smbId, loading, scrapeProgress?.revision, scrapeProgress?.running]);

  const library = useMemo(() => {
    if (!source) return [];
    const videos = source.kind === "webdav"
      ? entries.filter(entry => !entry.is_dir && entry.stream_url).map(webdavVideo)
      : items;
    return videos.map(item => withWatchProgress(item, source.id, watchProgress));
  }, [source, items, entries, watchProgress]);

  const groups = useMemo(() => {
    const grouped = new Map<string, { item: MediaItem; episodes: MediaItem[] }>();
    for (const item of library) {
      const key = seriesKey(item);
      if (key === null) continue;
      const group = grouped.get(key) || { item, episodes: [] };
      if (isSeries(item)) group.item = item;
      if (isEpisode(item)) group.episodes.push(item);
      grouped.set(key, group);
    }
    return grouped;
  }, [library]);

  const filtered = useMemo(() => {
    const q = deferredQuery.trim().toLocaleLowerCase();
    if (!q) return library;
    return library.filter(item => [item.title, item.series_title, item.episode_title, item.poster_title]
      .some(title => title?.toLocaleLowerCase().includes(q)));
  }, [library, deferredQuery]);

  const visible = useMemo(() => {
    const seen = new Set<string>();
    let deduped = filtered.flatMap(item => {
      const key = seriesKey(item);
      if (key === null) return [item];
      if (seen.has(key)) return [];
      seen.add(key);
      return [groups.get(key)?.item ?? item];
    });
    if (typeFilter !== "all") {
      deduped = deduped.filter(item => {
        const key = seriesKey(item);
        const series = key !== null;
        if (typeFilter === "movie") return !series;
        if (typeFilter === "series") return series;
        if (series) {
          const eps = groups.get(key)?.episodes ?? [];
          return eps.length === 0 || eps.some(ep => !ep.played);
        }
        return !item.played;
      });
    }
    if (sortMode === "title") {
      deduped = [...deduped].sort((a, b) => {
        const ta = (seriesKey(a) !== null ? a.series_title || a.title : a.title) || "";
        const tb = (seriesKey(b) !== null ? b.series_title || b.title : b.title) || "";
        return titleCollator.compare(ta, tb);
      });
    }
    return deduped;
  }, [filtered, groups, typeFilter, sortMode]);

  const resume = useMemo(() => {
    if (!source) return [];
    return filtered.filter(item => item.resume_seconds > 0)
      .map(item => ({ item, time: watchProgress[mediaKey(source.id, item.id)]?.updated_at ?? 0 }))
      .sort((a, b) => b.time - a.time).slice(0, 6).map(entry => entry.item);
  }, [filtered, source, watchProgress]);

  const folders = useMemo(() => {
    const term = deferredQuery.trim().toLowerCase();
    return entries.filter(entry => entry.is_dir && entry.name.toLowerCase().includes(term));
  }, [entries, deferredQuery]);

  const sections = sources.length
    ? sources.map(s => ({ id: s.kind + s.id, label: s.name }))
    : [{ id: "library", label: "影视库" }];

  const showFilterBar = !loading && !error && library.length > 0;
  const shownLibrary = deferredQuery.trim() ? visible : visible.slice(0, visibleLimit);
  const remainingCount = visible.length - shownLibrary.length;
  const filterPills: { id: TypeFilter; label: string }[] = [
    { id: "all", label: "全部" },
    { id: "movie", label: "电影" },
    { id: "series", label: "剧集" },
    { id: "unwatched", label: "未看" },
  ];
  const sortPills: { id: SortMode; label: string }[] = [
    { id: "recent", label: "最近更新" },
    { id: "title", label: "名称 A-Z" },
  ];

  // Calculate index of the first media card / cross-source button for Enter & remoteSearch focus jump.
  const firstResultIndex = useMemo(() => {
    if (loading || error) return -1;
    let idx = sections.length;
    if (history.length > 0) idx += 1;
    if (showFilterBar) idx += filterPills.length + sortPills.length;
    if (resume.length > 0 || folders.length > 0 || shownLibrary.length > 0) return idx;
    if (deferredQuery.trim() && sources.length > 1) return idx;
    return -1;
  }, [loading, error, sections.length, history.length, showFilterBar, resume.length, folders.length, shownLibrary.length, deferredQuery, sources.length]);

  useEffect(() => {
    if (!pendingSearchFocus.current || loading || detail) return;
    if (deferredQuery !== query) return;
    pendingSearchFocus.current = false;
    onFocus(firstResultIndex >= 0 ? firstResultIndex : selected);
  }, [loading, detail, deferredQuery, query, firstResultIndex, selected, onFocus]);

  const handleMetadataUpdated = (targetItem: MediaItem, isSeriesItem: boolean, metadata: MediaMetadata) => {
    const targetKey = isSeriesItem ? seriesKey(targetItem) : null;
    setItems(prev => prev.map(entry => {
      const matches = targetKey !== null
        ? seriesKey(entry) === targetKey
        : entry.id === targetItem.id;
      if (!matches) return entry;
      const next = { ...entry };
      if (!isLocalAssetUrl(entry.poster_url) && metadata.poster_url) next.poster_url = metadata.poster_url;
      if (!isLocalAssetUrl(entry.backdrop_url) && metadata.backdrop_url) next.backdrop_url = metadata.backdrop_url;
      if (metadata.overview) next.overview = metadata.overview;
      if (metadata.year) next.poster_year = metadata.year;
      if (metadata.title?.trim()) {
        if (isSeriesItem) next.series_title = metadata.title.trim();
        else next.title = metadata.title.trim();
      }
      return next;
    }));
  };

  let nextIndex = sections.length;
  const cardProps = () => {
    const idx = nextIndex++;
    return { "data-tv-idx": idx, className: `tv-card ${focusIndex === idx ? "focused" : ""}`, onMouseEnter: () => onFocus(idx) };
  };
  const pillProps = (active: boolean) => {
    const idx = nextIndex++;
    return {
      "data-tv-idx": idx,
      className: `tv-pill-chip${active ? " active" : ""}${focusIndex === idx ? " focused" : ""}`,
      onMouseEnter: () => onFocus(idx),
      onFocus: () => onFocus(idx),
    };
  };

  const openDetail = (item: MediaItem, focus: number, continuing: boolean) => {
    const key = seriesKey(item);
    const group = key === null ? undefined : groups.get(key);
    const content = document.querySelector(".tv-content");
    setDetail({
      focus,
      scrollTop: content?.scrollTop ?? 0,
      sourceId: source.id,
      selection: {
        item: group?.item ?? item,
        series: key !== null,
        episodes: group?.episodes ?? [],
        preferredEpisode: continuing && isEpisode(item) ? item : undefined,
      },
    });
    onBackdropChange(null);
    content?.scrollTo(0, 0);
    onFocus(0);
  };

  const skipOnlineLookup = Boolean(
    source?.kind === "smb" && config.tmdb_api_key?.trim() && scrapeProgress?.running
  );

  const renderMedia = (item: MediaItem, continuing = false) => {
    const key = seriesKey(item);
    const series = !continuing && key !== null;
    const count = series ? groups.get(key)?.episodes.length : 0;
    const props = cardProps();
    const title = series ? item.series_title || item.title : item.title;
    return <button type="button" key={`${continuing ? "r:" : ""}${item.id}`} {...props}
      className={`${props.className} ${continuing ? "ps5-tile-card" : "ps5-poster-tile"}`}
      onMouseEnter={() => { props.onMouseEnter(); onBackdropChange(item.backdrop_url || item.poster_url); }}
      onFocus={() => { onFocus(props["data-tv-idx"]); onBackdropChange(item.backdrop_url || item.poster_url); }}
      onClick={() => openDetail(item, props["data-tv-idx"], continuing)}>
      <div className={`tv-card-media ${continuing ? "" : "poster"}`}>
        <MediaPoster item={item} landscape={continuing} skipOnlineLookup={skipOnlineLookup} />
      </div>
      <div className="ps5-tile-overlay"><div className="tv-card-title">{title}</div>
        <div className="tv-card-meta">{continuing ? `续播至 ${item.resume_seconds >= 60
          ? `${Math.floor(item.resume_seconds / 60)} 分钟` : `${Math.floor(item.resume_seconds)} 秒`}`
          : series ? (source.kind === "server" || !count ? "剧集" : `${count} 集`) : item.played ? "电影 · 已看" : "电影"}</div>
      </div>
    </button>;
  };

  if (detail && source?.id === detail.sourceId) {
    const key = seriesKey(detail.selection.item);
    const episodes = key ? groups.get(key)?.episodes ?? detail.selection.episodes : detail.selection.episodes;
    const liveItem = (key ? groups.get(key)?.item : library.find(it => it.id === detail.selection.item.id)) ?? detail.selection.item;
    return <MediaDetailView
      selection={{ ...detail.selection, item: liveItem, episodes }}
      source={source}
      watchProgress={watchProgress}
      focusIndex={focusIndex}
      scrapeRevision={scrapeProgress?.revision ?? 0}
      manualScrapeOpen={manualScrapeOpen}
      hasTmdbKey={Boolean(config.tmdb_api_key?.trim())}
      onManualScrapeOpen={setManualScrapeOpen}
      onMetadataUpdated={info => handleMetadataUpdated(liveItem, detail.selection.series, info)}
      onFocus={onFocus}
      onBack={closeDetail}
      onPlay={item => onPlayMedia(source.id, item)}
    />;
  }

  return <FeaturePage
    title="NAS 影视库"
    description="播放时 空格/A 暂停 · 长按左右快速定位 · R 倍速 · X 字幕 · Y 音轨 · LT 选集 · RT 跳过片头片尾"
    navigationLabel="影视来源"
    sections={sections}
    selected={selected}
    onSelect={selectSource}
    focusIndex={focusIndex}
    onFocus={onFocus}
    actions={source && <>
      {scrapeProgress && <span className="ps5-scrape-inline" role="status">{scrapeSummary(scrapeProgress)}</span>}
      <label className="feature-search"><Search size={16} aria-hidden="true" />
        <input
          data-tv-search=""
          className="tv-input"
          aria-label="搜索影视"
          placeholder="搜索影视"
          value={query}
          onChange={e => setQuery(e.target.value)}
          onKeyDown={e => {
            if (e.key === "Enter") {
              e.preventDefault();
              e.currentTarget.blur();
              if (firstResultIndex >= 0) onFocus(firstResultIndex);
            }
          }}
        />
      </label>
    </>}
  >
    {!source ? <div className="tv-panel"><Film /> 请前往设置添加媒体服务器或共享文件夹。</div> : <>
      {history.length > 0 && <button type="button" {...cardProps()} style={{ padding: 12, marginBottom: 12 }} onClick={() => {
        setHistory(prev => prev.slice(0, -1));
        setQuery(""); onFocus(selected);
      }}><ArrowLeft size={16} />返回上级目录</button>}
      {showFilterBar && (
        <div className="tv-filter-bar" role="toolbar" aria-label="片库筛选与排序" style={{ marginBottom: 16 }}>
          {filterPills.map(pill => (
            <button type="button" key={pill.id} {...pillProps(typeFilter === pill.id)}
              onClick={() => { setTypeFilter(pill.id); setVisibleLimit(INITIAL_CHUNK); }}>
              {pill.label}
            </button>
          ))}
          {sortPills.map(pill => (
            <button type="button" key={pill.id} {...pillProps(sortMode === pill.id)}
              onClick={() => setSortMode(pill.id)}>
              {pill.label}
            </button>
          ))}
        </div>
      )}
      {loading ? <div className="tv-panel" role="status">正在读取媒体库…</div> :
        error ? <div className="tv-panel" role="alert">{error}<button type="button" {...cardProps()} onClick={() => setRetry(n => n + 1)}>重试</button></div> :
        <div>
          {resume.length > 0 && <><div className="tv-section-title">继续观看</div>
            <div className="home-shelf" data-tv-horizontal-row="">{resume.map(item => renderMedia(item, true))}</div></>}
          {folders.length > 0 && <div className="tv-card-row">{folders.map(entry => (
            <button type="button" key={entry.full_path} {...cardProps()} onClick={() => {
              setHistory(prev => [...prev, entry.full_path]); setQuery(""); onFocus(selected);
            }}><div className="tv-card-media"><Folder /></div><div className="tv-card-body"><div className="tv-card-title">{entry.name}</div></div></button>
          ))}</div>}
          {visible.length > 0 && <div>
            <div className="tv-section-title">全部片库 ({visible.length})</div>
            <div className="tv-card-row tv-poster-grid">{shownLibrary.map(item => renderMedia(item))}</div>
            {remainingCount > 0 && (() => {
              const idx = nextIndex++;
              const stepLabel = remainingCount <= EXPAND_STEP
                ? `展开全部 ${visible.length} 部影视`
                : `展开更多（已显示 ${shownLibrary.length} / ${visible.length} 部）`;
              return (
                <button
                  type="button"
                  data-tv-idx={idx}
                  className={`tv-expand-btn${focusIndex === idx ? " focused" : ""}`}
                  onMouseEnter={() => onFocus(idx)}
                  onFocus={() => onFocus(idx)}
                  onClick={() => setVisibleLimit(n => n + EXPAND_STEP)}
                >
                  <ChevronDown size={18} aria-hidden="true" /> {stepLabel}
                </button>
              );
            })()}
          </div>}
          {!visible.length && !folders.length && (
            <div className="tv-panel" style={{ display: "grid", gap: 12 }}>
              <div>{query.trim() ? `在「${source.name}」中没有找到匹配「${query.trim()}」的影视` : typeFilter !== "all" ? "当前筛选条件下没有影视" : "媒体库中没有可播放的视频"}</div>
              {query.trim() && sources.length > 1 && (
                <div className="tv-filter-bar">
                  {sources.map((other, idx) => idx === selected ? null : (
                    <button type="button" key={other.id} {...pillProps(false)}
                      onClick={() => switchSource(idx, true)}>
                      在「{other.name}」中查找
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>}
    </>}
  </FeaturePage>;
};
