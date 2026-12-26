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
    { id: "permissions", title: "macOS permissions" },
    { id: "firewall", title: "Windows firewall" },
  ];

  const FIX_LABEL: Record<DiagFix, string> = {
    open_accessibility_settings: "Open Accessibility settings",
    open_input_monitoring_settings: "Open Input Monitoring settings",
    open_firewall_settings: "Open firewall settings",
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

<section class="section">
  <p class="muted explain">Checks everything a link needs, one step at a time. It takes about six seconds.</p>
  <div class="rows">
    {#each ORDER.map((c) => ({ c, r: rows[c.id] ?? { status: "waiting" } })) as { c, r }, i}
      <div class={["row", "check", r.status]}>
        <span class="mark mono" aria-label={r.status}>
          {r.status === "ok" ? "✓" : r.status === "fail" ? "✕" : r.status === "warn" ? "!" : r.status === "skipped" ? "–" : r.status === "running" ? "…" : i + 1}
        </span>
        <div class="grow body">
          <span class="title">{c.title}</span>
          {#if r.detail}<span class={["detail", { mono: c.id === "connection" || c.id === "packet_loss" }]}>{r.detail}</span>{/if}
        </div>
        {#if r.fix && (r.status === "fail" || r.status === "warn")}
          <button class="link" onclick={() => runFix(r.fix!)}>{FIX_LABEL[r.fix]}</button>
        {/if}
      </div>
    {/each}
  </div>

  <div class="actions">
    <button class="btn" onclick={exportZip} disabled={running || !live.up}>Export for support</button>
    <button class="btn primary" onclick={run} disabled={running || !live.up}>{running ? "Checking…" : ran ? "Check again" : "Run the check"}</button>
  </div>
  {#if exported}
    <p class="msg faint">Saved <button class="mono link" onclick={() => reveal(exported)}>{exported.split(/[\\/]/).pop()}</button></p>
  {/if}
  {#if error}<p class="msg error">{error}</p>{/if}
</section>

<style>
  .explain {
    font-size: var(--s-small);
    padding-bottom: var(--sp-3);
  }

  .check {
    align-items: flex-start;
    padding: var(--sp-3) 0;
  }

  .mark {
    width: 16px;
    flex: none;
    color: var(--c-text-faint);
    text-align: center;
  }

  .ok .mark {
    color: var(--c-accent);
  }

  .fail .mark,
  .fail .detail {
    color: var(--c-error);
  }

  .warn .mark,
  .warn .detail {
    color: var(--c-warning);
  }

  .running .mark {
    color: var(--c-text);
    animation: breathe 1.2s ease-in-out infinite;
  }

  .waiting .title,
  .skipped .title {
    color: var(--c-text-faint);
  }

  .body {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .detail {
    font-size: var(--s-small);
    color: var(--c-text-muted);
  }

  .check .link {
    font-size: var(--s-small);
    text-align: right;
    max-width: 140px;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
    padding: var(--sp-4) 0 var(--sp-2);
  }

  .msg {
    font-size: var(--s-small);
    padding-bottom: var(--sp-4);
  }

  @keyframes breathe {
    50% {
      opacity: 0.3;
    }
  }
</style>
