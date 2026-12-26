<script lang="ts">
  // Return hotkeys and modifier remapping: config.toml without editing it. The clipboard limit
  // lives on the Clipboard page.
  import { live } from "../lib/state.svelte";
  import { describe, type Config } from "../lib/ipc";

  let config = $state<Config | null>(null);
  let saved = $state<Config | null>(null);
  let error = $state("");
  let notice = $state("");
  let recording = $state(false);

  $effect(() => {
    live.daemon?.call("config.get").then(
      (c) => {
        config = structuredClone(c);
        saved = c;
      },
      (e) => (error = describe(e)),
    );
  });

  const MODIFIERS = ["LeftCtrl", "LeftShift", "LeftAlt", "LeftCmd", "RightCtrl", "RightShift", "RightAlt", "RightCmd"];
  const pretty = (k: string) => k.replace(/^(Left|Right)/, "$1 ").replace("Cmd", "Cmd / Win").replace("Alt", "Alt / Option");

  const dirty = $derived(JSON.stringify(config) !== JSON.stringify(saved));

  /** Records a hotkey from the keyboard, in the names of CONFIG.md. */
  function record(e: KeyboardEvent) {
    if (!recording || !config) return;
    e.preventDefault();
    const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Win"].filter(Boolean);
    const named: Record<string, string> = { Escape: "Esc", " ": "Space", ArrowLeft: "Left", ArrowRight: "Right", ArrowUp: "Up", ArrowDown: "Down" };
    if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return;
    if (mods.length === 0) {
      error = "A hotkey needs at least one of Ctrl, Shift, Alt or Win.";
      return;
    }
    const key = named[e.key] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
    const combo = [...mods, key].join("+");
    if (!config.return_hotkeys.includes(combo)) config.return_hotkeys = [...config.return_hotkeys, combo];
    recording = false;
    error = "";
  }

  function setRemap(from: string, to: string) {
    if (!config) return;
    const remap = { ...config.remap };
    if (to === from || to === "") delete remap[from];
    else remap[from] = to;
    config.remap = remap;
  }

  async function save() {
    if (!config) return;
    error = notice = "";
    try {
      const r = await live.daemon!.call("config.set", config);
      saved = structuredClone($state.snapshot(config)) as Config;
      notice = r.restart_needed.length ? "Saved. Restart the bridge to use the new settings." : "Saved.";
    } catch (e) {
      error = describe(e);
    }
  }
</script>

<svelte:window onkeydown={record} />

{#if config}
  <section class="section">
    <h3>Take control back</h3>
    <p class="muted explain">Any of these brings the cursor home, even if the other computer hangs.</p>
    <div class="rows">
      {#each config.return_hotkeys as hk}
        <div class="row">
          <span class="grow mono">{hk}</span>
          {#if config.return_hotkeys.length > 1}
            <button class="link quiet" onclick={() => (config!.return_hotkeys = config!.return_hotkeys.filter((h) => h !== hk))}>Remove</button>
          {/if}
        </div>
      {/each}
      <div class="row">
        <button class={["link", { recording }]} onclick={() => (recording = !recording)}>
          {recording ? "Press the keys now…" : "Add a hotkey"}
        </button>
      </div>
    </div>
  </section>

  <section class="section">
    <h3>Modifier keys from the other computer</h3>
    <p class="muted explain">Pressed there, becomes this here. Ctrl and Cmd swap by default, so copy and paste feel native.</p>
    <div class="rows">
      {#each ["LeftCtrl", "LeftCmd", "RightCtrl", "RightCmd", "LeftAlt"] as from}
        <div class="row">
          <span class="grow">{pretty(from)}</span>
          <span class="faint">→</span>
          <select value={config.remap[from] ?? from} onchange={(e) => setRemap(from, (e.target as HTMLSelectElement).value)}>
            {#each MODIFIERS as to}
              <option value={to}>{to === from ? "unchanged" : pretty(to)}</option>
            {/each}
          </select>
        </div>
      {/each}
    </div>
  </section>

  <section class="section save">
    {#if error}<p class="error">{error}</p>{:else if notice}<p class="faint">{notice}</p>{/if}
    <button class="btn primary" disabled={!dirty} onclick={save}>Save</button>
  </section>
{:else if error}
  <section class="section"><p class="error">{error}</p></section>
{/if}

<style>
  .explain {
    font-size: var(--s-small);
    padding-bottom: var(--sp-2);
  }

  .quiet {
    color: var(--c-text-muted);
  }

  .recording {
    color: var(--c-warning);
  }

  select {
    min-width: 150px;
  }

  .save {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-3);
    /* Stays in view while the page scrolls. */
    position: sticky;
    bottom: 0;
    margin-top: var(--sp-4);
    padding-top: var(--sp-3);
    padding-bottom: var(--sp-3);
    background: var(--c-bg);
    border-top: 1px solid var(--c-hairline);
  }

  .save p {
    margin-right: auto;
    font-size: var(--s-small);
  }
</style>
