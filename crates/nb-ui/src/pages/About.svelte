<script lang="ts">
  import { live } from "../lib/state.svelte";
</script>

<section class="section intro">
  <h2>Nexora Bridge</h2>
  <p class="muted">One keyboard and mouse for a Windows PC and a Mac, over your own network.</p>
</section>

<section class="section">
  <div class="rows">
    <div class="row"><span class="grow muted">Window</span><span class="mono">0.6.0</span></div>
    <div class="row"><span class="grow muted">Bridge</span><span class="mono">{live.status?.version ?? "not running"}</span></div>
    <div class="row"><span class="grow muted">This computer</span><span>{live.status?.device.name ?? "–"}</span></div>
    <div class="row"><span class="grow muted">Device ID</span><span class="mono">{live.status?.device.id.slice(0, 16) ?? "–"}</span></div>
  </div>
</section>

<section class="section fine faint">
  <p>Keys are never logged, only counted. Everything stays on your network; nothing is sent anywhere else.</p>
  <p>MIT licence · github.com/Fahim-Hsn/Nexora-Bridge</p>
</section>

<style>
  .intro {
    padding-top: var(--sp-5);
  }

  h2 {
    font-size: var(--s-display);
    letter-spacing: -0.025em;
  }

  .intro p {
    padding: var(--sp-1) 0 var(--sp-2);
  }

  .fine {
    font-size: var(--s-small);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-top: var(--sp-4);
  }
</style>
