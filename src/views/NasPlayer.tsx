import { ArrowLeft, AudioLines, Check, FastForward, Gauge, ListVideo, Pause, Play, Rewind, SkipForward, Subtitles } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent, MouseEvent } from "react";
import { api, isTauriEnv } from "../api/tauri";
import type {
  MediaItem, MediaPlayerAction, MediaPlayerOptions, MediaPlayerStatus, MediaSegment,
  MediaTrack, MediaTrackKind, PlaybackSelection, VideoBounds,
} from "../types";
import { mediaKey, recordActivity } from "../utils/activity";
import { episodeSeasons, isEpisode, mediaEpisodes, seasonLabel, seriesKey, type MediaSource } from "../utils/mediaLibrary";
import { skipSegments } from "../utils/playerTimeline";

interface Props {
  selection: PlaybackSelection;
  source?: MediaSource;
  alreadyOpen?: boolean;
  onNotify: (message: string) => void;
  onSwitch: (item: MediaItem) => void;
}

type PlayerInput = MediaTrackKind | "pause" | "play_pause" | "close" | "up" | "down" | "episodes" | "skip" | "autoplay"
  | "seek_back" | "seek_forward" | "seek_back_hold" | "seek_forward_hold" | "seek_commit" | "jump_back" | "jump_forward" | "speed";
type Panel = MediaTrackKind | "episodes";
type SeekDraft = { kind: "slider" | "hold"; seconds: number; repeats: number };

const autoplayKey = "bigscreen.media.autoplay";
const menuLabel: Record<Panel, string> = { audio: "音轨", subtitles: "字幕", episodes: "选集" };
const playbackRates = [0.75, 1, 1.25, 1.5, 2] as const;
const chapterEmpty: MediaPlayerOptions["chapters"] = [];
const languageNames = new Intl.DisplayNames(["zh-CN"], { type: "language", fallback: "none" });
const CHROME_IDLE_MS = 3500;
const OSD_TIMEOUT_MS = 2500;

function trackLanguage(track: MediaTrack) {
  if (!track.language) return;
  try { return languageNames.of(track.language); }
  catch { return track.language; }
}

function videoBounds(element: HTMLDivElement): VideoBounds {
  const rect = element.getBoundingClientRect();
  const scale = window.devicePixelRatio;
  return {
    x: Math.round(rect.left * scale),
    y: Math.round(rect.top * scale),
    width: Math.round(rect.width * scale),
    height: Math.round(rect.height * scale),
  };
}

function timeLabel(seconds: number) {
  const total = Math.max(0, Math.floor(seconds));
  const part = (value: number) => String(value).padStart(2, "0");
  const hours = Math.floor(total / 3600);
  return `${hours ? `${hours}:` : ""}${part(Math.floor(total / 60) % 60)}:${part(total % 60)}`;
}

function readAutoplay() {
  try { return localStorage.getItem(autoplayKey) !== "off"; }
  catch { return true; }
}

function statusEqual(a: MediaPlayerStatus | null, b: MediaPlayerStatus) {
  if (!a) return false;
  return a.phase === b.phase
    && a.seekable === b.seekable
    && a.duration === b.duration
    && (a.playback_rate ?? 1) === (b.playback_rate ?? 1)
    && Math.floor((a.seconds ?? -1) * 2) === Math.floor((b.seconds ?? -1) * 2);
}

export function NasPlayer({ selection, source, alreadyOpen, onNotify, onSwitch }: Props) {
  const root = useRef<HTMLElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const panelElement = useRef<HTMLDivElement>(null);
  const launch = useRef<Promise<void>>();
  const closing = useRef(false);
  const selectingTrack = useRef(false);
  const optionsVersion = useRef(0);
  const optionsSettled = useRef(false);
  const readySince = useRef<number | null>(null);
  const cancelAdvance = useRef(false);
  const seekDraft = useRef<SeekDraft>();
  const pendingKeyTap = useRef<1 | -1 | null>(null);
  const chromeTimer = useRef<number>();
  const osdTimer = useRef<number>();
  const lastMouseMove = useRef(0);

  const [status, setStatus] = useState<MediaPlayerStatus | null>(null);
  const [options, setOptions] = useState<MediaPlayerOptions | null>(null);
  const [remoteSegments, setRemoteSegments] = useState<MediaSegment[]>([]);
  const [error, setError] = useState("");
  const [osd, setOsd] = useState<string | null>(null);
  const [draft, setDraft] = useState<number | null>(null);
  const [rate, setRate] = useState(1);
  const [chromeVisible, setChromeVisible] = useState(true);
  const [episodeList, setEpisodeList] = useState<MediaItem[]>();
  const [episodeError, setEpisodeError] = useState(false);
  const [selectedSeason, setSelectedSeason] = useState(selection.item.season_number ?? null);
  const [switching, setSwitching] = useState(false);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [autoplay, setAutoplay] = useState(readAutoplay);
  const [cancelled, setCancelled] = useState(false);
  const [countdown, setCountdown] = useState<number | null>(null);

  const ended = status?.phase === "ended";
  const ready = status?.phase === "playing" || status?.phase === "paused";
  const isSeriesEpisode = isEpisode(selection.item);
  const seasons = useMemo(() => {
    if (!isSeriesEpisode) return [];
    const items = new Map((episodeList ?? []).filter(item => item.stream_url).map(item => [item.id, item]));
    if (!items.has(selection.item.id)) items.set(selection.item.id, selection.item);
    return episodeSeasons([...items.values()]);
  }, [episodeList, isSeriesEpisode, selection.item]);
  const visibleSeason = seasons.find(([number]) => number === selectedSeason) ?? seasons[0];
  const nextEpisode = useMemo(() => {
    const ordered = seasons.flatMap(([, episodes]) => episodes);
    const index = ordered.findIndex(episode => episode.id === selection.item.id);
    return index >= 0 ? ordered[index + 1] : undefined;
  }, [seasons, selection.item.id]);
  const duration = status?.duration ?? selection.item.duration_seconds ?? 0;
  const actual = status?.seconds ?? selection.item.resume_seconds;
  const position = ended && duration ? duration : draft ?? actual;
  const chapters = options?.chapters ?? chapterEmpty;
  const segments = useMemo(() => skipSegments(chapters, remoteSegments, duration), [chapters, remoteSegments, duration]);
  const skip = ready && status?.seekable && draft === null
    ? segments.find(segment => actual >= segment.start && actual < segment.end - 0.15) : undefined;
  const sourceKind = source?.kind;
  const sourcePath = source?.path;
  const currentRate = status?.playback_rate ?? rate;

  const canAutoHide = status?.phase === "playing" && !panel && draft === null && !skip && !error && !switching && !osd;
  const chromeHidden = canAutoHide && !chromeVisible;

  const revealChrome = useCallback(() => {
    setChromeVisible(true);
    window.clearTimeout(chromeTimer.current);
    chromeTimer.current = window.setTimeout(() => setChromeVisible(false), CHROME_IDLE_MS);
  }, []);

  const showOsd = useCallback((message: string) => {
    setOsd(message);
    revealChrome();
    window.clearTimeout(osdTimer.current);
    osdTimer.current = window.setTimeout(() => setOsd(null), OSD_TIMEOUT_MS);
  }, [revealChrome]);

  useEffect(() => {
    if (!canAutoHide) {
      window.clearTimeout(chromeTimer.current);
      setChromeVisible(true);
      return;
    }
    window.clearTimeout(chromeTimer.current);
    chromeTimer.current = window.setTimeout(() => setChromeVisible(false), CHROME_IDLE_MS);
    return () => window.clearTimeout(chromeTimer.current);
  }, [canAutoHide]);

  useEffect(() => () => {
    window.clearTimeout(chromeTimer.current);
    window.clearTimeout(osdTimer.current);
  }, []);

  // Ensure native HWND resizes immediately after chrome collapses or expands.
  useEffect(() => {
    const viewport = surface.current;
    if (!viewport) return;
    const frame = requestAnimationFrame(() => {
      void api.mediaPlayerResize(videoBounds(viewport)).catch(() => {});
    });
    return () => cancelAnimationFrame(frame);
  }, [chromeHidden]);

  const blurButton = (event: MouseEvent<HTMLButtonElement>) => {
    event.currentTarget.blur();
    root.current?.focus({ preventScroll: true });
  };

  const refreshOptions = useCallback(() => {
    const version = optionsVersion.current;
    void api.mediaPlayerOptions().then(data => {
      if (data && !selectingTrack.current && version === optionsVersion.current) {
        setOptions(data);
        if (data.audio.items.length > 0 && readySince.current !== null && performance.now() - readySince.current >= 5000) {
          optionsSettled.current = true;
        }
      }
    }).catch(() => {});
  }, []);

  useEffect(() => {
    let active = true;
    if (sourceKind === "server") {
      void api.fetchMediaSegments(selection.sourceId, selection.item.id)
        .then(segments => { if (active) setRemoteSegments(segments); }).catch(() => {});
    }
    if (sourceKind && isSeriesEpisode) {
      void mediaEpisodes({ id: selection.sourceId, kind: sourceKind, path: sourcePath }, selection.item)
        .then(episodes => { if (active) setEpisodeList(episodes); })
        .catch(() => { if (active) setEpisodeError(true); });
    }
    return () => { active = false; };
  }, [selection, sourceKind, sourcePath, isSeriesEpisode]);

  useEffect(() => {
    const viewport = surface.current;
    if (!viewport) return;
    root.current?.focus();
    let active = true;
    let timer: number | undefined;
    let lastOptions = -Infinity;
    optionsSettled.current = false;
    readySince.current = null;
    const resize = () => { void api.mediaPlayerResize(videoBounds(viewport)).catch(() => {}); };
    const observer = new ResizeObserver(resize);
    const poll = async () => {
      try {
        const result = await api.mediaPlayerStatus();
        if (!active) return;
        if (result) {
          setStatus(prev => (statusEqual(prev, result) ? prev : result));
          if (result.playback_rate) setRate(result.playback_rate);
          const isReady = result.phase === "playing" || result.phase === "paused";
          if (isReady && readySince.current === null) {
            readySince.current = performance.now();
          }
          if (isReady && !optionsSettled.current && performance.now() - lastOptions >= 1100) {
            lastOptions = performance.now();
            const version = optionsVersion.current;
            void api.mediaPlayerOptions().then(data => {
              if (!active || !data || selectingTrack.current || version !== optionsVersion.current) return;
              setOptions(data);
              if (data.audio.items.length > 0 && readySince.current !== null && performance.now() - readySince.current >= 5000) {
                optionsSettled.current = true;
              }
            }).catch(() => {});
          }
        }
      } catch (failure) {
        if (active) setError(String(failure));
      }
      if (active) timer = window.setTimeout(poll, 350);
    };
    const series = isEpisode(selection.item) ? seriesKey(selection.item) : null;
    launch.current ??= alreadyOpen ? Promise.resolve() : api.mediaPlayerOpen(selection, videoBounds(viewport), series);
    launch.current.then(() => {
      if (!active || closing.current) return;
      recordActivity(mediaKey(selection.sourceId, selection.item.id));
      observer.observe(viewport);
      window.addEventListener("resize", resize);
      void poll();
    }).catch(failure => { if (active) setError(String(failure)); });
    return () => {
      active = false;
      window.clearTimeout(timer);
      observer.disconnect();
      window.removeEventListener("resize", resize);
    };
  }, [selection, alreadyOpen]);

  const close = () => {
    if (closing.current) return;
    closing.current = true;
    void api.mediaPlayerClose().catch(failure => {
      closing.current = false;
      onNotify(String(failure));
    });
  };

  const control = (action: MediaPlayerAction, value?: number) => {
    if (!closing.current) void api.mediaPlayerControl(action, value).catch(failure => showOsd(String(failure)));
  };

  const cycleRate = async () => {
    if (!ready || closing.current) return;
    const currentIndex = playbackRates.findIndex(r => Math.abs(r - currentRate) < 0.05);
    const nextRate = playbackRates[(currentIndex + 1) % playbackRates.length];
    try {
      const applied = await api.mediaPlayerSetRate(nextRate);
      setRate(applied);
      showOsd(`播放倍速 · ${applied}x`);
    } catch (failure) {
      showOsd(String(failure));
    }
  };

  const switchEpisode = async (item: MediaItem, endedOnly: boolean) => {
    const viewport = surface.current;
    if (!viewport || closing.current || item.id === selection.item.id) return;
    closing.current = true;
    if (ended) {
      cancelAdvance.current = true;
      setCancelled(true);
    }
    setSwitching(true);
    try {
      await api.mediaPlayerOpen({ sourceId: selection.sourceId, item }, videoBounds(viewport), seriesKey(item),
        { itemId: selection.item.id, endedOnly });
      onSwitch(item);
    } catch (failure) {
      closing.current = false;
      setSwitching(false);
      showOsd(String(failure));
    }
  };
  const playNext = () => {
    if (ended && nextEpisode) void switchEpisode(nextEpisode, true);
  };
  const nextRef = useRef(playNext);
  nextRef.current = playNext;
  const autoAdvancing = Boolean(ended && nextEpisode && autoplay && !cancelled && !switching && panel !== "episodes");
  useEffect(() => {
    if (!autoAdvancing) {
      setCountdown(null);
      return;
    }
    const deadline = Date.now() + 5000;
    setCountdown(5);
    const timer = window.setInterval(() => setCountdown(Math.max(1, Math.ceil((deadline - Date.now()) / 1000))), 200);
    const advance = window.setTimeout(() => { if (!cancelAdvance.current) nextRef.current(); }, 5000);
    return () => { window.clearInterval(timer); window.clearTimeout(advance); };
  }, [autoAdvancing]);

  const closePanel = useCallback(() => {
    setPanel(null);
    root.current?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    if (ended && panel && panel !== "episodes") closePanel();
  }, [ended, panel, closePanel]);
  useEffect(() => {
    if (!panel) return;
    if (panel === "audio" || panel === "subtitles") {
      refreshOptions();
    }
    const list = panelElement.current;
    (list?.querySelector<HTMLButtonElement>("[data-player-row][aria-current=true]")
      ?? list?.querySelector<HTMLButtonElement>("[data-player-row]"))?.focus();
    list?.querySelector("[data-player-season][aria-pressed=true]")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [panel, visibleSeason, refreshOptions]);

  const toggleAutoplay = () => {
    const enabled = !autoplay;
    try { localStorage.setItem(autoplayKey, enabled ? "on" : "off"); } catch {}
    cancelAdvance.current = !enabled;
    if (enabled) setCancelled(false);
    setAutoplay(enabled);
    showOsd(enabled ? "自动连播 · 开" : "自动连播 · 关");
  };

  const changeDraft = (kind: SeekDraft["kind"], seconds: number, repeats = 0) => {
    const target = Math.min(duration || Number.MAX_SAFE_INTEGER, Math.max(0, seconds));
    seekDraft.current = { kind, seconds: target, repeats };
    setDraft(target);
  };

  const clearDraft = () => {
    seekDraft.current = undefined;
    setDraft(null);
  };

  const commitSeek = (kind: SeekDraft["kind"]) => {
    if (seekDraft.current?.kind !== kind) return;
    const { seconds } = seekDraft.current;
    clearDraft();
    if (ready && status?.seekable) {
      control("seek", seconds);
      showOsd(`跳转至 ${timeLabel(seconds)}`);
    }
  };

  const holdSeek = (direction: 1 | -1) => {
    const previous = seekDraft.current;
    if (!ready || !status?.seekable || !duration || previous?.kind === "slider") return;
    const repeats = (previous?.repeats ?? 0) + 1;
    const step = repeats >= 9 ? 120 : repeats >= 4 ? 60 : 30;
    changeDraft("hold", (previous?.seconds ?? actual) + step * direction, repeats);
  };

  const skipSection = () => {
    if (!skip) return;
    const runtime = status?.duration;
    if (skip.kind === "outro" && runtime && Math.abs(skip.end - runtime) <= 1) {
      control("skip_credits", skip.end);
    } else {
      control("seek", skip.end);
      showOsd(skip.kind === "intro" ? "已跳过片头" : "已跳过片尾");
    }
  };

  const chooseTrack = async (kind: MediaTrackKind, track: MediaTrack, defaultForAll = false) => {
    if (selectingTrack.current) return;
    selectingTrack.current = true;
    optionsVersion.current += 1;
    try {
      await api.mediaPlayerSelectTrack(kind, track.id, defaultForAll);
      setOptions(previous => previous && { ...previous, [kind]: { ...previous[kind], selected: track.id } });
      showOsd(defaultForAll ? `已设为默认${menuLabel[kind]} · ${track.name}` : `${menuLabel[kind]} · ${track.name}`);
      closePanel();
    } catch (failure) {
      showOsd(String(failure));
      closePanel();
    } finally {
      selectingTrack.current = false;
    }
  };

  const moveInPanel = (step: 1 | -1) => {
    const rows = Array.from(panelElement.current?.querySelectorAll<HTMLButtonElement>("[data-player-row]:enabled") ?? []);
    const index = rows.findIndex(row => row === document.activeElement);
    const next = index < 0 ? (step > 0 ? 0 : rows.length - 1) : (index + step + rows.length) % rows.length;
    rows[next]?.focus();
  };

  const moveSeason = (step: 1 | -1) => {
    const index = visibleSeason ? seasons.indexOf(visibleSeason) : -1;
    const season = seasons[index + step];
    if (season) setSelectedSeason(season[0]);
  };

  const cancelAutoplay = () => {
    cancelAdvance.current = true;
    setCancelled(true);
  };

  const back = () => {
    if (panel) closePanel();
    else if (seekDraft.current) clearDraft();
    else if (autoAdvancing) cancelAutoplay();
    else close();
  };

  const adjustVolume = (delta: number) => {
    void api.adjustMasterVolume(delta)
      .then(() => api.getMasterVolume())
      .then(vol => showOsd(`音量 ${Math.round(vol * 100)}%`))
      .catch(() => {});
  };

  const input = (action: PlayerInput) => {
    if (switching) return;
    revealChrome();
    if (action === "close") { back(); return; }
    if (action === "play_pause") {
      if (ended) playNext();
      else if (ready) {
        control("pause");
        showOsd(status?.phase === "paused" ? "继续播放" : "已暂停");
      }
      return;
    }
    if (action === "audio" || action === "subtitles" || action === "episodes") {
      if (action === "episodes" ? !isSeriesEpisode || (!ready && !ended) : !ready) return;
      if (panel === action) closePanel();
      else {
        if (action === "episodes" && ended) cancelAutoplay();
        clearDraft();
        setPanel(action);
      }
      return;
    }
    if (panel) {
      if (action === "pause") panelElement.current?.querySelector<HTMLButtonElement>("button:focus")?.click();
      if (action === "up") moveInPanel(-1);
      if (action === "down") moveInPanel(1);
      const moveHorizontal = panel === "episodes" ? moveSeason : moveInPanel;
      if (["seek_back", "seek_back_hold", "jump_back"].includes(action)) moveHorizontal(-1);
      if (["seek_forward", "seek_forward_hold", "jump_forward"].includes(action)) moveHorizontal(1);
      return;
    }
    switch (action) {
      case "pause":
        if (ended) playNext();
        else if (ready) {
          control("pause");
          showOsd(status?.phase === "paused" ? "继续播放" : "已暂停");
        }
        break;
      case "seek_back":
        if (ready && status?.seekable) { control("seek_relative", -15); showOsd("快退 15 秒"); }
        break;
      case "seek_forward":
        if (ready && status?.seekable) { control("seek_relative", 15); showOsd("快进 15 秒"); }
        break;
      case "seek_back_hold": holdSeek(-1); break;
      case "seek_forward_hold": holdSeek(1); break;
      case "seek_commit": commitSeek("hold"); break;
      case "jump_back":
        if (ready && status?.seekable) { control("seek_relative", -60); showOsd("快退 1 分钟"); }
        break;
      case "jump_forward":
        if (ready && status?.seekable) { control("seek_relative", 60); showOsd("快进 1 分钟"); }
        break;
      case "skip": skipSection(); break;
      case "autoplay": toggleAutoplay(); break;
      case "speed": void cycleRate(); break;
      case "up": adjustVolume(0.05); break;
      case "down": adjustVolume(-0.05); break;
    }
  };

  const inputRef = useRef(input);
  inputRef.current = input;
  useEffect(() => {
    if (!isTauriEnv()) return;
    const subscription = listen<PlayerInput>("media:action", event => inputRef.current(event.payload));
    return () => { void subscription.then(unlisten => unlisten()); };
  }, []);

  const keyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key === "Escape" || event.key === "Backspace") {
      event.preventDefault();
      if (!event.repeat) back();
      return;
    }
    if (event.key === "F1") {
      event.preventDefault();
      if (!event.repeat) void api.toggleOverlay(true);
      return;
    }
    const clickKey = event.key === " " || event.key === "Enter";
    const target = event.target as HTMLElement;
    if (panel && clickKey) return;
    if (target instanceof HTMLInputElement || (target instanceof HTMLButtonElement && clickKey && panel !== null)) return;

    // Defer tap-seek on ArrowLeft/Right until keyUp if no repeat/hold occurred, preventing premature double-jump.
    if (!panel && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
      event.preventDefault();
      const dir: 1 | -1 = event.key === "ArrowRight" ? 1 : -1;
      if (!event.repeat) {
        pendingKeyTap.current = dir;
        revealChrome();
      } else {
        pendingKeyTap.current = null;
        input(dir > 0 ? "seek_forward_hold" : "seek_back_hold");
      }
      return;
    }

    const action: PlayerInput | undefined = {
      " ": "pause", enter: "pause",
      arrowleft: event.repeat ? "seek_back_hold" : "seek_back",
      arrowright: event.repeat ? "seek_forward_hold" : "seek_forward",
      arrowup: "up", arrowdown: "down",
      x: "subtitles", y: "audio", c: "episodes", s: "skip", l: "autoplay", r: "speed",
    }[event.key.toLowerCase()] as PlayerInput | undefined;
    if (action) {
      event.preventDefault();
      if (!event.repeat || action.endsWith("_hold") || action === "up" || action === "down") input(action);
    }
  };

  const keyUp = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      const tap = pendingKeyTap.current;
      pendingKeyTap.current = null;
      if (seekDraft.current?.kind === "hold") {
        commitSeek("hold");
      } else if (tap !== null && !panel) {
        input(tap > 0 ? "seek_forward" : "seek_back");
      }
    }
  };

  const remainingSec = duration > position ? duration - position : 0;
  const remainingMin = remainingSec > 0 ? Math.max(1, Math.ceil(remainingSec / 60)) : 0;
  const finishTime = remainingSec > 0
    ? new Date(Date.now() + remainingSec * 1000).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false })
    : null;
  const statusText = error || (switching ? "正在切换剧集…" : status?.phase === "error" ? "无法播放此视频"
    : ended ? "播放结束" : !ready ? "正在读取影片…" : "");
  const trackList = panel && panel !== "episodes" ? options?.[panel] : undefined;
  const selectedTrack = trackList?.items.find(track => track.id === trackList.selected);

  return <section className={`nas-player${chromeHidden ? " chrome-hidden" : ""}`} tabIndex={-1} ref={root} aria-label="视频播放"
    onKeyDown={keyDown}
    onKeyUp={keyUp}
    onMouseMove={() => {
      const now = performance.now();
      if (now - lastMouseMove.current > 200) {
        lastMouseMove.current = now;
        revealChrome();
      }
    }}
    onPointerDown={revealChrome}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) commitSeek("hold"); }}
    onMouseUp={event => { if (event.button === 3) back(); }}>
    {osd && <div className="nas-player-osd" role="status">{osd}</div>}
    <header className="nas-player-header">
      <div className="nas-player-header-left">
        <button type="button" className="tv-btn" onClick={e => { blurButton(e); close(); }}><ArrowLeft size={18} /> 返回</button>
        <h2>{selection.item.title}</h2>
        {statusText && <span role={error || status?.phase === "error" ? "alert" : "status"}>{statusText}</span>}
      </div>
      <div className="nas-player-header-right">
        {currentRate !== 1 && <span>{currentRate}x</span>}
        {finishTime && <span>预计 {finishTime} 结束 · 剩余 {remainingMin} 分钟</span>}
      </div>
    </header>
    <div className="nas-player-surface nas-player-stage" ref={surface} />
    <footer className="nas-player-controls">
      {panel && <div className="nas-player-panel" ref={panelElement} role="group" aria-label={menuLabel[panel]}>
        <strong>{menuLabel[panel]}</strong>
        {panel === "episodes" && seasons.length > 1 && <div className="nas-player-seasons" role="group" aria-label="剧集季数">
          {seasons.map(([number]) => <button type="button" key={number ?? "ungrouped"} className="tv-btn"
            data-player-season="" aria-pressed={number === visibleSeason?.[0]}
            onClick={() => setSelectedSeason(number)}>{seasonLabel(number)}</button>)}
        </div>}
        <div className="nas-player-panel-list">
          {panel === "episodes" ? visibleSeason?.[1].map(episode => {
            const current = episode.id === selection.item.id;
            const title = episode.episode_title || episode.title;
            const number = episode.episode_number == null ? null : `第 ${episode.episode_number} 集`;
            return <button type="button" key={episode.id} className="tv-btn" data-player-row="" aria-current={current ? "true" : undefined}
              aria-disabled={switching || undefined}
              onClick={() => { if (!closing.current) { if (current) closePanel(); else void switchEpisode(episode, false); } }}>
              <span>{number && number !== title ? `${number} · ${title}` : title}</span>
              {current && <small>{ended ? "当前集" : "正在播放"}</small>}
            </button>;
          }) : trackList?.items.map(track => (
            <button type="button" key={track.id} className="tv-btn" data-player-row="" aria-current={track.id === trackList.selected ? "true" : undefined}
              onClick={() => void chooseTrack(panel, track)}>
              <span>{track.name}</span>
              <small>{trackLanguage(track)}{track.id === trackList.selected && <Check size={16} aria-label="已选" />}</small>
            </button>
          ))}
          {panel === "episodes" && seasons.length <= 1 && (visibleSeason?.[1].length ?? 0) <= 1 && <span role="status">{episodeError ? "暂时无法读取其他剧集"
            : episodeList || !sourceKind ? "暂无其他可播放剧集" : "正在读取剧集…"}</span>}
          {panel !== "episodes" && !trackList?.items.length && <span role="status">{options ? `暂无可选${menuLabel[panel]}` : "正在读取轨道…"}</span>}
          {panel !== "episodes" && selectedTrack && <button type="button" className="tv-btn" data-player-row=""
            onClick={() => void chooseTrack(panel, selectedTrack, true)}>将当前选择设为全局默认</button>}
          <button type="button" className="tv-btn" data-player-row="" onClick={closePanel}>关闭 (B / Esc)</button>
        </div>
      </div>}
      {autoAdvancing && countdown !== null && <div className="nas-player-next" role="status">
        <span>{countdown} 秒后自动播放下一集 · {nextEpisode?.episode_title || nextEpisode?.title}</span>
        <button type="button" className="tv-btn" onClick={e => { blurButton(e); cancelAutoplay(); }}>取消 (B / Esc)</button>
      </div>}
      <div className="nas-player-timeline">
        <span>{draft !== null ? "跳转至 " : ""}{timeLabel(position)}</span>
        <input type="range" aria-label="播放进度" min={0} max={duration || 1} step={0.1}
          disabled={!ready || !status?.seekable || !duration} value={Math.min(position, duration || 0)}
          onChange={event => changeDraft("slider", Number(event.target.value))}
          onPointerUp={() => commitSeek("slider")} onPointerCancel={clearDraft}
          onKeyUp={() => commitSeek("slider")} onBlur={() => commitSeek("slider")} />
        <span>{duration ? `${timeLabel(duration)}${remainingSec > 0 ? ` · -${timeLabel(remainingSec)}` : ""}` : "–:–"}</span>
      </div>
      <div className="nas-player-buttons">
        <div className="nas-player-btn-group">
          <button type="button" className="tv-btn" disabled={!ready || !status?.seekable} onClick={e => { blurButton(e); input("seek_back"); }}><Rewind size={17} /> 15s</button>
          {ended && nextEpisode ? <button type="button" className="tv-btn primary" onClick={e => { blurButton(e); playNext(); }}>
            <SkipForward size={18} /> 播放下一集 (A / Enter)
          </button> : <button type="button" className="tv-btn primary nas-player-play-btn" aria-label={status?.phase === "paused" ? "播放" : "暂停"} disabled={!ready} onClick={e => { blurButton(e); input("play_pause"); }}>
            {status?.phase === "paused" ? <Play size={20} /> : <Pause size={20} />}
          </button>}
          <button type="button" className="tv-btn" disabled={!ready || !status?.seekable} onClick={e => { blurButton(e); input("seek_forward"); }}>15s <FastForward size={17} /></button>
          {skip && <button type="button" className="tv-btn primary" onClick={e => { blurButton(e); skipSection(); }}>
            <SkipForward size={18} /> {skip.kind === "intro" ? "跳过片头" : "跳过片尾"} (RT / S)
          </button>}
        </div>
        <div className="nas-player-btn-group">
          <button type="button" className="tv-btn" disabled={!ready} onClick={e => { blurButton(e); void cycleRate(); }}><Gauge size={16} /> {currentRate}x (R)</button>
          <button type="button" className="tv-btn" disabled={!ready} aria-expanded={panel === "subtitles"} onClick={e => { blurButton(e); input("subtitles"); }}><Subtitles size={16} /> 字幕 (X)</button>
          <button type="button" className="tv-btn" disabled={!ready} aria-expanded={panel === "audio"} onClick={e => { blurButton(e); input("audio"); }}><AudioLines size={16} /> 音轨 (Y)</button>
          {isSeriesEpisode && <button type="button" className="tv-btn" disabled={switching || (!ready && !ended)} aria-expanded={panel === "episodes"}
            onClick={e => { blurButton(e); input("episodes"); }}><ListVideo size={16} /> 选集 (LT / C)</button>}
          {isSeriesEpisode && <button type="button" className="tv-btn" aria-pressed={autoplay}
            onClick={e => { blurButton(e); toggleAutoplay(); }}>自动连播 {autoplay ? "开" : "关"} (L3 / L)</button>}
        </div>
      </div>
    </footer>
  </section>;
}
