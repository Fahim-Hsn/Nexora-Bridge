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
