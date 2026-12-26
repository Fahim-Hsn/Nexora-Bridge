<script lang="ts">
  // Paired computers, computers on the LAN, and the pairing flow with the 6-digit code.
  import RestartButton from "../components/RestartButton.svelte";
  import { live } from "../lib/state.svelte";
  import { describe, IpcError, type Discovered, type PairingPeer, type Peer } from "../lib/ipc";
  import PairingCode from "../components/PairingCode.svelte";

  let peers = $state<Peer[]>([]);
  let found = $state<Discovered[]>([]);
  let searching = $state(false);
  let error = $state("");
  let manual = $state("");
  let notice = $state("");

  /** The other computer as the flow shows it: the name mDNS gave, else its address. */
  type Who = { name: string };
  const who = (p: PairingPeer): Who => ({ name: p.name ?? p.addrs[0] ?? "the other computer" });

  type Flow =
    | { step: "idle" }
    | { step: "waiting"; name: string }
    | { step: "code"; code: string; peer: Who; until: number }
    | { step: "answered"; code: string; peer: Who }
    | { step: "done"; peer: Who; restart: boolean }
    | { step: "failed"; text: string };
  let flow = $state<Flow>({ step: "idle" });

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
      if (e.stage === "code") flow = { step: "code", code: e.code, peer: who(e.peer), until: Date.now() + e.expires_ms };
      else if (e.stage === "done") {
        flow = { step: "done", peer: who(e.peer), restart: e.restart_needed };
        refresh();
      } else flow = { step: "failed", text: describe(new IpcError(e.error)) };
    });
  });

  async function pair(target: { addr: string } | { id: string }, name: string) {
    error = "";
    flow = { step: "waiting", name };
    try {
      await live.daemon!.call("peers.pair", target);
    } catch (e) {
      flow = { step: "failed", text: describe(e) };
    }
  }

  async function answer(accept: boolean) {
    if (flow.step !== "code") return;
    const { code, peer } = flow;
    flow = accept ? { step: "answered", code, peer } : { step: "idle" };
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
      if (r.restart_needed) notice = `${p.name} is forgotten. The link stays until Nexora Bridge restarts.`;
      await refresh();
    } catch (e) {
      error = describe(e);
    }
  }

  const osName = (os: string) => (os === "macos" ? "Mac" : "Windows");
  const validIp = $derived(/^\d{1,3}(\.\d{1,3}){3}$/.test(manual.trim()));
</script>

{#if flow.step !== "idle"}
  <section class="pairing">
    {#if flow.step === "waiting"}
      <p class="label">Pairing with {flow.name}</p>
      <h2>Start pairing on the other computer too</h2>
      <p class="muted">Choose this computer there, or run <span class="mono">--pair</span>. The code appears on both screens.</p>
      <div class="spinner" aria-label="Waiting"></div>
      <button class="btn" onclick={cancel}>Cancel</button>
    {:else if flow.step === "code" || flow.step === "answered"}
      <p class="label">Pairing with {flow.peer.name}</p>
      <PairingCode code={flow.code} />
      {#if flow.step === "code"}
        <h2>Is this the same code on {flow.peer.name}?</h2>
        <p class="muted">Only say yes if both screens show exactly these six digits.</p>
        <div class="row">
          <button class="btn" onclick={() => answer(false)}>No, they differ</button>
          <button class="btn primary" onclick={() => answer(true)}>Yes, the same</button>
        </div>
      {:else}
        <h2>Waiting for {flow.peer.name}…</h2>
        <p class="muted">Answer there as well.</p>
      {/if}
    {:else if flow.step === "done"}
      <PairingCode code="" linked />
      <h2>Paired with {flow.peer.name}</h2>
      <p class="muted">
        {flow.restart ? "Restart Nexora Bridge on both computers to link them." : "From now on the two computers find each other by themselves."}
      </p>
      {#if flow.restart}<RestartButton done={() => (flow = { step: "idle" })} />{/if}
      <button class="btn primary" onclick={() => (flow = { step: "idle" })}>Done</button>
    {:else if flow.step === "failed"}
      <h2>Not paired</h2>
      <p class="error">{flow.text}</p>
      <button class="btn" onclick={() => (flow = { step: "idle" })}>Back</button>
    {/if}
  </section>
{:else}
  <section class="pad">
    <h3 class="label">Paired</h3>
    {#if peers.length === 0}
      <p class="muted">No computer is paired yet.</p>
    {:else}
      <ul class="card list">
        {#each peers as p}
          <li>
            <span class={["presence", { here: p.found }]}></span>
            <div class="who">
              <span class="name">{p.name}</span>
              <span class="meta">{osName(p.os)} · <span class="mono">{p.addr ?? "no address yet"}</span></span>
            </div>
            <button class="btn small" onclick={() => remove(p)}>Forget</button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section class="pad">
    <div class="between">
      <h3 class="label">On this network</h3>
      <button class="link" onclick={refresh} disabled={searching}>{searching ? "Looking…" : "Look again"}</button>
    </div>
    {#if found.length === 0}
      <p class="muted">{searching ? "Looking for computers running Nexora Bridge…" : "No other computer found. Start Nexora Bridge there, or enter its address."}</p>
    {:else}
      <ul class="card list">
        {#each found as d}
          <li>
            <span class="presence here"></span>
            <div class="who">
              <span class="name">{d.name}</span>
              <span class="meta">{osName(d.os)} · <span class="mono">{d.addrs[0]}</span></span>
            </div>
            <button class="btn small primary" onclick={() => pair({ id: d.id }, d.name)}>Pair</button>
          </li>
        {/each}
      </ul>
    {/if}
    <form class="manual" onsubmit={(e) => { e.preventDefault(); if (validIp) pair({ addr: manual.trim() }, manual.trim()); }}>
      <input type="text" placeholder="192.168.0.100" bind:value={manual} class="mono" aria-label="Address" />
      <button class="btn" disabled={!validIp}>Pair by address</button>
    </form>
    {#if notice}
      <p class="notice">{notice}</p>
      <RestartButton done={() => (notice = "")} />
    {/if}
    {#if error}<p class="error">{error}</p>{/if}
  </section>
{/if}

<style>
  .pad {
    padding: var(--sp-4) var(--sp-5) 0;
  }

  h3.label {
    margin-bottom: var(--sp-2);
  }

  .between {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
  }

  .link {
    color: var(--c-accent);
    font-size: var(--s-small);
  }

  .muted {
    color: var(--c-text-muted);
    margin: 0 0 var(--sp-3);
  }

  .list {
    list-style: none;
    margin: 0 0 var(--sp-3);
    padding: 0;
  }

  .list li {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-4);
  }

  .list li + li {
    border-top: 1px solid var(--c-hairline);
  }

  .presence {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--c-idle);
  }

  .presence.here {
    background: var(--c-accent);
  }

  .who {
    flex: 1;
    display: flex;
    flex-direction: column;
  }

  .name {
    font-weight: 500;
  }

  .meta {
    color: var(--c-text-faint);
    font-size: var(--s-small);
  }

  .btn.small {
    height: 28px;
    padding: 0 var(--sp-3);
    font-size: var(--s-small);
  }

  .manual {
    display: flex;
    gap: var(--sp-2);
  }

  .manual input {
    flex: 1;
  }

  .pairing {
    padding: var(--sp-6) var(--sp-5);
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: var(--sp-3);
  }

  .pairing h2 {
    font-size: var(--s-title);
    font-weight: 600;
  }

  .row {
    display: flex;
    gap: var(--sp-2);
  }

  .error {
    color: var(--c-error);
  }

  .notice {
    color: var(--c-warning);
    font-size: var(--s-small);
  }

  .spinner {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 1.5px solid var(--c-hairline);
    border-top-color: var(--c-accent);
    animation: spin 0.9s linear infinite;
    margin: var(--sp-3);
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
