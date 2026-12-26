// A fake daemon that follows docs/IPC.md, for the browser dev mode and the screenshots. Never
// part of the app build (see `connect` in ipc.ts).
//
// `?scene=` picks the state: active (default), connected, reconnecting, disconnected, idle.

import type { ClipItem, Config, DiagCheck, Direction, Layout, Peer, Status, Transport } from "./ipc";

const MAC = { id: "b6aef90cc75c68ebe94bc25d326b7906", name: "Fahims-MacBook", os: "macos" as const };
const PC = { id: "924859db558bf4c11d2d1b32e244dcd2", name: "FAHIM", os: "windows" as const };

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
  const started = Date.now() - 60_000;
  const notify: ((method: string, params: unknown) => void)[] = [];
  const push = (method: string, params: unknown) => notify.forEach((h) => h(method, params));

  let paired: Peer[] = s === "idle" ? [] : [{ ...PC, addr: "192.168.0.100", found: s !== "disconnected" }];
  let peerSide: "left" | "right" = "right";
  let config: Config = {
    port: 47200,
    return_hotkeys: ["Ctrl+Alt+Home", "Ctrl+Alt+Esc"],
    clipboard_mb: 50,
    remap: { LeftCtrl: "LeftCmd", LeftCmd: "LeftCtrl", RightCtrl: "RightCmd", RightCmd: "RightCtrl" },
  };
  let pairing: { code: string; peer: typeof PC } | null = null;
  let clipOn = true;
  // Where the cursor is in the linked scenes; control.switch moves it.
  let onPeer = s === "active";
  // A few copies that crossed earlier, newest first.
  const now = Date.now();
  const clips: ClipItem[] =
    s === "idle"
      ? []
      : [
          { dir: "received", kind: "image", bytes: 56_186, t_ms: now - 70_000 },
          { dir: "sent", kind: "text", bytes: 42, t_ms: now - 6 * 60_000 },
          { dir: "received", kind: "text", bytes: 169, t_ms: now - 23 * 60_000 },
          { dir: "sent", kind: "image", bytes: 1_277_400, t_ms: now - 74 * 60_000 },
        ];

  const dir = (state: Direction["state"], rtt: boolean): Direction => ({
    state,
    since_ms: 61_532,
    rtt_us: rtt && (state === "connected" || state === "active") ? 2400 : null,
  });

  const status = (): Status => {
    const peer = paired[0] ?? null;
    const outState: Direction["state"] =
      s === "active" || s === "connected"
        ? onPeer
          ? "active"
          : "connected"
        : s === "reconnecting"
          ? "reconnecting"
          : "paired";
    const inState: Direction["state"] = s === "active" || s === "connected" ? "connected" : outState;
    return {
      ipc_version: 1,
      version: "0.6.0",
      device: MAC,
      mode: peer ? "link" : "idle",
      peer,
      outgoing: peer ? dir(outState, true) : null,
      incoming: peer ? dir(inState, false) : null,
      controlled: false,
      clipboard: { enabled: clipOn && config.clipboard_mb > 0, limit_mb: config.clipboard_mb },
      input: { capture: true, last_event_ms: 12, permission: "granted" },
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
      ["peer_found", "Looking for FAHIM", "ok", "FAHIM at 192.168.0.100"],
      ["connection", "Measuring", "ok", "p50 2.4 ms · p95 3.1 ms · p99 6.2 ms over 40 round trips"],
      ["packet_loss", "Counting", "skipped", "measured from v0.7 on"],
      ["input_capture", "Waiting for input", "ok", "last event 12 ms ago"],
      ["permissions", "Asking macOS", "fail", "Accessibility is off for nexora-bridge-daemon", "open_accessibility_settings"],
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
    local: [{ x: 0, y: 0, w: 1470, h: 956, scale: 2, primary: true }],
    // The other computer's screens are not shared in v0.6.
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
        { ...PC, addrs: ["192.168.0.100"], paired: paired.length > 0 },
        { id: "5f0c2a9e41d84b7f9a3e6c1d2b8f7e60", name: "STUDIO-PC", os: "windows", addrs: ["192.168.0.42"], paired: false },
      ],
    }),
    "peers.pair": () => {
      pairing = { code: "749894", peer: PC };
      setTimeout(
        () => push("pairing", { stage: "code", code: "749894", peer: { ...PC, addrs: ["192.168.0.100"] }, expires_ms: 120_000 }),
        900,
      );
      return { started: true };
    },
    "peers.confirm": ({ accept }: { accept: boolean }) => {
      const p = pairing;
      pairing = null;
      setTimeout(() => {
        if (accept && p) {
          paired = [{ ...p.peer, addr: "192.168.0.100", found: true }];
          push("pairing", { stage: "done", peer: { ...p.peer, addrs: ["192.168.0.100"] }, restart_needed: false });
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
    "layout.set": ({ peer_side }: { peer_side: "left" | "right" }) => {
      peerSide = peer_side;
      return { ok: true, restart_needed: true };
    },
    "config.get": () => config,
    "config.set": (p: Partial<Config>) => {
      const changed = Object.keys(p).filter(
        (k) => JSON.stringify((p as any)[k]) !== JSON.stringify((config as any)[k]),
      );
      config = { ...config, ...p };
      return { ok: true, restart_needed: changed };
    },
    "diag.run": () => {
      diag();
      return { started: true };
    },
    "diag.export": ({ path }: { path: string }) => ({ file: `${path}/nexora-bridge-diag-2026-12-26.zip` }),
    "control.switch": ({ to }: { to: "peer" | "local" }) => {
      if (s === "active" || s === "connected") onPeer = to === "peer";
      setTimeout(() => push("status", status()), 0);
      return { ok: true };
    },
    "control.lock": () => ({ ok: true }),
    "clipboard.get": () => ({ enabled: clipOn, limit_mb: config.clipboard_mb, recent: clips }),
    "clipboard.set": ({ enabled }: { enabled: boolean }) => {
      clipOn = enabled;
      setTimeout(() => push("status", status()), 0);
      return { ok: true };
    },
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
