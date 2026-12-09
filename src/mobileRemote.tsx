import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import {
  ArrowLeft, ChevronDown, ChevronLeft, ChevronRight, ChevronUp,
  Film, Gamepad2, Home, Play, Search, Tv, Volume1, Volume2, Wifi,
} from "lucide-react";
import type { RemoteNavigation } from "./types";
import "./styles/tv.css";

const tokenKey = "bigscreen-remote-session";
const scannedToken = location.hash.slice(1);
let token = scannedToken;
try {
  if (scannedToken) sessionStorage.setItem(tokenKey, scannedToken);
  else token = sessionStorage.getItem(tokenKey) ?? "";
} catch {
  // The scanned link also works with storage disabled.
}
if (scannedToken) history.replaceState(null, "", location.pathname);

type Command =
  | RemoteNavigation
  | { action: "video" | "play_pause" | "volume_down" | "volume_up" };

const expiredMessage = "遥控会话已结束，请在电视上重新扫码。";
const MAX_QUEUE_LENGTH = 8;

async function request(command?: Command) {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), 5000);
  try {
    return await fetch("/api/remote", {
      method: command ? "POST" : "GET",
      headers: {
        Authorization: `Bearer ${token}`,
        ...(command && { "Content-Type": "application/json" }),
      },
      body: command && JSON.stringify(command),
      cache: "no-store",
      signal: controller.signal,
    });
  } finally {
    window.clearTimeout(timer);
  }
}

function haptic() {
  try {
    navigator.vibrate?.(10);
  } catch {
    // Vibration API is optional.
  }
}

function RemotePage() {
  const [connection, setConnection] = useState<"checking" | "ready" | "offline" | "expired">(
    token ? "checking" : "expired"
  );
  const [problem, setProblem] = useState("");
  const [query, setQuery] = useState("");
  const [sent, setSent] = useState(false);
  const queueRef = useRef<Command[]>([]);
  const drainingRef = useRef(false);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const connect = useCallback(async () => {
    setConnection("checking");
    setProblem("");
    queueRef.current = [];
    try {
      const response = await request();
      setConnection(response.ok ? "ready" : response.status === 401 ? "expired" : "offline");
    } catch {
      setConnection("offline");
    }
  }, []);

  useEffect(() => {
    if (token) void connect();
  }, [connect]);

  const drain = useCallback(async () => {
    if (drainingRef.current) return;
    drainingRef.current = true;
    try {
      while (queueRef.current.length > 0) {
        const command = queueRef.current.shift()!;
        try {
          const response = await request(command);
          if (response.status === 401) {
            queueRef.current = [];
            setConnection("expired");
            return;
          }
          if (!response.ok) {
            queueRef.current = [];
            setProblem((await response.text()) || "电视暂时无法执行操作。");
            return;
          }
          setProblem("");
          if (command.action === "search") setSent(true);
        } catch {
          queueRef.current = [];
          setConnection("offline");
          return;
        }
      }
    } finally {
      drainingRef.current = false;
    }
  }, []);

  function send(command: Command) {
    if (connection !== "ready") return;
    haptic();
    setSent(false);
    if (command.action === "search") {
      queueRef.current = queueRef.current.filter((item) => item.action !== "search");
    } else if (queueRef.current.length >= MAX_QUEUE_LENGTH) {
      queueRef.current.shift();
    }
    queueRef.current.push(command);
    void drain();
  }

  function search(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = query.trim();
    if (!trimmed) return;
    searchInputRef.current?.blur();
    send({ action: "search", query: trimmed });
  }

  return (
    <main className="mobile-remote-shell">
      <header>
        <span className="mobile-remote-brand">BigScreen TV</span>
        <h1>手机遥控</h1>
      </header>
      {connection !== "ready" ? (
        <section className="tv-panel">
          <p role="status">
            {connection === "expired"
              ? expiredMessage
              : connection === "checking"
                ? "正在连接电视…"
                : "无法连接电视。请确认遥控会话仍开启，手机和电脑处于同一局域网。"}
          </p>
          {connection === "offline" && (
            <button type="button" className="tv-btn" onClick={() => void connect()}>
              重新连接
            </button>
          )}
        </section>
      ) : (
        <>
          <nav className="mobile-remote-tabs" aria-label="电视页面">
            {([
              ["home", "首页", Home],
              ["games", "游戏", Gamepad2],
              ["streaming", "串流", Wifi],
              ["media", "影视", Film],
              ["video", "视频", Tv],
            ] as const).map(([action, label, Icon]) => (
              <button key={action} type="button" className="tv-btn" onClick={() => send({ action })}>
                <Icon aria-hidden="true" />{label}
              </button>
            ))}
          </nav>
          <div className="tv-panel mobile-remote-controls">
            <div className="mobile-remote-pad" role="group" aria-label="方向键">
              {([
                ["up", "上", <ChevronUp aria-hidden="true" />],
                ["left", "左", <ChevronLeft aria-hidden="true" />],
                ["confirm", undefined, "确定"],
                ["right", "右", <ChevronRight aria-hidden="true" />],
                ["down", "下", <ChevronDown aria-hidden="true" />],
              ] as const).map(([action, ariaLabel, content]) => (
                <button
                  key={action}
                  type="button"
                  className={action === "confirm" ? "tv-btn primary" : "tv-btn"}
                  data-direction={action}
                  aria-label={ariaLabel}
                  onClick={() => send({ action })}
                >
                  {content}
                </button>
              ))}
            </div>
            <div className="mobile-remote-actions">
              {([
                ["back", "返回", ArrowLeft],
                ["play_pause", "播放 / 暂停", Play],
                ["volume_down", "音量 −", Volume1],
                ["volume_up", "音量 +", Volume2],
              ] as const).map(([action, label, Icon]) => (
                <button key={action} type="button" className="tv-btn" onClick={() => send({ action })}>
                  <Icon aria-hidden="true" />{label}
                </button>
              ))}
            </div>
          </div>
          <form className="mobile-remote-search" onSubmit={search}>
            <input
              ref={searchInputRef}
              className="tv-input"
              type="search"
              aria-label="片名"
              placeholder="输入片名，在电视上查看结果"
              enterKeyHint="search"
              value={query}
              maxLength={120}
              onChange={(event) => {
                setQuery(event.target.value);
                setSent(false);
              }}
            />
            <button type="submit" className="tv-btn" disabled={!query.trim()}>
              <Search aria-hidden="true" />搜索
            </button>
          </form>
          <p className="mobile-remote-feedback" role="status">
            {problem || (sent ? "已发送片名，请在电视上查看。" : "提示：在电视设置页扫码后，可先点击上方页面按钮切换页面。")}
          </p>
        </>
      )}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<RemotePage />);
