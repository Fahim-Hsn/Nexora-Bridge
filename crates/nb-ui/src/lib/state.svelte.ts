// What the window knows about the daemon, kept up to date by the subscription.
import { connect, type ClipItem, type Daemon, type Layout, type Status } from "./ipc";

/** The latency line keeps this much. */
export const RTT_WINDOW_MS = 60_000;
/** The clipboard list keeps this many, as the daemon does. */
const CLIP_KEEP = 20;

export interface RttSample {
  t: number;
  us: number;
}

export type Link = "active" | "connected" | "reconnecting" | "down" | "unpaired";

class Live {
  daemon: Daemon | null = $state(null);
  up = $state(false);
  status: Status | null = $state(null);
  rtt: RttSample[] = $state([]);
  layout: Layout | null = $state(null);
  /** Copies that crossed, newest first; `null` while the daemon does not offer the list. */
  clips: ClipItem[] | null = $state(null);
  /** The cursor is kept on this computer (control.lock); the daemon does not report it. */
  locked = $state(false);

  /** p50 / p99 of the window in µs, or null without samples. */
  get percentiles(): { p50: number; p99: number } | null {
    if (this.rtt.length === 0) return null;
    const sorted = this.rtt.map((s) => s.us).sort((a, b) => a - b);
    const at = (q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
    return { p50: at(0.5), p99: at(0.99) };
  }

  get link(): Link {
    const s = this.status;
    if (!this.up || !s) return "down";
    if (!s.peer) return "unpaired";
    const states = [s.outgoing?.state, s.incoming?.state];
    if (states.includes("active")) return "active";
    if (states.includes("connected")) return "connected";
    if (states.includes("reconnecting")) return "reconnecting";
    return "down";
  }

  /** Which way input crosses right now: out of this computer, or into it. */
  get flow(): "out" | "in" | null {
    const s = this.status;
    if (s?.outgoing?.state === "active") return "out";
    if (s?.incoming?.state === "active" || s?.controlled) return "in";
    return null;
  }

  /** Where the cursor is: on this computer or on the other one. */
  get cursor(): "local" | "peer" {
    return this.flow === "out" ? "peer" : "local";
  }

  get localName(): string {
    return this.status?.device.os === "windows" ? "This PC" : "This Mac";
  }

  get peerName(): string {
    return this.status?.peer?.name ?? "Other computer";
  }

  async refreshLayout() {
    try {
      this.layout = (await this.daemon?.call("layout.get")) ?? null;
    } catch {
      this.layout = null;
    }
  }

  async refreshClips() {
    try {
      const c = await this.daemon!.call("clipboard.get");
      this.clips = c.recent.slice(0, CLIP_KEEP);
    } catch {
      // An older daemon: the page says the list is not available.
      this.clips = null;
    }
  }

  async start() {
    const daemon = await connect();
    this.daemon = daemon;
    daemon.on("status", (s) => (this.status = s));
    daemon.on("rtt", ({ t_ms, rtt_us }) => {
      const kept = this.rtt.filter((s) => s.t > t_ms - RTT_WINDOW_MS);
      kept.push({ t: t_ms, us: rtt_us });
      this.rtt = kept;
    });
    // The tray can lock too; the daemon does not report the lock, the backend does.
    if ("__TAURI_INTERNALS__" in window) {
      const { listen } = await import("@tauri-apps/api/event");
      await listen<boolean>("tray://lock", (e) => (this.locked = e.payload));
    }
    daemon.on("clipboard", (item) => {
      this.clips = [item, ...(this.clips ?? [])].slice(0, CLIP_KEEP);
    });
    daemon.onConnection(async (up) => {
      if (up) {
        try {
          // Up only once the first status is in, so that nothing flashes "down" meanwhile.
          this.status = await daemon.call("status.get");
          await Promise.all([this.refreshLayout(), this.refreshClips()]);
          this.up = true;
          await daemon.call("status.subscribe");
        } catch {
          this.up = false;
        }
      } else {
        this.up = false;
        this.rtt = [];
      }
    });
  }
}

export const live = new Live();
