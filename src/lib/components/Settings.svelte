<script lang="ts">
  import { api } from '../api';
  import { formatAgo, formatBytes, formatCount, inside, plural, sameDrive } from '../format';
  import { store } from '../store.svelte';
  import type { CacheInfo, ModelChoice, Settings, Split, Subject } from '../types';
  import Icon from './Icon.svelte';
  import Help from './Help.svelte';
  import { help, splitHelp } from '../help';

  let draft = $state<Settings>(structuredClone($state.snapshot(store.settings!)));
  let cache = $state<CacheInfo | null>(null);
  let newSource = $state('');
  let saving = $state(false);
  let found = $state<string[]>([]);

  api.cacheInfo().then((c) => (cache = c)).catch(() => {});
  api.suggestInboxes().then((s) => (found = s)).catch(() => {});

  // Deleting from a synced folder deletes everywhere: from iCloud Photos, off the iPhone too.
  const isCloud = (path: string) => /icloud|onedrive|dropbox|google ?drive/i.test(path);
  const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).slice(-2).join(' › ');
  const suggestions = $derived(found.filter((f) => !draft.inboxes.some((i) => i.path.toLowerCase() === f.toLowerCase())));

  function addInbox(path: string | null) {
    const p = path?.trim();
    if (!p || draft.inboxes.some((i) => i.path.toLowerCase() === p.toLowerCase())) return;
    draft.inboxes.push({ path: p, cleanup: false });
  }

  // Smart search, the graphics card, faces and pets have switches that apply
  // (and download, and start looking) right away: not part of what's saved.
  const live = (s: Settings | null) => ({ smartSearch: s?.smartSearch, smartGpu: s?.smartGpu, faces: s?.faces, pets: s?.pets, cacheVersion: s?.cacheVersion });
  const comparable = (s: Settings | null) =>
    JSON.stringify({ ...s, smartSearch: undefined, smartGpu: undefined, faces: undefined, pets: undefined, cacheVersion: undefined });
  const dirty = $derived(comparable(draft) !== comparable(store.settings));

  async function pick(key: 'importTo' | 'backupTo' | 'network' | 'editorPath', title: string) {
    const path = await api.pickFolder(title);
    if (path) draft[key] = path;
  }

  async function save() {
    saving = true;
    const clean = (v: string | null) => (v?.trim() ? v.trim() : null);
    const next = {
      ...$state.snapshot(draft),
      inboxes: draft.inboxes.filter((i) => i.path.trim()).map((i) => ({ path: i.path.trim(), cleanup: i.cleanup && !isCloud(i.path) })),
      importTo: clean(draft.importTo),
      backupTo: clean(draft.backupTo),
      network: clean(draft.network),
      networkName: clean(draft.networkName),
      editorPath: clean(draft.editorPath),
      // As they are now, not as they were when this opened.
      ...live(store.settings),
    } as Settings;
    await store.saveSettings(next);
    draft = structuredClone(next);
    saving = false;
  }

  async function addSource() {
    if (!newSource.trim()) return;
    await store.addSource(newSource.trim());
    newSource = '';
  }

  async function rebuild() {
    await store.rebuildThumbnails();
    cache = await api.cacheInfo();
  }

  function close() {
    store.settingsOpen = false;
  }

  const analysisNames = { smartSearch: 'Smart search', faces: 'Faces', pets: 'Pets', text: 'Reading text' } as const;

  function tierText(split: Split): string {
    const pc = {
      low: 'A low-end PC: one processor is kept free for the window, and the analyses share the rest.',
      medium: 'A mid-range PC: one processor is kept free for the window, and the analyses share the rest.',
      high: 'A high-end PC: a few processors are kept free for the window, and an analysis with more than it can use looks at several photos at once.',
    }[split.tier];
    const turns = split.together ? '' : ' Memory is short, so the analyses take turns rather than all running at once.';
    const card = {
      none: '',
      shared: ' The graphics built into the processor take the heaviest work.',
      modest: ' The graphics card takes the heaviest work it has room for.',
      strong: ' The graphics card takes the heavy work.',
    }[split.card];
    return pc + turns + (store.settings?.smartGpu ? card : '');
  }

  function where(a: Split['analyses'][number]): string {
    if (a.onCard) return 'Graphics card';
    const threads = plural(a.threads, 'processor');
    const how = a.copies > 1 ? `${a.copies} photos at once, ${threads} each` : threads;
    return a.cardFailed ? `${how} (the graphics card couldn't start it)` : how;
  }

  // What's switched on changes how the work is shared.
  $effect(() => {
    const s = store.settings;
    void [s?.smartSearch, s?.faces, s?.pets, s?.readText, s?.smartGpu];
    void store.refreshModels();
  });

  function updateLine(): string {
    const u = store.update;
    if (!u) return '';
    const when = u.checkedAt ? ` · checked ${formatAgo(u.checkedAt)}` : '';
    switch (u.phase) {
      case 'checking':
        return 'Looking for a new version…';
      case 'downloading':
        return `Downloading ${u.version}…${u.total ? ` ${formatBytes(u.done)} of ${formatBytes(u.total)}` : ''}`;
      case 'ready':
        return `${u.version} is downloaded and ready${u.notes ? `: ${u.notes}` : ''}`;
      case 'installing':
        return `Installing ${u.version}…`;
      case 'upToDate':
        return `Up to date${when}`;
      case 'error':
        return `Couldn't check for updates${when}`;
      default:
        return 'Looks for new versions a few minutes after starting, then every 6 hours.';
    }
  }
</script>

{#snippet again(kind: Subject)}
  {@const pets = kind === 'pet'}
  <div class="row">
    <div class="grow">
      <span>Look again</span>
      <small class="faint">
        Sends every photo through {pets ? 'pet' : 'face'} recognition again, including what came from another PC.
        Search again keeps your names; Start over forgets every {pets ? 'pet' : 'person'} and name.
      </small>
    </div>
    <button class="btn" onclick={() => store.reidentify(kind, false)} title={`Find the ${pets ? 'pets' : 'faces'} in every photo again; names stay`}>
      <Icon name="sync" size={14} /> Search again
    </button>
    <button class="btn danger" onclick={() => store.reidentify(kind, true)} title={`Forget every ${pets ? 'pet' : 'person'}, name and correction, and search from scratch`}>
      Start over…
    </button>
  </div>
{/snippet}

<svelte:window
  onkeydown={(e) => {
    if (e.key === 'Escape') close();
  }}
/>

<div class="scrim" role="presentation" onclick={close}></div>
<div class="sheet" role="dialog" aria-modal="true" aria-labelledby="settings-title">
  <header>
    <h2 id="settings-title">Settings</h2>
    <button class="icon-btn" aria-label="Close" onclick={close}><Icon name="x" size={16} /></button>
  </header>

  <div class="body">
    <section>
      <h3><Icon name="drive" size={16} /> Library <Help {...help.library} /></h3>
      <p class="hint">
        The folders on this computer where your photos are kept, e.g. <code>D:\Photos</code>. To share them with other computers, set a
        <strong>network drive</strong> below. Folders new photos first land in (Camera Roll, iCloud Photos, a card import) belong under
        <strong>New photos</strong>, not here.
      </p>
      <ul class="sources">
        {#each store.sources as s (s.id)}
          <li>
            <Icon name={s.offline ? 'offline' : s.path.startsWith('\\\\') ? 'drive' : 'folder'} size={16} />
            <div class="grow">
              <strong>{s.label}</strong>
              <span class="mono faint truncate">{s.path}</span>
              {#if s.offline}<small class="warn">Can't be reached right now. Photos browse from the cache until it's back.</small>{/if}
              {#if draft.inboxes.some((i) => inside(i.path, s.path) || inside(s.path, i.path))}
                <small class="warn">Also an inbox below, so its photos show twice once they're copied. Remove it here: it stays an inbox, and its files aren't touched.</small>
              {/if}
            </div>
            <span class="faint tabular">{formatCount(s.count)} files</span>
            <button class="icon-btn" title="Remove from library (files are not touched)" onclick={() => store.removeSource(s.id)}>
              <Icon name="trash" size={15} />
            </button>
          </li>
        {/each}
      </ul>
      <div class="inline">
        <input class="field grow" placeholder="\\NAS\Photos or D:\Photos" bind:value={newSource} onkeydown={(e) => e.key === 'Enter' && addSource()} />
        <button class="btn" onclick={addSource} disabled={!newSource.trim()}>Add path</button>
        <button class="btn" onclick={async () => { const p = await api.pickFolder('Add a photo folder'); if (p) store.addSource(p); }}>Browse…</button>
      </div>
    </section>

    <section>
      <h3><Icon name="drive" size={16} /> Network drive <Help {...help.network} /></h3>
      <p class="hint">
        A folder on a network drive that every computer shares photos through, e.g. <code>\\NAS\Photos</code>. This computer uploads
        its library into a folder of its own there, keeping the same folders inside, and a photo deleted here goes to the trash there too.
      </p>
      <label class="row">
        <span>Network folder</span>
        <div class="inline grow">
          <input class="field grow" placeholder="\\NAS\Photos (off when empty)" bind:value={draft.network} />
          <button class="btn" onclick={() => pick('network', 'Network folder to share photos through')}>Browse…</button>
        </div>
      </label>
      {#if draft.network?.trim()}
        <label class="row">
          <span>This computer's folder <Help {...help.networkName} /></span>
          <input class="field grow" placeholder={store.network?.name ?? 'This computer'} bind:value={draft.networkName} />
        </label>
        <p class="hint">
          Uploads to <span class="mono">{draft.network.trim().replace(/[\\/]+$/, '')}\{draft.networkName?.trim() || store.network?.name || 'This computer'}</span>
        </p>
      {/if}
      {#if store.network?.target && store.network.onTheDrive.length}
        <p class="warn">
          <Icon name="info" size={14} />
          {store.network.onTheDrive.length === 1 ? 'A library folder is' : 'Some library folders are'} on the network drive already
          ({store.network.onTheDrive.join(', ')}), so {store.network.onTheDrive.length === 1 ? "it isn't" : "they aren't"} uploaded. Only
          folders on this computer are.
        </p>
      {/if}
      {#if store.network?.target && store.settings?.network}
        <div class="row">
          <div class="grow">
            <span>
              {#if store.network.running}Uploading… {store.network.total ? `${formatCount(store.network.done)} of ${formatCount(store.network.total)} files` : 'looking for changes'}
              {:else if store.network.lastUploaded}Up to date as of {formatAgo(store.network.lastUploaded)}
              {:else}Not uploaded yet{/if}
            </span>
            {#if store.network.error && !store.network.running}<small class="warn">{store.network.error}</small>{/if}
          </div>
          <button class="btn" disabled={store.network.running} onclick={() => api.uploadNow()}>
            <Icon name="sync" size={14} /> Upload now
          </button>
        </div>
      {/if}
    </section>

    <section>
      <h3><Icon name="sync" size={16} /> New photos</h3>
      <p class="hint">
        <strong>Inboxes</strong> are folders on this PC where new photos first land: one you copy the camera's card into, the camera's Wi-Fi
        folder (FUJIFILM <em>PC AutoSave</em>), or <em>iCloud for Windows</em>. Fujicloud watches them and copies each new photo into the
        library folder you pick below, into a folder named after the inbox (keeping the folders inside it), checked against the original.
      </p>
      <div class="flow">
        <div class="node"><Icon name="camera" size={18} /><span>Camera · phone</span></div>
        <span class="arrow">card · Wi-Fi</span>
        <div class="node"><Icon name="folder" size={18} /><span>Inboxes</span></div>
        <span class="arrow">LAN</span>
        <div class="node"><Icon name="drive" size={18} /><span>Library</span></div>
      </div>
      <div class="row top">
        <span>Inbox folders <Help {...help.inboxes} /></span>
        <div class="grow inboxes">
          {#each draft.inboxes as inbox, i (inbox.path)}
            {@const cloud = isCloud(inbox.path)}
            <div class="inbox">
              <Icon name={cloud ? 'backup' : 'folder'} size={15} />
              <div class="grow">
                <span class="truncate" title={inbox.path}>{folderName(inbox.path)}</span>
                <small class="mono faint truncate">{inbox.path}</small>
                {#if draft.importTo && store.sources.some((s) => inside(inbox.path, s.path)) && !inside(inbox.path, draft.importTo)}
                  {@const lib = store.sources.find((s) => inside(inbox.path, s.path))}
                  <small class="warn">
                    Also a library folder, so its photos show twice once copied.
                    {#if lib}<button class="linkish" onclick={(e) => { e.preventDefault(); store.removeSource(lib.id); }}>Remove it from the library</button> (its files stay).{/if}
                  </small>
                {/if}
              </div>
              <label
                class="cleanup"
                class:disabled={cloud}
                title={cloud
                  ? 'Not for synced folders: deleting from iCloud Photos deletes the photo from your iPhone too.'
                  : 'Once the library copy has been checked byte for byte, move the inbox file to the Recycle Bin.'}
              >
                <input type="checkbox" disabled={cloud} bind:checked={inbox.cleanup} />
                Free up space <Help {...help.inboxCleanup} />
              </label>
              <button class="icon-btn" title="Stop watching this folder" onclick={() => draft.inboxes.splice(i, 1)}>
                <Icon name="x" size={14} />
              </button>
            </div>
          {/each}
          <div class="inline wrap">
            <button class="btn" onclick={async () => addInbox(await api.pickFolder('Folder new photos arrive in'))}>
              <Icon name="plus" size={13} stroke={2} /> Add folder…
            </button>
            {#each suggestions as s (s)}
              <button class="btn ghost" title={s} onclick={() => addInbox(s)}>
                <Icon name="plus" size={13} stroke={2} /> {isCloud(s) ? 'iCloud Photos' : folderName(s)}
              </button>
            {/each}
          </div>
        </div>
      </div>
      <label class="row">
        <span>Copy new photos to <Help {...help.importTo} /></span>
        <div class="inline grow">
          <select class="field grow" bind:value={draft.importTo}>
            {#if !draft.importTo}<option value="">Choose a library folder…</option>{/if}
            {#each store.sources as s (s.id)}
              <option value={s.path}>{s.label} · {s.path}</option>
            {/each}
            {#if draft.importTo && !store.sources.some((s) => s.path.toLowerCase() === draft.importTo?.toLowerCase())}
              <option value={draft.importTo}>{draft.importTo}</option>
            {/if}
          </select>
          <button class="btn" onclick={() => pick('importTo', 'Library folder for new photos')}>Other…</button>
        </div>
      </label>
      <label class="row toggle">
        <div>
          <span>Sort into date folders <Help {...help.dateFolders} /></span>
          <small class="faint">
            {draft.dateFolders ? 'A folder for each day, e.g. 2024\\2024-10-12' : "Off: each inbox keeps its own folder, e.g. photos-1_of_2\\Bridal Party. The app still sorts by date."}
          </small>
        </div>
        <input type="checkbox" class="switch" bind:checked={draft.dateFolders} />
      </label>
      <label class="row">
        <span>Parallel copies <Help {...help.parallel} /></span>
        <div class="inline grow">
          <input type="range" min="1" max="8" bind:value={draft.parallelCopies} class="grow" />
          <span class="tabular value">{draft.parallelCopies}</span>
        </div>
      </label>
      <label class="row toggle">
        <div>
          <span>Check every copy byte for byte <Help {...help.thorough} /></span>
          <small class="faint">Reads each copy back in full. Slower over Wi-Fi; off, copies are checked by size and both ends.</small>
        </div>
        <input type="checkbox" class="switch" bind:checked={draft.thoroughCopies} />
      </label>
      {#if store.sync?.waiting}
        <p class="warn">
          <Icon name="offline" size={14} /> The library can't be reached. {store.sync.waiting} photo{store.sync.waiting === 1 ? '' : 's'} will be copied
          when it's back.
        </p>
      {:else if store.sync?.active}
        <p class="ok">
          <Icon name="check" size={14} stroke={2.4} /> Watching {store.sync.inboxes?.length === 1
            ? folderName(store.sync.inboxes[0])
            : `${store.sync.inboxes?.length ?? 0} folders`}
        </p>
      {/if}
    </section>

    <section>
      <h3><Icon name="backup" size={16} /> Backup</h3>
      <p class="hint">
        The <strong>library</strong> is the copy every PC works on and syncs through. The <strong>backup</strong> is a second,
        separate folder nobody works in: new and changed photos and sidecars are copied into it and checked, and nothing is ever deleted
        from it, so a photo deleted or spoiled in the library is still there. It can be on the same network drive too, beside the library.
      </p>
      <label class="row">
        <span>Back up to <Help {...help.backup} /></span>
        <div class="inline grow">
          <input class="field grow" placeholder="E:\Fujicloud Backup (off when empty)" bind:value={draft.backupTo} />
          <button class="btn" onclick={() => pick('backupTo', 'Folder to back the library up to')}>Browse…</button>
        </div>
      </label>
      {#if [draft.importTo, ...store.sources.map((s) => s.path)].some((lib) => inside(draft.backupTo, lib))}
        <p class="warn">
          <Icon name="offline" size={14} /> That folder is inside the library, so the backup would show up in it as copies of every photo. Put it
          beside the library instead, e.g. <span class="mono">\\NAS\Fujicloud Backup</span> next to <span class="mono">\\NAS\Photos</span>.
        </p>
      {:else if sameDrive(draft.backupTo, [draft.importTo, ...store.sources.map((s) => s.path)])}
        <p class="hint">
          <Icon name="info" size={14} /> This is on the same drive as the library. It keeps every photo even if it's deleted, edited or damaged
          in the library, but not if the drive itself fails: for that, a second drive (another one in the network drive, or this PC's own disk) is
          safer. Turn the backup on on one PC only; it backs up the whole library for all of them.
        </p>
      {/if}
      {#if store.backup?.target}
        <div class="row">
          <div class="grow">
            <span>
              {#if store.backup.running}Backing up… {store.backup.total ? `${formatCount(store.backup.done)} of ${formatCount(store.backup.total)} photos` : 'looking for changes'}
              {:else if store.backup.lastBackedUp}Last backed up {formatAgo(store.backup.lastBackedUp)}
              {:else}Not backed up yet{/if}
            </span>
            {#if store.backup.error && !store.backup.running}<small class="warn">{store.backup.error}</small>{/if}
          </div>
          <button class="btn" disabled={store.backup.running} onclick={() => api.backupNow()}>
            <Icon name="backup" size={14} /> Back up now
          </button>
        </div>
      {/if}
    </section>

    <section>
      <h3><Icon name="edit" size={16} /> Editing</h3>
      <label class="row">
        <span>Editor <Help {...help.editor} /></span>
        <div class="inline grow">
          <input class="field grow" placeholder={store.editor ?? 'Photoshop not found. Paste the path to Photoshop.exe'} bind:value={draft.editorPath} />
        </div>
      </label>
      <label class="row toggle">
        <div>
          <span>Open the RAW for RAW+JPEG pairs <Help {...help.editRaw} /></span>
          <small class="faint">Photoshop opens RAFs in Camera Raw.</small>
        </div>
        <input type="checkbox" class="switch" bind:checked={draft.editRaw} />
      </label>
      <label class="row toggle">
        <div>
          <span>Write ratings to XMP sidecars <Help {...help.sidecars} /></span>
          <small class="faint">So stars and colour labels show up in Lightroom, Bridge and Camera Raw, and other PCs get your ratings, albums, names and what the models found (no need to look again). Existing develop settings are kept.</small>
        </div>
        <input type="checkbox" class="switch" bind:checked={draft.writeXmp} />
      </label>
      <label class="row toggle">
        <div>
          <span>Ask before taking changes from other PCs <Help {...help.review} /></span>
          <small class="faint">When another PC changes stars, picks, labels, favourites or albums, or deletes photos, see what changed and choose photo by photo which changes to accept. Off takes everything as it comes.</small>
        </div>
        <input type="checkbox" class="switch" bind:checked={draft.reviewSync} />
      </label>
      <label class="row toggle">
        <div>
          <span>Keep running when the window is closed <Help {...help.background} /></span>
          <small class="faint">Importing, syncing, backing up and analysing carry on. The icon by the clock opens the window again; right-click it to quit.</small>
        </div>
        <input type="checkbox" class="switch" checked={draft.runInBackground === true} onchange={(e) => (draft.runInBackground = e.currentTarget.checked)} />
      </label>
    </section>

    <section>
      <h3><Icon name="down" size={16} /> Updates</h3>
      <div class="row">
        <div class="grow">
          <span>Fujicloud {store.update?.current || store.version} <Help {...help.updates} /></span>
          <small class="faint">{updateLine()}</small>
          {#if store.update?.phase === 'error' && store.update.error}<small class="warn">{store.update.error}</small>{/if}
        </div>
        {#if store.update?.phase === 'ready'}
          <button class="btn primary" onclick={() => store.installUpdate()}>Restart to update</button>
        {:else}
          <button class="btn" disabled={store.update?.phase === 'checking' || store.update?.phase === 'downloading'} onclick={() => store.checkForUpdate()}
            >Check for updates</button
          >
        {/if}
      </div>
      {#if store.update?.phase === 'downloading' && store.update.total}
        <div class="progress"><i style:width="{(store.update.done / store.update.total) * 100}%"></i></div>
      {/if}
      <label class="row toggle">
        <div>
          <span>Install updates automatically</span>
          <small class="faint">New versions download by themselves. With the window closed (running by the clock) they install and restart straight away, unless photos are being imported or backed up; with it open, you choose when to restart, or it happens next time you quit.</small>
        </div>
        <input type="checkbox" class="switch" checked={draft.autoUpdate !== false} onchange={(e) => (draft.autoUpdate = e.currentTarget.checked)} />
      </label>
    </section>

    <section>
      <h3><Icon name="stack" size={16} /> Analysis models</h3>
      <p class="hint">
        Smart search and faces can use bigger models on a PC with power to spare: they find photos from a description far more often
        and tell people apart better, but take about 2 GB more to download and longer to analyse each photo. Light keeps smart search
        quick on a PC with 4 processors or less than 8 GB of memory.
      </p>
      {#if store.models}
        {@const hw = store.models.hardware}
        <div class="row">
          <div class="grow">
            <span>Model size <Help {...help.models} /></span>
            <small class="faint">
              This PC: {plural(hw.processors, 'processor')} · {Math.round(hw.memoryGb)} GB memory{hw.gpu ? ` · ${hw.gpu}${hw.gpuMemoryGb >= 1 ? ` (${Math.round(hw.gpuMemoryGb)} GB)` : ''}` : ''}.
              Automatic uses {({ light: 'the light', standard: 'the standard', best: 'the bigger' })[store.models.recommended]} models here.
            </small>
          </div>
          <div class="seg" role="radiogroup" aria-label="Model size">
            {#each [['auto', 'Automatic'], ['light', 'Light'], ['standard', 'Standard'], ['best', 'Best']] as [value, label] (value)}
              <button
                role="radio"
                aria-checked={(store.settings?.models ?? 'auto') === value}
                class:on={(store.settings?.models ?? 'auto') === value}
                onclick={() => store.setModels(value as ModelChoice)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      {/if}
    </section>

    {#if store.models?.split}
      {@const split = store.models.split}
      {@const running = split.analyses.filter((a) => a.on)}
      <section>
        <h3><Icon name="cpu" size={16} /> How the work is shared</h3>
        <p class="hint">{tierText(split)}</p>
        {#if running.length}
          <ul class="placed">
            {#each running as a (a.analysis)}
              <li>
                <span>{analysisNames[a.analysis]} <Help {...splitHelp[a.analysis]} quiet /></span>
                <small class:warn={a.cardFailed} class:faint={!a.cardFailed}>{where(a)}</small>
              </li>
            {/each}
          </ul>
        {:else}
          <small class="faint">No analyses are switched on.</small>
        {/if}
      </section>
    {/if}

    <section>
      <h3><Icon name="sparkle" size={16} /> Smart search</h3>
      <p class="hint">
        Find photos by describing them, like <em>“golden hour at the beach”</em> or <em>“dog in the snow”</em>, and right-click any photo to
        find similar ones. Uses Google's {({ light: 'SigLIP', standard: 'SigLIP 2', best: 'SigLIP 2 large' })[store.models?.level ?? 'standard']} model, downloaded once ({store.smart?.downloadMb ?? 210} MB). It runs entirely on this PC, so
        your photos never leave your network.
      </p>
      <label class="row toggle">
        <div>
          <span>Enable smart search <Help {...help.smart} /></span>
          <small class="faint">
            {#if !store.smart?.enabled}Off
            {:else if store.smart.phase === 'downloading'}Downloading model… {store.smart.total
                ? `${formatBytes(store.smart.done)} of ${formatBytes(store.smart.total)}`
                : store.smart.done
                  ? `${formatBytes(store.smart.done)} so far`
                  : 'connecting'}
            {:else if store.smart.phase === 'loading'}Starting…
            {:else if store.smart.phase === 'indexing'}Analysing photos{store.smart.runningOn ? ` on the ${store.smart.runningOn}` : ''}… {formatCount(store.smart.done)} of {formatCount(store.smart.total)}
            {:else if store.smart.phase === 'error'}Problem: {store.smart.error}
            {:else}Ready · {formatCount(store.smart.indexed)} photos analysed{/if}
          </small>
        </div>
        <input type="checkbox" class="switch" checked={!!store.smart?.enabled} onchange={(e) => store.setSmartSearch(e.currentTarget.checked)} />
      </label>
      {#if store.smart?.enabled && store.smart.total && store.smart.phase !== 'ready'}
        <div class="progress"><i style:width="{(store.smart.done / store.smart.total) * 100}%"></i></div>
      {/if}
      <label class="row toggle" class:disabled={!store.smart?.gpu}>
        <div>
          <span>Use the graphics card for analysis <Help {...help.gpu} /></span>
          <small class="faint">
            {#if store.smart?.gpu}
              {store.smart.gpu.name}{store.smart.gpu.vramMb >= 1024 ? ` · ${Math.round(store.smart.gpu.vramMb / 1024)} GB` : ''}. The heavier analyses
              run there, as many as it has room for, many times faster than on the processor (DirectML, works with NVIDIA, AMD and Intel).
            {:else}
              No DirectX 12 graphics card found, so photos are analysed on the CPU.
            {/if}
          </small>
          {#if store.smart?.gpuError}
            <small class="warn">The GPU couldn't start, so the CPU is used instead: {store.smart.gpuError}</small>
          {/if}
        </div>
        <input
          type="checkbox"
          class="switch"
          disabled={!store.smart?.gpu}
          checked={!!store.smart?.gpu && !!store.smart?.useGpu}
          onchange={(e) => store.setSmartGpu(e.currentTarget.checked)}
        />
      </label>
    </section>

    <section>
      <h3><Icon name="people" size={16} /> People</h3>
      <p class="hint">
        Finds the faces in your photos and groups each person's photos, so you can name them once and find them anywhere. It runs entirely
        on this PC using InsightFace's SCRFD and ArcFace models, as Immich does (downloaded once, {store.faces?.downloadMb ?? 183} MB). Faces never leave your
        network.
      </p>
      <label class="row toggle">
        <div>
          <span>Recognise faces <Help {...help.faces} /></span>
          <small class="faint">
            {#if !store.faces?.enabled}Off
            {:else if store.faces.phase === 'downloading'}Downloading models… {store.faces.total ? `${formatBytes(store.faces.done)} of ${formatBytes(store.faces.total)}` : 'connecting'}
            {:else if store.faces.phase === 'indexing'}Looking for faces… {formatCount(store.faces.done)} of {formatCount(store.faces.total)}
            {:else if store.faces.phase === 'error'}Problem: {store.faces.error}
            {:else}Ready · {formatCount(store.faces.scanned)} photos searched · {store.people.filter((p) => p.name).length === 1 ? '1 person' : `${store.people.filter((p) => p.name).length} people`} named{/if}
          </small>
        </div>
        <input type="checkbox" class="switch" checked={!!store.faces?.enabled} onchange={(e) => store.setFaces(e.currentTarget.checked)} />
      </label>
      {@render again('person')}
    </section>

    <section>
      <h3><Icon name="paw" size={16} /> Pets</h3>
      <p class="hint">
        Finds the cats and dogs in your photos and tells your pets apart, so you can name each one. It runs entirely on this PC, using
        OpenCV's YOLOX to find pets and Meta's DINOv3 to tell them apart (downloaded once, {store.petStatus?.downloadMb ?? 352} MB). It keeps
        look-alike pets apart, so one pet may show up as two at first: give both the same name to make them one.
      </p>
      <label class="row toggle">
        <div>
          <span>Recognise pets <Help {...help.pets} /></span>
          <small class="faint">
            {#if !store.petStatus?.enabled}Off
            {:else if store.petStatus.phase === 'downloading'}Downloading models… {store.petStatus.total
                ? `${formatBytes(store.petStatus.done)} of ${formatBytes(store.petStatus.total)}`
                : 'connecting'}
            {:else if store.petStatus.phase === 'indexing'}Looking for pets… {formatCount(store.petStatus.done)} of {formatCount(store.petStatus.total)}
            {:else if store.petStatus.phase === 'error'}Problem: {store.petStatus.error}
            {:else}Ready · {formatCount(store.petStatus.scanned)} photos searched · {plural(store.pets.filter((p) => p.name).length, 'pet')} named{/if}
          </small>
        </div>
        <input type="checkbox" class="switch" checked={!!store.petStatus?.enabled} onchange={(e) => store.setPets(e.currentTarget.checked)} />
      </label>
      {@render again('pet')}
    </section>

    <section>
      <h3><Icon name="search" size={16} /> Text in photos</h3>
      <p class="hint">
        Reads the writing in your photos (signs, menus, labels, tickets, screenshots) so typing a word finds them. It runs entirely on this PC,
        using PaddleOCR's small PP-OCRv5 models (downloaded once, {store.textStatus?.downloadMb ?? 21} MB): English and other plain-alphabet text,
        Chinese and Japanese. It reads level writing best; small print is read from photos you've opened, which are kept larger.
      </p>
      <label class="row toggle">
        <div>
          <span>Read text in photos <Help {...help.text} /></span>
          <small class="faint">
            {#if !store.textStatus?.enabled}Off
            {:else if store.textStatus.phase === 'downloading'}Downloading models… {store.textStatus.total
                ? `${formatBytes(store.textStatus.done)} of ${formatBytes(store.textStatus.total)}`
                : 'connecting'}
            {:else if store.textStatus.phase === 'indexing'}Reading… {formatCount(store.textStatus.done)} of {formatCount(store.textStatus.total)}
            {:else if store.textStatus.phase === 'error'}Problem: {store.textStatus.error}
            {:else}Ready · {formatCount(store.textStatus.read)} photos read · {formatCount(store.textStatus.withText)} with something written{/if}
          </small>
        </div>
        <input type="checkbox" class="switch" checked={!!store.textStatus?.enabled} onchange={(e) => store.setReadText(e.currentTarget.checked)} />
      </label>
    </section>

    <section>
      <h3><Icon name="photos" size={16} /> Thumbnail cache <Help {...help.cache} /></h3>
      <div class="row">
        <div class="grow">
          <span>{cache ? formatBytes(cache.bytes) : '…'} on this PC</span>
          <small class="faint mono truncate">{cache?.path ?? ''}</small>
        </div>
        <button class="btn" onclick={() => api.rescan()} title="Look for new, changed and removed photos">
          <Icon name="sync" size={14} /> Rescan library
        </button>
        <button class="btn" onclick={rebuild} title="Make every thumbnail and preview again, e.g. if some look wrong after an update">
          <Icon name="photos" size={14} /> Rebuild thumbnails
        </button>
      </div>
    </section>

    <section>
      <h3><Icon name="info" size={16} /> Help</h3>
      <div class="row">
        <div class="grow">
          <span>Something not working?</span>
          <small class="faint">The log records what Fujicloud did and any problems it ran into. Attach it when reporting an issue.</small>
        </div>
        <button class="btn" onclick={() => api.openLogFolder().catch((e) => store.toast(String(e), 'error'))}>
          <Icon name="folder" size={14} /> Open log folder
        </button>
      </div>
    </section>

    <section class="credits">
      <p class="faint">
        Place names © <a href="https://www.geonames.org" target="_blank" rel="noreferrer">GeoNames</a> (CC BY 4.0). Map © OpenStreetMap
        contributors, tiles by OpenFreeMap; borders from Natural Earth. Smart search uses Google's SigLIP and SigLIP 2 models; People uses InsightFace's SCRFD and ArcFace models (for non-commercial use); text is read with PaddleOCR's PP-OCRv5 (Apache 2.0); Pets uses OpenCV's YOLOX and Meta's DINOv3 models. Movies Windows can't play are converted with FFmpeg (gyan.dev's build, downloaded when first needed).
      </p>
    </section>

    <section class="keys">
      <h3><Icon name="keyboard" size={16} /> Shortcuts</h3>
      <dl>
        <dt><span class="kbd">Space</span></dt><dd>Open / close photo</dd>
        <dt><span class="kbd">Ctrl</span> + click</dt><dd>Select several</dd>
        <dt>Drag a box</dt><dd>Select what it touches (<span class="kbd">Ctrl</span> adds)</dd>
        <dt>Drag selected</dt><dd>Out to Explorer or Photoshop (<span class="kbd">Alt</span>: any photo)</dd>
        <dt><span class="kbd">←</span> <span class="kbd">→</span></dt><dd>Previous / next</dd>
        <dt><span class="kbd">1</span>–<span class="kbd">5</span></dt><dd>Rate (<span class="kbd">0</span> clears)</dd>
        <dt><span class="kbd">P</span> <span class="kbd">X</span> <span class="kbd">U</span></dt><dd>Pick / reject / unflag</dd>
        <dt><span class="kbd">6</span>–<span class="kbd">9</span></dt><dd>Red, yellow, green, blue label</dd>
        <dt><span class="kbd">Z</span></dt><dd>Zoom to 100%</dd>
        <dt><span class="kbd">R</span></dt><dd>Crop, straighten and brightness (viewer)</dd>
        <dt><span class="kbd">Ctrl</span> <span class="kbd">E</span></dt><dd>Edit in Photoshop</dd>
        <dt><span class="kbd">I</span></dt><dd>Info panel</dd>
        <dt><span class="kbd">F</span></dt><dd>Full screen viewer</dd>
        <dt><span class="kbd">Ctrl</span> <span class="kbd">F</span></dt><dd>Search</dd>
        <dt><span class="kbd">Ctrl</span> + scroll</dt><dd>Thumbnail size</dd>
        <dt><span class="kbd">.</span></dt><dd>Favourite</dd>
        <dt><span class="kbd">C</span></dt><dd>Compare before / after</dd>
        <dt><span class="kbd">Ctrl</span> <span class="kbd">Z</span></dt><dd>Undo rating, flag, label</dd>
        <dt><span class="kbd">Del</span></dt><dd>Delete (Recycle Bin)</dd>
      </dl>
    </section>
  </div>

  <footer>
    <button class="btn subtle" onclick={close}>Close</button>
    <button class="btn primary" disabled={!dirty || saving} onclick={save}>{saving ? 'Saving…' : 'Save changes'}</button>
  </footer>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 70;
    background: rgba(0, 0, 0, 0.45);
    animation: fade 180ms ease-out;
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  .sheet {
    position: fixed;
    z-index: 71;
    top: 50%;
    left: 50%;
    width: min(680px, calc(100vw - 48px));
    max-height: min(820px, calc(100vh - 48px));
    display: flex;
    flex-direction: column;
    transform: translate(-50%, -50%);
    border-radius: var(--radius-lg);
    background: #1e1e21;
    box-shadow: var(--shadow-lg);
    animation: rise 260ms var(--ease-out);
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translate(-50%, -48%) scale(0.98);
    }
  }
  header,
  footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 14px 16px 12px 22px;
    flex: none;
  }
  header {
    border-bottom: 1px solid var(--sep);
  }
  footer {
    justify-content: flex-end;
    gap: 8px;
    border-top: 1px solid var(--sep);
    padding: 12px 16px;
  }
  h2 {
    margin: 0;
    font: 650 17px var(--font-display);
  }
  .body {
    overflow-y: auto;
    padding: 4px 22px 10px;
  }
  section {
    padding: 16px 0;
    border-bottom: 1px solid var(--sep);
  }
  section:last-child {
    border: 0;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 0 8px;
    font: 600 13.5px var(--font-display);
  }
  h3 :global(svg) {
    color: var(--accent);
  }
  .hint {
    margin: 0 0 12px;
    color: var(--text-2);
    font-size: 12.5px;
    line-height: 1.5;
  }
  em {
    font-style: normal;
    color: var(--text);
  }
  code,
  .mono {
    font-family: var(--mono);
    font-size: 11.5px;
  }
  code {
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-elev-2);
    color: var(--text);
  }
  .sources {
    list-style: none;
    margin: 0 0 10px;
    padding: 0;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.03);
    box-shadow: inset 0 0 0 0.5px var(--sep);
  }
  .sources:empty {
    display: none;
  }
  .sources li {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 8px 8px 14px;
    color: var(--text-2);
  }
  .sources li + li {
    border-top: 1px solid var(--sep);
  }
  .grow {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .grow strong {
    color: var(--text);
    font-weight: 550;
  }
  .inline {
    display: flex;
    gap: 8px;
    align-items: center;
    flex-direction: row;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 6px 0;
  }
  .row > span:first-child {
    width: 140px;
    flex: none;
    color: var(--text-2);
  }
  .row.toggle {
    justify-content: space-between;
  }
  .row.toggle div {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  small {
    font-size: 11.5px;
  }
  .value {
    width: 18px;
    text-align: right;
  }
  .flow {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    margin: 4px 0 14px;
    padding: 14px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.03);
    box-shadow: inset 0 0 0 0.5px var(--sep);
  }
  .node {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 5px;
    width: 86px;
    font-size: 11.5px;
    color: var(--text-2);
  }
  .node :global(svg) {
    width: 34px;
    height: 34px;
    padding: 8px;
    border-radius: 10px;
    background: rgba(255, 255, 255, 0.08);
    box-shadow: inset 0 0 0 0.5px var(--border);
    color: var(--text);
  }
  .arrow {
    flex: 1;
    max-width: 90px;
    position: relative;
    text-align: center;
    font-size: 10.5px;
    color: var(--text-3);
    padding-bottom: 6px;
    margin-bottom: 18px;
    border-bottom: 1.5px dashed rgba(255, 255, 255, 0.2);
  }
  .placed {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 6px;
  }
  .placed li {
    display: flex;
    justify-content: space-between;
    gap: 12px;
  }
  .row.disabled {
    opacity: 0.6;
  }
  .warn {
    color: #ffb340;
  }
  .progress {
    height: 4px;
    margin-top: 4px;
    border-radius: 2px;
    background: rgba(255, 255, 255, 0.1);
    overflow: hidden;
  }
  .progress i {
    display: block;
    height: 100%;
    background: #bf9bff;
    transition: width 300ms var(--ease);
  }
  .ok {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 8px 0 0;
    color: var(--pick);
    font-size: 12px;
  }
  p.warn {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 8px 0 0;
    font-size: 12px;
  }
  .row.top {
    align-items: flex-start;
  }
  .row.top > span:first-child {
    padding-top: 8px;
  }
  .linkish {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .inboxes {
    gap: 8px;
  }
  .inbox {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 6px 6px 12px;
    border-radius: 9px;
    background: rgba(255, 255, 255, 0.03);
    box-shadow: inset 0 0 0 0.5px var(--sep);
    color: var(--text-2);
  }
  .inbox .grow span {
    color: var(--text);
  }
  .cleanup {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
    font-size: 11.5px;
    white-space: nowrap;
  }
  .cleanup.disabled {
    opacity: 0.45;
  }
  .inline.wrap {
    flex-wrap: wrap;
  }
  .seg {
    display: flex;
    flex: none;
    padding: 2px;
    border-radius: 9px;
    background: var(--bg-input);
    box-shadow: inset 0 0 0 0.5px var(--border);
  }
  .seg button {
    height: 26px;
    padding: 0 11px;
    border-radius: 7px;
    color: var(--text-2);
    font-weight: 500;
  }
  .seg button.on {
    background: rgba(255, 255, 255, 0.14);
    color: var(--text);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.3);
  }
  .btn.ghost {
    background: transparent;
    box-shadow: inset 0 0 0 1px var(--border);
  }
  .credits p {
    margin: 0;
    font-size: 11.5px;
    line-height: 1.5;
  }
  .credits a {
    color: var(--text-2);
  }
  .keys dl {
    display: grid;
    grid-template-columns: 130px 1fr 130px 1fr;
    gap: 8px 12px;
    margin: 0;
    font-size: 12px;
    color: var(--text-2);
  }
  .keys dd {
    margin: 0;
  }
</style>
