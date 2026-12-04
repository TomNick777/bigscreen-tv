import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Link2, Monitor, Play, RefreshCw, ShieldCheck, Sparkles, Trash2, Wifi } from "lucide-react";
import { api, isTauriEnv } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import type { useStreaming } from "../hooks/useStreaming";
import type { AppConfig, HostEngineStatus, HostEnvironmentStatus, PeerView, StreamingHost, ToolStatus } from "../types";
import { FeaturePage } from "./FeaturePage";

const sections = [
  { id: "devices", label: "局域网设备" },
  { id: "compatible", label: "高级兼容" },
];

interface StreamingViewProps {
  streaming: ReturnType<typeof useStreaming>;
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig, previous?: AppConfig) => Promise<void>;
  onNotify: (msg: string) => void;
}

export const StreamingView: React.FC<StreamingViewProps> = ({
  streaming,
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
  const [refreshing, setRefreshing] = useState(false);
  const [discovered, setDiscovered] = useState<{ name: string; ip: string }[]>([]);
  const [discovering, setDiscovering] = useState(false);
  const [hostStatus, setHostStatus] = useState<HostEngineStatus | null>(null);
  const [hostEnv, setHostEnv] = useState<HostEnvironmentStatus | null>(null);
  const [tools, setTools] = useState<ToolStatus[]>([]);
  const [togglingHost, setTogglingHost] = useState(false);
  const [settingUpEnv, setSettingUpEnv] = useState(false);
  const [showManualAdd, setShowManualAdd] = useState(false);
  const [syncingPeers, setSyncingPeers] = useState<Record<string, boolean>>({});
  const [peerApps, setPeerApps] = useState<Record<string, string[]>>({});
  const [loadingPeerApps, setLoadingPeerApps] = useState<Record<string, boolean>>({});
  const savingApps = useRef(false);

  const { peers, refreshPeers: refreshDeviceList } = streaming;
  const launching = Boolean(streaming.status?.pending);
  const showAdd = sectionIndex === 1 && showManualAdd;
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
      const [, engine, env, detectedTools] = await Promise.all([
        refreshDeviceList(),
        api.getHostEngineStatus().catch(() => null),
        api.getHostEnvironment().catch(() => null),
        api.detectTools().catch(() => []),
      ]);
      if (engine) setHostStatus(engine);
      if (env) setHostEnv(env);
      if (detectedTools.length > 0) setTools(detectedTools);
    } catch {
      // ignore in non-tauri preview
    }
  }, [refreshDeviceList]);

  useEffect(() => {
    void refreshPeers();
    if (!isTauriEnv()) return;
    const updated = listen("settings:changed", () => { void refreshPeers(); });
    const apps = listen<{ node_id: string; apps: string[] }>("stream:apps", ({ payload }) => {
      setPeerApps(prev => ({ ...prev, [payload.node_id]: payload.apps }));
    });
    return () => {
      void updated.then(unlisten => unlisten());
      void apps.then(unlisten => unlisten());
    };
  }, [refreshPeers]);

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
    setShowManualAdd(false);
    onFocus(1);
    onNotify(`已添加 ${host.name}`);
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

  const handleDelete = async (id: string) => {
    await onSaveConfig({
      ...config,
      streaming_hosts: config.streaming_hosts.filter((h) => h.id !== id),
    });
  };

  const handleOneClickSetup = async () => {
    setSettingUpEnv(true);
    onNotify("正在准备本机串流环境，请在弹出的系统窗口中点击「是」授权…");
    try {
      const st = await api.setupLocalStreamingEnvironment();
      setHostStatus(st);
      await refreshPeers();
      onNotify("本机环境已准备就绪！已开启托盘常驻和接受串流。");
    } catch (err) {
      onNotify(`本机准备未完成：${String(err)}`);
    } finally {
      setSettingUpEnv(false);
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

  const handleSyncPeer = async (peer: PeerView) => {
    setSyncingPeers((prev) => ({ ...prev, [peer.node_id]: true }));
    try {
      const res = await api.syncPeerConfig(peer.node_id);
      onNotify(res.message);
      await refreshPeers();
    } catch (e) {
      onNotify(`同步配置失败：${String(e)}`);
    } finally {
      setSyncingPeers((prev) => ({ ...prev, [peer.node_id]: false }));
    }
  };

  const handleRemoveTrustedPeer = async (peer: PeerView) => {
    try {
      await api.removeTrustedPeer(peer.node_id);
      onNotify(`已解除与 ${peer.device_name} 的互信`);
      await refreshPeers();
    } catch (e) {
      onNotify(`解除互信失败：${String(e)}`);
    }
  };

  const handleFetchPeerApps = useCallback(async (peer: PeerView) => {
    setLoadingPeerApps((prev) => ({ ...prev, [peer.node_id]: true }));
    onNotify(`正在读取 ${peer.device_name} 的游戏列表…`);
    try {
      const apps = await api.fetchPeerStreamApps(peer.node_id);
      setPeerApps((prev) => ({ ...prev, [peer.node_id]: apps }));
      const gameCount = apps.filter((a) => a.toLowerCase() !== "desktop").length;
      onNotify(`已找到 ${gameCount} 款游戏`);
    } catch (e) {
      onNotify(`获取 ${peer.device_name} 游戏列表失败：${String(e)}`);
    } finally {
      setLoadingPeerApps((prev) => ({ ...prev, [peer.node_id]: false }));
    }
  }, [onNotify]);

  const refreshIndex = sections.length;
  const addIndex = refreshIndex + 1;
  const setupIndex = addIndex + 1;
  let idxCounter = setupIndex + 1;
  const deviceIPs = new Set([...peers.map(peer => peer.ip), ...config.streaming_hosts.map(host => host.ip)]);
  const compatibleHosts = streaming.discovered.filter(host => !deviceIPs.has(host.ip));
  const addableHosts = discovered.filter(host => !config.streaming_hosts.some(saved => saved.ip === host.ip));
  const moonlightInstalled = tools.find((t) => t.id === "moonlight")?.installed ?? Boolean(config.tools.moonlight_path);
  const apolloInstalled = hostStatus?.installed ?? (tools.find((t) => t.id === "apollo")?.installed ?? Boolean(config.tools.apollo_path));
  const vigembusInstalled = hostEnv?.vigembus_installed ?? false;
  const hostFullyReady = Boolean(
    moonlightInstalled &&
      apolloInstalled &&
      vigembusInstalled &&
      config.host_enabled &&
      hostStatus?.running &&
      hostStatus?.managed_by_us
  );

  const resLabel =
    !config.streaming_quality.resolution || config.streaming_quality.resolution === "auto"
      ? "自动适配当前屏幕"
      : config.streaming_quality.resolution;
  const fpsLabel = config.streaming_quality.fps === 0 ? "自动刷新率" : `${config.streaming_quality.fps} FPS`;
  const bitrateLabel =
    config.streaming_quality.bitrate_kbps === 0
      ? "自动码率"
      : `${Math.round(config.streaming_quality.bitrate_kbps / 1000)} Mbps`;

  return (
    <FeaturePage
      title="局域网游戏串流"
      description={`当前画质：${resLabel} · ${fpsLabel} · ${bitrateLabel}`}
      navigationLabel="串流栏目"
      sections={sections}
      selected={sectionIndex}
      onSelect={index => {
        setSectionIndex(index);
        if (index === 0) {
          setShowManualAdd(false);
          void refreshPeers();
        }
      }}
      focusIndex={focusIndex}
      onFocus={onFocus}
      actions={
        <div className="tv-page-actions">
          {!showPeers && (
            <button
              type="button"
              data-tv-idx={addIndex}
              className={`tv-btn ${focusIndex === addIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(addIndex)}
              onClick={() => {
                const next = !showManualAdd;
                setShowManualAdd(next);
                if (next && !discovering) void discover();
              }}
            >
              {showManualAdd ? "返回已保存主机" : "手动添加兼容主机"}
            </button>
          )}
          {!showAdd && (
            <button
              data-tv-idx={refreshIndex}
              className={`tv-btn ${focusIndex === refreshIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(refreshIndex)}
              onClick={showPeers ? () => { void refreshPeers(); void streaming.discover(); } : refreshOnline}
            >
              <RefreshCw size={16} /> {showPeers ? "刷新设备" : "检测状态"}
            </button>
          )}
        </div>
      }
    >
      {showPeers ? (
        <>
          <div className="tv-panel" style={{ marginBottom: 16 }}>
            <div className="tv-page-heading">
              <div>
                <div style={{ fontSize: 16, fontWeight: 700, display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <span>本机状态</span>
                  <span
                    style={{
                      padding: "2px 10px",
                      borderRadius: 999,
                      fontSize: 12,
                      fontWeight: 700,
                      background: hostFullyReady
                        ? "rgba(52, 211, 153, 0.2)"
                        : "rgba(251, 191, 36, 0.2)",
                      color: hostFullyReady ? "#34d399" : "#fbbf24",
                    }}
                  >
                    {hostFullyReady
                      ? "已就绪 · 开机自动双向互通"
                      : !apolloInstalled || !vigembusInstalled
                        ? "首次使用需一键完成本机准备"
                        : hostStatus?.running && !hostStatus?.managed_by_us
                          ? "检测到系统 Apollo 占用端口，点击一键接管"
                          : "已暂停接收其他设备串流"}
                  </span>
                </div>
                <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 4 }}>
                  {hostFullyReady
                    ? "其他设备连接时，可以串流这台电脑上的桌面和游戏。"
                    : "在这台电脑上接收串流请求时，也可以直接从授权提示完成准备。"}
                </div>
              </div>
              <div className="tv-page-actions">
                {!hostFullyReady ? (
                  <button
                    type="button"
                    data-tv-idx={setupIndex}
                    className={`tv-btn primary ${focusIndex === setupIndex ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(setupIndex)}
                    disabled={settingUpEnv}
                    onClick={() => void handleOneClickSetup()}
                  >
                    <Sparkles size={16} /> {settingUpEnv ? "正在配置本机环境…" : "一键完成本机准备"}
                  </button>
                ) : (
                  <button
                    type="button"
                    data-tv-idx={setupIndex}
                    className={`tv-btn ${focusIndex === setupIndex ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(setupIndex)}
                    disabled={togglingHost}
                    onClick={() => void handleToggleLocalHost(false)}
                  >
                    {togglingHost ? "处理中…" : "暂停允许被串流"}
                  </button>
                )}
              </div>
            </div>
          </div>
        <p style={{ color: "var(--text-secondary)", fontSize: 13, marginBottom: 14 }}>
          选择电脑即可连接。第一次连接请在主机上允许串流。
        </p>
        {peers.length === 0 && compatibleHosts.length === 0 ? (
          <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
            <Link2 size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
            <div style={{ fontSize: 18, marginBottom: 6 }}>暂未发现其他 BigScreen TV 设备</div>
            <div style={{ color: "var(--text-secondary)" }}>
              在局域网内的另一台电脑上启动 BigScreen TV（支持托盘后台模式），设备会自动出现在此处。
            </div>
          </div>
        ) : (
          peers.map((peer) => {
            const primaryIdx = idxCounter++;
            const appsBtnIdx = peer.trusted ? idxCounter++ : -1;
            const shareIdx = peer.trusted ? idxCounter++ : -1;
            const removeIdx = peer.trusted ? idxCounter++ : -1;
            const syncing = Boolean(syncingPeers[peer.node_id]);
            const loadingApps = Boolean(loadingPeerApps[peer.node_id]);
            const remoteGames = (peerApps[peer.node_id] ?? []).filter(
              (a) => a.toLowerCase() !== "desktop"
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
                              background: "rgba(52, 211, 153, 0.18)",
                              color: "#34d399",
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
                            {peer.host_enabled ? "允许被串流" : "未开启被串流"}
                          </span>
                        )}
                      </div>
                      <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 2 }}>
                        {peer.ip} · BigScreen {peer.version ? `v${peer.version}` : "版本未知"} · {peer.stream_block_reason}
                      </div>
                    </div>
                  </div>
                  <div className="tv-page-actions">
                    <button
                      data-tv-idx={primaryIdx}
                      className={`tv-btn primary ${focusIndex === primaryIdx ? "focused" : ""}`}
                      onMouseEnter={() => onFocus(primaryIdx)}
                      disabled={launching || (!peer.online && (!peer.trusted || !peer.mac))}
                      onClick={() => void streaming.start({ kind: "peer", peer })}
                    >
                      <Play size={16} /> {peer.stream_authorized ? "串流桌面" : "连接并串流"}
                    </button>
                    {peer.trusted && (
                      <>
                        <button
                          data-tv-idx={appsBtnIdx}
                          className={`tv-btn ${focusIndex === appsBtnIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(appsBtnIdx)}
                          disabled={!peer.stream_authorized || loadingApps || launching}
                          onClick={() => void handleFetchPeerApps(peer)}
                        >
                          <RefreshCw size={16} /> {loadingApps ? "正在读取…" : "查看游戏"}
                        </button>
                        <button
                          data-tv-idx={shareIdx}
                          className={`tv-btn ${focusIndex === shareIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(shareIdx)}
                          disabled={!peer.online || syncing || launching}
                          onClick={() => {
                            if (!peer.stream_only) {
                              void handleSyncPeer(peer);
                              return;
                            }
                            setSyncingPeers(prev => ({ ...prev, [peer.node_id]: true }));
                            void api.requestPeerTrust(peer)
                              .then(() => onNotify("已发送共享配置请求，请在对应电脑确认。"))
                              .catch(error => onNotify(String(error)))
                              .finally(() => setSyncingPeers(prev => ({ ...prev, [peer.node_id]: false })));
                          }}
                        >
                          {syncing ? "处理中…" : peer.stream_only ? "请求共享配置" : "同步配置"}
                        </button>
                        <button
                          type="button"
                          data-tv-idx={removeIdx}
                          className={`tv-btn danger ${focusIndex === removeIdx ? "focused" : ""}`}
                          aria-label={`解除与 ${peer.device_name} 的互信`}
                          title="解除互信"
                          onMouseEnter={() => onFocus(removeIdx)}
                          disabled={launching}
                          onClick={() => void handleRemoveTrustedPeer(peer)}
                        >
                          <Trash2 size={16} />
                        </button>
                      </>
                    )}
                  </div>
                </div>

                {peer.trusted && remoteGames.length > 0 && (
                  <div className="ps5-stream-apps" style={{ marginTop: 14 }}>
                    {remoteGames.map((appName) => {
                      const appIdx = idxCounter++;
                      return (
                        <button
                          key={appName}
                          data-tv-idx={appIdx}
                          className={`ps5-stream-app ${focusIndex === appIdx ? "focused" : ""}`}
                          onMouseEnter={() => onFocus(appIdx)}
                          onClick={() => void streaming.start({ kind: "peer", peer }, appName)}
                          disabled={launching || (!peer.online && !peer.mac)}
                        >
                          <div className="ps5-stream-app-title">{appName}</div>
                          <div className="ps5-stream-app-meta">{peer.device_name} · 一键串流</div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            );
          })
        )}
        {compatibleHosts.map(host => {
          const idx = idxCounter++;
          return <div key={host.id} className="tv-panel tv-page-heading">
            <span><Monitor size={16} /> {host.name}</span>
            <button type="button" data-tv-idx={idx}
              className={`tv-btn primary ${focusIndex === idx ? "focused" : ""}`}
              onMouseEnter={() => onFocus(idx)}
              disabled={launching}
              onClick={() => void streaming.start({ kind: "compatible", host })}>
              <Play size={16} /> 连接并串流
            </button>
          </div>;
        })}
        </>
      ) : showAdd ? (
        <form className="tv-panel" onSubmit={handleAddHost}>
          <div className="tv-page-actions">
            <button type="button" data-tv-idx={refreshIndex} className="tv-btn" disabled={discovering} onClick={discover}>
              <RefreshCw size={16} /> {discovering ? "正在搜索局域网…" : "搜索局域网"}
            </button>
            {addableHosts.map((host, index) => (
              <button key={host.ip} type="button" data-tv-idx={setupIndex + 1 + index}
                className={`tv-btn ${focusIndex === setupIndex + 1 + index ? "focused" : ""}`}
                onMouseEnter={() => onFocus(setupIndex + 1 + index)} onClick={() => {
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
                    onClick={() => void streaming.start({ kind: "compatible", host })}
                    disabled={launching}
                  >
                    <Play size={16} /> 串流桌面
                  </button>
                  <button className="tv-btn danger" aria-label={`移除 ${host.name}`} onClick={() => handleDelete(host.id)}>
                    <Trash2 size={16} />
                  </button>
                </div>
              </div>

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
                        onClick={() => void streaming.start({ kind: "compatible", host }, appName)}
                        disabled={launching}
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
