import { gameKey, recordActivity } from "./utils/activity";
import React, { useCallback, useEffect, useState } from "react";
import { Film, Gamepad2, Home, Monitor, Settings, Tv, Wifi } from "lucide-react";
import { api } from "./api/tauri";
import { stepSecondaryNav } from "./hooks/useSecondaryNav";
import { useTvInput } from "./hooks/useTvInput";
import type { AppConfig, GameEntry, TabId, TvAction } from "./types";
import { findNextFocusable } from "./utils/spatialNav";
import { tvSound } from "./utils/sound";
import { BilibiliView } from "./views/BilibiliView";
import { GamesView } from "./views/GamesView";
import { HomeView } from "./views/HomeView";
import { MediaView } from "./views/MediaView";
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
    if (el) {
      el.scrollIntoView({ behavior: "smooth", block: "nearest" });
    }
  }, [bodyFocusIdx, activeTab]);

  const switchTab = useCallback((tab: TabId) => {
    setActiveTab(tab);
    setBodyFocusIdx(0);
    setBackdropUrl(null);
  }, []);

  const handleAction = useCallback(
    (action: TvAction) => {
      const soundOn = config?.ui_sounds ?? true;
      if (action === "menu") {
        tvSound.confirm(soundOn);
        api.toggleOverlay(true);
        return;
      }
      if (action === "tab_prev" || action === "tab_next") {
        tvSound.nav(soundOn);
        const current = TABS.findIndex((tab) => tab.id === activeTab);
        const delta = action === "tab_prev" ? -1 : 1;
        switchTab(TABS[(current + delta + TABS.length) % TABS.length].id);
        return;
      }
      if (action === "section_prev" || action === "section_next") {
        if (stepSecondaryNav(action === "section_prev" ? -1 : 1)) tvSound.nav(soundOn);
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
    [activeTab, bodyFocusIdx, config?.ui_sounds, switchTab]
  );

  useTvInput(handleAction);

  const handleSaveConfig = async (next: AppConfig) => {
    const saved = await api.saveConfig(next);
    setConfig(saved);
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
        <nav className="tv-nav-pills" aria-label="主导航">
          {TABS.map((tab) => (
            <span key={tab.id} className={`tv-nav-pill ${activeTab === tab.id ? "active" : ""}`}
              aria-current={activeTab === tab.id ? "page" : undefined}>
              {tab.icon}
              <span>{tab.label}</span>
            </span>
          ))}
        </nav>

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
            focusIndex={bodyFocusIdx}
            games={games}
            config={config}
            onFocus={setBodyFocusIdx}
            onNotify={notify}
            onLaunchGame={handleLaunchGame}
            onBackdropChange={setBackdropUrl}
          />
        )}

        {activeTab === "games" && (
          <GamesView
            focusIndex={bodyFocusIdx}
            games={games}
            onFocus={setBodyFocusIdx}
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
            onFocus={setBodyFocusIdx}
            onBackdropChange={setBackdropUrl}
            onNotify={notify}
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
            focusIndex={bodyFocusIdx}
            config={config}
            onFocus={setBodyFocusIdx}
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
          <span className="tv-hint-item"><span className="tv-keycap">LB / RB</span> 切换页面</span>
          <span className="tv-hint-item"><span className="tv-keycap">LT / RT</span> 切换页内栏目</span>
          <span className="tv-hint-item"><span className="tv-keycap">Home / F1</span> 呼出控制中心</span>
        </div>
        <button className="tv-btn" style={{ padding: "8px 16px", fontSize: 14 }} onClick={() => api.toggleOverlay(true)}>
          打开控制中心
        </button>
      </footer>
    </div>
  );
};
