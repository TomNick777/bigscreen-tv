import type { MediaItem, WatchProgress } from "../types";

const storageKey = "big.activity.v1";
export const mediaKey = (source: string, id: string) => JSON.stringify(["media", source, id]);
export const streamKey = (host: string, app: string) => JSON.stringify(["stream", host, app]);
export const gameKey = (id: string) => JSON.stringify(["game", id]);

export function withWatchProgress(item: MediaItem, sourceId: string, progress: WatchProgress) {
  const saved = progress[mediaKey(sourceId, item.id)];
  return saved ? { ...item, resume_seconds: saved.seconds, played: saved.played } : item;
}

export function readActivity(): Record<string, number> {
  try {
    const data = JSON.parse(localStorage.getItem(storageKey) || "{}");
    return Object.fromEntries(Object.entries(data).filter(([, time]) => typeof time === "number" && Number.isFinite(time))) as Record<string, number>;
  } catch { return {}; }
}

export function recordActivity(key: string) {
  const activity = readActivity();
  activity[key] = Date.now();
  try { localStorage.setItem(storageKey, JSON.stringify(activity)); } catch { return; }
  window.dispatchEvent(new Event("big-activity"));
}
