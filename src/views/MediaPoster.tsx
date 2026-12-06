import { Film } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../api/tauri";
import type { MediaItem } from "../types";

const pending = new Map<string, Promise<string | null>>();
const queue: Array<() => void> = [];
const cachePrefix = "big.poster.v2:";
let active = 0;
let cacheRevision = 0;

export function clearPosterCache() {
  cacheRevision++;
  try {
    for (let index = localStorage.length - 1; index >= 0; index--) {
      const key = localStorage.key(index);
      if (key?.startsWith(cachePrefix)) localStorage.removeItem(key);
    }
  } catch { /* Storage is optional. */ }
}

function scheduled(key: string, load: () => Promise<string | null>) {
  const existing = pending.get(key);
  if (existing) return existing;
  const request = (async () => {
    if (active >= 2) await new Promise<void>(resolve => queue.push(resolve));
    else active++;
    try { return await load(); }
    finally {
      const next = queue.shift();
      if (next) next();
      else active--;
      pending.delete(key);
    }
  })();
  pending.set(key, request);
  return request;
}

function lookup(title: string, year: string | null, episode: boolean, excludedUrls: string[]) {
  const key = cachePrefix + JSON.stringify([title, year, episode]);
  const revision = cacheRevision;
  return scheduled(`${revision}:${key}:${JSON.stringify(excludedUrls)}`, async () => {
    try {
      const cached = JSON.parse(localStorage.getItem(key) || "null");
      if (revision === cacheRevision && cached && cached.expires > Date.now() && !excludedUrls.includes(cached.url)) {
        return cached.url as string | null;
      }
    } catch { /* Storage is optional. */ }
    const url = await api.lookupMediaPoster(title, year, episode, excludedUrls);
    try {
      if (revision === cacheRevision && (url || excludedUrls.length === 0)) {
        localStorage.setItem(key, JSON.stringify({ url, expires: Date.now() + (url ? 30 : 1) * 86_400_000 }));
      }
    } catch { /* A full cache must not prevent displaying the result. */ }
    return url;
  });
}

export function MediaPoster({
  item,
  landscape = false,
  eager = false,
  skipOnlineLookup = false,
}: {
  item: MediaItem;
  landscape?: boolean;
  eager?: boolean;
  skipOnlineLookup?: boolean;
}) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [poster, setPoster] = useState<string | null>((landscape && item.backdrop_url) || item.poster_url);
  const [failed, setFailed] = useState<string[]>([]);

  useEffect(() => {
    setFailed([]);
  }, [item.id]);

  useEffect(() => {
    let disposed = false;
    const sourceImage = (landscape ? [item.backdrop_url, item.poster_url] : [item.poster_url])
      .find(url => url && !failed.includes(url));
    if (sourceImage) { setPoster(sourceImage); return; }
    setPoster(null);
    if (!item.poster_title || !anchor.current) return;
    const title = item.poster_title;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      void (async () => {
        if (!skipOnlineLookup) {
          const episode = ["episode", "series", "show"].includes(item.item_type.toLowerCase());
          const excluded = failed.filter(url => url !== item.poster_url && url !== item.backdrop_url && url.startsWith("https://"));
          const url = await lookup(title, item.poster_year, episode, excluded).catch(() => null);
          if (disposed) return;
          if (url && !failed.includes(url)) { setPoster(url); return; }
        }
        if (/^https?:\/\//i.test(item.stream_url)) return;
        const frame = await scheduled("frame:" + item.id, () => api.mediaFrame(item.stream_url)).catch(() => null);
        if (!disposed && frame && !failed.includes(frame)) setPoster(frame);
      })();
    }, { rootMargin: "200px" });
    observer.observe(anchor.current);
    return () => { disposed = true; observer.disconnect(); };
  }, [item.id, item.poster_url, item.backdrop_url, item.poster_title, item.poster_year, item.item_type, item.stream_url, landscape, failed, skipOnlineLookup]);
  return <span ref={anchor} className="media-artwork">
    {poster ? <img loading={eager ? "eager" : "lazy"} decoding="async" referrerPolicy="no-referrer" src={poster} alt="" onError={() => { setFailed(prev => [...prev, poster]); setPoster(null); }} />
      : <Film size={40} color="#94a3b8" />}
  </span>;
}
