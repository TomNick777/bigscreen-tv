import { recordActivity, streamKey } from "../utils/activity";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Download, Link2, Monitor, Play, Power, RefreshCw, ShieldCheck, Trash2, Wifi } from "lucide-react";
import { api, isTauriEnv } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import type { AppConfig, HostEngineStatus, PeerView, StreamStatusEvent, StreamingHost, ToolStatus, TrustResultEvent } from "../types";
import { FeaturePage } from "./FeaturePage";

const sections = [
  { id: "hosts", label: "串流主机" },
  { id: "peers", label: "互联设备" },
  { id: "add", label: "添加主机" },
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
  const [mac, setMac] = useState("");
  const [moonlightHost, setMoonlightHost] = useState("");
  const [onlineMap, setOnlineMap] = useState<Record<string, boolean>>({});
  const [pairedHosts, setPairedHosts] = useState<Record<string, boolean>>({});
  const [launching, setLaunching] = useState(false);
  const [streamStatus, setStreamStatus] = useState<StreamStatusEvent | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [discovered, setDiscovered] = useState<{ name: string; ip: string }[]>([]);
  const [discovering, setDiscovering] = useState(false);
  const [peers, setPeers] = useState<PeerView[]>([]);
  const [trustingPeer, setTrustingPeer] = useState<{ nodeId: string; deviceName: string; code: string } | null>(null);
  const [syncingPeerId, setSyncingPeerId] = useState<string | null>(null);
  const [peerAppsMap, setPeerAppsMap] = useState<Record<string, string[]>>({});
  const [loadingPeerAppsId, setLoadingPeerAppsId] = useState<string | null>(null);
  const [hostStatus, setHostStatus] = useState<HostEngineStatus | null>(null);
  const [tools, setTools] = useState<ToolStatus[]>([]);
  const [togglingHost, setTogglingHost] = useState(false);
  const [downloadingTool, setDownloadingTool] = useState<string | null>(null);
  const savingApps = useRef(false);
  const returnFocus = useRef<number | null>(null);

  const showAdd = sectionIndex === 2;
  const showPeers = sectionIndex === 1;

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
    const subResult = listen<TrustResultEvent>("peer:trust-result", (event) => {
      setTrustingPeer((current) =>
        current && current.nodeId === event.payload.node_id ? null : current
      );
      void refreshPeers();
    });
    return () => {
      void subUpdated.then((unlisten) => unlisten());
      void subResult.then((unlisten) => unlisten());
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
    setSectionIndex(0);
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

  const handleRequestTrust = async (peer: PeerView) => {
    try {
      const code = await api.requestPeerTrust(peer);
      setTrustingPeer({ nodeId: peer.node_id, deviceName: peer.device_name, code });
      onNotify(`已向 ${peer.device_name} 发送互信请求，验证码 ${code}`);
    } catch (e) {
      onNotify(`发起互信失败：${String(e)}`);
    }
  };

  const handleRemoveTrust = async (peer: PeerView) => {
    try {
      await api.removeTrustedPeer(peer.node_id);
      await refreshPeers();
      onNotify(`已取消与 ${peer.device_name} 的互信`);
    } catch (e) {
      onNotify(`取消互信失败：${String(e)}`);
    }
  };

  const handleWakePeer = async (peer: PeerView) => {
    if (!peer.mac) {
      onNotify("暂未获取到该设备的 MAC 地址");
      return;
    }
    try {
      await api.wakeOnLan(peer.mac);
      onNotify(`已向 ${peer.device_name} (${peer.mac}) 发送 WOL 唤醒包`);
    } catch (e) {
      onNotify(`唤醒失败: ${String(e)}`);
    }
  };

  const handleSyncPeer = async (peer: PeerView) => {
    setSyncingPeerId(peer.node_id);
    try {
      const result = await api.syncPeerConfig(peer.node_id);
      onNotify(result.message);
      await refreshPeers();
    } catch (e) {
      onNotify(`同步失败：${String(e)}`);
    } finally {
      setSyncingPeerId(null);
    }
  };

  const handleFetchPeerApps = async (peer: PeerView) => {
    setLoadingPeerAppsId(peer.node_id);
    try {
      const apps = await api.fetchPeerStreamApps(peer.node_id);
      setPeerAppsMap((prev) => ({ ...prev, [peer.node_id]: apps }));
      onNotify(`已从 ${peer.device_name} 获取 ${apps.length} 个可串流应用`);
    } catch (e) {
      onNotify(`获取应用失败：${String(e)}`);
    } finally {
      setLoadingPeerAppsId(null);
    }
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

  const handleQuickDownloadTool = async (toolId: "moonlight" | "apollo") => {
    setDownloadingTool(toolId);
    try {
      onNotify(`正在从 GitHub 下载 ${toolId === "moonlight" ? "Moonlight 客户端" : "Apollo 主机引擎"}…`);
      await api.downloadTool(toolId);
      await refreshPeers();
      onNotify(`${toolId === "moonlight" ? "Moonlight" : "Apollo"} 下载完成`);
    } catch (err) {
      onNotify(`下载失败：${String(err)}`);
    } finally {
      setDownloadingTool(null);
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
        if (index === 1) void refreshPeers();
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
                  <span>本机串流就绪状态</span>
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
                        ? "本机可被串流（引擎运行中）"
                        : "已开启被控 · 引擎未运行"
                      : "本机未开启被控"}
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
                    {moonlightInstalled ? "Moonlight 已就绪" : "缺少 Moonlight（无法发起串流）"}
                  </span>
                </div>
                <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 4 }}>
                  被串流端需开启「允许被串流」并运行 Apollo/Sunshine；发起串流端需安装 Moonlight 客户端。
                </div>
              </div>
              <div className="tv-page-actions">
                {!apolloInstalled && (
                  <button
                    type="button"
                    className="tv-btn"
                    disabled={downloadingTool !== null}
                    onClick={() => void handleQuickDownloadTool("apollo")}
                  >
                    <Download size={15} /> {downloadingTool === "apollo" ? "下载 Apollo 中…" : "Apollo 手动安装说明"}
                  </button>
                )}
                {!moonlightInstalled && (
                  <button
                    type="button"
                    className="tv-btn primary"
                    disabled={downloadingTool !== null}
                    onClick={() => void handleQuickDownloadTool("moonlight")}
                  >
                    <Download size={15} /> {downloadingTool === "moonlight" ? "下载 Moonlight 中…" : "下载 Moonlight 客户端"}
                  </button>
                )}
                <button
                  type="button"
                  className={`tv-btn ${config.host_enabled ? "" : "primary"}`}
                  disabled={togglingHost || (!apolloInstalled && !config.host_enabled)}
                  onClick={() => void handleToggleLocalHost(!config.host_enabled)}
                >
                  {togglingHost
                    ? "处理中…"
                    : config.host_enabled
                      ? "关闭本机被控"
                      : "开启本机被控"}
                </button>
              </div>
            </div>
          </div>
        <p>目前仅支持发现 BigScreen 设备。设备互信、配置同步和免 PIN 串流已停用，请通过 Moonlight 手动配对。</p>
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
            const appsIdx = idxCounter++;
            const syncIdx = idxCounter++;
            const wakeIdx = idxCounter++;
            const actionIdx = idxCounter++;
            const peerApps = (peerAppsMap[peer.node_id] ?? []).filter(
              (name) => name.toLowerCase() !== "desktop"
            );
            return (
              <div key={peer.node_id} className="tv-panel">
                <div className="tv-page-heading">
                  <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
                    <Monitor size={28} color={peer.trusted ? "#34d399" : "#60a5fa"} />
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
                        {peer.trusted && (
                          <span
                            style={{
                              padding: "3px 10px",
                              borderRadius: 999,
                              fontSize: 12,
                              fontWeight: 700,
                              background: "rgba(96, 165, 250, 0.2)",
                              color: "#60a5fa",
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 4,
                            }}
                          >
                            <ShieldCheck size={13} /> 已互信
                          </span>
                        )}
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
                            {peer.host_enabled ? "可串流主机" : "未开启被控"}
                          </span>
                        )}
                      </div>
                      <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 2 }}>
                        IP: {peer.ip}:{peer.port}
                        {peer.mac ? ` · MAC: ${peer.mac}` : ""}
                        {peer.version ? ` · v${peer.version}` : ""}
                        {peer.last_synced_at
                          ? ` · 上次同步 ${new Date(peer.last_synced_at * 1000).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false })}`
                          : ""}
                      </div>
                    </div>
                  </div>
                  <div className="tv-page-actions">
                    {peer.trusted && peer.online && peer.host_enabled && (
                      <>
                        <button
                          data-tv-idx={streamIdx}
                          className={`tv-btn primary ${focusIndex === streamIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(streamIdx)}
                          disabled
                          onClick={() => handleConnectPeerStream(peer, "Desktop")}
                        >
                          <Play size={16} /> 一键串流桌面
                        </button>
                        <button
                          data-tv-idx={appsIdx}
                          className={`tv-btn ${focusIndex === appsIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(appsIdx)}
                          disabled
                          onClick={() => handleFetchPeerApps(peer)}
                        >
                          <RefreshCw size={16} /> {loadingPeerAppsId === peer.node_id ? "读取中…" : "应用列表"}
                        </button>
                      </>
                    )}
                    {peer.trusted && (
                      <button
                        data-tv-idx={syncIdx}
                        className={`tv-btn ${focusIndex === syncIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(syncIdx)}
                        disabled
                        onClick={() => handleSyncPeer(peer)}
                      >
                        <RefreshCw size={16} /> {syncingPeerId === peer.node_id ? "同步中…" : "同步影视与配置"}
                      </button>
                    )}
                    {peer.mac && (
                      <button
                        data-tv-idx={wakeIdx}
                        className={`tv-btn ${focusIndex === wakeIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(wakeIdx)}
                        onClick={() => handleWakePeer(peer)}
                      >
                        <Power size={16} /> WOL 唤醒
                      </button>
                    )}
                    {peer.trusted ? (
                      <button
                        data-tv-idx={actionIdx}
                        className={`tv-btn danger ${focusIndex === actionIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(actionIdx)}
                        onClick={() => handleRemoveTrust(peer)}
                      >
                        <Trash2 size={16} /> 取消互信
                      </button>
                    ) : (
                      <button
                        data-tv-idx={actionIdx}
                        className={`tv-btn primary ${focusIndex === actionIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(actionIdx)}
                        disabled
                        onClick={() => handleRequestTrust(peer)}
                      >
                        <ShieldCheck size={16} /> {trustingPeer?.nodeId === peer.node_id ? "等待对方确认…" : "建立互信"}
                      </button>
                    )}
                  </div>
                </div>
                {peer.trusted && peer.online && !peer.host_enabled && (
                  <p role="status" style={{ marginTop: 10, fontSize: 13, color: "#fbbf24" }}>
                    <strong>{peer.device_name}</strong> 尚未开启「允许被其他设备串流」，请在对方的「串流 → 互联设备」顶部点击「开启本机被控」。
                  </p>
                )}
                {trustingPeer?.nodeId === peer.node_id && (
                  <p role="status" style={{ marginTop: 12 }}>
                    请在 <strong>{peer.device_name}</strong> 上确认互信请求，验证码：<strong>{trustingPeer.code}</strong>
                  </p>
                )}
                {peerApps.length > 0 && (
                  <div className="ps5-stream-apps">
                    {peerApps.map((appName) => {
                      const appIdx = idxCounter++;
                      return (
                        <button
                          key={appName}
                          data-tv-idx={appIdx}
                          className={`ps5-stream-app ${focusIndex === appIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(appIdx)}
                          onClick={() => handleConnectPeerStream(peer, appName)}
                          disabled={launching}
                        >
                          <div className="ps5-stream-app-title">{appName}</div>
                          <div className="ps5-stream-app-meta">
                            {config.streaming_quality.resolution} · {config.streaming_quality.fps} FPS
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
