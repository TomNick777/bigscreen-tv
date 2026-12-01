import React from "react";
import { PlaySquare, Tv } from "lucide-react";
import type { AppConfig } from "../types";

interface OnlineVideoViewProps {
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onOpenBilibili: () => void;
  onOpenYouTube: () => void;
  onToggleBilibiliMode: () => void;
}

export const OnlineVideoView: React.FC<OnlineVideoViewProps> = ({
  focusIndex,
  config,
  onFocus,
  onOpenBilibili,
  onOpenYouTube,
  onToggleBilibiliMode,
}) => {
  return (
    <div>
      <h2 style={{ margin: "0 0 6px", fontSize: 28 }}>在线视频</h2>
      <p style={{ margin: "0 0 24px", color: "var(--text-secondary)" }}>
        针对电视大屏与手柄交互专门优化，按 Home 键可随时呼出虚拟键盘进行搜索
      </p>

      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 24, marginBottom: 24 }}>
        <button
          data-tv-idx={0}
          className={`tv-card ${focusIndex === 0 ? "focused" : ""}`}
          onMouseEnter={() => onFocus(0)}
          onClick={onOpenBilibili}
        >
          <div
            className="tv-card-media"
            style={{ background: "linear-gradient(135deg, #4b1830 0%, #151926 100%)", aspectRatio: "16/8" }}
          >
            <Tv size={64} color="#fb7299" />
          </div>
          <div className="tv-card-body" style={{ padding: 24 }}>
            <div className="tv-card-title" style={{ fontSize: 24 }}>哔哩哔哩 Bilibili</div>
            <div className="tv-card-meta" style={{ fontSize: 15, marginTop: 6 }}>
              当前模式：{config.bilibili_mode === "wiliwili" ? "wiliwili 原生手柄客户端" : "全屏网页版（左摇杆光标 · 右摇杆滚轮 · A 点击 · X 全屏）"}
            </div>
          </div>
        </button>

        <button
          data-tv-idx={1}
          className={`tv-card ${focusIndex === 1 ? "focused" : ""}`}
          onMouseEnter={() => onFocus(1)}
          onClick={onOpenYouTube}
        >
          <div
            className="tv-card-media"
            style={{ background: "linear-gradient(135deg, #4f1418 0%, #151926 100%)", aspectRatio: "16/8" }}
          >
            <PlaySquare size={64} color="#ff4444" />
          </div>
          <div className="tv-card-body" style={{ padding: 24 }}>
            <div className="tv-card-title" style={{ fontSize: 24 }}>YouTube TV</div>
            <div className="tv-card-meta" style={{ fontSize: 15, marginTop: 6 }}>
              Smart TV 客厅界面（方向键 / 左摇杆导航 · A 确认 · B 返回）
            </div>
          </div>
        </button>
      </div>

      <div className="tv-panel" style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <div>
          <div style={{ fontSize: 17, fontWeight: 600 }}>B站启动模式切换</div>
          <div style={{ fontSize: 14, color: "var(--text-secondary)", marginTop: 4 }}>
            支持全屏网页版（功能完整，自带手柄光标映射）或开源原生客户端 wiliwili
          </div>
        </div>
        <button
          data-tv-idx={2}
          className={`tv-btn ${focusIndex === 2 ? "focused" : ""}`}
          onMouseEnter={() => onFocus(2)}
          onClick={onToggleBilibiliMode}
        >
          当前：{config.bilibili_mode === "wiliwili" ? "wiliwili 客户端" : "全屏网页版"}（点击切换）
        </button>
      </div>
    </div>
  );
};
