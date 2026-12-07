export type TabId = "home" | "games" | "streaming" | "media" | "video" | "settings";

export type ThemeId = "default" | "liquid-glass";

export type HomeLayoutId = "ps5" | "shelves";

export type LaunchMode = "tv" | "tray";

export type TvAction =
  | "up"
  | "down"
  | "left"
  | "right"
  | "confirm"
  | "back"
  | "tab_prev"
  | "tab_next"
  | "tab_1"
  | "tab_2"
  | "tab_3"
  | "tab_4"
  | "tab_5"
  | "tab_6"
  | "section_prev"
  | "section_next"
  | "search"
  | "menu"
  | "help";

export interface DisplaySettings {
  tv_monitor_name: string | null;
  tv_audio_device_id: string | null;
  auto_switch_on_launch: boolean;
  restore_on_exit: boolean;
}

export interface ToolPaths {
  moonlight_path: string | null;
  apollo_path?: string | null;
}

export interface CustomGame {
  id: string;
  name: string;
  exe_path: string;
  args: string | null;
  cover_url: string | null;
}

export interface StreamingHost {
  id: string;
  name: string;
  ip: string;
  mac: string;
  moonlight_host: string;
  apps: string[];
}

export type MediaServerKind = "jellyfin" | "emby" | "plex";

export interface MediaServer {
  id: string;
  kind: MediaServerKind;
  name: string;
  url: string;
  api_key: string;
  user_id: string | null;
}

export type NetworkShareKind = "smb" | "webdav";

export interface NetworkShare {
  id: string;
  kind: NetworkShareKind;
  name: string;
  path: string;
  username: string | null;
  password: string | null;
}

export interface StreamingQuality {
  resolution: string;
  fps: number;
  bitrate_kbps: number;
}

export interface AppConfig {
  display_settings: DisplaySettings;
  tools: ToolPaths;
  custom_games: CustomGame[];
  favorite_games?: string[];
  streaming_hosts: StreamingHost[];
  media_servers: MediaServer[];
  network_shares: NetworkShare[];
  tmdb_api_key: string | null;
  ui_sounds: boolean;
  theme: ThemeId;
  home_layout?: HomeLayoutId;
  streaming_quality: StreamingQuality;
  launch_mode?: LaunchMode;
  host_enabled?: boolean;
  tailscale_streaming?: boolean;
  auto_sync_config?: boolean;
}

export interface DisplayInfo {
  name: string;
  friendly_name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  is_primary: boolean;
}

export interface AudioDeviceInfo {
  id: string;
  name: string;
  is_default: boolean;
}

export interface GameEntry {
  id: string;
  name: string;
  source: "steam" | "custom";
  last_played_at?: number | null;
  launch_target: string;
  args: string | null;
  cover_url: string | null;
}

export interface ActiveAppInfo {
  name: string;
  kind: string;
  pid: number | null;
}

export interface VideoSize {
  width: number;
  height: number;
}

export interface MediaItem {
  id: string;
  title: string;
  overview: string | null;
  poster_url: string | null;
  backdrop_url: string | null;
  resume_seconds: number;
  played?: boolean;
  stream_url: string;
  item_type: string;
  updated_at: number;
  series_title: string | null;
  series_id?: string | null;
  season_number?: number | null;
  episode_number?: number | null;
  episode_title?: string | null;
  duration_seconds?: number | null;
  thumbnail_url?: string | null;
  video_size?: VideoSize | null;
  poster_title: string | null;
  poster_year: string | null;
}

export type WatchProgress = Record<string, { seconds: number; updated_at: number; played: boolean; is_episode?: boolean }>;

export interface PlaybackSelection {
  sourceId: string;
  item: MediaItem;
}

export interface VideoBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MediaPlayerStatus {
  phase: "loading" | "playing" | "paused" | "ended" | "error";
  seconds: number | null;
  duration: number | null;
  seekable: boolean;
  playback_rate?: number;
}

export type MediaPlayerAction = "pause" | "seek" | "seek_relative" | "subtitles" | "audio" | "skip_credits";

export type MediaTrackKind = "audio" | "subtitles";
export interface MediaTrack {
  id: number;
  name: string;
  language: string | null;
}

export interface MediaChapter {
  start: number;
  end: number | null;
  title: string | null;
}

export type MediaPlayerOptions = Record<MediaTrackKind, { selected: number; items: MediaTrack[] }> & {
  chapters: MediaChapter[];
};

export interface MediaSegment {
  kind: "intro" | "outro";
  start: number;
  end: number;
}

export interface MediaMetadata {
  title: string | null;
  overview: string | null;
  year: string | null;
  duration_seconds: number | null;
  rating: number | null;
  genres: string[];
  directors: string[];
  cast: { name: string; role: string | null; image_url: string | null }[];
  poster_url: string | null;
  backdrop_url: string | null;
  tmdb_id: number | null;
  scrape_status?: ScrapeStatus;
}

export type ScrapeStatus = "pending" | "matched" | "unmatched" | "retry" | "needs_key";

export interface TmdbSearchResult {
  id: number;
  title: string;
  original_title: string | null;
  release_date: string | null;
  overview: string | null;
  poster_url: string | null;
}

export interface MediaScrapeProgress {
  share_id?: string;
  files: number;
  total: number;
  completed: number;
  matched: number;
  unmatched: number;
  retry: number;
  running: boolean;
  needs_key: boolean;
  scan_failed: boolean;
  revision: number;
}

export interface EpisodeMetadata {
  title: string | null;
  overview: string | null;
  duration_seconds: number | null;
  thumbnail_url: string | null;
}

export interface FileEpisodeDetails {
  episodes: Record<string, EpisodeMetadata>;
  status: ScrapeStatus | null;
}

export interface ShareEntry {
  name: string;
  full_path: string;
  is_dir: boolean;
  size_bytes: number | null;
  stream_url: string | null;
}

export interface ToolStatus {
  id: string;
  name: string;
  installed: boolean;
  path: string | null;
}

export interface DownloadProgress {
  tool: string;
  downloaded: number;
  total: number | null;
  stage: string;
}

export interface LocalPeerInfo {
  node_id: string;
  device_name: string;
  ip: string | null;
  port: number;
  mac: string | null;
  host_enabled: boolean;
  version: string;
}

export interface PeerView {
  node_id: string;
  device_name: string;
  ip: string;
  port: number;
  mac: string | null;
  connection: "lan" | "tailscale" | "tailscale_direct" | "tailscale_relay";
  host_enabled: boolean;
  online: boolean;
  trusted: boolean;
  stream_only: boolean;
  stream_authorized: boolean;
  stream_block_reason: string;
  version: string | null;
  shared_rev?: number | null;
  last_synced_at?: number | null;
}

export type TailscaleStatus =
  | { state: "disabled" | "checking" | "not_installed" | "disconnected" | "port_unavailable" }
  | { state: "connected"; ip: string; ipv6?: string | null };

export interface ConfigSyncedEvent {
  from_node_id: string;
  from_device_name: string;
  rev: number;
  direction: string;
}

export interface PeerSyncResult {
  node_id: string;
  device_name: string;
  status: string;
  message: string;
}

export interface HostEngineStatus {
  enabled: boolean;
  installed: boolean;
  running: boolean;
  managed_by_us: boolean;
  apollo_path: string | null;
  web_port: number;
}

export interface HostEnvironmentStatus {
  vigembus_installed: boolean;
  vdd_installed: boolean;
  vdd_name: string | null;
  service_registered: boolean;
  auto_start_enabled: boolean;
  auto_start_tray: boolean;
}

export interface PendingTrustRequest {
  request_id: string;
  from_node_id: string;
  from_device_name: string;
  from_ip: string;
  from_port: number;
  from_mac: string | null;
  code: string;
  stream_only?: boolean;
  created_at: number;
}

export interface TrustResultEvent {
  request_id: string;
  node_id: string;
  device_name: string;
  accepted: boolean;
  message: string;
}

export interface StreamStatusEvent {
  attempt_id: number | null;
  host: string;
  app_name: string | null;
  stage: "tools" | "host_check" | "app_list" | "pairing" | "launching" | "waiting_video" | "window_ready"
    | "route_fallback" | "retry" | "reconnect" | "exited" | "failed";
  message: string;
  window_ready: boolean;
}

export type RemoteNavigation =
  | { action: "up" | "down" | "left" | "right" | "confirm" | "back" | "home" | "games" | "streaming" | "media" | "video" }
  | { action: "search"; query: string };
