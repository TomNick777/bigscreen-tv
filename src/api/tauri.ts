import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type {
  ActiveAppInfo,
  AppConfig,
  AudioDeviceInfo,
  CustomGame,
  DisplayInfo,
  FileEpisodeDetails,
  GameEntry,
  HostEngineStatus,
  HostEnvironmentStatus,
  LocalPeerInfo,
  MediaItem,
  MediaMetadata,
  MediaPlayerAction,
  MediaPlayerOptions,
  MediaPlayerStatus,
  MediaScrapeProgress,
  MediaSegment,
  MediaTrackKind,
  PeerSyncResult,
  PeerView,
  PendingTrustRequest,
  PlaybackSelection,
  ShareEntry,
  TailscaleStatus,
  TmdbSearchResult,
  ToolStatus,
  VideoBounds,
  WatchProgress,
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
    apollo_path: null,
  },
  custom_games: [],
  favorite_games: [],
  streaming_hosts: [],
  media_servers: [],
  network_shares: [],
  tmdb_api_key: null,
  ui_sounds: true,
  theme: "default",
  home_layout: "ps5",
  streaming_quality: {
    resolution: "1920x1080",
    fps: 60,
    bitrate_kbps: 40000,
  },
  launch_mode: "tv",
  host_enabled: false,
  tailscale_streaming: false,
  auto_sync_config: true,
};

async function safeInvoke<T>(cmd: string, args?: Record<string, unknown>, fallback?: T): Promise<T> {
  if (!isTauriEnv() && fallback !== undefined) {
    return fallback;
  }
  return invoke<T>(cmd, args);
}

export type BiliFeed = "popular" | "recommended" | "following";
export interface BiliVideo { bvid: string; title: string; pic: string; owner: { name: string }; duration: number; publishedAt: number }
export interface BiliFeedResult { videos: BiliVideo[]; needsLogin: boolean; offset: string | null }

const CACHE_TTL_MS = 60_000;
const smbLibraries = new Map<string, { request: Promise<MediaItem[]>; expires: number }>();
const mediaServerLibraries = new Map<string, { request: Promise<MediaItem[]>; expires: number }>();
let biliFollowingCache: { request: Promise<BiliFeedResult>; expires: number } | null = null;

export function clearBiliFeedCache() {
  biliFollowingCache = null;
}

export function clearMediaLibraryCache() {
  smbLibraries.clear();
  mediaServerLibraries.clear();
  clearBiliFeedCache();
}

function mediaAssetUrl(path: string | null | undefined) {
  if (!path) return null;
  const trimmed = path.trim();
  if (!trimmed) return null;
  if (/^(https?:|data:|asset:|blob:)/i.test(trimmed)) return trimmed;
  return isTauriEnv() ? convertFileSrc(trimmed) : trimmed;
}

function fileMediaTarget(sourceId: string, item: MediaItem, series: boolean) {
  return {
    source_id: sourceId,
    path: item.stream_url,
    title: item.poster_title || item.title,
    year: item.poster_year,
    series,
    series_id: item.series_id ?? null,
  };
}

function fetchSmbMedia(shareId: string, refresh = false) {
  const cached = smbLibraries.get(shareId);
  if (cached && cached.expires > Date.now() && (!refresh || cached.expires === Infinity)) return cached.request;
  const request = safeInvoke<MediaItem[]>("fetch_smb_media", { shareId }, []).then(items =>
    items.map(item => ({
      ...item,
      poster_url: mediaAssetUrl(item.poster_url),
      backdrop_url: mediaAssetUrl(item.backdrop_url),
      thumbnail_url: mediaAssetUrl(item.thumbnail_url),
    }))
  );
  const entry = { request, expires: Infinity };
  smbLibraries.set(shareId, entry);
  request.then(() => { entry.expires = Date.now() + CACHE_TTL_MS; }, () => {
    if (smbLibraries.get(shareId) === entry) smbLibraries.delete(shareId);
  });
  return request;
}

function fetchMediaItemsCached(serverId: string, catalog = false) {
  const cacheKey = `${serverId}:${catalog ? 1 : 0}`;
  const cached = mediaServerLibraries.get(cacheKey);
  if (cached && cached.expires > Date.now()) return cached.request;
  const request = safeInvoke<MediaItem[]>("fetch_media_items", { serverId, catalog }, []);
  const entry = { request, expires: Infinity };
  mediaServerLibraries.set(cacheKey, entry);
  request.then(() => { entry.expires = Date.now() + CACHE_TTL_MS; }, () => {
    if (mediaServerLibraries.get(cacheKey) === entry) mediaServerLibraries.delete(cacheKey);
  });
  return request;
}

function fetchBiliFeed(feed: BiliFeed, page: number, offset: string): Promise<BiliFeedResult> {
  const isCacheableFollowing = feed === "following" && page === 1 && !offset;
  if (isCacheableFollowing && biliFollowingCache && biliFollowingCache.expires > Date.now()) {
    return biliFollowingCache.request;
  }
  const request = safeInvoke<BiliFeedResult>(
    "bilibili_feed",
    { feed, page, offset },
    { videos: [], needsLogin: false, offset: null }
  );
  if (isCacheableFollowing) {
    const entry = { request, expires: Infinity };
    biliFollowingCache = entry;
    request.then(
      (res) => {
        if (biliFollowingCache === entry) {
          entry.expires = res.needsLogin ? 0 : Date.now() + CACHE_TTL_MS;
        }
      },
      () => {
        if (biliFollowingCache === entry) biliFollowingCache = null;
      }
    );
  }
  return request;
}

export const api = {
  getConfig: () => safeInvoke<AppConfig>("get_config", undefined, defaultConfig),
  saveConfig: async (config: AppConfig, previous: AppConfig | null) => {
    const saved = await safeInvoke<AppConfig>("save_config", { config, previous }, config);
    clearMediaLibraryCache();
    return saved;
  },
  startMobileRemote: () => safeInvoke<{ url: string; expiresAt: number }>("start_mobile_remote"),
  stopMobileRemote: (url: string) => safeInvoke<void>("stop_mobile_remote", { token: new URL(url).hash.slice(1) }),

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
  adjustMasterVolume: (delta: number) => safeInvoke<void>("adjust_master_volume", { delta }),
  exitToDesktop: () => safeInvoke<void>("exit_to_desktop"),
  hideToTray: () => safeInvoke<void>("hide_to_tray"),
  systemSleep: () => safeInvoke<void>("system_sleep"),
  systemShutdown: () => safeInvoke<void>("system_shutdown"),
  toggleOverlay: (show?: boolean) => safeInvoke<boolean>("toggle_overlay", { show }),

  getGamepadCount: () => safeInvoke<number>("get_gamepad_count", undefined, 0),
  sendUnicodeText: (text: string) => safeInvoke<void>("send_unicode_text", { text }),
  sendSpecialKey: (key: string) => safeInvoke<void>("send_special_key", { key }),
  commitVirtualKeyboardText: (text: string, pressEnter: boolean) =>
    safeInvoke<void>("commit_virtual_keyboard_text", { text, pressEnter }),

  biliFeed: fetchBiliFeed,
  biliSearch: (query: string, page = 1) =>
    safeInvoke<BiliFeedResult>(
      "bili_search",
      { query, page },
      { videos: [], needsLogin: false, offset: null }
    ),
  openBilibiliLogin: () => {
    clearBiliFeedCache();
    return safeInvoke<void>("open_bilibili_login");
  },
  openBilibili: (bvid: string) => safeInvoke<void>("open_bilibili", { bvid }),
  closeWebViewer: () => safeInvoke<void>("close_web_viewer"),

  scanSteamGames: async () => {
    const games = await safeInvoke<GameEntry[]>("scan_steam_games", undefined, []);
    return games.map((game) => ({
      ...game,
      cover_url: mediaAssetUrl(game.cover_url),
    }));
  },
  addCustomGame: async (name: string, exePath: string, args?: string, coverUrl?: string) => {
    const game = await safeInvoke<CustomGame>("add_custom_game", {
      name,
      exePath,
      args: args || null,
      coverUrl: coverUrl || null,
    });
    return { ...game, cover_url: mediaAssetUrl(game.cover_url) };
  },
  updateCustomGame: async (
    id: string,
    name: string,
    exePath: string,
    args?: string | null,
    coverUrl?: string | null
  ) => {
    const game = await safeInvoke<CustomGame>("update_custom_game", {
      id,
      name,
      exePath,
      args: args || null,
      coverUrl: coverUrl || null,
    });
    return { ...game, cover_url: mediaAssetUrl(game.cover_url) };
  },
  removeCustomGame: (id: string) => safeInvoke<void>("remove_custom_game", { id }),
  toggleFavoriteGame: (gameId: string) =>
    safeInvoke<string[]>("toggle_favorite_game", { gameId }, []),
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
  discoverStreamingHosts: () =>
    safeInvoke<{ name: string; ip: string }[]>("discover_streaming_hosts", undefined, []),
  fetchMoonlightApps: (host: string) => safeInvoke<string[]>("fetch_moonlight_apps", { host }, []),
  pairMoonlightHost: (host: string, pin: string) =>
    safeInvoke<void>("pair_moonlight_host", { host, pin }),
  openMoonlightPairing: (host: string) => safeInvoke<string[]>("open_moonlight_pairing", { host }, []),
  launchMoonlightStream: (host: string, appName: string, attemptId: number) =>
    safeInvoke<boolean>("launch_moonlight_stream", {
      host,
      appName: appName || null,
      attemptId,
    }),
  cancelStreamAttempt: () => safeInvoke<void>("cancel_stream_attempt"),

  fetchMediaItems: fetchMediaItemsCached,
  fetchMediaDetails: (serverId: string, itemId: string, series: boolean) =>
    safeInvoke<{ info: MediaMetadata; episodes: MediaItem[] | null; item: MediaItem | null }>("fetch_media_details", { serverId, itemId, series }),
  fetchMediaSegments: (serverId: string, itemId: string) =>
    safeInvoke<MediaSegment[]>("fetch_media_segments", { serverId, itemId }, []),
  fetchFileDetails: (sourceId: string, item: MediaItem, series: boolean) =>
    safeInvoke<MediaMetadata>("fetch_file_details", { target: fileMediaTarget(sourceId, item, series) }),
  searchManualMedia: (query: string, series: boolean) =>
    safeInvoke<TmdbSearchResult[]>("search_manual_media", { query, series }),
  applyManualMediaMatch: async (sourceId: string, item: MediaItem, series: boolean, tmdbId: number) => {
    const info = await safeInvoke<MediaMetadata>("apply_manual_media_match", {
      target: fileMediaTarget(sourceId, item, series), tmdbId,
    });
    smbLibraries.delete(sourceId);
    return info;
  },
  fetchFileEpisodes: (shareId: string | null, items: MediaItem[], season: number | null, tmdbId: number | null) =>
    safeInvoke<FileEpisodeDetails>("fetch_file_episodes", {
      shareId, season, tmdbId, files: items.map(item => ({ id: item.id, episode_number: item.episode_number ?? null })),
    }),
  mediaScrapeProgress: (shareId: string) =>
    safeInvoke<MediaScrapeProgress | null>("media_scrape_progress", { shareId }, null),
  fetchSmbMedia,
  probeFileVideo: (path: string, webdavShareId: string | null) =>
    safeInvoke<MediaItem["video_size"]>("probe_file_video", { path, webdavShareId }, null),
  lookupMediaPoster: (title: string, year: string | null, episode: boolean, excludedUrls: string[]) =>
    safeInvoke<string | null>("lookup_media_poster", { title, year, episode, excludedUrls }, null),
  mediaFrame: async (path: string) => {
    const frame = await safeInvoke<string | null>("media_frame", { path }, null);
    return frame && convertFileSrc(frame);
  },
  browseNetworkShare: (shareId: string, subpath?: string) =>
    safeInvoke<ShareEntry[]>("browse_network_share", { shareId, subpath: subpath || null }, []),
  mediaWatchProgress: () => safeInvoke<WatchProgress>("media_watch_progress", undefined, {}),
  mediaPlayerOpen: ({ sourceId, item }: PlaybackSelection, bounds: VideoBounds, seriesKey: string | null,
    replacement?: { itemId: string; endedOnly: boolean }) =>
    safeInvoke<void>("media_player_open", {
      request: {
        source_id: sourceId,
        item_id: item.id,
        path: item.stream_url,
        title: item.title,
        resume_seconds: item.resume_seconds,
        replacement: replacement ? { item_id: replacement.itemId, ended_only: replacement.endedOnly } : null,
        is_episode: item.item_type.toLowerCase() === "episode",
        series_key: seriesKey,
        bounds,
      },
    }),
  mediaPlayerResize: (bounds: VideoBounds) => safeInvoke<void>("media_player_resize", { bounds }),
  mediaPlayerStatus: () => safeInvoke<MediaPlayerStatus | null>("media_player_status", undefined, null),
  mediaPlayerOptions: () => safeInvoke<MediaPlayerOptions | null>("media_player_options", undefined, null),
  mediaPlayerSelectTrack: (kind: MediaTrackKind, trackId: number, defaultForAll: boolean) =>
    safeInvoke<void>("media_player_select_track", { kind, trackId, defaultForAll }),
  mediaPlayerControl: (action: MediaPlayerAction, value?: number) =>
    safeInvoke<string | null>("media_player_control", { action, value: value ?? null }),
  mediaPlayerSetRate: (rate: number) =>
    safeInvoke<number>("media_player_set_rate", { rate }, rate),
  mediaPlayerClose: () => safeInvoke<void>("media_player_close"),

  detectTools: () => safeInvoke<ToolStatus[]>("detect_tools", undefined, []),
  downloadTool: (tool: string) => safeInvoke<string>("download_tool", { tool }),

  getLocalPeerInfo: () =>
    safeInvoke<LocalPeerInfo | null>("get_local_peer_info", undefined, null),
  getTailscaleStatus: (refresh = false) =>
    safeInvoke<TailscaleStatus>("get_tailscale_status", { refresh }, { state: "disabled" }),
  updateLocalDeviceName: (name: string) =>
    safeInvoke<LocalPeerInfo>("update_local_device_name", { name }),
  listPeers: () => safeInvoke<PeerView[]>("list_peers", undefined, []),
  getPendingTrustRequests: () =>
    safeInvoke<PendingTrustRequest[]>("get_pending_trust_requests", undefined, []),
  requestPeerTrust: (peer: Pick<PeerView, "node_id" | "device_name" | "ip" | "port" | "mac">, streamOnly = false) =>
    safeInvoke<string>("request_peer_trust", {
      nodeId: peer.node_id,
      deviceName: peer.device_name,
      ip: peer.ip,
      port: peer.port,
      mac: peer.mac,
      streamOnly,
    }),
  respondPeerTrust: (requestId: string, accept: boolean) =>
    safeInvoke<void>("respond_peer_trust", { requestId, accept }),
  removeTrustedPeer: (nodeId: string) =>
    safeInvoke<void>("remove_trusted_peer", { nodeId }),
  syncPeerConfig: (nodeId: string) =>
    safeInvoke<PeerSyncResult>("sync_peer_config", { nodeId }),
  fetchPeerStreamApps: (nodeId: string) =>
    safeInvoke<string[]>("fetch_peer_stream_apps", { nodeId }, []),
  connectPeerStream: (nodeId: string, appName: string, attemptId: number) =>
    safeInvoke<boolean>("connect_peer_stream", {
      nodeId,
      appName: appName || null,
      attemptId,
    }),
  getHostEngineStatus: () =>
    safeInvoke<HostEngineStatus | null>("get_host_engine_status", undefined, null),
  submitManualStreamingPin: (pin: string) =>
    safeInvoke<void>("submit_manual_streaming_pin", { pin }),
  startHostEngine: () => safeInvoke<HostEngineStatus>("start_host_engine"),
  stopHostEngine: () => safeInvoke<HostEngineStatus>("stop_host_engine"),
  getHostEnvironment: () =>
    safeInvoke<HostEnvironmentStatus | null>("get_host_environment", undefined, null),
  setWindowsAutoStart: (enabled: boolean, trayMode: boolean) =>
    safeInvoke<HostEnvironmentStatus>("set_windows_auto_start", { enabled, trayMode }),
  setupLocalStreamingEnvironment: () =>
    safeInvoke<HostEngineStatus>("setup_local_streaming_environment"),
  installVigembusDriver: () => safeInvoke<string>("install_vigembus_driver"),
  installApolloServiceAndVdd: () => safeInvoke<string>("install_apollo_service_and_vdd"),
};
