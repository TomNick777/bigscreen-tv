import React, { useMemo, useState } from "react";
import { Gamepad2, Plus, RefreshCw, Search, Trash2 } from "lucide-react";
import type { GameEntry } from "../types";

import { useBackHandler } from "../hooks/useSecondaryNav";
import { FeaturePage } from "./FeaturePage";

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

  const scanIndex = sources.length;
  const addIndex = scanIndex + 1;
  let idxCounter = addIndex + 1;

  return (
    <FeaturePage
      title="本机游戏库"
      navigationLabel="游戏来源"
      sections={sources.map(source => ({ id: source, label: source === "all" ? `全部 (${games.length})` : labels[source] }))}
      selected={sources.indexOf(filterSource)}
      onSelect={index => setFilterSource(sources[index])}
      focusIndex={focusIndex}
      onFocus={onFocus}
      actions={<>
          <label className="feature-search">
            <Search size={16} aria-hidden="true" />
            <input data-tv-search="" className="tv-input" aria-label="搜索游戏" placeholder="搜索游戏" value={query} onChange={e => setQuery(e.target.value)} />
          </label>
          <button
            data-tv-idx={scanIndex}
            className={`tv-btn ${focusIndex === scanIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(scanIndex)}
            onClick={handleScan}
            disabled={scanning}
          >
            <RefreshCw size={18} />
            {scanning ? "扫描中..." : "重新扫描游戏"}
          </button>
          <button
            data-tv-idx={addIndex}
            className={`tv-btn primary ${focusIndex === addIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(addIndex)}
            aria-expanded={showAdd}
            onClick={() => setShowAdd(!showAdd)}
          >
            <Plus size={18} />
            添加本地游戏
          </button>
      </>}
    >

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
    </FeaturePage>
  );
};
