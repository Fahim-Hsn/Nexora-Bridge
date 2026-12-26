<script lang="ts">
  // The monitors as tiles with their real proportions. Drag the other computer's screens to
  // the side where it really stands; they snap to the left or right edge, which then glows.
  import RestartButton from "../components/RestartButton.svelte";
  import { live } from "../lib/state.svelte";
  import { describe, type Layout, type Os, type Screen } from "../lib/ipc";

  let layout = $state<Layout | null>(null);
  let error = $state("");
  let saved = $state(false);
  let restart = $state(false);
  let drag: { startX: number; dx: number } | null = $state(null);
  let hoverEdge = $state(false);

  $effect(() => {
    live.daemon?.call("layout.get").then((l) => (layout = l), (e) => (error = describe(e)));
  });

  const AREA_W = 380;
  const AREA_H = 210;
  const GAP = 6;

  // Both groups in one scale, so that sizes compare honestly (logical points). macOS reports
  // displays in points already; Windows, DPI aware, in pixels, so those are divided by the scale.
  function bounds(screens: Screen[], os: Os | undefined) {
    const d = (s: Screen) => (os === "windows" ? s.scale : 1);
    const w = Math.max(...screens.map((s) => (s.x + s.w) / d(s))) - Math.min(...screens.map((s) => s.x / d(s)));
    const h = Math.max(...screens.map((s) => (s.y + s.h) / d(s))) - Math.min(...screens.map((s) => s.y / d(s)));
    return { w, h };
  }

  const geo = $derived.by(() => {
    const l: Layout | null = layout;
    if (!l || l.local.length === 0) return null;
    const local = bounds(l.local, live.status?.device.os);
    const peer = l.peer.length ? bounds(l.peer, live.status?.peer?.os) : { w: local.w, h: local.h };
    const k = Math.min((AREA_W - 40) / (local.w + peer.w + GAP), (AREA_H - 40) / Math.max(local.h, peer.h));
    const lw = local.w * k, lh = local.h * k, pw = peer.w * k, ph = peer.h * k;
    const total = lw + GAP + pw;
    const x0 = (AREA_W - total) / 2;
    const right = l.peer_side === "right";
    const localX = right ? x0 : x0 + pw + GAP;
    const peerX = right ? x0 + lw + GAP : x0;
    return { lw, lh, pw, ph, localX, peerX, cy: AREA_H / 2, x0, total };
  });

  const edgeX = $derived(geo ? (layout?.peer_side === "right" ? geo.localX + geo.lw : geo.localX) : 0);

  function down(e: PointerEvent) {
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    drag = { startX: e.clientX, dx: 0 };
  }

  function move(e: PointerEvent) {
    if (drag) drag = { ...drag, dx: e.clientX - drag.startX };
  }

  async function up() {
    if (!drag || !geo || !layout) return;
    const center = geo.peerX + geo.pw / 2 + drag.dx;
    const localCenter = geo.localX + geo.lw / 2;
    const side = center > localCenter ? "right" : "left";
    drag = null;
    if (side === layout.peer_side) return;
    error = "";
    try {
      const r = await live.daemon!.call("layout.set", { peer_side: side });
      layout = { ...layout, peer_side: side };
      saved = true;
      restart = r.restart_needed;
      setTimeout(() => (saved = false), 1800);
    } catch (e) {
      error = describe(e);
    }
  }

  const peerName = $derived(live.status?.peer?.name ?? "Other computer");
  // A narrow tile drops the scale, so the text stays inside it.
  const res = (s: Screen, room = Infinity) => `${s.w}×${s.h}${s.scale !== 1 && room > 140 ? ` @${s.scale}x` : ""}`;
</script>

<section class="pad">
  <p class="muted">Drag {peerName} to the side where it stands on your desk. The cursor crosses at the glowing edge.</p>

  {#if geo && layout}
    <svg viewBox={`0 0 ${AREA_W} ${AREA_H}`} width="100%" class="area" role="group" aria-label="Screen layout">
      <!-- This computer. -->
      <g>
        <rect x={geo.localX} y={geo.cy - geo.lh / 2} width={geo.lw} height={geo.lh} rx="5" class="tile" />
        <rect x={geo.localX + 4} y={geo.cy - geo.lh / 2 + 4} width={geo.lw - 8} height={geo.lh - 8} rx="2.5" class="glass" />
        <text x={geo.localX + geo.lw / 2} y={geo.cy - 4} class="t-name">This {live.status?.device.os === "windows" ? "PC" : "Mac"}</text>
        <text x={geo.localX + geo.lw / 2} y={geo.cy + 12} class="t-res">{res(layout.local[0], geo.lw)}</text>
      </g>

      <!-- The switching edge. -->
      <line class={["edge-glow", { hover: hoverEdge || drag }]} x1={edgeX} x2={edgeX} y1={geo.cy - geo.lh / 2 + 6} y2={geo.cy + geo.lh / 2 - 6} />
      <line x1={edgeX} x2={edgeX} y1={geo.cy - geo.lh / 2 + 6} y2={geo.cy + geo.lh / 2 - 6} class="edge" />

      <!-- The other computer: draggable. -->
      <g class={["peer", { dragging: drag }]} transform={`translate(${drag?.dx ?? 0} 0)`}
        onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={() => (drag = null)}
        onpointerenter={() => (hoverEdge = true)} onpointerleave={() => (hoverEdge = false)}
        role="button" tabindex="0" aria-label={`Move ${peerName}`}
        onkeydown={async (e) => {
          if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
            const side = e.key === "ArrowLeft" ? "left" : "right";
            if (side !== layout?.peer_side) {
              drag = { startX: 0, dx: side === "left" ? -geo.total : geo.total };
              await up();
            }
          }
        }}>
        <rect class={["tile", { empty: !layout.peer.length }]} x={geo.peerX} y={geo.cy - geo.ph / 2} width={geo.pw} height={geo.ph} rx="5" />
        <rect x={geo.peerX + 4} y={geo.cy - geo.ph / 2 + 4} width={geo.pw - 8} height={geo.ph - 8} rx="2.5" class="glass" />
        <text x={geo.peerX + geo.pw / 2} y={geo.cy - 4} class="t-name">{peerName}</text>
        <text x={geo.peerX + geo.pw / 2} y={geo.cy + 12} class="t-res">{layout.peer[0] ? res(layout.peer[0], geo.pw) : "size not shared"}</text>
      </g>
    </svg>

    <div class="foot">
      <span class="label">Other computer on the</span>
      <span class="side">{layout.peer_side}</span>
      {#if saved}<span class="saved">Saved</span>{/if}
    </div>
    {#if restart}
      <!-- Each computer keeps its own side (docs/IPC.md), so the other one is set there. -->
      <p class="notice">
        Restart the bridge on this computer to use the new side. On {peerName}, put this computer on the
        {layout.peer_side === "right" ? "left" : "right"}.
      </p>
      <RestartButton done={() => (restart = false)} />
    {/if}
    <p class="hint">Top, bottom and several monitors per computer come with version 1.0.</p>
  {:else if error}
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

  .tile.empty {
    stroke-dasharray: 3 3;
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

  .peer {
    cursor: grab;
    transition: transform var(--m-base) var(--m-ease);
  }

  .peer.dragging {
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
    text-transform: capitalize;
  }

  .saved {
    color: var(--c-accent);
    font-size: var(--s-small);
    margin-left: auto;
  }

  .notice {
    color: var(--c-warning);
    font-size: var(--s-small);
  }

  .hint {
    color: var(--c-text-faint);
    font-size: var(--s-small);
  }

  .error {
    color: var(--c-error);
  }
</style>
