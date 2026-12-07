import { useEffect, useState, type FormEvent } from "react";
import { QRCodeSVG } from "qrcode.react";
import { api } from "../api/tauri";
import type { TailscaleStatus } from "../types";

const moonlightStore = "https://apps.apple.com/app/moonlight-game-streaming/id1000551566";

interface IphoneStreamingProps {
  hostReady: boolean;
  tailscale: TailscaleStatus;
  pinIndex: number;
  submitIndex: number;
  focusIndex: number;
  onFocus: (index: number) => void;
}

export function IphoneStreaming({
  hostReady, tailscale, pinIndex, submitIndex, focusIndex, onFocus,
}: IphoneStreamingProps) {
  const [lanAddress, setLanAddress] = useState<string>();
  const [pin, setPin] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [feedback, setFeedback] = useState<{ text: string; error?: boolean }>();
  const tailscaleAddress = tailscale.state === "connected" ? tailscale.ip : undefined;
  const cellularAddress = tailscale.state === "connected" && tailscale.ipv6 ? `[${tailscale.ipv6}]` : undefined;

  useEffect(() => {
    let active = true;
    void api.getLocalPeerInfo().then(info => {
      if (active) setLanAddress(info?.ip ?? undefined);
    }).catch(() => {});
    return () => { active = false; };
  }, []);

  const submit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!hostReady || pin.length !== 4 || submitting) return;
    setSubmitting(true);
    setFeedback(undefined);
    try {
      await api.submitManualStreamingPin(pin);
      setPin("");
      setFeedback({ text: "已提交 PIN。iPhone 上配对成功后，选择桌面或游戏即可开播。" });
    } catch (error) {
      setFeedback({ text: String(error), error: true });
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <section id="iphone-streaming" className="tv-panel stream-iphone-panel" aria-label="配对 iPhone">
      <div className="stream-iphone-guide">
        <p>在 iPhone 的 Moonlight 中添加主机。使用 Tailscale 地址时，手机和电脑需连接同一 Tailscale 网络。</p>
        <dl className="stream-iphone-addresses">
          {cellularAddress && <div><dt>蜂窝网络</dt><dd>{cellularAddress}</dd></div>}
          {!cellularAddress && <div><dt>Tailscale</dt><dd>{tailscaleAddress ?? "先在本机开启跨网串流"}</dd></div>}
          {lanAddress && <div><dt>同一 Wi-Fi</dt><dd>{lanAddress}</dd></div>}
        </dl>
        <p>如果 Moonlight 提示只能添加局域网电脑，先在同一 Wi-Fi 配对，再添加上面的跨网地址。</p>
        {cellularAddress && <p>首次开启跨网串流时，如果主机已经启动，请重启一次本机串流。</p>}
        <form className="stream-iphone-form" onSubmit={submit}>
          <label htmlFor="iphone-streaming-pin">Moonlight 显示的四位 PIN</label>
          <div className="tv-page-actions">
            <input
              id="iphone-streaming-pin"
              data-tv-idx={pinIndex}
              className={`tv-input${focusIndex === pinIndex ? " focused" : ""}`}
              inputMode="numeric"
              autoComplete="off"
              maxLength={4}
              value={pin}
              disabled={!hostReady || submitting}
              onFocus={() => onFocus(pinIndex)}
              onChange={e => {
                setPin(e.target.value.replace(/\D/g, ""));
                setFeedback(undefined);
              }}
            />
            <button
              type="submit"
              data-tv-idx={submitIndex}
              className={`tv-btn primary${focusIndex === submitIndex ? " focused" : ""}`}
              disabled={!hostReady || submitting || pin.length !== 4}
              onFocus={() => onFocus(submitIndex)}
              onMouseEnter={() => onFocus(submitIndex)}
            >
              {submitting ? "正在提交…" : "确认配对"}
            </button>
          </div>
          {!hostReady && <p>先在上方启动本机串流，再输入 PIN。</p>}
          {feedback && <p role={feedback.error ? "alert" : "status"}>{feedback.text}</p>}
        </form>
      </div>
      <figure className="stream-iphone-download">
        <QRCodeSVG value={moonlightStore} size={116} marginSize={2} aria-label="Moonlight App Store 二维码" />
        <figcaption>扫码安装 Moonlight</figcaption>
      </figure>
    </section>
  );
}
