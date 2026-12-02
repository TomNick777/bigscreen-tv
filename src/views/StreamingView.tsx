import { recordActivity, streamKey } from "../utils/activity";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { Monitor, Play, Power, RefreshCw, Trash2, Wifi } from "lucide-react";
import { api } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import type { AppConfig, StreamingHost } from "../types";
import { FeaturePage } from "./FeaturePage";

const sections = [{ id: "hosts", label: "串流主机" }, { id: "add", label: "添加主机" }];

interface StreamingViewProps {
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig, previous?: AppConfig) => Promise<void>;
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
  const [pairedHosts, setPairedHosts] = useState<Record<string, boolean>>({});
  const [pairing, setPairing] = useState<{ host: StreamingHost; pin: string } | null>(null);
  const [launching, setLaunching] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [discovered, setDiscovered] = useState<{ name: string; ip: string }[]>([]);
  const [discovering, setDiscovering] = useState(false);
  const savingApps = useRef(false);

  useBackHandler(() => {
    if (showAdd) {
      setShowAdd(false);
      onFocus(0);
      return true;
    }
    return false;
  });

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

  const discover = async () => {
    setDiscovering(true);
    try {
      setDiscovered(await api.discoverStreamingHosts());
    } catch (e) {
      onNotify(`发现主机失败：${String(e)}`);
    } finally {
      setDiscovering(false);
    }
  };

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
    onFocus(0);
    onNotify(`已添加 ${host.name}。首次连接请选择「配对」。`);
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

  const refreshApps = async (hosts: StreamingHost[], quiet = false) => {
    if (savingApps.current || hosts.length === 0) return;
    savingApps.current = true;
    setRefreshing(true);
    try {
      const results = await Promise.allSettled(hosts.map(async host =>
        [host.id, await api.fetchMoonlightApps(host.moonlight_host || host.ip)] as const
      ));
      const appsByHost = new Map(results.flatMap(result => result.status === "fulfilled" ? [result.value] : []));
      setPairedHosts(previous => ({
        ...previous,
        ...Object.fromEntries(Array.from(appsByHost.keys(), id => [id, true])),
      }));
      const current = await api.getConfig();
      const updated = current.streaming_hosts.map(host => {
        const apps = appsByHost.get(host.id);
        return apps && JSON.stringify(apps) !== JSON.stringify(host.apps) ? { ...host, apps } : host;
      });
      if (updated.some((host, index) => host !== current.streaming_hosts[index])) {
        await onSaveConfig({ ...current, streaming_hosts: updated }, current);
      }
      if (!quiet) {
        const result = results[0];
        if (result.status === "rejected") throw result.reason;
        onNotify(`已更新 ${result.value[1].length} 个串流应用`);
      }
    } catch (e) {
      if (!quiet) onNotify(`刷新应用失败：${String(e)}`);
    } finally {
      savingApps.current = false;
      setRefreshing(false);
    }
  };

  useEffect(() => {
    void refreshApps(config.streaming_hosts, true);
    // Refresh the saved hosts once when the streaming view opens.
  }, []);

  const handlePair = async (host: StreamingHost) => {
    const random = crypto.getRandomValues(new Uint32Array(1))[0];
    const pin = String(random % 10000).padStart(4, "0");
    setPairing({ host, pin });
    try {
      await api.pairMoonlightHost(host.moonlight_host || host.ip, pin);
      onNotify(`已与 ${host.name} 配对`);
      await refreshApps([host]);
    } catch (e) {
      onNotify(`配对失败：${String(e)}`);
    } finally {
      setPairing(null);
    }
  };

  const handleLaunch = async (host: StreamingHost, appName?: string) => {
    setLaunching(true);
    onNotify(`正在打开 Moonlight：${appName ?? host.name}`);
    try {
      const connected = await api.launchMoonlightStream(host.moonlight_host || host.ip, appName);
      if (connected && appName && appName.toLowerCase() !== "desktop") recordActivity(streamKey(host.id, appName));
    } catch (e) {
      onNotify(`启动串流失败: ${String(e)}`);
    } finally {
      setLaunching(false);
    }
  };

  const handleDelete = async (id: string) => {
    await onSaveConfig({
      ...config,
      streaming_hosts: config.streaming_hosts.filter((h) => h.id !== id),
    });
  };

  const refreshIndex = sections.length;
  let idxCounter = refreshIndex + 1;
  const addableHosts = discovered.filter(host => !config.streaming_hosts.some(saved => saved.ip === host.ip));

  return (
    <FeaturePage
      title="局域网游戏串流"
      description={`当前画质：${config.streaming_quality.resolution} · ${config.streaming_quality.fps} FPS · ${Math.round(config.streaming_quality.bitrate_kbps / 1000)} Mbps`}
      navigationLabel="串流栏目"
      sections={sections}
      selected={showAdd ? 1 : 0}
      onSelect={index => {
        setShowAdd(index === 1);
        if (index === 1 && !discovering) void discover();
      }}
      focusIndex={focusIndex}
      onFocus={onFocus}
      actions={!showAdd && (
          <button
            data-tv-idx={refreshIndex}
            className={`tv-btn ${focusIndex === refreshIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(refreshIndex)}
            onClick={refreshOnline}
          >
            <RefreshCw size={16} /> 检测状态
          </button>
      )}
    >
      {showAdd ? (
        <form className="tv-panel" onSubmit={handleAddHost}>
          <div className="tv-page-actions">
            <button type="button" data-tv-idx={refreshIndex} className="tv-btn" disabled={discovering} onClick={discover}>
              <RefreshCw size={16} /> {discovering ? "正在搜索局域网…" : "搜索局域网"}
            </button>
            {addableHosts.map((host, index) => (
              <button key={host.ip} type="button" data-tv-idx={refreshIndex + 1 + index} className="tv-btn" onClick={() => {
                setName(host.name);
                setIp(host.ip);
                setMoonlightHost("");
              }}>{host.name} · {host.ip}</button>
            ))}
          </div>
          <div className="tv-form-grid">
            <label>
              <span className="tv-field-label">主机名称</span>
              <input className="tv-input" placeholder="书房 4090 主机" value={name} onChange={(e) => setName(e.target.value)} />
            </label>
            <label>
              <span className="tv-field-label">局域网 IP</span>
              <input className="tv-input" placeholder="192.168.1.100" value={ip} onChange={(e) => setIp(e.target.value)} />
            </label>
            <label>
              <span className="tv-field-label">MAC 地址（可选）</span>
              <input className="tv-input" placeholder="AA:BB:CC:DD:EE:FF" value={mac} onChange={(e) => setMac(e.target.value)} />
            </label>
            <label>
              <span className="tv-field-label">Moonlight 主机名（可选）</span>
              <input className="tv-input" placeholder="默认同 IP" value={moonlightHost} onChange={(e) => setMoonlightHost(e.target.value)} />
            </label>
            <button type="submit" className="tv-btn primary">保存</button>
          </div>
        </form>
      ) : config.streaming_hosts.length === 0 ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Wifi size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>还没有配置局域网游戏 PC</div>
          <div style={{ color: "var(--text-secondary)" }}>
            在游戏电脑上运行 Sunshine 或 Apollo 后，选择「添加主机」。
          </div>
        </div>
      ) : (
        config.streaming_hosts.map((host) => {
          const wakeIdx = idxCounter++;
          const pairIdx = idxCounter++;
          const refreshIdx = idxCounter++;
          const desktopIdx = idxCounter++;
          const isOnline = onlineMap[host.id];
          const apps = host.apps.filter(name => name.toLowerCase() !== "desktop");

          return (
            <div key={host.id} className="tv-panel">
              <div className="tv-page-heading">
                <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                  <Monitor size={28} color="#60a5fa" />
                  <div>
                    <div className="tv-page-actions">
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
                        {isOnline === undefined ? "检测中" : isOnline ? "在线" : "离线"}
                      </span>
                    </div>
                    <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 2 }}>
                      IP: {host.ip} {host.mac ? `· MAC: ${host.mac}` : ""}
                    </div>
                  </div>
                </div>
                <div className="tv-page-actions">
                  <button
                    data-tv-idx={wakeIdx}
                    className={`tv-btn ${focusIndex === wakeIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(wakeIdx)}
                    onClick={() => handleWake(host)}
                  >
                    <Power size={16} /> WOL 唤醒
                  </button>
                  {!pairedHosts[host.id] && <button
                    data-tv-idx={pairIdx}
                    className={`tv-btn ${focusIndex === pairIdx ? "focused" : ""}`}
                    disabled={!!pairing || launching || refreshing}
                    onMouseEnter={() => onFocus(pairIdx)}
                    onClick={() => handlePair(host)}
                  >配对</button>}
                  <button
                    data-tv-idx={refreshIdx}
                    className={`tv-btn ${focusIndex === refreshIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(refreshIdx)}
                    disabled={refreshing}
                    onClick={() => refreshApps([host])}
                  >
                    <RefreshCw size={16} /> 刷新应用
                  </button>
                  <button
                    data-tv-idx={desktopIdx}
                    className={`tv-btn primary ${focusIndex === desktopIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(desktopIdx)}
                    onClick={() => handleLaunch(host, "Desktop")}
                    disabled={launching || !!pairing}
                  >
                    <Play size={16} /> 串流桌面
                  </button>
                  <button className="tv-btn danger" aria-label={`移除 ${host.name}`} onClick={() => handleDelete(host.id)}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>

              {pairing?.host.id === host.id && (
                <p role="status">在 {host.name} 的 Sunshine PIN 页面输入 <strong>{pairing.pin}</strong>。</p>
              )}

              {apps.length > 0 && (
                <div className="ps5-stream-apps">
                  {apps.map((appName) => {
                    const appIdx = idxCounter++;
                    return (
                      <button
                        key={appName}
                        data-tv-idx={appIdx}
                        className={`ps5-stream-app ${focusIndex === appIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(appIdx)}
                        onClick={() => handleLaunch(host, appName)}
                        disabled={launching || !!pairing}
                      >
                        <div className="ps5-stream-app-title">{appName}</div>
                        <div className="ps5-stream-app-meta">{config.streaming_quality.resolution} · {config.streaming_quality.fps} FPS</div>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })
      )}
    </FeaturePage>
  );
};
