import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowLeft, Film, Folder, Search } from "lucide-react";
import { api } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import { mediaKey, withWatchProgress } from "../utils/activity";
import { isEpisode, isSeries, mediaSources, seriesKey, webdavVideo } from "../utils/mediaLibrary";
import type { AppConfig, MediaItem, MediaScrapeProgress, ShareEntry, WatchProgress } from "../types";
import { MediaPoster } from "./MediaPoster";
import { FeaturePage } from "./FeaturePage";
import { MediaDetailView, type MediaSelection } from "./MediaDetailView";
import { manualScrapeFocus } from "./ManualMediaScrape";

interface MediaViewProps {
  focusIndex: number;
  config: AppConfig;
  watchProgress: WatchProgress;
  onFocus: (idx: number) => void;
  onBackdropChange: (url: string | null) => void;
  onPlayMedia: (sourceId: string, item: MediaItem) => void;
}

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

export const MediaView: React.FC<MediaViewProps> = ({
  focusIndex, config, watchProgress, onFocus, onBackdropChange, onPlayMedia,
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
  const [expandedLibrary, setExpandedLibrary] = useState(false);
  const subpath = history[history.length - 1];
  const selectSource = (next: number) => {
    setSourceIndex(next); setHistory([]); setDetail(null); setManualScrapeOpen(false); setQuery(""); setExpandedLibrary(false); onBackdropChange(null);
  };
  const closeDetail = () => {
    returnScroll.current = detail?.scrollTop ?? null;
    setDetail(null);
    setManualScrapeOpen(false);
    onFocus(detail?.focus ?? selected);
  };
  useLayoutEffect(() => {
    if (detail || returnScroll.current === null) return;
    document.querySelector(".tv-content")?.scrollTo(0, returnScroll.current);
    returnScroll.current = null;
  }, [detail]);
  useBackHandler(() => {
    if (detail && manualScrapeOpen) { setManualScrapeOpen(false); onFocus(manualScrapeFocus); return true; }
    if (detail) { closeDetail(); return true; }
    if (history.length > 0) { setHistory(prev => prev.slice(0, -1)); setQuery(""); onFocus(0); return true; }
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

  useEffect(() => {
    if (!smbId) return;
    let current = true;
    const poll = () => api.mediaScrapeProgress(smbId).then(progress => {
      if (current && progress) setScrape({ sourceId: smbId, progress });
    }).catch(() => {});
    void poll();
    const timer = window.setInterval(poll, 4000);
    return () => {
      current = false;
      window.clearInterval(timer);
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
  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase();
    if (!q) return library;
    return library.filter(item => [item.title, item.series_title, item.episode_title]
      .some(title => title?.toLocaleLowerCase().includes(q)));
  }, [library, query]);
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
  const visible = useMemo(() => {
    const seen = new Set<string>();
    return filtered.flatMap(item => {
      const key = seriesKey(item);
      if (key === null) return [item];
      if (seen.has(key)) return [];
      seen.add(key);
      return [groups.get(key)?.item ?? item];
    });
  }, [filtered, groups]);
  const resume = useMemo(() => {
    if (!source) return [];
    return filtered.filter(item => item.resume_seconds > 0)
      .map(item => ({ item, time: watchProgress[mediaKey(source.id, item.id)]?.updated_at ?? 0 }))
      .sort((a, b) => b.time - a.time).slice(0, 6).map(entry => entry.item);
  }, [filtered, source, watchProgress]);
  const sections = sources.length
    ? sources.map(s => ({ id: s.kind + s.id, label: s.name }))
    : [{ id: "library", label: "影视库" }];
  let nextIndex = sections.length;
  const cardProps = () => {
    const idx = nextIndex++;
    return { "data-tv-idx": idx, className: `tv-card ${focusIndex === idx ? "focused" : ""}`, onMouseEnter: () => onFocus(idx) };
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
  const renderMedia = (item: MediaItem, continuing = false) => {
    const key = seriesKey(item);
    const series = !continuing && key !== null;
    const count = series ? groups.get(key)?.episodes.length : 0;
    const props = cardProps();
    const title = series ? item.series_title || item.title : item.title;
    return <button key={item.id} {...props}
      className={`${props.className} ${continuing ? "ps5-tile-card" : "ps5-poster-tile"}`}
      onMouseEnter={() => { props.onMouseEnter(); onBackdropChange(item.backdrop_url || item.poster_url); }}
      onFocus={() => { onFocus(props["data-tv-idx"]); onBackdropChange(item.backdrop_url || item.poster_url); }}
      onClick={() => openDetail(item, props["data-tv-idx"], continuing)}>
      <div className={`tv-card-media ${continuing ? "" : "poster"}`}><MediaPoster item={item} landscape={continuing} /></div>
      <div className="ps5-tile-overlay"><div className="tv-card-title">{title}</div>
        <div className="tv-card-meta">{continuing ? `续播至 ${item.resume_seconds >= 60
          ? `${Math.floor(item.resume_seconds / 60)} 分钟` : `${Math.floor(item.resume_seconds)} 秒`}`
          : series ? (source.kind === "server" || !count ? "剧集" : `${count} 集`) : item.played ? "电影 · 已看" : "电影"}</div>
      </div>
    </button>;
  };
  const folders = useMemo(() => {
    const term = query.trim().toLowerCase();
    return entries.filter(entry => entry.is_dir && entry.name.toLowerCase().includes(term));
  }, [entries, query]);
  const canCollapseLibrary = !expandedLibrary && !query.trim() && visible.length > 6;
  const shownLibrary = canCollapseLibrary ? visible.slice(0, 6) : visible;
  const expandIdx = canCollapseLibrary
    ? nextIndex + (history.length > 0 ? 1 : 0) + (error ? 1 : 0) + resume.length + folders.length + shownLibrary.length
    : -1;

  useEffect(() => {
    if (canCollapseLibrary && focusIndex === expandIdx) {
      setExpandedLibrary(true);
    }
  }, [canCollapseLibrary, focusIndex, expandIdx]);

  if (detail && source?.id === detail.sourceId) {
    const key = seriesKey(detail.selection.item);
    const episodes = key ? groups.get(key)?.episodes ?? detail.selection.episodes : detail.selection.episodes;
    return <MediaDetailView selection={{ ...detail.selection, episodes }} source={source} watchProgress={watchProgress} focusIndex={focusIndex}
      scrapeRevision={scrapeProgress?.revision ?? 0} manualScrapeOpen={manualScrapeOpen} hasTmdbKey={Boolean(config.tmdb_api_key?.trim())}
      onManualScrapeOpen={setManualScrapeOpen} onFocus={onFocus} onBack={closeDetail} onPlay={item => onPlayMedia(source.id, item)} />;
  }
  return <FeaturePage
    title="NAS 影视库"
    description="播放时 空格/A 暂停 · 长按左右快速定位 · X 字幕 · Y 音轨 · LT 选集 · RT 跳过片头片尾"
    navigationLabel="影视来源"
    sections={sections}
    selected={selected}
    onSelect={selectSource}
    focusIndex={focusIndex}
    onFocus={onFocus}
    actions={source && <>
      {scrapeProgress && <span className="ps5-scrape-inline" role="status">{scrapeSummary(scrapeProgress)}</span>}
      <label className="feature-search"><Search size={16} aria-hidden="true" />
        <input data-tv-search="" className="tv-input" aria-label="搜索影视" placeholder="搜索影视" value={query} onChange={e => { setQuery(e.target.value); onFocus(selected); }} /></label>
    </>}
  >
    {!source ? <div className="tv-panel"><Film /> 请前往设置添加媒体服务器或共享文件夹。</div> : <>
      {history.length > 0 && <button {...cardProps()} style={{ padding: 12, marginBottom: 12 }} onClick={() => {
        setHistory(prev => prev.slice(0, -1));
        setQuery(""); onFocus(0);
      }}><ArrowLeft size={16} />返回上级目录</button>}
      {loading ? <div className="tv-panel" role="status">正在读取媒体库…</div> :
        error ? <div className="tv-panel" role="alert">{error}<button {...cardProps()} onClick={() => setRetry(n => n + 1)}>重试</button></div> :
        <div className={canCollapseLibrary ? "ps5-media-collapsed" : undefined}>
          {resume.length > 0 && <><div className="tv-section-title">继续观看</div>
            <div className="home-shelf" data-tv-horizontal-row="">{resume.map(item => renderMedia(item, true))}</div></>}
          {folders.length > 0 && <div className="tv-card-row">{folders.map(entry => (
            <button key={entry.full_path} {...cardProps()} onClick={() => {
              setHistory(prev => [...prev, entry.full_path]); setQuery(""); onFocus(selected);
            }}><div className="tv-card-media"><Folder /></div><div className="tv-card-body"><div className="tv-card-title">{entry.name}</div></div></button>
          ))}</div>}
          {visible.length > 0 && <div className={canCollapseLibrary ? "ps5-media-library-block" : undefined}>
            <div className="tv-section-title" onClick={() => canCollapseLibrary && setExpandedLibrary(true)}>全部片库 ({visible.length})</div>
            <div className="tv-card-row tv-poster-grid">{shownLibrary.map(item => renderMedia(item))}</div>
            {canCollapseLibrary && (
              <button type="button" aria-label={`展开全部 ${visible.length} 部影视`} {...cardProps()} className="ps5-expand-sentinel"
                onClick={() => setExpandedLibrary(true)} />
            )}
          </div>}
          {!visible.length && !folders.length && <div className="tv-panel">{query ? "没有匹配的影视" : "媒体库中没有可播放的视频"}</div>}
        </div>}
    </>}
  </FeaturePage>;
};
