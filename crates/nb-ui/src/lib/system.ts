// Actions that the window does itself, through the Tauri backend: one-click fixes and the
// export folder. In the browser they do nothing.
import type { DiagFix } from "./ipc";

const inTauri = () => "__TAURI_INTERNALS__" in window;

export async function runFix(fix: DiagFix): Promise<void> {
  if (!inTauri()) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("run_fix", { fix });
}

/** The folder diagnostics are exported to: Downloads, or the home folder. */
export async function exportFolder(): Promise<string> {
  if (!inTauri()) return "~/Downloads";
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<string>("export_folder");
}

export async function reveal(path: string): Promise<void> {
  if (!inTauri()) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("reveal", { path });
}

/** What the tray shows and offers; the backend builds its menu from this. */
export interface TrayState {
  link: string;
  peer: string | null;
  cursor: "local" | "peer";
  locked: boolean;
  clipboard: boolean;
  rtt_ms: number | null;
}

let lastTray = "";

/** The tray follows the link: glyph, tooltip and menu. Sent only when something changed. */
export async function trayState(state: TrayState): Promise<void> {
  if (!inTauri()) return;
  // The latency to a tenth of a millisecond would rebuild the menu twice a second.
  const rounded = { ...state, rtt_ms: state.rtt_ms == null ? null : Math.round(state.rtt_ms) };
  const key = JSON.stringify(rounded);
  if (key === lastTray) return;
  lastTray = key;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke("tray_state", { state: rounded });
}
