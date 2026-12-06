import React, { useCallback, useEffect, useState } from "react";
import {
  Keyboard,
  LogOut,
  Monitor,
  Moon,
  Pause,
  Play,
  Power,
  RotateCcw,
  Send,
  SkipBack,
  SkipForward,
  Subtitles,
  Volume2,
  X,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { api, isTauriEnv } from "../api/tauri";
import { useTvInput } from "../hooks/useTvInput";
import type { ActiveAppInfo, TvAction } from "../types";
import { findNextFocusable } from "../utils/spatialNav";

const VK_ROWS = [
  ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
  ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
  ["a", "s", "d", "f", "g", "h", "j", "k", "l", "-"],
  ["z", "x", "c", "v", "b", "n", "m", ".", "/", "@"],
];

const QUICK_CHIPS = ["4K", "HDR", "电影", "番剧", "音乐"];

export const OverlayApp: React.FC = () => {
  const [visible, setVisible] = useState(!isTauriEnv());
  const [activeApp, setActiveApp] = useState<ActiveAppInfo | null>(null);
  const [volume, setVolume] = useState(0.5);
  const [showKeyboard, setShowKeyboard] = useState(false);
  const [vkBuffer, setVkBuffer] = useState("");
  const [shift, setShift] = useState(false);
  const [focusIdx, setFocusIdx] = useState(0);
  const [confirmPower, setConfirmPower] = useState<"sleep" | "shutdown" | null>(null);
  const [statusError, setStatusError] = useState("");

  const refreshState = useCallback(async () => {
    try {
      const [appInfo, vol] = await Promise.all([api.getActiveApp(), api.getMasterVolume()]);
      setActiveApp(appInfo);
      setVolume(vol);
    } catch {
      // Ignore transient IPC refresh failures while overlay is opening/closing.
    }
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = "default";
    if (!isTauriEnv()) return;

    let disposed = false;
    let unlistenKeyboard: (() => void) | undefined;
    let unlistenVisibility: (() => void) | undefined;

    listen("overlay:open-keyboard", () => {
      if (!disposed) {
        setVisible(true);
        setShowKeyboard(true);
      }
    })
      .then((fn) => {
        if (disposed) fn();
        else unlistenKeyboard = fn;
      })
      .catch((error) => console.error("Could not listen for overlay keyboard", error));

    listen<boolean>("overlay:visibility", (event) => {
      if (disposed) return;
      const nextVisible = Boolean(event.payload);
      setVisible(nextVisible);
      setConfirmPower(null);
      setStatusError("");
      if (nextVisible) {
        setFocusIdx(0);
      } else {
        setShowKeyboard(false);
      }
    })
      .then((fn) => {
        if (disposed) fn();
        else unlistenVisibility = fn;
      })
      .catch((error) => console.error("Could not listen for overlay visibility", error));

    return () => {
      disposed = true;
      unlistenKeyboard?.();
      unlistenVisibility?.();
    };
  }, []);

  useEffect(() => {
    if (!visible) return;
    void refreshState();
    const timer = window.setInterval(() => void refreshState(), 2000);
    return () => window.clearInterval(timer);
  }, [visible, refreshState]);

  useEffect(() => {
    if (!confirmPower) return;
    const timer = window.setTimeout(() => setConfirmPower(null), 5000);
    return () => window.clearTimeout(timer);
  }, [confirmPower]);

  useEffect(() => {
    if (!visible) return;
    const el = document.querySelector<HTMLElement>(`[data-ov-idx="${focusIdx}"]`);
    if (el) {
      el.scrollIntoView({ behavior: "auto", block: "nearest", inline: "nearest" });
    } else {
      const first = document.querySelector<HTMLElement>("[data-ov-idx]");
      if (first) {
        const firstIdx = Number(first.getAttribute("data-ov-idx"));
        if (!Number.isNaN(firstIdx) && firstIdx !== focusIdx) {
          setFocusIdx(firstIdx);
        }
      }
    }
  }, [focusIdx, showKeyboard, activeApp, visible]);

  const handleAction = useCallback(
    (action: TvAction) => {
      if (action === "menu") {
        setConfirmPower(null);
        void api.toggleOverlay(false);
        return;
      }
      if (action === "back") {
        if (confirmPower) {
          setConfirmPower(null);
        } else if (showKeyboard) {
          setShowKeyboard(false);
        } else {
          void api.toggleOverlay(false);
        }
        return;
      }

      const currentEl = document.querySelector<HTMLElement>(`[data-ov-idx="${focusIdx}"]`);

      if (action === "left" && currentEl?.dataset.ovRole === "volume") {
        const next = Math.max(0, volume - 0.05);
        setVolume(next);
        void api.setMasterVolume(next);
        return;
      }
      if (action === "right" && currentEl?.dataset.ovRole === "volume") {
        const next = Math.min(1, volume + 0.05);
        setVolume(next);
        void api.setMasterVolume(next);
        return;
      }

      if (action === "up" || action === "down" || action === "left" || action === "right") {
        const nextEl = findNextFocusable(currentEl, action, "[data-ov-idx]");
        if (nextEl) {
          const nextIdx = Number(nextEl.getAttribute("data-ov-idx"));
          if (!Number.isNaN(nextIdx)) {
            setFocusIdx(nextIdx);
            setConfirmPower(null);
          }
        }
      } else if (action === "confirm") {
        currentEl?.click();
      }
    },
    [confirmPower, focusIdx, showKeyboard, volume]
  );

  useTvInput(handleAction, visible);

  const sendVkBuffer = async (pressEnter: boolean) => {
    const text = vkBuffer;
    setVkBuffer("");
    setShowKeyboard(false);
    await api.commitVirtualKeyboardText(text, pressEnter);
  };

  const handlePowerAction = async (kind: "sleep" | "shutdown") => {
    if (confirmPower !== kind) {
      setStatusError("");
      setConfirmPower(kind);
      return;
    }
    setConfirmPower(null);
    setStatusError("");
    try {
      if (kind === "sleep") {
        await api.systemSleep();
      } else {
        await api.systemShutdown();
      }
    } catch (error) {
      setStatusError(String(error));
    }
  };

  let idx = 0;

  return (
    <div className="overlay-backdrop" onClick={() => void api.toggleOverlay(false)}>
      <div className="overlay-drawer" onClick={(e) => e.stopPropagation()}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ fontSize: 22, fontWeight: 700 }}>BigScreen 控制中心</div>
          <button
            type="button"
            className="tv-btn"
            style={{ padding: "8px 12px" }}
            aria-label="关闭控制中心"
            onClick={() => void api.toggleOverlay(false)}
          >
            <X size={18} />
          </button>
        </div>

        {statusError && (
          <div
            role="alert"
            style={{
              padding: "10px 14px",
              borderRadius: 12,
              background: "rgba(239, 68, 68, 0.2)",
              border: "1px solid rgba(248, 113, 113, 0.45)",
              color: "#fecaca",
              fontSize: 14,
            }}
          >
            {statusError}
          </div>
        )}

        {/* Active App */}
        <div
          style={{
            padding: 16,
            borderRadius: 18,
            background: "rgba(59, 130, 246, 0.14)",
            border: "1px solid rgba(96, 165, 250, 0.35)",
          }}
        >
          <div style={{ fontSize: 12, color: "#93c5fd", marginBottom: 4 }}>当前运行</div>
          <div style={{ fontSize: 17, fontWeight: 700, marginBottom: activeApp ? 12 : 0 }}>
            {activeApp ? activeApp.name : "BigScreen TV 主界面"}
          </div>
          {activeApp && (activeApp.pid != null || ["web-viewer", "media-player"].includes(activeApp.kind)) && (() => {
            const itemIdx = idx++;
            return (
              <button
                type="button"
                data-ov-idx={itemIdx}
                className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
                style={{ background: "rgba(239, 68, 68, 0.25)", borderColor: "rgba(248,113,113,0.4)" }}
                onMouseEnter={() => setFocusIdx(itemIdx)}
                onClick={() =>
                  void api.terminateActiveApp().catch((error) => setStatusError(String(error)))
                }
              >
                <span>{activeApp.kind === "media-player" ? "退出播放并保存进度" : "结束当前应用并返回主界面"}</span>
                <RotateCcw size={18} />
              </button>
            );
          })()}
        </div>

        {/* Volume */}
        {(() => {
          const itemIdx = idx++;
          return (
            <div
              data-ov-idx={itemIdx}
              data-ov-role="volume"
              className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
              style={{ flexDirection: "column", alignItems: "stretch", gap: 10 }}
              onMouseEnter={() => setFocusIdx(itemIdx)}
            >
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <Volume2 size={18} /> 系统音量（左右键调节）
                </span>
                <span>{Math.round(volume * 100)}%</span>
              </div>
              <input
                type="range"
                min={0}
                max={1}
                step={0.02}
                value={volume}
                onChange={(e) => {
                  const v = parseFloat(e.target.value);
                  setVolume(v);
                  void api.setMasterVolume(v);
                }}
              />
            </div>
          );
        })()}

        {activeApp?.kind === "media-player" && (
          <div className="overlay-mpv-grid">
            {(() => {
              const i1 = idx++;
              const i2 = idx++;
              const i3 = idx++;
              const i4 = idx++;
              return (
                <>
                  <button
                    type="button"
                    data-ov-idx={i1}
                    className={`tv-btn ${focusIdx === i1 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i1)}
                    onClick={() => void api.mediaPlayerControl("pause")}
                  >
                    <Play size={16} /><Pause size={16} /> 播放/暂停
                  </button>
                  <button
                    type="button"
                    data-ov-idx={i2}
                    className={`tv-btn ${focusIdx === i2 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i2)}
                    onClick={() => void api.mediaPlayerControl("seek_relative", -15)}
                  >
                    <SkipBack size={16} /> 快退 15s
                  </button>
                  <button
                    type="button"
                    data-ov-idx={i3}
                    className={`tv-btn ${focusIdx === i3 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i3)}
                    onClick={() => void api.mediaPlayerControl("seek_relative", 15)}
                  >
                    <SkipForward size={16} /> 快进 15s
                  </button>
                  <button
                    type="button"
                    data-ov-idx={i4}
                    className={`tv-btn ${focusIdx === i4 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i4)}
                    onClick={() => void api.mediaPlayerControl("subtitles")}
                  >
                    <Subtitles size={16} /> 切换字幕
                  </button>
                </>
              );
            })()}
          </div>
        )}

        {/* Virtual Keyboard Toggle */}
        {(() => {
          const itemIdx = idx++;
          return (
            <button
              type="button"
              data-ov-idx={itemIdx}
              className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
              onMouseEnter={() => setFocusIdx(itemIdx)}
              onClick={() => setShowKeyboard((s) => !s)}
            >
              <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <Keyboard size={18} /> 大屏虚拟键盘
              </span>
              <span>{showKeyboard ? "收起" : "展开"}</span>
            </button>
          );
        })()}

        {showKeyboard && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <input
              className="tv-input"
              placeholder="输入文本后点击发送..."
              value={vkBuffer}
              onChange={(e) => setVkBuffer(e.target.value)}
            />
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              {QUICK_CHIPS.map((chip) => {
                const cIdx = idx++;
                return (
                  <button
                    key={chip}
                    type="button"
                    data-ov-idx={cIdx}
                    className={`vk-key ${focusIdx === cIdx ? "focused" : ""}`}
                    style={{ padding: "6px 10px", fontSize: 13 }}
                    onMouseEnter={() => setFocusIdx(cIdx)}
                    onClick={() => setVkBuffer((b) => b + chip)}
                  >
                    {chip}
                  </button>
                );
              })}
            </div>
            {VK_ROWS.map((row, rIdx) => (
              <div key={rIdx} className="vk-grid">
                {row.map((ch) => {
                  const out = shift ? ch.toUpperCase() : ch;
                  const keyIdx = idx++;
                  return (
                    <button
                      key={ch}
                      type="button"
                      data-ov-idx={keyIdx}
                      className={`vk-key ${focusIdx === keyIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(keyIdx)}
                      onClick={() => setVkBuffer((b) => b + out)}
                    >
                      {out}
                    </button>
                  );
                })}
              </div>
            ))}
            {(() => {
              const shiftIdx = idx++;
              const spaceIdx = idx++;
              const backIdx = idx++;
              const clearIdx = idx++;
              const sendIdx = idx++;
              const searchIdx = idx++;
              return (
                <>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr 1fr", gap: 6 }}>
                    <button
                      type="button"
                      data-ov-idx={shiftIdx}
                      className={`vk-key ${focusIdx === shiftIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(shiftIdx)}
                      onClick={() => setShift((s) => !s)}
                    >
                      {shift ? "小写" : "大写"}
                    </button>
                    <button
                      type="button"
                      data-ov-idx={spaceIdx}
                      className={`vk-key ${focusIdx === spaceIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(spaceIdx)}
                      onClick={() => setVkBuffer((b) => b + " ")}
                    >
                      空格
                    </button>
                    <button
                      type="button"
                      data-ov-idx={backIdx}
                      className={`vk-key ${focusIdx === backIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(backIdx)}
                      onClick={() => setVkBuffer((b) => b.slice(0, -1))}
                    >
                      退格
                    </button>
                    <button
                      type="button"
                      data-ov-idx={clearIdx}
                      className={`vk-key ${focusIdx === clearIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(clearIdx)}
                      onClick={() => setVkBuffer("")}
                    >
                      清空
                    </button>
                  </div>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                    <button
                      type="button"
                      data-ov-idx={sendIdx}
                      className={`tv-btn ${focusIdx === sendIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(sendIdx)}
                      onClick={() => void sendVkBuffer(false)}
                    >
                      <Send size={15} /> 发送到页面
                    </button>
                    <button
                      type="button"
                      data-ov-idx={searchIdx}
                      className={`tv-btn primary ${focusIdx === searchIdx ? "focused" : ""}`}
                      onMouseEnter={() => setFocusIdx(searchIdx)}
                      onClick={() => void sendVkBuffer(true)}
                    >
                      <Send size={15} /> 发送并搜索
                    </button>
                  </div>
                </>
              );
            })()}
          </div>
        )}

        {/* Display Restore & Power */}
        {(() => {
          const itemIdx = idx++;
          return (
            <button
              type="button"
              data-ov-idx={itemIdx}
              className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
              onMouseEnter={() => setFocusIdx(itemIdx)}
              onClick={() =>
                void api
                  .restoreDesktopEnvironment()
                  .then(() => setStatusError(""))
                  .catch((error) => setStatusError(String(error)))
              }
            >
              <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <Monitor size={18} /> 恢复桌面显示器与音频
              </span>
            </button>
          );
        })()}

        <div className="overlay-power-actions">
          {(() => {
            const i1 = idx++;
            const i2 = idx++;
            const i3 = idx++;
            return (
              <>
                <button
                  type="button"
                  data-ov-idx={i1}
                  className={`tv-btn ${focusIdx === i1 ? "focused" : ""}`}
                  onMouseEnter={() => {
                    setFocusIdx(i1);
                    setConfirmPower(null);
                  }}
                  onClick={() => void api.exitToDesktop()}
                >
                  <LogOut size={16} /> 退出软件
                </button>
                <button
                  type="button"
                  data-ov-idx={i2}
                  className={`tv-btn ${confirmPower === "sleep" ? "tv-confirm-danger" : ""} ${focusIdx === i2 ? "focused" : ""}`}
                  onMouseEnter={() => setFocusIdx(i2)}
                  onClick={() => void handlePowerAction("sleep")}
                >
                  <Moon size={16} /> {confirmPower === "sleep" ? "再次确认休眠" : "休眠"}
                </button>
                <button
                  type="button"
                  data-ov-idx={i3}
                  className={`tv-btn danger ${confirmPower === "shutdown" ? "tv-confirm-danger" : ""} ${focusIdx === i3 ? "focused" : ""}`}
                  onMouseEnter={() => setFocusIdx(i3)}
                  onClick={() => void handlePowerAction("shutdown")}
                >
                  <Power size={16} /> {confirmPower === "shutdown" ? "再次确认关机" : "关机"}
                </button>
              </>
            );
          })()}
        </div>
      </div>
    </div>
  );
};
