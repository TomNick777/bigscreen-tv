import { MediaPoster } from "./MediaPoster";
import { useEffect, useMemo, useState } from "react";
import { Film, Gamepad2, Tv } from "lucide-react";
import { api, type BiliVideo } from "../api/tauri";
import type { AppConfig, GameEntry, MediaItem } from "../types";
import { gameKey, mediaKey, readActivity, recordActivity, streamKey } from "../utils/activity";

interface Props {
  focusIndex: number;
  games: GameEntry[];
  config: AppConfig;
  onFocus: (index: number) => void;
  onNotify: (message: string) => void;
  onLaunchGame: (game: GameEntry) => void;
  onPlayMedia: (sourceId: string, item: MediaItem) => void;
  onBackdropChange: (url: string | null) => void;
}

interface Card {
  key: string;
  title: string;
  label: string;
  cover: string | null;
  item?: MediaItem;
  series?: string;
  lastPlayed?: number;
  open: () => void;
}

function latestPerSeries(cards: Card[]) {
  const seen = new Set<string>();
  return cards.filter(card => {
    if (!card.series) return true;
    if (seen.has(card.series)) return false;
    seen.add(card.series);
    return true;
  });
}

export function HomeView({ focusIndex, games, config, onFocus, onNotify, onLaunchGame, onPlayMedia, onBackdropChange }: Props) {
  const [activity, setActivity] = useState(readActivity);
  const [videos, setVideos] = useState<BiliVideo[]>([]);
  const [feedStatus, setFeedStatus] = useState("正在加载关注动态…");
  const [media, setMedia] = useState<{ source: string; item: MediaItem }[]>([]);
  const [mediaStatus, setMediaStatus] = useState("正在读取影视库…");
  useEffect(() => {
    const refresh = () => setActivity(readActivity());
    window.addEventListener("big-activity", refresh);
    return () => window.removeEventListener("big-activity", refresh);
  }, []);
  useEffect(() => {
    let active = true;
    api.biliFeed("following", 1, "").then(result => {
      if (!active) return;
      setVideos([...result.videos].sort((a, b) => b.publishedAt - a.publishedAt));
      setFeedStatus(result.needsLogin ? "请在哔哩哔哩页登录后查看关注动态" : "暂无关注更新");
    }).catch(() => { if (active) setFeedStatus("关注动态暂时无法加载"); });
    return () => { active = false; };
  }, []);
  useEffect(() => {
    let active = true;
    setMedia([]);
    const sources = [
      ...config.media_servers.map(s => ({ id: s.id, load: () => api.fetchMediaItems(s.id) })),
      ...config.network_shares.filter(s => s.kind === "smb").map(s => ({ id: s.id, load: () => api.fetchSmbMedia(s.id) })),
    ];
    let pending = sources.length;
    const failed: string[] = [];
    setMediaStatus(pending ? "正在读取影视库…" : "暂无影视来源");
    for (const source of sources) {
      source.load().then(items => {
        if (active) setMedia(previous => [...previous, ...items.map(item => ({ source: source.id, item }))]);
      }).catch(() => failed.push(source.id)).finally(() => {
        if (--pending === 0 && active) setMediaStatus(failed.length ? "部分影视来源暂时无法读取" : "暂无影视更新");
      });
    }
    return () => { active = false; };
  }, [config.media_servers, config.network_shares]);

  const gameCards: Card[] = games.map(g => ({
    key: gameKey(g.id), title: g.name, cover: g.cover_url, label: "本机游戏", lastPlayed: (g.last_played_at ?? 0) * 1000, open: () => onLaunchGame(g),
  }));
  for (const host of config.streaming_hosts) {
    for (const app of host.apps.filter(name => name.toLowerCase() !== "desktop")) {
      const key = streamKey(host.id, app);
      gameCards.push({ key, title: app, cover: null, label: host.name + " · 串流",
        open: () => api.launchMoonlightStream(host.moonlight_host || host.ip, app)
          .then(() => recordActivity(key)).catch(e => onNotify(String(e))) });
    }
  }
  const mediaCards = useMemo<Card[]>(() => [...media].sort((a, b) => b.item.updated_at - a.item.updated_at).map(({ source, item }) => {
    const key = mediaKey(source, item.id);
    return { key, item, series: item.series_title ? JSON.stringify([source, item.series_title, item.poster_year]) : undefined, title: item.title, cover: item.poster_url, label: item.item_type.toLowerCase() === "episode" ? "剧集" : "影视",
      open: () => onPlayMedia(source, item) };
  }), [media, onPlayMedia]);
  const latestMedia = useMemo(() => latestPerSeries(mediaCards), [mediaCards]);
  const lastUsed = (card: Card) => Math.max(activity[card.key] ?? 0, card.lastPlayed ?? 0);
  const recent = [
    gameCards,
    mediaCards.filter(card => card.item?.item_type.toLowerCase() !== "episode"),
    mediaCards.filter(card => card.item?.item_type.toLowerCase() === "episode"),
  ].flatMap(category => category.filter(card => lastUsed(card) > 0)
    .sort((a, b) => lastUsed(b) - lastUsed(a)).slice(0, 1))
    .sort((a, b) => lastUsed(b) - lastUsed(a));
  const following: Card[] = videos.map(v => ({ key: v.bvid, title: v.title, cover: v.pic.replace(/^http:/, "https:"),
    label: v.owner.name, open: () => api.openBilibili(v.bvid).catch(e => onNotify(String(e))) }));
  const rows = [
    { title: "最近玩过和看过", cards: recent, empty: "启动游戏或播放影视后，会在这里显示。", icon: Gamepad2 },
    { title: "B站正在关注", cards: following, empty: feedStatus, icon: Tv },
    { title: "最新更新的影视", cards: latestMedia, empty: mediaStatus, icon: Film },
    { title: "游戏", cards: gameCards, empty: "暂无本机或串流游戏", icon: Gamepad2 },
  ];
  let index = 0;
  return <div className="home-shelves">{rows.map(row => <section key={row.title}>
    <h2 className="tv-section-title">{row.title}</h2>
    {row.cards.length ? <div className="home-shelf">{row.cards.map(card => {
      const idx = index++;
      return <button key={card.key} data-tv-idx={idx} className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
        onMouseEnter={() => { onFocus(idx); onBackdropChange(card.item?.backdrop_url || card.cover); }} onClick={card.open}>
        <div className="tv-card-media">{card.item ? <MediaPoster item={card.item} landscape /> : card.cover ? <img loading="lazy" src={card.cover} referrerPolicy="no-referrer" alt="" /> : <row.icon size={38} />}</div>
        <div className="tv-card-body"><div className="tv-card-title">{card.title}</div><div className="tv-card-meta">{card.label}</div></div>
      </button>;
    })}</div> : <p className="home-empty">{row.empty}</p>}
  </section>)}</div>;
}
