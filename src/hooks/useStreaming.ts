import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, isTauriEnv } from "../api/tauri";
import type { PeerView, StreamingHost, StreamStatusEvent, TrustResultEvent } from "../types";
import { recordActivity, streamKey } from "../utils/activity";

export type StreamTarget =
  | { kind: "peer"; peer: PeerView }
  | { kind: "compatible"; host: StreamingHost };

interface RecentStream {
  kind: StreamTarget["kind"];
  id: string;
  app: string;
}

const recentKey = "big.streaming.recent";
const wait = (ms: number) => new Promise<void>(resolve => window.setTimeout(resolve, ms));

function readRecent(): RecentStream | null {
  try {
    const recent = JSON.parse(localStorage.getItem(recentKey) ?? "null");
    return recent && (recent.kind === "peer" || recent.kind === "compatible")
      && typeof recent.id === "string" && typeof recent.app === "string" ? recent : null;
  } catch {
    return null;
  }
}

function compatibleHost(host: { name: string; ip: string }): StreamingHost {
  return { id: `lan:${host.ip}`, name: host.name, ip: host.ip, mac: "", moonlight_host: host.ip, apps: [] };
}

export function useStreaming(saveHost: (host: StreamingHost) => Promise<void>) {
  const [peers, setPeers] = useState<PeerView[]>([]);
  const [discovered, setDiscovered] = useState<StreamingHost[]>([]);
  const [recent, setRecent] = useState(readRecent);
  const [status, setStatus] = useState<{
    message: string; pending: boolean; cancelable?: boolean; retry?: () => void;
  } | null>(null);
  const active = useRef<AbortController | null>(null);
  const launching = useRef(false);
  const refreshPeers = useCallback(async () => {
    const list = await api.listPeers();
    setPeers(list);
    return list;
  }, []);

  const discover = useCallback(async () => {
    const hosts = await api.discoverStreamingHosts();
    setDiscovered(hosts.map(compatibleHost));
  }, []);

  useEffect(() => {
    if (!isTauriEnv()) return;
    void refreshPeers().catch(() => {});
    void discover().catch(() => {});
    const refresh = window.setInterval(() => { void discover().catch(() => {}); }, 20_000);
    const updated = listen("peer:updated", () => { void refreshPeers().catch(() => {}); });
    const stream = listen<StreamStatusEvent>("stream:status", ({ payload }) => {
      if (launching.current && (payload.stage === "launching" || payload.stage === "window_ready")) {
        setStatus({ message: payload.message, pending: true });
      }
    });
    return () => {
      window.clearInterval(refresh);
      void updated.then(unlisten => unlisten());
      void stream.then(unlisten => unlisten());
    };
  }, [discover, refreshPeers]);

  async function waitForApproval(peer: PeerView, signal: AbortSignal) {
    const results = new Map<string, TrustResultEvent>();
    const unlisten = await listen<TrustResultEvent>("peer:trust-result", ({ payload }) => {
      results.set(payload.request_id, payload);
    });
    try {
      signal.throwIfAborted();
      const requestId = await api.requestPeerTrust(peer, true);
      const deadline = Date.now() + 125_000;
      while (Date.now() < deadline) {
        signal.throwIfAborted();
        const result = results.get(requestId);
        if (result) {
          if (!result.accepted) throw new Error(result.message);
          return;
        }
        await wait(300);
      }
      throw new Error(`等待 ${peer.device_name} 确认超时`);
    } finally {
      unlisten();
    }
  }

  async function waitForPeer(peerId: string, signal: AbortSignal) {
    const deadline = Date.now() + 45_000;
    while (Date.now() < deadline) {
      signal.throwIfAborted();
      const peer = (await refreshPeers()).find(item => item.node_id === peerId);
      if (peer?.online) return peer;
      await wait(1000);
    }
    throw new Error("未等到主机上线。请确认电脑已启动并连接局域网。");
  }

  async function start(target: StreamTarget, app = "Desktop", pairManually = false) {
    if (active.current) return;
    if (!isTauriEnv()) return;
    const operation = new AbortController();
    const { signal } = operation;
    active.current = operation;
    const name = target.kind === "peer" ? target.peer.device_name : target.host.name;
    const displayApp = app === "Desktop" ? "桌面" : app;
    const progress = (message: string, cancelable = false) => {
      setStatus({ message, pending: true, cancelable });
    };
    let allowPairing = pairManually;
    progress(`正在连接 ${name} · ${displayApp}…`, true);
    try {
      let launch: () => Promise<boolean>;
      let id: string;
      let isOnline: () => Promise<boolean>;
      if (target.kind === "peer") {
        let peer = (await refreshPeers()).find(item => item.node_id === target.peer.node_id);
        if (!peer) throw new Error("设备未找到。请确认它已打开 BigScreen TV。");
        if (!peer.online) {
          if (!peer.trusted || !peer.mac) throw new Error("设备离线。请先打开游戏电脑。");
          progress(`正在唤醒 ${name}…`, true);
          await api.wakeOnLan(peer.mac);
          peer = await waitForPeer(peer.node_id, signal);
        }
        signal.throwIfAborted();
        if (!peer.stream_authorized) {
          progress(`等待 ${name} 确认串流请求…`, true);
          await waitForApproval(peer, signal);
        }
        id = peer.node_id;
        launch = () => api.connectPeerStream(id, app);
        isOnline = async () => {
          const current = (await refreshPeers()).find(item => item.node_id === id);
          return Boolean(current?.online && await api.checkHostOnline(current.ip));
        };
      } else {
        const { host } = target;
        const address = host.moonlight_host || host.ip;
        let apps: string[];
        try {
          apps = await api.fetchMoonlightApps(address);
        } catch (error) {
          signal.throwIfAborted();
          allowPairing = true;
          if (!pairManually && !/has not been paired|尚未配对|未配对|没有配对/i.test(String(error))) {
            throw new Error(`无法读取 ${name} 的应用。请确认主机在线，或在 Moonlight 中完成配对。`);
          }
          progress(`请在主机上输入 Moonlight 显示的配对码。`);
          apps = await api.openMoonlightPairing(address);
        }
        signal.throwIfAborted();
        await saveHost({ ...host, apps });
        id = host.id;
        launch = () => api.launchMoonlightStream(address, app);
        isOnline = () => api.checkHostOnline(host.ip);
      }

      signal.throwIfAborted();
      progress(`正在启动 ${name} · ${displayApp}…`);
      launching.current = true;
      let connected: boolean;
      try {
        connected = await launch();
      } catch (error) {
        if (await isOnline()) throw error;
        progress(`与 ${name} 的连接中断，正在等待主机恢复…`, true);
        const deadline = Date.now() + 15_000;
        while (!(await isOnline())) {
          if (Date.now() >= deadline) throw new Error(`${name} 仍离线。主机恢复后可重试。`);
          await wait(1000);
          signal.throwIfAborted();
        }
        signal.throwIfAborted();
        progress(`正在重新连接 ${name} · ${displayApp}…`);
        connected = await launch();
      }
      if (connected) {
        const next = { kind: target.kind, id, app };
        try { localStorage.setItem(recentKey, JSON.stringify(next)); } catch { /* Session state still works. */ }
        setRecent(next);
        recordActivity(streamKey(id, app));
      }
      setStatus(null);
    } catch (error) {
      if (!signal.aborted) {
        setStatus({
          message: String(error).replace(/^Error: /, ""),
          pending: false,
          retry: () => { void start(target, app, allowPairing); },
        });
      }
    } finally {
      launching.current = false;
      active.current = null;
    }
  }

  function cancel() {
    active.current?.abort();
    setStatus(null);
  }

  return { peers, discovered, recent, status, start, cancel, discover, refreshPeers };
}
