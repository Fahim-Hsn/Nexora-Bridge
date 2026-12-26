<script lang="ts">
  // The signature view: two line-art machines joined by an arc of light.
  // active: particles travel along the arc in the input direction, faster with more events.
  // connected: a few particles drift slowly. reconnecting: the arc redraws left to right.
  // down: the arc breaks in the middle and dims. unpaired: a ghost of the other machine.
  import type { Os } from "../lib/ipc";
  import { reducedMotion } from "../theme";

  let {
    link,
    left,
    right,
    flow = null,
    rate = 0,
    compact = false,
  }: {
    link: "active" | "connected" | "reconnecting" | "down" | "unpaired";
    left: { os: Os; name: string };
    right: { os: Os; name: string } | null;
    /** Input goes from left to right ("ltr") or the other way. */
    flow?: "ltr" | "rtl" | null;
    rate?: number;
    compact?: boolean;
  } = $props();

  const W = 380;
  const ax = 96;
  const bx = W - 96;
  const H = $derived(compact ? 150 : 190);
  const baseY = $derived(H - 52);
  // A quadratic arc from the top of one machine to the other.
  const arc = $derived(`M ${ax} ${baseY - 44} Q ${W / 2} ${(compact ? 26 : 30) - 40} ${bx} ${baseY - 44}`);

  let path = $state<SVGPathElement | undefined>();
  let particles: { x: number; y: number; o: number; r: number }[] = $state([]);

  const COUNT = 9;
  const JITTER = [0, 0.35, -0.2, 0.15, 0.45, -0.3, 0.1, 0.3, -0.1];
  const SIZE = [0.9, 0.2, 0.6, 0, 1.1, 0.3, 0.7, 0.1, 0.5];
  let phase = 0;
  let last = 0;
  let frame = 0;

  function step(now: number) {
    frame = requestAnimationFrame(step);
    if (!path) return;
    const dt = last ? Math.min(64, now - last) : 16;
    last = now;
    const moving = link === "active" || link === "connected";
    if (!moving) {
      particles = [];
      return;
    }
    // Lengths of the arc per second: an idle drift, up to fast at 400 events/s.
    const speed = link === "active" ? 0.18 + Math.min(rate, 400) / 400 * 0.9 : 0.06;
    phase = (phase + (dt / 1000) * speed) % 1;
    const len = path.getTotalLength();
    const n = link === "active" ? COUNT : 4;
    const dir = flow === "rtl" ? -1 : 1;
    const next = [];
    for (let i = 0; i < n; i++) {
      // Uneven spacing and sizes, so that it reads as a stream rather than beads.
      let t = (phase + (i + JITTER[i % JITTER.length]) / n) % 1;
      if (dir < 0) t = 1 - t;
      const p = path.getPointAtLength(t * len);
      // Fade in and out at the machines.
      const edge = Math.min(t, 1 - t);
      const r = (link === "active" ? 1.5 : 1.2) + SIZE[i % SIZE.length];
      next.push({ x: p.x, y: p.y, o: Math.min(1, edge * 6), r });
    }
    particles = next;
  }

  $effect(() => {
    if (reducedMotion()) {
      particles = [];
      return;
    }
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  });

  const lit = $derived(link === "active" || link === "connected");
</script>

{#snippet machine(os: Os, x: number, ghost: boolean)}
  <g class={["machine", { ghost: ghost }]} transform={`translate(${x} ${baseY})`}>
    {#if os === "macos"}
      <!-- Laptop: lid and base, seen from the front. -->
      <rect x="-36" y="-44" width="72" height="44" rx="4" />
      <rect x="-31" y="-39" width="62" height="34" rx="1.5" class="screen" />
      <path d="M-46 3 h92 l-5 6 h-82 z" />
      <path d="M-8 3 h16" class="notch" />
    {:else}
      <!-- Desktop: monitor on a stand. -->
      <rect x="-40" y="-48" width="80" height="50" rx="3" />
      <rect x="-35" y="-43" width="70" height="38" rx="1.5" class="screen" />
      <path d="M-6 2 v9 M6 2 v9 M-18 12 h36" />
    {/if}
  </g>
{/snippet}

<figure class={[{ compact: compact }]}>
  <svg viewBox={`0 0 ${W} ${H}`} width="100%" role="img"
    aria-label={right ? `${left.name} and ${right.name}: ${link}` : `${left.name}: not paired`}>
    <defs>
      <filter id="glow" x="-50%" y="-50%" width="200%" height="200%">
        <feGaussianBlur stdDeviation="2.4" />
      </filter>
    </defs>

    {@render machine(left.os, ax, false)}
    {@render machine(right?.os ?? (left.os === "macos" ? "windows" : "macos"), bx, !right)}

    {#if link === "down"}
      <!-- Broken in the middle. -->
      <path d={arc} class="arc broken" pathLength="100" stroke-dasharray="44 12 44" />
    {:else if link === "unpaired"}
      <path d={arc} class="arc ghostly" pathLength="100" stroke-dasharray="1.2 2.4" />
    {:else if link === "reconnecting"}
      <path d={arc} class="arc base" />
      <path d={arc} class="arc redraw" pathLength="100" />
    {:else}
      <path class={["arc halo", { faint: link === "connected" }]} d={arc} filter="url(#glow)" />
      <path class={["arc lit", { faint: link === "connected" }]} d={arc} />
    {/if}
    <path d={arc} bind:this={path} fill="none" stroke="none" />

    {#each particles as p}
      <circle cx={p.x} cy={p.y} r={p.r * 2.4} class="spark-halo" opacity={p.o * 0.35} />
      <circle cx={p.x} cy={p.y} r={p.r} class="spark" opacity={p.o} />
    {/each}

    <text x={ax} y={H - 14} class="name">{left.name}</text>
    <text class={["name", { "ghost-text": !right }]} x={bx} y={H - 14}>{right?.name ?? "Not paired"}</text>
  </svg>
  {#if lit}<span class="sr">connected</span>{/if}
</figure>

<style>
  figure {
    margin: 0;
  }

  .machine {
    fill: none;
    stroke: var(--c-text-muted);
    stroke-width: 1.5;
    stroke-linejoin: round;
  }

  .machine .screen {
    stroke: var(--c-hairline);
    fill: var(--c-surface);
  }

  .machine .notch {
    stroke: var(--c-text-faint);
  }

  .machine.ghost {
    stroke: var(--c-idle);
    stroke-dasharray: 3 3;
  }

  .machine.ghost .screen {
    fill: none;
  }

  .arc {
    fill: none;
    stroke-linecap: round;
  }

  .arc.lit {
    stroke: var(--c-accent);
    stroke-width: 1.6;
  }

  .arc.halo {
    stroke: var(--c-accent);
    stroke-width: 4;
    opacity: 0.35;
  }

  .arc.faint {
    opacity: 0.55;
  }

  .arc.halo.faint {
    opacity: 0.15;
  }

  .arc.broken {
    stroke: var(--c-idle);
    stroke-width: 1.5;
  }

  .arc.ghostly {
    stroke: var(--c-idle);
    stroke-width: 1.5;
  }

  .arc.base {
    stroke: var(--c-hairline);
    stroke-width: 1.5;
  }

  .arc.redraw {
    stroke: var(--c-warning);
    stroke-width: 1.6;
    stroke-dasharray: 100;
    animation: redraw 1.6s var(--m-ease) infinite;
  }

  @keyframes redraw {
    from {
      stroke-dashoffset: 100;
      opacity: 1;
    }
    80% {
      stroke-dashoffset: 0;
      opacity: 1;
    }
    to {
      stroke-dashoffset: 0;
      opacity: 0;
    }
  }

  .spark {
    fill: var(--c-accent);
  }

  .spark-halo {
    fill: var(--c-accent);
  }

  .name {
    fill: var(--c-text-muted);
    font-family: var(--f-body);
    font-size: 12px;
    font-weight: 500;
    text-anchor: middle;
  }

  .ghost-text {
    fill: var(--c-text-faint);
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }

  @media (prefers-reduced-motion: reduce) {
    .arc.redraw {
      animation: none;
      stroke-dashoffset: 0;
    }
  }
</style>
