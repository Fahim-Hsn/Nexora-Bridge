<script lang="ts">
  import Glyph from "./components/Glyph.svelte";
  import Bridge from "./pages/Bridge.svelte";
  import Clipboard from "./pages/Clipboard.svelte";
  import Devices from "./pages/Devices.svelte";
  import Keys from "./pages/Keys.svelte";
  import Diagnostics from "./pages/Diagnostics.svelte";
  import About from "./pages/About.svelte";
  import { live } from "./lib/state.svelte";
  import { trayState } from "./lib/system";

  type Page = "bridge" | "clipboard" | "devices" | "keys" | "diag" | "about";
  const pages: { id: Page; label: string }[] = [
    { id: "bridge", label: "Bridge" },
    { id: "clipboard", label: "Clipboard" },
    { id: "devices", label: "Devices" },
    { id: "keys", label: "Keys" },
    { id: "diag", label: "Health" },
  ];

  const initial = new URLSearchParams(location.search).get("page") as Page | null;
  let page = $state<Page>(initial && [...pages.map((p) => p.id), "about"].includes(initial) ? initial : "bridge");

  // On macOS the window has no title bar; the traffic lights sit over this header.
  const mac = navigator.userAgent.includes("Mac") && "__TAURI_INTERNALS__" in window;

  live.start();
  // The tray mirrors the link and offers the same controls (see src-tauri/src/main.rs).
  $effect(() => {
    trayState({
      link: live.link,
      peer: live.status?.peer?.name ?? null,
      cursor: live.cursor,
      locked: live.locked,
      clipboard: live.status?.clipboard.enabled ?? false,
      rtt_ms: live.percentiles ? live.percentiles.p50 / 1000 : null,
    });
  });

  // Cmd/Ctrl+1…5 picks a page.
  function key(e: KeyboardEvent) {
    if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return;
    const i = Number(e.key) - 1;
    if (i >= 0 && i < pages.length) {
      e.preventDefault();
      page = pages[i].id;
    }
  }

  const titles: Record<Page, string> = {
    bridge: "Nexora Bridge",
    clipboard: "Clipboard",
    devices: "Devices",
    keys: "Keys",
    diag: "Health check",
    about: "About",
  };
</script>

<svelte:window onkeydown={key} />

<div class="shell">
  <header class={[{ mac: mac }]} data-tauri-drag-region>
    <h1 data-tauri-drag-region>{titles[page]}</h1>
    <button class={["icon", { on: page === "about" }]} onclick={() => (page = page === "about" ? "bridge" : "about")}
      aria-label="About">
      <Glyph name="info" size={18} />
    </button>
  </header>

  <main>
    {#if page === "bridge"}
      <Bridge go={(p: Page) => (page = p)} />
    {:else if page === "clipboard"}
      <Clipboard />
    {:else if page === "devices"}
      <Devices />
    {:else if page === "keys"}
      <Keys />
    {:else if page === "diag"}
      <Diagnostics />
    {:else}
      <About />
    {/if}
  </main>

  <nav>
    {#each pages as p}
      <button class={[{ current: page === p.id }]} onclick={() => (page = p.id)} aria-current={page === p.id ? "page" : undefined}>
        {p.label}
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
    height: 40px;
    padding: 0 var(--sp-3) 0 var(--sp-5);
    border-bottom: 1px solid var(--c-hairline);
  }

  header.mac {
    padding-left: 84px;
  }

  h1 {
    font-size: var(--s-small);
    font-weight: 500;
    color: var(--c-text-muted);
    letter-spacing: 0;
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

  nav {
    display: flex;
    justify-content: space-between;
    border-top: 1px solid var(--c-hairline);
    background: var(--c-bg);
    padding: 0 var(--sp-5);
    height: 44px;
  }

  nav button {
    color: var(--c-text-faint);
    font-size: var(--s-small);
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

  /* The current page: a short rule on the window's edge above the word. */
  nav button.current::before {
    content: "";
    position: absolute;
    top: -1px;
    left: 0;
    right: 0;
    height: 2px;
    background: var(--c-text);
  }
</style>
