<script lang="ts" module>
  // Custom line glyphs, drawn on a 20×20 grid with a 1.5 px stroke.
  export type GlyphName = "bridge" | "devices" | "layout" | "keys" | "diag" | "info" | "close" | "minimize" | "back";
</script>

<script lang="ts">
  let { name, size = 20 }: { name: GlyphName; size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5"
  stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  {#if name === "bridge"}
    <circle cx="4" cy="13" r="1.8" />
    <circle cx="16" cy="13" r="1.8" />
    <path d="M5.6 11.9 C8 6.5 12 6.5 14.4 11.9" />
  {:else if name === "devices"}
    <rect x="2.5" y="4.5" width="9" height="7" rx="1" />
    <path d="M1.5 14.5h11" />
    <rect x="13.5" y="6.5" width="4.5" height="9" rx="1" />
  {:else if name === "layout"}
    <rect x="2" y="5" width="7.5" height="9" rx="1" />
    <rect x="11" y="3.5" width="7" height="11" rx="1" />
    <path d="M10.25 7.5v4" stroke-dasharray="1 1.6" />
  {:else if name === "keys"}
    <rect x="2" y="5" width="16" height="10" rx="1.5" />
    <path d="M5 8.5h1M8 8.5h1M11 8.5h1M14 8.5h1M6.5 11.5h7" />
  {:else if name === "diag"}
    <path d="M2 10h3.5l1.8-4 3 8 2-5.5 1.2 1.5H18" />
  {:else if name === "info"}
    <circle cx="10" cy="10" r="7.5" />
    <path d="M10 9v4.5M10 6.4v.1" />
  {:else if name === "close"}
    <path d="M5.5 5.5l9 9M14.5 5.5l-9 9" />
  {:else if name === "minimize"}
    <path d="M5 10h10" />
  {:else if name === "back"}
    <path d="M12 4.5L6.5 10l5.5 5.5" />
  {/if}
</svg>
