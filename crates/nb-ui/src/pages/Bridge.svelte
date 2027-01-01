<script lang="ts">
  import BridgeView from "../components/BridgeView.svelte";
  import HeartbeatStrip from "../components/HeartbeatStrip.svelte";
  import RestartButton from "../components/RestartButton.svelte";
  import StateDot from "../components/StateDot.svelte";
  import { live } from "../lib/state.svelte";
  import { describe, type Direction, type Side } from "../lib/ipc";

  let { go }: { go: (page: "devices" | "diag") => void } = $props();

  let locked = $state(false);
  let error = $state("");

  const s = $derived(live.status);
  // The other computer is drawn on the left if it is there, otherwise on the right: the bridge
  // only spans sideways.
  let peerSide = $state<Side>("right");
  $effect(() => {
    live.daemon?.call("layout.get").then((l) => (peerSide = l.peer_side), () => {});
  });

  const me = $derived(s ? { os: s.device.os, name: "This " + (s.device.os === "macos" ? "Mac" : "PC") } : { os: "macos" as const, name: "This Mac" });
  const them = $derived(s?.peer ? { os: s.peer.os, name: s.peer.name } : null);
  // Input flows out of this computer, or into it; on screen that is left or right.
  const flow = $derived.by(() => {
    if (!live.flow) return null;
    const towardsPeer = live.flow === "out";
    return (peerSide !== "left") === towardsPeer ? "ltr" : "rtl";
  });

  const headline = $derived.by(() => {
    switch (live.link) {
      case "active":
        return live.flow === "out" ? `Cursor on ${s?.peer?.name}` : `Cursor on this ${s?.device.os === "macos" ? "Mac" : "PC"}`;
      case "connected":
        return `Linked with ${s?.peer?.name}`;
      case "reconnecting":
        return `Finding ${s?.peer?.name} again…`;
      case "unpaired":
        return "Not paired yet";
      default:
        return live.up ? `${s?.peer?.name ?? "The other computer"} is not there` : "Nexora Bridge is not running";
    }
  });

  const stateWord: Record<Direction["state"], string> = {
    active: "in use",
    connected: "ready",
    reconnecting: "reconnecting",
    paired: "waiting",
  };

  function since(ms: number): string {
    const m = Math.floor(ms / 60_000);
    if (m < 1) return "just now";
    if (m < 60) return `${m} min`;
    return `${Math.floor(m / 60)} h ${m % 60} min`;
  }

  async function act(fn: () => Promise<unknown>) {
    error = "";
    try {
      await fn();
    } catch (e) {
      error = describe(e);
    }
  }
</script>

<section class="hero">
  <div class="headline">
    <StateDot link={live.link} />
    <h2>{headline}</h2>
  </div>
  <BridgeView
    link={live.link}
    left={peerSide !== "left" ? me : (them ?? me)}
    right={peerSide !== "left" ? them : me}
    {flow}
    rate={live.rate} />
</section>

{#if s?.input.permission === "missing"}
  <section class="pad">
    <button class="notice" onclick={() => go("diag")}>
      macOS does not let Nexora Bridge read or move the mouse yet. Open the health check to fix it.
    </button>
  </section>
{/if}

{#if s?.other_kvm?.length}
  <section class="pad">
    <p class="notice">
      {s.other_kvm.join(" and ")} {s.other_kvm.length > 1 ? "are" : "is"} running too and can disturb the mouse at the edge. Quit {s.other_kvm.length > 1 ? "them" : "it"} while you use Nexora Bridge.
    </p>
  </section>
{/if}

{#if live.link === "unpaired"}
  <section class="pad">
    <p class="lead">Pair once with the other computer. After that they find each other by themselves, even when an address changes.</p>
    <button class="btn primary wide" onclick={() => go("devices")}>Pair a computer</button>
  </section>
{:else if !live.up}
  <section class="pad">
    <p class="lead">The part that shares the mouse and keyboard is not running on this computer.</p>
    <RestartButton start />
  </section>
{:else if s}
  <section class="pad grid">
    <div class="card dirs">
      {#each [["outgoing", s.outgoing, `This ${s.device.os === "macos" ? "Mac" : "PC"} → ${s.peer?.name}`], ["incoming", s.incoming, `${s.peer?.name} → this ${s.device.os === "macos" ? "Mac" : "PC"}`]] as [key, d, label]}
        {#if d && typeof d === "object"}
          <div class="dir">
            <span class="dir-label">{label}</span>
            <span class={["dir-state", { active: d.state === "active", warn: d.state === "reconnecting" }]}>
              {stateWord[d.state]}
            </span>
            <span class="mono faint">{since(d.since_ms)}</span>
          </div>
        {/if}
      {/each}
      <div class="facts">
        <span><span class="label">Address</span> <span class="mono">{s.peer?.addr ?? "—"}</span></span>
        <span><span class="label">Clipboard</span> {s.clipboard.enabled ? `on · ${s.clipboard.limit_mb} MB` : "off"}</span>
      </div>
    </div>

    <div class="card">
      <HeartbeatStrip samples={live.rtt} p50={live.percentiles?.p50 ?? null} p99={live.percentiles?.p99 ?? null} />
    </div>

    <div class="actions">
      <button class="btn" disabled={live.link !== "connected" && live.link !== "active"}
        onclick={() => act(() => live.daemon!.call("control.switch", { to: live.flow === "out" ? "local" : "peer" }))}>
        {live.flow === "out" ? "Bring the cursor here" : `Move the cursor to ${s.peer?.name}`}
      </button>
      <label class="lock">
        <input type="checkbox" bind:checked={locked}
          onchange={() => act(() => live.daemon!.call("control.lock", { locked }))} />
        <span class="track"><span class="knob"></span></span>
        Keep the cursor here
      </label>
    </div>
    {#if error}<p class="error">{error}</p>{/if}
  </section>
{/if}


<style>
  .hero {
    padding: var(--sp-4) var(--sp-5) 0;
  }

  .headline {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-1);
  }

  h2 {
    font-size: var(--s-heading);
    font-weight: 600;
  }

  .pad {
    padding: var(--sp-2) var(--sp-5) var(--sp-4);
  }

  .grid {
    display: grid;
    gap: var(--sp-3);
  }

  .lead {
    color: var(--c-text-muted);
    margin: 0 0 var(--sp-4);
  }

  .wide {
    width: 100%;
    height: 38px;
  }

  .dirs {
    padding: var(--sp-2) var(--sp-4) var(--sp-3);
  }

  .dir {
    display: grid;
    grid-template-columns: 1fr auto 64px;
    align-items: center;
    gap: var(--sp-3);
    height: 34px;
    border-bottom: 1px solid var(--c-hairline);
  }

  .dir-label {
    color: var(--c-text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dir-state {
    font-weight: 500;
  }

  .dir-state.active {
    color: var(--c-accent);
  }

  .dir-state.warn {
    color: var(--c-warning);
  }

  .faint {
    color: var(--c-text-faint);
    font-size: var(--s-small);
    text-align: right;
  }

  .facts {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-3);
    white-space: nowrap;
    padding-top: var(--sp-3);
    color: var(--c-text-muted);
  }

  .facts .label {
    margin-right: var(--sp-1);
  }

  .actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
  }

  /* A long computer name is cut, not wrapped out of the button. */
  .actions .btn {
    min-width: 0;
    padding: 0 var(--sp-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lock {
    flex: none;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--c-text-muted);
    cursor: pointer;
  }

  .lock input {
    position: absolute;
    opacity: 0;
  }

  .track {
    width: 28px;
    height: 16px;
    border-radius: 8px;
    border: 1px solid var(--c-hairline);
    background: var(--c-surface-raised);
    position: relative;
    transition: background var(--m-fast) var(--m-ease);
  }

  .knob {
    position: absolute;
    top: 2px;
    left: 2px;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--c-text-faint);
    transition: transform var(--m-base) var(--m-ease), background var(--m-base) var(--m-ease);
  }

  .lock input:checked + .track {
    background: var(--c-accent-soft);
    border-color: var(--c-accent);
  }

  .lock input:checked + .track .knob {
    transform: translateX(12px);
    background: var(--c-accent);
  }

  .lock input:focus-visible + .track {
    outline: 1.5px solid var(--c-accent);
    outline-offset: 2px;
  }

  .error {
    color: var(--c-error);
    margin: 0;
  }

  .notice {
    width: 100%;
    margin: 0;
    text-align: left;
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--c-warning);
    border-radius: var(--r-medium);
    color: var(--c-warning);
    background: transparent;
  }
</style>
