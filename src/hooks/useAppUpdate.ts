import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { isTauriEnv } from "../api/tauri";

export function useAppUpdate(notify: (message: string) => void) {
  const [enabled, setEnabled] = useState(false);
  const [update, setUpdate] = useState<Update | null>(null);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState("");
  const running = useRef(false);

  const install = useCallback(async (available: Update) => {
    let total = 0;
    let downloaded = 0;
    setProgress("正在下载更新…");
    await available.downloadAndInstall((event) => {
      if (event.event === "Started") total = event.data.contentLength ?? 0;
      if (event.event === "Progress") {
        downloaded += event.data.chunkLength;
        if (total > 0) setProgress(`正在下载更新 ${Math.min(100, Math.floor(downloaded / total * 100))}%`);
      }
      if (event.event === "Finished") setProgress("正在安装更新…");
    });
  }, []);

  useEffect(() => {
    if (!isTauriEnv()) return;
    let active = true;
    void (async () => {
      try {
        if (!(await invoke<boolean>("update_channel_configured")) || !active) return;
        setEnabled(true);
        running.current = true;
        setBusy(true);
        const available = await check({ timeout: 15000 });
        if (!active) {
          await available?.close();
          return;
        }
        setUpdate(available);
        if (available) {
          notify(`正在更新到 ${available.version}`);
          try {
            await install(available);
          } catch (error) {
            notify(`自动更新失败，可在设置中重试：${String(error)}`);
          }
        }
      } catch (error) {
        console.warn("Startup update check failed", error);
      } finally {
        if (active) {
          running.current = false;
          setBusy(false);
          setProgress("");
        }
      }
    })();
    return () => { active = false; };
  }, [install, notify]);

  const run = async () => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    try {
      if (!update) {
        const available = await check({ timeout: 15000 });
        setUpdate(available);
        notify(available ? `发现新版本 ${available.version}` : "当前已是最新版本");
        return;
      }

      await install(update);
    } catch (error) {
      notify(`更新失败：${String(error)}`);
    } finally {
      running.current = false;
      setBusy(false);
      setProgress("");
    }
  };

  const label = progress || (busy ? "正在检查更新…" : update ? `安装版本 ${update.version}` : "检查更新");
  return { enabled, busy, label, run };
}
