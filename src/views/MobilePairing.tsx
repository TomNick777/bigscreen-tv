import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Smartphone } from "lucide-react";
import { QRCodeCanvas } from "qrcode.react";
import { api, isTauriEnv } from "../api/tauri";

interface Props {
  index: number;
  focused: boolean;
  onFocus: (index: number) => void;
  remote: ReturnType<typeof useMobileRemote>;
}

export function useMobileRemote() {
  const [pairing, setPairing] = useState<Awaited<ReturnType<typeof api.startMobileRemote>> | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!starting) return;
    let active = true;
    api.startMobileRemote().then(session => {
      if (active) setPairing(session);
      else void api.stopMobileRemote(session.url).catch(console.error);
    }).catch(err => {
      if (active) setError(String(err));
    }).finally(() => {
      if (active) setStarting(false);
    });
    return () => { active = false; };
  }, [starting]);

  useEffect(() => {
    if (!pairing) return;
    const { expiresAt, url } = pairing;
    const timer = window.setTimeout(() => {
      setPairing(null);
      setError("二维码已过期，请重新显示。");
    }, Math.max(0, expiresAt - Date.now()));
    return () => {
      window.clearTimeout(timer);
      void api.stopMobileRemote(url).catch(console.error);
    };
  }, [pairing]);

  useEffect(() => {
    if (!isTauriEnv()) return;
    const sub = listen("mobile-remote:stopped", () => {
      setPairing(null);
    });
    return () => {
      void sub.then((unlisten) => unlisten());
    };
  }, []);

  return {
    pairing,
    starting,
    error,
    toggle: () => {
      setError("");
      if (pairing) setPairing(null);
      else setStarting(true);
    },
  };
}

function formatRemaining(ms: number) {
  const secs = Math.max(0, Math.ceil(ms / 1000));
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function MobilePairing({ index, focused, onFocus, remote }: Props) {
  const { pairing, starting, error, toggle } = remote;
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!pairing) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [pairing]);

  return (
    <section className="tv-panel mobile-pairing" aria-labelledby="mobile-pairing-title">
      <div>
        <h3 id="mobile-pairing-title"><Smartphone size={21} aria-hidden="true" /> 手机遥控</h3>
        <p>手机和电脑连接同一个局域网。扫码后可浏览、搜索影视、控制 B 站与内置播放。</p>
        {pairing && (
          <p>
            遥控会话进行中（剩余 {formatRemaining(pairing.expiresAt - now)}），切换页面后仍可使用。
          </p>
        )}
        {error && <p role="alert">{error}</p>}
        <button
          type="button"
          data-tv-idx={index}
          className={`tv-btn ${focused ? "focused" : ""}`}
          onMouseEnter={() => onFocus(index)}
          disabled={starting || !isTauriEnv()}
          onClick={toggle}
        >
          {starting ? "正在生成…" : pairing ? "结束遥控" : "显示遥控二维码"}
        </button>
      </div>
      {pairing && <QRCodeCanvas value={pairing.url} size={192} marginSize={4} level="M" title="手机遥控二维码" />}
    </section>
  );
}
