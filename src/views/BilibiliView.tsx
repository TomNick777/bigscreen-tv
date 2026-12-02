import { useEffect, useState } from "react";
import { api, type BiliFeed, type BiliVideo } from "../api/tauri";
import { FeaturePage } from "./FeaturePage";

interface Props {
  focusIndex: number;
  onFocus: (index: number) => void;
  onError: (message: string) => void;
}

const feeds = { popular: "热门视频", recommended: "个性推荐", following: "正在关注" } as const;

const feedIds = Object.keys(feeds) as BiliFeed[];
const sections = feedIds.map(id => ({ id, label: feeds[id] }));

export function BilibiliView({ focusIndex, onFocus, onError }: Props) {
  const [videos, setVideos] = useState<BiliVideo[]>([]);
  const [feed, setFeed] = useState<BiliFeed>("popular");
  const [offset, setOffset] = useState("");
  const [next, setNext] = useState<string | null>(null);
  const [needsLogin, setNeedsLogin] = useState(false);
  const [page, setPage] = useState(1);
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    api.biliFeed(feed, page, offset).then(result => {
      if (!active) return;
      setNeedsLogin(result.needsLogin);
      setNext(result.offset);
      setVideos(result.videos);
    }).catch(e => { if (active) setError(String(e)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [feed, page, offset, attempt]);

  const selectFeed = (index: number) => {
    if (feedIds[index] === feed) return;
    setFeed(feedIds[index]);
    setPage(1);
    setOffset("");
    setVideos([]);
    setLoading(true);
    setNeedsLogin(false);
    setNext(null);
  };

  function focusProps(index: number, style: string) {
    return {
      "data-tv-idx": index,
      className: `${style} ${focusIndex === index ? "focused" : ""}`,
      onMouseEnter: () => onFocus(index),
    };
  }

  return <FeaturePage
    title="哔哩哔哩"
    navigationLabel="视频栏目"
    sections={sections}
    selected={feedIds.indexOf(feed)}
    onSelect={selectFeed}
    focusIndex={focusIndex}
    onFocus={onFocus}
    actions={<>
        <button {...focusProps(sections.length, "tv-btn")} disabled={loading} onClick={() => {
          if (error || needsLogin) setAttempt(n => n + 1);
          else if (feed === "following") { setOffset(next || ""); setAttempt(n => n + 1); }
          else setPage(n => n + 1);
        }}>{loading ? "加载中…" : error ? "重新加载" : needsLogin ? "刷新" : feed === "following" ? next ? "下一页" : "刷新" : "换一批"}</button>
        {feed !== "popular" && <button {...focusProps(sections.length + 1, "tv-btn primary")} onClick={() => api.openBilibiliLogin().catch(e => onError(String(e)))}>登录 B 站</button>}
    </>}
  >
    {loading && !videos.length && <div className="tv-panel" role="status">正在加载视频…</div>}
    {needsLogin && !error && <div className="tv-panel">登录后返回此页，选择「刷新」重新加载。</div>}
    {!needsLogin && !loading && !error && !videos.length && <div className="tv-panel">当前没有视频</div>}
    {error && <div className="tv-panel" role="alert">{error}</div>}
    {videos.length > 0 && <div className="bili-grid">{videos.map((video, index) => <button key={video.bvid} {...focusProps(index + sections.length + 2, "tv-card")}
      onClick={() => api.openBilibili(video.bvid).catch(e => onError(String(e)))}>
      <div className="tv-card-media bili-cover"><img loading="lazy" src={video.pic.replace(/^http:/, "https:")} referrerPolicy="no-referrer" alt="" />
        <time>{Math.floor(video.duration / 60)}:{String(video.duration % 60).padStart(2, "0")}</time></div>
      <div className="tv-card-body"><div className="tv-card-title">{video.title}</div><div className="tv-card-meta">{video.owner.name}</div></div>
    </button>)}</div>}
  </FeaturePage>;
}
