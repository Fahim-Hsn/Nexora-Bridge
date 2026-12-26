<script lang="ts">
  // Return hotkeys, modifier remapping and the clipboard limit: config.toml without editing it.
  import RestartButton from "../components/RestartButton.svelte";
  import { live } from "../lib/state.svelte";
  import { describe, type Config } from "../lib/ipc";

  let config = $state<Config | null>(null);
  let saved = $state<Config | null>(null);
  let error = $state("");
  let notice = $state("");
  let restart = $state(false);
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
    restart = false;
    try {
      const r = await live.daemon!.call("config.set", config);
      saved = structuredClone($state.snapshot(config)) as Config;
      restart = r.restart_needed.length > 0;
      notice = restart ? "Saved. Restart Nexora Bridge to use the new settings." : "Saved.";
    } catch (e) {
      error = describe(e);
    }
  }
</script>

<svelte:window onkeydown={record} />

{#if config}
  <section class="pad">
    <h3 class="label">Take control back</h3>
    <p class="muted">Any of these brings the cursor home, even if the other computer hangs.</p>
    <div class="chips">
      {#each config.return_hotkeys as hk}
        <span class="chip mono">{hk}
          {#if config.return_hotkeys.length > 1}
            <button aria-label={`Remove ${hk}`} onclick={() => (config!.return_hotkeys = config!.return_hotkeys.filter((h) => h !== hk))}>×</button>
          {/if}
        </span>
      {/each}
      <button class={["chip add", { recording: recording }]} onclick={() => (recording = !recording)}>
        {recording ? "Press the keys…" : "+ Add"}
      </button>
    </div>
  </section>

  <section class="pad">
    <h3 class="label">Modifier keys from the other computer</h3>
    <p class="muted">Pressed there, becomes this here. Ctrl and Cmd swap by default, so copy and paste feel native.</p>
    <div class="card table">
      {#each ["LeftCtrl", "LeftCmd", "RightCtrl", "RightCmd", "LeftAlt"] as from}
        <div class="row">
          <span>{pretty(from)}</span>
          <span class="arrow">→</span>
          <select value={config.remap[from] ?? from} onchange={(e) => setRemap(from, (e.target as HTMLSelectElement).value)}>
            {#each MODIFIERS as to}
              <option value={to}>{to === from ? "unchanged" : pretty(to)}</option>
            {/each}
          </select>
        </div>
      {/each}
    </div>
  </section>

  <section class="pad">
    <h3 class="label">Clipboard</h3>
    <div class="inline">
      <label for="clip">Largest text to take along</label>
      <span><input id="clip" type="number" min="0" max="1024" bind:value={config.clipboard_mb} class="mono" /> MB</span>
    </div>
    <p class="hint">0 turns the clipboard sync off.</p>
  </section>

  <section class="pad save">
    {#if error}<p class="error">{error}</p>{/if}
    {#if notice}<p class="ok">{notice}</p>{/if}
    {#if restart}<RestartButton done={() => { restart = false; notice = ""; }} />{/if}
    <button class="btn primary" disabled={!dirty} onclick={save}>Save</button>
  </section>
{:else if error}
  <section class="pad"><p class="error">{error}</p></section>
{/if}

<style>
  .pad {
    padding: var(--sp-4) var(--sp-5) 0;
  }

  h3.label {
    margin-bottom: var(--sp-1);
  }

  .muted {
    color: var(--c-text-muted);
    margin: 0 0 var(--sp-3);
  }

  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    height: 28px;
    padding: 0 var(--sp-3);
    border: 1px solid var(--c-hairline);
    border-radius: 14px;
    background: var(--c-surface);
    font-size: var(--s-small);
  }

  .chip button {
    color: var(--c-text-faint);
    font-size: 14px;
    line-height: 1;
  }

  .chip.add {
    color: var(--c-text-muted);
    border-style: dashed;
  }

  .chip.recording {
    border-color: var(--c-accent);
    border-style: solid;
    color: var(--c-accent);
  }

  .table {
    padding: var(--sp-1) var(--sp-4);
  }

  .row {
    display: grid;
    grid-template-columns: 1fr 20px 150px;
    align-items: center;
    height: 40px;
  }

  .row + .row {
    border-top: 1px solid var(--c-hairline);
  }

  .arrow {
    color: var(--c-text-faint);
  }

  .inline {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }

  .inline input {
    width: 72px;
    text-align: right;
  }

  .hint {
    color: var(--c-text-faint);
    font-size: var(--s-small);
    margin: var(--sp-1) 0 0;
  }

  .save {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-3);
    /* Stays in view while the page scrolls. */
    position: sticky;
    bottom: 0;
    padding-top: var(--sp-3);
    padding-bottom: var(--sp-3);
    background: var(--c-bg);
    border-top: 1px solid var(--c-hairline);
  }

  .error {
    color: var(--c-error);
    margin: 0;
    margin-right: auto;
  }

  .ok {
    color: var(--c-accent);
    margin: 0;
    margin-right: auto;
  }
</style>
