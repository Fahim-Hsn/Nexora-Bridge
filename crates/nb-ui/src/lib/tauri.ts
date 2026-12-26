// The real daemon, through the Tauri backend (src-tauri/src/ipc.rs).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { IpcError, type IpcErrorObject, type Transport } from "./ipc";

interface Push {
  method: string;
  params: unknown;
}

export async function tauriTransport(): Promise<Transport> {
  const notify: ((method: string, params: unknown) => void)[] = [];
  const connection: ((up: boolean) => void)[] = [];
  await listen<Push>("ipc://notify", (e) => notify.forEach((h) => h(e.payload.method, e.payload.params)));
  await listen<boolean>("ipc://connection", (e) => connection.forEach((h) => h(e.payload)));
  return {
    async call(method, params) {
      try {
        return await invoke("ipc_call", { method, params: params ?? null });
      } catch (e) {
        const err = e as IpcErrorObject;
        throw new IpcError(typeof err?.code === "number" ? err : { code: -1, message: String(e) });
      }
    },
    onNotify: (h) => notify.push(h),
    onConnection: (h) => {
      connection.push(h);
      invoke<boolean>("ipc_connected").then(h, () => h(false));
    },
  };
}
