import { recordActivity, streamKey } from "../utils/activity";
import React, { useCallback, useEffect, useState } from "react";
import { Monitor, Play, Plus, Power, RefreshCw, Trash2, Wifi } from "lucide-react";
import { api } from "../api/tauri";
import type { AppConfig, StreamingHost } from "../types";

interface StreamingViewProps {
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig) => Promise<void>;
  onNotify: (msg: string) => void;
}

export const StreamingView: React.FC<StreamingViewProps> = ({
  focusIndex,
  config,
  onFocus,
  onSaveConfig,
  onNotify,
}) => {
  const [showAdd, setShowAdd] = useState(false);
  const [name, setName] = useState("");
  const [ip, setIp] = useState("");
  const [mac, setMac] = useState("");
  const [moonlightHost, setMoonlightHost] = useState("");
  const [onlineMap, setOnlineMap] = useState<Record<string, boolean>>({});

  const refreshOnline = useCallback(async () => {
    const entries = await Promise.all(
      config.streaming_hosts.map(async (h) => [h.id, await api.checkHostOnline(h.ip)] as const)
    );
    const map: Record<string, boolean> = {};
    for (const [id, ok] of entries) map[id] = ok;
    setOnlineMap(map);
  }, [config.streaming_hosts]);

  useEffect(() => {
    refreshOnline();
    const timer = setInterval(refreshOnline, 8000);
    return () => clearInterval(timer);
  }, [refreshOnline]);

  const handleAddHost = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !ip.trim()) return;
    const host: StreamingHost = {
      id: `host_${Date.now()}`,
      name: name.trim(),
      ip: ip.trim(),
      mac: mac.trim(),
      moonlight_host: moonlightHost.trim() || ip.trim(),
      apps: [],
    };
    await onSaveConfig({
      ...config,
      streaming_hosts: [...config.streaming_hosts, host],
    });
    setName("");
    setIp("");
    setMac("");
    setMoonlightHost("");
    setShowAdd(false);
    onNotify(`已添加串流主机：${host.name}`);
  };

  const handleWake = async (host: StreamingHost) => {
    if (!host.mac) {
      onNotify("该主机未配置 MAC 地址");
      return;
    }
    try {
      await api.wakeOnLan(host.mac);
      onNotify(`已向 ${host.name} (${host.mac}) 发送 WOL 唤醒包`);
    } catch (e) {
      onNotify(`唤醒失败: ${String(e)}`);
    }
  };

  const handleRefreshApps = async (host: StreamingHost) => {
    try {
      const apps = await api.fetchMoonlightApps(host.moonlight_host || host.ip);
      const updated = config.streaming_hosts.map((h) =>
        h.id === host.id ? { ...h, apps } : h
      );
      await onSaveConfig({ ...config, streaming_hosts: updated });
      onNotify(`已拉取 ${apps.length} 个串流应用`);
    } catch (e) {
      onNotify(`拉取失败: ${String(e)}`);
    }
  };

  const handleLaunch = async (host: StreamingHost, appName?: string) => {
    try {
      await api.launchMoonlightStream(host.moonlight_host || host.ip, appName);
      if (appName && appName.toLowerCase() !== "desktop") recordActivity(streamKey(host.id, appName));
    } catch (e) {
      onNotify(`启动串流失败: ${String(e)}`);
    }
  };

  const handleDelete = async (id: string) => {
    await onSaveConfig({
      ...config,
      streaming_hosts: config.streaming_hosts.filter((h) => h.id !== id),
    });
  };

  let idxCounter = 0;

  return (
    <div>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 20 }}>
        <div>
          <h2 style={{ margin: 0, fontSize: 28 }}>局域网游戏串流 (Moonlight + Sunshine/Apollo)</h2>
          <p style={{ margin: "6px 0 0", color: "var(--text-secondary)" }}>
            当前画质：{config.streaming_quality.resolution} · {config.streaming_quality.fps} FPS · {Math.round(config.streaming_quality.bitrate_kbps / 1000)} Mbps（可在设置页调整）
          </p>
        </div>
        <div style={{ display: "flex", gap: 10 }}>
          <button
            data-tv-idx={idxCounter++}
            className={`tv-btn ${focusIndex === idxCounter - 1 ? "focused" : ""}`}
            onMouseEnter={() => onFocus(0)}
            onClick={refreshOnline}
          >
            <RefreshCw size={16} /> 检测状态
          </button>
          <button
            data-tv-idx={idxCounter++}
            className={`tv-btn primary ${focusIndex === idxCounter - 1 ? "focused" : ""}`}
            onMouseEnter={() => onFocus(1)}
            onClick={() => setShowAdd(!showAdd)}
          >
            <Plus size={18} />
            添加游戏 PC
          </button>
        </div>
      </div>

      {showAdd && (
        <form className="tv-panel" onSubmit={handleAddHost}>
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr 1fr auto", gap: 12, alignItems: "end" }}>
            <div>
              <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>主机名称</div>
              <input className="tv-input" placeholder="书房 4090 主机" value={name} onChange={(e) => setName(e.target.value)} />
            </div>
            <div>
              <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>局域网 IP</div>
              <input className="tv-input" placeholder="192.168.1.100" value={ip} onChange={(e) => setIp(e.target.value)} />
            </div>
            <div>
              <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>MAC 地址 (WOL)</div>
              <input className="tv-input" placeholder="AA:BB:CC:DD:EE:FF" value={mac} onChange={(e) => setMac(e.target.value)} />
            </div>
            <div>
              <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>Moonlight 主机名 (可选)</div>
              <input className="tv-input" placeholder="默认同 IP" value={moonlightHost} onChange={(e) => setMoonlightHost(e.target.value)} />
            </div>
            <button type="submit" className="tv-btn primary">保存</button>
          </div>
        </form>
      )}

      {config.streaming_hosts.length === 0 ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Wifi size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>还没有配置局域网游戏 PC</div>
          <div style={{ color: "var(--text-secondary)" }}>
            点击右上角“添加游戏 PC”，在高性能电脑上安装 Sunshine 或 Apollo 即可无线串流到电视
          </div>
        </div>
      ) : (
        config.streaming_hosts.map((host) => {
          const wakeIdx = idxCounter++;
          const refreshIdx = idxCounter++;
          const desktopIdx = idxCounter++;
          const isOnline = onlineMap[host.id];

          return (
            <div key={host.id} className="tv-panel">
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 16 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                  <Monitor size={28} color="#60a5fa" />
                  <div>
                    <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                      <span style={{ fontSize: 20, fontWeight: 700 }}>{host.name}</span>
                      <span
                        style={{
                          padding: "3px 10px",
                          borderRadius: 999,
                          fontSize: 12,
                          fontWeight: 700,
                          background: isOnline ? "rgba(52, 211, 153, 0.2)" : "rgba(148, 163, 184, 0.2)",
                          color: isOnline ? "#34d399" : "#94a3b8",
                        }}
                      >
                        {isOnline ? "● 在线" : "○ 离线"}
                      </span>
                    </div>
                    <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 2 }}>
                      IP: {host.ip} {host.mac ? `· MAC: ${host.mac}` : ""}
                    </div>
                  </div>
                </div>
                <div style={{ display: "flex", gap: 10 }}>
                  <button
                    data-tv-idx={wakeIdx}
                    className={`tv-btn ${focusIndex === wakeIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(wakeIdx)}
                    onClick={() => handleWake(host)}
                  >
                    <Power size={16} /> WOL 唤醒
                  </button>
                  <button
                    data-tv-idx={refreshIdx}
                    className={`tv-btn ${focusIndex === refreshIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(refreshIdx)}
                    onClick={() => handleRefreshApps(host)}
                  >
                    <RefreshCw size={16} /> 刷新应用
                  </button>
                  <button
                    data-tv-idx={desktopIdx}
                    className={`tv-btn primary ${focusIndex === desktopIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(desktopIdx)}
                    onClick={() => handleLaunch(host, "Desktop")}
                  >
                    <Play size={16} /> 串流桌面
                  </button>
                  <button className="tv-btn danger" onClick={() => handleDelete(host.id)}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>

              {host.apps.length > 0 && (
                <div className="tv-card-row" style={{ paddingBottom: 0 }}>
                  {host.apps.map((appName) => {
                    const appIdx = idxCounter++;
                    return (
                      <button
                        key={appName}
                        data-tv-idx={appIdx}
                        className={`tv-card ${focusIndex === appIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(appIdx)}
                        onClick={() => handleLaunch(host, appName)}
                      >
                        <div className="tv-card-media" style={{ background: "linear-gradient(135deg, #1d3557, #0f172a)" }}>
                          <Play size={34} color="#93c5fd" />
                        </div>
                        <div className="tv-card-body">
                          <div className="tv-card-title">{appName}</div>
                          <div className="tv-card-meta">点击立即串流</div>
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })
      )}
    </div>
  );
};
