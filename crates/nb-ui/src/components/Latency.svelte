<script lang="ts">
  // The round trip of the last 60 s as one quiet line in a row, with p50 and p99.
  import { RTT_WINDOW_MS, type RttSample } from "../lib/state.svelte";

  let { samples, p50, p99 }: { samples: RttSample[]; p50: number | null; p99: number | null } = $props();

  const W = 150;
  const H = 22;

  const line = $derived.by(() => {
    if (samples.length < 2) return "";
    const end = samples[samples.length - 1].t;
    const start = end - RTT_WINDOW_MS;
    // At least 10 ms tall, so that a quiet LAN looks quiet.
    const top = Math.max(10_000, ...samples.map((s) => s.us)) * 1.1;
    return samples
      .map((s, i) => {
        const x = ((s.t - start) / RTT_WINDOW_MS) * W;
        const y = H - 2 - (s.us / top) * (H - 4);
        return `${i ? "L" : "M"}${x.toFixed(1)} ${y.toFixed(1)}`;
      })
      .join(" ");
  });

  const ms = (us: number | null) => (us == null ? "–" : (us / 1000).toFixed(1));
</script>

<div class="row">
  <span class="muted">Round trip</span>
  <svg viewBox="0 0 {W} {H}" width={W} height={H} preserveAspectRatio="none" aria-hidden="true">
    <path d="M0 {H - 2} H{W}" class="base" />
    {#if line}<path d={line} class="line" vector-effect="non-scaling-stroke" />{/if}
  </svg>
  <span class="end mono">{ms(p50)} <span class="faint">/</span> {ms(p99)} <span class="faint">ms</span></span>
</div>

<style>
  svg {
    flex: 1;
    min-width: 0;
  }

  .base {
    stroke: var(--c-hairline);
    stroke-width: 1;
  }

  .line {
    fill: none;
    stroke: var(--c-text-muted);
    stroke-width: 1.25;
    stroke-linejoin: round;
  }

  .end {
    min-width: 92px;
  }
</style>
