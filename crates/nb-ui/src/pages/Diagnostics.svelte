<script lang="ts">
  // The health check: a vertical list where each check resolves in turn, and every failure
  // offers its fix in one click.
  import { live } from "../lib/state.svelte";
  import { describe, type DiagCheck, type DiagFix, type DiagStatus } from "../lib/ipc";
  import { exportFolder, reveal, runFix } from "../lib/system";

  const ORDER: { id: DiagCheck; title: string }[] = [
    { id: "peer_found", title: "The other computer is on the network" },
    { id: "connection", title: "Connection and round trip" },
    { id: "packet_loss", title: "No packets lost" },
    { id: "input_capture", title: "Mouse and keyboard are read" },
    { id: "other_kvm", title: "No other mouse sharing program" },
    { id: "permissions", title: "macOS permissions" },
    { id: "firewall", title: "Windows firewall" },
  ];

  const FIX_LABEL: Record<DiagFix, string> = {
    open_accessibility_settings: "Open Accessibility settings",
    open_input_monitoring_settings: "Open Input Monitoring settings",
    open_firewall_settings: "Open firewall settings",
    open_network_settings: "Open network settings",
    restart_daemon: "Restart the daemon",
  };

  type Row = { status: DiagStatus | "waiting"; detail?: string; fix?: DiagFix };
  let rows = $state<Record<string, Row>>({});
  let running = $state(false);
  let ran = $state(false);
  let error = $state("");
  let exported = $state("");

  $effect(() => {
    const d = live.daemon;
    if (!d) return;
    // `?demo=run` starts the check at once, for screenshots against the fake daemon.
    if (new URLSearchParams(location.search).get("demo") === "run") queueMicrotask(run);
    return d.on("diag", (e) => {
      if ("done" in e) {
        running = false;
        return;
      }
      rows[e.check] = { status: e.status, detail: e.detail, fix: e.fix };
    });
  });

  async function run() {
    error = "";
    rows = Object.fromEntries(ORDER.map((c) => [c.id, { status: "waiting" }]));
    running = true;
    ran = true;
    try {
      await live.daemon!.call("diag.run");
    } catch (e) {
      running = false;
      error = describe(e);
    }
  }

  async function exportZip() {
    error = "";
    try {
      const r = await live.daemon!.call("diag.export", { path: await exportFolder() });
      exported = r.file;
    } catch (e) {
      error = describe(e);
    }
  }
</script>

<section class="pad">
  <p class="muted">Checks everything a link needs, one step at a time.</p>
  <ol class="checks">
    {#each ORDER.map((c) => ({ c, r: rows[c.id] ?? { status: "waiting" } })) as { c, r }, i}
      <li class={r.status}>
        <span class="mark" aria-label={r.status}>
          {#if r.status === "running"}
            <span class="spin"></span>
          {:else if r.status === "ok"}
            <svg viewBox="0 0 16 16" width="16" height="16"><path d="M3.5 8.5l3 3 6-7" /></svg>
          {:else if r.status === "fail"}
            <svg viewBox="0 0 16 16" width="16" height="16"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7" /></svg>
          {:else if r.status === "warn"}
            <svg viewBox="0 0 16 16" width="16" height="16"><path d="M8 4v5M8 11.5v.2" /></svg>
          {:else if r.status === "skipped"}
            <svg viewBox="0 0 16 16" width="16" height="16"><path d="M4.5 8h7" /></svg>
          {:else}
            <span class="num-mark">{i + 1}</span>
          {/if}
        </span>
        <div class="body">
          <span class="title">{c.title}</span>
          {#if r.detail}<span class={["detail", { mono: c.id === "connection" || c.id === "packet_loss" }]}>{r.detail}</span>{/if}
          {#if r.fix && (r.status === "fail" || r.status === "warn")}
            <button class="btn small" onclick={() => runFix(r.fix!)}>{FIX_LABEL[r.fix]}</button>
          {/if}
        </div>
      </li>
    {/each}
  </ol>

  <div class="actions">
    <button class="btn" onclick={exportZip} disabled={running}>Export for support</button>
    <button class="btn primary" onclick={run} disabled={running || !live.up}>{running ? "Checking…" : ran ? "Check again" : "Run the check"}</button>
  </div>
  {#if exported}
    <p class="ok">Saved <button class="mono path" onclick={() => reveal(exported)}>{exported}</button></p>
  {/if}
  {#if error}<p class="error">{error}</p>{/if}
</section>

<style>
  .pad {
    padding: var(--sp-4) var(--sp-5);
  }

  .muted {
    color: var(--c-text-muted);
    margin: 0 0 var(--sp-4);
  }

  .checks {
    list-style: none;
    margin: 0;
    padding: 0;
    position: relative;
  }

  .checks li {
    display: flex;
    gap: var(--sp-3);
    padding-bottom: var(--sp-4);
    position: relative;
  }

  /* The thread between the marks. */
  .checks li:not(:last-child)::before {
    content: "";
    position: absolute;
    left: 11px;
    top: 26px;
    bottom: 2px;
    width: 1px;
    background: var(--c-hairline);
  }

  .mark {
    width: 23px;
    height: 23px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: 50%;
    border: 1px solid var(--c-hairline);
    background: var(--c-surface);
    color: var(--c-text-faint);
  }

  .mark svg {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.8;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  .num-mark {
    font: 500 10px var(--f-mono);
  }

  li.ok .mark {
    color: var(--c-accent);
    border-color: var(--c-accent);
  }

  li.fail .mark {
    color: var(--c-error);
    border-color: var(--c-error);
  }

  li.warn .mark {
    color: var(--c-warning);
    border-color: var(--c-warning);
  }

  li.skipped .title,
  li.waiting .title {
    color: var(--c-text-faint);
  }

  .spin {
    width: 13px;
    height: 13px;
    border-radius: 50%;
    border: 1.5px solid var(--c-hairline);
    border-top-color: var(--c-accent);
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  .body {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    padding-top: 2px;
  }

  .title {
    font-weight: 500;
  }

  .detail {
    color: var(--c-text-muted);
    font-size: var(--s-small);
  }

  li.fail .detail {
    color: var(--c-error);
  }

  .btn.small {
    margin-top: var(--sp-2);
    height: 28px;
    padding: 0 var(--sp-3);
    font-size: var(--s-small);
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
    margin-top: var(--sp-2);
  }

  .ok {
    color: var(--c-text-muted);
    font-size: var(--s-small);
  }

  .path {
    color: var(--c-accent);
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .error {
    color: var(--c-error);
  }
</style>
