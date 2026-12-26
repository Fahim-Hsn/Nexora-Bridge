<script lang="ts">
  // The small status dot: teal when linked, amber while reconnecting, grey when alone.
  let { link }: { link: "active" | "connected" | "reconnecting" | "down" | "unpaired" } = $props();
</script>

<span class="dot {link}" aria-hidden="true"></span>

<style>
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--c-idle);
    flex: none;
  }

  .active,
  .connected {
    background: var(--c-accent);
    box-shadow: 0 0 0 3px var(--c-accent-soft);
  }

  .reconnecting {
    background: var(--c-warning);
    animation: pulse 1.6s var(--m-ease) infinite;
  }

  @keyframes pulse {
    50% {
      opacity: 0.4;
    }
  }
</style>
