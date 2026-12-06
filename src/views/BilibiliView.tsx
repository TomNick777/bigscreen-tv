import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { RotateCcw, Search, X } from "lucide-react";
import { api, clearBiliFeedCache, isTauriEnv, type BiliFeed, type BiliVideo } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import { FeaturePage } from "./FeaturePage";

interface Props {
  focusIndex: number;
  onFocus: (index: number) => void;
  onError: (message: string) => void;
}

const feeds = { popular: "热门视频", recommended: "个性推荐", following: "正在关注" } as const;

const feedIds = Object.keys(feeds) as BiliFeed[];
const sections = feedIds.map(id => ({ id, label: feeds[id] }));

function formatDuration(seconds: number) {
  const total = Math.max(0, Math.floor(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (value: number) => String(value).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

function formatPublished(timestamp: number) {
  if (!timestamp) return null;
  const delta = Math.max(0, Math.floor(Date.now() / 1000) - timestamp);
  if (delta < 3600) return `${Math.max(1, Math.floor(delta / 60))} 分钟前`;
  if (delta < 86400) return `${Math.floor(delta / 3600)} 小时前`;
  if (delta < 86400 * 7) return `${Math.floor(delta / 86400)} 天前`;
  const date = new Date(timestamp * 1000);
  return `${date.getMonth() + 1}-${date.getDate()}`;
}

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
  const [searchInput, setSearchInput] = useState("");
  const [activeSearch, setActiveSearch] = useState("");
  const needsLoginRef = useRef(needsLogin);
  needsLoginRef.current = needsLogin;
  const feedRef = useRef(feed);
  feedRef.current = feed;
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");
    const request = activeSearch
      ? api.biliSearch(activeSearch, page)
      : api.biliFeed(feed, page, offset);
    request.then(result => {
      if (!active) return;
      setNeedsLogin(result.needsLogin);
      setNext(result.offset);
      setVideos(result.videos);
    }).catch(e => { if (active) setError(String(e)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [feed, page, offset, attempt, activeSearch]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    const subscription = listen("web-viewer:closed", () => {
      if (needsLoginRef.current || feedRef.current !== "popular") {
        clearBiliFeedCache();
        setAttempt(n => n + 1);
      }
    });
    return () => { void subscription.then(unlisten => unlisten()); };
  }, []);

  const clearSearch = () => {
    setSearchInput("");
    setActiveSearch("");
    setPage(1);
    setOffset("");
    onFocus(feedIds.indexOf(feed));
  };

  useBackHandler(() => {
    if (activeSearch) {
      clearSearch();
      return true;
    }
    return false;
  });

  const selectFeed = (index: number) => {
    const nextFeed = feedIds[index];
    if (!nextFeed) return;
    if (nextFeed === feed && !activeSearch) return;
    setActiveSearch("");
    setSearchInput("");
    setFeed(nextFeed);
    setPage(1);
    setOffset("");
    setVideos([]);
    setLoading(true);
    setNeedsLogin(false);
    setNext(null);
    document.querySelector(".tv-content")?.scrollTo(0, 0);
  };

  const submitSearch = (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = searchInput.trim();
    searchRef.current?.blur();
    if (!trimmed) {
      if (activeSearch) clearSearch();
      return;
    }
    setActiveSearch(trimmed);
    setPage(1);
    setOffset("");
    setNeedsLogin(false);
    setNext(null);
    setAttempt(n => n + 1);
    document.querySelector(".tv-content")?.scrollTo(0, 0);
  };

  let nextIdx = sections.length;
  function nextFocus(style: string) {
    const index = nextIdx++;
    return {
      "data-tv-idx": index,
      className: `${style} ${focusIndex === index ? "focused" : ""}`,
      onMouseEnter: () => onFocus(index),
      onFocus: () => onFocus(index),
    };
  }

  const canResetPage = Boolean(activeSearch ? page > 1 : feed === "following" ? offset !== "" : page > 1);
  const showPrimaryLogin = !activeSearch && feed !== "popular" && needsLogin;
  const showSwitchAccount = !activeSearch && feed !== "popular" && !needsLogin && !loading && !error;
  const actionLabel = loading
    ? "加载中…"
    : error
      ? "重新加载"
      : needsLogin
        ? "刷新"
        : activeSearch
          ? next ? `下一页 (${page + 1})` : "重新搜索"
          : feed === "following"
            ? next ? "下一页" : "刷新"
            : `换一批 (${page})`;

  return <FeaturePage
    title="哔哩哔哩"
    description="播放时 空格/A 暂停 · 左右快进快退 10 秒 · 上下调节音量 · D/X 切换弹幕 · Esc/B 返回"
    navigationLabel="视频栏目"
    sections={sections}
    selected={feedIds.indexOf(feed)}
    onSelect={selectFeed}
    focusIndex={focusIndex}
    onFocus={onFocus}
    actions={<>
      <form className="feature-search" onSubmit={submitSearch}>
        <Search size={16} aria-hidden="true" />
        <input
          ref={searchRef}
          data-tv-search=""
          className="tv-input"
          aria-label="搜索 B 站视频"
          placeholder="搜索 B 站视频"
          value={searchInput}
          onChange={e => setSearchInput(e.target.value)}
        />
      </form>
      {activeSearch && (
        <button type="button" {...nextFocus("tv-btn")} onClick={clearSearch}>
          <X size={15} aria-hidden="true" /> 清除搜索
        </button>
      )}
      {canResetPage && (
        <button type="button" {...nextFocus("tv-btn")} disabled={loading} onClick={() => {
          clearBiliFeedCache();
          setPage(1);
          setOffset("");
          document.querySelector(".tv-content")?.scrollTo(0, 0);
        }}>
          <RotateCcw size={15} aria-hidden="true" /> 回到首页
        </button>
      )}
      <button type="button" {...nextFocus("tv-btn")} disabled={loading} onClick={() => {
        document.querySelector(".tv-content")?.scrollTo(0, 0);
        if (error || needsLogin) {
          clearBiliFeedCache();
          setAttempt(n => n + 1);
        } else if (activeSearch) {
          if (next) setPage(n => n + 1);
          else setAttempt(n => n + 1);
        } else if (feed === "following") {
          if (!next) clearBiliFeedCache();
          setOffset(next || "");
          setAttempt(n => n + 1);
        } else {
          setPage(n => n + 1);
        }
      }}>{actionLabel}</button>
      {showPrimaryLogin && (
        <button type="button" {...nextFocus("tv-btn primary")} onClick={() => api.openBilibiliLogin().catch(e => onError(String(e)))}>
          登录 B 站
        </button>
      )}
      {showSwitchAccount && (
        <button type="button" {...nextFocus("tv-btn")} onClick={() => api.openBilibiliLogin().catch(e => onError(String(e)))}>
          已登录 · 切换账号
        </button>
      )}
    </>}
  >
    {activeSearch && (
      <div className="tv-section-title">搜索结果：{activeSearch}{page > 1 ? ` · 第 ${page} 页` : ""}</div>
    )}
    {loading && !videos.length && <div className="tv-panel" role="status">{activeSearch ? "正在搜索视频…" : "正在加载视频…"}</div>}
    {needsLogin && !error && (
      <div className="tv-panel" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
        <span>登录 B 站后返回此页将自动刷新，也可手动点击「刷新」。</span>
        <button type="button" {...nextFocus("tv-btn primary")} onClick={() => api.openBilibiliLogin().catch(e => onError(String(e)))}>
          立即登录 B 站
        </button>
      </div>
    )}
    {!needsLogin && !loading && !error && !videos.length && (
      <div className="tv-panel">{activeSearch ? `未找到与「${activeSearch}」相关的视频` : "当前没有视频"}</div>
    )}
    {error && <div className="tv-panel" role="alert">{error}</div>}
    {videos.length > 0 && <div className="bili-grid">{videos.map(video => {
      const published = formatPublished(video.publishedAt);
      const meta = [video.owner.name, published].filter(Boolean).join(" · ");
      return (
        <button type="button" key={video.bvid} {...nextFocus("tv-card")}
          onClick={() => api.openBilibili(video.bvid).catch(e => onError(String(e)))}>
          <div className="tv-card-media bili-cover">
            <img loading="lazy" decoding="async" src={video.pic.replace(/^http:/, "https:")} referrerPolicy="no-referrer" alt="" />
            <time>{formatDuration(video.duration)}</time>
          </div>
          <div className="tv-card-body">
            <div className="tv-card-title">{video.title}</div>
            <div className="tv-card-meta">{meta}</div>
          </div>
        </button>
      );
    })}</div>}
  </FeaturePage>;
}
