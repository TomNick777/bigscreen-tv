import { Film } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../api/tauri";
import type { MediaItem } from "../types";

const pending = new Map<string, Promise<string | null>>();
const queue: Array<() => void> = [];
let active = 0;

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

function lookup(title: string, year: string | null, episode: boolean) {
  const key = "big.poster.v1:" + JSON.stringify([title, year, episode]);
  return scheduled(key, async () => {
    try {
      const cached = JSON.parse(localStorage.getItem(key) || "null");
      if (cached && cached.expires > Date.now()) return cached.url as string | null;
    } catch { /* Storage is optional. */ }
    const url = await api.lookupMediaPoster(title, year, episode);
    try {
      localStorage.setItem(key, JSON.stringify({ url, expires: Date.now() + (url ? 30 : 1) * 86_400_000 }));
    } catch { /* A full cache must not prevent displaying the result. */ }
    return url;
  });
}

export function MediaPoster({ item, className }: { item: MediaItem; className?: string }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [poster, setPoster] = useState<string | null>(item.poster_url);
  const [failed, setFailed] = useState<string[]>([]);
  useEffect(() => {
    let disposed = false;
    if (item.poster_url && !failed.includes(item.poster_url)) { setPoster(item.poster_url); return; }
    setPoster(null);
    if (!item.poster_title || !anchor.current) return;
    const title = item.poster_title;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      void (async () => {
        const url = await lookup(title, item.poster_year, Boolean(item.series_title)).catch(() => null);
        if (disposed) return;
        if (url && !failed.includes(url)) { setPoster(url); return; }
        const frame = await scheduled("frame:" + item.id, () => api.mediaFrame(item.stream_url)).catch(() => null);
        if (!disposed && frame && !failed.includes(frame)) setPoster(frame);
      })();
    }, { rootMargin: "200px" });
    observer.observe(anchor.current);
    return () => { disposed = true; observer.disconnect(); };
  }, [item.id, item.poster_url, item.poster_title, item.poster_year, item.series_title, item.stream_url, failed]);
  return <span ref={anchor} className={className} style={{ display: "grid", placeItems: "center", width: "100%", height: "100%" }}>
    {poster ? <img loading="lazy" referrerPolicy="no-referrer" src={poster} alt="" onError={() => { setFailed(prev => [...prev, poster]); setPoster(null); }} />
      : <Film size={40} color="#94a3b8" />}
  </span>;
}
