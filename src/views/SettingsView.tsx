import React, { useEffect, useState } from "react";
import {
  Check,
  CheckCircle2,
  Download,
  Image,
  LayoutGrid,
  Minimize2,
  Monitor,
  Plus,
  QrCode,
  RefreshCw,
  Save,
  Trash2,
  Volume2,
  Wifi,
  Wrench,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { version } from "../../package.json";
import { api, isTauriEnv } from "../api/tauri";
import { clearPosterCache } from "./MediaPoster";
import { MobilePairing, type useMobileRemote } from "./MobilePairing";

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

interface SettingsViewProps {
  appUpdate?: ReturnType<typeof useAppUpdate>;
  remote?: ReturnType<typeof useMobileRemote>;
  focusIndex: number;
  config: AppConfig;
  onFocus: (idx: number) => void;
  onSaveConfig: (cfg: AppConfig) => Promise<void>;
  onNotify: (msg: string) => void;
}

const RESOLUTION_OPTIONS = [
  { value: "auto", label: "自动适配（推荐）" },
  { value: "1920x1080", label: "1080p" },
  { value: "2560x1440", label: "1440p" },
  { value: "3840x2160", label: "4K" },
] as const;

const FPS_OPTIONS = [
  { value: 0, label: "自动帧率（推荐）" },
  { value: 60, label: "60 FPS" },
  { value: 120, label: "120 FPS" },
  { value: 144, label: "144 FPS" },
] as const;

const BITRATE_OPTIONS = [
  { value: 0, label: "自动码率（推荐）" },
  { value: 20000, label: "20 Mbps" },
  { value: 40000, label: "40 Mbps" },
  { value: 80000, label: "80 Mbps" },
  { value: 120000, label: "120 Mbps" },
] as const;

export const SettingsView: React.FC<SettingsViewProps> = ({
  appUpdate,
  remote,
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
  const [settingUpApollo, setSettingUpApollo] = useState(false);
  const [installingDriver, setInstallingDriver] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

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
    const [d, a, t] = await Promise.all([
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
    void refreshSystem().catch((error) => onNotify(String(error)));
    void api
      .getLocalPeerInfo()
      .then((info) => {
        if (info) {
          setLocalPeer(info);
          setDeviceNameInput(info.device_name);
        }
      })
      .catch(() => {});
    void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
    void api.getHostEnvironment().then(setHostEnv).catch(() => {});

    let unlisten: (() => void) | undefined;
    if (isTauriEnv()) {
      listen<DownloadProgress>("tool:download-progress", (e) => {
        setDownloading((prev) => (prev[e.payload.tool] ? { ...prev, [e.payload.tool]: e.payload } : prev));
      }).then((fn) => {
        unlisten = fn;
      });
    }
    return () => unlisten?.();
  }, []);

  useEffect(() => setTmdbKey(config.tmdb_api_key ?? ""), [config.tmdb_api_key]);

  useEffect(() => {
    if (!confirmDeleteId) return;
    const timer = window.setTimeout(() => setConfirmDeleteId(null), 5000);
    return () => window.clearTimeout(timer);
  }, [confirmDeleteId]);

  const saveConfig = async (next: AppConfig) => {
    try {
      await onSaveConfig(next);
      return true;
    } catch (error) {
      onNotify(String(error));
      return false;
    }
  };

  const handleSetupApollo = async () => {
    setSettingUpApollo(true);
    try {
      const status = await api.setupLocalStreamingEnvironment();
      setHostStatus(status);
      const env = await api.getHostEnvironment().catch(() => null);
      if (env) setHostEnv(env);
      await refreshSystem();
      onNotify("已完成 Apollo 串流环境准备");
    } catch (e) {
      onNotify(`准备 Apollo 失败：${String(e)}`);
    } finally {
      setSettingUpApollo(false);
    }
  };

  const handleDownloadTool = async (toolId: string) => {
    if (toolId === "apollo") {
      await handleSetupApollo();
      return;
    }
    setDownloading((previous) => ({
      ...previous,
      [toolId]: { tool: toolId, downloaded: 0, total: null, stage: "connecting" },
    }));
    try {
      onNotify(`正在从 GitHub 下载 ${toolId} 便携版...`);
      const path = await api.downloadTool(toolId);
      setTools((previous) => previous.map((tool) => (tool.id === toolId ? { ...tool, installed: true, path } : tool)));
      setManualPaths((previous) => ({ ...previous, [toolId]: path }));
      onNotify(`${toolId} 下载并配置完成`);
    } catch (e) {
      onNotify(`下载失败: ${String(e)}`);
    } finally {
      setDownloading((previous) => {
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
    if (!(await saveConfig({ ...config, tools: nextTools }))) return;
    await refreshSystem();
    void api.getHostEngineStatus().then(setHostStatus).catch(() => {});
    void api.getHostEnvironment().then(setHostEnv).catch(() => {});
    onNotify(`已保存 ${toolId} 路径`);
  };

  const handleToggleHostEnabled = async (enabled: boolean) => {
    if (togglingHost) return;
    setTogglingHost(true);
    try {
      if (!(await saveConfig({ ...config, host_enabled: enabled }))) return;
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
    if (
      !(await saveConfig({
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
      }))
    ) {
      return;
    }
    setSrvName("");
    setSrvUrl("");
    setSrvKey("");
    setSrvUser("");
    onNotify("已添加媒体服务器");
  };

  const handleAddShare = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!shName.trim() || !shPath.trim()) return;
    if (
      !(await saveConfig({
        ...config,
        network_shares: [
          ...config.network_shares,
          {
            id: `sh_${Date.now()}`,
            kind: shKind,
            name: shName.trim(),
            path: shPath.trim(),
            username: shUser.trim() || null,
            password: shPass || null,
          },
        ],
      }))
    ) {
      return;
    }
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
      if (hostEnv?.auto_start_enabled) {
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
      const [status, env] = await Promise.all([api.getHostEngineStatus(), api.getHostEnvironment()]);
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
    setConfirmDeleteId(null);
    onFocus(next);
  };
  useSecondaryNav(sections.length, sectionIdx, selectSection);
  const activeId = sections[sectionIdx]?.id ?? "pairing";

  let idx = sections.length;
  const alloc = () => idx++;
  const focusProps = (i: number, baseClass: string) => ({
    "data-tv-idx": i,
    className: `${baseClass} ${focusIndex === i ? "focused" : ""}`.trim(),
    onMouseEnter: () => onFocus(i),
  });
  const inputFocusProps = (i: number) => ({
    "data-tv-idx": i,
    className: `tv-input ${focusIndex === i ? "focused" : ""}`,
    onMouseEnter: () => onFocus(i),
    onClick: (e: React.MouseEvent<HTMLInputElement>) => e.currentTarget.focus(),
  });

  const renderToggleRow = (
    checked: boolean,
    title: React.ReactNode,
    desc: string,
    onToggle: () => void,
    disabled = false
  ) => {
    const toggleIdx = alloc();
    return (
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        {...focusProps(toggleIdx, `settings-toggle-row ${checked ? "active" : ""}`)}
        onClick={onToggle}
      >
        <span className={`settings-toggle-indicator ${checked ? "checked" : ""}`} aria-hidden="true">
          {checked && <Check size={13} />}
        </span>
        <span className="settings-toggle-copy">
          <span className="settings-toggle-title">{title}</span>
          {desc && <span className="settings-toggle-desc">{desc}</span>}
        </span>
      </button>
    );
  };

  return (
    <div className="settings-view">
      <div className="settings-layout">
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

        <div className="settings-content">
          {activeId === "pairing" && (
            <>
              {appUpdate?.enabled &&
                (() => {
                  const updateIndex = alloc();
                  return (
                    <div className="tv-panel">
                      <div className="settings-panel-heading">
                        <div>
                          <div style={{ fontSize: 19, fontWeight: 700 }}>软件更新</div>
                          <div style={{ fontSize: 13, color: "var(--text-secondary)" }}>
                            当前版本 {version} · GitHub Releases
                          </div>
                        </div>
                      </div>
                      <button
                        type="button"
                        {...focusProps(updateIndex, "tv-btn")}
                        disabled={appUpdate.busy}
                        onClick={appUpdate.run}
                      >
                        <Download size={16} /> {appUpdate.label}
                      </button>
                    </div>
                  );
                })()}

              {remote &&
                (() => {
                  const remoteIndex = alloc();
                  return (
                    <MobilePairing
                      index={remoteIndex}
                      focused={focusIndex === remoteIndex}
                      onFocus={onFocus}
                      remote={remote}
                    />
                  );
                })()}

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
                        title: "PS5 沉浸布局",
                        desc: "顶部单排卡带 + 左下巨幅焦点预览，突出全屏动态背景",
                      },
                      {
                        id: "shelves" as HomeLayoutId,
                        title: "原横向排列布局",
                        desc: "多行横向滚动货架，一屏平铺浏览全部最近、关注与片库栏目",
                      },
                    ] as const
                  ).map((opt) => {
                    const optIdx = alloc();
                    const selected = (config.home_layout ?? "ps5") === opt.id;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        {...focusProps(optIdx, `layout-option-card ${selected ? "selected" : ""}`)}
                        onClick={() => void handleSelectHomeLayout(opt.id)}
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
                  {(() => {
                    const hideTrayIndex = alloc();
                    return (
                      <button
                        type="button"
                        {...focusProps(hideTrayIndex, "tv-btn")}
                        onClick={() => void api.hideToTray()}
                      >
                        <Minimize2 size={16} /> 立即隐藏到托盘
                      </button>
                    );
                  })()}
                </div>

                <div className="layout-options-grid" role="radiogroup" aria-label="启动模式">
                  {(
                    [
                      {
                        id: "tv" as LaunchMode,
                        title: "TV 全屏模式",
                        desc: "适合客厅主机：启动直接全屏并按设置切换电视显示与音频",
                      },
                      {
                        id: "tray" as LaunchMode,
                        title: "托盘后台模式",
                        desc: "适合书房/主力机：启动静默驻留托盘，不抢占桌面，保持局域网互联在线",
                      },
                    ] as const
                  ).map((opt) => {
                    const optIdx = alloc();
                    const selected = (config.launch_mode ?? "tv") === opt.id;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        {...focusProps(optIdx, `layout-option-card ${selected ? "selected" : ""}`)}
                        onClick={() => void handleSelectLaunchMode(opt.id)}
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

                <div className="settings-toggle-stack">
                  {renderToggleRow(
                    config.host_enabled ?? false,
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                      <span>允许其他设备串流此电脑（托管 Apollo 主机）</span>
                      {hostStatus && (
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
                    </span>,
                    "开启后可通过 Moonlight 或互信设备连接本机（独立隔离配置目录，不覆盖系统已有 Sunshine）。",
                    () => void handleToggleHostEnabled(!(config.host_enabled ?? false)),
                    togglingHost
                  )}

                  {hostStatus &&
                    !hostStatus.installed &&
                    (() => {
                      const apolloIdx = alloc();
                      return (
                        <div>
                          <button
                            type="button"
                            {...focusProps(apolloIdx, "tv-btn primary")}
                            disabled={settingUpApollo}
                            onClick={() => void handleSetupApollo()}
                          >
                            <Download size={15} /> {settingUpApollo ? "正在准备 Apollo…" : "准备本机 Apollo 主机环境"}
                          </button>
                        </div>
                      );
                    })()}

                  {renderToggleRow(
                    config.auto_sync_config ?? true,
                    "互信设备间自动静默同步共享配置",
                    "开启后，已互信的局域网设备将通过 mTLS 加密通道自动同步 NAS 共享目录、媒体服务器、TMDB API Key、刮削结果与观看进度。",
                    () => {
                      const nextVal = !(config.auto_sync_config ?? true);
                      void saveConfig({ ...config, auto_sync_config: nextVal }).then((ok) => {
                        if (ok) {
                          onNotify(nextVal ? "已开启互信设备自动静默同步配置" : "已关闭自动同步配置");
                        }
                      });
                    }
                  )}

                  {hostEnv &&
                    renderToggleRow(
                      hostEnv.auto_start_enabled,
                      "开机自动启动 BigScreen TV",
                      `自动跟随上方运行模式：${config.launch_mode === "tray" ? "开机静默最小化到系统托盘（--tray）" : "开机进入 TV 全屏界面"}。`,
                      () => void handleToggleAutoStart(!hostEnv.auto_start_enabled)
                    )}
                </div>

                {hostEnv && (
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
                      {(() => {
                        const recheckIdx = alloc();
                        return (
                          <button
                            type="button"
                            {...focusProps(recheckIdx, "tv-btn")}
                            style={{ padding: "6px 12px", fontSize: 13 }}
                            onClick={() => void refreshHostEnvironment()}
                          >
                            <RefreshCw size={14} /> 重新检测
                          </button>
                        );
                      })()}
                    </div>

                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                      <div style={{ fontSize: 13 }}>
                        <strong>ViGEmBus 虚拟手柄驱动</strong>
                        <span style={{ marginLeft: 8, color: hostEnv.vigembus_installed ? "#34d399" : "#fbbf24" }}>
                          {hostEnv.vigembus_installed ? "已就绪" : "未安装（串流手柄输入必需）"}
                        </span>
                      </div>
                      {!hostEnv.vigembus_installed &&
                        (() => {
                          const vigemIdx = alloc();
                          return (
                            <button
                              type="button"
                              {...focusProps(vigemIdx, "tv-btn")}
                              style={{ padding: "6px 12px", fontSize: 13 }}
                              disabled={installingDriver !== null}
                              onClick={() => void handleInstallDriver("vigembus")}
                            >
                              <Download size={14} /> {installingDriver === "vigembus" ? "准备中…" : "安装 ViGEmBus 驱动"}
                            </button>
                          );
                        })()}
                    </div>

                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                      <div style={{ fontSize: 13 }}>
                        <strong>虚拟显示器驱动</strong>
                        <span style={{ marginLeft: 8, color: hostEnv.vdd_installed ? "#34d399" : "#94a3b8" }}>
                          {hostEnv.vdd_installed
                            ? `已就绪 (${hostEnv.vdd_name ?? "VDD"})`
                            : "未检测到（可选，用于自动匹配电视分辨率与 HDR）"}
                        </span>
                      </div>
                      {(!hostEnv.vdd_installed || !hostEnv.service_registered) &&
                        (() => {
                          const vddIdx = alloc();
                          return (
                            <button
                              type="button"
                              {...focusProps(vddIdx, "tv-btn")}
                              style={{ padding: "6px 12px", fontSize: 13 }}
                              disabled={installingDriver !== null}
                              onClick={() => void handleInstallDriver("apollo-vdd")}
                            >
                              <Download size={14} />{" "}
                              {installingDriver === "apollo-vdd" ? "准备中…" : "安装虚拟屏 / 系统服务"}
                            </button>
                          );
                        })()}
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
                )}

                {localPeer &&
                  (() => {
                    const inputIdx = alloc();
                    const saveNameIdx = alloc();
                    return (
                      <form onSubmit={handleSaveDeviceName} style={{ marginTop: 16, display: "flex", flexDirection: "column", gap: 10 }}>
                        <div style={{ fontSize: 13, color: "var(--text-secondary)" }}>
                          本机互联标识：{localPeer.ip ?? "未连入局域网"}:{localPeer.port || "--"}
                          {localPeer.mac ? ` · MAC ${localPeer.mac}` : ""}
                        </div>
                        <div style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
                          <input
                            {...inputFocusProps(inputIdx)}
                            style={{ flex: "1 1 240px" }}
                            placeholder="输入本机在局域网中显示的设备名称"
                            value={deviceNameInput}
                            onChange={(e) => setDeviceNameInput(e.target.value)}
                          />
                          <button type="submit" {...focusProps(saveNameIdx, "tv-btn primary")}>
                            <Save size={16} /> 保存设备名
                          </button>
                        </div>
                      </form>
                    );
                  })()}
              </div>
            </>
          )}

          {/* Display & Audio */}
          {activeId === "display" && (
            <div className="tv-panel">
              <div className="settings-panel-heading">
                <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700 }}>
                  <Monitor size={22} color="#60a5fa" /> 电视显示与音频自动切换
                </div>
                {(() => {
                  const refreshIndex = alloc();
                  const switchIndex = alloc();
                  return (
                    <div className="tv-page-actions">
                      <button type="button" {...focusProps(refreshIndex, "tv-btn")} onClick={() => void refreshSystem()}>
                        <RefreshCw size={16} /> 刷新设备
                      </button>
                      <button
                        type="button"
                        {...focusProps(switchIndex, "tv-btn primary")}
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
                    </div>
                  );
                })()}
              </div>

              <div className="settings-pill-group">
                <div className="tv-field-label">目标电视显示器</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="目标电视显示器">
                  {[
                    { value: "", label: "不自动切换（使用当前主显示器）" },
                    ...displays.map((d) => ({
                      value: d.name,
                      label: `${d.friendly_name} (${d.width}x${d.height})${d.is_primary ? " [当前主屏]" : ""}`,
                    })),
                  ].map((opt) => {
                    const chipIdx = alloc();
                    const active = (config.display_settings.tv_monitor_name || "") === opt.value;
                    return (
                      <button
                        key={opt.value || "__default_display__"}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(chipIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() =>
                          void saveConfig({
                            ...config,
                            display_settings: {
                              ...config.display_settings,
                              tv_monitor_name: opt.value || null,
                            },
                          })
                        }
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="settings-pill-group">
                <div className="tv-field-label">
                  <Volume2 size={14} style={{ verticalAlign: "middle", marginRight: 4 }} />
                  目标电视音频输出设备
                </div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="目标电视音频输出设备">
                  {[
                    { value: "", label: "不自动切换（使用系统默认音频）" },
                    ...audioDevices.map((a) => ({
                      value: a.id,
                      label: `${a.name}${a.is_default ? " [当前默认]" : ""}`,
                    })),
                  ].map((opt) => {
                    const chipIdx = alloc();
                    const active = (config.display_settings.tv_audio_device_id || "") === opt.value;
                    return (
                      <button
                        key={opt.value || "__default_audio__"}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(chipIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() =>
                          void saveConfig({
                            ...config,
                            display_settings: {
                              ...config.display_settings,
                              tv_audio_device_id: opt.value || null,
                            },
                          })
                        }
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="settings-toggle-stack">
                {renderToggleRow(
                  config.display_settings.auto_switch_on_launch,
                  "启动软件时自动切换到电视屏幕与音频",
                  "",
                  () =>
                    void saveConfig({
                      ...config,
                      display_settings: {
                        ...config.display_settings,
                        auto_switch_on_launch: !config.display_settings.auto_switch_on_launch,
                      },
                    })
                )}
                {renderToggleRow(
                  config.display_settings.restore_on_exit,
                  "退出软件时自动恢复原有桌面显示器与音频",
                  "",
                  () =>
                    void saveConfig({
                      ...config,
                      display_settings: {
                        ...config.display_settings,
                        restore_on_exit: !config.display_settings.restore_on_exit,
                      },
                    })
                )}
                {renderToggleRow(
                  config.ui_sounds,
                  "启用主机界面交互音效",
                  "",
                  () =>
                    void saveConfig({
                      ...config,
                      ui_sounds: !config.ui_sounds,
                    })
                )}
              </div>
            </div>
          )}

          {/* Streaming Quality */}
          {activeId === "streaming" && (
            <div className="tv-panel">
              <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700, marginBottom: 16 }}>
                <Wifi size={22} color="#60a5fa" /> Moonlight 串流画质预设
              </div>
              <p className="settings-toggle-desc">自动档会按屏幕与连接方式选择起播画质。</p>

              <div className="settings-pill-group">
                <div className="tv-field-label">分辨率</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="分辨率">
                  {RESOLUTION_OPTIONS.map((opt) => {
                    const chipIdx = alloc();
                    const active = config.streaming_quality.resolution === opt.value;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(chipIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() =>
                          void saveConfig({
                            ...config,
                            streaming_quality: { ...config.streaming_quality, resolution: opt.value },
                          })
                        }
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="settings-pill-group">
                <div className="tv-field-label">帧率 (FPS)</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="帧率">
                  {FPS_OPTIONS.map((opt) => {
                    const chipIdx = alloc();
                    const active = config.streaming_quality.fps === opt.value;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(chipIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() =>
                          void saveConfig({
                            ...config,
                            streaming_quality: { ...config.streaming_quality, fps: opt.value },
                          })
                        }
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="settings-pill-group">
                <div className="tv-field-label">码率</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="码率">
                  {BITRATE_OPTIONS.map((opt) => {
                    const chipIdx = alloc();
                    const active = config.streaming_quality.bitrate_kbps === opt.value;
                    return (
                      <button
                        key={opt.value}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(chipIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() =>
                          void saveConfig({
                            ...config,
                            streaming_quality: { ...config.streaming_quality, bitrate_kbps: opt.value },
                          })
                        }
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>
          )}

          {/* External Tools */}
          {activeId === "tools" && (
            <div className="tv-panel">
              <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 19, fontWeight: 700, marginBottom: 16 }}>
                <Wrench size={22} color="#34d399" /> 集成开源工具
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                {tools.map((t) => {
                  const prog = downloading[t.id];
                  const pct =
                    prog && prog.total ? Math.min(100, Math.round((prog.downloaded / prog.total) * 100)) : null;
                  const dlIdx = !t.installed ? alloc() : -1;
                  const inputIdx = alloc();
                  const saveIdx = alloc();
                  const isApollo = t.id === "apollo";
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
                              {prog.stage === "connecting"
                                ? "正在连接 GitHub…"
                                : prog.stage === "extracting"
                                  ? "正在解压…"
                                  : pct === null
                                    ? "正在下载…"
                                    : `下载中 ${pct}%`}
                            </span>
                          )}
                          {t.installed ? (
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6, color: "#34d399", fontWeight: 600 }}>
                              <CheckCircle2 size={18} /> 已就绪
                            </span>
                          ) : (
                            <button
                              type="button"
                              {...focusProps(dlIdx, "tv-btn primary")}
                              disabled={Boolean(prog) || (isApollo && settingUpApollo)}
                              onClick={() => void handleDownloadTool(t.id)}
                            >
                              <Download size={16} />{" "}
                              {isApollo
                                ? settingUpApollo
                                  ? "准备中…"
                                  : "一键准备本机主机"
                                : "下载便携版"}
                            </button>
                          )}
                        </div>
                      </div>
                      <div className="settings-tool-path">
                        <input
                          {...inputFocusProps(inputIdx)}
                          aria-label={`${t.id} 可执行文件路径`}
                          placeholder={`手动输入 ${t.id}.exe 路径`}
                          value={manualPaths[t.id] || ""}
                          onChange={(e) => setManualPaths((prev) => ({ ...prev, [t.id]: e.target.value }))}
                        />
                        <button
                          type="button"
                          {...focusProps(saveIdx, "tv-btn")}
                          onClick={() => void handleSaveToolPath(t.id)}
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

          {/* NAS Media Servers & Shares & Artwork */}
          {activeId === "media" && (
            <>
              <div className="tv-panel">
                <div style={{ fontSize: 19, fontWeight: 700, marginBottom: 12 }}>NAS 媒体服务器 (Jellyfin / Emby / Plex)</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="媒体服务器类型" style={{ marginBottom: 12 }}>
                  {(["jellyfin", "emby", "plex"] as const).map((kind) => {
                    const kIdx = alloc();
                    const active = srvKind === kind;
                    return (
                      <button
                        key={kind}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(kIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() => setSrvKind(kind)}
                      >
                        {kind === "jellyfin" ? "Jellyfin" : kind === "emby" ? "Emby" : "Plex"}
                      </button>
                    );
                  })}
                </div>
                {(() => {
                  const nameIdx = alloc();
                  const urlIdx = alloc();
                  const keyIdx = alloc();
                  const userIdx = alloc();
                  const addIdx = alloc();
                  return (
                    <form onSubmit={handleAddServer} className="tv-form-grid">
                      <input {...inputFocusProps(nameIdx)} aria-label="媒体服务器名称" placeholder="名称" value={srvName} onChange={(e) => setSrvName(e.target.value)} />
                      <input {...inputFocusProps(urlIdx)} aria-label="媒体服务器地址" placeholder="http://192.168.1.10:8096" value={srvUrl} onChange={(e) => setSrvUrl(e.target.value)} />
                      <input {...inputFocusProps(keyIdx)} aria-label="媒体服务器 API Key 或 Token" placeholder="API Key / Token" value={srvKey} onChange={(e) => setSrvKey(e.target.value)} />
                      <input {...inputFocusProps(userIdx)} aria-label="Jellyfin 或 Emby 用户 ID" placeholder="用户 ID" value={srvUser} onChange={(e) => setSrvUser(e.target.value)} />
                      <button type="submit" {...focusProps(addIdx, "tv-btn primary")} aria-label="添加媒体服务器">
                        <Plus size={16} /> 添加
                      </button>
                    </form>
                  );
                })()}
                {config.media_servers.map((s) => {
                  const delIdx = alloc();
                  const confirming = confirmDeleteId === `srv:${s.id}`;
                  return (
                    <div
                      key={s.id}
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 10,
                        padding: "8px 12px",
                        borderRadius: 10,
                        background: "rgba(255,255,255,0.04)",
                        marginBottom: 6,
                      }}
                    >
                      <span>
                        {s.name} ({s.kind}) — {s.url}
                      </span>
                      <button
                        type="button"
                        {...focusProps(delIdx, `tv-btn danger ${confirming ? "tv-confirm-danger" : ""}`)}
                        style={{ padding: "6px 12px" }}
                        onClick={() => {
                          if (!confirming) {
                            setConfirmDeleteId(`srv:${s.id}`);
                            return;
                          }
                          setConfirmDeleteId(null);
                          void saveConfig({
                            ...config,
                            media_servers: config.media_servers.filter((x) => x.id !== s.id),
                          });
                        }}
                      >
                        <Trash2 size={14} /> {confirming ? "确认删除" : ""}
                      </button>
                    </div>
                  );
                })}
              </div>

              {/* SMB / WebDAV */}
              <div className="tv-panel">
                <div style={{ fontSize: 19, fontWeight: 700, marginBottom: 12 }}>NAS 共享目录 (SMB / WebDAV)</div>
                <div className="tv-filter-bar" role="radiogroup" aria-label="共享目录类型" style={{ marginBottom: 12 }}>
                  {(["smb", "webdav"] as const).map((kind) => {
                    const kIdx = alloc();
                    const active = shKind === kind;
                    return (
                      <button
                        key={kind}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        {...focusProps(kIdx, `tv-pill-chip ${active ? "active" : ""}`)}
                        onClick={() => setShKind(kind)}
                      >
                        {kind === "smb" ? "SMB" : "WebDAV"}
                      </button>
                    );
                  })}
                </div>
                {(() => {
                  const nameIdx = alloc();
                  const pathIdx = alloc();
                  const userIdx = alloc();
                  const passIdx = alloc();
                  const addIdx = alloc();
                  return (
                    <form onSubmit={handleAddShare} className="tv-form-grid">
                      <input {...inputFocusProps(nameIdx)} aria-label="共享目录名称" placeholder="名称" value={shName} onChange={(e) => setShName(e.target.value)} />
                      <input
                        {...inputFocusProps(pathIdx)}
                        aria-label="共享目录地址"
                        placeholder={shKind === "smb" ? "SMB 路径" : "WebDAV 地址"}
                        value={shPath}
                        onChange={(e) => setShPath(e.target.value)}
                      />
                      <input {...inputFocusProps(userIdx)} aria-label="共享目录用户名" placeholder="用户名" value={shUser} onChange={(e) => setShUser(e.target.value)} />
                      <input {...inputFocusProps(passIdx)} type="password" aria-label="共享目录密码" placeholder="密码" value={shPass} onChange={(e) => setShPass(e.target.value)} />
                      <button type="submit" {...focusProps(addIdx, "tv-btn primary")} aria-label="添加共享目录">
                        <Plus size={16} /> 添加
                      </button>
                    </form>
                  );
                })()}
                {config.network_shares.map((s) => {
                  const delIdx = alloc();
                  const confirming = confirmDeleteId === `sh:${s.id}`;
                  return (
                    <div
                      key={s.id}
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 10,
                        padding: "8px 12px",
                        borderRadius: 10,
                        background: "rgba(255,255,255,0.04)",
                        marginBottom: 6,
                      }}
                    >
                      <span>
                        {s.name} ({s.kind.toUpperCase()}) — {s.path}
                      </span>
                      <button
                        type="button"
                        {...focusProps(delIdx, `tv-btn danger ${confirming ? "tv-confirm-danger" : ""}`)}
                        style={{ padding: "6px 12px" }}
                        onClick={() => {
                          if (!confirming) {
                            setConfirmDeleteId(`sh:${s.id}`);
                            return;
                          }
                          setConfirmDeleteId(null);
                          void saveConfig({
                            ...config,
                            network_shares: config.network_shares.filter((x) => x.id !== s.id),
                          });
                        }}
                      >
                        <Trash2 size={14} /> {confirming ? "确认删除" : ""}
                      </button>
                    </div>
                  );
                })}
              </div>

              <section className="tv-panel artwork-settings" aria-labelledby="artwork-settings-title">
                <h3 id="artwork-settings-title">
                  <Image size={20} aria-hidden="true" /> 影视图像获取
                </h3>
                <p>
                  缺少海报时会按片名、年份和类型自动补图。Bangumi、TVmaze 和维基百科可直接使用。填写 TMDB API Key 或只读令牌后，会优先使用 TMDB。
                </p>
                {(() => {
                  const keyIdx = alloc();
                  const saveIdx = alloc();
                  return (
                    <form onSubmit={handleSaveArtwork}>
                      <label>
                        <span>TMDB API Key 或只读令牌</span>
                        <input
                          {...inputFocusProps(keyIdx)}
                          type="password"
                          autoComplete="off"
                          value={tmdbKey}
                          onChange={(e) => setTmdbKey(e.target.value)}
                        />
                      </label>
                      <button type="submit" {...focusProps(saveIdx, "tv-btn primary")}>
                        <Save size={16} /> 保存图像获取设置
                      </button>
                    </form>
                  );
                })()}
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
            </>
          )}
        </div>
      </div>
    </div>
  );
};
