// The daemon's IPC as typed calls (docs/IPC.md, ipc_version 1). Two transports: the Tauri
// backend, which talks to the real socket or pipe, and a fake daemon for the browser.

export const IPC_VERSION = 1;

export type Os = "windows" | "macos";
export type DirState = "paired" | "connected" | "active" | "reconnecting";
export type Mode = "link" | "peer" | "listen" | "idle";

export interface Device {
  id: string;
  name: string;
  os: Os;
}

export interface Peer extends Device {
  addr: string | null;
  found: boolean;
}

export interface Direction {
  state: DirState;
  since_ms: number;
  rtt_us: number | null;
}

export interface Status {
  ipc_version: number;
  version: string;
  device: Device;
  mode: Mode;
  peer: Peer | null;
  outgoing: Direction | null;
  incoming: Direction | null;
  controlled: boolean;
  clipboard: { enabled: boolean; limit_mb: number };
  input: { capture: boolean; last_event_ms: number | null; permission: "granted" | "missing" | "n/a" };
}

export interface Discovered extends Device {
  addrs: string[];
  paired: boolean;
}

export interface Screen {
  x: number;
  y: number;
  w: number;
  h: number;
  scale: number;
  primary: boolean;
}

export interface Layout {
  peer_side: "left" | "right";
  local: Screen[];
  peer: Screen[];
}

export interface Config {
  port: number;
  return_hotkeys: string[];
  clipboard_mb: number;
  remap: Record<string, string>;
}

export interface IpcErrorObject {
  code: number;
  message: string;
}

/** One copy that crossed, never its content (docs/IPC.md `clipboard`). */
export interface ClipItem {
  dir: "sent" | "received";
  kind: "text" | "image";
  bytes: number;
  t_ms: number;
}

/** The other side of a pairing; name and OS only when mDNS saw that device. */
export interface PairingPeer {
  id: string;
  name: string | null;
  os: Os | null;
  addrs: string[];
}

export type PairingEvent =
  | { stage: "code"; code: string; peer: PairingPeer; expires_ms: number }
  | { stage: "done"; peer: PairingPeer; restart_needed: boolean }
  | { stage: "failed"; error: IpcErrorObject };

export type DiagCheck =
  | "peer_found"
  | "connection"
  | "packet_loss"
  | "input_capture"
  | "permissions"
  | "firewall";
export type DiagStatus = "running" | "ok" | "warn" | "fail" | "skipped";
export type DiagFix =
  | "open_accessibility_settings"
  | "open_input_monitoring_settings"
  | "open_firewall_settings"
  | "restart_daemon";

export type DiagEvent =
  | { check: DiagCheck; status: DiagStatus; detail?: string; fix?: DiagFix }
  | { done: true };

/** Pushes from the daemon, by method name. */
export interface Notifications {
  status: Status;
  rtt: { t_ms: number; rtt_us: number };
  activity: { dir: "outgoing" | "incoming"; events_per_s: number };
  pairing: PairingEvent;
  diag: DiagEvent;
  clipboard: ClipItem;
}

/** Calls and their results, by method name. */
export interface Calls {
  "status.get": [undefined, Status];
  "status.subscribe": [undefined, { subscribed: boolean }];
  "status.unsubscribe": [undefined, { ok: boolean }];
  "peers.list": [undefined, { peers: Peer[] }];
  "peers.discover": [undefined, { devices: Discovered[] }];
  "peers.pair": [{ addr: string } | { id: string }, { started: boolean }];
  "peers.confirm": [{ accept: boolean }, { ok: boolean }];
  "peers.cancel": [undefined, { ok: boolean }];
  "peers.remove": [{ id: string }, { removed: boolean; restart_needed: boolean }];
  "layout.get": [undefined, Layout];
  "layout.set": [{ peer_side: "left" | "right" }, { ok: boolean; restart_needed: boolean }];
  "config.get": [undefined, Config];
  "config.set": [Partial<Config>, { ok: boolean; restart_needed: string[] }];
  "diag.run": [undefined, { started: boolean }];
  "diag.export": [{ path: string }, { file: string }];
  "control.switch": [{ to: "peer" | "local" }, { ok: boolean }];
  "control.lock": [{ locked: boolean }, { ok: boolean }];
  "clipboard.get": [undefined, { enabled: boolean; limit_mb: number; recent: ClipItem[] }];
  "clipboard.set": [{ enabled: boolean }, { ok: boolean }];
}

export class IpcError extends Error {
  constructor(public readonly error: IpcErrorObject) {
    super(error.message);
  }
}

/** Codes from docs/IPC.md, shown with our own words, never the daemon's English. */
export const errorText: Record<number, string> = {
  [-32700]: "The daemon could not read the request.",
  [-32600]: "The daemon could not read the request.",
  [-32601]: "This daemon is too old for this window.",
  [-32602]: "A value is missing or wrong.",
  1: "Something else is already running. Try again in a moment.",
  2: "No computer is paired yet.",
  3: "The other computer does not answer.",
  4: "Nobody answered in time.",
  5: "The other side said no, or the codes did not match.",
  6: "These settings are not valid. Nothing was saved.",
  7: "A file could not be read or written.",
  8: "Not available on this computer.",
  [-1]: "The daemon is not running.",
};

export function describe(e: unknown): string {
  if (e instanceof IpcError) return errorText[e.error.code] ?? e.error.message;
  return errorText[-1];
}

export type Listener<K extends keyof Notifications> = (params: Notifications[K]) => void;

export interface Transport {
  call(method: string, params?: unknown): Promise<unknown>;
  /** Every notification, by method name. */
  onNotify(handler: (method: string, params: unknown) => void): void;
  /** `true` while the daemon is reachable. */
  onConnection(handler: (up: boolean) => void): void;
}

/** The typed face of a transport. */
export class Daemon {
  private listeners = new Map<string, Set<(p: unknown) => void>>();

  constructor(private transport: Transport) {
    transport.onNotify((method, params) => {
      this.listeners.get(method)?.forEach((l) => l(params));
    });
  }

  call<K extends keyof Calls>(
    method: K,
    ...params: Calls[K][0] extends undefined ? [] : [Calls[K][0]]
  ): Promise<Calls[K][1]> {
    return this.transport.call(method, params[0]) as Promise<Calls[K][1]>;
  }

  on<K extends keyof Notifications>(method: K, listener: Listener<K>): () => void {
    const set = this.listeners.get(method) ?? new Set();
    set.add(listener as (p: unknown) => void);
    this.listeners.set(method, set);
    return () => set.delete(listener as (p: unknown) => void);
  }

  onConnection(handler: (up: boolean) => void) {
    this.transport.onConnection(handler);
  }
}

/** Tauri inside the app. The fake daemon only in a browser, in dev mode or a build made with
 * `VITE_FAKE=1` (for screenshots); otherwise the condition is false at build time and the
 * fake is left out of the bundle. */
export async function connect(): Promise<Daemon> {
  const inTauri = "__TAURI_INTERNALS__" in window;
  if ((import.meta.env.DEV || import.meta.env.VITE_FAKE === "1") && !inTauri) {
    const { fakeTransport } = await import("./fake");
    return new Daemon(fakeTransport());
  }
  const { tauriTransport } = await import("./tauri");
  return new Daemon(await tauriTransport());
}
