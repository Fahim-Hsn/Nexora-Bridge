<script lang="ts">
  // Starts the daemon of this computer, or restarts it so that saved settings take effect.
  import { startDaemon, restartDaemon } from "../lib/system";

  let { start = false, done = () => {} }: { start?: boolean; done?: () => void } = $props();

  let busy = $state(false);
  let error = $state("");

  async function run() {
    busy = true;
    error = "";
    try {
      await (start ? startDaemon() : restartDaemon());
      done();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<button class={["btn", { primary: start, wide: start }]} onclick={run} disabled={busy}>
  {#if start}{busy ? "Starting…" : "Start Nexora Bridge"}{:else}{busy ? "Restarting…" : "Restart now"}{/if}
</button>
{#if error}<p class="error">{start ? "It did not start" : "It did not restart"}: {error}</p>{/if}

<style>
  .wide {
    width: 100%;
    height: 38px;
  }

  .error {
    color: var(--c-error);
    margin: var(--sp-2) 0 0;
    overflow-wrap: anywhere;
  }
</style>
