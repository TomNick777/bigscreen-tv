import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { Gamepad2, Pencil, Plus, RefreshCw, Search, Star, Trash2, X } from "lucide-react";
import { isTauriEnv } from "../api/tauri";
import type { GameEntry } from "../types";
import { gameKey, readActivity } from "../utils/activity";
import { useBackHandler, useSecondaryNav } from "../hooks/useSecondaryNav";

const sources = ["all", "steam", "custom"] as const;
const sourceLabels = { all: "全部", steam: "Steam", custom: "自定义" };

const sortOptions = [
  { id: "recent", label: "最近游玩" },
  { id: "favorite", label: "收藏优先" },
  { id: "name", label: "名称 A-Z" },
] as const;
type SortMode = (typeof sortOptions)[number]["id"];

function resolveCoverUrl(raw: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/^(https?:|data:|asset:|blob:)/i.test(trimmed)) return trimmed;
  return isTauriEnv() ? convertFileSrc(trimmed) : trimmed;
}

function steamHeaderFallback(game: GameEntry): string | null {
  if (game.source !== "steam" || !game.id.startsWith("steam_")) return null;
  const appId = game.id.slice("steam_".length);
  return appId ? `https://cdn.cloudflare.steamstatic.com/steam/apps/${appId}/header.jpg` : null;
}

function formatLastPlayed(timestampMs: number): string | null {
  if (!timestampMs || timestampMs <= 0) return null;
  const diffSec = Math.max(0, Math.floor((Date.now() - timestampMs) / 1000));
  if (diffSec < 3600) return "刚刚玩过";
  if (diffSec < 86_400) return `${Math.floor(diffSec / 3600)} 小时前游玩`;
  const days = Math.floor(diffSec / 86_400);
  if (days < 30) return `${days} 天前游玩`;
  return new Date(timestampMs).toLocaleDateString("zh-CN");
}

export interface GamesViewProps {
  focusIndex: number;
  games: GameEntry[];
  favoriteGameIds?: string[];
  onFocus: (idx: number) => void;
  onScanSteam: () => Promise<void>;
  onLaunchGame: (g: GameEntry) => void;
  onAddCustomGame: (name: string, exePath: string, args?: string, coverUrl?: string) => Promise<void>;
  onUpdateCustomGame?: (id: string, name: string, exePath: string, args?: string, coverUrl?: string) => Promise<void>;
  onRemoveCustomGame: (id: string) => Promise<void>;
  onToggleFavoriteGame?: (gameId: string) => Promise<void>;
  onBackdropChange: (url: string | null) => void;
}

export const GamesView: React.FC<GamesViewProps> = ({
  focusIndex,
  games,
  favoriteGameIds,
  onFocus,
  onScanSteam,
  onLaunchGame,
  onAddCustomGame,
  onUpdateCustomGame,
  onRemoveCustomGame,
  onToggleFavoriteGame,
  onBackdropChange,
}) => {
  const [formMode, setFormMode] = useState<"closed" | "add" | "edit">("closed");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [exePath, setExePath] = useState("");
  const [args, setArgs] = useState("");
  const [coverUrl, setCoverUrl] = useState("");
  const [formError, setFormError] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const [scanning, setScanning] = useState(false);
  const [filterSource, setFilterSource] = useState<(typeof sources)[number]>("all");
  const [sortMode, setSortMode] = useState<SortMode>("recent");
  const [query, setQuery] = useState("");
  const [activity, setActivity] = useState(readActivity);
  const [localFavorites, setLocalFavorites] = useState<string[]>(favoriteGameIds ?? []);
  const [selectedGameId, setSelectedGameId] = useState<string | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);
  const confirmTimer = useRef<number | null>(null);
  const [coverStage, setCoverStage] = useState<Record<string, number>>({});

  useEffect(() => {
    if (favoriteGameIds !== undefined) {
      setLocalFavorites(favoriteGameIds);
    }
  }, [favoriteGameIds]);

  const favorites = useMemo(() => new Set(favoriteGameIds ?? localFavorites), [favoriteGameIds, localFavorites]);

  useEffect(() => {
    const refresh = () => setActivity(readActivity());
    window.addEventListener("big-activity", refresh);
    return () => window.removeEventListener("big-activity", refresh);
  }, []);

  useEffect(() => () => {
    if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
  }, []);

  const closeForm = useCallback(() => {
    setFormMode("closed");
    setEditingId(null);
    setName("");
    setExePath("");
    setArgs("");
    setCoverUrl("");
    setFormError("");
  }, []);

  const openAddForm = useCallback(() => {
    if (formMode === "add") {
      closeForm();
      return;
    }
    setEditingId(null);
    setName("");
    setExePath("");
    setArgs("");
    setCoverUrl("");
    setFormError("");
    setFormMode("add");
  }, [closeForm, formMode]);

  const openEditForm = useCallback((game: GameEntry) => {
    setEditingId(game.id);
    setName(game.name);
    setExePath(game.launch_target);
    setArgs(game.args ?? "");
    setCoverUrl(game.cover_url ?? "");
    setFormError("");
    setFormMode("edit");
  }, []);

  const sourceIdx = sources.indexOf(filterSource);
  useSecondaryNav(sources.length, sourceIdx, (next) => {
    setFilterSource(sources[next]);
    onFocus(next);
  });

  useBackHandler(() => {
    if (formMode !== "closed") {
      closeForm();
      return true;
    }
    if (query) {
      setQuery("");
      onFocus(0);
      return true;
    }
    return false;
  });

  const lastPlayedMs = useCallback((g: GameEntry) => {
    return Math.max((g.last_played_at ?? 0) * 1000, activity[gameKey(g.id)] ?? 0);
  }, [activity]);

  const filteredGames = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = games.filter((g) => {
      if (filterSource !== "all" && g.source !== filterSource) return false;
      if (q && !g.name.toLowerCase().includes(q)) return false;
      return true;
    });
    return [...list].sort((a, b) => {
      if (sortMode === "favorite") {
        const favDiff = Number(favorites.has(b.id)) - Number(favorites.has(a.id));
        if (favDiff !== 0) return favDiff;
        const recentDiff = lastPlayedMs(b) - lastPlayedMs(a);
        if (recentDiff !== 0) return recentDiff;
        return a.name.localeCompare(b.name, "zh-CN");
      }
      if (sortMode === "recent") {
        const recentDiff = lastPlayedMs(b) - lastPlayedMs(a);
        if (recentDiff !== 0) return recentDiff;
        const favDiff = Number(favorites.has(b.id)) - Number(favorites.has(a.id));
        if (favDiff !== 0) return favDiff;
        return a.name.localeCompare(b.name, "zh-CN");
      }
      return a.name.localeCompare(b.name, "zh-CN");
    });
  }, [games, filterSource, query, sortMode, favorites, lastPlayedMs]);

  const handleScan = async () => {
    setScanning(true);
    try {
      await onScanSteam();
    } finally {
      setScanning(false);
    }
  };

  const handleSubmitForm = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmedName = name.trim();
    const trimmedExe = exePath.trim();
    if (!trimmedName || !trimmedExe) {
      setFormError("请填写游戏名称和可执行文件路径。");
      return;
    }
    setSubmitting(true);
    setFormError("");
    try {
      const trimmedArgs = args.trim() || undefined;
      const trimmedCover = coverUrl.trim() || undefined;
      if (formMode === "edit" && editingId) {
        if (onUpdateCustomGame) {
          await onUpdateCustomGame(editingId, trimmedName, trimmedExe, trimmedArgs, trimmedCover);
        } else if (isTauriEnv()) {
          await invoke("update_custom_game", {
            id: editingId,
            name: trimmedName,
            exePath: trimmedExe,
            args: trimmedArgs ?? null,
            coverUrl: trimmedCover ?? null,
          });
          await onScanSteam();
        }
      } else {
        await onAddCustomGame(trimmedName, trimmedExe, trimmedArgs, trimmedCover);
      }
      closeForm();
    } catch (error) {
      setFormError(String(error).replace(/^Error: /, ""));
    } finally {
      setSubmitting(false);
    }
  };

  const handleToggleFavorite = async (gameId: string) => {
    if (onToggleFavoriteGame) {
      await onToggleFavoriteGame(gameId);
      return;
    }
    if (isTauriEnv()) {
      try {
        const updated = await invoke<string[]>("toggle_favorite_game", { gameId });
        setLocalFavorites(updated);
      } catch {
        // Ignore when command isn't registered yet.
      }
    } else {
      setLocalFavorites(prev => (prev.includes(gameId) ? prev.filter(id => id !== gameId) : [...prev, gameId]));
    }
  };

  const handleRemoveWithConfirm = (gameId: string) => {
    if (confirmRemoveId === gameId) {
      if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
      confirmTimer.current = null;
      setConfirmRemoveId(null);
      void onRemoveCustomGame(gameId);
      return;
    }
    if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
    setConfirmRemoveId(gameId);
    confirmTimer.current = window.setTimeout(() => {
      setConfirmRemoveId(prev => (prev === gameId ? null : prev));
      confirmTimer.current = null;
    }, 5000);
  };

  const effectiveCover = useCallback((game: GameEntry): string | null => {
    const stage = coverStage[game.id] ?? 0;
    if (stage === 0) return resolveCoverUrl(game.cover_url);
    if (stage === 1) {
      const fb = steamHeaderFallback(game);
      return fb && fb !== game.cover_url ? fb : null;
    }
    return null;
  }, [coverStage]);

  const handleCoverError = useCallback((game: GameEntry) => {
    setCoverStage(prev => {
      const current = prev[game.id] ?? 0;
      const next = current === 0 && steamHeaderFallback(game) && steamHeaderFallback(game) !== game.cover_url ? 1 : 2;
      if (current === next) return prev;
      return { ...prev, [game.id]: next };
    });
  }, []);

  // Stable index bands prevent card indices from shifting when switching between
  // Steam/custom games or opening the add/edit form.
  const scanIndex = sources.length;
  const addIndex = scanIndex + 1;
  const sortIndices = sortOptions.map((_, i) => addIndex + 1 + i);

  const showForm = formMode !== "closed";
  const formNameIdx = 40;
  const formExeIdx = 41;
  const formArgsIdx = 42;
  const formCoverIdx = 43;
  const formSubmitIdx = 44;
  const formCancelIdx = 45;

  const heroLaunchIdx = 20;
  const heroFavIdx = 21;
  const heroEditIdx = 22;
  const heroRemoveIdx = 23;

  const firstCardIdx = 100;
  const focusedCardOffset = focusIndex - firstCardIdx;
  const focusedCardGame =
    focusedCardOffset >= 0 && focusedCardOffset < filteredGames.length
      ? filteredGames[focusedCardOffset]
      : undefined;

  useEffect(() => {
    if (focusedCardGame && focusedCardGame.id !== selectedGameId) {
      setSelectedGameId(focusedCardGame.id);
    }
  }, [focusedCardGame, selectedGameId]);

  const activeGame =
    focusedCardGame ??
    (selectedGameId ? filteredGames.find(g => g.id === selectedGameId) : undefined) ??
    filteredGames[0];
  const activeCoverUrl = activeGame ? effectiveCover(activeGame) : null;
  const activePlayedText = activeGame ? formatLastPlayed(lastPlayedMs(activeGame)) : null;

  useEffect(() => {
    onBackdropChange(activeCoverUrl);
  }, [activeGame?.id, activeCoverUrl, onBackdropChange]);

  return (
    <div className="ps5-games-stage">
      <div className="feature-toolbar">
        <nav className="feature-nav" aria-label="游戏来源">
          {sources.map((source, index) => (
            <button
              key={source}
              type="button"
              aria-current={filterSource === source ? "true" : undefined}
              data-tv-idx={index}
              className={focusIndex === index ? "focused" : undefined}
              onMouseEnter={() => onFocus(index)}
              onFocus={() => onFocus(index)}
              onClick={() => { setFilterSource(source); onFocus(index); }}
            >
              {source === "all" ? `全部 (${games.length})` : sourceLabels[source]}
            </button>
          ))}
        </nav>
        <div className="feature-actions">
          <label className="feature-search">
            <Search size={16} aria-hidden="true" />
            <input data-tv-search="" className="tv-input" aria-label="搜索游戏" placeholder="搜索游戏" value={query} onChange={e => setQuery(e.target.value)} />
          </label>
          <button
            type="button"
            data-tv-idx={scanIndex}
            className={`tv-btn ${focusIndex === scanIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(scanIndex)}
            onFocus={() => onFocus(scanIndex)}
            onClick={handleScan}
            disabled={scanning}
          >
            <RefreshCw size={16} />
            {scanning ? "扫描中..." : "重新扫描"}
          </button>
          <button
            type="button"
            data-tv-idx={addIndex}
            className={`tv-btn ${focusIndex === addIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(addIndex)}
            onFocus={() => onFocus(addIndex)}
            aria-expanded={showForm}
            onClick={openAddForm}
          >
            <Plus size={16} />
            添加游戏
          </button>
        </div>
      </div>

      <div className="tv-filter-bar" role="group" aria-label="游戏排序">
        {sortOptions.map((opt, i) => {
          const idx = sortIndices[i];
          const active = sortMode === opt.id;
          return (
            <button
              key={opt.id}
              type="button"
              data-tv-idx={idx}
              aria-pressed={active}
              className={`tv-pill-chip ${active ? "active" : ""} ${focusIndex === idx ? "focused" : ""}`}
              onMouseEnter={() => onFocus(idx)}
              onFocus={() => onFocus(idx)}
              onClick={() => setSortMode(opt.id)}
            >
              {opt.label}
            </button>
          );
        })}
      </div>

      {showForm && (
        <form className="tv-panel" onSubmit={handleSubmitForm}>
          <div style={{ fontSize: 16, fontWeight: 700, marginBottom: 12 }}>
            {formMode === "edit" ? "编辑自定义游戏" : "添加自定义游戏"}
          </div>
          <div className="tv-form-grid">
            <label>
              <span className="tv-field-label">游戏名称</span>
              <input
                data-tv-idx={formNameIdx}
                className={`tv-input ${focusIndex === formNameIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formNameIdx)}
                onFocus={() => onFocus(formNameIdx)}
                placeholder="例如：黑神话：悟空"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">可执行文件路径 (.exe)</span>
              <input
                data-tv-idx={formExeIdx}
                className={`tv-input ${focusIndex === formExeIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formExeIdx)}
                onFocus={() => onFocus(formExeIdx)}
                placeholder="D:\Games\MyGame\game.exe"
                value={exePath}
                onChange={(e) => setExePath(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">启动参数（可选）</span>
              <input
                data-tv-idx={formArgsIdx}
                className={`tv-input ${focusIndex === formArgsIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formArgsIdx)}
                onFocus={() => onFocus(formArgsIdx)}
                placeholder="-fullscreen"
                value={args}
                onChange={(e) => setArgs(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">封面图片路径或 URL（可选）</span>
              <input
                data-tv-idx={formCoverIdx}
                className={`tv-input ${focusIndex === formCoverIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formCoverIdx)}
                onFocus={() => onFocus(formCoverIdx)}
                placeholder="D:\Covers\game.jpg 或 https://..."
                value={coverUrl}
                onChange={(e) => setCoverUrl(e.target.value)}
              />
            </label>
            <div className="tv-page-actions">
              <button
                type="submit"
                data-tv-idx={formSubmitIdx}
                disabled={submitting}
                className={`tv-btn primary ${focusIndex === formSubmitIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formSubmitIdx)}
                onFocus={() => onFocus(formSubmitIdx)}
              >
                {submitting ? "保存中…" : "保存"}
              </button>
              <button
                type="button"
                data-tv-idx={formCancelIdx}
                className={`tv-btn ${focusIndex === formCancelIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(formCancelIdx)}
                onFocus={() => onFocus(formCancelIdx)}
                onClick={closeForm}
              >
                <X size={16} /> 取消
              </button>
            </div>
          </div>
          {formError && <p role="alert" style={{ color: "#fca5a5", margin: "10px 0 0" }}>{formError}</p>}
        </form>
      )}

      {filteredGames.length === 0 ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Gamepad2 size={48} color="#64748b" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>没有匹配的游戏</div>
          <div style={{ color: "var(--text-secondary)" }}>点击上方“重新扫描”或“添加游戏”</div>
        </div>
      ) : (
        <>
          {activeGame && (
            <div className="ps5-games-hero">
              <span className="ps5-home-hero-badge">
                {sourceLabels[activeGame.source]}
                {favorites.has(activeGame.id) ? " · 已收藏" : ""}
                {activePlayedText ? ` · ${activePlayedText}` : ""}
              </span>
              <h1 className="ps5-home-hero-title">{activeGame.name}</h1>
              <div className="ps5-hero-actions">
                <button
                  type="button"
                  data-tv-idx={heroLaunchIdx}
                  className={`tv-btn primary ${focusIndex === heroLaunchIdx ? "focused" : ""}`}
                  onMouseEnter={() => onFocus(heroLaunchIdx)}
                  onFocus={() => onFocus(heroLaunchIdx)}
                  onClick={() => onLaunchGame(activeGame)}
                >
                  立即启动
                </button>
                <button
                  type="button"
                  data-tv-idx={heroFavIdx}
                  className={`tv-btn ${focusIndex === heroFavIdx ? "focused" : ""}`}
                  onMouseEnter={() => onFocus(heroFavIdx)}
                  onFocus={() => onFocus(heroFavIdx)}
                  onClick={() => void handleToggleFavorite(activeGame.id)}
                >
                  <Star size={16} fill={favorites.has(activeGame.id) ? "currentColor" : "none"} />
                  {favorites.has(activeGame.id) ? "取消收藏" : "收藏"}
                </button>
                {activeGame.source === "custom" && heroEditIdx >= 0 && (
                  <button
                    type="button"
                    data-tv-idx={heroEditIdx}
                    className={`tv-btn ${focusIndex === heroEditIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(heroEditIdx)}
                    onFocus={() => onFocus(heroEditIdx)}
                    onClick={() => openEditForm(activeGame)}
                  >
                    <Pencil size={16} /> 编辑
                  </button>
                )}
                {activeGame.source === "custom" && heroRemoveIdx >= 0 && (
                  <button
                    type="button"
                    data-tv-idx={heroRemoveIdx}
                    className={`tv-btn danger ${confirmRemoveId === activeGame.id ? "tv-confirm-danger" : ""} ${focusIndex === heroRemoveIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(heroRemoveIdx)}
                    onFocus={() => onFocus(heroRemoveIdx)}
                    onClick={() => handleRemoveWithConfirm(activeGame.id)}
                  >
                    <Trash2 size={16} />
                    {confirmRemoveId === activeGame.id ? "再次确认移除" : "移除自定义游戏"}
                  </button>
                )}
              </div>
            </div>
          )}

          <div className="ps5-games-strip" data-tv-horizontal-row="">
            {filteredGames.map((g, i) => {
              const idx = firstCardIdx + i;
              const src = effectiveCover(g);
              const isFav = favorites.has(g.id);
              return (
                <button
                  key={g.id}
                  type="button"
                  data-tv-idx={idx}
                  className={`tv-card ps5-poster-tile ${focusIndex === idx ? "focused" : ""}`}
                  onMouseEnter={() => {
                    onFocus(idx);
                    setSelectedGameId(g.id);
                  }}
                  onFocus={() => {
                    onFocus(idx);
                    setSelectedGameId(g.id);
                  }}
                  onClick={() => onLaunchGame(g)}
                >
                  <div className="tv-card-media poster">
                    {src ? (
                      <img
                        src={src}
                        alt={g.name}
                        loading="lazy"
                        decoding="async"
                        onError={() => handleCoverError(g)}
                      />
                    ) : (
                      <Gamepad2 size={46} color="#64748b" />
                    )}
                  </div>
                  <div className="ps5-tile-overlay">
                    <div className="tv-card-title">{g.name}</div>
                    <div className="tv-card-meta">
                      {isFav ? "★ " : ""}
                      {sourceLabels[g.source]}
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
