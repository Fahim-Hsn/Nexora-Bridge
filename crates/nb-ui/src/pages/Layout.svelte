<script lang="ts">
  // This computer in the middle, the other one draggable all the way round it. It snaps to the
  // nearest place on an edge, and the part of the edge where the cursor crosses glows.
  import { live } from "../lib/state.svelte";
  import { describe, type Layout, type Screen } from "../lib/ipc";
  import { crossing, inTile, offset, snap, step, words, type Place } from "../lib/place";

  let layout = $state<Layout | null>(null);
  let error = $state("");
  let saved = $state(false);
  /** While dragging: how far the pointer has moved, in units of the drawing. */
  let drag: { startX: number; startY: number; dx: number; dy: number } | null = $state(null);
  let area: SVGSVGElement | undefined = $state();
  /** Answers from before the last change are old. */
  let changes = 0;

  async function load() {
    const at = changes;
    try {
      const l = await live.daemon?.call("layout.get");
      if (l && at === changes && !drag) layout = l;
    } catch (e) {
      if (!layout) error = describe(e);
    }
  }

  // Again and again, because it can also be changed on the other computer.
  $effect(() => {
    if (!live.daemon) return;
    load();
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  });

  const AREA_W = 380;
  const AREA_H = 270;
  const GAP = 3;

  function bounds(screens: Screen[]) {
    const w = Math.max(...screens.map((s) => s.x + s.w)) - Math.min(...screens.map((s) => s.x));
    const h = Math.max(...screens.map((s) => s.y + s.h)) - Math.min(...screens.map((s) => s.y));
    return { w, h };
  }

  // Both tiles have the size of this computer: the daemon lines up whole edges, so where the
  // tiles touch is exactly where the cursor crosses. There is room on every side.
  const tile = $derived.by(() => {
    const l: Layout | null = layout;
    if (!l || l.local.length === 0) return null;
    const { w, h } = bounds(l.local);
    const k = Math.min((AREA_W - 20) / (3 * w), (AREA_H - 20) / (3 * h));
    return { w: w * k, h: h * k };
  });

  const cx = AREA_W / 2;
  const cy = AREA_H / 2;

  const place = $derived<Place>({ side: layout?.peer_side ?? "right", shift: layout?.shift ?? 0 });

  /** The center of the other computer at a place. */
  function center(p: Place): [number, number] {
    if (!tile) return [cx, cy];
    const [u, v] = offset(p);
    const across = p.side === "left" || p.side === "right";
    return [
      cx + u * tile.w + (across ? Math.sign(u) * GAP : 0),
      cy + v * tile.h + (across ? 0 : Math.sign(v) * GAP),
    ];
  }

  const at = $derived.by<[number, number]>(() => {
    const [x, y] = center(place);
    return drag ? [x + drag.dx, y + drag.dy] : [x, y];
  });

  /** Where it lands when let go now. */
  const target = $derived(drag && tile ? snap((at[0] - cx) / tile.w, (at[1] - cy) / tile.h) : place);
  const landing = $derived(center(target));

  /** This computer's screens, inside its tile. */
  const screens = $derived(inTile(layout?.local ?? []));

  /** The same in the drawing. */
  const drawn = $derived.by(() => {
    if (!tile) return [];
    const { w, h } = tile;
    return screens.map((s) => ({ x: cx + (s.x - 0.5) * w, y: cy + (s.y - 0.5) * h, w: s.w * w, h: s.h * h }));
  });
  const rim = $derived(drawn.length > 1 ? 2.5 : 4);
  /** The name stands on the largest screen. */
  const label = $derived.by<[number, number]>(() => {
    if (drawn.length === 0) return [cx, cy];
    const s = drawn.reduce((a, b) => (b.w * b.h > a.w * a.h ? b : a));
    return [s.x + s.w / 2, s.y + s.h / 2];
  });

  /** The parts of this computer's edge that touch the other one, in the drawing. */
  const edges = $derived.by(() => {
    if (!tile) return [];
    const { w, h } = tile;
    const [x, y] = [cx - w / 2, cy - h / 2];
    return crossing(screens, target).map((l) => ({
      x1: x + l.x1 * w,
      x2: x + l.x2 * w,
      y1: y + l.y1 * h,
      y2: y + l.y2 * h,
    }));
  });

  function down(e: PointerEvent) {
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    drag = { startX: e.clientX, startY: e.clientY, dx: 0, dy: 0 };
  }

  function move(e: PointerEvent) {
    if (!drag || !area) return;
    const k = AREA_W / area.getBoundingClientRect().width;
    drag = { ...drag, dx: (e.clientX - drag.startX) * k, dy: (e.clientY - drag.startY) * k };
  }

  function up() {
    if (!drag) return;
    const to = target;
    const moved = Math.hypot(drag.dx, drag.dy) > 3;
    drag = null;
    if (moved) set(to);
  }

  async function set(to: Place) {
    if (!layout || (to.side === place.side && to.shift === place.shift)) return;
    const before = layout;
    const mine = ++changes;
    error = "";
    layout = { ...layout, peer_side: to.side, shift: to.shift };
    try {
      await live.daemon!.call("layout.set", { peer_side: to.side, shift: to.shift });
      saved = true;
      setTimeout(() => (saved = false), 1800);
    } catch (e) {
      if (mine === changes) layout = before;
      error = describe(e);
    }
  }

  function key(e: KeyboardEvent) {
    const to = step(place, e.key);
    if (!to) return;
    e.preventDefault();
    set(to);
  }

  const peerName = $derived(live.status?.peer?.name ?? "Other computer");
  const short = $derived(peerName.length > 16 ? peerName.slice(0, 15) + "…" : peerName);
  const res = (s: Screen) => `${s.w}×${s.h}`;

  /** Does the cursor cross the bottom edge of a Mac, where the Dock is? */
  const dock = $derived(
    (live.status?.device.os === "macos" && target.side === "bottom") ||
      (live.status?.peer?.os === "macos" && target.side === "top"),
  );
</script>

<section class="pad">
  <p class="muted">Drag {peerName} to where it stands on your desk: left, right, above, below, or partly along an edge. The cursor crosses where the edge glows.</p>

  {#if tile && layout}
    <svg bind:this={area} viewBox={`0 0 ${AREA_W} ${AREA_H}`} width="100%" class="area" role="group" aria-label="Screen layout">
      <!-- This computer. -->
      <g>
        {#each drawn as { x, y, w, h }}
          <rect {x} {y} width={w} height={h} rx={drawn.length > 1 ? 3 : 5} class="tile" />
          <rect x={x + rim} y={y + rim} width={Math.max(0, w - 2 * rim)} height={Math.max(0, h - 2 * rim)} rx="2.5" class="glass" />
        {/each}
        <text x={label[0]} y={label[1] - 2} class="t-name">This {live.status?.device.os === "windows" ? "PC" : "Mac"}</text>
        <text x={label[0]} y={label[1] + 13} class="t-res">{layout.local.length > 1 ? `${layout.local.length} screens` : res(layout.local[0])}</text>
      </g>

      {#if drag}
        <rect class="landing" x={landing[0] - tile.w / 2} y={landing[1] - tile.h / 2} width={tile.w} height={tile.h} rx="5" />
      {/if}

      <!-- The part of the edge where the cursor crosses. -->
      {#each edges as edge}
        <line class={["edge-glow", { hover: drag }]} {...edge} />
        <line {...edge} class="edge" />
      {/each}

      <!-- The other computer: draggable. -->
      <g class={["peer", { dragging: drag }]} style:transform={`translate(${at[0]}px, ${at[1]}px)`}
        onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={() => (drag = null)}
        role="button" tabindex="0" aria-label={`Move ${peerName} with the arrow keys; it is ${words[place.side]}`}
        onkeydown={key}>
        <rect class="tile" x={-tile.w / 2} y={-tile.h / 2} width={tile.w} height={tile.h} rx="5" />
        <rect x={-tile.w / 2 + 4} y={-tile.h / 2 + 4} width={tile.w - 8} height={tile.h - 8} rx="2.5" class="glass" />
        <text y={layout.peer[0] ? -2 : 4} class="t-name">{short}</text>
        {#if layout.peer[0]}<text y="13" class="t-res">{res(layout.peer[0])}</text>{/if}
      </g>
    </svg>

    <div class="foot">
      <span class="label">Other computer</span>
      <span class="side">{words[target.side]}{target.shift ? `, ${Math.round(100 - Math.abs(target.shift) / 10)}% of the edge touches` : ""}</span>
      {#if saved}<span class="saved">Saved</span>{/if}
    </div>
    <p class="hint">Works at once, and {peerName} takes over the same arrangement by itself.</p>
    {#if dock}
      <p class="hint">If the Mac hides its Dock, the Dock shows up when the cursor crosses the bottom edge there.</p>
    {/if}
  {/if}
  {#if error}
    <p class="error">{error}</p>
  {/if}
</section>

<style>
  .pad {
    padding: var(--sp-4) var(--sp-5);
  }

  .muted {
    color: var(--c-text-muted);
    margin: 0 0 var(--sp-3);
  }

  .area {
    display: block;
    background: var(--c-surface);
    border: 1px solid var(--c-hairline);
    border-radius: var(--r-medium);
    background-image: radial-gradient(var(--c-hairline) 0.8px, transparent 0.8px);
    background-size: 14px 14px;
  }

  .tile {
    fill: var(--c-surface-raised);
    stroke: var(--c-text-faint);
    stroke-width: 1.2;
  }

  .glass {
    fill: var(--c-bg);
    stroke: var(--c-hairline);
  }

  .t-name {
    fill: var(--c-text);
    font: 500 11px var(--f-body);
    text-anchor: middle;
    pointer-events: none;
  }

  .t-res {
    fill: var(--c-text-faint);
    font: 400 10px var(--f-mono);
    text-anchor: middle;
    pointer-events: none;
  }

  .landing {
    fill: none;
    stroke: var(--c-accent);
    stroke-dasharray: 4 3;
    opacity: 0.6;
  }

  .peer {
    cursor: grab;
    touch-action: none;
    transition: transform var(--m-base) var(--m-ease);
  }

  .peer.dragging {
    opacity: 0.85;
    cursor: grabbing;
    transition: none;
  }

  .peer:focus-visible {
    outline: none;
  }

  .peer:focus-visible .tile {
    stroke: var(--c-accent);
  }

  .edge {
    stroke: var(--c-accent);
    stroke-width: 2;
    stroke-linecap: round;
  }

  .edge-glow {
    stroke: var(--c-accent);
    stroke-width: 8;
    opacity: 0.18;
    stroke-linecap: round;
    transition: opacity var(--m-base) var(--m-ease), stroke-width var(--m-base) var(--m-ease);
  }

  .edge-glow.hover {
    opacity: 0.35;
    stroke-width: 12;
    animation: breathe 1.4s var(--m-ease) infinite;
  }

  @keyframes breathe {
    50% {
      opacity: 0.18;
    }
  }

  .foot {
    display: flex;
    align-items: baseline;
    gap: var(--sp-2);
    margin-top: var(--sp-3);
  }

  .side {
    font-family: var(--f-heading);
    font-weight: 600;
  }

  .saved {
    color: var(--c-accent);
    font-size: var(--s-small);
    margin-left: auto;
  }

  .hint {
    color: var(--c-text-faint);
    font-size: var(--s-small);
  }

  .error {
    color: var(--c-error);
  }
</style>
