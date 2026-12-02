import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import type { AppConfig } from "./types";
import { SettingsView, type SettingsDevices } from "./views/SettingsView";
import "./styles/tv.css";

const tokenKey = "bigscreen-mobile-session";
const scannedToken = location.hash.slice(1);
let token = scannedToken;
try {
  if (scannedToken) sessionStorage.setItem(tokenKey, scannedToken);
  else token = sessionStorage.getItem(tokenKey) ?? "";
} catch {
  // The scanned link still works in browsers with storage disabled.
}
if (scannedToken) history.replaceState(null, "", location.pathname);

interface MobileSettings extends SettingsDevices {
  config: AppConfig;
}

const expiredMessage = "扫码会话已失效，请回到电脑重新扫码。";

async function requestSettings(body?: { previous: AppConfig; config: AppConfig }) {
  return fetch("/api/settings", {
    method: body ? "PUT" : "GET",
    headers: { Authorization: `Bearer ${token}`, ...(body && { "Content-Type": "application/json" }) },
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(10000),
  });
}

function MobileSettingsPage() {
  const [devices, setDevices] = useState<SettingsDevices | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [busy, setBusy] = useState(false);
  const [expired, setExpired] = useState(!token);
  const [problem, setProblem] = useState("");
  const [message, setMessage] = useState("");
  const [attempt, setAttempt] = useState(0);

  async function load() {
    const response = await requestSettings();
    if (response.status === 401) {
      setExpired(true);
      return;
    }
    if (!response.ok) throw new Error("无法读取设置，请重试。");
    const { config, ...devices }: MobileSettings = await response.json();
    setConfig(config);
    setDevices(previous => JSON.stringify(previous) === JSON.stringify(devices) ? previous : devices);
  }

  useEffect(() => {
    if (!token) return;
    setProblem("");
    load().catch(() => setProblem("无法连接电脑，请确认二维码仍显示且手机和电脑在同一局域网。"));
  }, [attempt]);

  useEffect(() => {
    document.documentElement.dataset.theme = config?.theme ?? "default";
  }, [config?.theme]);

  useEffect(() => {
    if (!message) return;
    const timer = window.setTimeout(() => setMessage(""), 3500);
    return () => window.clearTimeout(timer);
  }, [message]);

  const saveConfig = async (next: AppConfig) => {
    if (!config) return;
    setBusy(true);
    setProblem("");
    setMessage("");
    try {
      const response = await requestSettings({ previous: config, config: next });
      if (response.status === 401) {
        setExpired(true);
        throw new Error(expiredMessage);
      }
      if (response.status === 409) {
        await load();
        throw new Error("设置已在另一台设备上修改。已刷新，请重试。");
      }
      if (!response.ok) throw new Error("保存失败，请重试。");
      setConfig(await response.json());
      setMessage("已同步到电脑");
      if (JSON.stringify(next.tools) !== JSON.stringify(config.tools)) {
        void load().catch(() => {});
      }
    } catch (error) {
      const message = error instanceof Error && error.name === "Error"
        ? error.message
        : "无法连接电脑，请确认二维码仍显示，然后重试。";
      setProblem(message);
      throw message;
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className="mobile-settings-shell">
      {expired || !devices || !config ? (
        <section className="settings-view">
          <h2>系统设置</h2>
          <div className="tv-panel">
            <p role={expired || problem ? "alert" : "status"}>{expired ? expiredMessage : problem || "正在读取电脑设置…"}</p>
            {!expired && problem && <button className="tv-btn" onClick={() => setAttempt(n => n + 1)}>重试</button>}
          </div>
        </section>
      ) : (
        <>
          <fieldset disabled={busy}>
            <SettingsView mobileDevices={devices} config={config} focusIndex={-1} onFocus={() => {}}
              onSaveConfig={saveConfig} onNotify={message => { if (!problem) setMessage(message); }} />
          </fieldset>
          {(problem || message) && <div className="mobile-settings-message" role={problem ? "alert" : "status"}>{problem || message}</div>}
        </>
      )}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<MobileSettingsPage />);
