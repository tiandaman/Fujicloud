<script lang="ts">
  // Minimise, maximise and close, drawn in the app's own top bar (the
  // window has no Windows title bar).
  import { onMount } from 'svelte';
  import { appWindow } from '../window';

  let maximized = $state(false);
  let fullscreen = $state(false);

  onMount(() => {
    const w = appWindow();
    if (!w) return;
    let stop: (() => void) | undefined;
    w.then(async (win) => {
      const look = async () => {
        maximized = await win.isMaximized();
        fullscreen = await win.isFullscreen();
      };
      await look();
      stop = await win.onResized(look);
    });
    return () => stop?.();
  });

  const act = (f: (w: import('@tauri-apps/api/window').Window) => Promise<void>) => () => appWindow()?.then(f);
</script>

{#if !fullscreen}
  <div class="controls" role="group" aria-label="Window">
    <button title="Minimise" aria-label="Minimise" onclick={act((w) => w.minimize())}>
      <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 5.5h10" /></svg>
    </button>
    <button title={maximized ? 'Restore' : 'Maximise'} aria-label={maximized ? 'Restore' : 'Maximise'} onclick={act((w) => w.toggleMaximize())}>
      {#if maximized}
        <svg width="10" height="10" viewBox="0 0 10 10"><path d="M2.5 2.5V1.2a.7.7 0 0 1 .7-.7h5.6a.7.7 0 0 1 .7.7v5.6a.7.7 0 0 1-.7.7H7.5" /><rect x="0.5" y="2.5" width="7" height="7" rx="0.7" /></svg>
      {:else}
        <svg width="10" height="10" viewBox="0 0 10 10"><rect x="0.5" y="0.5" width="9" height="9" rx="0.8" /></svg>
      {/if}
    </button>
    <button class="close" title="Close" aria-label="Close" onclick={act((w) => w.close())}>
      <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0.5 0.5l9 9M9.5 0.5l-9 9" /></svg>
    </button>
  </div>
{/if}

<style>
  .controls {
    position: fixed;
    top: 0;
    right: 0;
    z-index: 1000;
    display: flex;
    height: var(--titlebar-h);
  }
  button {
    width: 46px;
    height: 100%;
    display: grid;
    place-items: center;
    color: var(--text-2);
    background: transparent;
    transition: background 90ms, color 90ms;
  }
  button:hover {
    color: var(--text);
    background: rgba(255, 255, 255, 0.08);
  }
  button:active {
    background: rgba(255, 255, 255, 0.05);
  }
  .close:hover {
    color: white;
    background: #c42b1c;
  }
  .close:active {
    background: #b0281a;
  }
  svg {
    fill: none;
    stroke: currentColor;
    stroke-width: 1;
    shape-rendering: geometricPrecision;
  }
</style>
