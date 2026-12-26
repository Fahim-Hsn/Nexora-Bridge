<script lang="ts">
  // Shown on macOS while the daemon waits for the Accessibility permission. The daemon looks
  // again every two seconds and goes on by itself, so this page disappears on its own.
  import RestartButton from "../components/RestartButton.svelte";
  import { runFix } from "../lib/system";
</script>

<section class="pad">
  <h2>One permission first</h2>
  <p class="lead">
    macOS lets a program read and move the mouse and keyboard only after you allow it. Nexora Bridge needs that to
    share them with the other computer.
  </p>

  <ol class="steps">
    <li>
      <span class="n mono">1</span>
      <div>
        <p>Open Accessibility in System Settings.</p>
        <button class="btn primary" onclick={() => runFix("open_accessibility_settings")}>
          Open Accessibility settings
        </button>
      </div>
    </li>
    <li>
      <span class="n mono">2</span>
      <p>Turn on <span class="mono">nexora-bridge-daemon</span> in the list. macOS may ask for your password.</p>
    </li>
    <li>
      <span class="n mono">3</span>
      <p>Come back here. Nexora Bridge goes on by itself within a few seconds.</p>
    </li>
  </ol>

  <p class="faint">Keys are never written down anywhere: they only travel to the computer you paired.</p>

  <div class="again">
    <span class="faint">Still waiting after it is on?</span>
    <RestartButton />
  </div>
</section>

<style>
  .pad {
    padding: var(--sp-4) var(--sp-5);
  }

  h2 {
    font-size: var(--s-heading);
    font-weight: 600;
  }

  .lead {
    color: var(--c-text-muted);
    margin: var(--sp-2) 0 var(--sp-4);
  }

  .steps {
    list-style: none;
    margin: 0 0 var(--sp-4);
    padding: 0;
    display: grid;
    gap: var(--sp-3);
  }

  li {
    display: grid;
    grid-template-columns: 28px 1fr;
    gap: var(--sp-3);
    align-items: start;
    padding: var(--sp-3) var(--sp-4);
    border: 1px solid var(--c-hairline);
    border-radius: var(--r-medium);
    background: var(--c-surface);
  }

  li p {
    margin: 3px 0 0;
  }

  li .btn {
    margin-top: var(--sp-3);
  }

  .n {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    border: 1px solid var(--c-accent);
    color: var(--c-accent);
    font-size: var(--s-small);
  }

  .faint {
    color: var(--c-text-faint);
    font-size: var(--s-small);
    margin: 0;
  }

  .again {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    margin-top: var(--sp-4);
  }
</style>
