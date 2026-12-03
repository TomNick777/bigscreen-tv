import { recordActivity, streamKey } from "../utils/activity";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Link2, Monitor, Play, RefreshCw, Trash2, Wifi } from "lucide-react";
import { api, isTauriEnv } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import type { AppConfig, HostEngineStatus, PeerView, StreamStatusEvent, StreamingHost, ToolStatus } from "../types";
import { FeaturePage } from "./FeaturePage";

const sections = [
  { id: "devices", label: "设备与权限" },
  { id: "compatible", label: "已配对主机" },
  { id: "add", label: "手动兼容" },
];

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
  const [sectionIndex, setSectionIndex] = useState(0);
  const [name, setName] = useState("");
  const [ip, setIp] = useState("");
  const [moonlightHost, setMoonlightHost] = useState("");
  const [onlineMap, setOnlineMap] = useState<Record<string, boolean>>({});
  const [pairedHosts, setPairedHosts] = useState<Record<string, boolean>>({});
  const [launching, setLaunching] = useState(false);
  const [streamStatus, setStreamStatus] = useState<StreamStatusEvent | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [discovered, setDiscovered] = useState<{ name: string; ip: string }[]>([]);
  const [discovering, setDiscovering] = useState(false);
  const [peers, setPeers] = useState<PeerView[]>([]);
  const [hostStatus, setHostStatus] = useState<HostEngineStatus | null>(null);
  const [tools, setTools] = useState<ToolStatus[]>([]);
  const [togglingHost, setTogglingHost] = useState(false);
  const savingApps = useRef(false);
  const returnFocus = useRef<number | null>(null);

  const showAdd = sectionIndex === 2;
  const showPeers = sectionIndex === 0;

  useBackHandler(() => {
    if (sectionIndex !== 0) {
      setSectionIndex(0);
      onFocus(0);
      return true;
    }
    return false;
  });

  const refreshPeers = useCallback(async () => {
    try {
      const [peerList, engine, detectedTools] = await Promise.all([
        api.listPeers(),
        api.getHostEngineStatus().catch(() => null),
        api.detectTools().catch(() => []),
      ]);
      setPeers(peerList);
      if (engine) setHostStatus(engine);
      if (detectedTools.length > 0) setTools(detectedTools);
    } catch {
      // ignore in non-tauri preview
    }
  }, []);

  useEffect(() => {
    void refreshPeers();
    if (!isTauriEnv()) return;
    const subUpdated = listen("peer:updated", () => {
      void refreshPeers();
    });
    return () => {
      void subUpdated.then((unlisten) => unlisten());
    };
  }, [refreshPeers]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    const subStatus = listen<StreamStatusEvent>("stream:status", (event) => {
      setStreamStatus(event.payload);
      if (event.payload.stage === "exited" || event.payload.stage === "failed") {
        const idx = returnFocus.current;
        if (idx !== null) {
          onFocus(idx);
          requestAnimationFrame(() => {
            document.querySelector<HTMLElement>(`[data-tv-idx="${idx}"]`)?.focus({ preventScroll: true });
          });
        }
      }
    });
    return () => { void subStatus.then((unlisten) => unlisten()); };
  }, [onFocus]);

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
      mac: "",
      moonlight_host: moonlightHost.trim() || ip.trim(),
      apps: [],
    };
    await onSaveConfig({
      ...config,
      streaming_hosts: [...config.streaming_hosts, host],
    });
    setName("");
    setIp("");
    setMoonlightHost("");
    setSectionIndex(1);
    onFocus(0);
    onNotify(`已添加 ${host.name}。仅会复用 Moonlight 官方客户端中已完成的配对。`);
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

  const handleLaunch = async (host: StreamingHost, appName: string | undefined, focusIdx: number) => {
    returnFocus.current = focusIdx;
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

  const handleToggleLocalHost = async (enabled: boolean) => {
    setTogglingHost(true);
    try {
      await onSaveConfig({ ...config, host_enabled: enabled }, config);
      if (enabled) {
        try {
          const st = await api.startHostEngine();
          setHostStatus(st);
          onNotify("已开启本机被控，请在 Moonlight 中手动连接");
        } catch (err) {
          onNotify(`已开启被控开关，但启动主机引擎失败：${String(err)}`);
          void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
        }
      } else {
        const st = await api.stopHostEngine();
        setHostStatus(st);
        onNotify("已关闭本机被控并停止主机引擎");
      }
      await refreshPeers();
    } catch (err) {
      onNotify(`切换本机被控状态失败：${String(err)}`);
    } finally {
      setTogglingHost(false);
    }
  };

  const handleConnectPeerStream = async (peer: PeerView, appName?: string) => {
    setLaunching(true);
    onNotify(`正在连接 ${peer.device_name}；仅允许复用 Moonlight 已验证的配对…`);
    try {
      const connected = await api.connectPeerStream(peer.node_id, appName);
      if (connected && appName && appName.toLowerCase() !== "desktop") {
        recordActivity(streamKey(peer.node_id, appName));
      }
    } catch (e) {
      onNotify(`串流启动失败：${String(e)}`);
    } finally {
      setLaunching(false);
    }
  };

  const refreshIndex = sections.length;
  let idxCounter = refreshIndex + 1;
  const addableHosts = discovered.filter(host => !config.streaming_hosts.some(saved => saved.ip === host.ip));
  const moonlightInstalled = tools.find((t) => t.id === "moonlight")?.installed ?? Boolean(config.tools.moonlight_path);
  const apolloInstalled = hostStatus?.installed ?? (tools.find((t) => t.id === "apollo")?.installed ?? Boolean(config.tools.apollo_path));

  return (
    <FeaturePage
      title="局域网游戏串流"
      description={`当前画质：${config.streaming_quality.resolution} · ${config.streaming_quality.fps} FPS · ${Math.round(config.streaming_quality.bitrate_kbps / 1000)} Mbps`}
      navigationLabel="串流栏目"
      sections={sections}
      selected={sectionIndex}
      onSelect={index => {
        setSectionIndex(index);
        if (index === 0) void refreshPeers();
        if (index === 2 && !discovering) void discover();
      }}
      focusIndex={focusIndex}
      onFocus={onFocus}
      actions={!showAdd && (
          <button
            data-tv-idx={refreshIndex}
            className={`tv-btn ${focusIndex === refreshIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(refreshIndex)}
            onClick={showPeers ? refreshPeers : refreshOnline}
          >
            <RefreshCw size={16} /> {showPeers ? "刷新设备" : "检测状态"}
          </button>
      )}
    >
      {showPeers ? (
        <>
          <div className="tv-panel" style={{ marginBottom: 16 }}>
            <div className="tv-page-heading">
              <div>
                <div style={{ fontSize: 16, fontWeight: 700, display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <span>本机可随时切换角色</span>
                  <span
                    style={{
                      padding: "2px 9px",
                      borderRadius: 999,
                      fontSize: 12,
                      fontWeight: 700,
                      background: config.host_enabled && hostStatus?.running
                        ? "rgba(52, 211, 153, 0.2)"
                        : "rgba(251, 191, 36, 0.2)",
                      color: config.host_enabled && hostStatus?.running ? "#34d399" : "#fbbf24",
                    }}
                  >
                    {config.host_enabled
                      ? hostStatus?.running
                        ? "允许接收串流请求 · 主机组件运行中"
                        : "允许接收串流请求 · 主机组件未运行"
                      : "默认拒绝接收串流请求"}
                  </span>
                  <span
                    style={{
                      padding: "2px 9px",
                      borderRadius: 999,
                      fontSize: 12,
                      fontWeight: 700,
                      background: moonlightInstalled ? "rgba(52, 211, 153, 0.2)" : "rgba(251, 191, 36, 0.2)",
                      color: moonlightInstalled ? "#34d399" : "#fbbf24",
                    }}
                  >
                    {moonlightInstalled ? "可作为接收端观看另一台设备" : "缺少 Moonlight · 不能作为接收端"}
                  </span>
                </div>
                <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 4 }}>
                  同一个 BigScreen 安装同时管理两种角色。允许别人串流本机与本机观看别人是两个独立方向，不共享长期秘密。
                </div>
              </div>
              <div className="tv-page-actions">
                {!apolloInstalled && <span role="status">缺少 Apollo/Sunshine 主机组件</span>}
                {!moonlightInstalled && <span role="status">缺少 Moonlight 接收组件</span>}
                <button
                  type="button"
                  className={`tv-btn ${config.host_enabled ? "" : "primary"}`}
                  disabled={togglingHost || (!apolloInstalled && !config.host_enabled)}
                  onClick={() => void handleToggleLocalHost(!config.host_enabled)}
                >
                  {togglingHost
                    ? "处理中…"
                    : config.host_enabled
                      ? "停止允许别人串流本机"
                      : "允许别人串流本机"}
                </button>
              </div>
            </div>
          </div>
        <p>发现只列出设备候选和“是否允许被串流”。首次安全授权仍须使用 Moonlight 官方配对；设备名、IP、MAC 和同一 Wi-Fi 都不会授予权限。</p>
        {peers.length === 0 ? (
          <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
            <Link2 size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
            <div style={{ fontSize: 18, marginBottom: 6 }}>暂未发现其他 BigScreen TV 设备</div>
            <div style={{ color: "var(--text-secondary)" }}>
              在局域网内的另一台电脑上启动 BigScreen TV（支持托盘后台模式），设备会自动出现在此处。
            </div>
          </div>
        ) : (
          peers.map((peer) => {
            const streamIdx = idxCounter++;
            return (
              <div key={peer.node_id} className="tv-panel">
                <div className="tv-page-heading">
                  <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                    <Monitor size={28} color={peer.stream_authorized ? "#34d399" : "#60a5fa"} />
                    <div>
                      <div className="tv-page-actions">
                        <span style={{ fontSize: 20, fontWeight: 700 }}>{peer.device_name}</span>
                        <span
                          style={{
                            padding: "3px 10px",
                            borderRadius: 999,
                            fontSize: 12,
                            fontWeight: 700,
                            background: peer.online ? "rgba(52, 211, 153, 0.2)" : "rgba(148, 163, 184, 0.2)",
                            color: peer.online ? "#34d399" : "#94a3b8",
                          }}
                        >
                          {peer.online ? "在线" : "离线"}
                        </span>
                        {peer.online && (
                          <span
                            style={{
                              padding: "3px 10px",
                              borderRadius: 999,
                              fontSize: 12,
                              fontWeight: 700,
                              background: peer.host_enabled
                                ? "rgba(167, 139, 250, 0.22)"
                                : "rgba(148, 163, 184, 0.16)",
                              color: peer.host_enabled ? "#c4b5fd" : "#94a3b8",
                            }}
                          >
                            {peer.host_enabled ? "对方允许被串流" : "对方未允许被串流"}
                          </span>
                        )}
                        <span style={{ fontSize: 12, color: peer.stream_authorized ? "#34d399" : "#fbbf24" }}>
                          {peer.stream_authorized ? "该方向已授权" : "该方向未授权"}
                        </span>
                      </div>
                      <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 2 }}>
                        BigScreen {peer.version ? `v${peer.version}` : "版本未知"} · {peer.stream_block_reason}
                      </div>
                    </div>
                  </div>
                  <div className="tv-page-actions">
                    <button
                      data-tv-idx={streamIdx}
                      className={`tv-btn primary ${focusIndex === streamIdx ? "focused" : ""}`}
                      onMouseEnter={() => onFocus(streamIdx)}
                      disabled={!peer.stream_authorized || !peer.online || !peer.host_enabled || launching}
                      onClick={() => handleConnectPeerStream(peer, "Desktop")}
                    >
                      <Play size={16} /> {peer.stream_authorized ? "串流这台设备" : "等待安全授权"}
                    </button>
                  </div>
                </div>
              </div>
            );
          })
        )}
        </>
      ) : showAdd ? (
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
                      兼容模式地址：{host.ip}
                    </div>
                  </div>
                </div>
                <div className="tv-page-actions">
                  {!pairedHosts[host.id] && <button
                    data-tv-idx={pairIdx}
                    className={`tv-btn ${focusIndex === pairIdx ? "focused" : ""}`}
                    disabled
                    onMouseEnter={() => onFocus(pairIdx)}
                    title="请先在 Moonlight 官方客户端完成配对"
                  >需先在 Moonlight 配对</button>}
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
                    onClick={() => handleLaunch(host, "Desktop", desktopIdx)}
                    disabled={launching || !pairedHosts[host.id]}
                  >
                    <Play size={16} /> 串流桌面
                  </button>
                  <button className="tv-btn danger" aria-label={`移除 ${host.name}`} onClick={() => handleDelete(host.id)}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>

              {streamStatus?.host === (host.moonlight_host || host.ip) && (
                <p role="status">{streamStatus.message}</p>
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
                        onClick={() => handleLaunch(host, appName, appIdx)}
                        disabled={launching || !pairedHosts[host.id]}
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
