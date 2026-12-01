import React from "react";
import { Film, Gamepad2, MonitorPlay, PlaySquare, Tv, Wifi } from "lucide-react";
import type { GameEntry, StreamingHost, TabId } from "../types";

interface HomeViewProps {
  focusIndex: number;
  games: GameEntry[];
  hosts: StreamingHost[];
  onFocus: (idx: number) => void;
  onOpenBilibili: () => void;
  onOpenYouTube: () => void;
  onLaunchGame: (g: GameEntry) => void;
  onSwitchTab: (tab: TabId) => void;
  onBackdropChange: (url: string | null) => void;
}

export const HomeView: React.FC<HomeViewProps> = ({
  focusIndex,
  games,
  hosts,
  onFocus,
  onOpenBilibili,
  onOpenYouTube,
  onLaunchGame,
  onSwitchTab,
  onBackdropChange,
}) => {
  const quickCards = [
    {
      id: "bilibili",
      title: "哔哩哔哩",
      meta: "大屏网页版 / wiliwili",
      icon: <Tv size={42} color="#fb7299" />,
      gradient: "linear-gradient(135deg, #3b1728 0%, #161824 100%)",
      action: onOpenBilibili,
    },
    {
      id: "youtube",
      title: "YouTube TV",
      meta: "原生方向键客厅版",
      icon: <PlaySquare size={42} color="#ff4444" />,
      gradient: "linear-gradient(135deg, #3f1215 0%, #161824 100%)",
      action: onOpenYouTube,
    },
    {
      id: "streaming",
      title: "局域网串流",
      meta: hosts.length > 0 ? `${hosts.length} 台游戏 PC 已配置` : "Moonlight / Sunshine",
      icon: <Wifi size={42} color="#60a5fa" />,
      gradient: "linear-gradient(135deg, #172a4a 0%, #121722 100%)",
      action: () => onSwitchTab("streaming"),
    },
    {
      id: "media",
      title: "NAS 影视库",
      meta: "Jellyfin / Emby / Plex / SMB",
      icon: <Film size={42} color="#a78bfa" />,
      gradient: "linear-gradient(135deg, #2b1d4c 0%, #121722 100%)",
      action: () => onSwitchTab("media"),
    },
    {
      id: "games",
      title: "本机游戏库",
      meta: `${games.length} 款已就绪`,
      icon: <Gamepad2 size={42} color="#34d399" />,
      gradient: "linear-gradient(135deg, #10362b 0%, #121722 100%)",
      action: () => onSwitchTab("games"),
    },
  ];

  const recentGames = games.slice(0, 6);

  return (
    <div>
      <div className="tv-hero">
        <div style={{ display: "flex", alignItems: "center", gap: 12, marginBottom: 10 }}>
          <MonitorPlay size={26} color="#60a5fa" />
          <span style={{ fontSize: 14, letterSpacing: 1.5, color: "#93c5fd", fontWeight: 700 }}>
            LIVING ROOM CONSOLE MODE
          </span>
        </div>
        <h1 className="tv-hero-title">BigScreen TV 客厅娱乐中心</h1>
        <p className="tv-hero-sub">
          专为电视大屏与手柄打造。随时按 <strong>Home / 西瓜键</strong>（或 <strong>LB+RB+Start</strong>）呼出悬浮控制中心，一键调节音量、呼出虚拟键盘或结束当前应用。
        </p>
      </div>

      <div className="tv-section-title">快速入口</div>
      <div className="tv-card-row">
        {quickCards.map((card, idx) => (
          <button
            key={card.id}
            data-tv-idx={idx}
            className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
            onMouseEnter={() => {
              onFocus(idx);
              onBackdropChange(null);
            }}
            onClick={card.action}
          >
            <div className="tv-card-media" style={{ background: card.gradient }}>
              {card.icon}
            </div>
            <div className="tv-card-body">
              <div className="tv-card-title">{card.title}</div>
              <div className="tv-card-meta">{card.meta}</div>
            </div>
          </button>
        ))}
      </div>

      {recentGames.length > 0 && (
        <>
          <div className="tv-section-title">本机游戏精选</div>
          <div className="tv-card-row">
            {recentGames.map((g, i) => {
              const idx = quickCards.length + i;
              return (
                <button
                  key={g.id}
                  data-tv-idx={idx}
                  className={`tv-card ${focusIndex === idx ? "focused" : ""}`}
                  onMouseEnter={() => {
                    onFocus(idx);
                    onBackdropChange(g.cover_url);
                  }}
                  onClick={() => onLaunchGame(g)}
                >
                  <div className="tv-card-media poster">
                    {g.cover_url ? (
                      <img src={g.cover_url} alt={g.name} />
                    ) : (
                      <Gamepad2 size={44} color="#64748b" />
                    )}
                  </div>
                  <div className="tv-card-body">
                    <div className="tv-card-title">{g.name}</div>
                    <div className="tv-card-meta">
                      {g.source === "steam" ? "Steam 库" : "本地游戏"}
                    </div>
                  </div>
                </button>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
};
