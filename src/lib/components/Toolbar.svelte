<script lang="ts">
  import { formatCount, plural } from '../format';
  import { store } from '../store.svelte';
  import type { GroupKey, Kind, SortKey } from '../types';
  import ContextMenu, { type MenuItem } from './ContextMenu.svelte';
  import Icon from './Icon.svelte';
  import { windowDrag } from '../window';

  let search: HTMLInputElement;
  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  const sorts: [SortKey, string][] = [
    ['taken', 'Date taken'],
    ['added', 'Date added'],
    ['name', 'File name'],
    ['rating', 'Rating'],
    ['film', 'Film simulation'],
    ['camera', 'Camera'],
    ['focal', 'Focal length'],
    ['aperture', 'Aperture'],
    ['shutter', 'Shutter speed'],
    ['iso', 'ISO'],
    ['size', 'File size'],
  ];
  const groups: [GroupKey, string][] = [
    ['day', 'Day'],
    ['month', 'Month'],
    ['year', 'Year'],
    ['film', 'Film simulation'],
    ['recipe', 'Recipe'],
    ['place', 'Place'],
    ['camera', 'Camera'],
    ['lens', 'Lens'],
    ['folder', 'Folder'],
    ['none', 'No grouping'],
  ];
  const kinds: [Kind, string][] = [
    ['jpeg', 'JPEG'],
    ['raf', 'RAW (RAF)'],
    ['heif', 'HEIF'],
    ['tiff', 'TIFF (edits)'],
    ['psd', 'Photoshop (PSD)'],
    ['png', 'PNG (screenshots)'],
    ['dng', 'DNG (ProRAW)'],
    ['video', 'Videos'],
  ];

  function openAt(e: MouseEvent, items: MenuItem[]) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    menu = { x: r.left, y: r.bottom + 6, items };
  }

  function sortMenu(e: MouseEvent) {
    openAt(e, [
      ...sorts.map(([k, label]) => ({ label, checked: store.sort === k, action: () => (store.sort = k) })),
      { separator: true },
      { label: 'Newest / largest first', checked: store.desc, action: () => (store.desc = true) },
      { label: 'Oldest / smallest first', checked: !store.desc, action: () => (store.desc = false) },
    ]);
  }

  function groupMenu(e: MouseEvent) {
    openAt(e, groups.map(([k, label]) => ({ label, checked: store.group === k, action: () => store.chooseGroup(k) })));
  }

  function filterMenu(e: MouseEvent) {
    openAt(e, [
      ...kinds.map(([k, label]) => ({
        label,
        checked: store.kinds.includes(k),
        action: () => {
          const next = store.kinds.includes(k) ? store.kinds.filter((x) => x !== k) : [...store.kinds, k];
          store.kinds = next.length ? next : [k];
        },
      })),
      { separator: true },
      ...[0, 1, 2, 3, 4, 5].map((r) => ({
        label: r ? `${'★'.repeat(r)} & up` : 'Any rating',
        checked: store.minRating === r,
        action: () => (store.minRating = r),
      })),
      { separator: true },
      { label: 'Stack RAW+JPEG pairs', checked: store.stack, action: () => (store.stack = !store.stack) },
    ]);
  }

  const filtered = $derived(store.minRating > 0 || store.kindsFiltered || !store.stack);
  const sortLabel = $derived(sorts.find(([k]) => k === store.sort)?.[1]);
  /** The People and Pets pages, which show faces rather than a grid of photos. */
  const overview = $derived(store.collection.type === 'people' || store.collection.type === 'pets' || store.collection.type === 'trash');

  export function focusSearch() {
    search?.focus();
    search?.select();
  }
</script>

<header class="toolbar" use:windowDrag>
  <button class="icon-btn" class:on={!store.sidebar} title="Toggle sidebar" onclick={() => (store.sidebar = !store.sidebar)}>
    <Icon name="sidebar" size={17} />
  </button>

  <div class="title">
    {#if store.collection.type === 'person'}
      {@const where = store.personById.get(store.collection.id)?.kind === 'pet' ? 'Pets' : 'People'}
      <button class="back" title="Back to {where} (Alt+←)" onclick={() => store.back()}>
        <Icon name="back" size={15} stroke={2.2} /> <span class="label">{where}</span>
      </button>
    {/if}
    <h1 class="truncate">{store.collectionTitle}</h1>
    {#if store.collection.type === 'similar' || store.collection.type === 'ids'}
      <button class="clear" title="Back to all photos" aria-label="Back to all photos" onclick={() => store.setCollection({ type: 'all' })}><Icon name="x" size={12} stroke={2.2} /></button>
    {/if}
    <span class="count faint tabular">
      {#if store.collection.type === 'people'}
        {@const named = store.people.filter((p) => p.name).length}
        {named === 1 ? '1 person' : `${formatCount(named)} people`}
      {:else if store.collection.type === 'pets'}
        {plural(store.pets.filter((p) => p.name).length, 'pet')}
      {:else if store.collection.type === 'trash'}
        {store.trash ? plural(store.trash.items.length, 'photo') : ''}
      {:else}
        {store.selection.size ? `${formatCount(store.selection.size)} selected · ` : ''}{plural(store.visible.length, 'photo')}
      {/if}
    </span>
    {#if store.collection.type === 'person'}
      {@const id = store.collection.id}
      <button
        class="btn small"
        title={store.personById.get(id)?.kind === 'pet' ? 'The same pet was found twice: join them up' : 'The same person was found twice: join them up'}
        onclick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          store.mergePicker = { x: r.left, y: r.bottom + 6, id };
        }}
      >
        <Icon name="people" size={13} /> <span class="label">Merge with…</span>
      </button>
    {/if}
    {#if store.collection.type === 'duplicates'}
      {#if store.findingDuplicates}
        <span class="faint">Looking…</span>
      {:else if store.sections.length}
        <button class="btn small" title="In every group, reject all but the photo marked KEEP" onclick={() => store.rejectExtras()}>
          <Icon name="x" size={13} /> <span class="label">Reject all extras</span>
        </button>
        {#if store.allSpares.length}
          <button class="btn danger small" title="In every group, keep the photo marked KEEP and move the rest to the Recycle Bin" onclick={() => store.deleteExtras(store.allSpares)}>
            <Icon name="trash" size={13} /> <span class="label">Keep the KEEPs, delete {store.allSpares.length} extras…</span>
          </button>
        {/if}
      {/if}
    {/if}
    {#if store.collection.type === 'cleanup'}
      {#if store.findingJunk}
        <span class="faint">Looking{store.junkProgress && store.junkProgress.total ? ` · ${store.junkProgress.done.toLocaleString()} of ${store.junkProgress.total.toLocaleString()}` : '…'}</span>
      {:else if store.visible.length}
        <button class="btn small" title="None of these is useless: don't offer them again" onclick={() => store.keepJunk(store.junkShown)}>
          <Icon name="check" size={13} /> <span class="label">Keep all</span>
        </button>
        <button class="btn danger small" title="Move every photo shown here to the trash" onclick={() => store.deletePhotos(store.junkShown)}>
          <Icon name="trash" size={13} /> <span class="label">Move all {store.visible.length} to trash…</span>
        </button>
      {/if}
    {/if}
    {#if store.collection.type === 'rejected' && store.visible.length}
      <button class="btn danger small" title="Move every rejected photo to the Recycle Bin" onclick={() => store.deleteRejected()}>
        <Icon name="trash" size={13} /> <span class="label">Delete all rejected…</span>
      </button>
    {/if}
  </div>

  <div class="search" class:smart={store.smartReady}>
    <span class="lead" class:busy={store.smartBusy}><Icon name={store.smartReady ? 'sparkle' : 'search'} size={14} /></span>
    <input
      bind:this={search}
      class="field"
      type="search"
      placeholder={store.smartReady ? 'Describe it, e.g. “Mochi at the beach 2024”' : 'Search: a name, place, year, “4 stars”…'}
      spellcheck="false"
      bind:value={store.query}
      oninput={() => {
        // People and pets pages have no photos to narrow: search them all.
        if (overview && store.query.trim()) store.setCollection({ type: 'all' });
      }}
      onkeydown={(e) => {
        if (e.key === 'Escape') {
          store.query = '';
          search.blur();
        }
      }}
    />
    {#if store.search.filters.length}
      <!-- What the search was taken to mean: quotes keep a word as description. -->
      <div class="understood" title="Put a word in “quotes” to search for it as written">
        {#each store.search.filters as f (f.label)}<span class="chip">{f.label}</span>{/each}
        {#if store.search.text}<span class="chip text">“{store.search.text}”</span>{/if}
      </div>
    {/if}
    {#if !store.smart?.enabled}
      <button
        class="enable"
        title="Turn on smart search: find photos by describing them (downloads a {store.smart?.downloadMb ?? 210} MB model once, runs on this PC)"
        aria-label="Turn on smart search"
        onclick={() => {
          store.setSmartSearch(true);
          store.toast('Smart search is setting up. Progress shows in the sidebar.');
        }}
      >
        <Icon name="sparkle" size={14} />
      </button>
    {/if}
  </div>

  {#if store.collection.type !== 'map' && !overview}
  <div class="seg" role="radiogroup" aria-label="Layout">
    <button role="radio" aria-checked={store.mode === 'justified'} class:on={store.mode === 'justified'} title="Photo rows" onclick={() => (store.mode = 'justified')}>
      <Icon name="rows" size={15} />
    </button>
    <button role="radio" aria-checked={store.mode === 'grid'} class:on={store.mode === 'grid'} title="Square grid" onclick={() => (store.mode = 'grid')}>
      <Icon name="grid" size={15} />
    </button>
  </div>

  <input class="size" type="range" min="90" max="480" step="1" bind:value={store.size} title="Thumbnail size (Ctrl + scroll)" aria-label="Thumbnail size" />

  {#if store.ranked}
    <span class="pill relevance" title="Results are ordered by how well they match">
      <Icon name="sparkle" size={14} /> Best match first
    </span>
  {:else}
    <button class="pill" onclick={sortMenu} title="Sort">
      <Icon name="sort" size={14} />
      <span>{sortLabel}</span>
      <Icon name="down" size={12} stroke={2} />
    </button>
  {/if}
  <button class="pill" onclick={groupMenu} title="Group">
    <span class="faint">Group</span>
    <span>{groups.find(([k]) => k === store.group)?.[1]}</span>
    <Icon name="down" size={12} stroke={2} />
  </button>
  <button class="icon-btn" class:on={filtered} title="Filter" onclick={filterMenu}>
    <Icon name="filter" size={17} />
  </button>

  {/if}

  <span class="divider"></span>
  <button class="icon-btn" class:on={store.showInfo} title="Info (I)" onclick={() => (store.showInfo = !store.showInfo)}>
    <Icon name="info" size={17} />
  </button>
  <button class="icon-btn" title="Settings (Ctrl+,)" onclick={() => (store.settingsOpen = true)}>
    <Icon name="gear" size={17} />
  </button>
</header>

{#if menu}
  <ContextMenu {...menu} onclose={() => (menu = null)} />
{/if}

<style>
  .toolbar {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 52px;
    padding: 0 calc(var(--controls-w) + 6px) 0 10px;
    flex: none;
    border-bottom: 1px solid var(--sep);
  }
  .title {
    display: flex;
    align-items: baseline;
    gap: 10px;
    min-width: 0;
    flex: 1;
    padding-left: 4px;
    overflow: hidden;
    /* Narrow windows: buttons drop their words before anything overlaps. */
    container: title / inline-size;
  }
  .title > :global(*) {
    flex-shrink: 0;
  }
  .title > h1 {
    flex-shrink: 1;
    min-width: 3.5em;
  }
  .title > .count {
    flex-shrink: 3;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @container title (max-width: 560px) {
    .btn.small .label {
      display: none;
    }
  }
  @container title (max-width: 400px) {
    .count,
    .back .label {
      display: none;
    }
  }
  h1 {
    margin: 0;
    font: 650 17px/1.2 var(--font-display);
    letter-spacing: -0.015em;
    min-width: 0;
  }
  .title span {
    font-size: 12px;
    white-space: nowrap;
  }
  .back {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    align-self: center;
    margin-right: 2px;
    padding: 3px 8px 3px 4px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--accent);
    font: inherit;
    font-size: 13px;
    white-space: nowrap;
    cursor: default;
  }
  .back:hover {
    background: var(--hover);
  }
  .btn.small {
    align-self: center;
    height: 24px;
    padding: 0 9px;
    gap: 5px;
    font-size: 12px;
    white-space: nowrap;
  }
  .understood {
    position: absolute;
    top: calc(100% + 6px);
    left: 0;
    z-index: 30;
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    max-width: 420px;
    padding: 5px 6px;
    border-radius: 9px;
    background: #26262a;
    box-shadow: var(--shadow-lg);
    pointer-events: none;
  }
  .understood .chip {
    padding: 1px 8px;
    border-radius: 99px;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
    color: var(--text);
    font-size: 11.5px;
    white-space: nowrap;
  }
  .understood .chip.text {
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-2);
  }
  .search {
    position: relative;
    display: flex;
    align-items: center;
    color: var(--text-3);
  }
  .lead {
    position: absolute;
    left: 10px;
    display: grid;
    pointer-events: none;
  }
  .search.smart .lead {
    color: #bf9bff;
  }
  .lead.busy {
    animation: pulse 0.9s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.35;
    }
  }
  .enable {
    position: absolute;
    right: 5px;
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border-radius: 6px;
    color: var(--text-3);
  }
  .enable:hover {
    color: #bf9bff;
    background: rgba(191, 155, 255, 0.14);
  }
  .relevance {
    color: #d4bfff;
  }
  .relevance :global(svg) {
    color: #bf9bff !important;
  }
  .clear {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    background: var(--active);
    color: var(--text-2);
    align-self: center;
    flex: none;
  }
  .clear:hover {
    background: rgba(255, 255, 255, 0.18);
    color: var(--text);
  }
  .search input {
    width: 180px;
    height: 30px;
    padding-left: 30px;
    transition:
      width 200ms var(--ease-out),
      box-shadow 120ms,
      background 120ms;
  }
  .search input:focus,
  .search.smart input {
    width: clamp(190px, 24vw, 300px);
  }
  .search input::-webkit-search-cancel-button {
    filter: invert(0.7);
  }
  .seg {
    display: flex;
    padding: 2px;
    border-radius: 8px;
    background: var(--bg-input);
    box-shadow: inset 0 0 0 0.5px var(--border);
    margin-left: 6px;
  }
  .seg button {
    display: grid;
    place-items: center;
    width: 30px;
    height: 26px;
    border-radius: 6px;
    color: var(--text-2);
    transition:
      background 120ms,
      color 120ms;
  }
  .seg button.on {
    background: rgba(255, 255, 255, 0.14);
    color: var(--text);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.3);
  }
  .size {
    width: 76px;
    margin: 0 6px;
  }
  .pill {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 10px;
    border-radius: 8px;
    color: var(--text);
    white-space: nowrap;
  }
  .pill:hover {
    background: var(--hover);
  }
  .pill :global(svg) {
    color: var(--text-2);
  }
  .divider {
    width: 1px;
    height: 20px;
    margin: 0 4px;
    background: var(--sep);
  }

  @media (max-width: 1180px) {
    .size,
    .pill .faint {
      display: none;
    }
    .search input {
      width: 160px;
    }
  }
</style>
