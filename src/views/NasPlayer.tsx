import { ArrowLeft, AudioLines, Pause, Play, Rewind, FastForward, Subtitles } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { api, isTauriEnv } from "../api/tauri";
import type { MediaPlayerAction, MediaPlayerStatus, PlaybackSelection, VideoBounds } from "../types";
import { mediaKey, recordActivity } from "../utils/activity";

interface Props {
  selection: PlaybackSelection;
  onNotify: (message: string) => void;
}

type PlayerInput = "pause" | "seek_back" | "seek_forward" | "jump_back" | "jump_forward" | "subtitles" | "audio" | "close";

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

export function NasPlayer({ selection, onNotify }: Props) {
  const root = useRef<HTMLElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const launch = useRef<Promise<void>>();
  const closing = useRef(false);
  const [status, setStatus] = useState<MediaPlayerStatus | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [draft, setDraft] = useState<number | null>(null);

  useEffect(() => {
    const viewport = surface.current;
    if (!viewport) return;
    root.current?.focus();
    let active = true;
    let timer: number | undefined;
    const resize = () => { void api.mediaPlayerResize(videoBounds(viewport)).catch(() => {}); };
    const observer = new ResizeObserver(resize);
    const poll = async () => {
      try {
        const result = await api.mediaPlayerStatus();
        if (active && result) setStatus(result);
      } catch (failure) {
        if (active) setError(String(failure));
      }
      if (active) timer = window.setTimeout(poll, 350);
    };
    launch.current ??= api.mediaPlayerOpen(selection, videoBounds(viewport));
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
  }, [selection]);

  const close = useCallback(() => {
    if (closing.current) return;
    closing.current = true;
    void api.mediaPlayerClose().catch(failure => {
      closing.current = false;
      onNotify(String(failure));
    });
  }, [onNotify]);

  const control = useCallback((action: MediaPlayerAction, value?: number) => {
    if (closing.current) return;
    void api.mediaPlayerControl(action, value).then(label => {
      if (action === "subtitles") setNotice(label ? `字幕 · ${label}` : "暂无可切换的字幕");
      if (action === "audio") setNotice(label ? `音轨 · ${label}` : "暂无可切换的音轨");
    }).catch(failure => setNotice(String(failure)));
  }, []);

  const input = useCallback((action: PlayerInput) => {
    switch (action) {
      case "close": close(); break;
      case "seek_back": control("seek_relative", -15); break;
      case "seek_forward": control("seek_relative", 15); break;
      case "jump_back": control("seek_relative", -60); break;
      case "jump_forward": control("seek_relative", 60); break;
      default: control(action);
    }
  }, [close, control]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    const subscription = listen<PlayerInput>("media:action", event => input(event.payload));
    return () => { void subscription.then(unlisten => unlisten()); };
  }, [input]);

  const keyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key === "Escape" || event.key === "Backspace") {
      event.preventDefault();
      close();
      return;
    }
    const target = event.target as HTMLElement;
    if (target instanceof HTMLInputElement || (target instanceof HTMLButtonElement && [" ", "Enter"].includes(event.key))) {
      return;
    }
    const actions: Record<string, PlayerInput> = {
      " ": "pause", Enter: "pause", ArrowLeft: "seek_back", ArrowRight: "seek_forward",
      x: "subtitles", y: "audio",
    };
    const action = actions[event.key] ?? actions[event.key.toLowerCase()];
    if (action) {
      event.preventDefault();
      input(action);
    } else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      event.preventDefault();
      const change = event.key === "ArrowUp" ? 0.05 : -0.05;
      void api.getMasterVolume().then(volume => api.setMasterVolume(Math.min(1, Math.max(0, volume + change)))).catch(() => {});
    } else if (event.key === "F1") {
      event.preventDefault();
      void api.toggleOverlay(true);
    }
  };

  const seek = () => {
    if (draft === null) return;
    control("seek", draft);
    setDraft(null);
  };
  const position = draft ?? status?.seconds ?? selection.item.resume_seconds;
  const duration = status?.duration ?? selection.item.duration_seconds ?? 0;
  const ready = status?.phase === "playing" || status?.phase === "paused";
  const message = error || (status?.phase === "error" ? "无法播放此视频"
    : status?.phase === "ended" ? "播放结束" : !ready ? "正在读取影片…" : notice);

  return <section className="nas-player" tabIndex={-1} ref={root} aria-label="视频播放"
    onKeyDown={keyDown} onMouseUp={event => { if (event.button === 3) close(); }}>
    <header className="nas-player-header">
      <button type="button" className="tv-btn" onClick={close}><ArrowLeft size={20} /> 退出播放</button>
      <h2>{selection.item.title}</h2>
      {message && <span role={error || status?.phase === "error" ? "alert" : "status"}>{message}</span>}
    </header>
    <div className="nas-player-surface" ref={surface} />
    <footer className="nas-player-controls">
      <div className="nas-player-timeline">
        <span>{timeLabel(position)}</span>
        <input type="range" aria-label="播放进度" min={0} max={duration || 1} step={0.1}
          disabled={!ready || !status?.seekable || !duration} value={Math.min(position, duration || 0)}
          onChange={event => setDraft(Number(event.target.value))} onPointerUp={seek} onPointerCancel={() => setDraft(null)}
          onKeyUp={seek} onBlur={seek} />
        <span>{duration ? timeLabel(duration) : "–:–"}</span>
      </div>
      <div className="nas-player-buttons">
        <button type="button" className="tv-btn" disabled={!ready} onClick={() => control("pause")}>
          {status?.phase === "paused" ? <><Play size={17} /> 播放</> : <><Pause size={17} /> 暂停</>}
        </button>
        <button type="button" className="tv-btn" disabled={!ready || !status?.seekable} onClick={() => input("seek_back")}><Rewind size={17} /> 后退 15 秒</button>
        <button type="button" className="tv-btn" disabled={!ready || !status?.seekable} onClick={() => input("seek_forward")}><FastForward size={17} /> 前进 15 秒</button>
        <button type="button" className="tv-btn" disabled={!ready} onClick={() => control("subtitles")}><Subtitles size={17} /> 字幕</button>
        <button type="button" className="tv-btn" disabled={!ready} onClick={() => control("audio")}><AudioLines size={17} /> 音轨</button>
      </div>
    </footer>
  </section>;
}
