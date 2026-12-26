<script lang="ts">
  // A thin live line of the round trip over the last 60 s, like an ECG, with p50/p99.
  import { RTT_WINDOW_MS, type RttSample } from "../lib/state.svelte";

  let { samples, p50, p99 }: { samples: RttSample[]; p50: number | null; p99: number | null } = $props();

  const W = 360;
  const H = 40;

  const line = $derived.by(() => {
    if (samples.length < 2) return "";
    const end = samples[samples.length - 1].t;
    const start = end - RTT_WINDOW_MS;
    // At least 10 ms tall, so that a quiet LAN looks quiet.
    const top = Math.max(10_000, ...samples.map((s) => s.us)) * 1.15;
    return samples
      .map((s, i) => {
        const x = ((s.t - start) / RTT_WINDOW_MS) * W;
        const y = H - 3 - (s.us / top) * (H - 8);
        return `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`;
      })
      .join(" ");
  });

  const ms = (us: number | null) => (us == null ? "—" : (us / 1000).toFixed(1));
</script>

<div class="strip">
  <div class="head">
    <span class="label">Round trip · 60 s</span>
    <span class="values mono">
      <span>p50 <b>{ms(p50)}</b></span>
      <span>p99 <b>{ms(p99)}</b></span>
      <span class="unit">ms</span>
    </span>
  </div>
  <svg viewBox={`0 0 ${W} ${H}`} width="100%" height={H} preserveAspectRatio="none" aria-hidden="true">
    <path d={`M0 ${H - 3} H${W}`} class="base" />
    {#if line}
      <path d={line} class="line" vector-effect="non-scaling-stroke" />
    {/if}
  </svg>
</div>

<style>
  .strip {
    padding: var(--sp-3) var(--sp-4);
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    margin-bottom: var(--sp-2);
  }

  .values {
    display: flex;
    gap: var(--sp-3);
    font-size: var(--s-small);
    color: var(--c-text-faint);
  }

  .values b {
    color: var(--c-text);
    font-weight: 500;
  }

  .unit {
    color: var(--c-text-faint);
  }

  svg {
    display: block;
  }

  .base {
    stroke: var(--c-hairline);
    stroke-width: 1;
    fill: none;
  }

  .line {
    stroke: var(--c-accent);
    stroke-width: 1.25;
    fill: none;
    stroke-linejoin: round;
  }
</style>
