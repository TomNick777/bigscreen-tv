import { api } from "../api/tauri";
import type { AppConfig, MediaItem, ShareEntry, WatchProgress } from "../types";
import { mediaKey, withWatchProgress } from "./activity";

export type MediaSource = { id: string; kind: "server" | "smb" | "webdav"; path?: string };

export function mediaSources(config: Pick<AppConfig, "media_servers" | "network_shares">) {
  return [
    ...config.media_servers.map(source => ({ ...source, kind: "server" as const })),
    ...config.network_shares,
  ];
}

export const isSeries = (item: MediaItem) => ["series", "show"].includes(item.item_type.toLowerCase());
export const isEpisode = (item: MediaItem) => item.item_type.toLowerCase() === "episode";
export const seriesKey = (item: MediaItem) => isSeries(item) || item.series_title
  ? item.series_id || (isSeries(item) ? item.id : JSON.stringify([item.series_title, item.poster_year]))
  : null;

const releaseTagPattern = /[ ._-]+(?:4320p|2160p|1440p|1080p|1080i|720p|480p|4k|uhd|bluray|blu-ray|web-dl|webrip|remux|hdr10|dv|hevc|x265|x264|h265|h264)\b.*/i;
const bracketYearPattern = /[\[(（]\s*((?:19|20)\d\d)\s*[\])）]/g;
const standaloneYearPattern = /(?:[\s._-]+)((?:19|20)\d\d)(?:[\s._-]|$)/g;
const episodePattern = /(?:S(\d{1,3})[ ._-]*E(\d{1,4})|第\s*(\d{1,4})\s*[集话話])/i;

function parseTitleYear(raw: string): { title: string; year: string | null } {
  const bracketMatches = [...raw.matchAll(bracketYearPattern)].filter(m => (m.index ?? 0) > 0);
  const standaloneMatches = [...raw.matchAll(standaloneYearPattern)].filter(m => (m.index ?? 0) > 0);
  const chosen = bracketMatches[bracketMatches.length - 1]
    ?? standaloneMatches[standaloneMatches.length - 1];
  const sliced = chosen?.index !== undefined ? raw.slice(0, chosen.index) : raw;
  const cleaned = sliced
    .replace(releaseTagPattern, "")
    .replace(/\./g, " ")
    .replace(/^[\s\-_]+|[\s\-_]+$/g, "");
  if (!cleaned) {
    return { title: raw.replace(/\./g, " ").replace(/^[\s\-_]+|[\s\-_]+$/g, ""), year: null };
  }
  return { title: cleaned, year: chosen?.[1] ?? null };
}

export function webdavVideo(entry: ShareEntry): MediaItem {
  const stem = entry.name.replace(/\.[^.]+$/, "");
  const ep = episodePattern.exec(stem);
  const isEp = Boolean(ep);
  const rawBase = ep ? stem.slice(0, ep.index) : stem;
  const { title, year } = parseTitleYear(rawBase || stem);
  const seasonNum = ep ? (ep[1] ? Number(ep[1]) : 1) : null;
  const episodeNum = ep ? Number(ep[2] || ep[3]) : null;
  const epSuffix = ep ? stem.slice(ep.index + ep[0].length) : "";
  const cleanedEpTitle = epSuffix
    .replace(releaseTagPattern, "")
    .replace(/\./g, " ")
    .replace(/^[\s\-_[\]]+|[\s\-_[\]]+$/g, "");
  return {
    id: entry.full_path,
    title: isEp ? stem : title,
    stream_url: entry.stream_url || "",
    item_type: isEp ? "Episode" : "Movie",
    overview: null,
    poster_url: null,
    backdrop_url: null,
    resume_seconds: 0,
    updated_at: 0,
    series_title: isEp ? title : null,
    poster_title: title,
    poster_year: year,
    season_number: seasonNum,
    episode_number: episodeNum,
    episode_title: isEp ? (cleanedEpTitle || (episodeNum != null ? `第 ${episodeNum} 集` : stem)) : null,
  };
}

const catalogOrder = new Intl.Collator("zh-CN", { numeric: true });
const seasonOrder = (season: number | null) => season === null ? Infinity : season === 0 ? Number.MAX_SAFE_INTEGER : season;
export const seasonLabel = (season: number | null) => season === null ? "未分季" : season === 0 ? "特别篇" : `第 ${season} 季`;

export function episodeSeasons(episodes: MediaItem[]) {
  const groups = new Map<number | null, MediaItem[]>();
  for (const episode of episodes) {
    const season = episode.season_number ?? null;
    const group = groups.get(season) ?? [];
    group.push(episode);
    groups.set(season, group);
  }
  for (const group of groups.values()) {
    group.sort((a, b) => (a.episode_number ?? Infinity) - (b.episode_number ?? Infinity)
      || catalogOrder.compare(a.episode_title || a.title, b.episode_title || b.title));
  }
  return [...groups.entries()].sort(([a], [b]) => seasonOrder(a) - seasonOrder(b));
}

// The last episode touched determines where to pick up a series.
export function seriesContinuation(ordered: MediaItem[], sourceId: string, progress: WatchProgress) {
  let latest = -1;
  let time = -1;
  ordered.forEach((episode, index) => {
    if (!episode.stream_url || (!episode.played && episode.resume_seconds <= 0)) return;
    const updated = progress[mediaKey(sourceId, episode.id)]?.updated_at ?? 0;
    if (updated >= time) {
      latest = index;
      time = updated;
    }
  });
  if (latest < 0) return undefined;
  if (ordered[latest].resume_seconds > 0) return ordered[latest];
  return ordered.slice(latest + 1).find(episode => episode.stream_url && (!episode.played || episode.resume_seconds > 0));
}

async function mediaDirectory(source: MediaSource, directory?: string) {
  if (source.kind === "smb") return api.fetchSmbMedia(source.id);
  return (await api.browseNetworkShare(source.id, directory))
    .filter(entry => !entry.is_dir && entry.stream_url).map(webdavVideo);
}

function webdavDirectory(itemId: string) {
  return new URL(".", itemId).href;
}

const seasonDirectory = /^(?:(?:season|s)[ ._-]*\d{1,3}|第\s*(?:\d{1,3}|[零〇一二三四五六七八九十两兩]+)\s*季|specials?|特别篇|特別篇|番外)$/i;

function webdavSeasonParent(source: MediaSource, directory: string) {
  if (!source.path) return;
  try {
    const url = new URL(directory);
    const root = new URL(source.path);
    const parent = new URL("..", url);
    const name = decodeURIComponent(url.pathname.replace(/\/$/, "").split("/").pop() ?? "");
    if (url.origin === root.origin && parent.pathname.startsWith(root.pathname.replace(/\/?$/, "/"))
      && seasonDirectory.test(name)) return parent.href;
  } catch {
    return undefined;
  }
}

export async function mediaEpisodes(source: MediaSource, item: MediaItem, directoryItems?: MediaItem[]) {
  if (!isEpisode(item)) return [];
  if (source.kind === "server") {
    if (!item.series_id) return [];
    return (await api.fetchMediaDetails(source.id, item.series_id, true)).episodes ?? [];
  }
  const key = seriesKey(item);
  if (!key) return [];
  const directory = source.kind === "webdav" ? webdavDirectory(item.id) : undefined;
  let items = directoryItems ?? await mediaDirectory(source, directory);
  const parent = directory && webdavSeasonParent(source, directory);
  if (directory && parent) {
    const folders = await api.browseNetworkShare(source.id, parent).catch(() => []);
    const matching = folders.filter(entry => entry.is_dir && seasonDirectory.test(entry.name)
      && entry.full_path.replace(/\/?$/, "/") !== directory);
    const seasons = await Promise.all(matching.map(entry => mediaDirectory(source, entry.full_path).catch(() => [])));
    items = [...items, ...seasons.flat()];
  }
  return items.filter(episode => isEpisode(episode) && seriesKey(episode) === key);
}

export async function loadContinueWatching(sources: MediaSource[], progress: WatchProgress, signal: AbortSignal) {
  const sourceById = new Map(sources.map(source => [source.id, source]));
  const history = Object.entries(progress)
    .filter(([, entry]) => entry.seconds > 0 || (entry.played && entry.is_episode !== false))
    .sort(([, a], [, b]) => b.updated_at - a.updated_at);
  const directories = new Map<string, Promise<MediaItem[]>>();
  const cards: { source: string; item: MediaItem }[] = [];
  const seenSeries = new Set<string>();
  const loadItem = async (key: string) => {
    const [type, sourceId, id] = JSON.parse(key) as [string, string, string];
    const source = sourceById.get(sourceId);
    if (type !== "media" || !source || typeof id !== "string") return;
    if (source.kind === "server") {
      const { item } = await api.fetchMediaDetails(sourceId, id, false);
      if (item) return { source, item, siblings: undefined, directory: undefined };
      return;
    }
    const directory = source.kind === "webdav" ? webdavDirectory(id) : undefined;
    const directoryKey = JSON.stringify([sourceId, directory]);
    let request = directories.get(directoryKey);
    if (!request) {
      request = mediaDirectory(source, directory);
      directories.set(directoryKey, request);
    }
    const siblings = await request;
    const item = siblings.find(entry => entry.id === id);
    if (item) return { source, item, siblings, directory };
  };
  for (let index = 0; index < history.length && cards.length < 6 && !signal.aborted; index += 6) {
    const batch = await Promise.allSettled(history.slice(index, index + 6).map(([key]) => loadItem(key)));
    if (signal.aborted) break;
    const candidates = await Promise.all(batch.map(async result => {
      if (result.status !== "fulfilled" || !result.value) return;
      const { source, item, siblings, directory } = result.value;
      const series = isEpisode(item) ? seriesKey(item) : null;
      if (!series) {
        const saved = withWatchProgress(item, source.id, progress);
        if (saved.stream_url && saved.resume_seconds > 0) return { source: source.id, item: saved };
        return;
      }
      const scope = directory && (webdavSeasonParent(source, directory) ?? directory);
      const group = JSON.stringify([source.id, scope, series]);
      if (seenSeries.has(group)) return;
      seenSeries.add(group);
      const episodes = await mediaEpisodes(source, item, siblings).catch(() => []);
      const ordered = episodeSeasons([item, ...episodes.filter(episode => episode.id !== item.id)])
        .flatMap(([, season]) => season.map(episode => withWatchProgress(episode, source.id, progress)));
      const next = seriesContinuation(ordered, source.id, progress);
      if (next) return { source: source.id, item: next };
    }));
    for (const candidate of candidates) if (candidate) cards.push(candidate);
  }
  return cards.slice(0, 6);
}
