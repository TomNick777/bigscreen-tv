import React, { useCallback, useEffect, useState } from "react";
import { Film, Gamepad2, Home, Monitor, Settings, Tv, Wifi } from "lucide-react";
import { api } from "./api/tauri";
import { useTvInput } from "./hooks/useTvInput";
import type { AppConfig, GameEntry, TabId, TvAction } from "./types";
import { findNextFocusable } from "./utils/spatialNav";
import { tvSound } from "./utils/sound";
import { GamesView } from "./views/GamesView";
import { HomeView } from "./views/HomeView";
import { MediaView } from "./views/MediaView";
import { OnlineVideoView } from "./views/OnlineVideoView";
import { SettingsView } from "./views/SettingsView";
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

export const App: React.FC = () => {
  const [activeTab, setActiveTab] = useState<TabId>("home");
  const [focusZone, setFocusZone] = useState<"nav" | "body">("body");
  const [navFocusIdx, setNavFocusIdx] = useState(0);
  const [bodyFocusIdx, setBodyFocusIdx] = useState(0);

  const [config, setConfig] = useState<AppConfig | null>(null);
  const [configError, setConfigError] = useState("");
  const [games, setGames] = useState<GameEntry[]>([]);
  const [gamepadCount, setGamepadCount] = useState(0);
  const [backdropUrl, setBackdropUrl] = useState<string | null>(null);
  const [clock, setClock] = useState("");
  const [toast, setToast] = useState<string | null>(null);

  const notify = useCallback((msg: string) => {
    setToast(msg);
    setTimeout(() => setToast((prev) => (prev === msg ? null : prev)), 3500);
  }, []);
  const appUpdate = useAppUpdate(notify);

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
    const refreshPads = () => api.getGamepadCount().then(setGamepadCount).catch((error) => {
      console.warn("Could not read gamepad count", error);
    });
    void refreshPads();
    const padTimer = setInterval(refreshPads, 3000);
    return () => {
      clearInterval(timer);
      clearInterval(padTimer);
    };
  }, [loadConfig, notify]);

  useEffect(() => {
    const el = document.querySelector(`[data-tv-idx="${bodyFocusIdx}"]`);
    if (el && focusZone === "body") {
      el.scrollIntoView({ behavior: "smooth", block: "nearest" });
    }
  }, [bodyFocusIdx, focusZone, activeTab]);

  const switchTab = useCallback((tab: TabId) => {
    setActiveTab(tab);
    setBodyFocusIdx(0);
    setFocusZone("body");
    setBackdropUrl(null);
    const idx = TABS.findIndex((t) => t.id === tab);
    if (idx >= 0) setNavFocusIdx(idx);
  }, []);

  const handleAction = useCallback(
    (action: TvAction) => {
      const soundOn = config?.ui_sounds ?? true;
      if (action === "menu") {
        tvSound.confirm(soundOn);
        api.toggleOverlay(true);
        return;
      }
      if (action === "tab_prev") {
        tvSound.nav(soundOn);
        const cur = TABS.findIndex((t) => t.id === activeTab);
        const next = (cur - 1 + TABS.length) % TABS.length;
        switchTab(TABS[next].id);
        return;
      }
      if (action === "tab_next") {
        tvSound.nav(soundOn);
        const cur = TABS.findIndex((t) => t.id === activeTab);
        const next = (cur + 1) % TABS.length;
        switchTab(TABS[next].id);
        return;
      }

      if (focusZone === "nav") {
        if (action === "left") {
          tvSound.nav(soundOn);
          setNavFocusIdx((i) => (i - 1 + TABS.length) % TABS.length);
        } else if (action === "right") {
          tvSound.nav(soundOn);
          setNavFocusIdx((i) => (i + 1) % TABS.length);
        } else if (action === "down" || action === "confirm") {
          tvSound.confirm(soundOn);
          switchTab(TABS[navFocusIdx].id);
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
        if (action === "up") {
          tvSound.nav(soundOn);
          setFocusZone("nav");
        }
      } else if (action === "back") {
        tvSound.back(soundOn);
        if (activeTab !== "home") {
          switchTab("home");
        } else {
          setFocusZone("nav");
        }
      } else if (action === "confirm") {
        tvSound.confirm(soundOn);
        currentEl?.click();
      }
    },
    [activeTab, bodyFocusIdx, config?.ui_sounds, focusZone, navFocusIdx, switchTab]
  );

  useTvInput(handleAction);

  const handleSaveConfig = async (next: AppConfig) => {
    const saved = await api.saveConfig(next);
    setConfig(saved);
  };

  const handleLaunchGame = async (g: GameEntry) => {
    try {
      await api.launchGame(g.name, g.source, g.launch_target, g.args);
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

  return (
    <div className="tv-shell">
      <div
        className="tv-backdrop"
        style={{
          backgroundImage: backdropUrl ? `url("${backdropUrl}")` : undefined,
          opacity: backdropUrl ? 1 : 0,
        }}
      />
      <div className="tv-backdrop-vignette" />

      <header className="tv-topbar">
        <div className="tv-nav-pills">
          {TABS.map((tab, idx) => (
            <button
              key={tab.id}
              className={`tv-nav-pill ${activeTab === tab.id ? "active" : ""} ${
                focusZone === "nav" && navFocusIdx === idx ? "focused" : ""
              }`}
              onClick={() => switchTab(tab.id)}
            >
              {tab.icon}
              <span>{tab.label}</span>
            </button>
          ))}
        </div>

        <div className="tv-status-cluster">
          <span className="tv-status-badge">
            <Gamepad2 size={16} color={gamepadCount > 0 ? "#34d399" : "#94a3b8"} />
            {gamepadCount > 0 ? `${gamepadCount} 手柄已连接` : "未连接手柄"}
          </span>
          <span className="tv-status-badge">
            <Monitor size={16} color="#60a5fa" />
            {config.display_settings.tv_monitor_name ? "电视模式" : "默认屏幕"}
          </span>
          <span className="tv-clock">{clock}</span>
        </div>
      </header>

      <main className="tv-content">
        {activeTab === "home" && (
          <HomeView
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            games={games}
            hosts={config.streaming_hosts}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onOpenBilibili={() => api.openBilibili().catch((e) => notify(String(e)))}
            onOpenYouTube={() => api.openYoutubeTv().catch((e) => notify(String(e)))}
            onLaunchGame={handleLaunchGame}
            onSwitchTab={switchTab}
            onBackdropChange={setBackdropUrl}
          />
        )}

        {activeTab === "games" && (
          <GamesView
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            games={games}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onScanSteam={async () => {
              const scanned = await api.scanSteamGames();
              setGames(scanned);
              notify(`已扫描到 ${scanned.length} 款游戏`);
            }}
            onLaunchGame={handleLaunchGame}
            onAddCustomGame={async (name, exePath, args) => {
              await api.addCustomGame(name, exePath, args);
              const scanned = await api.scanSteamGames();
              setGames(scanned);
              notify(`已添加游戏：${name}`);
            }}
            onRemoveCustomGame={async (id) => {
              await api.removeCustomGame(id);
              setGames(await api.scanSteamGames());
            }}
            onBackdropChange={setBackdropUrl}
          />
        )}

        {activeTab === "streaming" && (
          <StreamingView
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            config={config}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onSaveConfig={handleSaveConfig}
            onNotify={notify}
          />
        )}

        {activeTab === "media" && (
          <MediaView
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            config={config}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onBackdropChange={setBackdropUrl}
            onNotify={notify}
          />
        )}

        {activeTab === "video" && (
          <OnlineVideoView
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            config={config}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onOpenBilibili={() => api.openBilibili().catch((e) => notify(String(e)))}
            onOpenYouTube={() => api.openYoutubeTv().catch((e) => notify(String(e)))}
            onToggleBilibiliMode={() =>
              handleSaveConfig({
                ...config,
                bilibili_mode: config.bilibili_mode === "web" ? "wiliwili" : "web",
              })
            }
          />
        )}

        {activeTab === "settings" && (
          <SettingsView
            appUpdate={appUpdate}
            focusIndex={focusZone === "body" ? bodyFocusIdx : -1}
            config={config}
            onFocus={(idx) => {
              setFocusZone("body");
              setBodyFocusIdx(idx);
            }}
            onSaveConfig={handleSaveConfig}
            onNotify={notify}
          />
        )}
      </main>

      {toast && (
        <div
          style={{
            position: "fixed",
            bottom: 72,
            right: 56,
            zIndex: 50,
            padding: "14px 22px",
            borderRadius: 16,
            background: "rgba(30, 41, 59, 0.94)",
            border: "1px solid rgba(96, 165, 250, 0.5)",
            boxShadow: "0 12px 32px rgba(0,0,0,0.5)",
            fontSize: 15,
            fontWeight: 600,
          }}
        >
          {toast}
        </div>
      )}

      <footer className="tv-footer">
        <div className="tv-hints">
          <span className="tv-hint-item"><span className="tv-keycap">A</span> 确认 / 启动</span>
          <span className="tv-hint-item"><span className="tv-keycap">B</span> 返回</span>
          <span className="tv-hint-item"><span className="tv-keycap">LB / RB</span> 切换栏目</span>
          <span className="tv-hint-item"><span className="tv-keycap">Home / F1</span> 呼出控制中心</span>
        </div>
        <button className="tv-btn" style={{ padding: "8px 16px", fontSize: 14 }} onClick={() => api.toggleOverlay(true)}>
          打开控制中心
        </button>
      </footer>
    </div>
  );
};
