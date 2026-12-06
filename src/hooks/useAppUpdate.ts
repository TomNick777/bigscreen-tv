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
  const updateRef = useRef<Update | null>(null);

  const replaceUpdate = useCallback((next: Update | null) => {
    const previous = updateRef.current;
    updateRef.current = next;
    setUpdate(next);
    if (previous && previous !== next) {
      void previous.close().catch(() => {});
    }
  }, []);

  const install = useCallback(async (available: Update) => {
    let total = 0;
    let downloaded = 0;
    setProgress("正在下载更新…");
    await available.downloadAndInstall((event) => {
      if (event.event === "Started") total = event.data.contentLength ?? 0;
      if (event.event === "Progress") {
        downloaded += event.data.chunkLength;
        if (total > 0) setProgress(`正在下载更新 ${Math.min(100, Math.floor((downloaded / total) * 100))}%`);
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
          await available?.close().catch(() => {});
          return;
        }
        replaceUpdate(available);
        if (available) {
          notify(`发现新版本 ${available.version}，可前往「设置 → 常规与配对」安装`);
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
    return () => {
      active = false;
      const pending = updateRef.current;
      updateRef.current = null;
      void pending?.close().catch(() => {});
    };
  }, [notify, replaceUpdate]);

  const run = async () => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    try {
      if (!updateRef.current) {
        const available = await check({ timeout: 15000 });
        replaceUpdate(available);
        notify(available ? `发现新版本 ${available.version}，再次点击即可安装` : "当前已是最新版本");
        return;
      }

      await install(updateRef.current);
    } catch (error) {
      notify(`更新失败：${String(error)}`);
    } finally {
      running.current = false;
      setBusy(false);
      setProgress("");
    }
  };

  const label = progress || (busy ? "正在检查更新…" : update ? `安装版本 ${update.version}` : "检查更新");
  return { enabled, busy, label, availableVersion: update?.version ?? null, run };
}
