import { invoke } from "@tauri-apps/api/core";
import type {
  ActiveAppInfo,
  AppConfig,
  AudioDeviceInfo,
  DisplayInfo,
  GameEntry,
  MediaItem,
  ShareEntry,
  ToolStatus,
} from "../types";

export const isTauriEnv = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const defaultConfig: AppConfig = {
  display_settings: {
    tv_monitor_name: null,
    tv_audio_device_id: null,
    auto_switch_on_launch: true,
    restore_on_exit: true,
  },
  tools: {
    moonlight_path: null,
    mpv_path: null,
    wiliwili_path: null,
  },
  custom_games: [],
  streaming_hosts: [],
  media_servers: [],
  network_shares: [],
  bilibili_mode: "web",
  ui_sounds: true,
  streaming_quality: {
    resolution: "1920x1080",
    fps: 60,
    bitrate_kbps: 40000,
  },
};

async function safeInvoke<T>(cmd: string, args?: Record<string, unknown>, fallback?: T): Promise<T> {
  if (!isTauriEnv() && fallback !== undefined) {
    return fallback;
  }
  return invoke<T>(cmd, args);
}

export const api = {
  getConfig: () => safeInvoke<AppConfig>("get_config", undefined, defaultConfig),
  saveConfig: (config: AppConfig) => safeInvoke<AppConfig>("save_config", { config }, config),

  getDisplays: () => safeInvoke<DisplayInfo[]>("get_displays", undefined, []),
  getAudioDevices: () => safeInvoke<AudioDeviceInfo[]>("get_audio_devices", undefined, []),
  switchToTvEnvironment: (monitorName: string | null, audioDeviceId: string | null) =>
    safeInvoke<void>("switch_to_tv_environment", {
      monitorName,
      audioDeviceId,
    }),
  restoreDesktopEnvironment: () => safeInvoke<void>("restore_desktop_environment"),
  getMasterVolume: () => safeInvoke<number>("get_master_volume", undefined, 0.5),
  setMasterVolume: (level: number) => safeInvoke<void>("set_master_volume", { level }),
  exitToDesktop: () => safeInvoke<void>("exit_to_desktop"),
  systemSleep: () => safeInvoke<void>("system_sleep"),
  systemShutdown: () => safeInvoke<void>("system_shutdown"),
  toggleOverlay: (show?: boolean) => safeInvoke<boolean>("toggle_overlay", { show }),

  getGamepadCount: () => safeInvoke<number>("get_gamepad_count", undefined, 0),
  sendUnicodeText: (text: string) => safeInvoke<void>("send_unicode_text", { text }),
  sendSpecialKey: (key: string) => safeInvoke<void>("send_special_key", { key }),
  commitVirtualKeyboardText: (text: string, pressEnter: boolean) =>
    safeInvoke<void>("commit_virtual_keyboard_text", { text, pressEnter }),

  openYoutubeTv: () => safeInvoke<void>("open_youtube_tv"),
  openBilibili: () => safeInvoke<void>("open_bilibili"),
  openWiliwiliDirect: () => safeInvoke<void>("open_wiliwili_direct"),
  closeWebViewer: () => safeInvoke<void>("close_web_viewer"),

  scanSteamGames: () => safeInvoke<GameEntry[]>("scan_steam_games", undefined, []),
  addCustomGame: (name: string, exePath: string, args?: string, coverUrl?: string) =>
    safeInvoke("add_custom_game", {
      name,
      exePath,
      args: args || null,
      coverUrl: coverUrl || null,
    }),
  removeCustomGame: (id: string) => safeInvoke<void>("remove_custom_game", { id }),
  launchGame: (name: string, source: string, launchTarget: string, args?: string | null) =>
    safeInvoke<void>("launch_game", {
      name,
      source,
      launchTarget,
      args: args || null,
    }),
  getActiveApp: () => safeInvoke<ActiveAppInfo | null>("get_active_app", undefined, null),
  terminateActiveApp: () => safeInvoke<void>("terminate_active_app"),

  wakeOnLan: (mac: string) => safeInvoke<void>("wake_on_lan", { mac }),
  checkHostOnline: (ip: string) => safeInvoke<boolean>("check_host_online", { ip }, false),
  fetchMoonlightApps: (host: string) => safeInvoke<string[]>("fetch_moonlight_apps", { host }, []),
  launchMoonlightStream: (host: string, appName?: string) =>
    safeInvoke<void>("launch_moonlight_stream", {
      host,
      appName: appName || null,
    }),

  fetchMediaItems: (serverId: string, parentId?: string) =>
    safeInvoke<MediaItem[]>("fetch_media_items", { serverId, parentId: parentId || null }, []),
  browseNetworkShare: (shareId: string, subpath?: string) =>
    safeInvoke<ShareEntry[]>("browse_network_share", { shareId, subpath: subpath || null }, []),
  playWithMpv: (urlOrPath: string, title: string, startSeconds?: number) =>
    safeInvoke<void>("play_with_mpv", {
      urlOrPath,
      title,
      startSeconds: startSeconds ?? null,
    }),
  mpvCommand: (command: unknown[]) => safeInvoke<void>("mpv_command", { command }),

  detectTools: () => safeInvoke<ToolStatus[]>("detect_tools", undefined, []),
  downloadTool: (tool: string) => safeInvoke<string>("download_tool", { tool }),
};
