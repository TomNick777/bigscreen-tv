import React, { useEffect, useMemo, useState } from "react";
import { ArrowLeft, Film, Folder, Play, Search } from "lucide-react";
import { api } from "../api/tauri";
import { useBackHandler, useSecondaryNav } from "../hooks/useSecondaryNav";
import { mediaKey, recordActivity } from "../utils/activity";
import type { AppConfig, MediaItem, ShareEntry } from "../types";
import { MediaPoster } from "./MediaPoster";

interface MediaViewProps {
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onBackdropChange: (url: string | null) => void;
  onNotify: (msg: string) => void;
}

const seriesKey = (item: MediaItem) => JSON.stringify([item.series_title, item.poster_year]);
const episodeOrder = new Intl.Collator("zh-CN", { numeric: true });

export const MediaView: React.FC<MediaViewProps> = ({ focusIndex, config, onFocus, onBackdropChange, onNotify }) => {
  const sources = useMemo(() => [
    ...config.media_servers.map(s => ({ ...s, kind: "server" as const })),
    ...config.network_shares
  ], [config.media_servers, config.network_shares]);
  const [sourceIndex, setSourceIndex] = useState(0);
  const source = sources[sourceIndex] || sources[0];
  const [items, setItems] = useState<MediaItem[]>([]);
  const [entries, setEntries] = useState<ShareEntry[]>([]);
  const [history, setHistory] = useState<string[]>([]);
  const [series, setSeries] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [query, setQuery] = useState("");
  const subpath = history[history.length - 1];
  const selectSource = (next: number) => {
    setSourceIndex(next); setHistory([]); setSeries(null); setQuery(""); onFocus(0); onBackdropChange(null);
  };
  useSecondaryNav(sources.length, sourceIndex, selectSource);
  useBackHandler(() => {
    if (series !== null) { setSeries(null); setQuery(""); onFocus(0); return true; }
    if (history.length > 0) { setHistory(prev => prev.slice(0, -1)); setQuery(""); onFocus(0); return true; }
    return false;
  });

  useEffect(() => {
    if (!source) return;
    let current = true;
    setLoading(true); setError(""); setItems([]); setEntries([]);
    const request = source.kind === "webdav"
      ? api.browseNetworkShare(source.id, subpath).then(data => { if (current) setEntries(data); })
      : (source.kind === "smb" ? api.fetchSmbMedia(source.id) : api.fetchMediaItems(source.id))
          .then(data => { if (current) setItems(data); });
    request.catch(e => { if (current) setError(String(e)); })
      .finally(() => { if (current) setLoading(false); });
    return () => { current = false; };
  }, [source, subpath, retry]);

  const play = async (path: string, title: string, id: string, start = 0) => {
    try {
      await api.playWithMpv(path, title, start);
      recordActivity(mediaKey(source.id, id));
    } catch (e) { onNotify(`启动 mpv 失败：${String(e)}`); }
  };
  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase();
    return items.filter(it => it.title.toLocaleLowerCase().includes(q) || it.series_title?.toLocaleLowerCase().includes(q));
  }, [items, query]);
  const seriesCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of filtered) {
      if (source?.kind !== "smb" || !item.series_title) continue;
      const key = seriesKey(item);
      counts.set(key, (counts.get(key) || 0) + 1);
    }
    return counts;
  }, [filtered, source]);
  const visible = useMemo(() => {
    if (series) return filtered.filter(it => seriesKey(it) === series)
      .sort((a, b) => episodeOrder.compare(a.stream_url, b.stream_url));
    const seen = new Set<string>();
    return filtered.filter(it => {
      const key = seriesKey(it);
      if (!seriesCounts.has(key)) return true;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
  }, [filtered, series, seriesCounts]);
  const resume = source?.kind === "server" ? filtered.filter(it => it.resume_seconds > 10).slice(0, 6) : [];
  let nextIndex = 0;
  const cardProps = () => {
    const idx = nextIndex++;
    return { "data-tv-idx": idx, className: `tv-card ${focusIndex === idx ? "focused" : ""}`, onMouseEnter: () => onFocus(idx) };
  };
  const renderMedia = (item: MediaItem, continuing = false) => {
    const count = !series && seriesCounts.get(seriesKey(item));
    const props = cardProps();
    const title = count ? item.series_title : item.title;
    return <button key={item.id} {...props}
      onMouseEnter={() => { props.onMouseEnter(); onBackdropChange(item.backdrop_url || item.poster_url); }}
      onClick={() => {
        if (count) { setSeries(seriesKey(item)); setQuery(""); onFocus(0); }
        else void play(item.stream_url, item.title, item.id, item.resume_seconds);
      }}>
      <div className={`tv-card-media ${continuing ? "" : "poster"}`}><MediaPoster item={item} landscape={continuing} /></div>
      <div className="tv-card-body"><div className="tv-card-title">{title}</div>
        <div className="tv-card-meta">{count ? `${count} 集` : continuing ? `续播至 ${Math.floor(item.resume_seconds / 60)} 分钟` :
          item.item_type.toLowerCase() === "movie" ? "电影" : item.item_type.toLowerCase() === "episode" ? "剧集" : item.item_type}</div>
      </div>
    </button>;
  };
  const back = series !== null || history.length > 0;
  const visibleEntries = entries.filter(entry => entry.name.toLowerCase().includes(query.trim().toLowerCase()));
  return <div>
    <div className="tv-page-heading">
      <div><h2 style={{ margin: 0, fontSize: 28 }}>NAS 影视库</h2>
        <p style={{ margin: "6px 0 0", color: "var(--text-secondary)" }}>播放时 空格/A 暂停 · 左右快进退 · 上下音量 · X 字幕 · Y 音轨 · Esc/B 退出</p></div>
      {source && <label style={{ display: "flex", alignItems: "center", gap: 8 }}><Search size={16} />
        <input data-tv-search="" className="tv-input" aria-label="搜索影视" placeholder="搜索影视" value={query} onChange={e => { setQuery(e.target.value); onFocus(0); }} /></label>}
    </div>
    {!source ? <div className="tv-panel"><Film /> 请前往设置添加媒体服务器或共享文件夹。</div> : <>
      <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginBottom: 22 }}>
        {sources.map((s, index) => <button type="button" key={s.kind + s.id} aria-current={s === source ? "true" : undefined} className={`tv-btn ${s === source ? "primary" : ""}`} onClick={() => selectSource(index)}>{s.name}</button>)}
      </div>
      {back && <button {...cardProps()} style={{ padding: 12, marginBottom: 12 }} onClick={() => {
        if (series) setSeries(null); else setHistory(prev => prev.slice(0, -1));
        setQuery(""); onFocus(0);
      }}><ArrowLeft size={16} />{series ? "返回影视库" : "返回上级目录"}</button>}
      {loading ? <div className="tv-panel" role="status">正在读取媒体库…</div> :
        error ? <div className="tv-panel" role="alert">{error}<button {...cardProps()} onClick={() => setRetry(n => n + 1)}>重试</button></div> :
        source.kind === "webdav" ? (visibleEntries.length ? <div className="tv-card-row">{visibleEntries.map(entry =>
          <button key={entry.full_path} {...cardProps()} onClick={() => {
            if (entry.is_dir) { setHistory(prev => [...prev, entry.full_path]); setQuery(""); onFocus(0); }
            else if (entry.stream_url) void play(entry.stream_url, entry.name, entry.full_path);
          }}><div className="tv-card-media">{entry.is_dir ? <Folder /> : <Play />}</div><div className="tv-card-body"><div className="tv-card-title">{entry.name}</div></div></button>
        )}</div> : <div className="tv-panel">{query.trim() ? "没有匹配的影视" : "此目录没有可播放的视频或子目录"}</div>) : <>
          {resume.length > 0 && <><div className="tv-section-title">继续观看</div>
            <div className="tv-card-row">{resume.map(item => renderMedia(item, true))}</div></>}
          {series && <div className="tv-section-title">{visible[0]?.series_title} · 选集</div>}
          {visible.length ? <div className="tv-card-row tv-poster-grid">{visible.map(item => renderMedia(item))}</div> :
            <div className="tv-panel">{query ? "没有匹配的影视" : "媒体库中没有可播放的视频"}</div>}
        </>}
    </>}
  </div>;
};
