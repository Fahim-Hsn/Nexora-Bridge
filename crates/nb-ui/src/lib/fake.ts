// A fake daemon that follows docs/IPC.md, for the browser dev mode and the screenshots. Never
// part of the app build (see `connect` in ipc.ts).
//
// `?scene=` picks the state: active (default), connected, reconnecting, disconnected, idle.
// `?kvm` pretends that Barrier is running, `?pc` that this computer is the PC.

import type { Config, DiagCheck, Direction, Layout, Peer, Side, Status, Transport } from "./ipc";

const onPc = new URLSearchParams(location.search).has("pc");
const MAC = { id: "b6aef90cc75c68ebe94bc25d326b7906", name: "Fahims-MacBook", os: "macos" as const };
const PC = { id: "924859db558bf4c11d2d1b32e244dcd2", name: "FAHIM", os: "windows" as const };
const ME = onPc ? PC : MAC;
const OTHER = { ...(onPc ? MAC : PC), addr: onPc ? "192.168.0.8" : "192.168.0.100" };
const OTHER_DEVICE = { id: OTHER.id, name: OTHER.name, os: OTHER.os, addrs: [OTHER.addr] };

type Scene = "active" | "connected" | "reconnecting" | "disconnected" | "idle";

function scene(): Scene {
  const s = new URLSearchParams(location.search).get("scene");
  const all: Scene[] = ["active", "connected", "reconnecting", "disconnected", "idle"];
  return all.includes(s as Scene) ? (s as Scene) : "active";
}

/** Deterministic noise, so that screenshots look the same every time. */
function noise(seed: number): number {
  const x = Math.sin(seed * 12.9898) * 43758.5453;
  return x - Math.floor(x);
}

export function fakeTransport(): Transport {
  const s = scene();
  const params = new URLSearchParams(location.search);
  const started = Date.now() - 60_000;
  const notify: ((method: string, params: unknown) => void)[] = [];
  const push = (method: string, params: unknown) => notify.forEach((h) => h(method, params));

  let paired: Peer[] = s === "idle" ? [] : [{ ...OTHER, found: s !== "disconnected" }];
  // `?side=top&shift=300` starts with that layout.
  let peerSide = (params.get("side") ?? (onPc ? "left" : "right")) as Side;
  let shift = Number(params.get("shift") ?? 0);
  let config: Config = {
    port: 47200,
    return_hotkeys: ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"],
    clipboard_mb: 50,
    remap: { LeftCtrl: "LeftCmd", LeftCmd: "LeftCtrl", RightCtrl: "RightCmd", RightCmd: "RightCtrl" },
  };
  let pairing: { code: string; peer: typeof OTHER_DEVICE } | null = null;

  const dir = (state: Direction["state"], rtt: boolean): Direction => ({
    state,
    since_ms: 61_532,
    rtt_us: rtt && (state === "connected" || state === "active") ? 2400 : null,
  });

  const status = (): Status => {
    const peer = paired[0] ?? null;
    const outState: Direction["state"] =
      s === "active" ? "active" : s === "connected" ? "connected" : s === "reconnecting" ? "reconnecting" : "paired";
    const inState: Direction["state"] = s === "active" || s === "connected" ? "connected" : outState;
    return {
      ipc_version: 1,
      version: "1.0.0",
      device: ME,
      mode: peer ? "link" : "idle",
      peer,
      other_kvm: params.has("kvm") ? ["Barrier"] : [],
      outgoing: peer ? dir(outState, true) : null,
      incoming: peer ? dir(inState, false) : null,
      controlled: false,
      clipboard: { enabled: config.clipboard_mb > 0, limit_mb: config.clipboard_mb },
      input: { capture: true, last_event_ms: 12, permission: params.has("permission") ? "missing" : "granted" },
    };
  };

  let subscribed = false;
  let tick = 0;
  // History for the heartbeat strip, then live samples.
  const live = () => s === "active" || s === "connected";
  setInterval(() => {
    if (!subscribed) return;
    tick++;
    if (live()) {
      const rtt = 2100 + Math.round(noise(tick) * 900 + (tick % 37 === 0 ? 3800 : 0));
      push("rtt", { t_ms: Date.now() - started, rtt_us: rtt });
    }
    if (s === "active" && tick % 2 === 0) {
      push("activity", { dir: "outgoing", events_per_s: 90 + Math.round(noise(tick + 7) * 120) });
    }
  }, 500);

  const diag = async () => {
    const checks: [DiagCheck, string, "ok" | "warn" | "fail" | "skipped", string, string?][] = [
      ["peer_found", `Looking for ${OTHER.name}`, "ok", `${OTHER.name} at ${OTHER.addr}`],
      ["connection", "Measuring", "ok", "p50 2.4 ms · p95 3.1 ms · p99 6.2 ms"],
      ["packet_loss", "Counting", "ok", "0 of 120 lost"],
      ["input_capture", "Waiting for input", "ok", "last event 12 ms ago"],
      params.has("kvm")
        ? ["other_kvm", "Looking", "warn", "Barrier is running and can disturb the mouse at the edge: quit it"]
        : ["other_kvm", "Looking", "ok", "none is running"],
      ["permissions", "Asking macOS", "fail", "Input Monitoring is off for this app", "open_input_monitoring_settings"],
      ["firewall", "", "skipped", "Windows only"],
    ];
    for (const [check, , result, detail, fix] of checks) {
      push("diag", { check, status: "running" });
      await new Promise((r) => setTimeout(r, 450));
      push("diag", { check, status: result, detail, ...(fix ? { fix } : {}) });
    }
    push("diag", { done: true });
  };

  const layout = (): Layout => ({
    peer_side: peerSide,
    shift,
    local: [
      { x: 0, y: 0, w: 1512, h: 982, scale: 2, primary: true },
      // `?screens`: a second, lower and smaller monitor on the right.
      ...(params.has("screens") ? [{ x: 1512, y: 300, w: 1280, h: 800, scale: 1, primary: false }] : []),
    ],
    // The real daemon does not know it either.
    peer: [],
  });

  const handlers: Record<string, (p: any) => unknown> = {
    "status.get": status,
    "status.subscribe": () => {
      subscribed = true;
      setTimeout(() => {
        push("status", status());
        // 60 s of history at once, so the strip is full from the start.
        if (live()) {
          for (let i = 120; i > 0; i--) {
            const t = Date.now() - started - i * 500;
            push("rtt", { t_ms: t, rtt_us: 2100 + Math.round(noise(i + 1000) * 900 + (i % 41 === 0 ? 4200 : 0)) });
          }
        }
      }, 0);
      return { subscribed: true };
    },
    "status.unsubscribe": () => {
      subscribed = false;
      return { ok: true };
    },
    "peers.list": () => ({ peers: paired }),
    "peers.discover": () => ({
      devices: [
        { ...OTHER_DEVICE, paired: paired.length > 0 },
        { id: "5f0c2a9e41d84b7f9a3e6c1d2b8f7e60", name: "STUDIO-PC", os: "windows", addrs: ["192.168.0.42"], paired: false },
      ],
    }),
    "peers.pair": () => {
      pairing = { code: "749894", peer: OTHER_DEVICE };
      setTimeout(
        () => push("pairing", { stage: "code", code: "749894", peer: OTHER_DEVICE, expires_ms: 120_000 }),
        900,
      );
      return { started: true };
    },
    "peers.confirm": ({ accept }: { accept: boolean }) => {
      const p = pairing;
      pairing = null;
      setTimeout(() => {
        if (accept && p) {
          paired = [{ ...OTHER, found: true }];
          push("pairing", { stage: "done", peer: p.peer, restart_needed: false });
          push("status", status());
        } else {
          push("pairing", { stage: "failed", error: { code: 5, message: "refused" } });
        }
      }, 700);
      return { ok: true };
    },
    "peers.cancel": () => {
      pairing = null;
      return { ok: true };
    },
    "peers.remove": ({ id }: { id: string }) => {
      const before = paired.length;
      paired = paired.filter((p) => p.id !== id);
      push("status", status());
      return { removed: paired.length < before, restart_needed: true };
    },
    "layout.get": layout,
    "layout.set": (p: { peer_side: Side; shift?: number }) => {
      peerSide = p.peer_side;
      shift = p.shift ?? 0;
      return { ok: true, restart_needed: false };
    },
    "config.get": () => config,
    "config.set": (p: Partial<Config>) => {
      const changed = Object.keys(p).filter(
        (k) => JSON.stringify((p as any)[k]) !== JSON.stringify((config as any)[k]),
      );
      config = { ...config, ...p };
      return { ok: true, restart_needed: changed.filter((k) => k === "port") };
    },
    "diag.run": () => {
      diag();
      return { started: true };
    },
    "diag.export": ({ path }: { path: string }) => ({ file: `${path}/nexora-bridge-diag-2026-12-26.zip` }),
    "control.switch": () => ({ ok: true }),
    "control.lock": () => ({ ok: true }),
  };

  return {
    async call(method, params) {
      const h = handlers[method];
      if (!h) throw { code: -32601, message: "method not found" };
      await new Promise((r) => setTimeout(r, 60));
      return h(params);
    },
    onNotify: (h) => notify.push(h),
    onConnection: (h) => h(true),
  };
}
