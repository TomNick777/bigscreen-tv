import React, { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { KeyRound, Link2, Monitor, Play, Power, RefreshCw, ShieldCheck, Trash2, Wifi } from "lucide-react";
import { api, isTauriEnv } from "../api/tauri";
import { useBackHandler } from "../hooks/useSecondaryNav";
import { streamAppLabel, type useStreaming } from "../hooks/useStreaming";
import type { AppConfig, HostEngineStatus, HostEnvironmentStatus, PeerView, StreamingHost, TailscaleStatus } from "../types";
import { FeaturePage } from "./FeaturePage";
import { IphoneStreaming } from "./IphoneStreaming";

const sections = [
  { id: "devices", label: "局域网设备" },
  { id: "compatible", label: "高级兼容" },
];

function isLocalHostReady(engine: HostEngineStatus | null | undefined, environment: HostEnvironmentStatus | null | undefined) {
  return Boolean(engine?.installed && engine.enabled && engine.running && engine.managed_by_us && environment?.vigembus_installed);
}

interface StreamingViewProps {
  streaming: ReturnType<typeof useStreaming>;
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig, previous?: AppConfig) => Promise<void>;
  onNotify: (msg: string) => void;
}

const connectionLabels: Record<PeerView["connection"], string> = {
  lan: "局域网",
  tailscale: "Tailscale",
  tailscale_direct: "Tailscale 直连",
  tailscale_relay: "Tailscale 中继",
};

const tailscaleLabels: Record<Exclude<TailscaleStatus["state"], "connected">, string> = {
  disabled: "两台电脑加入同一 Tailscale 网络后，分别开启跨网串流。",
  checking: "正在检测 Tailscale…",
  not_installed: "请在两台电脑安装 Tailscale 并加入同一网络。",
  disconnected: "请登录 Tailscale 并连接网络。",
  port_unavailable: "设备发现端口 47890 被占用，请释放端口后重启 BigScreen TV。",
};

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
  const [mac, setMac] = useState("");
  const [moonlightHost, setMoonlightHost] = useState("");
  const [onlineMap, setOnlineMap] = useState<Record<string, boolean>>({});
  const [refreshing, setRefreshing] = useState(false);
  const [discovered, setDiscovered] = useState<{ name: string; ip: string }[]>([]);
  const [discovering, setDiscovering] = useState(false);
  const [localStatus, setLocalStatus] = useState<{
    engine: HostEngineStatus | null;
    environment: HostEnvironmentStatus | null;
  }>();
  const localCheck = useRef(0);
  const [togglingHost, setTogglingHost] = useState(false);
  const [settingUpEnv, setSettingUpEnv] = useState(false);
  const [tailscale, setTailscale] = useState<TailscaleStatus>({ state: "disabled" });
  const tailscaleCheck = useRef(0);
  const [savingTailscale, setSavingTailscale] = useState(false);
  const [showIphone, setShowIphone] = useState(false);
  const [showManualAdd, setShowManualAdd] = useState(false);
  const [syncingPeers, setSyncingPeers] = useState<Record<string, boolean>>({});
  const [loadingPeerApps, setLoadingPeerApps] = useState<Record<string, boolean>>({});
  const [confirmDeleteKey, setConfirmDeleteKey] = useState<string | null>(null);
  const confirmTimer = useRef<number | null>(null);
  const savingApps = useRef(false);
  const refreshedCompatOnOpen = useRef(false);

  const { peers, peerApps, refreshPeers: refreshDeviceList, setPeerAppsForNode } = streaming;
  const launching = Boolean(streaming.status?.pending);
  const showAdd = sectionIndex === 1 && showManualAdd;
  const showPeers = sectionIndex === 0;

  const armConfirm = useCallback((key: string, action: () => Promise<void>) => {
    if (confirmDeleteKey === key) {
      if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
      confirmTimer.current = null;
      setConfirmDeleteKey(null);
      void action();
      return;
    }
    if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
    setConfirmDeleteKey(key);
    onNotify("请再次点击确认移除（5 秒内有效）");
    confirmTimer.current = window.setTimeout(() => {
      setConfirmDeleteKey(prev => (prev === key ? null : prev));
      confirmTimer.current = null;
    }, 5000);
  }, [confirmDeleteKey, onNotify]);

  useEffect(() => () => {
    if (confirmTimer.current !== null) window.clearTimeout(confirmTimer.current);
  }, []);

  useBackHandler(() => {
    if (showPeers && showIphone) {
      setShowIphone(false);
      onFocus(iphoneIndex);
      return true;
    }
    if (showManualAdd) {
      setShowManualAdd(false);
      onFocus(1);
      return true;
    }
    if (sectionIndex !== 0) {
      setSectionIndex(0);
      onFocus(0);
      return true;
    }
    return false;
  });

  const refreshLocalStatus = useCallback(async () => {
    const check = ++localCheck.current;
    const [engine, environment] = await Promise.all([
      api.getHostEngineStatus().catch(() => null),
      api.getHostEnvironment().catch(() => null),
    ]);
    if (check === localCheck.current) setLocalStatus({ engine, environment });
    return { engine, environment };
  }, []);

  const refreshPeers = useCallback(async () => {
    await Promise.allSettled([refreshDeviceList(), refreshLocalStatus()]);
  }, [refreshDeviceList, refreshLocalStatus]);

  const refreshTailscale = useCallback(async (refresh = false) => {
    const check = ++tailscaleCheck.current;
    const status = await api.getTailscaleStatus(refresh)
      .catch((): TailscaleStatus => ({ state: "disconnected" }));
    if (check === tailscaleCheck.current) setTailscale(status);
  }, []);

  useEffect(() => {
    if (!isTauriEnv()) return;
    let disposed = false;
    const updated = listen("tailscale:status", () => { void refreshTailscale(); }).catch(() => null);
    void updated.then(() => {
      if (!disposed) return refreshTailscale();
    });
    return () => {
      disposed = true;
      ++tailscaleCheck.current;
      void updated.then(unlisten => unlisten?.());
    };
  }, [refreshTailscale]);

  const toggleTailscale = async () => {
    setSavingTailscale(true);
    try {
      await onSaveConfig({ ...config, tailscale_streaming: !config.tailscale_streaming });
      await Promise.all([refreshTailscale(), refreshDeviceList()]);
    } catch (error) {
      onNotify(`更新跨网串流设置失败：${String(error)}`);
    } finally {
      setSavingTailscale(false);
    }
  };

  useEffect(() => {
    void refreshPeers();
    if (!isTauriEnv()) return;
    const updated = listen("settings:changed", () => { void refreshPeers(); });
    return () => {
      void updated.then(unlisten => unlisten());
    };
  }, [refreshPeers]);

  const refreshOnline = useCallback(async () => {
    if (config.streaming_hosts.length === 0) return;
    const entries = await Promise.all(
      config.streaming_hosts.map(async (h) => [h.id, await api.checkHostOnline(h.ip)] as const)
    );
    const map: Record<string, boolean> = {};
    for (const [id, ok] of entries) map[id] = ok;
    setOnlineMap(map);
  }, [config.streaming_hosts]);

  useEffect(() => {
    if (sectionIndex !== 1 || showManualAdd || config.streaming_hosts.length === 0) return;
    void refreshOnline();
    const timer = window.setInterval(() => {
      if (!document.hidden) void refreshOnline();
    }, 8000);
    return () => window.clearInterval(timer);
  }, [sectionIndex, showManualAdd, config.streaming_hosts.length, refreshOnline]);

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
    setShowManualAdd(false);
    onFocus(1);
    onNotify(`已添加 ${host.name}`);
  };

  const refreshApps = useCallback(async (hosts: StreamingHost[], quiet = false) => {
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
  }, [onNotify, onSaveConfig]);

  useEffect(() => {
    if (sectionIndex !== 1 || refreshedCompatOnOpen.current || config.streaming_hosts.length === 0) return;
    refreshedCompatOnOpen.current = true;
    void refreshApps(config.streaming_hosts, true);
  }, [sectionIndex, config.streaming_hosts, refreshApps]);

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
      await api.setupLocalStreamingEnvironment();
      const { engine, environment } = await refreshLocalStatus();
      if (isLocalHostReady(engine, environment)) {
        onNotify("本机串流已就绪，可以接收其他设备的连接。");
      } else {
        onNotify("本机准备已结束，请查看当前串流状态。");
      }
    } catch (err) {
      await refreshLocalStatus();
      onNotify(`本机准备未完成：${String(err)}`);
    } finally {
      setSettingUpEnv(false);
    }
  };

  const handleToggleLocalHost = async (enabled: boolean) => {
    setTogglingHost(true);
    try {
      if (Boolean(config.host_enabled) !== enabled) {
        await onSaveConfig({ ...config, host_enabled: enabled });
      }
      if (enabled) {
        await api.startHostEngine();
        onNotify("已恢复接收串流。");
      } else {
        await api.stopHostEngine();
        onNotify("已暂停接收串流。");
      }
    } catch (err) {
      onNotify(`切换本机被控状态失败：${String(err)}`);
    } finally {
      await refreshLocalStatus();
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
      setPeerAppsForNode(peer.node_id, apps);
      const gameCount = apps.filter((a) => a.toLowerCase() !== "desktop").length;
      onNotify(`已找到 ${gameCount} 款游戏`);
    } catch (e) {
      onNotify(`获取 ${peer.device_name} 游戏列表失败：${String(e)}`);
    } finally {
      setLoadingPeerApps((prev) => ({ ...prev, [peer.node_id]: false }));
    }
  }, [onNotify, setPeerAppsForNode]);

  const handleWakeHost = async (targetName: string, macAddr: string) => {
    try {
      await api.wakeOnLan(macAddr);
      onNotify(`已向 ${targetName} 发送网络唤醒包`);
    } catch (e) {
      onNotify(`唤醒 ${targetName} 失败：${String(e)}`);
    }
  };

  const refreshIndex = sections.length;
  const addIndex = refreshIndex + 1;
  const setupIndex = addIndex + 1;
  const tailscaleIndex = setupIndex + 1;
  const iphoneIndex = tailscaleIndex + 1;
  const iphonePinIndex = iphoneIndex + 1;
  const iphoneSubmitIndex = iphonePinIndex + 1;
  let idxCounter = iphoneSubmitIndex + 1;
  const deviceIPs = new Set([...peers.map(peer => peer.ip), ...config.streaming_hosts.map(host => host.ip)]);
  const compatibleHosts = streaming.discovered.filter(host => !deviceIPs.has(host.ip));
  const addableHosts = discovered.filter(host => !config.streaming_hosts.some(saved => saved.ip === host.ip));
  const engine = localStatus?.engine;
  const environment = localStatus?.environment;
  const hostReady = isLocalHostReady(engine, environment);
  let statusText = "正在检测…";
  let hostAction: { label: string; run: () => Promise<void>; primary?: boolean; busy?: boolean } | undefined;
  if (settingUpEnv) {
    statusText = "正在准备…";
    hostAction = { label: "正在准备…", run: handleOneClickSetup, primary: true, busy: true };
  } else if (togglingHost) {
    statusText = "正在更新…";
    hostAction = { label: "正在更新…", run: async () => {}, busy: true };
  } else if (localStatus && (!engine || !environment)) {
    statusText = "状态读取失败，可刷新设备重试";
  } else if (engine && environment) {
    if (engine.running && !engine.managed_by_us) {
      statusText = `未就绪 · 端口 ${engine.web_port} 被占用`;
      hostAction = { label: "接管串流服务", run: handleOneClickSetup };
    } else if (!engine.installed || !environment.vigembus_installed) {
      statusText = engine.installed ? "未就绪 · 缺少手柄驱动" : "未就绪 · 缺少主机引擎";
      hostAction = { label: "一键完成本机准备", run: handleOneClickSetup, primary: true };
    } else if (hostReady) {
      statusText = "已就绪，可接收串流";
      hostAction = { label: "暂停接收", run: () => handleToggleLocalHost(false) };
    } else {
      statusText = engine.enabled ? "主机引擎未运行" : "已暂停接收";
      hostAction = { label: engine.enabled ? "启动主机引擎" : "恢复接收", run: () => handleToggleLocalHost(true) };
    }
  }

  const resLabel =
    !config.streaming_quality.resolution || config.streaming_quality.resolution === "auto"
      ? "自动分辨率"
      : config.streaming_quality.resolution;
  const fpsLabel = config.streaming_quality.fps === 0 ? "自动帧率" : `${config.streaming_quality.fps} FPS`;
  const bitrateLabel =
    config.streaming_quality.bitrate_kbps === 0
      ? "自动码率"
      : `${Math.round(config.streaming_quality.bitrate_kbps / 1000)} Mbps`;

  return (
    <FeaturePage
      title="游戏串流"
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
              onClick={showPeers ? () => { void refreshPeers(); void refreshTailscale(true); void streaming.discover(); } : refreshOnline}
            >
              <RefreshCw size={16} /> {showPeers ? "刷新设备" : "检测状态"}
            </button>
          )}
        </div>
      }
    >
      {showPeers ? (
        <>
          <div className="stream-local-status">
            <div className="stream-local-summary">
              <span>本机串流</span>
              <span className={hostReady && !togglingHost && !settingUpEnv ? "ready" : undefined} role="status">
                {statusText}
              </span>
            </div>
            {hostAction && (
              <button
                type="button"
                data-tv-idx={setupIndex}
                className={`tv-btn${hostAction.primary ? " primary" : ""}${focusIndex === setupIndex ? " focused" : ""}`}
                disabled={Boolean(hostAction.busy)}
                onMouseEnter={() => onFocus(setupIndex)}
                onFocus={() => onFocus(setupIndex)}
                onClick={() => void hostAction.run()}
              >
                {hostAction.label}
              </button>
            )}
          </div>
          <div className="stream-local-status">
            <div className="stream-local-summary">
              <span>Tailscale 跨网串流</span>
              <span className={tailscale.state === "connected" ? "ready" : undefined} role="status">
                {tailscale.state === "connected" ? `已连接 · ${tailscale.ip}` : tailscaleLabels[tailscale.state]}
              </span>
            </div>
            <button
              type="button"
              data-tv-idx={tailscaleIndex}
              className={`tv-btn${focusIndex === tailscaleIndex ? " focused" : ""}`}
              disabled={savingTailscale}
              onMouseEnter={() => onFocus(tailscaleIndex)}
              onFocus={() => onFocus(tailscaleIndex)}
              onClick={() => void toggleTailscale()}
            >
              {config.tailscale_streaming ? "关闭跨网串流" : "开启跨网串流"}
            </button>
          </div>
          <div className="stream-local-status">
            <div className="stream-local-summary">
              <span>iPhone 串流</span>
            </div>
            <button
              type="button"
              data-tv-idx={iphoneIndex}
              className={`tv-btn${focusIndex === iphoneIndex ? " focused" : ""}`}
              aria-expanded={showIphone}
              aria-controls={showIphone ? "iphone-streaming" : undefined}
              onFocus={() => onFocus(iphoneIndex)}
              onMouseEnter={() => onFocus(iphoneIndex)}
              onClick={() => setShowIphone(open => !open)}
            >
              {showIphone ? "收起配对" : "配对 iPhone"}
            </button>
          </div>
          {showIphone && <IphoneStreaming
            hostReady={Boolean(engine?.enabled && engine.running && engine.managed_by_us)}
            tailscale={tailscale}
            pinIndex={iphonePinIndex}
            submitIndex={iphoneSubmitIndex}
            focusIndex={focusIndex}
            onFocus={onFocus}
          />}
        <p style={{ color: "var(--text-secondary)", fontSize: 13, marginBottom: 14 }}>
          选择电脑即可连接。第一次连接请在主机上允许串流。
        </p>
        {peers.length === 0 && compatibleHosts.length === 0 ? (
          <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
            <Link2 size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
            <div style={{ fontSize: 18, marginBottom: 6 }}>暂未发现其他 BigScreen TV 设备</div>
            <div style={{ color: "var(--text-secondary)" }}>
              在同一局域网或 Tailscale 网络的电脑上启动 BigScreen TV，设备会自动出现在此处。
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
            const remoteApps = (peerApps[peer.node_id] ?? []).filter(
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
                        {connectionLabels[peer.connection]} · {peer.ip} · BigScreen {peer.version ? `v${peer.version}` : "版本未知"} · {peer.stream_block_reason}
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
                      <Play size={16} /> {!peer.online && peer.trusted && peer.mac ? "唤醒并串流" : peer.stream_authorized ? "串流桌面" : "连接并串流"}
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
                          <RefreshCw size={16} /> {loadingApps ? "正在读取…" : "查看应用"}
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
                          className={`tv-btn danger ${confirmDeleteKey === `peer:${peer.node_id}` ? "tv-confirm-danger" : ""} ${focusIndex === removeIdx ? "focused" : ""}`}
                          aria-label={`解除与 ${peer.device_name} 的互信`}
                          title="解除互信"
                          onMouseEnter={() => onFocus(removeIdx)}
                          disabled={launching}
                          onClick={() => armConfirm(`peer:${peer.node_id}`, () => handleRemoveTrustedPeer(peer))}
                        >
                          <Trash2 size={16} />
                          {confirmDeleteKey === `peer:${peer.node_id}` ? "确认解除？" : null}
                        </button>
                      </>
                    )}
                  </div>
                </div>

                {peer.trusted && remoteApps.length > 0 && (
                  <div className="ps5-stream-apps" style={{ marginTop: 14 }}>
                    {remoteApps.map((appName) => {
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
                          <div className="ps5-stream-app-title">{streamAppLabel(appName)}</div>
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
      ) : showAdd ? (() => {
        const nameIdx = idxCounter + addableHosts.length;
        const ipIdx = nameIdx + 1;
        const macIdx = nameIdx + 2;
        const hostIdx = nameIdx + 3;
        const saveIdx = nameIdx + 4;
        return (
        <form className="tv-panel" onSubmit={handleAddHost}>
          <div className="tv-page-actions">
            <button
              type="button"
              data-tv-idx={refreshIndex}
              className={`tv-btn ${focusIndex === refreshIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(refreshIndex)}
              onFocus={() => onFocus(refreshIndex)}
              disabled={discovering}
              onClick={discover}
            >
              <RefreshCw size={16} /> {discovering ? "正在搜索局域网…" : "搜索局域网"}
            </button>
            {addableHosts.map((host, index) => {
              const btnIdx = idxCounter + index;
              return (
                <button
                  key={host.ip}
                  type="button"
                  data-tv-idx={btnIdx}
                  className={`tv-btn ${focusIndex === btnIdx ? "focused" : ""}`}
                  onMouseEnter={() => onFocus(btnIdx)}
                  onFocus={() => onFocus(btnIdx)}
                  onClick={() => {
                    setName(host.name);
                    setIp(host.ip);
                    setMoonlightHost("");
                  }}
                >
                  {host.name} · {host.ip}
                </button>
              );
            })}
          </div>
          <div className="tv-form-grid">
            <label>
              <span className="tv-field-label">主机名称</span>
              <input
                data-tv-idx={nameIdx}
                className={`tv-input ${focusIndex === nameIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(nameIdx)}
                onFocus={() => onFocus(nameIdx)}
                placeholder="书房 4090 主机"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">局域网 IP</span>
              <input
                data-tv-idx={ipIdx}
                className={`tv-input ${focusIndex === ipIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(ipIdx)}
                onFocus={() => onFocus(ipIdx)}
                placeholder="192.168.1.100"
                value={ip}
                onChange={(e) => setIp(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">MAC 地址（可选，用于唤醒）</span>
              <input
                data-tv-idx={macIdx}
                className={`tv-input ${focusIndex === macIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(macIdx)}
                onFocus={() => onFocus(macIdx)}
                placeholder="AA:BB:CC:DD:EE:FF"
                value={mac}
                onChange={(e) => setMac(e.target.value)}
              />
            </label>
            <label>
              <span className="tv-field-label">Moonlight 主机名（可选）</span>
              <input
                data-tv-idx={hostIdx}
                className={`tv-input ${focusIndex === hostIdx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(hostIdx)}
                onFocus={() => onFocus(hostIdx)}
                placeholder="默认同 IP"
                value={moonlightHost}
                onChange={(e) => setMoonlightHost(e.target.value)}
              />
            </label>
            <button
              type="submit"
              data-tv-idx={saveIdx}
              className={`tv-btn primary ${focusIndex === saveIdx ? "focused" : ""}`}
              onMouseEnter={() => onFocus(saveIdx)}
              onFocus={() => onFocus(saveIdx)}
            >
              保存
            </button>
          </div>
        </form>
        );
      })() : config.streaming_hosts.length === 0 ? (
        <div className="tv-panel" style={{ textAlign: "center", padding: 48 }}>
          <Wifi size={48} color="#60a5fa" style={{ marginBottom: 12 }} />
          <div style={{ fontSize: 18, marginBottom: 6 }}>还没有配置局域网游戏 PC</div>
          <div style={{ color: "var(--text-secondary)" }}>
            在游戏电脑上运行 Sunshine 或 Apollo 后，选择「手动添加兼容主机」。
          </div>
        </div>
      ) : (
        config.streaming_hosts.map((host) => {
          const isOnline = onlineMap[host.id];
          const wakeIdx = !isOnline && host.mac ? idxCounter++ : -1;
          const refreshIdx = idxCounter++;
          const pairIdx = idxCounter++;
          const desktopIdx = idxCounter++;
          const deleteIdx = idxCounter++;
          const apps = host.apps.filter(appTitle => appTitle.toLowerCase() !== "desktop");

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
                      兼容模式地址：{host.ip}{host.mac ? ` · MAC ${host.mac}` : ""}
                    </div>
                  </div>
                </div>
                <div className="tv-page-actions">
                  {wakeIdx >= 0 && (
                    <button
                      type="button"
                      data-tv-idx={wakeIdx}
                      className={`tv-btn ${focusIndex === wakeIdx ? "focused" : ""}`}
                      onMouseEnter={() => onFocus(wakeIdx)}
                      onFocus={() => onFocus(wakeIdx)}
                      onClick={() => void handleWakeHost(host.name, host.mac)}
                    >
                      <Power size={16} /> 唤醒主机
                    </button>
                  )}
                  <button
                    type="button"
                    data-tv-idx={refreshIdx}
                    className={`tv-btn ${focusIndex === refreshIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(refreshIdx)}
                    onFocus={() => onFocus(refreshIdx)}
                    disabled={refreshing}
                    onClick={() => void refreshApps([host])}
                  >
                    <RefreshCw size={16} /> 刷新应用
                  </button>
                  <button
                    type="button"
                    data-tv-idx={pairIdx}
                    className={`tv-btn ${focusIndex === pairIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(pairIdx)}
                    onFocus={() => onFocus(pairIdx)}
                    disabled={launching}
                    onClick={() => void streaming.start({ kind: "compatible", host }, "Desktop", true)}
                  >
                    <KeyRound size={16} /> 配对主机
                  </button>
                  <button
                    type="button"
                    data-tv-idx={desktopIdx}
                    className={`tv-btn primary ${focusIndex === desktopIdx ? "focused" : ""}`}
                    onMouseEnter={() => onFocus(desktopIdx)}
                    onFocus={() => onFocus(desktopIdx)}
                    onClick={() => void streaming.start({ kind: "compatible", host })}
                    disabled={launching}
                  >
                    <Play size={16} /> 串流桌面
                  </button>
                  <button
                    type="button"
                    data-tv-idx={deleteIdx}
                    className={`tv-btn danger ${confirmDeleteKey === `host:${host.id}` ? "tv-confirm-danger" : ""} ${focusIndex === deleteIdx ? "focused" : ""}`}
                    aria-label={`移除 ${host.name}`}
                    onMouseEnter={() => onFocus(deleteIdx)}
                    onFocus={() => onFocus(deleteIdx)}
                    onClick={() => armConfirm(`host:${host.id}`, () => handleDelete(host.id))}
                  >
                    <Trash2 size={16} />
                    {confirmDeleteKey === `host:${host.id}` ? "确认移除？" : null}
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
                        type="button"
                        data-tv-idx={appIdx}
                        className={`ps5-stream-app ${focusIndex === appIdx ? "focused" : ""}`}
                        onMouseEnter={() => onFocus(appIdx)}
                        onFocus={() => onFocus(appIdx)}
                        onClick={() => void streaming.start({ kind: "compatible", host }, appName)}
                        disabled={launching}
                      >
                        <div className="ps5-stream-app-title">{streamAppLabel(appName)}</div>
                        <div className="ps5-stream-app-meta">{resLabel} · {fpsLabel}</div>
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
