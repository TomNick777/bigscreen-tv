import { AlignLeft, ArrowLeft, Film, Play, Search, Star } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api/tauri";
import { useSecondaryNav } from "../hooks/useSecondaryNav";
import type { EpisodeMetadata, MediaItem, MediaMetadata, ScrapeStatus, VideoSize, WatchProgress } from "../types";
import { withWatchProgress } from "../utils/activity";
import { episodeSeasons, mediaEpisodes, seasonLabel, seriesContinuation, type MediaSource } from "../utils/mediaLibrary";
import { MediaPoster } from "./MediaPoster";
import { ManualMediaScrape, manualScrapeFocus } from "./ManualMediaScrape";

export interface MediaSelection {
  item: MediaItem;
  series: boolean;
  episodes: MediaItem[];
  preferredEpisode?: MediaItem;
}

interface Props {
  selection: MediaSelection;
  source: MediaSource;
  watchProgress: WatchProgress;
  focusIndex: number;
  scrapeRevision: number;
  manualScrapeOpen: boolean;
  hasTmdbKey: boolean;
  onManualScrapeOpen: (open: boolean) => void;
  onFocus: (index: number) => void;
  onBack: () => void;
  onPlay: (item: MediaItem) => void;
}

function runtime(seconds: number | null | undefined) {
  if (!seconds || seconds < 60) return null;
  const minutes = Math.round(seconds / 60);
  const hours = Math.floor(minutes / 60);
  if (hours === 0) return `${minutes} 分钟`;
  const remainder = minutes % 60;
  return remainder === 0 ? `${hours} 小时` : `${hours} 小时 ${remainder} 分钟`;
}

const detailSections = {
  episodes: "剧集选集",
};
type DetailSection = keyof typeof detailSections;

const scrapeMessage: Record<ScrapeStatus, string> = {
  pending: "资料等待后台刮削",
  matched: "暂无剧情简介",
  unmatched: "TMDB 暂未匹配到资料",
  retry: "资料获取失败，后台将重试",
  needs_key: "在线刮削等待配置 TMDB",
};

function DetailImage({ src, alternatives = [], framePath, fallbackImages = [], fallback, className, eager = false }: {
  src?: string | null;
  alternatives?: (string | null | undefined)[];
  framePath?: string;
  fallbackImages?: (string | null | undefined)[];
  fallback?: React.ReactNode;
  className: string;
  eager?: boolean;
}) {
  const anchor = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState<string[]>([]);
  const [frame, setFrame] = useState<string | null>();
  const primary = [src, ...alternatives].find(url => url && !failed.includes(url));
  const loadFrame = useCallback(() => {
    if (framePath) void api.mediaFrame(framePath).then(setFrame).catch(() => setFrame(null));
  }, [framePath]);
  useWhenVisible(anchor, !primary && framePath && frame === undefined ? loadFrame : undefined);
  const image = primary || [frame, ...fallbackImages].find(url => url && !failed.includes(url));
  return <div ref={anchor} className={className}>
    {image
      ? <img key={image} src={image} alt="" loading={eager ? "eager" : "lazy"} referrerPolicy="no-referrer"
        onError={() => setFailed(previous => [...previous, image])} />
      : fallback}
  </div>;
}

function useWhenVisible(anchor: React.RefObject<HTMLElement>, load: (() => void) | undefined) {
  useEffect(() => {
    if (!anchor.current || !load) return;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      load();
    }, { rootMargin: "120px" });
    observer.observe(anchor.current);
    return () => observer.disconnect();
  }, [anchor, load]);
}

function VideoResolution({ item, source, exact = false }: {
  item: MediaItem;
  source: Props["source"];
  exact?: boolean;
}) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [probed, setProbed] = useState<VideoSize | null>();
  const path = item.stream_url;
  const webdavShareId = source.kind === "webdav" ? source.id : null;
  const load = useCallback(() => {
    void api.probeFileVideo(path, webdavShareId).then(size => setProbed(size ?? null)).catch(() => setProbed(null));
  }, [path, webdavShareId]);
  const canProbe = Boolean(path) && source.kind !== "server" && !item.video_size;
  useWhenVisible(anchor, canProbe && probed === undefined ? load : undefined);
  const size = item.video_size || probed;
  if (!size) return <span ref={anchor}>{canProbe && probed === undefined ? "读取分辨率…" : "分辨率未知"}</span>;

  const long = Math.max(size.width, size.height);
  const short = Math.min(size.width, size.height);
  const label = short >= 4320 || (long >= 7680 && short >= 3160) ? "8K"
    : short >= 2160 || (long >= 3840 && short >= 1580) ? "4K"
    : short >= 1440 || (long >= 2560 && short >= 1200) ? "1440p"
    : short >= 1080 || (long >= 1920 && short >= 790) ? "1080p"
    : short >= 720 || (long >= 1280 && short >= 530) ? "720p" : null;
  const pixels = `${size.width} × ${size.height}`;
  return <span ref={anchor} title={pixels}>{label ? exact ? `${label} · ${pixels}` : label : pixels}</span>;
}

export function MediaDetailView({
  selection, source, watchProgress, focusIndex, scrapeRevision, manualScrapeOpen, hasTmdbKey,
  onManualScrapeOpen, onFocus, onBack, onPlay,
}: Props) {
  const { item, series, preferredEpisode } = selection;
  const shareId = source.kind === "smb" ? source.id : null;
  const [info, setInfo] = useState<MediaMetadata | null>(null);
  const [detailsRevision, setDetailsRevision] = useState(0);
  const [remoteEpisodes, setRemoteEpisodes] = useState<MediaItem[]>();
  const episodes = useMemo(() => (remoteEpisodes ?? selection.episodes)
    .map(episode => withWatchProgress(episode, source.id, watchProgress)),
  [selection.episodes, remoteEpisodes, source.id, watchProgress]);
  const [episodeDetails, setEpisodeDetails] = useState<Record<string, EpisodeMetadata>>({});
  const [episodeStatus, setEpisodeStatus] = useState<ScrapeStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [season, setSeason] = useState<number | null | undefined>();
  const [section, setSection] = useState(0);
  const [expanded, setExpanded] = useState(false);
  const overviewRef = useRef<HTMLParagraphElement>(null);
  const [overviewClipped, setOverviewClipped] = useState(false);
  const initialFocusSet = useRef(false);

  useEffect(() => {
    let active = true;
    const request = source.kind === "server"
      ? api.fetchMediaDetails(source.id, series ? item.series_id || item.id : item.id, series)
      : api.fetchFileDetails(source.id, item, series).then(info => ({ info, episodes: null }));
    request.then(data => {
      if (!active) return;
      setInfo(data.info);
      if (data.episodes) setRemoteEpisodes(data.episodes);
      else if (series && source.kind === "server") setFailed(true);
    }).catch(() => { if (active && source.kind === "server") setFailed(true); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [item, series, source.id, source.kind, scrapeRevision, detailsRevision]);

  useEffect(() => {
    if (!series || source.kind !== "webdav") return;
    let active = true;
    void mediaEpisodes(source, item, selection.episodes).then(episodes => {
      if (active && episodes.length > selection.episodes.length) setRemoteEpisodes(episodes);
    }).catch(() => {});
    return () => { active = false; };
  }, [series, source, item, selection.episodes]);

  const seasons = useMemo(() => episodeSeasons(episodes), [episodes]);
  const orderedEpisodes = seasons.flatMap(([, group]) => group);
  const preferred = preferredEpisode && orderedEpisodes.find(episode => episode.id === preferredEpisode.id && episode.stream_url
    && episode.resume_seconds > 0);
  const initialEpisode = preferred ?? seriesContinuation(orderedEpisodes, source.id, watchProgress);
  const initialSeason = initialEpisode ? initialEpisode.season_number ?? null : seasons[0]?.[0];
  const selectedSeason = (season === undefined ? initialSeason : season) ?? null;
  const visibleEpisodes = seasons.find(([number]) => number === selectedSeason)?.[1] ?? seasons[0]?.[1];

  useEffect(() => {
    if (source.kind === "server" || !visibleEpisodes?.length || loading) return;
    let active = true;
    api.fetchFileEpisodes(shareId, visibleEpisodes, selectedSeason, info?.tmdb_id ?? null).then(result => {
      if (active) {
        setEpisodeDetails(previous => ({ ...previous, ...result.episodes }));
        setEpisodeStatus(result.status);
      }
    }).catch(() => {});
    return () => { active = false; };
  }, [info?.tmdb_id, loading, selectedSeason, shareId, source.kind, visibleEpisodes, scrapeRevision]);

  const sections: DetailSection[] = series ? ["episodes"] : [];
  const selectSection = (index: number) => {
    const heading = document.getElementById(`media-detail-${sections[index]}`);
    heading?.focus({ preventScroll: true });
    heading?.scrollIntoView({ block: "start" });
    setSection(index);
    onFocus(10 + index);
  };
  useSecondaryNav(sections.length, section, selectSection);

  const focus = (index: number, className: string) => ({
    "data-tv-idx": index,
    className: `${className}${focusIndex === index ? " focused" : ""}`,
    onMouseEnter: () => onFocus(index),
    onFocus: () => onFocus(index),
  });
  const headingProps = (id: DetailSection) => {
    const index = 10 + sections.indexOf(id);
    return {
      "data-tv-idx": index,
      id: `media-detail-${id}`,
      tabIndex: -1,
      className: `media-detail-heading${focusIndex === index ? " focused" : ""}`,
    };
  };
  const title = info?.title || (series ? item.series_title || item.title : item.title);
  const overview = info?.overview || (!series || !item.series_title ? item.overview : null);
  const genres = info?.genres ?? [];
  const year = info?.year || item.poster_year;
  const duration = runtime(info?.duration_seconds || (!series ? item.duration_seconds : null));
  const rating = info?.rating && info.rating > 0 ? info.rating.toFixed(1) : null;
  const localArtwork = (url?: string | null) => source.kind === "smb"
    && url && /^(asset:|https?:\/\/asset\.localhost\/)/i.test(url) ? url : null;
  const poster = { ...item, poster_url: localArtwork(item.poster_url) || info?.poster_url || item.poster_url };
  const backdrop = localArtwork(item.backdrop_url) || info?.backdrop_url || item.backdrop_url;
  const playableEpisodes = visibleEpisodes?.filter(episode => episode.stream_url);
  const next = series
    ? playableEpisodes?.find(episode => episode.id === initialEpisode?.id)
      ?? playableEpisodes?.find(episode => !episode.played) ?? playableEpisodes?.[0]
    : withWatchProgress(item, source.id, watchProgress);
  const canPlay = Boolean(next?.stream_url);
  const watched = series
    ? !loading && !failed && orderedEpisodes.some(episode => episode.stream_url)
      && orderedEpisodes.every(episode => !episode.stream_url || episode.played)
    : next?.played;

  useEffect(() => {
    if (initialFocusSet.current || (!canPlay && loading)) return;
    initialFocusSet.current = true;
    if (canPlay && focusIndex === 0) onFocus(1);
  }, [canPlay, loading, focusIndex, onFocus]);

  useEffect(() => {
    const paragraph = overviewRef.current;
    if (!overview || !paragraph || expanded) return;
    const measure = () => setOverviewClipped(paragraph.scrollHeight > paragraph.clientHeight + 1);
    const observer = new ResizeObserver(measure);
    observer.observe(paragraph);
    measure();
    return () => observer.disconnect();
  }, [overview, expanded]);

  const play = (episode: MediaItem) => {
    const name = episodeDetails[episode.id]?.title || episode.episode_title || episode.title;
    onPlay(series ? { ...episode, title: `${title} · ${name}` } : { ...episode, title });
  };
  const statusMessage = (status: ScrapeStatus) =>
    status === "retry" && source.kind === "webdav" ? "资料暂时无法获取" : scrapeMessage[status];
  const closeManualScrape = () => {
    onManualScrapeOpen(false);
    onFocus(manualScrapeFocus);
  };

  return <article className="media-detail" aria-labelledby="media-detail-title">
    <DetailImage className="media-detail-backdrop" src={backdrop} eager fallback={
      <div className="media-detail-poster" key={poster.poster_url}>
        <MediaPoster item={poster} eager />
      </div>
    } />
    <header className="media-detail-hero">
      <div className="media-detail-intro">
        <div className="ps5-detail-badges">
          {rating && <span className="ps5-badge ps5-badge-star"><Star size={12} fill="currentColor" aria-hidden="true" /> {rating}</span>}
          {year && <span className="ps5-badge">{year}</span>}
          {duration && <span className="ps5-badge">{duration}</span>}
          {!series && <span className="ps5-badge"><VideoResolution key={item.stream_url} item={item} source={source} exact /></span>}
          <span className="ps5-badge">{series ? (episodes.length > 0 ? `剧集 · ${episodes.length} 集` : "剧集") : "电影"}</span>
          {watched && <span className="ps5-badge">已看完</span>}
          {genres.length > 0 && <span className="ps5-badge">{genres.slice(0, 3).join(" · ")}</span>}
        </div>
        <h2 id="media-detail-title">{title}</h2>
        {overview && <p id="media-detail-overview" ref={overviewRef}
          className={`media-detail-overview${!expanded ? " is-collapsed" : ""}`}>{overview}</p>}
        {!overview && <p className="media-detail-overview muted" role="status">{loading ? "正在读取影视资料…"
          : info?.scrape_status ? statusMessage(info.scrape_status) : "暂无剧情简介"}</p>}
        <div className="media-detail-actions">
          <button type="button" {...focus(1, "media-detail-button media-detail-play")} disabled={!canPlay} onClick={() => { if (next) play(next); }}>
            <Play size={22} fill="currentColor" aria-hidden="true" /> {next && next.resume_seconds > 0 ? "继续播放" : next?.played ? "重播" : series && next?.episode_number != null ? `播放第 ${next.episode_number} 集` : "播放"}
          </button>
          {overview && (overviewClipped || expanded) &&
            <button type="button" {...focus(2, "media-detail-button")} aria-expanded={expanded} aria-controls="media-detail-overview"
              onClick={() => setExpanded(value => !value)}><AlignLeft size={18} aria-hidden="true" /> {expanded ? "收起简介" : "完整简介"}</button>}
          {source.kind !== "server" && (
            <button type="button" {...focus(manualScrapeFocus, "media-detail-button")}
              aria-expanded={manualScrapeOpen} aria-controls="media-manual-scrape"
              onClick={() => onManualScrapeOpen(!manualScrapeOpen)}>
              <Search size={18} aria-hidden="true" /> 手动匹配
            </button>
          )}
          <button type="button" {...focus(0, "media-detail-button")} onClick={onBack}>
            <ArrowLeft size={18} aria-hidden="true" /> 返回片库
          </button>
        </div>
        {source.kind !== "server" && manualScrapeOpen && (
          <ManualMediaScrape item={item} series={series} sourceId={source.id} hasKey={hasTmdbKey}
            focus={focus} onFocus={onFocus} onClose={closeManualScrape}
            onMatched={selected => {
              if (selected.tmdb_id !== info?.tmdb_id) {
                setEpisodeDetails({});
                setEpisodeStatus(null);
              }
              setInfo(selected);
              setDetailsRevision(value => value + 1);
              closeManualScrape();
            }} />
        )}
      </div>
    </header>
    <div className="media-detail-body">
      {series && <section className="media-detail-section" aria-labelledby="media-detail-episodes">
        <div className="ps5-ep-header">
          <h3 {...headingProps("episodes")}>{detailSections.episodes}</h3>
          {seasons.length > 0 &&
            <nav className="feature-nav media-detail-seasons" aria-label="剧集季数">
              {seasons.map(([number, group], index) => <button type="button" key={number ?? "ungrouped"} {...focus(100 + index, "")}
                aria-current={visibleEpisodes === group ? "true" : undefined}
                onClick={() => {
                  if (visibleEpisodes !== group) setEpisodeStatus(null);
                  setSeason(number);
                  onFocus(100 + index);
                }}>{seasonLabel(number)}</button>)}
            </nav>}
        </div>
        {failed && <p role="status" className="media-detail-empty">暂时无法读取服务器上的完整剧集。</p>}
        {episodeStatus && episodeStatus !== "matched" &&
          <p role="status" className="media-detail-empty">本季 · {statusMessage(episodeStatus)}</p>}
        {visibleEpisodes?.length ? <div className="media-episode-row" data-tv-horizontal-row="" key={selectedSeason ?? "ungrouped"}>
          {visibleEpisodes.map((episode, index) => {
            const details = episodeDetails[episode.id];
            const name = details?.title || episode.episode_title || episode.title;
            const number = episode.episode_number == null ? null : `第 ${episode.episode_number} 集`;
            const time = runtime(details?.duration_seconds || episode.duration_seconds);
            const summary = details?.overview || episode.overview;
            const watchStatus = episode.played ? "已看" : episode.resume_seconds > 0 ? "可续播" : null;
            return <button type="button" key={episode.id} {...focus(1000 + index, "tv-card media-episode")}
              disabled={!episode.stream_url} onClick={() => play(episode)}>
              <div className="ps5-ep-art-wrap">
                <DetailImage className="media-episode-art" src={episode.thumbnail_url} alternatives={[details?.thumbnail_url]}
                  framePath={source.kind === "smb" ? episode.stream_url : undefined}
                  fallbackImages={[episode.backdrop_url, backdrop, poster.poster_url]} fallback={<Film size={30} />} />
                {number && <span className="ps5-ep-badge">{number}</span>}
                {episode.resume_seconds > 0 && (
                  <div className="ps5-ep-progress">
                    <div style={{ width: `${Math.min(96, Math.max(8, ((episode.resume_seconds) / Math.max(1, details?.duration_seconds || episode.duration_seconds || 2700)) * 100))}%` }} />
                  </div>
                )}
              </div>
              <div className="media-episode-copy">
                <small>{[number, time, watchStatus].filter(Boolean).join(" · ")}
                  {(number || time || watchStatus) && " · "}
                  <VideoResolution key={`${episode.stream_url}:${episode.updated_at}`} item={episode} source={source} />
                </small>
                <span className="media-episode-title">{name}</span>
                {summary && <p>{summary}</p>}
              </div>
            </button>;
          })}
        </div> : <p role="status" className="media-detail-empty">{loading ? "正在加载剧集…" : "暂无可播放的剧集"}</p>}
      </section>}
    </div>
  </article>;
}
