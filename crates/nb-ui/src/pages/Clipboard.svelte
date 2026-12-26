<script lang="ts">
  // What crossed and when; never what it was. Pause the sync, or change the largest copy.
  import { live } from "../lib/state.svelte";
  import { describe, type ClipItem } from "../lib/ipc";
  import { ago, size } from "../lib/format";

  let error = $state("");
  let notice = $state("");
  let limit = $state<number | null>(null);
  let savedLimit = $state<number | null>(null);
  // Re-render the "x min ago" times.
  let now = $state(Date.now());

  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  $effect(() => {
    const d = live.daemon;
    if (!d || !live.up) return;
    live.refreshClips();
    d.call("config.get").then(
      (c) => (limit = savedLimit = c.clipboard_mb),
      () => {},
    );
  });

  const enabled = $derived(live.status?.clipboard.enabled ?? false);
  const peer = $derived(live.peerName);

  async function toggle(on: boolean) {
    error = "";
    try {
      await live.daemon!.call("clipboard.set", { enabled: on });
      if (live.status) live.status = { ...live.status, clipboard: { ...live.status.clipboard, enabled: on } };
    } catch (e) {
      error = describe(e);
    }
  }

  async function saveLimit() {
    if (limit == null || limit === savedLimit) return;
    error = notice = "";
    try {
      const r = await live.daemon!.call("config.set", { clipboard_mb: limit });
      savedLimit = limit;
      notice = r.restart_needed.length ? "Saved. Restart the bridge to use the new limit." : "Saved.";
    } catch (e) {
      error = describe(e);
    }
  }

  const line = (c: ClipItem) => (c.dir === "sent" ? `to ${peer}` : `from ${peer}`);
</script>

<section class="section">
  <div class="rows">
    <div class="row">
      <label class="switch grow">
        <input type="checkbox" checked={enabled} disabled={!live.up} onchange={(e) => toggle(e.currentTarget.checked)} />
        <span></span>
        Take the clipboard along
      </label>
    </div>
    <p class="explain muted">
      When the cursor crosses, the last thing you copied goes with it: text, or an image as PNG.
      A pause lasts until you turn it back on or the bridge restarts.
    </p>
    <div class="row">
      <span class="grow muted">Largest copy</span>
      <input type="number" min="0" max="500" bind:value={limit} onchange={saveLimit} disabled={limit == null} />
      <span class="faint">MB</span>
    </div>
  </div>
  {#if error}<p class="msg error">{error}</p>{:else if notice}<p class="msg faint">{notice}</p>{/if}
</section>

<section class="section">
  <h3>Recently crossed</h3>
  {#if live.clips === null}
    <p class="faint empty">This daemon does not keep the list yet.</p>
  {:else if live.clips.length === 0}
    <p class="faint empty">Nothing yet. Copy something, then move the cursor to {peer}.</p>
  {:else}
    <div class="rows">
      {#each live.clips as c (c.t_ms + c.dir)}
        <div class="row">
          <span class={["dir", c.dir]} aria-hidden="true">{c.dir === "sent" ? "↗" : "↙"}</span>
          <span class="grow">{c.kind === "image" ? "Image" : "Text"} <span class="faint">{line(c)}</span></span>
          <span class="mono">{size(c.bytes)}</span>
          <span class="faint when">{ago(c.t_ms, now)}</span>
        </div>
      {/each}
    </div>
  {/if}
  <p class="foot faint">
    Only the kind, size and time are kept, never what was copied, and only until the bridge restarts.
    Copies a password manager marks as private never cross.
  </p>
</section>

<style>
  .explain {
    font-size: var(--s-small);
    padding: var(--sp-2) 0 var(--sp-3);
    border-bottom: 1px solid var(--c-hairline);
  }

  input[type="number"] {
    width: 64px;
    text-align: right;
  }

  .msg {
    padding-top: var(--sp-2);
    font-size: var(--s-small);
  }

  .empty {
    padding: var(--sp-3) 0;
    border-top: 1px solid var(--c-hairline);
  }

  .dir {
    width: 14px;
    font-family: var(--f-mono);
    color: var(--c-text-faint);
  }

  .dir.received {
    color: var(--c-accent);
  }

  .when {
    min-width: 72px;
    text-align: right;
    font-size: var(--s-small);
  }

  .foot {
    font-size: var(--s-small);
    padding: var(--sp-3) 0 var(--sp-5);
  }
</style>
