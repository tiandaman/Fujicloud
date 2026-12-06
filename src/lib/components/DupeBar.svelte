<script lang="ts">
  // Duplicates: one button for every group at once.
  import { onMount } from 'svelte';
  import { formatCount, plural } from '../format';
  import { store } from '../store.svelte';
  import Icon from './Icon.svelte';

  onMount(() => {
    store.toolbelts++;
    return () => store.toolbelts--;
  });

  const groups = $derived(store.sections.length);
  const spares = $derived(store.allSpares);
</script>

<div class="dupebar" role="toolbar" aria-label="Every group of duplicates">
  <span class="what">
    <strong>{plural(groups, 'group')}</strong>
    <span class="muted">· the first in each (marked KEEP) is the best copy</span>
  </span>
  <button class="btn small" title="In every group, reject all but the first" onclick={() => store.rejectExtras()}>
    <Icon name="x" size={13} /> Reject the rest
  </button>
  <button class="btn danger small" disabled={!!store.deleting} onclick={() => store.deleteExtras(spares)}>
    <Icon name="trash" size={13} /> Keep the first of each, delete {formatCount(spares.length)} others…
  </button>
</div>

<style>
  .dupebar {
    position: absolute;
    left: 50%;
    bottom: 20px;
    transform: translateX(-50%);
    z-index: 20;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: calc(100% - 32px);
    padding: 8px 8px 8px 16px;
    border-radius: 14px;
    background: rgba(32, 32, 36, 0.96);
    box-shadow: var(--shadow-md);
    white-space: nowrap;
    animation: up 260ms var(--ease-out);
  }
  .what {
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .muted {
    color: var(--text-2);
  }
  @media (max-width: 1100px) {
    .muted {
      display: none;
    }
  }
  @keyframes up {
    from {
      opacity: 0;
      transform: translate(-50%, 10px);
    }
  }
</style>
