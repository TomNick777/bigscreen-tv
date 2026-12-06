import { gameKey, mediaKey, recordActivity } from "./utils/activity";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { Download, Film, Gamepad2, Home, Monitor, Settings, Smartphone, Tv, Wifi } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { api, clearMediaLibraryCache, isTauriEnv } from "./api/tauri";
import { dispatchBackAction, stepSecondaryNav } from "./hooks/useSecondaryNav";
import { useTvInput } from "./hooks/useTvInput";
import { useStreaming } from "./hooks/useStreaming";
import type { AppConfig, ConfigSyncedEvent, GameEntry, MediaItem, PendingTrustRequest, PlaybackSelection, RemoteNavigation, StreamingHost, TabId, TrustResultEvent, TvAction, WatchProgress } from "./types";
import { findNextFocusable } from "./utils/spatialNav";
import { mediaSources } from "./utils/mediaLibrary";
import { tvSound } from "./utils/sound";
import { BilibiliView } from "./views/BilibiliView";
import { GamesView } from "./views/GamesView";
import { HomeView } from "./views/HomeView";
import { MediaView } from "./views/MediaView";
import { NasPlayer } from "./views/NasPlayer";
import { clearPosterCache } from "./views/MediaPoster";
import { SettingsView } from "./views/SettingsView";
import { useMobileRemote } from "./views/MobilePairing";
import { StreamingView } from "./views/StreamingView";
import { useAppUpdate } from "./hooks/useAppUpdate";

const TABS: { id: TabId; label: string; icon: React.ReactNode }[] = [
  { id: "home", label: "首页", icon: <Home size={18} /> },
  { id: "games", label: "游戏", icon: <Gamepad2 size={18} /> },
  { id: "streaming", label: "串流", icon: <Wifi size={18} /> },
  { id: "media", label: "影视", icon: <Film size={18} /> },
  { id: "video", label: "在线视频", icon: <Tv size={18} /> },
  { id: "settings", label: "设置", icon: <Settings size={18} /> },
];
const streamRetryIndex = 1000000;
const streamDetailsIndex = streamRetryIndex + 1;
const streamDismissIndex = streamRetryIndex + 2;

export const App: React.FC = () => {
  const [activeTab, setActiveTab] = useState<TabId>("home");
  const [bodyFocusIdx, setBodyFocusIdx] = useState(0);

  const [config, setConfig] = useState<AppConfig | null>(null);
  const [configError, setConfigError] = useState("");
  const [games, setGames] = useState<GameEntry[]>([]);
  const [gamepadCount, setGamepadCount] = useState(0);
  const [backdropUrl, setBackdropUrl] = useState<string | null>(null);
  const [clock, setClock] = useState("");
  const [toast, setToast] = useState<string | null>(null);
  const [showShortcuts, setShowShortcuts] = useState(false);
  const [trustRequests, setTrustRequests] = useState<PendingTrustRequest[]>([]);
  const [trustModalAcceptFocus, setTrustModalAcceptFocus] = useState(true);
  const [trustError, setTrustError] = useState("");
  const [respondingTrust, setRespondingTrust] = useState(false);
  const trustResponseInFlight = useRef(false);
  const [playback, setPlayback] = useState<(PlaybackSelection & { alreadyOpen?: boolean }) | null>(null);
  const [watchProgress, setWatchProgress] = useState<WatchProgress>({});
  const [remoteSearch, setRemoteSearch] = useState<{ query: string } | null>(null);
  const remote = useMobileRemote();
  const content = useRef<HTMLElement>(null);
  const lastFocusScrollAt = useRef(0);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    setTimeout(() => setToast((prev) => (prev === msg ? null : prev)), 3500);
  }, []);
  const appUpdate = useAppUpdate(notify);

  const playMedia = useCallback((sourceId: string, item: MediaItem) => {
    setPlayback(current => current ?? { sourceId, item });
  }, []);

  const refreshWatchProgress = useCallback(() => {
    void api.mediaWatchProgress().then(setWatchProgress).catch(error => notify(String(error)));
  }, [notify]);

  useEffect(() => {
    refreshWatchProgress();
    if (!isTauriEnv()) return;
    const subClosed = listen("media:closed", () => {
      refreshWatchProgress();
      setPlayback(null);
    });
    const subProgress = listen("media:progress-updated", () => {
      refreshWatchProgress();
    });
    return () => {
      void subClosed.then(unlisten => unlisten());
      void subProgress.then(unlisten => unlisten());
    };
  }, [refreshWatchProgress]);

  useEffect(() => {
    document.documentElement.dataset.theme = "default";
  }, []);

  useEffect(() => {
    if (!config || !isTauriEnv()) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        const tab = document.querySelector<HTMLElement>('nav button[aria-current="page"]');
        if (document.visibilityState === "visible" && tab?.getBoundingClientRect().width && content.current?.childElementCount) {
          void invoke("main_ui_ready").catch(console.warn);
        }
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [config]);

  const loadConfig = useCallback(async () => {
    setConfigError("");
    try {
      setConfig(await api.getConfig());
    } catch (error) {
      setConfigError(String(error));
    }
  }, []);

  useEffect(() => {
    void loadConfig();
    void api.scanSteamGames().then(setGames).catch((error) => notify(`扫描游戏失败：${String(error)}`));
    const updateClock = () => {
      const now = new Date();
      setClock(
        now.toLocaleTimeString("zh-CN", {
          hour: "2-digit",
          minute: "2-digit",
          hour12: false,
        })
      );
    };
    updateClock();
    const timer = setInterval(updateClock, 15000);
    void api.getGamepadCount().then(setGamepadCount).catch((error) => {
      console.warn("Could not read gamepad count", error);
    });
    const padSub = isTauriEnv()
      ? listen<number>("gamepad:count", (event) => setGamepadCount(event.payload))
      : null;
    return () => {
      clearInterval(timer);
      if (padSub) void padSub.then((unlisten) => unlisten());
    };
  }, [loadConfig, notify]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    const subscription = listen("settings:changed", () => {
      clearMediaLibraryCache();
      clearPosterCache();
      void loadConfig();
    });
    return () => { void subscription.then(unlisten => unlisten()); };
  }, [loadConfig]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    void api.getPendingTrustRequests().then(setTrustRequests).catch(() => {});
    const subReq = listen<PendingTrustRequest>("peer:trust-request", (event) => {
      setTrustRequests((prev) => [
        ...prev.filter((item) => item.request_id !== event.payload.request_id),
        event.payload,
      ]);
    });
    const subRes = listen<TrustResultEvent>("peer:trust-result", (event) => {
      notify(event.payload.message);
    });
    const subSync = listen<ConfigSyncedEvent>("peer:config-synced", (event) => {
      notify(`已从 ${event.payload.from_device_name} 自动同步共享配置`);
    });
    return () => {
      void subReq.then((unlisten) => unlisten());
      void subRes.then((unlisten) => unlisten());
      void subSync.then((unlisten) => unlisten());
    };
  }, [notify]);

  const handleRespondTrust = useCallback(async (requestId: string, accept: boolean) => {
    if (trustResponseInFlight.current) return;
    trustResponseInFlight.current = true;
    setTrustError("");
    setRespondingTrust(true);
    try {
      await api.respondPeerTrust(requestId, accept);
      setTrustRequests((prev) => prev.filter((item) => item.request_id !== requestId));
      setTrustModalAcceptFocus(true);
      notify(accept ? "已允许设备连接" : "已拒绝设备连接请求");
    } catch (error) {
      const requests = await api.getPendingTrustRequests().catch(() => null);
      if (requests && !requests.some(request => request.request_id === requestId)) {
        setTrustRequests(prev => prev.filter(request => request.request_id !== requestId));
        notify("连接请求已结束，请在电视端重新连接。");
      } else {
        setTrustError(String(error));
      }
    } finally {
      trustResponseInFlight.current = false;
      setRespondingTrust(false);
    }
  }, [notify]);

  useEffect(() => {
    const el = document.querySelector(`[data-tv-idx="${bodyFocusIdx}"]`);
    if (el) {
      const now = performance.now();
      const behavior = now - lastFocusScrollAt.current < 220 ? "auto" : "smooth";
      lastFocusScrollAt.current = now;
      el.scrollIntoView({ behavior, block: "nearest", inline: "center" });
    }
  }, [bodyFocusIdx, activeTab]);

  const switchTab = useCallback((tab: TabId) => {
    content.current?.scrollTo(0, 0);
    setActiveTab(tab);
    setBodyFocusIdx(0);
    setBackdropUrl(null);
    if (tab !== "media") setRemoteSearch(null);
  }, []);

  const saveStreamingHost = useCallback(async (host: StreamingHost) => {
    const current = await api.getConfig();
    const savedHost = current.streaming_hosts.find(existing => existing.id === host.id);
    const hosts = savedHost
      ? current.streaming_hosts.map(existing => existing.id === host.id ? { ...existing, apps: host.apps } : existing)
      : [...current.streaming_hosts, host];
    if (savedHost && JSON.stringify(savedHost.apps) === JSON.stringify(host.apps)) return;
    setConfig(await api.saveConfig({ ...current, streaming_hosts: hosts }, current));
  }, []);
  const streaming = useStreaming(saveStreamingHost);
  const streamStatus = streaming.status;
  const [streamMessage, streamLog] = streamStatus?.message.split(" [Moonlight: ") ?? [];
  const streamFailed = !!streamStatus && !streamStatus.pending;
  useEffect(() => {
    if (streamFailed) {
      setBodyFocusIdx(streamStatus?.retry ? streamRetryIndex : streamDismissIndex);
    }
  }, [streamFailed, streamStatus?.retry]);

  const handleAction = useCallback(
    (action: TvAction) => {
      if (playback) {
        if (action === "back") void api.mediaPlayerClose().catch(error => notify(String(error)));
        return;
      }
      const soundOn = config?.ui_sounds ?? true;
      if (trustRequests[0]) {
        if (trustResponseInFlight.current) return;
        if (action === "left" || action === "right") {
          tvSound.nav(soundOn);
          setTrustModalAcceptFocus((prev) => !prev);
        } else if (action === "confirm") {
          tvSound.confirm(soundOn);
          void handleRespondTrust(trustRequests[0].request_id, trustModalAcceptFocus);
        } else if (action === "back") {
          tvSound.back(soundOn);
          void handleRespondTrust(trustRequests[0].request_id, false);
        }
        return;
      }
      if (action === "help") {
        tvSound.nav(soundOn);
        setShowShortcuts((prev) => !prev);
        return;
      }
      if (showShortcuts) {
        if (action === "back") {
          tvSound.back(soundOn);
          setShowShortcuts(false);
        }
        return;
      }
      if (action === "menu") {
        tvSound.confirm(soundOn);
        void api.toggleOverlay(true);
        return;
      }
      if (action === "tab_prev" || action === "tab_next") {
        tvSound.nav(soundOn);
        const current = TABS.findIndex((tab) => tab.id === activeTab);
        const delta = action === "tab_prev" ? -1 : 1;
        switchTab(TABS[(current + delta + TABS.length) % TABS.length].id);
        return;
      }
      if (
        action === "tab_1" ||
        action === "tab_2" ||
        action === "tab_3" ||
        action === "tab_4" ||
        action === "tab_5" ||
        action === "tab_6"
      ) {
        const tabIdx = Number(action.slice(4)) - 1;
        if (TABS[tabIdx]) {
          tvSound.nav(soundOn);
          switchTab(TABS[tabIdx].id);
        }
        return;
      }
      if (action === "section_prev" || action === "section_next") {
        if (stepSecondaryNav(action === "section_prev" ? -1 : 1)) tvSound.nav(soundOn);
        return;
      }
      if (action === "search") {
        const searchInput = document.querySelector<HTMLInputElement>("[data-tv-search]");
        if (searchInput) {
          tvSound.nav(soundOn);
          searchInput.focus();
          searchInput.select();
        }
        return;
      }
      if (action === "back") {
        if (streamStatus) {
          if (streamStatus.pending && streamStatus.cancelable) {
            tvSound.back(soundOn);
            setBodyFocusIdx(0);
            streaming.cancel();
            return;
          }
          if (streamFailed) {
            tvSound.back(soundOn);
            setBodyFocusIdx(0);
            streaming.dismiss();
            return;
          }
        }
        if (dispatchBackAction()) {
          tvSound.back(soundOn);
          return;
        }
        if (activeTab !== "home") {
          tvSound.back(soundOn);
          switchTab("home");
        }
        return;
      }

      const currentEl = document.querySelector<HTMLElement>(`[data-tv-idx="${bodyFocusIdx}"]`);

      if (action === "left" || action === "right" || action === "up" || action === "down") {
        const nextEl = findNextFocusable(currentEl, action, "[data-tv-idx]");
        if (nextEl) {
          const nextIdx = Number(nextEl.getAttribute("data-tv-idx"));
          if (!Number.isNaN(nextIdx)) {
            tvSound.nav(soundOn);
            setBodyFocusIdx(nextIdx);
            return;
          }
        }
      } else if (action === "confirm") {
        tvSound.confirm(soundOn);
        currentEl?.click();
      }
    },
    [activeTab, bodyFocusIdx, config?.ui_sounds, handleRespondTrust, notify, playback, showShortcuts, streamFailed, streamStatus, streaming, switchTab, trustModalAcceptFocus, trustRequests]
  );

  useTvInput(handleAction, !playback);

  const remoteNavigation = useRef<(command: RemoteNavigation) => void>(() => {});
  remoteNavigation.current = command => {
    if (!config || playback || trustRequests.length) return;
    if (showShortcuts) {
      if (command.action === "back") {
        tvSound.back(config.ui_sounds);
        setShowShortcuts(false);
      }
      return;
    }
    if (command.action === "search") {
      tvSound.nav(config.ui_sounds);
      switchTab("media");
      setRemoteSearch({ query: command.query });
      return;
    }
    const { action } = command;
    if (action === "home" || action === "games" || action === "streaming" || action === "media" || action === "video") {
      tvSound.nav(config.ui_sounds);
      if (action !== activeTab) switchTab(action);
    } else if (activeTab === "settings" && action !== "back") {
      notify("设置页暂不支持手机遥控，请先在手机上切换至首页、游戏、串流、影视或视频");
    } else {
      handleAction(action);
    }
  };
  useEffect(() => {
    if (!isTauriEnv()) return;
    const subscription = listen<RemoteNavigation>("remote:action", event => remoteNavigation.current(event.payload));
    return () => { void subscription.then(unlisten => unlisten()); };
  }, []);

  const handleSaveConfig = async (next: AppConfig, previous = config) => {
    try {
      const saved = await api.saveConfig(next, previous);
      setConfig(saved);
    } catch (error) {
      void loadConfig();
      throw error;
    }
  };

  const handleLaunchGame = async (g: GameEntry) => {
    try {
      await api.launchGame(g.name, g.source, g.launch_target, g.args);
      recordActivity(gameKey(g.id));
    } catch (e) {
      notify(`启动游戏失败: ${String(e)}`);
    }
  };

  if (!config) {
    return (
      <div className="tv-shell" style={{ padding: 32 }}>
        {configError ? (
          <div role="alert">
            <p>读取配置失败：{configError}</p>
            <button className="tv-nav-pill focused" data-tv-idx={0} onClick={loadConfig}>重试</button>
          </div>
        ) : <p role="status">正在读取配置…</p>}
      </div>
    );
  }
  const playbackSource = playback && mediaSources(config).find(source => source.id === playback.sourceId);

  return (
    <div className={`tv-shell${playback ? " is-playing" : ""}`}>
      <div
        className="tv-backdrop"
        style={{
          backgroundImage: backdropUrl ? `url("${backdropUrl}")` : undefined,
          opacity: backdropUrl ? 1 : 0,
        }}
      />
      <div className="tv-backdrop-vignette" />

      <header className="tv-topbar">
        <div className="tv-topbar-primary">
          <img className="tv-brand-logo" src="/bigscreen-tv-cinema.svg" alt="BigScreen TV" />
          <nav className="tv-nav-pills" aria-label="主导航">
            {TABS.map((tab) => (
              <button
                key={tab.id}
                type="button"
                className={`tv-nav-pill ${activeTab === tab.id ? "active" : ""}`}
                aria-current={activeTab === tab.id ? "page" : undefined}
                onClick={() => {
                  tvSound.nav(config.ui_sounds);
                  switchTab(tab.id);
                }}
              >
                <span>{tab.label}</span>
              </button>
            ))}
          </nav>
        </div>

        <div className="tv-status-cluster">
          {remote.pairing && (
            <button
              type="button"
              className="tv-topbar-badge is-active"
              onClick={() => switchTab("settings")}
            >
              <Smartphone size={14} /> 手机遥控中
            </button>
          )}
          {appUpdate.availableVersion && (
            <button
              type="button"
              className="tv-topbar-badge"
              onClick={() => switchTab("settings")}
            >
              <Download size={14} /> 新版本 v{appUpdate.availableVersion}
            </button>
          )}
          <span className="tv-status-badge">
            <Gamepad2 size={16} color={gamepadCount > 0 ? "#34d399" : "#94a3b8"} />
            {gamepadCount > 0 ? `${gamepadCount} 手柄已连接` : "未连接手柄 · 键鼠模式"}
          </span>
          <span className="tv-status-badge">
            <Monitor size={16} color="#60a5fa" />
            {config.display_settings.tv_monitor_name ? "电视模式" : "默认屏幕"}
          </span>
          <span className="tv-clock">{clock}</span>
        </div>
      </header>

      <main className="tv-content" ref={content}>
        {streamStatus && (
          <section className="tv-panel stream-progress" aria-label="串流连接诊断">
            <div className="stream-progress-header">
              <strong>{streamStatus.target}</strong>
              <span>{streamFailed ? `连接失败 · ${streamStatus.phase}` : streamStatus.phase}</span>
            </div>
            <p role={streamFailed ? "alert" : "status"}>{streamMessage}</p>
            {streamStatus.hint && <p>{streamStatus.hint}</p>}
            {streamStatus.steps.length > 1 && <p className="stream-progress-path">{streamStatus.steps.join(" → ")}</p>}
            {streamFailed && streamLog && (
              <details className="stream-progress-details">
                <summary data-tv-idx={streamDetailsIndex} tabIndex={0}
                  className={`tv-btn ${bodyFocusIdx === streamDetailsIndex ? "focused" : ""}`}
                  onMouseEnter={() => setBodyFocusIdx(streamDetailsIndex)}
                  onFocus={() => setBodyFocusIdx(streamDetailsIndex)}>Moonlight 日志</summary>
                <pre>{streamLog.replace(/\]$/, "").split(" | ").join("\n")}</pre>
              </details>
            )}
            <div className="tv-page-actions">
              {(streamStatus.cancelable || streamStatus.retry) && (
                <button type="button" data-tv-idx={streamRetryIndex}
                  className={`tv-btn ${bodyFocusIdx === streamRetryIndex ? "focused" : ""}`}
                  onMouseEnter={() => setBodyFocusIdx(streamRetryIndex)}
                  onFocus={() => setBodyFocusIdx(streamRetryIndex)}
                  onClick={() => {
                    setBodyFocusIdx(0);
                    (streamStatus.retry ?? streaming.cancel)();
                  }}>
                  {streamStatus.pending ? "取消连接" : "重试串流"}
                </button>
              )}
              {streamFailed && <button type="button" data-tv-idx={streamDismissIndex}
                className={`tv-btn ${bodyFocusIdx === streamDismissIndex ? "focused" : ""}`}
                onMouseEnter={() => setBodyFocusIdx(streamDismissIndex)}
                onFocus={() => setBodyFocusIdx(streamDismissIndex)}
                onClick={() => { setBodyFocusIdx(0); streaming.dismiss(); }}>关闭诊断</button>}
            </div>
          </section>
        )}
        {activeTab === "home" && (
          <HomeView
            focusIndex={bodyFocusIdx}
            games={games}
            config={config}
            watchProgress={watchProgress}
            streaming={streaming}
            onFocus={setBodyFocusIdx}
            onNotify={notify}
            onLaunchGame={handleLaunchGame}
            onPlayMedia={playMedia}
            onBackdropChange={setBackdropUrl}
          />
        )}

        {activeTab === "games" && (
          <GamesView
            focusIndex={bodyFocusIdx}
            games={games}
            favoriteGameIds={config.favorite_games ?? []}
            onFocus={setBodyFocusIdx}
            onScanSteam={async () => {
              const scanned = await api.scanSteamGames();
              setGames(scanned);
              notify(`已扫描到 ${scanned.length} 款游戏`);
            }}
            onLaunchGame={handleLaunchGame}
            onAddCustomGame={async (name, exePath, args, coverUrl) => {
              const added = await api.addCustomGame(name, exePath, args, coverUrl);
              setGames((prev) =>
                [
                  ...prev,
                  {
                    id: added.id,
                    name: added.name,
                    source: "custom" as const,
                    launch_target: added.exe_path,
                    args: added.args,
                    cover_url: added.cover_url,
                  },
                ].sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
              );
              notify(`已添加游戏：${added.name}`);
            }}
            onUpdateCustomGame={async (id, name, exePath, args, coverUrl) => {
              const updated = await api.updateCustomGame(id, name, exePath, args, coverUrl);
              setGames((prev) =>
                prev
                  .map((g) =>
                    g.id === id
                      ? {
                          ...g,
                          name: updated.name,
                          launch_target: updated.exe_path,
                          args: updated.args,
                          cover_url: updated.cover_url,
                        }
                      : g
                  )
                  .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
              );
              notify(`已更新游戏：${updated.name}`);
            }}
            onRemoveCustomGame={async (id) => {
              await api.removeCustomGame(id);
              setGames((prev) => prev.filter((g) => g.id !== id));
              notify("已移除自定义游戏");
            }}
            onToggleFavoriteGame={async (gameId) => {
              const favorites = await api.toggleFavoriteGame(gameId);
              setConfig((prev) => (prev ? { ...prev, favorite_games: favorites } : prev));
            }}
            onBackdropChange={setBackdropUrl}
          />
        )}

        {activeTab === "streaming" && (
          <StreamingView
            streaming={streaming}
            focusIndex={bodyFocusIdx}
            config={config}
            onFocus={setBodyFocusIdx}
            onSaveConfig={handleSaveConfig}
            onNotify={notify}
          />
        )}

        {activeTab === "media" && (
          <MediaView
            focusIndex={bodyFocusIdx}
            config={config}
            watchProgress={watchProgress}
            remoteSearch={remoteSearch}
            onFocus={setBodyFocusIdx}
            onBackdropChange={setBackdropUrl}
            onPlayMedia={playMedia}
          />
        )}

        {activeTab === "video" && (
          <BilibiliView
            focusIndex={bodyFocusIdx}
            onFocus={setBodyFocusIdx}
            onError={notify}
          />
        )}

        {activeTab === "settings" && (
          <SettingsView
            appUpdate={appUpdate}
            remote={remote}
            focusIndex={bodyFocusIdx}
            config={config}
            onFocus={setBodyFocusIdx}
            onSaveConfig={handleSaveConfig}
            onNotify={notify}
          />
        )}
      </main>

      {playback && <NasPlayer key={mediaKey(playback.sourceId, playback.item.id)}
        selection={playback} source={playbackSource ?? undefined} alreadyOpen={playback.alreadyOpen} onNotify={notify}
        onSwitch={item => setPlayback(current => current === playback
          ? { sourceId: current.sourceId, item, alreadyOpen: true } : current)} />}

      {toast && (
        <div role="status" className="tv-toast">
          {toast}
        </div>
      )}

      {trustRequests[0] && (
        <div
          className="shortcuts-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label="设备连接邀请"
        >
          <div className="shortcuts-modal" style={{ maxWidth: 500 }}>
            <h2 style={{ margin: "0 0 10px", fontSize: 22 }}>
              {trustRequests[0].stream_only ? "允许这台设备串流？" : "允许共享配置？"}
            </h2>
            <p style={{ margin: "0 0 20px", color: "var(--text-secondary)", lineHeight: 1.65 }}>
              <strong>{trustRequests[0].from_device_name}</strong>（{trustRequests[0].from_ip}）
              {trustRequests[0].stream_only
                ? "请求串流这台电脑的桌面和游戏。允许后会自动继续，首次准备可能需要 Windows 管理员授权。"
                : "请求与这台电脑共享 NAS 影视库、TMDB 设置和观看进度，并建立设备互信。"}
            </p>
            {trustError && <p role="alert">{trustError}</p>}
            <div className="tv-page-actions" style={{ justifyContent: "flex-end" }}>
              <button
                type="button"
                className={`tv-btn ${!trustModalAcceptFocus ? "focused" : ""}`}
                disabled={respondingTrust}
                onMouseEnter={() => setTrustModalAcceptFocus(false)}
                onClick={() => handleRespondTrust(trustRequests[0].request_id, false)}
              >
                拒绝
              </button>
              <button
                type="button"
                className={`tv-btn primary ${trustModalAcceptFocus ? "focused" : ""}`}
                disabled={respondingTrust}
                onMouseEnter={() => setTrustModalAcceptFocus(true)}
                onClick={() => handleRespondTrust(trustRequests[0].request_id, true)}
              >
                {respondingTrust ? "正在处理…" : trustRequests[0].stream_only ? "允许串流" : "允许共享配置"}
              </button>
            </div>
          </div>
        </div>
      )}

      {showShortcuts && (
        <div
          className="shortcuts-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label="鼠标与键盘快捷键"
          onClick={() => setShowShortcuts(false)}
        >
          <div className="shortcuts-modal" onClick={(e) => e.stopPropagation()}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 18 }}>
              <h2 style={{ margin: 0, fontSize: 22 }}>鼠标与键盘快捷键</h2>
              <button type="button" className="tv-btn" style={{ padding: "8px 14px", fontSize: 14 }} onClick={() => setShowShortcuts(false)}>
                关闭 (Esc)
              </button>
            </div>
            <div className="shortcuts-grid">
              <div className="shortcuts-row"><span className="tv-keycap">方向键 / WASD</span><span>移动焦点</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">Enter / 空格 / 左键</span><span>确认 / 启动</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">Esc / Backspace / 侧键返回</span><span>返回上一级 / 回首页</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">Q / E 或 1 - 6</span><span>切换主页面 / 点击顶部导航</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">[ / ]</span><span>切换页内栏目 / 点击栏目</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">/ 或 Ctrl+F</span><span>聚焦页面搜索框</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">F1 / M</span><span>呼出或关闭控制中心</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">?</span><span>打开或关闭快捷键说明</span></div>
              <div className="shortcuts-row"><span className="tv-keycap">B 站播放页 Esc / 左上角按钮</span><span>退出内嵌播放器返回主界面</span></div>
            </div>
          </div>
        </div>
      )}

      <footer className="tv-footer">
        <div className="tv-hints">
          {gamepadCount > 0 ? (
            <>
              <span className="tv-hint-item"><span className="tv-keycap tv-keycap-a">A</span> 确认 / 启动</span>
              <span className="tv-hint-item"><span className="tv-keycap tv-keycap-b">B</span> 返回</span>
              <span className="tv-hint-item"><span className="tv-keycap">LB / RB</span> 切换页面</span>
              <span className="tv-hint-item"><span className="tv-keycap">LT / RT</span> 切换页内栏目</span>
              <span className="tv-hint-item"><span className="tv-keycap">Start / F1</span> 控制中心</span>
            </>
          ) : (
            <>
              <span className="tv-hint-item"><span className="tv-keycap">方向键 / WASD</span> 移动</span>
              <span className="tv-hint-item"><span className="tv-keycap">Enter / 点击</span> 确认</span>
              <span className="tv-hint-item"><span className="tv-keycap">Q / E · 1-6</span> 切换页面</span>
              <span className="tv-hint-item tv-hint-optional"><span className="tv-keycap">[ / ]</span> 切换栏目</span>
              <span className="tv-hint-item"><span className="tv-keycap">Esc</span> 返回</span>
              <span className="tv-hint-item tv-hint-optional"><span className="tv-keycap">/</span> 搜索</span>
              <span className="tv-hint-item tv-hint-optional"><span className="tv-keycap">F1</span> 控制中心</span>
            </>
          )}
        </div>
        <div style={{ display: "flex", gap: 10 }}>
          <button type="button" className="tv-btn" style={{ padding: "8px 16px", fontSize: 14 }} onClick={() => setShowShortcuts((s) => !s)}>
            快捷键 (?)
          </button>
          <button type="button" className="tv-btn" style={{ padding: "8px 16px", fontSize: 14 }} onClick={() => api.toggleOverlay(true)}>
            打开控制中心
          </button>
        </div>
      </footer>
    </div>
  );
};
