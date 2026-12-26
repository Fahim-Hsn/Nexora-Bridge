<script lang="ts">
  // Home: a sentence about where you are working, the desk, and the facts below it.
  import DeskMap from "../components/DeskMap.svelte";
  import Latency from "../components/Latency.svelte";
  import { live } from "../lib/state.svelte";
  import { describe, type Direction } from "../lib/ipc";
  import { ago, duration, size } from "../lib/format";

  let { go }: { go: (page: "devices" | "diag" | "clipboard") => void } = $props();

  let error = $state("");
  const s = $derived(live.status);
  const peer = $derived(live.peerName);
  // "Mac" or "PC".
  const here = $derived(live.localName.slice(5));

  const headline = $derived.by(() => {
    switch (live.link) {
      case "active":
        return live.flow === "out" ? `Working on ${peer}` : `${peer} is using this ${here}`;
      case "connected":
        return `Working on this ${here}`;
      case "reconnecting":
        return `Finding ${peer}…`;
      case "unpaired":
        return "One keyboard, two computers";
      default:
        return live.up ? `${peer} is not around` : "The bridge is not running";
    }
  });

  const subline = $derived.by(() => {
    const p = live.percentiles;
    switch (live.link) {
      case "active":
      case "connected":
        return `Linked with ${peer}${s?.peer?.addr ? ` at ${s.peer.addr}` : ""}${p ? ` · ${(p.p50 / 1000).toFixed(1)} ms` : ""}`;
      case "reconnecting":
        return "The link dropped. It comes back by itself when both are on the network.";
      case "unpaired":
        return "Pair once with the other computer. After that they find each other by themselves.";
      default:
        return live.up
          ? `Waiting for ${peer} to appear on the network.`
          : "Start nexora-bridge-daemon on this computer; this window connects as soon as it runs.";
    }
  });

  const word: Record<Direction["state"], string> = {
    active: "in use",
    connected: "ready",
    reconnecting: "reconnecting",
    paired: "waiting",
  };

  const lastClip = $derived(live.clips?.[0] ?? null);

  async function act(fn: () => Promise<unknown>) {
    error = "";
    try {
      await fn();
    } catch (e) {
      error = describe(e);
    }
  }

  async function lock(on: boolean) {
    await act(async () => {
      await live.daemon!.call("control.lock", { locked: on });
      live.locked = on;
    });
  }
</script>

<section class="top">
  <h2>{headline}</h2>
  <p class="muted">{subline}</p>
</section>

{#if live.up}
  <section class="desk">
    <DeskMap onpair={() => go("devices")} />
  </section>
{/if}

{#if live.link === "unpaired"}
  <section class="section">
    <button class="btn primary" onclick={() => go("devices")}>Pair a computer</button>
  </section>
{:else if s && s.peer}
  <section class="section">
    <div class="rows">
      {#each [[`${live.localName} → ${peer}`, s.outgoing], [`${peer} → this ${here}`, s.incoming]] as const as [label, d]}
        {#if d}
          <div class="row">
            <span class="grow">{label}</span>
            <span class={{ live: d.state === "active", warn: d.state === "reconnecting", faint: d.state === "paired" }}>{word[d.state]}</span>
            <span class="mono faint since">{duration(d.since_ms)}</span>
          </div>
        {/if}
      {/each}
      <Latency samples={live.rtt} p50={live.percentiles?.p50 ?? null} p99={live.percentiles?.p99 ?? null} />
      <div class="row">
        <span class="muted">Clipboard</span>
        <span class="end grow">
          {#if !s.clipboard.enabled}
            <span class="faint">paused</span>
          {:else if lastClip}
            {lastClip.kind} · {size(lastClip.bytes)} <span class="faint">{lastClip.dir === "sent" ? "to" : "from"} {peer}, {ago(lastClip.t_ms)}</span>
          {:else}
            <span class="faint">on, nothing crossed yet</span>
          {/if}
        </span>
        <button class="link" onclick={() => go("clipboard")}>Open</button>
      </div>
    </div>
  </section>

  <section class="section actions">
    <button class="btn primary" disabled={(live.link !== "connected" && live.link !== "active") || live.locked}
      onclick={() => act(() => live.daemon!.call("control.switch", { to: live.cursor === "peer" ? "local" : "peer" }))}>
      {live.cursor === "peer" ? "Bring the cursor back" : `Switch to ${peer}`}
    </button>
    <label class="switch">
      <input type="checkbox" checked={live.locked} onchange={(e) => lock(e.currentTarget.checked)} />
      <span></span>
      Keep the cursor here
    </label>
  </section>
  {#if error}<p class="section error">{error}</p>{/if}
{/if}

{#if s?.input.permission === "missing"}
  <section class="section">
    <button class="notice" onclick={() => go("diag")}>
      macOS does not let Nexora Bridge read or move the mouse yet. <span class="link">Fix it</span>
    </button>
  </section>
{/if}

<style>
  .top {
    padding: var(--sp-5) var(--sp-5) 0;
  }

  h2 {
    font-size: var(--s-display);
    line-height: 1.15;
    letter-spacing: -0.025em;
  }

  .top p {
    padding-top: var(--sp-1);
  }

  .desk {
    padding: var(--sp-3) var(--sp-5) 0;
  }

  .live {
    color: var(--c-accent);
    font-weight: 500;
  }

  .since {
    min-width: 64px;
    text-align: right;
  }

  .actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-bottom: var(--sp-5);
  }

  .notice {
    width: 100%;
    text-align: left;
    padding: var(--sp-3) 0;
    border-top: 1px solid var(--c-warning);
    color: var(--c-warning);
  }
</style>
