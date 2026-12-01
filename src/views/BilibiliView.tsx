import { useEffect, useState } from "react";
import { api, type BiliFeed, type BiliVideo } from "../api/tauri";
import { useSecondaryNav } from "../hooks/useSecondaryNav";

interface Props {
  focusIndex: number;
  onFocus: (index: number) => void;
  onError: (message: string) => void;
}

const feeds = { popular: "热门视频", recommended: "个性推荐", following: "正在关注" } as const;

const feedIds = Object.keys(feeds) as BiliFeed[];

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

  useSecondaryNav(feedIds.length, feedIds.indexOf(feed), index => {
    setFeed(feedIds[index]);
    setPage(1);
    setOffset("");
    setVideos([]);
    setLoading(true);
    setNeedsLogin(false);
    setNext(null);
    onFocus(0);
  });

  function focusProps(index: number) {
    return {
      "data-tv-idx": index,
      className: focusIndex === index ? "focused" : "",
      onMouseEnter: () => onFocus(index),
    };
  }

  return <section className="bili-feed">
    <header><div><strong>哔哩哔哩</strong><h2>{feeds[feed]}</h2></div>
      <nav aria-label="视频栏目">
        {feedIds.map(id => (
          <span key={id} aria-current={feed === id ? "true" : undefined}>{feeds[id]}</span>
        ))}
      </nav>
      <button {...focusProps(0)} onClick={() => {
        if (loading) return;
        if (error || needsLogin) setAttempt(n => n + 1);
        else if (feed === "following") { setOffset(next || ""); setAttempt(n => n + 1); }
        else setPage(n => n + 1);
      }}>{loading ? "加载中…" : error ? "重新加载" : feed === "following" ? next ? "下一页" : "刷新" : "换一批"}</button>
      {feed !== "popular" && <button {...focusProps(1)} onClick={() => api.openBilibiliLogin().catch(e => onError(String(e)))}>登录 B 站</button>}
    </header>
    {needsLogin && !error && <p>登录 B 站后按 B 返回，再选择「刷新」查看关注动态。</p>}
    {!needsLogin && !loading && !error && !videos.length && <p>当前没有视频</p>}
    {error && <p role="alert">{error}</p>}
    <div className="bili-grid">{videos.map((video, index) => <button key={video.bvid} {...focusProps(index + 2)}
      onClick={() => api.openBilibili(video.bvid).catch(e => onError(String(e)))}>
      <div className="bili-cover"><img src={video.pic.replace(/^http:/, "https:")} referrerPolicy="no-referrer" alt="" />
        <time>{Math.floor(video.duration / 60)}:{String(video.duration % 60).padStart(2, "0")}</time></div>
      <h3>{video.title}</h3><small>{video.owner.name}</small>
    </button>)}</div>
  </section>;
}
