import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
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

const phases = {
  discover: ["查找主机", "确认两台电脑处于同一局域网，并且主机已打开 BigScreen TV。"],
  wake: ["唤醒主机", "确认主机已开机，或已启用网络唤醒并连接局域网。"],
  approval: ["等待主机授权", "在主机上确认串流请求，然后重试。"],
  tools: ["检查 Moonlight", "在「设置 → 集成工具」里检测或安装 Moonlight。"],
  host_check: ["检查主机服务", "在主机上确认已开启「允许被串流」，并检查 Apollo 或 Sunshine 的运行状态。"],
  app_list: ["读取应用列表", "确认局域网连接和主机串流服务正常，也可在 Moonlight 中检查主机配对状态。"],
  pairing: ["Moonlight 配对", "确认主机串流服务正在运行。手动配对时，请在主机上提交 Moonlight 显示的 PIN。"],
  save_host: ["保存主机", "检查本机配置是否可写，然后重试。"],
  launching: ["启动 Moonlight", "检查 Moonlight 是否可以正常打开，并结束其他串流或配对窗口。"],
  waiting_video: ["等待串流窗口", "检查主机显示器和编码器状态，或调低串流分辨率和帧率后重试。"],
  window_ready: ["串流窗口已就绪", "检查 Moonlight 日志和主机网络连接。"],
  reconnect: ["等待主机恢复", "确认主机重新连接局域网，串流服务运行后再重试。"],
} satisfies Record<string, [string, string]>;

type Phase = keyof typeof phases;
function isPhase(value: string): value is Phase {
  return Object.prototype.hasOwnProperty.call(phases, value);
}

interface ConnectionAttempt {
  controller: AbortController;
  id: number;
  target: string;
  steps: Phase[];
}

export interface ConnectionStatus {
  target: string;
  steps: string[];
  phase: string;
  message: string;
  pending: boolean;
  cancelable?: boolean;
  hint?: string;
  retry?: () => void;
}

function lastPhase(attempt: ConnectionAttempt): Phase {
  return attempt.steps[attempt.steps.length - 1] ?? "discover";
}

function connectionStatus(attempt: ConnectionAttempt, message: string) {
  const current = lastPhase(attempt);
  return {
    target: attempt.target,
    steps: attempt.steps.map(step => phases[step][0]),
    phase: phases[current][0],
    message,
  };
}

const recentKey = "big.streaming.recent";
const peerAppsKey = "big.streaming.peerApps.v1";
const wait = (ms: number) => new Promise<void>(resolve => window.setTimeout(resolve, ms));

function readPeerAppsCache(): Record<string, string[]> {
  try {
    const raw = JSON.parse(localStorage.getItem(peerAppsKey) ?? "{}");
    if (!raw || typeof raw !== "object") return {};
    const result: Record<string, string[]> = {};
    for (const [key, val] of Object.entries(raw)) {
      if (Array.isArray(val) && val.every(item => typeof item === "string")) {
        result[key] = val;
      }
    }
    return result;
  } catch {
    return {};
  }
}

function persistPeerAppsCache(next: Record<string, string[]>) {
  try {
    localStorage.setItem(peerAppsKey, JSON.stringify(next));
  } catch {
    // Cache persistence is best-effort.
  }
}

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
  const [peerApps, setPeerApps] = useState<Record<string, string[]>>(readPeerAppsCache);
  const [recent, setRecent] = useState(readRecent);
  const [status, setStatus] = useState<ConnectionStatus | null>(null);
  const active = useRef<ConnectionAttempt | null>(null);
  const attemptId = useRef(0);
  const saveHostRef = useRef(saveHost);
  saveHostRef.current = saveHost;

  const setPeerAppsForNode = useCallback((nodeId: string, apps: string[]) => {
    setPeerApps(prev => {
      if (JSON.stringify(prev[nodeId]) === JSON.stringify(apps)) return prev;
      const next = { ...prev, [nodeId]: apps };
      persistPeerAppsCache(next);
      return next;
    });
  }, []);

  const progress = useCallback((attempt: ConnectionAttempt, phase: Phase, message: string, cancelable = true) => {
    if (attempt.controller.signal.aborted || active.current?.id !== attempt.id) return;
    if (attempt.steps[attempt.steps.length - 1] !== phase) attempt.steps.push(phase);
    setStatus({ ...connectionStatus(attempt, message), pending: true, cancelable });
  }, []);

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
    const refresh = window.setInterval(() => {
      if (!document.hidden) void discover().catch(() => {});
    }, 60_000);
    const updated = listen("peer:updated", () => { void refreshPeers().catch(() => {}); });
    const hostsUpdated = listen<{ name: string; ip: string }[]>("streaming:hosts-updated", ({ payload }) => {
      setDiscovered(payload.map(compatibleHost));
    });
    const appsUpdated = listen<{ node_id: string; apps: string[] }>("stream:apps", ({ payload }) => {
      setPeerAppsForNode(payload.node_id, payload.apps);
    });
    const stream = listen<StreamStatusEvent>("stream:status", ({ payload }) => {
      const attempt = active.current;
      if (!attempt || payload.attempt_id !== attempt.id || payload.stage === "exited" || payload.stage === "failed") return;
      if (!isPhase(payload.stage)) return;
      progress(attempt, payload.stage, payload.message, payload.stage !== "window_ready");
    });
    return () => {
      window.clearInterval(refresh);
      void updated.then(unlisten => unlisten());
      void hostsUpdated.then(unlisten => unlisten());
      void appsUpdated.then(unlisten => unlisten());
      void stream.then(unlisten => unlisten());
    };
  }, [discover, progress, refreshPeers, setPeerAppsForNode]);

  const waitForApproval = useCallback(async (peer: PeerView, signal: AbortSignal) => {
    const results = new Map<string, TrustResultEvent>();
    const unlisten = await listen<TrustResultEvent>("peer:trust-result", ({ payload }) => {
      results.set(payload.request_id, payload);
    });
    try {
      signal.throwIfAborted();
      const requestId = await api.requestPeerTrust(peer, true);
      const deadline = Date.now() + 310_000;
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
  }, []);

  const waitForPeer = useCallback(async (peerId: string, signal: AbortSignal) => {
    const deadline = Date.now() + 45_000;
    while (Date.now() < deadline) {
      signal.throwIfAborted();
      const peer = (await refreshPeers()).find(item => item.node_id === peerId);
      if (peer?.online) return peer;
      await wait(1000);
    }
    throw new Error("未等到主机上线。请确认电脑已启动并连接局域网。");
  }, [refreshPeers]);

  const start = useCallback(async (target: StreamTarget, app = "Desktop", pairManually = false) => {
    if (active.current || !isTauriEnv()) return;
    const name = target.kind === "peer" ? target.peer.device_name : target.host.name;
    const displayApp = app === "Desktop" ? "桌面" : app;
    const attempt: ConnectionAttempt = {
      controller: new AbortController(), id: ++attemptId.current, target: `${name} · ${displayApp}`, steps: [],
    };
    const { signal } = attempt.controller;
    active.current = attempt;
    const update = (phase: Phase, message: string, cancelable = true) => progress(attempt, phase, message, cancelable);
    const currentPhase = () => lastPhase(attempt);
    try {
      let launch: () => Promise<boolean>;
      let id: string;
      let isOnline: () => Promise<boolean>;
      if (target.kind === "peer") {
        update("discover", `正在查找 ${name}…`, true);
        let peer = (await refreshPeers()).find(item => item.node_id === target.peer.node_id);
        signal.throwIfAborted();
        if (!peer) throw new Error("设备未找到。请确认它已打开 BigScreen TV。");
        if (!peer.online) {
          if (!peer.trusted || !peer.mac) throw new Error("设备离线。请先打开游戏电脑。");
          update("wake", `正在唤醒 ${name}…`, true);
          await api.wakeOnLan(peer.mac);
          peer = await waitForPeer(peer.node_id, signal);
        }
        signal.throwIfAborted();
        if (!peer.stream_authorized) {
          update("approval", `等待 ${name} 确认串流请求…`, true);
          await waitForApproval(peer, signal);
        }
        id = peer.node_id;
        launch = () => {
          update("tools", "正在检查 Moonlight…", true);
          return api.connectPeerStream(id, app, attempt.id);
        };
        isOnline = async () => {
          const current = (await refreshPeers()).find(item => item.node_id === id);
          return Boolean(current?.online && await api.checkHostOnline(current.ip));
        };
      } else {
        const { host } = target;
        const address = host.moonlight_host || host.ip;
        let apps: string[];
        if (pairManually) {
          update("pairing", "请在主机上输入 Moonlight 显示的配对码。", true);
          apps = await api.openMoonlightPairing(address);
        } else {
          update("app_list", `正在读取 ${name} 的应用列表…`, true);
          try {
            apps = await api.fetchMoonlightApps(address);
          } catch (error) {
            signal.throwIfAborted();
            if (!/has not been paired|尚未配对|未配对|没有配对/i.test(String(error))) {
              if (String(error).includes("未检测到 Moonlight")) update("tools", "检查 Moonlight 时发现问题。", false);
              throw error;
            }
            update("pairing", "请在主机上输入 Moonlight 显示的配对码。", true);
            apps = await api.openMoonlightPairing(address);
          }
        }
        signal.throwIfAborted();
        update("save_host", "正在保存应用列表…", false);
        await saveHostRef.current({ ...host, apps });
        id = host.id;
        launch = () => {
          update("launching", `正在启动 ${displayApp}…`, true);
          return api.launchMoonlightStream(address, app, attempt.id);
        };
        isOnline = () => api.checkHostOnline(host.ip);
      }

      signal.throwIfAborted();
      let connected: boolean;
      try {
        connected = await launch();
      } catch (error) {
        signal.throwIfAborted();
        if (currentPhase() !== "window_ready" || await isOnline().catch(() => true)) throw error;
        attempt.id = ++attemptId.current;
        update("reconnect", `与 ${name} 的连接中断，正在等待主机恢复…`, true);
        const deadline = Date.now() + 15_000;
        while (!(await isOnline().catch(() => false))) {
          signal.throwIfAborted();
          if (Date.now() >= deadline) throw new Error(`${name} 的串流服务仍不可达。\n${String(error)}`);
          await wait(1000);
          signal.throwIfAborted();
        }
        signal.throwIfAborted();
        connected = await launch();
      }
      if (connected) {
        const next = { kind: target.kind, id, app };
        try { localStorage.setItem(recentKey, JSON.stringify(next)); } catch { /* Session state still works. */ }
        setRecent(next);
        recordActivity(streamKey(id, app));
      }
      if (active.current?.id === attempt.id) setStatus(null);
    } catch (error) {
      if (!signal.aborted && active.current?.id === attempt.id) {
        const current = currentPhase();
        const phaseInfo = phases[current] ?? phases.discover;
        setStatus({
          ...connectionStatus(attempt, String(error).replace(/^Error: /, "")),
          phase: current === "window_ready" ? "串流中断" : phaseInfo[0],
          hint: phaseInfo[1],
          pending: false,
          retry: () => { void start(target, app, pairManually); },
        });
      }
    } finally {
      if (active.current?.id === attempt.id) {
        active.current = null;
      }
    }
  }, [progress, refreshPeers, waitForApproval, waitForPeer]);

  const cancel = useCallback(() => {
    const current = active.current;
    active.current = null;
    current?.controller.abort();
    setStatus(null);
    if (isTauriEnv()) {
      void invoke("cancel_stream_attempt").catch(() => {});
    }
  }, []);

  const dismiss = useCallback(() => {
    if (!active.current) setStatus(null);
  }, []);

  return useMemo(
    () => ({
      peers,
      discovered,
      peerApps,
      recent,
      status,
      start,
      cancel,
      dismiss,
      discover,
      refreshPeers,
      setPeerAppsForNode,
    }),
    [peers, discovered, peerApps, recent, status, start, cancel, dismiss, discover, refreshPeers, setPeerAppsForNode],
  );
}
