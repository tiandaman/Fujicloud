<script lang="ts">
  import { formatCount, plural } from '../format';
  import { store } from '../store.svelte';
</script>

<div class="toasts" class:raised={store.toolbelts > 0} aria-live="polite">
  {#if store.deleting}
    {@const d = store.deleting}
    <div class="toast busy" role="progressbar" aria-valuemin={0} aria-valuemax={d.total} aria-valuenow={d.done}>
      <div class="line">
        <span class="spin" aria-hidden="true"></span>
        <span>Moving {plural(d.n, d.what)} to {d.where}…</span>
        <span class="count tabular">{formatCount(d.done)} of {formatCount(d.total)}</span>
      </div>
      <div class="bar"><i style:width="{(d.done / Math.max(1, d.total)) * 100}%"></i></div>
    </div>
  {/if}
  {#each store.toasts as t (t.id)}
    <div class="toast" class:error={t.tone === 'error'}>
      {t.text}
      {#if t.action}
        <button
          class="action"
          onclick={() => {
            t.action?.run();
            store.toasts = store.toasts.filter((x) => x !== t);
          }}>{t.action.label}</button
        >
      {/if}
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    left: 50%;
    bottom: 28px;
    transition: bottom 260ms var(--ease-out);
    z-index: 100;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    transform: translateX(-50%);
    pointer-events: none;
  }
  .toast {
    max-width: 560px;
    padding: 9px 16px;
    border-radius: 22px;
    background: rgba(44, 44, 48, 0.92);
    backdrop-filter: blur(20px) saturate(1.5);
    box-shadow: var(--shadow-md);
    font-weight: 500;
    animation: in 260ms var(--ease-out);
  }
  .action {
    margin-left: 10px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    font-weight: 600;
    pointer-events: auto;
    cursor: default;
  }
  .action:hover {
    text-decoration: underline;
  }
  .toast.busy {
    width: min(440px, calc(100vw - 32px));
    border-radius: 14px;
    padding: 11px 16px 12px;
  }
  .busy .line {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .busy .count {
    margin-left: auto;
    color: var(--text-2);
    font-weight: 400;
  }
  .busy .bar {
    height: 4px;
    margin-top: 9px;
    border-radius: 2px;
    background: rgba(255, 255, 255, 0.1);
    overflow: hidden;
  }
  .busy .bar i {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: 2px;
    transition: width 160ms linear;
  }
  .spin {
    width: 14px;
    height: 14px;
    flex: none;
    border-radius: 50%;
    border: 2px solid rgba(255, 255, 255, 0.2);
    border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .toast.error {
    background: rgba(90, 24, 22, 0.94);
    color: #ffd7d4;
  }
  @keyframes in {
    from {
      opacity: 0;
      transform: translateY(10px) scale(0.96);
    }
  }
  /* Above the selection toolbelt, not over it. */
  .toasts.raised {
    bottom: 92px;
  }
</style>
