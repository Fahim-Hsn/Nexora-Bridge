<script lang="ts">
  import Glyph, { type GlyphName } from "./components/Glyph.svelte";
  import Bridge from "./pages/Bridge.svelte";
  import Devices from "./pages/Devices.svelte";
  import LayoutPage from "./pages/Layout.svelte";
  import Keys from "./pages/Keys.svelte";
  import Diagnostics from "./pages/Diagnostics.svelte";
  import About from "./pages/About.svelte";
  import Permission from "./pages/Permission.svelte";
  import { live } from "./lib/state.svelte";
  import { trayState } from "./lib/system";

  type Page = "bridge" | "devices" | "layout" | "keys" | "diag" | "about";
  const pages: { id: Page; label: string; glyph: GlyphName }[] = [
    { id: "bridge", label: "Bridge", glyph: "bridge" },
    { id: "devices", label: "Devices", glyph: "devices" },
    { id: "layout", label: "Layout", glyph: "layout" },
    { id: "keys", label: "Keys", glyph: "keys" },
    { id: "diag", label: "Health", glyph: "diag" },
  ];

  const initial = new URLSearchParams(location.search).get("page") as Page | null;
  let page = $state<Page>(initial && [...pages.map((p) => p.id), "about"].includes(initial) ? initial : "bridge");

  // On macOS the window has no title bar; the traffic lights sit over this header.
  const mac = navigator.userAgent.includes("Mac") && "__TAURI_INTERNALS__" in window;

  // Windows has its own title bar with the app's name, and scrollbars that take up space.
  const windows = navigator.userAgent.includes("Windows");

  // The daemon waits for Accessibility before it does anything else (macOS only).
  const waiting = $derived(live.status?.device.os === "macos" && live.status.input.permission === "missing");

  live.start();
  $effect(() => {
    trayState(live.link);
  });

  const titles: Record<Page, string> = {
    bridge: windows ? "Bridge" : "Nexora Bridge",
    devices: "Devices",
    layout: "Layout",
    keys: "Keys",
    diag: "Health check",
    about: "About",
  };
</script>

<div class="shell">
  <header class={[{ mac: mac }]} data-tauri-drag-region>
    <h1 data-tauri-drag-region>{waiting ? "Nexora Bridge" : titles[page]}</h1>
    <button class={["icon", { on: page === "about" }]} onclick={() => (page = page === "about" ? "bridge" : "about")}
      aria-label="About">
      <Glyph name="info" size={18} />
    </button>
  </header>

  <main class={{ windows }}>
    {#if waiting}
      <Permission />
    {:else if page === "bridge"}
      <Bridge go={(p: Page) => (page = p)} />
    {:else if page === "devices"}
      <Devices />
    {:else if page === "layout"}
      <LayoutPage />
    {:else if page === "keys"}
      <Keys />
    {:else if page === "diag"}
      <Diagnostics />
    {:else}
      <About />
    {/if}
  </main>

  <nav class={{ hidden: waiting }}>
    {#each pages as p}
      <button class={[{ current: page === p.id }]} onclick={() => (page = p.id)} aria-current={page === p.id ? "page" : undefined}>
        <Glyph name={p.glyph} />
        <span>{p.label}</span>
      </button>
    {/each}
  </nav>
</div>

<style>
  .shell {
    display: grid;
    grid-template-rows: auto 1fr auto;
    height: 100%;
  }

  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 48px;
    padding: 0 var(--sp-3) 0 var(--sp-5);
    border-bottom: 1px solid var(--c-hairline);
  }

  header.mac {
    padding-left: 84px;
  }

  h1 {
    font-size: var(--s-title);
    font-weight: 500;
  }

  .icon {
    width: 32px;
    height: 32px;
    display: grid;
    place-items: center;
    border-radius: var(--r-small);
    color: var(--c-text-faint);
    transition: color var(--m-fast) var(--m-ease);
  }

  .icon:hover,
  .icon.on {
    color: var(--c-text);
  }

  main {
    overflow-y: auto;
    overflow-x: hidden;
  }

  /* A thin bar over the empty margin of the page: the content keeps its full width. */
  main.windows::-webkit-scrollbar {
    width: 6px;
  }

  main.windows::-webkit-scrollbar-thumb {
    background: var(--c-hairline);
    border-radius: 3px;
  }

  main.windows::-webkit-scrollbar-thumb:hover {
    background: var(--c-text-faint);
  }

  main.windows > :global(*) {
    width: 100vw;
  }

  nav {
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    border-top: 1px solid var(--c-hairline);
    background: var(--c-bg);
    padding: var(--sp-1) var(--sp-2) var(--sp-2);
  }

  nav.hidden {
    visibility: hidden;
  }

  nav button {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    padding: var(--sp-2) 0 var(--sp-1);
    color: var(--c-text-faint);
    font-size: var(--s-caption);
    font-weight: 500;
    position: relative;
    transition: color var(--m-fast) var(--m-ease);
  }

  nav button:hover {
    color: var(--c-text-muted);
  }

  nav button.current {
    color: var(--c-text);
  }

  nav button.current::before {
    content: "";
    position: absolute;
    top: -5px;
    left: 30%;
    right: 30%;
    height: 1.5px;
    background: var(--c-accent);
    border-radius: 1px;
  }
</style>
