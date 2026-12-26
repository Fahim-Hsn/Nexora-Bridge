<script lang="ts">
  // Paired computers, computers on the LAN, and the pairing flow with the 6-digit code.
  import { live } from "../lib/state.svelte";
  import { describe, IpcError, type Discovered, type PairingPeer, type Peer } from "../lib/ipc";
  import PairingCode from "../components/PairingCode.svelte";

  let peers = $state<Peer[]>([]);
  let found = $state<Discovered[]>([]);
  let searching = $state(false);
  let error = $state("");
  let notice = $state("");
  let manual = $state("");

  type Flow =
    | { step: "idle" }
    | { step: "waiting"; name: string }
    | { step: "code"; code: string; name: string; until: number }
    | { step: "answered"; code: string; name: string }
    | { step: "done"; name: string; restart: boolean }
    | { step: "failed"; text: string };
  let flow = $state<Flow>({ step: "idle" });

  /** The name mDNS gave, else the address, else something readable. */
  const nameOf = (p: PairingPeer) => p.name ?? p.addrs[0] ?? "the other computer";

  async function refresh() {
    const d = live.daemon;
    if (!d) return;
    error = "";
    searching = true;
    try {
      peers = (await d.call("peers.list")).peers;
      found = (await d.call("peers.discover")).devices.filter((x) => !x.paired);
    } catch (e) {
      error = describe(e);
    } finally {
      searching = false;
    }
  }

  $effect(() => {
    const d = live.daemon;
    if (!d) return;
    refresh();
    // `?demo=code` starts a pairing at once, for screenshots against the fake daemon.
    if (new URLSearchParams(location.search).get("demo") === "code") pair({ id: "924859db558bf4c11d2d1b32e244dcd2" }, "FAHIM");
    return d.on("pairing", (e) => {
      if (e.stage === "code") flow = { step: "code", code: e.code, name: nameOf(e.peer), until: Date.now() + e.expires_ms };
      else if (e.stage === "done") {
        flow = { step: "done", name: nameOf(e.peer), restart: e.restart_needed };
        refresh();
      } else flow = { step: "failed", text: describe(new IpcError(e.error)) };
    });
  });

  async function pair(target: { addr: string } | { id: string }, name: string) {
    error = notice = "";
    flow = { step: "waiting", name };
    try {
      await live.daemon!.call("peers.pair", target);
    } catch (e) {
      flow = { step: "failed", text: describe(e) };
    }
  }

  async function answer(accept: boolean) {
    if (flow.step !== "code") return;
    const { code, name } = flow;
    flow = accept ? { step: "answered", code, name } : { step: "idle" };
    try {
      await live.daemon!.call("peers.confirm", { accept });
    } catch (e) {
      flow = { step: "failed", text: describe(e) };
    }
  }

  async function cancel() {
    flow = { step: "idle" };
    await live.daemon?.call("peers.cancel").catch(() => {});
  }

  async function remove(p: Peer) {
    error = notice = "";
    try {
      const r = await live.daemon!.call("peers.remove", { id: p.id });
      if (r.restart_needed) notice = `${p.name} is forgotten. The link stays until the bridge restarts.`;
      await refresh();
    } catch (e) {
      error = describe(e);
    }
  }

  const osName = (os: string | null) => (os === "macos" ? "Mac" : os === "windows" ? "Windows" : "");
  const validIp = $derived(/^\d{1,3}(\.\d{1,3}){3}$/.test(manual.trim()));
</script>

{#if flow.step !== "idle"}
  <section class="pairing">
    {#if flow.step === "waiting"}
      <p class="faint">Pairing with {flow.name}</p>
      <h2>Start pairing on the other computer too</h2>
      <p class="muted">Choose this computer there under Devices, or run <span class="mono">--pair</span>. The same code then appears on both screens.</p>
      <p class="waiting faint"><span class="dot"></span> Waiting for the other computer</p>
      <div class="buttons"><button class="btn" onclick={cancel}>Cancel</button></div>
    {:else if flow.step === "code" || flow.step === "answered"}
      <p class="faint">Pairing with {flow.name}</p>
      <PairingCode code={flow.code} />
      {#if flow.step === "code"}
        <h2>Does {flow.name} show the same six digits?</h2>
        <p class="muted">Compare them yourself. If they differ, someone else may be answering.</p>
        <div class="buttons">
          <button class="btn primary" onclick={() => answer(true)}>Yes, the same</button>
          <button class="btn" onclick={() => answer(false)}>No, they differ</button>
        </div>
      {:else}
        <h2>Waiting for {flow.name}…</h2>
        <p class="muted">Answer there as well.</p>
      {/if}
    {:else if flow.step === "done"}
      <PairingCode code="" linked />
      <h2>Paired with {flow.name}</h2>
      <p class="muted">
        {flow.restart ? "Restart the bridge on both computers to link them." : "From now on the two computers find each other by themselves."}
      </p>
      <div class="buttons"><button class="btn primary" onclick={() => (flow = { step: "idle" })}>Done</button></div>
    {:else if flow.step === "failed"}
      <h2>Not paired</h2>
      <p class="error">{flow.text}</p>
      <div class="buttons"><button class="btn" onclick={() => (flow = { step: "idle" })}>Back</button></div>
    {/if}
  </section>
{:else}
  <section class="section">
    <h3>Paired</h3>
    <div class="rows">
      {#if peers.length === 0}
        <p class="row faint">No computer is paired yet.</p>
      {/if}
      {#each peers as p}
        <div class="row">
          <span class={["presence", { here: p.found }]} title={p.found ? "On the network" : "Not seen"}></span>
          <span class="grow">{p.name} <span class="faint">{osName(p.os)}</span></span>
          <span class="mono faint">{p.addr ?? "no address yet"}</span>
          <button class="link quiet" onclick={() => remove(p)}>Forget</button>
        </div>
      {/each}
    </div>
    {#if notice}<p class="msg warn">{notice}</p>{/if}
  </section>

  <section class="section">
    <h3 class="between">
      On this network
      <button class="link" onclick={refresh} disabled={searching}>{searching ? "Looking…" : "Look again"}</button>
    </h3>
    <div class="rows">
      {#if found.length === 0}
        <p class="row faint">{searching ? "Looking for computers running Nexora Bridge…" : "No other computer found. Start Nexora Bridge there, or enter its address below."}</p>
      {/if}
      {#each found as d}
        <div class="row">
          <span class="presence here"></span>
          <span class="grow">{d.name} <span class="faint">{osName(d.os)}</span></span>
          <span class="mono faint">{d.addrs[0]}</span>
          <button class="link" onclick={() => pair({ id: d.id }, d.name)}>Pair</button>
        </div>
      {/each}
      <form class="row" onsubmit={(e) => { e.preventDefault(); if (validIp) pair({ addr: manual.trim() }, manual.trim()); }}>
        <input type="text" placeholder="Address, e.g. 192.168.0.100" bind:value={manual} class="mono grow" aria-label="Address" />
        <button class="link" disabled={!validIp}>Pair</button>
      </form>
    </div>
    {#if error}<p class="msg error">{error}</p>{/if}
  </section>
{/if}

<style>
  .between {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
  }

  .presence {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--c-idle);
    flex: none;
  }

  .presence.here {
    background: var(--c-accent);
  }

  .quiet {
    color: var(--c-text-muted);
  }

  .msg {
    padding-top: var(--sp-2);
    font-size: var(--s-small);
  }

  .pairing {
    padding: var(--sp-6) var(--sp-5);
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-3);
  }

  .pairing h2 {
    font-size: var(--s-heading);
    line-height: 1.2;
  }

  .buttons {
    display: flex;
    gap: var(--sp-2);
    padding-top: var(--sp-2);
  }

  .waiting {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--s-small);
  }

  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--c-text-faint);
    animation: breathe 1.6s ease-in-out infinite;
  }

  @keyframes breathe {
    50% {
      opacity: 0.25;
    }
  }
</style>
