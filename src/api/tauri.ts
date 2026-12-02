import { convertFileSrc, invoke } from "@tauri-apps/api/core";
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
  tmdb_api_key: null,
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

export type BiliFeed = "popular" | "recommended" | "following";
export interface BiliVideo { bvid: string; title: string; pic: string; owner: { name: string }; duration: number; publishedAt: number }

const smbLibraries = new Map<string, { request: Promise<MediaItem[]>; expires: number }>();

function fetchSmbMedia(shareId: string) {
  const cached = smbLibraries.get(shareId);
  if (cached && cached.expires > Date.now()) return cached.request;
  const request = safeInvoke<MediaItem[]>("fetch_smb_media", { shareId }, []).then(items =>
    items.map(item => ({
      ...item,
      poster_url: item.poster_url && convertFileSrc(item.poster_url),
      backdrop_url: item.backdrop_url && convertFileSrc(item.backdrop_url),
    }))
  );
  const entry = { request, expires: Infinity };
  smbLibraries.set(shareId, entry);
  request.then(() => { entry.expires = Date.now() + 60_000; }, () => {
    if (smbLibraries.get(shareId) === entry) smbLibraries.delete(shareId);
  });
  return request;
}

export const api = {
  getConfig: () => safeInvoke<AppConfig>("get_config", undefined, defaultConfig),
  saveConfig: async (config: AppConfig) => {
    const saved = await safeInvoke<AppConfig>("save_config", { config }, config);
    smbLibraries.clear();
    return saved;
  },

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

  biliFeed: (feed: BiliFeed, page: number, offset: string) => safeInvoke<{ videos: BiliVideo[]; needsLogin: boolean; offset: string | null }>("bilibili_feed", { feed, page, offset }),
  openBilibiliLogin: () => safeInvoke<void>("open_bilibili_login"),
  openBilibili: (bvid: string) => safeInvoke<void>("open_bilibili", { bvid }),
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
  fetchSmbMedia,
  lookupMediaPoster: (title: string, year: string | null, episode: boolean, excludedUrls: string[]) =>
    safeInvoke<string | null>("lookup_media_poster", { title, year, episode, excludedUrls }, null),
  mediaFrame: async (path: string) => {
    const frame = await safeInvoke<string | null>("media_frame", { path }, null);
    return frame && convertFileSrc(frame);
  },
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
