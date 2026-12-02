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
  const [activeApp, setActiveApp] = useState<ActiveAppInfo | null>(null);
  const [volume, setVolume] = useState(0.5);
  const [showKeyboard, setShowKeyboard] = useState(false);
  const [vkBuffer, setVkBuffer] = useState("");
  const [shift, setShift] = useState(false);
  const [focusIdx, setFocusIdx] = useState(0);

  const refreshState = useCallback(async () => {
    const [appInfo, vol] = await Promise.all([api.getActiveApp(), api.getMasterVolume()]);
    setActiveApp(appInfo);
    setVolume(vol);
  }, []);

  useEffect(() => {
    const syncTheme = () => {
      void api.getConfig().then((cfg) => {
        document.documentElement.dataset.theme = cfg.theme ?? "default";
      }).catch(() => {});
    };
    syncTheme();
    refreshState();
    const timer = setInterval(refreshState, 2000);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let unlistenSettings: (() => void) | undefined;
    if (isTauriEnv()) {
      listen("overlay:open-keyboard", () => {
        if (!disposed) setShowKeyboard(true);
      }).then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      }).catch((error) => console.error("Could not listen for overlay keyboard", error));
      listen("settings:changed", () => {
        if (!disposed) syncTheme();
      }).then((fn) => {
        if (disposed) fn();
        else unlistenSettings = fn;
      }).catch(() => {});
    }
    return () => {
      disposed = true;
      clearInterval(timer);
      unlisten?.();
      unlistenSettings?.();
    };
  }, [refreshState]);

  const handleAction = useCallback(
    (action: TvAction) => {
      if (action === "menu") {
        api.toggleOverlay(false);
        return;
      }
      if (action === "back") {
        if (showKeyboard) {
          setShowKeyboard(false);
        } else {
          api.toggleOverlay(false);
        }
        return;
      }

      const currentEl = document.querySelector<HTMLElement>(`[data-ov-idx="${focusIdx}"]`);

      if (action === "left" && currentEl?.dataset.ovRole === "volume") {
        const next = Math.max(0, volume - 0.05);
        setVolume(next);
        api.setMasterVolume(next);
        return;
      }
      if (action === "right" && currentEl?.dataset.ovRole === "volume") {
        const next = Math.min(1, volume + 0.05);
        setVolume(next);
        api.setMasterVolume(next);
        return;
      }

      if (action === "up" || action === "down" || action === "left" || action === "right") {
        const nextEl = findNextFocusable(currentEl, action, "[data-ov-idx]");
        if (nextEl) {
          const nextIdx = Number(nextEl.getAttribute("data-ov-idx"));
          if (!Number.isNaN(nextIdx)) {
            setFocusIdx(nextIdx);
          }
        }
      } else if (action === "confirm") {
        currentEl?.click();
      }
    },
    [focusIdx, showKeyboard, volume]
  );

  useTvInput(handleAction);

  const sendVkBuffer = async (pressEnter: boolean) => {
    const text = vkBuffer;
    setVkBuffer("");
    setShowKeyboard(false);
    await api.commitVirtualKeyboardText(text, pressEnter);
  };

  let idx = 0;

  return (
    <div className="overlay-backdrop" onClick={() => api.toggleOverlay(false)}>
      <div className="overlay-drawer" onClick={(e) => e.stopPropagation()}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ fontSize: 22, fontWeight: 700 }}>BigScreen 控制中心</div>
          <button
            className="tv-btn"
            style={{ padding: "8px 12px" }}
            onClick={() => api.toggleOverlay(false)}
          >
            <X size={18} />
          </button>
        </div>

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
                data-ov-idx={itemIdx}
                className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
                style={{ background: "rgba(239, 68, 68, 0.25)", borderColor: "rgba(248,113,113,0.4)" }}
                onMouseEnter={() => setFocusIdx(itemIdx)}
                onClick={() => api.terminateActiveApp()}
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
              api.setMasterVolume(v);
            }}
          />
            </div>
          );
        })()}

        {activeApp?.kind === "media-player" && (
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
            {(() => {
              const i1 = idx++;
              const i2 = idx++;
              const i3 = idx++;
              const i4 = idx++;
              return (
                <>
                  <button
                    data-ov-idx={i1}
                    className={`tv-btn ${focusIdx === i1 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i1)}
                    onClick={() => api.mediaPlayerControl("pause")}
                  >
                    <Play size={16} /><Pause size={16} /> 播放/暂停
                  </button>
                  <button
                    data-ov-idx={i2}
                    className={`tv-btn ${focusIdx === i2 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i2)}
                    onClick={() => api.mediaPlayerControl("seek_relative", -15)}
                  >
                    <SkipBack size={16} /> 快退 15s
                  </button>
                  <button
                    data-ov-idx={i3}
                    className={`tv-btn ${focusIdx === i3 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i3)}
                    onClick={() => api.mediaPlayerControl("seek_relative", 15)}
                  >
                    <SkipForward size={16} /> 快进 15s
                  </button>
                  <button
                    data-ov-idx={i4}
                    className={`tv-btn ${focusIdx === i4 ? "focused" : ""}`}
                    onMouseEnter={() => setFocusIdx(i4)}
                    onClick={() => api.mediaPlayerControl("subtitles")}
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
                    data-ov-idx={cIdx}
                    className={`vk-key ${focusIdx === cIdx ? "focused" : ""}`}
                    style={{ padding: "6px 10px", fontSize: 13 }}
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
                      data-ov-idx={keyIdx}
                      className={`vk-key ${focusIdx === keyIdx ? "focused" : ""}`}
                      onClick={() => setVkBuffer((b) => b + out)}
                    >
                      {out}
                    </button>
                  );
                })}
              </div>
            ))}
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr 1fr", gap: 6 }}>
              <button
                data-ov-idx={idx++}
                className={`vk-key ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => setShift((s) => !s)}
              >
                {shift ? "小写" : "大写"}
              </button>
              <button
                data-ov-idx={idx++}
                className={`vk-key ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => setVkBuffer((b) => b + " ")}
              >
                空格
              </button>
              <button
                data-ov-idx={idx++}
                className={`vk-key ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => setVkBuffer((b) => b.slice(0, -1))}
              >
                退格
              </button>
              <button
                data-ov-idx={idx++}
                className={`vk-key ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => setVkBuffer("")}
              >
                清空
              </button>
            </div>
            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
              <button
                data-ov-idx={idx++}
                className={`tv-btn ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => sendVkBuffer(false)}
              >
                <Send size={15} /> 发送到页面
              </button>
              <button
                data-ov-idx={idx++}
                className={`tv-btn primary ${focusIdx === idx - 1 ? "focused" : ""}`}
                onClick={() => sendVkBuffer(true)}
              >
                <Send size={15} /> 发送并搜索
              </button>
            </div>
          </div>
        )}

        {/* Display Restore & Power */}
        {(() => {
          const itemIdx = idx++;
          return (
            <button
              data-ov-idx={itemIdx}
              className={`overlay-item ${focusIdx === itemIdx ? "focused" : ""}`}
              onMouseEnter={() => setFocusIdx(itemIdx)}
              onClick={() => api.restoreDesktopEnvironment()}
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
                  data-ov-idx={i1}
                  className={`tv-btn ${focusIdx === i1 ? "focused" : ""}`}
                  onMouseEnter={() => setFocusIdx(i1)}
                  onClick={() => api.exitToDesktop()}
                >
                  <LogOut size={16} /> 退出软件
                </button>
                <button
                  data-ov-idx={i2}
                  className={`tv-btn ${focusIdx === i2 ? "focused" : ""}`}
                  onMouseEnter={() => setFocusIdx(i2)}
                  onClick={() => api.systemSleep()}
                >
                  <Moon size={16} /> 休眠
                </button>
                <button
                  data-ov-idx={i3}
                  className={`tv-btn danger ${focusIdx === i3 ? "focused" : ""}`}
                  onMouseEnter={() => setFocusIdx(i3)}
                  onClick={() => api.systemShutdown()}
                >
                  <Power size={16} /> 关机
                </button>
              </>
            );
          })()}
        </div>
      </div>
    </div>
  );
};
