import { useEffect, useState } from "react";
import { Smartphone } from "lucide-react";
import { QRCodeCanvas } from "qrcode.react";
import { api, isTauriEnv } from "../api/tauri";

interface Props {
  index: number;
  focused: boolean;
  onFocus: (index: number) => void;
}

export function MobilePairing({ index, focused, onFocus }: Props) {
  const [pairing, setPairing] = useState<Awaited<ReturnType<typeof api.startMobileSettings>> | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!starting) return;
    let active = true;
    api.startMobileSettings().then(session => {
      if (active) setPairing(session);
      else void api.stopMobileSettings(session.url).catch(console.error);
    }).catch(error => {
      if (active) setError(String(error));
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
      void api.stopMobileSettings(url).catch(console.error);
    };
  }, [pairing]);

  return (
    <section className="tv-panel mobile-pairing" aria-labelledby="mobile-pairing-title">
      <div>
        <h3 id="mobile-pairing-title"><Smartphone size={21} aria-hidden="true" /> 手机扫码设置</h3>
        <p>让手机和电脑连接同一个局域网，用手机相机扫码后在浏览器中修改设置。</p>
        {pairing && <p>二维码有效期为 15 分钟。离开设置页或关闭二维码会结束会话。</p>}
        {error && <p role="alert">{error}</p>}
        <button
          type="button"
          data-tv-idx={index}
          className={`tv-btn ${focused ? "focused" : ""}`}
          onMouseEnter={() => onFocus(index)}
          disabled={starting || !isTauriEnv()}
          onClick={() => {
            setError("");
            if (pairing) setPairing(null);
            else setStarting(true);
          }}
        >
          {starting ? "正在生成…" : pairing ? "关闭二维码" : "显示二维码"}
        </button>
      </div>
      {pairing && <QRCodeCanvas value={pairing.url} size={192} marginSize={4} level="M" title="手机设置二维码" />}
    </section>
  );
}
