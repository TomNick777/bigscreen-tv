import React, { useMemo, useState } from "react";
import { Gamepad2, Plus, RefreshCw, Search, Trash2 } from "lucide-react";
import type { GameEntry } from "../types";

import { useBackHandler, useSecondaryNav } from "../hooks/useSecondaryNav";

const sources = ["all", "steam", "custom"] as const;
const labels = { all: "全部", steam: "Steam", custom: "自定义" };

interface GamesViewProps {
  focusIndex: number;
  games: GameEntry[];
  onFocus: (idx: number) => void;
  onScanSteam: () => Promise<void>;
  onLaunchGame: (g: GameEntry) => void;
  onAddCustomGame: (name: string, exePath: string, args?: string) => Promise<void>;
  onRemoveCustomGame: (id: string) => Promise<void>;
  onBackdropChange: (url: string | null) => void;
}

export const GamesView: React.FC<GamesViewProps> = ({
  focusIndex,
  games,
  onFocus,
  onScanSteam,
  onLaunchGame,
  onAddCustomGame,
  onRemoveCustomGame,
  onBackdropChange,
}) => {
  const [showAdd, setShowAdd] = useState(false);
  const [name, setName] = useState("");
  const [exePath, setExePath] = useState("");
  const [args, setArgs] = useState("");
  const [scanning, setScanning] = useState(false);
  const [filterSource, setFilterSource] = useState<typeof sources[number]>("all");
  const [query, setQuery] = useState("");

  useSecondaryNav(sources.length, sources.indexOf(filterSource), (index) => {
    setFilterSource(sources[index]);
    onFocus(0);
  });

  useBackHandler(() => {
    if (showAdd) {
      setShowAdd(false);
      return true;
    }
    if (query) {
      setQuery("");
      onFocus(0);
      return true;
    }
    return false;
  });

  const filteredGames = useMemo(() => {
    const q = query.trim().toLowerCase();
    return games.filter((g) => {
      if (filterSource !== "all" && g.source !== filterSource) return false;
      if (q && !g.name.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [games, filterSource, query]);

  const handleScan = async () => {
    setScanning(true);
    try {
      await onScanSteam();
    } finally {
      setScanning(false);
    }
  };

  const handleAdd = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !exePath.trim()) return;
    await onAddCustomGame(name.trim(), exePath.trim(), args.trim() || undefined);
    setName("");
    setExePath("");
    setArgs("");
    setShowAdd(false);
  };

  let idxCounter = 0;

  return (
    <div>
      <div className="tv-page-heading">
        <div>
          <h2 style={{ margin: 0, fontSize: 28 }}>本机游戏库</h2>
          <p style={{ margin: "6px 0 0", color: "var(--text-secondary)" }}>
            扫描已安装的 Steam 游戏，也可以手动添加本地游戏。
          </p>
        </div>
        <div className="tv-page-actions">
          <button
            data-tv-idx={idxCounter++}
            className={`tv-btn ${focusIndex === idxCounter - 1 ? "focused" : ""}`}
            onMouseEnter={() => onFocus(0)}
            onClick={handleScan}
            disabled={scanning}
          >
            <RefreshCw size={18} />
            {scanning ? "扫描中..." : "重新扫描游戏"}
          </button>
          <button
            data-tv-idx={idxCounter++}
            className={`tv-btn primary ${focusIndex === idxCounter - 1 ? "focused" : ""}`}
            onMouseEnter={() => onFocus(1)}
            onClick={() => setShowAdd(!showAdd)}
          >
            <Plus size={18} />
            添加本地游戏
          </button>
        </div>
      </div>

      {/* Filter & Search Bar */}
      <div className="tv-filter-bar">
        {sources.map((source) => (
          <button
            key={source}
            type="button"
            aria-current={filterSource === source ? "page" : undefined}
            className={`tv-btn ${filterSource === source ? "primary" : ""}`}
            style={{ padding: "8px 18px", fontSize: 14 }}
            onClick={() => {
              setFilterSource(source);
              onFocus(0);
            }}
          >
            {source === "all" ? `全部 (${games.length})` : labels[source]}
          </button>
        ))}
        <div style={{ position: "relative", flex: "1 1 166px", maxWidth: 320, marginLeft: "auto" }}>
          <Search size={16} style={{ position: "absolute", left: 12, top: 13, color: "var(--text-secondary)" }} />
          <input
            data-tv-search=""
            className="tv-input"
            aria-label="搜索游戏"
            style={{ paddingLeft: 36 }}
            placeholder="搜索游戏..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>

      {showAdd && (
        <form className="tv-panel" onSubmit={handleAdd}>
          <div className="tv-form-grid">
            <label>
              <span className="tv-field-label">游戏名称</span>
              <input
                className="tv-input"
                placeholder="例如：黑神话：悟空"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">可执行文件路径 (.exe)</span>
              <input
                className="tv-input"
                placeholder="D:\Games\MyGame\game.exe"
                value={exePath}
                onChange={(e) => setExePath(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">启动参数（可选）</span>
              <input
                className="tv-input"
                placeholder="-fullscreen"
                value={args}
                onChange={(e) => setArgs(e.target.value)}
              />
            </label>
            <button type="submit" className="tv-btn primary">保存</button>
          </div>
        </form>
      )}

      {filteredGames.length === 0 ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Gamepad2 size={48} color="#64748b" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>没有匹配的游戏</div>
          <div style={{ color: "var(--text-secondary)" }}>
            点击上方“重新扫描游戏”或“添加本地游戏”
          </div>
        </div>
      ) : (
        <div className="tv-card-row tv-poster-grid">
          {filteredGames.map((g) => {
            const idx = idxCounter++;
            return (
              <div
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
                    <Gamepad2 size={46} color="#64748b" />
                  )}
                  {g.source === "custom" && (
                    <button
                      title="删除"
                      onClick={(e) => {
                        e.stopPropagation();
                        onRemoveCustomGame(g.id);
                      }}
                      style={{
                        position: "absolute",
                        top: 10,
                        right: 10,
                        background: "rgba(0,0,0,0.65)",
                        border: "none",
                        borderRadius: 10,
                        padding: 8,
                        color: "#fca5a5",
                        cursor: "pointer",
                      }}
                    >
                      <Trash2 size={16} />
                    </button>
                  )}
                </div>
                <div className="tv-card-body">
                  <div className="tv-card-title">{g.name}</div>
                  <div className="tv-card-meta">
                    {labels[g.source]}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};
