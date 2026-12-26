<script lang="ts">
  // The pairing code, big and split 3+3; after success, the "link" animation instead.
  let { code, linked = false }: { code: string; linked?: boolean } = $props();
</script>

{#if linked}
  <svg class="linked" viewBox="0 0 160 70" width="160" height="70" aria-label="Linked">
    <circle cx="24" cy="50" r="6" class="end" />
    <circle cx="136" cy="50" r="6" class="end" />
    <path d="M30 47 Q80 -6 130 47" class="arc" pathLength="100" />
  </svg>
{:else}
  <div class="code mono" aria-label={`Code ${code.split("").join(" ")}`}>
    <span>{code.slice(0, 3)}</span><span class="gap"></span><span>{code.slice(3)}</span>
  </div>
{/if}

<style>
  .code {
    display: flex;
    align-items: center;
    font-size: var(--s-display);
    font-weight: 500;
    letter-spacing: 0.12em;
    color: var(--c-text);
    padding: var(--sp-3) var(--sp-5);
    border: 1px solid var(--c-hairline);
    border-radius: var(--r-large);
    background: var(--c-surface);
  }

  .gap {
    width: 1px;
    height: 28px;
    background: var(--c-hairline);
    margin: 0 var(--sp-4) 0 var(--sp-3);
  }

  .linked .end {
    fill: var(--c-accent);
    animation: appear var(--m-slow) var(--m-ease) both;
  }

  .linked .arc {
    fill: none;
    stroke: var(--c-accent);
    stroke-width: 2;
    stroke-linecap: round;
    stroke-dasharray: 100;
    stroke-dashoffset: 100;
    animation: draw 900ms var(--m-ease) 150ms forwards;
  }

  @keyframes draw {
    to {
      stroke-dashoffset: 0;
    }
  }

  @keyframes appear {
    from {
      opacity: 0;
      transform: scale(0.6);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .linked .arc {
      stroke-dashoffset: 0;
    }
  }
</style>
