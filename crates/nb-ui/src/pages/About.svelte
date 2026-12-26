<script lang="ts">
  import { live } from "../lib/state.svelte";
</script>

<section class="pad">
  <svg class="mark" viewBox="0 0 64 40" width="96" height="60" aria-hidden="true">
    <circle cx="10" cy="30" r="5" />
    <circle cx="54" cy="30" r="5" />
    <path d="M14 27 Q32 -2 50 27" />
  </svg>
  <h2>Nexora Bridge</h2>
  <p class="muted">One keyboard and mouse for a Windows PC and a Mac, over your own network.</p>

  <dl class="card">
    <div><dt class="label">Window</dt><dd class="mono">0.6.0</dd></div>
    <div><dt class="label">Daemon</dt><dd class="mono">{live.status?.version ?? "not running"}</dd></div>
    <div><dt class="label">This device</dt><dd class="mono">{live.status?.device.id.slice(0, 16) ?? "—"}</dd></div>
    <div><dt class="label">Name</dt><dd>{live.status?.device.name ?? "—"}</dd></div>
  </dl>

  <p class="fine">Keys are never logged, only counted. Everything stays on your network; nothing is sent anywhere else.</p>
  <p class="fine">MIT licence · github.com/Fahim-Hsn/Nexora-Bridge</p>
</section>

<style>
  .pad {
    padding: var(--sp-6) var(--sp-5);
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
  }

  .mark {
    fill: none;
    stroke: var(--c-accent);
    stroke-width: 2;
    stroke-linecap: round;
    margin-bottom: var(--sp-3);
  }

  .mark circle {
    fill: var(--c-accent);
    stroke: none;
  }

  h2 {
    font-size: var(--s-heading);
  }

  .muted {
    color: var(--c-text-muted);
    max-width: 300px;
  }

  dl {
    width: 100%;
    margin: var(--sp-3) 0;
    padding: var(--sp-1) var(--sp-4);
    text-align: left;
  }

  dl div {
    display: flex;
    justify-content: space-between;
    align-items: center;
    height: 38px;
  }

  dl div + div {
    border-top: 1px solid var(--c-hairline);
  }

  dd {
    margin: 0;
  }

  .fine {
    color: var(--c-text-faint);
    font-size: var(--s-small);
    margin: var(--sp-1) 0;
  }
</style>
