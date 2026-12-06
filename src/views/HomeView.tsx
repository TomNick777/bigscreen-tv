import { MediaPoster } from "./MediaPoster";
import { useEffect, useMemo, useState } from "react";
import { Film, Gamepad2, Play, Tv, Wifi } from "lucide-react";
import { api, type BiliVideo } from "../api/tauri";
import type { AppConfig, GameEntry, MediaItem, WatchProgress } from "../types";
import { gameKey, mediaKey, readActivity, streamKey } from "../utils/activity";
import { isEpisode, loadContinueWatching, mediaSources } from "../utils/mediaLibrary";
import type { StreamTarget, useStreaming } from "../hooks/useStreaming";

interface Props {
  focusIndex: number;
  games: GameEntry[];
  config: AppConfig;
  watchProgress: WatchProgress;
  streaming: ReturnType<typeof useStreaming>;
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

export function HomeView({
  focusIndex,
  games,
  config,
  watchProgress,
  streaming,
  onFocus,
  onNotify,
  onLaunchGame,
  onPlayMedia,
  onBackdropChange,
}: Props) {
  const [activity, setActivity] = useState(readActivity);
  const [videos, setVideos] = useState<BiliVideo[]>([]);
  const [feedStatus, setFeedStatus] = useState("正在加载关注动态…");
  const [media, setMedia] = useState<{ source: string; item: MediaItem }[]>([]);
  const [continuing, setContinuing] = useState<{ source: string; item: MediaItem }[]>([]);
  const [mediaStatus, setMediaStatus] = useState("正在读取影视库…");
  const { media_servers, network_shares, streaming_hosts } = config;
  const { peers, discovered, recent: recentStream, start: startStream } = streaming;

  useEffect(() => {
    const refresh = () => setActivity(readActivity());
    window.addEventListener("big-activity", refresh);
    return () => window.removeEventListener("big-activity", refresh);
  }, []);

  useEffect(() => {
    const request = new AbortController();
    void loadContinueWatching(mediaSources({ media_servers, network_shares }), watchProgress, request.signal)
      .then(items => { if (!request.signal.aborted) setContinuing(items); })
      .catch(() => { if (!request.signal.aborted) setContinuing([]); });
    return () => request.abort();
  }, [media_servers, network_shares, watchProgress]);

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
    const sources = [
      ...media_servers.map(s => ({ id: s.id, load: () => api.fetchMediaItems(s.id) })),
      ...network_shares.filter(s => s.kind === "smb").map(s => ({ id: s.id, load: () => api.fetchSmbMedia(s.id) })),
    ];
    if (!sources.length) {
      setMedia([]);
      setMediaStatus("暂无影视来源");
      return;
    }
    setMediaStatus("正在读取影视库…");
    void Promise.allSettled(
      sources.map(async (source) => ({
        id: source.id,
        items: await source.load(),
      }))
    ).then((results) => {
      if (!active) return;
      const combined: { source: string; item: MediaItem }[] = [];
      let failedCount = 0;
      for (const result of results) {
        if (result.status === "fulfilled") {
          for (const item of result.value.items) {
            combined.push({ source: result.value.id, item });
          }
        } else {
          failedCount++;
        }
      }
      setMedia(combined);
      setMediaStatus(failedCount > 0 ? "部分影视来源暂时无法读取" : "暂无影视更新");
    });
    return () => { active = false; };
  }, [media_servers, network_shares]);

  const gameCards = useMemo<Card[]>(() => {
    const cards: Card[] = games.map(g => ({
      key: gameKey(g.id),
      title: g.name,
      cover: g.cover_url,
      label: "本机游戏",
      lastPlayed: (g.last_played_at ?? 0) * 1000,
      open: () => onLaunchGame(g),
    }));
    for (const host of streaming_hosts) {
      for (const app of host.apps.filter(name => name.toLowerCase() !== "desktop")) {
        const key = streamKey(host.id, app);
        cards.push({
          key,
          title: app,
          cover: null,
          label: `${host.name} · 串流`,
          open: () => void startStream({ kind: "compatible", host }, app),
        });
      }
    }
    return cards;
  }, [games, streaming_hosts, onLaunchGame, startStream]);

  const mediaCards = useMemo<Card[]>(
    () =>
      [...media]
        .sort((a, b) => b.item.updated_at - a.item.updated_at)
        .map(({ source, item }) => ({
          key: mediaKey(source, item.id),
          item,
          series: item.series_title ? JSON.stringify([source, item.series_title, item.poster_year]) : undefined,
          title: item.title,
          cover: item.poster_url,
          label: item.item_type.toLowerCase() === "episode" ? "剧集" : "影视",
          open: () => onPlayMedia(source, item),
        })),
    [media, onPlayMedia]
  );

  const latestMedia = useMemo(() => latestPerSeries(mediaCards), [mediaCards]);

  const recent = useMemo(() => {
    const lastUsed = (card: Card) => Math.max(activity[card.key] ?? 0, card.lastPlayed ?? 0);
    return [
      gameCards,
      mediaCards.filter(card => card.item?.item_type.toLowerCase() !== "episode"),
      mediaCards.filter(card => card.item?.item_type.toLowerCase() === "episode"),
    ]
      .flatMap(category =>
        category
          .filter(card => lastUsed(card) > 0)
          .sort((a, b) => lastUsed(b) - lastUsed(a))
          .slice(0, 1)
      )
      .sort((a, b) => lastUsed(b) - lastUsed(a));
  }, [activity, gameCards, mediaCards]);

  const following = useMemo<Card[]>(
    () =>
      videos.map(v => ({
        key: v.bvid,
        title: v.title,
        cover: v.pic.replace(/^http:/, "https:"),
        label: v.owner.name,
        open: () => api.openBilibili(v.bvid).catch(e => onNotify(String(e))),
      })),
    [videos, onNotify]
  );

  const continueCards = useMemo<Card[]>(
    () =>
      continuing.map(({ source, item }) => {
        const episode = isEpisode(item);
        const number = [
          item.season_number != null ? `S${item.season_number}` : null,
          item.episode_number != null ? `E${item.episode_number}` : null,
        ]
          .filter(Boolean)
          .join("");
        const resume =
          item.resume_seconds > 0
            ? `续播至 ${item.resume_seconds >= 60 ? `${Math.floor(item.resume_seconds / 60)} 分钟` : `${Math.floor(item.resume_seconds)} 秒`}`
            : "下一集";
        return {
          key: mediaKey(source, item.id),
          item,
          cover: item.poster_url,
          title: episode ? item.series_title || item.title : item.title,
          label: episode ? [number || item.episode_title || item.title, resume].join(" · ") : resume,
          open: () => onPlayMedia(source, item),
        };
      }),
    [continuing, onPlayMedia]
  );

  const streamCards = useMemo<Card[]>(() => {
    const peerIPs = new Set(peers.map(peer => peer.ip));
    const savedIPs = new Set(streaming_hosts.map(host => host.ip));
    const streamTargets: StreamTarget[] = [
      ...peers
        .filter(peer => peer.online || (peer.trusted && peer.mac))
        .map(peer => ({ kind: "peer" as const, peer })),
      ...streaming_hosts
        .filter(host => !peerIPs.has(host.ip))
        .map(host => ({ kind: "compatible" as const, host })),
      ...discovered
        .filter(host => !peerIPs.has(host.ip) && !savedIPs.has(host.ip))
        .map(host => ({ kind: "compatible" as const, host })),
    ];
    return streamTargets
      .map(target => {
        const id = target.kind === "peer" ? target.peer.node_id : target.host.id;
        const name = target.kind === "peer" ? target.peer.device_name : target.host.name;
        const isRecent = recentStream?.kind === target.kind && recentStream.id === id;
        const app = isRecent ? recentStream.app : "Desktop";
        const label = isRecent ? name : "连接并串流";
        return {
          key: streamKey(id, app),
          title: app === "Desktop" ? name : app,
          label,
          cover: null,
          lastPlayed: isRecent ? 1 : 0,
          open: () => void startStream(target, app),
        };
      })
      .sort((a, b) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0));
  }, [peers, streaming_hosts, discovered, recentStream, startStream]);

  const rows = useMemo(
    () => [
      ...(streamCards.length
        ? [{ title: recentStream ? "继续串流" : "串流设备", cards: streamCards, empty: "", icon: Wifi }]
        : []),
      ...(continueCards.length ? [{ title: "继续观看", cards: continueCards, empty: "", icon: Play }] : []),
      { title: "最近玩过和看过", cards: recent, empty: "启动游戏或播放影视后，会在这里显示。", icon: Gamepad2 },
      { title: "B站正在关注", cards: following, empty: feedStatus, icon: Tv },
      { title: "最新更新的影视", cards: latestMedia, empty: mediaStatus, icon: Film },
      { title: "游戏", cards: gameCards, empty: "暂无本机或串流游戏", icon: Gamepad2 },
    ],
    [streamCards, recentStream, continueCards, recent, following, feedStatus, latestMedia, mediaStatus, gameCards]
  );

  const flatCards = useMemo(() => rows.flatMap(r => r.cards), [rows]);
  const focusedCard = flatCards[focusIndex] ?? flatCards[0];
  const focusedBackdrop = focusedCard?.item?.backdrop_url || focusedCard?.cover || null;

  useEffect(() => {
    if (focusedCard) {
      onBackdropChange(focusedBackdrop);
    }
  }, [focusedCard?.key, focusedBackdrop, onBackdropChange]);

  const homeLayout = config.home_layout ?? "ps5";
  const primaryRow = rows[0].cards.length ? rows[0] : rows.find(r => r.cards.length) ?? rows[0];
  const secondaryRows = rows.filter(r => r !== primaryRow);

  let index = 0;
  if (homeLayout === "shelves") {
    return (
      <div className="home-shelves">
        {rows.map(row => (
          <section key={row.title}>
            <h2 className="tv-section-title">{row.title}</h2>
            {row.cards.length ? (
              <div className="home-shelf" data-tv-horizontal-row="">
                {row.cards.map(card => {
                  const idx = index++;
                  return (
                    <button
                      key={card.key}
                      type="button"
                      data-tv-idx={idx}
                      className={`tv-card ps5-tile-card ${focusIndex === idx ? "focused" : ""}`}
                      onMouseEnter={() => {
                        onFocus(idx);
                        onBackdropChange(card.item?.backdrop_url || card.cover);
                      }}
                      onClick={card.open}
                    >
                      <div className="tv-card-media">
                        {card.item ? (
                          <MediaPoster item={card.item} landscape />
                        ) : card.cover ? (
                          <img loading="lazy" decoding="async" src={card.cover} referrerPolicy="no-referrer" alt="" />
                        ) : (
                          <row.icon size={38} />
                        )}
                      </div>
                      <div className="ps5-tile-overlay">
                        <div className="tv-card-title">{card.title}</div>
                        <div className="tv-card-meta">{card.label}</div>
                      </div>
                    </button>
                  );
                })}
              </div>
            ) : (
              <p className="home-empty">{row.empty}</p>
            )}
          </section>
        ))}
      </div>
    );
  }

  return (
    <div className="home-shelves ps5-home-root">
      <section className="ps5-home-stage">
        <div>
          <div className="ps5-shelf-kicker">{primaryRow.title}</div>
          {primaryRow.cards.length ? (
            <div className="home-shelf ps5-top-shelf" data-tv-horizontal-row="">
              {primaryRow.cards.map(card => {
                const idx = index++;
                return (
                  <button
                    key={card.key}
                    type="button"
                    data-tv-idx={idx}
                    className={`tv-card ps5-tile-card ${focusIndex === idx ? "focused" : ""}`}
                    onMouseEnter={() => {
                      onFocus(idx);
                      onBackdropChange(card.item?.backdrop_url || card.cover);
                    }}
                    onClick={card.open}
                  >
                    <div className="tv-card-media">
                      {card.item ? (
                        <MediaPoster item={card.item} landscape />
                      ) : card.cover ? (
                        <img loading="lazy" decoding="async" src={card.cover} referrerPolicy="no-referrer" alt="" />
                      ) : (
                        <primaryRow.icon size={38} />
                      )}
                    </div>
                    <div className="ps5-tile-overlay">
                      <div className="tv-card-title">{card.title}</div>
                      <div className="tv-card-meta">{card.label}</div>
                    </div>
                  </button>
                );
              })}
            </div>
          ) : (
            <p className="home-empty">{primaryRow.empty}</p>
          )}
        </div>

        {focusedCard && (
          <div className="ps5-home-hero">
            <span className="ps5-home-hero-badge">{focusedCard.label}</span>
            <h1 className="ps5-home-hero-title">{focusedCard.title}</h1>
            <p className="ps5-home-hero-sub">使用方向键或左摇杆浏览内容，按 A / Enter 立即打开</p>
            <div className="ps5-hero-actions">
              <button type="button" className="tv-btn primary" onClick={focusedCard.open}>
                <Play size={16} fill="currentColor" /> 立即开始
              </button>
            </div>
          </div>
        )}
      </section>

      {secondaryRows.map(row => (
        <section key={row.title}>
          <h2 className="tv-section-title">{row.title}</h2>
          {row.cards.length ? (
            <div className="home-shelf" data-tv-horizontal-row="">
              {row.cards.map(card => {
                const idx = index++;
                return (
                  <button
                    key={card.key}
                    type="button"
                    data-tv-idx={idx}
                    className={`tv-card ps5-tile-card ${focusIndex === idx ? "focused" : ""}`}
                    onMouseEnter={() => {
                      onFocus(idx);
                      onBackdropChange(card.item?.backdrop_url || card.cover);
                    }}
                    onClick={card.open}
                  >
                    <div className="tv-card-media">
                      {card.item ? (
                        <MediaPoster item={card.item} landscape />
                      ) : card.cover ? (
                        <img loading="lazy" decoding="async" src={card.cover} referrerPolicy="no-referrer" alt="" />
                      ) : (
                        <row.icon size={38} />
                      )}
                    </div>
                    <div className="ps5-tile-overlay">
                      <div className="tv-card-title">{card.title}</div>
                      <div className="tv-card-meta">{card.label}</div>
                    </div>
                  </button>
                );
              })}
            </div>
          ) : (
            <p className="home-empty">{row.empty}</p>
          )}
        </section>
      ))}
    </div>
  );
}
