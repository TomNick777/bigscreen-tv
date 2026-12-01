import React, { useMemo, useState } from "react";
import { ArrowLeft, Film, Folder, Play, Search, Server } from "lucide-react";
import { api } from "../api/tauri";
import type { AppConfig, MediaItem, ShareEntry } from "../types";

interface MediaViewProps {
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onBackdropChange: (url: string | null) => void;
  onNotify: (msg: string) => void;
}

export const MediaView: React.FC<MediaViewProps> = ({
  focusIndex,
  config,
  onFocus,
  onBackdropChange,
  onNotify,
}) => {
  const [selectedSource, setSelectedSource] = useState<{ kind: "server" | "share"; id: string } | null>(() => {
    if (config.media_servers.length > 0) return { kind: "server", id: config.media_servers[0].id };
    if (config.network_shares.length > 0) return { kind: "share", id: config.network_shares[0].id };
    return null;
  });
  const [mediaItems, setMediaItems] = useState<MediaItem[]>([]);
  const [shareEntries, setShareEntries] = useState<ShareEntry[]>([]);
  const [pathHistory, setPathHistory] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [query, setQuery] = useState("");

  const loadServer = async (id: string) => {
    setSelectedSource({ kind: "server", id });
    setLoading(true);
    try {
      const items = await api.fetchMediaItems(id);
      setMediaItems(items);
    } catch (e) {
      onNotify(`加载媒体库失败: ${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  const loadShare = async (id: string, subpath?: string, pushHistory = false) => {
    setSelectedSource({ kind: "share", id });
    setLoading(true);
    try {
      const entries = await api.browseNetworkShare(id, subpath);
      setShareEntries(entries);
      if (pushHistory && subpath) {
        setPathHistory((prev) => [...prev, subpath]);
      } else if (!subpath) {
        setPathHistory([]);
      }
    } catch (e) {
      onNotify(`读取共享目录失败: ${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  const playVideo = async (urlOrPath: string, title: string, resumeSeconds?: number) => {
    try {
      await api.playWithMpv(urlOrPath, title, resumeSeconds);
    } catch (e) {
      onNotify(`启动 mpv 失败: ${String(e)}`);
    }
  };

  const filteredMedia = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? mediaItems.filter((m) => m.title.toLowerCase().includes(q)) : mediaItems;
  }, [mediaItems, query]);

  const resumeItems = useMemo(
    () => filteredMedia.filter((m) => m.resume_seconds > 10).slice(0, 6),
    [filteredMedia]
  );

  const filteredShares = useMemo(() => {
    const q = query.trim().toLowerCase();
    return q ? shareEntries.filter((e) => e.name.toLowerCase().includes(q)) : shareEntries;
  }, [shareEntries, query]);

  const hasAnySource = config.media_servers.length > 0 || config.network_shares.length > 0;
  let idxCounter = 0;

  return (
    <div>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 20 }}>
        <div>
          <h2 style={{ margin: 0, fontSize: 28 }}>NAS 影视库</h2>
          <p style={{ margin: "6px 0 0", color: "var(--text-secondary)" }}>
            mpv 播放时手柄直控：A 暂停 · 左右快进退 15s · LB/RB 60s · 上下音量 · X 字幕 · Y 音轨 · B 退出
          </p>
        </div>
        {hasAnySource && (
          <div style={{ position: "relative", width: 300 }}>
            <Search size={16} style={{ position: "absolute", left: 12, top: 13, color: "var(--text-secondary)" }} />
            <input
              className="tv-input"
              style={{ paddingLeft: 36 }}
              placeholder="搜索影片或文件..."
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
        )}
      </div>

      {!hasAnySource ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Film size={48} color="#a78bfa" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>暂未配置 NAS 媒体源</div>
          <div style={{ color: "var(--text-secondary)" }}>
            请前往“设置”标签页添加 Jellyfin / Emby / Plex 服务器，或添加 SMB / WebDAV 共享文件夹
          </div>
        </div>
      ) : (
        <>
          <div style={{ display: "flex", gap: 12, flexWrap: "wrap", marginBottom: 22 }}>
            {config.media_servers.map((srv) => {
              const idx = idxCounter++;
              const active = selectedSource?.kind === "server" && selectedSource.id === srv.id;
              return (
                <button
                  key={srv.id}
                  data-tv-idx={idx}
                  className={`tv-btn ${active ? "primary" : ""} ${focusIndex === idx ? "focused" : ""}`}
                  onMouseEnter={() => onFocus(idx)}
                  onClick={() => loadServer(srv.id)}
                >
                  <Server size={16} />
                  {srv.name} ({srv.kind})
                </button>
              );
            })}
            {config.network_shares.map((sh) => {
              const idx = idxCounter++;
              const active = selectedSource?.kind === "share" && selectedSource.id === sh.id;
              return (
                <button
                  key={sh.id}
                  data-tv-idx={idx}
                  className={`tv-btn ${active ? "primary" : ""} ${focusIndex === idx ? "focused" : ""}`}
                  onMouseEnter={() => onFocus(idx)}
                  onClick={() => loadShare(sh.id)}
                >
                  <Folder size={16} />
                  {sh.name} ({sh.kind.toUpperCase()})
                </button>
              );
            })}
          </div>

          {loading && <div className="tv-panel">正在加载内容...</div>}

          {!loading && selectedSource?.kind === "server" && (
            <>
              {resumeItems.length > 0 && (
                <>
                  <div className="tv-section-title">继续观看</div>
                  <div className="tv-card-row">
                    {resumeItems.map((item) => {
                      const idx = idxCounter++;
                      return (
                        <button
                          key={`resume_${item.id}`}
                          data-tv-idx={idx}
                          className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
                          onMouseEnter={() => {
                            onFocus(idx);
                            onBackdropChange(item.backdrop_url || item.poster_url);
                          }}
                          onClick={() => playVideo(item.stream_url, item.title, item.resume_seconds)}
                        >
                          <div className="tv-card-media">
                            {item.backdrop_url || item.poster_url ? (
                              <img src={item.backdrop_url || item.poster_url || ""} alt={item.title} />
                            ) : (
                              <Play size={44} color="#a78bfa" />
                            )}
                          </div>
                          <div className="tv-card-body">
                            <div className="tv-card-title">{item.title}</div>
                            <div className="tv-card-meta">
                              续播：{Math.floor(item.resume_seconds / 60)} 分钟处
                            </div>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </>
              )}

              <div className="tv-section-title">全部媒体</div>
              <div className="tv-card-row">
                {filteredMedia.map((item) => {
                  const idx = idxCounter++;
                  return (
                    <button
                      key={item.id}
                      data-tv-idx={idx}
                      className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
                      onMouseEnter={() => {
                        onFocus(idx);
                        onBackdropChange(item.backdrop_url || item.poster_url);
                      }}
                      onClick={() => playVideo(item.stream_url, item.title, item.resume_seconds)}
                    >
                      <div className="tv-card-media poster">
                        {item.poster_url ? (
                          <img src={item.poster_url} alt={item.title} />
                        ) : (
                          <Film size={44} color="#64748b" />
                        )}
                      </div>
                      <div className="tv-card-body">
                        <div className="tv-card-title">{item.title}</div>
                        <div className="tv-card-meta">
                          {item.resume_seconds > 10
                            ? `继续观看 (${Math.floor(item.resume_seconds / 60)} 分钟处)`
                            : item.item_type}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </>
          )}

          {!loading && selectedSource?.kind === "share" && (
            <div>
              <div style={{ display: "flex", alignItems: "center", gap: 14, marginBottom: 16 }}>
                {pathHistory.length > 0 && (
                  <button
                    data-tv-idx={idxCounter++}
                    className={`tv-btn ${focusIndex === idxCounter - 1 ? "focused" : ""}`}
                    onClick={() => {
                      const next = pathHistory.slice(0, -1);
                      setPathHistory(next);
                      loadShare(selectedSource.id, next[next.length - 1], false);
                    }}
                  >
                    <ArrowLeft size={16} /> 返回上级目录
                  </button>
                )}
                {pathHistory.length > 0 && (
                  <span style={{ color: "var(--text-secondary)", fontSize: 14 }}>
                    当前路径：{pathHistory[pathHistory.length - 1]}
                  </span>
                )}
              </div>
              <div className="tv-card-row">
                {filteredShares.map((entry) => {
                  const idx = idxCounter++;
                  return (
                    <button
                      key={entry.full_path}
                      data-tv-idx={idx}
                      className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
                      onMouseEnter={() => onFocus(idx)}
                      onClick={() => {
                        if (entry.is_dir) {
                          loadShare(selectedSource.id, entry.full_path, true);
                        } else if (entry.stream_url) {
                          playVideo(entry.stream_url, entry.name);
                        }
                      }}
                    >
                      <div className="tv-card-media">
                        {entry.is_dir ? (
                          <Folder size={44} color="#fbbf24" />
                        ) : (
                          <Play size={44} color="#a78bfa" />
                        )}
                      </div>
                      <div className="tv-card-body">
                        <div className="tv-card-title">{entry.name}</div>
                        <div className="tv-card-meta">
                          {entry.is_dir ? "文件夹" : "点击使用 mpv 播放"}
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </>
      )}
    </div>
  );
};
