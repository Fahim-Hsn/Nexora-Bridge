<script lang="ts">
  // The desk seen from above: both computers' screens to scale, side by side as they stand,
  // the cursor on the one it is on. Click the other screen to switch; drag the other computer
  // across to tell the bridge it stands on the other side.
  import { live } from "../lib/state.svelte";
  import { describe, type Os, type Screen } from "../lib/ipc";

  let { onpair }: { onpair: () => void } = $props();

  const W = 380;
  const H = 148;
  const PAD = 8;
  const GAP = 3;

  let drag = $state<{ x0: number; dx: number; moved: boolean } | null>(null);
  let error = $state("");
  let restart = $state(false);

  // macOS reports points, Windows pixels (docs/IPC.md): compare in points.
  function extent(screens: Screen[], os: Os | undefined) {
    const d = (s: Screen) => (os === "windows" ? s.scale : 1);
    const x0 = Math.min(...screens.map((s) => s.x / d(s)));
    const y0 = Math.min(...screens.map((s) => s.y / d(s)));
    return {
      w: Math.max(...screens.map((s) => (s.x + s.w) / d(s))) - x0,
      h: Math.max(...screens.map((s) => (s.y + s.h) / d(s))) - y0,
    };
  }

  const known = $derived((live.layout?.peer.length ?? 0) > 0);

  const geo = $derived.by(() => {
    const l = live.layout;
    const local = l && l.local.length ? extent(l.local, live.status?.device.os) : { w: 1470, h: 956 };
    // The other computer's screens are not shared in v0.6: a 16:9 screen a little larger.
    const peer = l && l.peer.length ? extent(l.peer, live.status?.peer?.os) : { w: local.h * 1.25 * (16 / 9), h: local.h * 1.25 };
    const k = Math.min((W - 2 * PAD - GAP) / (local.w + peer.w), (H - 2 * PAD) / Math.max(local.h, peer.h));
    const lw = local.w * k, lh = local.h * k, pw = peer.w * k, ph = peer.h * k;
    const x0 = (W - (lw + GAP + pw)) / 2;
    const right = (l?.peer_side ?? "right") === "right";
    // Bottoms aligned, as screens stand on a desk.
    const base = H / 2 + Math.max(lh, ph) / 2;
    return {
      local: { x: right ? x0 : x0 + pw + GAP, y: base - lh, w: lw, h: lh },
      peer: { x: right ? x0 + lw + GAP : x0, y: base - ph, w: pw, h: ph },
      right,
    };
  });

  const link = $derived(live.link);
  const canSwitch = $derived((link === "connected" || link === "active") && !live.locked);
  const onPeer = $derived(live.cursor === "peer");

  // The edge the cursor crosses: the touching sides, over the height both screens share.
  const edge = $derived.by(() => {
    const { local: a, peer: b, right } = geo;
    const x = right ? a.x + a.w + GAP / 2 : a.x - GAP / 2;
    return { x, y1: Math.max(a.y, b.y) + 4, y2: Math.min(a.y + a.h, b.y + b.h) - 4 };
  });

  const cursorAt = $derived.by(() => {
    const r = onPeer ? geo.peer : geo.local;
    return { x: r.x + r.w * 0.58, y: r.y + r.h * 0.42 };
  });

  const res = (screens: Screen[] | undefined) =>
    screens && screens[0] ? `${screens[0].w}×${screens[0].h}` : "";

  async function switchTo(to: "peer" | "local") {
    if (!canSwitch || (to === "peer") === onPeer) return;
    error = "";
    try {
      await live.daemon!.call("control.switch", { to });
    } catch (e) {
      error = describe(e);
    }
  }

  function down(e: PointerEvent) {
    if (link === "unpaired") return;
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    drag = { x0: e.clientX, dx: 0, moved: false };
  }

  function move(e: PointerEvent) {
    if (!drag) return;
    const dx = e.clientX - drag.x0;
    drag = { ...drag, dx, moved: drag.moved || Math.abs(dx) > 4 };
  }

  async function up() {
    const d = drag;
    drag = null;
    if (!d) return;
    if (!d.moved) {
      // A click, not a drag.
      switchTo("peer");
      return;
    }
    const centre = geo.peer.x + geo.peer.w / 2 + d.dx;
    const side = centre > geo.local.x + geo.local.w / 2 ? "right" : "left";
    if (!live.layout || side === live.layout.peer_side) return;
    error = "";
    try {
      const r = await live.daemon!.call("layout.set", { peer_side: side });
      live.layout = { ...live.layout, peer_side: side };
      restart = r.restart_needed;
    } catch (e) {
      error = describe(e);
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (link === "unpaired") onpair();
      else switchTo("peer");
    }
  }
</script>

<figure class="map">
  <svg viewBox="0 0 {W} {H}" width={W} height={H} role="img" aria-label="The two screens on the desk">
    <!-- This computer -->
    <g class={["screen", { live: !onPeer && link !== "down", clickable: canSwitch && onPeer }]}
      role="button" tabindex={canSwitch && onPeer ? 0 : -1} aria-label="Bring the cursor here"
      onclick={() => switchTo("local")}
      onkeydown={(e) => (e.key === "Enter" || e.key === " ") && switchTo("local")}>
      <rect x={geo.local.x} y={geo.local.y} width={geo.local.w} height={geo.local.h} rx="3" />
      <text x={geo.local.x + 8} y={geo.local.y + geo.local.h - 20} class="name">{live.localName}</text>
      <text x={geo.local.x + 8} y={geo.local.y + geo.local.h - 8} class="res">{res(live.layout?.local)}</text>
    </g>

    <!-- The other computer -->
    <g class={["screen", "peer", link, { live: onPeer, clickable: (canSwitch && !onPeer) || link === "unpaired", dragging: drag?.moved }]}
      transform="translate({drag?.moved ? drag.dx : 0} 0)"
      role="button" tabindex="0"
      aria-label={link === "unpaired" ? "Pair a computer" : `Switch to ${live.peerName}, or drag to the other side`}
      onpointerdown={down} onpointermove={move} onpointerup={up}
      onclick={() => link === "unpaired" && onpair()} onkeydown={key}>
      <rect x={geo.peer.x} y={geo.peer.y} width={geo.peer.w} height={geo.peer.h} rx="3" />
      {#if link === "unpaired"}
        <text x={geo.peer.x + geo.peer.w / 2} y={geo.peer.y + geo.peer.h / 2 + 4} class="add">+ Pair a computer</text>
      {:else}
        <text x={geo.peer.x + 8} y={geo.peer.y + geo.peer.h - 20} class="name">{live.peerName}</text>
        <text x={geo.peer.x + 8} y={geo.peer.y + geo.peer.h - 8} class="res">
          {known ? res(live.layout?.peer) : link === "reconnecting" ? "finding it…" : link === "down" ? "not connected" : ""}
        </text>
      {/if}
    </g>

    {#if link === "connected" || link === "active"}
      <line class="edge" x1={edge.x} x2={edge.x} y1={edge.y1} y2={edge.y2} />
      <!-- The cursor: an arrow, moved with the control. -->
      <path class="cursor" style="transform: translate({cursorAt.x}px, {cursorAt.y}px)"
        d="M0 0 L0 13 L3.5 9.8 L6 15 L8 14 L5.6 8.8 L10 8.6 Z" />
    {/if}
  </svg>

  <figcaption>
    {#if error}
      <span class="error">{error}</span>
    {:else if restart}
      <span class="warn">Restart the bridge here to use the new side, and on {live.peerName} put this computer on the {live.layout?.peer_side === "right" ? "left" : "right"}.</span>
    {:else if link === "connected" || link === "active"}
      <span class="faint">{live.locked ? "The cursor is kept here." : `Click a screen to move the cursor; drag ${live.peerName} to its side.`}</span>
    {/if}
  </figcaption>
</figure>

<style>
  .map {
    margin: 0;
  }

  svg {
    display: block;
    width: 100%;
    height: auto;
    overflow: visible;
  }

  .screen rect {
    fill: var(--c-surface);
    stroke: var(--c-text-faint);
    stroke-width: 1;
    transition:
      stroke var(--m-base) var(--m-ease),
      fill var(--m-base) var(--m-ease);
  }

  .screen.live rect {
    stroke: var(--c-accent);
    stroke-width: 1.5;
    fill: var(--c-accent-soft);
  }

  .screen.clickable {
    cursor: pointer;
  }

  .screen.clickable:hover rect {
    stroke: var(--c-text-muted);
  }

  .screen.peer {
    cursor: grab;
  }

  .screen.peer.dragging {
    cursor: grabbing;
    opacity: 0.85;
  }

  .screen.peer.reconnecting rect {
    stroke: var(--c-warning);
    stroke-dasharray: 4 3;
  }

  .screen.peer.down rect,
  .screen.peer.unpaired rect {
    stroke: var(--c-idle);
    stroke-dasharray: 4 3;
    fill: transparent;
  }

  .screen.peer.unpaired {
    cursor: pointer;
  }

  .screen:focus-visible {
    outline: none;
  }

  .screen:focus-visible rect {
    stroke: var(--c-text);
  }

  .name {
    font-size: 11px;
    font-weight: 500;
    fill: var(--c-text);
  }

  .res {
    font-family: var(--f-mono);
    font-size: 9.5px;
    fill: var(--c-text-faint);
  }

  .add {
    font-size: 12px;
    font-weight: 500;
    fill: var(--c-accent);
    text-anchor: middle;
  }

  .edge {
    stroke: var(--c-accent);
    stroke-width: 2;
    stroke-linecap: round;
  }

  .cursor {
    fill: var(--c-text);
    stroke: var(--c-bg);
    stroke-width: 1;
    stroke-linejoin: round;
    transition: transform var(--m-slow) var(--m-ease);
    pointer-events: none;
  }

  figcaption {
    min-height: 18px;
    padding-top: var(--sp-2);
    font-size: var(--s-small);
  }
</style>
