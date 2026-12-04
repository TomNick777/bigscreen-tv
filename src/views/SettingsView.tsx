import React, { useEffect, useState } from "react";
import { Check, CheckCircle2, Download, Image, LayoutGrid, Minimize2, Monitor, Plus, RefreshCw, Save, QrCode, Trash2, Volume2, Wifi, Wrench } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { version } from "../../package.json";
import { api, isTauriEnv } from "../api/tauri";
import { clearPosterCache } from "./MediaPoster";

import { useSecondaryNav } from "../hooks/useSecondaryNav";
import type { useAppUpdate } from "../hooks/useAppUpdate";
import type {
  AppConfig,
  AudioDeviceInfo,
  DisplayInfo,
  DownloadProgress,
  HomeLayoutId,
  HostEngineStatus,
  HostEnvironmentStatus,
  LaunchMode,
  LocalPeerInfo,
  MediaServerKind,
  NetworkShareKind,
  ToolStatus,
} from "../types";

export interface SettingsDevices {
  displays: DisplayInfo[];
  audioDevices: AudioDeviceInfo[];
  tools: ToolStatus[];
}

interface SettingsViewProps {
  appUpdate?: ReturnType<typeof useAppUpdate>;
  mobileDevices?: SettingsDevices;
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig) => Promise<void>;
  onNotify: (msg: string) => void;
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  appUpdate,
  mobileDevices,
  focusIndex,
  config,
  onFocus,
  onSaveConfig,
  onNotify,
}) => {
  const [displays, setDisplays] = useState<DisplayInfo[]>([]);
  const [audioDevices, setAudioDevices] = useState<AudioDeviceInfo[]>([]);
  const [tools, setTools] = useState<ToolStatus[]>([]);
  const [downloading, setDownloading] = useState<Record<string, DownloadProgress>>({});
  const [manualPaths, setManualPaths] = useState<Record<string, string>>({});
  const [tmdbKey, setTmdbKey] = useState(config.tmdb_api_key ?? "");
  const [localPeer, setLocalPeer] = useState<LocalPeerInfo | null>(null);
  const [deviceNameInput, setDeviceNameInput] = useState("");
  const [hostStatus, setHostStatus] = useState<HostEngineStatus | null>(null);
  const [hostEnv, setHostEnv] = useState<HostEnvironmentStatus | null>(null);
  const [togglingHost, setTogglingHost] = useState(false);
  const [installingDriver, setInstallingDriver] = useState<string | null>(null);

  // Media server form
  const [srvKind, setSrvKind] = useState<MediaServerKind>("jellyfin");
  const [srvName, setSrvName] = useState("");
  const [srvUrl, setSrvUrl] = useState("");
  const [srvKey, setSrvKey] = useState("");
  const [srvUser, setSrvUser] = useState("");

  // Network share form
  const [shKind, setShKind] = useState<NetworkShareKind>("smb");
  const [shName, setShName] = useState("");
  const [shPath, setShPath] = useState("");
  const [shUser, setShUser] = useState("");
  const [shPass, setShPass] = useState("");

  const refreshSystem = async () => {
    const [d, a, t] = mobileDevices
      ? [mobileDevices.displays, mobileDevices.audioDevices, mobileDevices.tools]
      : await Promise.all([
      api.getDisplays(),
      api.getAudioDevices(),
      api.detectTools(),
    ]);
    setDisplays(d);
    setAudioDevices(a);
    setTools(t);
    const mp: Record<string, string> = {};
    for (const item of t) {
      mp[item.id] = item.path || "";
    }
    setManualPaths(mp);
  };

  useEffect(() => {
    void refreshSystem().catch(error => onNotify(String(error)));
    if (!mobileDevices) {
      void api.getLocalPeerInfo().then((info) => {
        if (info) {
          setLocalPeer(info);
          setDeviceNameInput(info.device_name);
        }
      }).catch(() => {});
      void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
      void api.getHostEnvironment().then(setHostEnv).catch(() => {});
    }
    let unlisten: (() => void) | undefined;
    if (isTauriEnv()) {
      listen<DownloadProgress>("tool:download-progress", (e) => {
        setDownloading(prev => prev[e.payload.tool] ? { ...prev, [e.payload.tool]: e.payload } : prev);
      }).then((fn) => {
        unlisten = fn;
      });
    }
    return () => unlisten?.();
  }, [mobileDevices]);

  useEffect(() => setTmdbKey(config.tmdb_api_key ?? ""), [config.tmdb_api_key]);

  const saveConfig = async (next: AppConfig) => {
    try {
      await onSaveConfig(next);
      return true;
    } catch (error) {
      onNotify(String(error));
      return false;
    }
  };

  const handleDownloadTool = async (toolId: string) => {
    setDownloading(previous => ({
      ...previous,
      [toolId]: { tool: toolId, downloaded: 0, total: null, stage: "connecting" },
    }));
    try {
      onNotify(`正在从 GitHub 下载 ${toolId} 便携版...`);
      const path = await api.downloadTool(toolId);
      setTools(previous => previous.map(tool => tool.id === toolId ? { ...tool, installed: true, path } : tool));
      setManualPaths(previous => ({ ...previous, [toolId]: path }));
      if (toolId === "apollo") {
        void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
      }
      onNotify(`${toolId} 下载并配置完成`);
    } catch (e) {
      onNotify(`下载失败: ${String(e)}`);
    } finally {
      setDownloading(previous => {
        const next = { ...previous };
        delete next[toolId];
        return next;
      });
    }
  };

  const handleSaveToolPath = async (toolId: string) => {
    const pathVal = manualPaths[toolId]?.trim() || null;
    const nextTools = { ...config.tools };
    if (toolId === "moonlight") nextTools.moonlight_path = pathVal;
    if (toolId === "apollo") nextTools.apollo_path = pathVal;
    if (!await saveConfig({ ...config, tools: nextTools })) return;
    if (!mobileDevices) {
      await refreshSystem();
      void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
      void api.getHostEnvironment().then(setHostEnv).catch(() => {});
    }
    onNotify(`已保存 ${toolId} 路径`);
  };

  const handleToggleHostEnabled = async (enabled: boolean) => {
    setTogglingHost(true);
    try {
      if (!await saveConfig({ ...config, host_enabled: enabled })) return;
      if (enabled) {
        try {
          const st = await api.startHostEngine();
          setHostStatus(st);
          onNotify("已开启被控并启动托管 Apollo 主机引擎");
        } catch (err) {
          onNotify(`已开启被控开关，但启动 Apollo 失败：${String(err)}`);
          void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
        }
      } else {
        const st = await api.stopHostEngine();
        setHostStatus(st);
        onNotify("已关闭被控并停止托管 Apollo 主机引擎");
      }
    } finally {
      setTogglingHost(false);
    }
  };

  const handleAddServer = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!srvName.trim() || !srvUrl.trim()) return;
    if (!await saveConfig({
      ...config,
      media_servers: [
        ...config.media_servers,
        {
          id: `srv_${Date.now()}`,
          kind: srvKind,
          name: srvName.trim(),
          url: srvUrl.trim(),
          api_key: srvKey.trim(),
          user_id: srvUser.trim() || null,
        },
      ],
    })) return;
    setSrvName("");
    setSrvUrl("");
    setSrvKey("");
    setSrvUser("");
    onNotify("已添加媒体服务器");
  };

  const handleAddShare = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!shName.trim() || !shPath.trim()) return;
    if (!await saveConfig({
      ...config,
      network_shares: [
        ...config.network_shares,
        {
          id: `sh_${Date.now()}`,
          kind: shKind,
          name: shName.trim(),
          path: shPath.trim(),
          username: shUser.trim() || null,
          password: shPass.trim() || null,
        },
      ],
    })) return;
    setShName("");
    setShPath("");
    setShUser("");
    setShPass("");
    onNotify("已添加网络共享目录");
  };

  const handleSaveArtwork = async (e: React.FormEvent) => {
    e.preventDefault();
    const key = tmdbKey.trim() || null;
    if (await saveConfig({ ...config, tmdb_api_key: key })) {
      if (key !== config.tmdb_api_key) clearPosterCache();
      setTmdbKey(key ?? "");
      onNotify("已保存图像获取设置");
    }
  };

  const handleSelectHomeLayout = async (nextLayout: HomeLayoutId) => {
    if ((config.home_layout ?? "ps5") === nextLayout) return;
    if (await saveConfig({ ...config, home_layout: nextLayout })) {
      onNotify(nextLayout === "shelves" ? "已切换为原横向排列布局" : "已切换为 PS5 沉浸布局");
    }
  };

  const handleSelectLaunchMode = async (nextMode: LaunchMode) => {
    if ((config.launch_mode ?? "tv") === nextMode) return;
    if (await saveConfig({ ...config, launch_mode: nextMode })) {
      if (!mobileDevices && hostEnv?.auto_start_enabled) {
        void api.setWindowsAutoStart(true, nextMode === "tray").then(setHostEnv).catch(() => {});
      }
      onNotify(nextMode === "tray" ? "已设为托盘后台模式（关闭窗口将最小化到托盘）" : "已设为 TV 全屏模式");
    }
  };

  const handleToggleAutoStart = async (enabled: boolean) => {
    try {
      const trayMode = (config.launch_mode ?? "tv") === "tray";
      const updated = await api.setWindowsAutoStart(enabled, trayMode);
      setHostEnv(updated);
      onNotify(
        enabled
          ? trayMode
            ? "已开启开机自动启动（托盘静默后台）"
            : "已开启开机自动启动（TV 全屏模式）"
          : "已关闭开机自动启动"
      );
    } catch (error) {
      onNotify(`设置开机自启失败：${String(error)}`);
    }
  };

  const handleInstallDriver = async (kind: "vigembus" | "apollo-vdd") => {
    setInstallingDriver(kind);
    try {
      const msg =
        kind === "vigembus"
          ? await api.installVigembusDriver()
          : await api.installApolloServiceAndVdd();
      onNotify(`${msg}，安装完成后点击「重新检测」刷新状态`);
    } catch (error) {
      onNotify(`引导安装失败：${String(error)}`);
    } finally {
      setInstallingDriver(null);
    }
  };

  const refreshHostEnvironment = async () => {
    try {
      const [status, env] = await Promise.all([
        api.getHostEngineStatus(),
        api.getHostEnvironment(),
      ]);
      setHostStatus(status);
      setHostEnv(env);
      onNotify("已刷新主机驱动与服务状态");
    } catch (error) {
      onNotify(`检测失败：${String(error)}`);
    }
  };

  const handleSaveDeviceName = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = deviceNameInput.trim();
    if (!trimmed) return;
    try {
      const updated = await api.updateLocalDeviceName(trimmed);
      setLocalPeer(updated);
      setDeviceNameInput(updated.device_name);
      onNotify(`本机设备名称已更新为「${updated.device_name}」`);
    } catch (error) {
      onNotify(`更新设备名称失败：${String(error)}`);
    }
  };

  const sections = [
    { id: "pairing", label: "常规与配对", icon: <QrCode size={17} /> },
    { id: "display", label: "显示与音频", icon: <Monitor size={17} /> },
    { id: "streaming", label: "串流画质", icon: <Wifi size={17} /> },
    { id: "tools", label: "集成工具", icon: <Wrench size={17} /> },
    { id: "media", label: "媒体库与刮削", icon: <Image size={17} /> },
  ] as const;
  const [sectionIdx, setSectionIdx] = useState(0);
  const selectSection = (next: number) => {
    setSectionIdx(next);
    onFocus(next);
  };
  useSecondaryNav(mobileDevices ? 0 : sections.length, sectionIdx, selectSection);
  const showAll = Boolean(mobileDevices);
  const activeId = sections[sectionIdx]?.id ?? "pairing";

  let idx = showAll ? 0 : sections.length;
  const updateIndex = !showAll && appUpdate?.enabled && activeId === "pairing" ? idx++ : -1;
  const layoutPs5Index = (showAll || activeId === "pairing") ? idx++ : -1;
  const layoutShelvesIndex = (showAll || activeId === "pairing") ? idx++ : -1;
  const launchTvIndex = (showAll || activeId === "pairing") ? idx++ : -1;
  const launchTrayIndex = (showAll || activeId === "pairing") ? idx++ : -1;
  const hideTrayIndex = !mobileDevices && (showAll || activeId === "pairing") ? idx++ : -1;
  const refreshIndex = (showAll || activeId === "display") ? idx++ : -1;
  const switchIndex = (showAll || activeId === "display") ? idx++ : -1;

  return (
    <div className="settings-view">
      <div className={showAll ? "settings-grid" : "settings-layout"}>
        {!showAll && (
          <aside className="settings-sidebar" aria-label="设置目录">
            {sections.map((sec, i) => (
              <button
                key={sec.id}
                type="button"
                data-tv-idx={i}
                aria-current={sectionIdx === i ? "true" : undefined}
                className={`settings-nav-item ${sectionIdx === i ? "active" : ""} ${focusIndex === i ? "focused" : ""}`}
                onMouseEnter={() => onFocus(i)}
                onClick={() => selectSection(i)}
              >
                {sec.icon}
                <span>{sec.label}</span>
              </button>
            ))}
          </aside>
        )}
        <div className="settings-content">
      {(showAll || activeId === "pairing") && <>
      {appUpdate && updateIndex >= 0 && (
        <div className="tv-panel">
          <div className="settings-panel-heading">
            <div>
              <div style={{ fontSize: 19, fontWeight: 700 }}>软件更新</div>
              <div style={{ fontSize: 13, color: "var(--text-secondary)" }}>当前版本 {version} · GitHub Releases</div>
            </div>
          </div>
          <button
            type="button"
            data-tv-idx={updateIndex}
            className={`tv-btn ${focusIndex === updateIndex ? "focused" : ""}`}
            onMouseEnter={() => onFocus(updateIndex)}
            disabled={appUpdate.busy}
            onClick={appUpdate.run}
          >
            <Download size={16} /> {appUpdate.label}
          </button>
        </div>
      )}
      {!mobileDevices && <p>手机扫码设置已停用，请在本机编辑设置。</p>}
      <div className="tv-panel">
        <div className="settings-panel-heading">
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700 }}>
            <LayoutGrid size={22} color="#60a5fa" /> 首页布局
          </div>
        </div>
        <div className="layout-options-grid" role="radiogroup" aria-label="首页布局">
          {(
            [
              {
                id: "ps5" as HomeLayoutId,
                idx: layoutPs5Index,
                title: "PS5 沉浸布局",
                desc: "顶部单排卡带 + 左下巨幅焦点预览，突出全屏动态背景",
              },
              {
                id: "shelves" as HomeLayoutId,
                idx: layoutShelvesIndex,
                title: "原横向排列布局",
                desc: "多行横向滚动货架，一屏平铺浏览全部最近、关注与片库栏目",
              },
            ] as const
          ).map((opt) => {
            const selected = (config.home_layout ?? "ps5") === opt.id;
            return (
              <button
                key={opt.id}
                type="button"
                role="radio"
                aria-checked={selected}
                data-tv-idx={opt.idx}
                className={`layout-option-card ${selected ? "selected" : ""} ${focusIndex === opt.idx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(opt.idx)}
                onClick={() => handleSelectHomeLayout(opt.id)}
              >
                <div className="layout-option-head">
                  <span className="layout-option-title">{opt.title}</span>
                  {selected && (
                    <span className="layout-option-badge">
                      <Check size={13} /> 当前使用
                    </span>
                  )}
                </div>
                <div className="layout-option-desc">{opt.desc}</div>
              </button>
            );
          })}
        </div>
      </div>

      <div className="tv-panel">
        <div className="settings-panel-heading">
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700 }}>
            <Minimize2 size={22} color="#60a5fa" /> 运行模式与设备互联
          </div>
          {!mobileDevices && (
            <button
              type="button"
              data-tv-idx={hideTrayIndex}
              className={`tv-btn ${focusIndex === hideTrayIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(hideTrayIndex)}
              onClick={() => void api.hideToTray()}
            >
              <Minimize2 size={16} /> 立即隐藏到托盘
            </button>
          )}
        </div>
        <div className="layout-options-grid" role="radiogroup" aria-label="启动模式">
          {(
            [
              {
                id: "tv" as LaunchMode,
                idx: launchTvIndex,
                title: "TV 全屏模式",
                desc: "适合客厅主机：启动直接全屏并按设置切换电视显示与音频",
              },
              {
                id: "tray" as LaunchMode,
                idx: launchTrayIndex,
                title: "托盘后台模式",
                desc: "适合书房/主力机：启动静默驻留托盘，不抢占桌面，保持局域网互联在线",
              },
            ] as const
          ).map((opt) => {
            const selected = (config.launch_mode ?? "tv") === opt.id;
            return (
              <button
                key={opt.id}
                type="button"
                role="radio"
                aria-checked={selected}
                data-tv-idx={opt.idx}
                className={`layout-option-card ${selected ? "selected" : ""} ${focusIndex === opt.idx ? "focused" : ""}`}
                onMouseEnter={() => onFocus(opt.idx)}
                onClick={() => handleSelectLaunchMode(opt.id)}
              >
                <div className="layout-option-head">
                  <span className="layout-option-title">{opt.title}</span>
                  {selected && (
                    <span className="layout-option-badge">
                      <Check size={13} /> 当前使用
                    </span>
                  )}
                </div>
                <div className="layout-option-desc">{opt.desc}</div>
              </button>
            );
          })}
        </div>

        <label style={{ display: "flex", alignItems: "flex-start", gap: 10, marginTop: 16, cursor: "pointer" }}>
          <input
            type="checkbox"
            checked={config.host_enabled ?? false}
            disabled={togglingHost}
            onChange={(e) => void handleToggleHostEnabled(e.target.checked)}
            style={{ marginTop: 3 }}
          />
          <div style={{ flex: 1 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
              <span style={{ fontSize: 15, fontWeight: 600 }}>允许其他设备串流此电脑（托管 Apollo 主机）</span>
              {!mobileDevices && hostStatus && (
                <span
                  style={{
                    padding: "2px 8px",
                    borderRadius: 999,
                    fontSize: 11,
                    fontWeight: 700,
                    background: hostStatus.running
                      ? "rgba(52, 211, 153, 0.2)"
                      : hostStatus.installed
                        ? "rgba(148, 163, 184, 0.2)"
                        : "rgba(251, 191, 36, 0.2)",
                    color: hostStatus.running
                      ? "#34d399"
                      : hostStatus.installed
                        ? "#94a3b8"
                        : "#fbbf24",
                  }}
                >
                  {hostStatus.running ? "运行中" : hostStatus.installed ? "已安装 · 未运行" : "未安装 Apollo"}
                </span>
              )}
            </div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
              开启后可通过 Moonlight 手动连接本机（独立隔离配置目录，不覆盖系统已有 Sunshine）。
            </div>
            {!mobileDevices && hostStatus && !hostStatus.installed && (
              <div style={{ marginTop: 8 }}>
                <button
                  type="button"
                  className="tv-btn primary"
                  disabled={Boolean(downloading.apollo)}
                  onClick={(e) => {
                    e.preventDefault();
                    void handleDownloadTool("apollo");
                  }}
                >
                  <Download size={15} /> {downloading.apollo ? "正在下载 Apollo…" : "Apollo 手动安装说明"}
                </button>
              </div>
            )}
          </div>
        </label>

        <label style={{ display: "flex", alignItems: "flex-start", gap: 10, marginTop: 14, cursor: "pointer" }}>
          <input
            type="checkbox"
            checked={config.auto_sync_config ?? true}
            onChange={(e) =>
              void saveConfig({ ...config, auto_sync_config: e.target.checked }).then((ok) => {
                if (ok) {
                  onNotify(e.target.checked ? "已开启互信设备自动静默同步配置" : "已关闭自动同步配置");
                }
              })
            }
            style={{ marginTop: 3 }}
          />
          <div>
            <div style={{ fontSize: 15, fontWeight: 600 }}>互信设备间自动静默同步共享配置</div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
              开启后，已互信的局域网设备将通过 mTLS 加密通道自动同步 NAS 共享目录、媒体服务器、TMDB API Key、手动刮削与观影进度。
            </div>
          </div>
        </label>

        {!mobileDevices && hostEnv && (
          <>
            <label style={{ display: "flex", alignItems: "flex-start", gap: 10, marginTop: 14, cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={hostEnv.auto_start_enabled}
                onChange={(e) => void handleToggleAutoStart(e.target.checked)}
                style={{ marginTop: 3 }}
              />
              <div>
                <div style={{ fontSize: 15, fontWeight: 600 }}>开机自动启动 BigScreen TV</div>
                <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
                  自动跟随上方运行模式：{config.launch_mode === "tray" ? "开机静默最小化到系统托盘（--tray）" : "开机进入 TV 全屏界面"}。
                </div>
              </div>
            </label>

            <div
              style={{
                marginTop: 16,
                padding: 14,
                borderRadius: 12,
                background: "rgba(15, 23, 42, 0.45)",
                border: "1px solid rgba(148, 163, 184, 0.16)",
                display: "flex",
                flexDirection: "column",
                gap: 10,
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                <div style={{ fontSize: 14, fontWeight: 700 }}>主机驱动与系统服务就绪检查</div>
                <button type="button" className="tv-btn" style={{ padding: "6px 12px", fontSize: 13 }} onClick={() => void refreshHostEnvironment()}>
                  <RefreshCw size={14} /> 重新检测
                </button>
              </div>

              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                <div style={{ fontSize: 13 }}>
                  <strong>ViGEmBus 虚拟手柄驱动</strong>
                  <span style={{ marginLeft: 8, color: hostEnv.vigembus_installed ? "#34d399" : "#fbbf24" }}>
                    {hostEnv.vigembus_installed ? "已就绪" : "未安装（串流手柄输入必需）"}
                  </span>
                </div>
                {!hostEnv.vigembus_installed && (
                  <button
                    type="button"
                    className="tv-btn"
                    style={{ padding: "6px 12px", fontSize: 13 }}
                    disabled={installingDriver !== null}
                    onClick={() => void handleInstallDriver("vigembus")}
                  >
                    <Download size={14} /> {installingDriver === "vigembus" ? "下载中…" : "ViGEmBus 手动安装说明"}
                  </button>
                )}
              </div>

              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                <div style={{ fontSize: 13 }}>
                  <strong>虚拟显示器驱动</strong>
                  <span style={{ marginLeft: 8, color: hostEnv.vdd_installed ? "#34d399" : "#94a3b8" }}>
                    {hostEnv.vdd_installed ? `已就绪 (${hostEnv.vdd_name ?? "VDD"})` : "未检测到（可选，用于自动匹配电视分辨率与 HDR）"}
                  </span>
                </div>
                {(!hostEnv.vdd_installed || !hostEnv.service_registered) && (
                  <button
                    type="button"
                    className="tv-btn"
                    style={{ padding: "6px 12px", fontSize: 13 }}
                    disabled={installingDriver !== null}
                    onClick={() => void handleInstallDriver("apollo-vdd")}
                  >
                    <Download size={14} /> {installingDriver === "apollo-vdd" ? "下载中…" : "虚拟屏 / 系统服务安装说明"}
                  </button>
                )}
              </div>

              <div style={{ fontSize: 13 }}>
                <strong>Windows 后台系统服务</strong>
                <span style={{ marginLeft: 8, color: hostEnv.service_registered ? "#34d399" : "#94a3b8" }}>
                  {hostEnv.service_registered
                    ? "已注册（支持 UAC 弹窗与锁屏界面远程操控）"
                    : "当前为便携托管模式（系统服务需手动安装）"}
                </span>
              </div>
            </div>
          </>
        )}

        {!mobileDevices && localPeer && (
          <form onSubmit={handleSaveDeviceName} style={{ marginTop: 16, display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ fontSize: 13, color: "var(--text-secondary)" }}>
              本机互联标识：{localPeer.ip ?? "未连入局域网"}:{localPeer.port || "--"}
              {localPeer.mac ? ` · MAC ${localPeer.mac}` : ""}
            </div>
            <div style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
              <input
                className="tv-input"
                style={{ flex: "1 1 240px" }}
                placeholder="输入本机在局域网中显示的设备名称"
                value={deviceNameInput}
                onChange={(e) => setDeviceNameInput(e.target.value)}
              />
              <button type="submit" className="tv-btn primary">
                <Save size={16} /> 保存设备名
              </button>
            </div>
          </form>
        )}
      </div>
      </>}

      {/* Display & Audio */}
      {(showAll || activeId === "display") && (
      <div className="tv-panel">
        <div className="settings-panel-heading">
          <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700 }}>
            <Monitor size={22} color="#60a5fa" /> 电视显示与音频自动切换
          </div>
          {!mobileDevices && <div className="tv-page-actions">
            <button
              data-tv-idx={refreshIndex}
              className={`tv-btn ${focusIndex === refreshIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(refreshIndex)}
              onClick={refreshSystem}
            >
              <RefreshCw size={16} /> 刷新设备
            </button>
            <button
              data-tv-idx={switchIndex}
              className={`tv-btn primary ${focusIndex === switchIndex ? "focused" : ""}`}
              onMouseEnter={() => onFocus(switchIndex)}
              onClick={() =>
                api
                  .switchToTvEnvironment(
                    config.display_settings.tv_monitor_name,
                    config.display_settings.tv_audio_device_id
                  )
                  .then(() => onNotify("已切换到电视显示与音频"))
                  .catch((e) => onNotify(`切换失败: ${String(e)}`))
              }
            >
              立即测试切换
            </button>
          </div>}
        </div>

        <div className="settings-fields">
          <div>
            <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>目标电视显示器</div>
            <select
              className="tv-select"
              aria-label="目标电视显示器"
              value={config.display_settings.tv_monitor_name || ""}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  display_settings: {
                    ...config.display_settings,
                    tv_monitor_name: e.target.value || null,
                  },
                })
              }
            >
              <option value="">不自动切换（使用当前主显示器）</option>
              {displays.map((d) => (
                <option key={d.name} value={d.name}>
                  {d.friendly_name} ({d.width}x{d.height}) {d.is_primary ? "[当前主屏]" : ""}
                </option>
              ))}
            </select>
          </div>

          <div>
            <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>
              <Volume2 size={14} style={{ verticalAlign: "middle", marginRight: 4 }} />
              目标电视音频输出设备
            </div>
            <select
              className="tv-select"
              aria-label="目标电视音频输出设备"
              value={config.display_settings.tv_audio_device_id || ""}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  display_settings: {
                    ...config.display_settings,
                    tv_audio_device_id: e.target.value || null,
                  },
                })
              }
            >
              <option value="">不自动切换（使用系统默认音频）</option>
              {audioDevices.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name} {a.is_default ? "[当前默认]" : ""}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div style={{ display: "flex", gap: 28, marginTop: 16, flexWrap: "wrap" }}>
          <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={config.display_settings.auto_switch_on_launch}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  display_settings: {
                    ...config.display_settings,
                    auto_switch_on_launch: e.target.checked,
                  },
                })
              }
            />
            启动软件时自动切换到电视屏幕与音频
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={config.display_settings.restore_on_exit}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  display_settings: {
                    ...config.display_settings,
                    restore_on_exit: e.target.checked,
                  },
                })
              }
            />
            退出软件时自动恢复原有桌面显示器与音频
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
            <input
              type="checkbox"
              checked={config.ui_sounds}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  ui_sounds: e.target.checked,
                })
              }
            />
            启用主机界面交互音效
          </label>
        </div>
      </div>
      )}

      {/* Streaming Quality */}
      {(showAll || activeId === "streaming") && (
      <div className="tv-panel">
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700, marginBottom: 14 }}>
          <Wifi size={22} color="#60a5fa" /> Moonlight 串流画质预设
        </div>
        <div className="settings-fields">
          <div>
            <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>分辨率</div>
            <select
              className="tv-select"
              aria-label="分辨率"
              value={config.streaming_quality.resolution}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  streaming_quality: { ...config.streaming_quality, resolution: e.target.value },
                })
              }
            >
              <option value="auto">自动适配当前屏幕（推荐）</option>
              <option value="1920x1080">1080p (1920x1080)</option>
              <option value="2560x1440">1440p (2560x1440)</option>
              <option value="3840x2160">4K (3840x2160)</option>
            </select>
          </div>
          <div>
            <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>帧率 (FPS)</div>
            <select
              className="tv-select"
              aria-label="帧率"
              value={config.streaming_quality.fps}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  streaming_quality: { ...config.streaming_quality, fps: Number(e.target.value) },
                })
              }
            >
              <option value={0}>自动匹配屏幕刷新率（推荐）</option>
              <option value={60}>60 FPS</option>
              <option value={120}>120 FPS</option>
              <option value={144}>144 FPS</option>
            </select>
          </div>
          <div>
            <div style={{ fontSize: 13, marginBottom: 6, color: "var(--text-secondary)" }}>码率</div>
            <select
              className="tv-select"
              aria-label="码率"
              value={config.streaming_quality.bitrate_kbps}
              onChange={(e) =>
                saveConfig({
                  ...config,
                  streaming_quality: {
                    ...config.streaming_quality,
                    bitrate_kbps: Number(e.target.value),
                  },
                })
              }
            >
              <option value={0}>自动计算最佳码率（推荐）</option>
              <option value={20000}>20 Mbps</option>
              <option value={40000}>40 Mbps</option>
              <option value={80000}>80 Mbps</option>
              <option value={120000}>120 Mbps</option>
            </select>
          </div>
        </div>
      </div>
      )}

      {/* External Tools */}
      {(showAll || activeId === "tools") && (
      <div className="tv-panel">
        <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700, marginBottom: 16 }}>
          <Wrench size={22} color="#34d399" /> 集成开源工具
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {tools.map((t) => {
            const prog = downloading[t.id];
            const pct =
              prog && prog.total ? Math.min(100, Math.round((prog.downloaded / prog.total) * 100)) : null;
            const dlIdx = idx++;
            const saveIdx = idx++;
            return (
              <div
                key={t.id}
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 10,
                  padding: "14px 16px",
                  borderRadius: 14,
                  background: "rgba(255,255,255,0.04)",
                }}
              >
                <div className="settings-tool-heading">
                  <div>
                    <div style={{ fontWeight: 600, fontSize: 16 }}>{t.name}</div>
                    <div style={{ fontSize: 13, color: "var(--text-secondary)", marginTop: 3 }}>
                      {t.installed ? "已检测到可用可执行文件" : "未检测到可执行文件"}
                    </div>
                  </div>
                  <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                    {prog && prog.stage !== "done" && (
                      <span style={{ fontSize: 13, color: "#93c5fd" }}>
                        {prog.stage === "connecting" ? "正在连接 GitHub…" : prog.stage === "extracting" ? "正在解压…"
                          : pct === null ? "正在下载…" : `下载中 ${pct}%`}
                      </span>
                    )}
                    {t.installed ? (
                      <span style={{ display: "inline-flex", alignItems: "center", gap: 6, color: "#34d399", fontWeight: 600 }}>
                        <CheckCircle2 size={18} /> 已就绪
                      </span>
                    ) : !mobileDevices && (
                      <button
                        data-tv-idx={dlIdx}
                        className={`tv-btn primary ${focusIndex === dlIdx ? "focused" : ""}`}
                        disabled={Boolean(prog)}
                        onClick={() => handleDownloadTool(t.id)}
                      >
                        <Download size={16} /> 下载便携版
                      </button>
                    )}
                  </div>
                </div>
                <div className="settings-tool-path">
                  <input
                    className="tv-input"
                    aria-label={`${t.id} 可执行文件路径`}
                    placeholder={`手动输入 ${t.id}.exe 路径`}
                    value={manualPaths[t.id] || ""}
                    onChange={(e) => setManualPaths((prev) => ({ ...prev, [t.id]: e.target.value }))}
                  />
                  <button
                    data-tv-idx={saveIdx}
                    className={`tv-btn ${focusIndex === saveIdx ? "focused" : ""}`}
                    onClick={() => handleSaveToolPath(t.id)}
                  >
                    <Save size={15} /> 保存路径
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>
      )}

      {/* NAS Media Servers */}
      {(showAll || activeId === "media") && <>
      <div className="tv-panel">
        <div style={{ fontSize: 19, fontWeight: 700, marginBottom: 14 }}>NAS 媒体服务器 (Jellyfin / Emby / Plex)</div>
        <form onSubmit={handleAddServer} className="tv-form-grid">
          <select className="tv-select" aria-label="媒体服务器类型" value={srvKind} onChange={(e) => setSrvKind(e.target.value as MediaServerKind)}>
            <option value="jellyfin">Jellyfin</option>
            <option value="emby">Emby</option>
            <option value="plex">Plex</option>
          </select>
          <input className="tv-input" aria-label="媒体服务器名称" placeholder="名称" value={srvName} onChange={(e) => setSrvName(e.target.value)} />
          <input className="tv-input" aria-label="媒体服务器地址" placeholder="http://192.168.1.10:8096" value={srvUrl} onChange={(e) => setSrvUrl(e.target.value)} />
          <input className="tv-input" aria-label="媒体服务器 API Key 或 Token" placeholder="API Key / Token" value={srvKey} onChange={(e) => setSrvKey(e.target.value)} />
          <input className="tv-input" aria-label="Jellyfin 或 Emby 用户 ID" placeholder="用户 ID" value={srvUser} onChange={(e) => setSrvUser(e.target.value)} />
          <button type="submit" className="tv-btn primary" aria-label="添加媒体服务器"><Plus size={16} /></button>
        </form>
        {config.media_servers.map((s) => (
          <div key={s.id} style={{ display: "flex", justifyContent: "space-between", padding: "8px 12px", borderRadius: 10, background: "rgba(255,255,255,0.04)", marginBottom: 6 }}>
            <span>{s.name} ({s.kind}) — {s.url}</span>
            <button
              className="tv-btn danger"
              style={{ padding: "6px 12px" }}
              onClick={() => saveConfig({ ...config, media_servers: config.media_servers.filter((x) => x.id !== s.id) })}
            >
              <Trash2 size={14} />
            </button>
          </div>
        ))}
      </div>

      {/* SMB / WebDAV */}
      <div className="tv-panel">
        <div style={{ fontSize: 19, fontWeight: 700, marginBottom: 14 }}>NAS 共享目录 (SMB / WebDAV)</div>
        <form onSubmit={handleAddShare} className="tv-form-grid">
          <select className="tv-select" aria-label="共享目录类型" value={shKind} onChange={(e) => setShKind(e.target.value as NetworkShareKind)}>
            <option value="smb">SMB</option>
            <option value="webdav">WebDAV</option>
          </select>
          <input className="tv-input" aria-label="共享目录名称" placeholder="名称" value={shName} onChange={(e) => setShName(e.target.value)} />
          <input className="tv-input" aria-label="共享目录地址" placeholder={shKind === "smb" ? "SMB 路径" : "WebDAV 地址"} value={shPath} onChange={(e) => setShPath(e.target.value)} />
          <input className="tv-input" aria-label="WebDAV 用户名" placeholder="WebDAV 用户名" value={shUser} onChange={(e) => setShUser(e.target.value)} />
          <input className="tv-input" type="password" aria-label="WebDAV 密码" placeholder="密码" value={shPass} onChange={(e) => setShPass(e.target.value)} />
          <button type="submit" className="tv-btn primary" aria-label="添加共享目录"><Plus size={16} /></button>
        </form>
        {config.network_shares.map((s) => (
          <div key={s.id} style={{ display: "flex", justifyContent: "space-between", padding: "8px 12px", borderRadius: 10, background: "rgba(255,255,255,0.04)", marginBottom: 6 }}>
            <span>{s.name} ({s.kind.toUpperCase()}) — {s.path}</span>
            <button
              className="tv-btn danger"
              style={{ padding: "6px 12px" }}
              onClick={() => saveConfig({ ...config, network_shares: config.network_shares.filter((x) => x.id !== s.id) })}
            >
              <Trash2 size={14} />
            </button>
          </div>
        ))}
      </div>

      <section className="tv-panel artwork-settings" aria-labelledby="artwork-settings-title">
        <h3 id="artwork-settings-title"><Image size={20} aria-hidden="true" /> 影视图像获取</h3>
        <p>缺少海报时会按片名、年份和类型自动补图。Bangumi、TVmaze 和维基百科可直接使用。填写 TMDB API Key 或只读令牌后，会优先使用 TMDB。</p>
        <form onSubmit={handleSaveArtwork}>
          <label>
            <span>TMDB API Key 或只读令牌</span>
            <input type="password" autoComplete="off" className="tv-input" value={tmdbKey} onChange={e => setTmdbKey(e.target.value)}
              placeholder={mobileDevices && config.tmdb_api_key === "" ? "已配置，留空保存可清除" : undefined} />
          </label>
          <button type="submit" data-tv-idx={idx} onMouseEnter={() => onFocus(idx)}
            className={`tv-btn primary ${focusIndex === idx ? "focused" : ""}`}>
            <Save size={16} /> 保存图像获取设置
          </button>
        </form>
        <div className="artwork-credits">
          公开图源包括 <a href="https://bgm.tv/" target="_blank" rel="noreferrer">Bangumi</a>、
          <a href="https://www.tvmaze.com/" target="_blank" rel="noreferrer">TVmaze</a>、
          <a href="https://zh.wikipedia.org/" target="_blank" rel="noreferrer">维基百科</a>。
          <div className="artwork-tmdb-credit">
            <a href="https://www.themoviedb.org/" target="_blank" rel="noreferrer">
              <img src="/tmdb-logo.svg" alt="TMDB" width="35" height="25" />
            </a>
            <span lang="en">This product uses the TMDB API but is not endorsed or certified by TMDB.</span>
          </div>
        </div>
      </section>
      </>}
        </div>
      </div>
    </div>
  );
};
