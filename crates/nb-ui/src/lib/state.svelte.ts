// What the window knows about the daemon, kept up to date by the subscription.
import { connect, type Daemon, type Status } from "./ipc";

/** The heartbeat strip keeps this much. */
export const RTT_WINDOW_MS = 60_000;

export interface RttSample {
  t: number;
  us: number;
}

class Live {
  daemon: Daemon | null = $state(null);
  up = $state(false);
  status: Status | null = $state(null);
  rtt: RttSample[] = $state([]);
  /** Input events per second while a direction is active, for the particle speed. */
  rate = $state(0);
  private rateAt = 0;

  /** p50 / p99 of the window in µs, or null without samples. */
  get percentiles(): { p50: number; p99: number } | null {
    if (this.rtt.length === 0) return null;
    const sorted = this.rtt.map((s) => s.us).sort((a, b) => a - b);
    const at = (q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
    return { p50: at(0.5), p99: at(0.99) };
  }

  /** The state the Bridge view draws. */
  get link(): "active" | "connected" | "reconnecting" | "down" | "unpaired" {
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

  async start() {
    const daemon = await connect();
    this.daemon = daemon;
    daemon.on("status", (s) => (this.status = s));
    daemon.on("rtt", ({ t_ms, rtt_us }) => {
      const kept = this.rtt.filter((s) => s.t > t_ms - RTT_WINDOW_MS);
      kept.push({ t: t_ms, us: rtt_us });
      this.rtt = kept;
    });
    daemon.on("activity", ({ events_per_s }) => {
      this.rate = events_per_s;
      this.rateAt = performance.now();
    });
    // Without activity pushes the particles slow down to their idle drift.
    setInterval(() => {
      if (performance.now() - this.rateAt > 2500) this.rate = 0;
    }, 1000);
    daemon.onConnection(async (up) => {
      this.up = up;
      if (up) {
        try {
          this.status = await daemon.call("status.get");
          await daemon.call("status.subscribe");
        } catch {
          this.up = false;
        }
      } else {
        this.rtt = [];
      }
    });
  }
}

export const live = new Live();
