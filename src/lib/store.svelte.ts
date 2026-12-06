import { api } from './api';
import { formatDay, formatMonth, plural } from './format';
import { countryName, placeName, recipeSummary, recipeTitle } from './recipe';
import { parseQuery, type Known } from './query';
import { cacheVersion } from './version.svelte';
import type { Junk,
  Album,
  BackupStatus,
  NetworkStatus,
  Collection,
  DuplicateGroup,
  Edit,
  ExportPreset,
  FacesStatus,
  GroupKey,
  Hit,
  Kind,
  Label,
  LayoutMode,
  Person,
  PetsStatus,
  Photo,
  RecipeRow,
  ScanProgress,
  Section,
  Settings,
  SmartStatus,
  SortKey,
  Source,
  Subject,
  SyncStatus,
  ModelChoice,
  SyncChange,
  TextStatus,
  Health,
  Trash,
  Models,
  UpdateStatus,
} from './types';

export interface Toast {
  id: number;
  text: string;
  tone: 'info' | 'error';
  action?: { label: string; run: () => void };
}

/** What the grid exposes so the viewer can animate to and from tiles. */
export interface GridHandle {
  rectOf(id: number): DOMRect | null;
  reveal(id: number): void;
}

const PREFS_KEY = 'fujicloud.prefs.v1';
const ALL_KINDS: Kind[] = ['jpeg', 'raf', 'heif', 'tiff', 'psd', 'png', 'dng', 'video'];

/** Kinds that stand in for a pair when stacked (the picture you look at). */
const PRIMARY: Kind[] = ['jpeg', 'heif', 'png'];
/** Kinds folded under a primary twin: RAWs, and the movie of a Live Photo. */
const SECONDARY: Kind[] = ['raf', 'dng', 'video'];

/** Rating, pick/reject, colour label and favourite: what Ctrl+Z can undo. */
type Field = 'rating' | 'flag' | 'label' | 'favorite';
interface Change {
  field: Field;
  ids: number[];
  before: Map<number, Photo[Field]>;
  after: Photo[Field];
}

const sortKeys: Record<SortKey, (p: Photo) => number | string | null> = {
  taken: (p) => p.takenAt,
  added: (p) => p.addedAt,
  name: (p) => p.name.toLowerCase(),
  size: (p) => p.size,
  rating: (p) => p.rating,
  film: (p) => p.filmSim,
  camera: (p) => p.camera,
  focal: (p) => p.focalLength,
  aperture: (p) => p.aperture,
  shutter: (p) => p.shutter,
  iso: (p) => p.iso,
};

function loadPrefs(): Record<string, unknown> {
  try {
    return JSON.parse(localStorage.getItem(PREFS_KEY) ?? '{}');
  } catch {
    return {};
  }
}

class Store {
  // ---- data from the backend ----
  photos = $state.raw<Photo[]>([]);
  sources = $state.raw<Source[]>([]);
  recipes = $state.raw<RecipeRow[]>([]);
  albums = $state.raw<Album[]>([]);
  settings = $state.raw<Settings | null>(null);
  editor = $state<string | null>(null);
  effects = $state(false);
  ready = $state(false);

  // ---- view state ----
  collection = $state.raw<Collection>({ type: 'all' });
  query = $state('');
  sort = $state<SortKey>('taken');
  desc = $state(true);
  group = $state<GroupKey>('month');
  /** Picked from the menu, rather than the default (which was once Day). */
  #groupChosen = false;
  mode = $state<LayoutMode>('justified');
  size = $state(220);
  kinds = $state.raw<Kind[]>(ALL_KINDS);
  /** Some file types are hidden by the toolbar filter. */
  kindsFiltered = $derived(this.kinds.length < ALL_KINDS.length);
  minRating = $state(0);
  /** Show RAW+JPEG pairs as one tile. */
  stack = $state(true);
  showInfo = $state(false);
  sidebar = $state(true);

  selection = $state.raw<Set<number>>(new Set());
  /** Selection toolbelts showing, so toasts make room. */
  toolbelts = $state(0);
  /** Files from outside are being held over the window. */
  dropping = $state(false);
  focusId = $state<number | null>(null);
  anchorId: number | null = null;
  viewerId = $state<number | null>(null);
  /** Navigate the viewer through these instead of the grid (e.g. from the map). */
  viewerList = $state.raw<number[] | null>(null);
  /** Tile hidden while the viewer animates out of / back into it. */
  hiddenId = $state<number | null>(null);
  settingsOpen = $state(false);
  /** The "add to album" popover. */
  albumPicker = $state.raw<{ x: number; y: number; ids: number[] } | null>(null);
  /** Duplicate groups, once looked for. */
  duplicates = $state.raw<DuplicateGroup[] | null>(null);
  findingDuplicates = $state(false);
  /** Photos that are probably useless, once looked for (see Clean up). */
  junk = $state.raw<Junk[] | null>(null);
  findingJunk = $state(false);
  junkProgress = $state<{ step: 'measuring' | 'blur'; done: number; total: number } | null>(null);
  dupesProgress = $state<{ step: 'gathering' | 'files' | 'pictures'; done: number; total: number } | null>(null);

  /** What finding duplicates is busy with, in words, with how far along. */
  get dupesStatus(): string {
    const p = this.dupesProgress;
    const of = (what: string) => (p && p.total ? `${what} ${p.done.toLocaleString()} of ${p.total.toLocaleString()}` : `${what}…`);
    if (!p || p.step === 'gathering') return 'Gathering your photos…';
    if (p.step === 'files') return p.total ? of('Reading files of the same size:') : 'Reading files of the same size…';
    return p.total ? of('Comparing look-alike photos:') : 'Comparing look-alike photos…';
  }

  /** What finding useless photos is busy with, in words. */
  get junkStatus(): string {
    const p = this.junkProgress;
    if (!p) return 'Getting ready…';
    if (p.step === 'blur') return 'Checking for blurred photos…';
    return p.total ? `Measuring photos: ${p.done.toLocaleString()} of ${p.total.toLocaleString()}` : 'Checking the photos…';
  }
  /** The photo to keep in each duplicate group. */
  keepers = $derived(new Set((this.duplicates ?? []).map((g) => g.ids[0])));
  /** The export sheet, for these photos. */
  exportDialog = $state.raw<{ ids: number[] } | null>(null);
  /** Changes other PCs made, waiting for a look; and whether it's open. */
  review = $state.raw<SyncChange[]>([]);
  /** How many are waiting in all (`review` is the first few hundred). */
  reviewTotal = $state(0);
  reviewOpen = $state(false);
  /** While changes from other PCs are being made: how far it has got. */
  /** Photos being moved to the trash: how many done so far. */
  deleting = $state<{ n: number; done: number; total: number; what: string; where: string } | null>(null);
  reviewProgress = $state<{ step: 'checking' | 'applying'; done: number; total: number } | null>(null);
  /** "Merge with…": who to merge `id` into. */
  /** Merging a person into another, or with `photos`, moving those photos to someone. */
  mergePicker = $state.raw<{ x: number; y: number; id: number; photos?: number[] } | null>(null);
  /** Export progress while one runs. */
  exporting = $state.raw<{ done: number; total: number } | null>(null);
  /** A question waiting for an answer (see `ask`). */
  confirmation = $state.raw<{ title: string; body: string; action: string; cancel?: string; calm?: boolean; resolve: (ok: boolean) => void } | null>(null);
  /** Before/after comparison, shown over everything else. */
  compare = $state.raw<{ before: number; after: number } | null>(null);
  compareMode = $state<'split' | 'slider'>('split');
  /** Where the map should fly to next. */
  mapFocus = $state.raw<{ lat: number; lon: number; zoom?: number } | null>(null);

  // ---- smart search ----
  smart = $state.raw<SmartStatus | null>(null);
  smartHits = $state.raw<{ query: string; scores: Map<number, number> } | null>(null);
  smartBusy = $state(false);
  similarHits = $state.raw<{ id: number; scores: Map<number, number> } | null>(null);

  // ---- background activity ----
  scan = $state.raw<{ label: string; progress: ScanProgress } | null>(null);
  warm = $state.raw<{ done: number; total: number } | null>(null);
  sync = $state.raw<SyncStatus | null>(null);
  toasts = $state.raw<Toast[]>([]);
  backup = $state.raw<BackupStatus | null>(null);
  network = $state.raw<NetworkStatus | null>(null);
  /** Everyone and every pet, hidden strangers too. */
  allPeople = $state.raw<Person[]>([]);
  people = $derived(this.allPeople.filter((p) => !p.hidden && p.kind === 'person'));
  hiddenPeople = $derived(this.allPeople.filter((p) => p.hidden && p.kind === 'person'));
  pets = $derived(this.allPeople.filter((p) => !p.hidden && p.kind === 'pet'));
  hiddenPets = $derived(this.allPeople.filter((p) => p.hidden && p.kind === 'pet'));
  faces = $state.raw<FacesStatus | null>(null);
  petStatus = $state.raw<PetsStatus | null>(null);
  textStatus = $state.raw<TextStatus | null>(null);
  /** Photos with the search's words written in them. */
  textHits = $state.raw<{ query: string; ids: Set<number> } | null>(null);
  /** This PC's hardware and the size of model its analyses use. */
  models = $state.raw<Models | null>(null);
  personById = $derived(new Map(this.allPeople.map((p) => [p.id, p])));
  /** Named people, for name suggestions. */
  names = $derived(this.people.filter((p) => p.name).map((p) => p.name!));
  /** Named pets, likewise. */
  petNames = $derived(this.pets.filter((p) => p.name).map((p) => p.name!));
  version = $state('');
  update = $state.raw<UpdateStatus | null>(null);
  /** Bumped when an offline source comes back, so missing thumbnails retry. */
  reachEpoch = $state(0);

  grid: GridHandle | null = null;
  #toastId = 0;
  #undo: Change[] = [];
  #redo: Change[] = [];

  constructor() {
    const prefs = loadPrefs();
    for (const key of ['sort', 'desc', 'mode', 'size', 'stack', 'showInfo', 'sidebar'] as const) {
      if (key in prefs) (this as Record<string, unknown>)[key] = prefs[key];
    }
    if (prefs.groupChosen === true && typeof prefs.group === 'string') {
      this.group = prefs.group as GroupKey;
      this.#groupChosen = true;
    }
    $effect.root(() => {
      $effect(() => {
        const prefs = { sort: this.sort, desc: this.desc, group: this.group, groupChosen: this.#groupChosen, mode: this.mode, size: this.size, stack: this.stack, showInfo: this.showInfo, sidebar: this.sidebar };
        try {
          localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
        } catch {
          // Storage can be unavailable; preferences just won't persist.
        }
      });

      // And through the text read in photos.
      $effect(() => {
        const q = this.search.text;
        if (!this.textStatus?.enabled || q.length < 2) {
          this.textHits = null;
          return;
        }
        const t = setTimeout(async () => {
          try {
            const ids = await api.searchText(q);
            if (q === this.search.text) this.textHits = { query: q, ids: new Set(ids) };
          } catch (e) {
            console.warn('text search', e);
          }
        }, 200);
        return () => clearTimeout(t);
      });

      // Typed searches also run through smart search, debounced.
      $effect(() => {
        const q = this.search.text;
        const usable = this.smartReady;
        if (!usable || q.length < 3) {
          this.smartHits = null;
          return;
        }
        const t = setTimeout(() => this.#searchSmart(q), 280);
        return () => clearTimeout(t);
      });
    });
  }

  // ---- derived views ----

  byId = $derived(new Map(this.photos.map((p) => [p.id, p])));

  /** Original id → its edits, newest first. */
  editsOf = $derived.by(() => {
    const m = new Map<number, Photo[]>();
    for (const p of this.photos) {
      if (p.editOf == null) continue;
      const list = m.get(p.editOf) ?? [];
      list.push(p);
      m.set(p.editOf, list);
    }
    for (const list of m.values()) list.sort((a, b) => b.mtime - a.mtime);
    return m;
  });
  recipeByKey = $derived(new Map(this.recipes.map((r) => [r.key, r])));

  smartReady = $derived(!!this.smart?.enabled && (this.smart.phase === 'ready' || this.smart.phase === 'indexing') && this.smart.indexed > 0);

  /** True while results are ordered by relevance rather than the sort menu. */
  ranked = $derived.by(() => this.collection.type === 'similar' || (!!this.smartHits && this.smartHits.query === this.search.text));

  /** True for a RAW or Live Photo movie shown as part of its twin's tile. */
  folded(p: Photo, kinds?: Set<Kind>): boolean {
    if (!this.stack || p.pairId == null || !SECONDARY.includes(p.kind)) return false;
    const twin = this.byId.get(p.pairId);
    return !!twin && PRIMARY.includes(twin.kind) && (!kinds || kinds.has(twin.kind));
  }

  albumById = $derived(new Map(this.albums.map((a) => [a.id, a])));

  /** The moving half of a Live Photo, if `p` is the still. */
  liveMovie(p: Photo | undefined): Photo | undefined {
    const twin = p?.pairId != null && p.kind !== 'video' ? this.byId.get(p.pairId) : undefined;
    return twin?.kind === 'video' ? twin : undefined;
  }

  /** What a tile's corner badge says about the files behind it. */
  stackBadge(p: Photo): string | null {
    const twin = p.pairId != null ? this.byId.get(p.pairId) : undefined;
    if (twin && this.stack) {
      if (twin.kind === 'video' || p.kind === 'video') return 'LIVE';
      return `RAW+${p.kind === 'heif' ? 'HEIF' : 'JPG'}`;
    }
    return p.kind === 'raf' ? 'RAW' : p.kind === 'dng' ? 'DNG' : null;
  }

  /** Photos in the current collection, before toolbar filters (for counts). */
  inCollection = $derived.by(() => {
    const c = this.collection;
    // Asked for by name in the search box, rejected photos show where they're otherwise left out.
    const rejects = this.search.filters.some((f) => f.label === 'Rejected');
    const kept = (p: Photo) => rejects || p.flag !== -1;
    const recent = Date.now() / 1000 - 7 * 86400;
    const similar = this.similarHits?.scores;
    const ids =
      c.type === 'ids' ? new Set(c.ids)
      : c.type === 'album' ? new Set(this.albumById.get(c.id)?.ids ?? [])
      : c.type === 'duplicates' ? new Set((this.duplicates ?? []).flatMap((g) => g.ids))
      : c.type === 'cleanup' ? new Set((this.junk ?? []).map((j) => j.id))
      : c.type === 'person' ? new Set(this.personById.get(c.id)?.photoIds ?? [])
      : null;
    const test: (p: Photo) => boolean =
      c.type === 'all' || c.type === 'map' ? (p) => kept(p)
      : c.type === 'picks' ? (p) => p.flag === 1
      : c.type === 'rated' ? (p) => p.rating > 0
      : c.type === 'rejected' ? (p) => p.flag === -1
      : c.type === 'recent' ? (p) => p.addedAt >= recent
      : c.type === 'favorites' ? (p) => p.favorite
      : c.type === 'movies' ? (p) => p.kind === 'video' && kept(p)
      : c.type === 'album' ? (p) => ids!.has(p.id)
      : c.type === 'source' ? (p) => p.sourceId === c.id
      : c.type === 'film' ? (p) => p.filmSim === c.value
      : c.type === 'camera' ? (p) => p.camera === c.value
      : c.type === 'lens' ? (p) => p.lens === c.value
      : c.type === 'recipe' ? (p) => p.recipeKey === c.key && kept(p)
      : c.type === 'country' ? (p) => p.country === c.value && kept(p)
      : c.type === 'ids' || c.type === 'duplicates' || c.type === 'cleanup' || c.type === 'person' ? (p) => ids!.has(p.id)
      : c.type === 'people' || c.type === 'pets' || c.type === 'trash' ? () => false
      : (p) => !!similar && (similar.has(p.id) || (p.pairId != null && similar.has(p.pairId)));
    return this.photos.filter(test);
  });

  /** Places photos were taken, by name, for the search box. */
  #places = $derived.by(() => {
    const out = new Map<string, Known['places'][number]>();
    for (const p of this.photos) {
      if (p.town) out.set(`t ${p.town}`, { name: p.town, field: 'town', value: p.town });
      if (p.region) out.set(`r ${p.region}`, { name: p.region, field: 'region', value: p.region });
      if (p.country) out.set(`c ${p.country}`, { name: countryName(p.country), field: 'country', value: p.country });
    }
    return [...out.values()];
  });

  /** The search box, understood: filters for what it names, and the description left. */
  search = $derived.by(() =>
    parseQuery(this.query, {
      people: this.allPeople.filter((p) => p.name && !p.hidden).map((p) => ({ name: p.name!, photoIds: p.photoIds })),
      albums: this.albums,
      places: this.#places,
      now: Date.now() / 1000,
    }),
  );

  visible = $derived.by(() => {
    const kinds = new Set(this.kinds);
    const { filters, text } = this.search;
    const q = text.toLowerCase();
    const smart = this.smartHits && this.smartHits.query.toLowerCase() === q ? this.smartHits.scores : null;
    const similar = this.collection.type === 'similar' ? this.similarHits?.scores : null;
    const written = this.textHits && this.textHits.query.toLowerCase() === q ? this.textHits.ids : null;
    const scoreOf = (scores: Map<number, number>, p: Photo) => scores.get(p.id) ?? (p.pairId != null ? scores.get(p.pairId) : undefined);
    const textMatch = new Set<number>();

    let list = this.inCollection.filter((p) => {
      if (!kinds.has(p.kind)) return false;
      if (p.rating < this.minRating) return false;
      // A RAW (or a Live Photo's movie) whose twin is shown is folded into that tile.
      if (this.folded(p, kinds)) return false;
      if (!filters.every((f) => f.test(p))) return false;
      if (q) {
        const recipe = p.recipeKey ? this.recipeByKey.get(p.recipeKey)?.name : null;
        const hay = `${p.name} ${p.camera ?? ''} ${p.lens ?? ''} ${p.filmSim ?? ''} ${recipe ?? ''} ${p.folder} ${placeName(p) ?? ''}`.toLowerCase();
        // Named so, or with those words written in the picture.
        const exact = q.split(/\s+/).every((t) => hay.includes(t)) || !!written?.has(p.id) || (p.pairId != null && !!written?.has(p.pairId));
        if (exact) textMatch.add(p.id);
        else if (!smart || scoreOf(smart, p) === undefined) return false;
      }
      return true;
    });

    const ranking = smart ?? similar;
    if (ranking) {
      // Exact text matches first, then by how well the picture matches.
      return list
        .map((p) => ({ p, exact: textMatch.has(p.id) ? 1 : 0, s: scoreOf(ranking, p) ?? -1 }))
        .sort((a, b) => b.exact - a.exact || b.s - a.s || (b.p.takenAt ?? 0) - (a.p.takenAt ?? 0))
        .map((x) => x.p);
    }

    // Recently Added: the newest arrivals first, whatever the sort.
    const arrivals = this.collection.type === 'recent';
    const key = sortKeys[arrivals ? 'added' : this.sort];
    const dir = arrivals || this.desc ? -1 : 1;
    list = list
      .map((p) => ({ p, k: key(p) }))
      .sort((a, b) => {
        // Missing values always sink to the end.
        if (a.k == null || b.k == null) return a.k == null ? (b.k == null ? 0 : 1) : -1;
        if (a.k < b.k) return -dir;
        if (a.k > b.k) return dir;
        return dir * ((a.p.takenAt ?? 0) - (b.p.takenAt ?? 0)) || a.p.id - b.p.id;
      })
      .map((x) => x.p);
    return list;
  });

  sections = $derived.by((): Section[] => {
    const list = this.visible;
    const g = this.group;
    if (this.ranked) {
      const title = this.collection.type === 'similar' ? 'Most similar first' : `Best matches for “${this.search.text}”`;
      return [{ key: 'ranked', title, subtitle: plural(list.length, 'photo'), items: list }];
    }
    if (this.collection.type === 'duplicates') return this.#duplicateSections(list);
    if (this.collection.type === 'cleanup') return this.#junkSections(list);
    if (this.collection.type === 'recent') return this.#arrivalSections(list);
    if (g === 'none') return [{ key: 'all', title: '', subtitle: '', items: list }];
    const keyOf = (p: Photo): [string, string] => {
      const t = p.takenAt ?? 0;
      switch (g) {
        case 'day': return [String(Math.floor(t / 86400)), formatDay(t)];
        case 'month': {
          const d = new Date(t * 1000);
          return [`${d.getUTCFullYear()}-${d.getUTCMonth()}`, formatMonth(t)];
        }
        case 'year': return [String(new Date(t * 1000).getUTCFullYear()), String(new Date(t * 1000).getUTCFullYear())];
        case 'film': return [p.filmSim ?? '', p.filmSim ?? 'Unknown film simulation'];
        case 'recipe': {
          const row = p.recipeKey ? this.recipeByKey.get(p.recipeKey) : undefined;
          return [p.recipeKey ?? '', row ? `${recipeTitle(row)} · ${recipeSummary(row.recipe)}` : 'No recipe recorded'];
        }
        case 'place': {
          const name = placeName(p);
          return [name ?? '', name ?? 'No location'];
        }
        case 'camera': return [p.camera ?? '', p.camera ?? 'Unknown camera'];
        case 'lens': return [p.lens ?? '', p.lens ?? (p.camera?.startsWith('X100') ? 'Fixed 23mm' : 'Unknown lens')];
        case 'folder': return [p.folder, p.folder.split(/[\\/]/).filter(Boolean).slice(-2).join(' / ')];
        default: return ['', ''];
      }
    };
    // Groups appear in sort order: the first photo of a key decides its spot.
    const map = new Map<string, Section>();
    for (const p of list) {
      const [key, title] = keyOf(p);
      let s = map.get(key);
      if (!s) {
        s = { key, title, subtitle: '', items: [] };
        map.set(key, s);
      }
      s.items.push(p);
    }
    const sections = [...map.values()];
    for (const s of sections) {
      const extras: string[] = [];
      if (g === 'day' || g === 'month') {
        const places = new Set(s.items.map((p) => p.town ?? (p.country ? countryName(p.country) : null)).filter(Boolean));
        if (places.size === 1) extras.push([...places][0]!);
        else if (places.size > 1) extras.push(`${places.size} places`);
        const films = new Set(s.items.map((p) => p.filmSim).filter(Boolean));
        if (films.size === 1) extras.push([...films][0]!);
        else if (films.size > 1) extras.push(`${films.size} film sims`);
      }
      s.subtitle = [plural(s.items.length, 'photo'), ...extras].join(' · ');
    }
    return sections;
  });

  /** Grid order, which the viewer and filmstrip navigate through. */
  ordered = $derived(this.sections.length === 1 ? this.sections[0].items : this.sections.flatMap((s) => s.items));

  navOrder = $derived.by(() => {
    if (!this.viewerList) return this.ordered;
    return this.viewerList.map((id) => this.byId.get(id)).filter((p): p is Photo => !!p);
  });

  facets = $derived.by(() => {
    const count = (key: (p: Photo) => string | null) => {
      const m = new Map<string, number>();
      for (const p of this.photos) {
        if (p.flag === -1 || this.folded(p)) continue;
        const k = key(p);
        if (k) m.set(k, (m.get(k) ?? 0) + 1);
      }
      return [...m.entries()].sort((a, b) => b[1] - a[1]);
    };
    return {
      films: count((p) => p.filmSim),
      cameras: count((p) => p.camera),
      lenses: count((p) => p.lens),
      countries: count((p) => p.country),
    };
  });

  counts = $derived.by(() => {
    let picks = 0, rated = 0, rejected = 0, recent = 0, all = 0, places = 0, favorites = 0, movies = 0;
    const since = Date.now() / 1000 - 7 * 86400;
    for (const p of this.photos) {
      if (this.folded(p)) continue;
      if (p.flag === -1) rejected++;
      else all++;
      if (p.flag === 1) picks++;
      if (p.rating > 0) rated++;
      if (p.addedAt >= since) recent++;
      if (p.lat != null && p.flag !== -1) places++;
      if (p.favorite) favorites++;
      if (p.kind === 'video' && p.flag !== -1) movies++;
    }
    return { all, picks, rated, rejected, recent, places, favorites, movies };
  });

  collectionTitle = $derived.by(() => {
    const c = this.collection;
    switch (c.type) {
      case 'all': return 'All Photos';
      case 'picks': return 'Picks';
      case 'rated': return 'Rated';
      case 'rejected': return 'Rejected';
      case 'recent': return 'Recently Added';
      case 'favorites': return 'Favourites';
      case 'movies': return 'Movies';
      case 'album': return this.albumById.get(c.id)?.name ?? 'Album';
      case 'duplicates': return 'Duplicates';
      case 'cleanup': return 'Clean up';
      case 'trash': return 'Trash';
      case 'people': return 'People';
      case 'pets': return 'Pets';
      case 'person': {
        const p = this.personById.get(c.id);
        return p?.name ?? (p?.kind === 'pet' ? 'Which pet is this?' : 'Who is this?');
      }
      case 'map': return 'Places';
      case 'source': return this.sources.find((s) => s.id === c.id)?.label ?? 'Folder';
      case 'recipe': {
        const row = this.recipeByKey.get(c.key);
        return row ? recipeTitle(row) : 'Recipe';
      }
      case 'country': return countryName(c.value);
      case 'ids': return c.title;
      case 'similar': return `Similar to ${this.byId.get(c.id)?.name ?? 'photo'}`;
      default: return c.value;
    }
  });

  /** Targets for rating/flag shortcuts: the selection, else the focused photo. */
  targets = $derived.by((): number[] => {
    if (this.viewerId != null) return [this.viewerId];
    if (this.selection.size) return [...this.selection];
    return this.focusId != null ? [this.focusId] : [];
  });

  // ---- loading ----

  async init() {
    const boot = await api.bootstrap();
    this.sources = boot.sources;
    this.settings = boot.settings;
    cacheVersion.n = boot.settings.cacheVersion;
    this.effects = boot.effects;
    this.editor = boot.editor;
    this.smart = boot.smart;
    this.backup = boot.backup;
    this.network = boot.network;
    this.faces = boot.faces;
    this.petStatus = boot.pets;
    this.textStatus = boot.texts;
    this.models = boot.models;
    this.version = boot.version;
    await this.refresh();
    this.ready = true;
    this.loadReview();
    this.loadHealth();
    // A window that can't play iPhone movies (HEVC) itself gets the
    // converter ahead of time, so the first one plays without a wait.
    const hevc = ['hvc1.1.6.L93.B0', 'hvc1.2.4.L153.B0'];
    if (api.native && typeof MediaSource !== 'undefined' && !hevc.every((c) => MediaSource.isTypeSupported(`video/mp4; codecs="${c}"`)) && this.photos.some((p) => p.kind === 'video')) {
      setTimeout(() => api.fetchConverter().catch(() => {}), 5000);
    }

    await api.listen<{ step: 'measuring' | 'blur'; done: number; total: number }>('junk-progress', (p) => {
      if (this.findingJunk) this.junkProgress = p;
    });
    await api.listen<{ step: 'gathering' | 'files' | 'pictures'; done: number; total: number }>('dupes-progress', (p) => {
      if (this.findingDuplicates) this.dupesProgress = p;
    });
    // The first time the window is closed: carry on in the background?
    await api.listen('ask-background', async () => {
      const keep = await this.ask(
        'Keep Fujicloud running in the background?',
        'Importing, syncing, backing up and analysing carry on with the window closed. Its icon sits by the clock: click it to open, right-click to quit. You can change this in Settings.',
        'Keep running',
        'Quit',
      );
      if (this.settings) this.settings = { ...this.settings, runInBackground: keep };
      await api.closeWindow(keep);
    });
    let refreshTimer: ReturnType<typeof setTimeout> | undefined;
    await api.listen('library-changed', () => {
      clearTimeout(refreshTimer);
      refreshTimer = setTimeout(() => this.refresh(), 250);
    });
    await api.listen<[string, ScanProgress]>('scan', ([label, progress]) => {
      this.scan = progress.phase === 'done' ? null : { label, progress };
    });
    // Other PCs' changes are found by a scan. Besides the one at start,
    // look again when the window comes back into use after a while, so two
    // PCs left open still see each other's stars, albums and deletions.
    let lastScan = Date.now();
    await api.listen('scan-done', () => {
      this.scan = null;
      lastScan = Date.now();
      this.loadHealth();
    });
    window.addEventListener('focus', () => {
      // A drive shown offline may well be back: don't wait for the next check.
      if (this.sources.some((s) => s.offline) || this.sync?.waiting) void api.checkDrives().catch(() => {});
      if (!this.scan && this.sources.length && Date.now() - lastScan > 15 * 60_000) {
        lastScan = Date.now();
        api.rescan();
      }
    });
    await api.listen<number>('pets-learned', (n) => this.toast(`Learned from your names: ${plural(n, 'pet photo')} sorted again`));
    await api.listen<{ done: number; total: number }>('delete-progress', (p) => {
      if (this.deleting) this.deleting = { ...this.deleting, done: p.done, total: p.total };
    });
    await api.listen<{ step: 'checking' | 'applying'; done: number; total: number }>('review-progress', (p) => {
      if (this.reviewProgress) this.reviewProgress = p;
    });
    void api.updateStatus().then((u) => (this.update = u)).catch(() => {});
    await api.listen<UpdateStatus>('update', (u) => {
      const wasReady = this.update?.phase === 'ready';
      this.update = u;
      if (u.phase === 'ready' && !wasReady) {
        this.toast(`Fujicloud ${u.version} is ready`, 'info', { label: 'Restart now', run: () => this.installUpdate() });
      }
    });
    await api.listen<number>('sync-review', async () => {
      const before = this.reviewTotal;
      await this.loadReview();
      if (this.reviewTotal > before && !this.reviewOpen) {
        this.toast(`${plural(this.reviewTotal, 'change')} from another PC to look at`, 'info', { label: 'Review', run: () => (this.reviewOpen = true) });
      }
    });
    // Photos new to the library (from another PC, or copied onto the Shield
    // by hand), seen as they arrive.
    await api.listen<[string, number]>('photos-arrived', ([where, n]) => {
      this.toast(`${plural(n, 'new photo')} on ${where}`, 'info', { label: 'View', run: () => this.setCollection({ type: 'recent' }) });
    });
    await api.listen<string>('scan-error', (msg) => this.toast(msg, 'error'));
    await api.listen<{ done: number; total: number }>('warm', (w) => (this.warm = w.done >= w.total ? null : w));
    await api.listen<SyncStatus>('sync', (s) => {
      const before = this.sync;
      const finished = before?.copying && !s.copying && s.lastImported;
      this.sync = s;
      if (finished) this.toast(`Copied ${plural(s.lastImported!, 'new photo')} to the library`, 'info', { label: 'View', run: () => this.setCollection({ type: 'recent' }) });
      // Retries repeat the same problem; say it once.
      if (s.error && !before?.error) this.toast(s.error, 'error');
    });
    await api.listen<{ done: number; total: number }>('export', (p) => {
      if (this.exporting) this.exporting = p;
    });
    let peopleTimer: ReturnType<typeof setTimeout> | undefined;
    await api.listen('people-changed', () => {
      clearTimeout(peopleTimer);
      peopleTimer = setTimeout(() => this.loadPeople(), 400);
    });
    await api.listen<FacesStatus>('faces', (f) => {
      this.faces = f;
      if (f.phase === 'error' && f.error) this.toast(f.error, 'error');
    });
    await api.listen<PetsStatus>('pets', (f) => {
      this.petStatus = f;
      if (f.phase === 'error' && f.error) this.toast(f.error, 'error');
    });
    await api.listen<TextStatus>('texts', (t) => {
      const was = this.textStatus;
      this.textStatus = t;
      if (t.phase === 'error' && t.error && was?.phase !== 'error') this.toast(t.error, 'error');
    });
    await api.listen<NetworkStatus>('network', (n) => {
      this.network = n;
    });
    await api.listen<BackupStatus>('backup', (b) => {
      const before = this.backup;
      this.backup = b;
      if (b.error && b.error !== before?.error && !b.running) this.toast(`Backup: ${b.error}`, 'error');
    });
    await api.listen('sources-changed', async () => {
      const before = new Set(this.sources.filter((s) => s.offline).map((s) => s.id));
      this.sources = await api.listSources();
      for (const s of this.sources) {
        if (s.offline && !before.has(s.id)) this.toast(`${s.label} can't be reached. Browsing from the cache until it's back.`, 'error');
        if (!s.offline && before.has(s.id)) {
          this.toast(`${s.label} is back`);
          this.reachEpoch++;
        }
      }
    });
    await api.listen<SmartStatus>('smart', (s) => {
      const finished = this.smart?.phase === 'indexing' && s.phase === 'ready';
      this.smart = s;
      if (s.phase === 'error' && s.error) this.toast(s.error, 'error');
      // Re-run the current search so newly analysed photos show up.
      if (finished && this.smartHits) this.#searchSmart(this.smartHits.query);
    });
    await api.onDropPaths(
      (paths) => paths.forEach((p) => this.addSource(p)),
      (over) => (this.dropping = over),
    );
  }

  async refresh() {
    const [photos, sources, recipes, albums, people] = await Promise.all([
      api.listPhotos(),
      api.listSources(),
      api.listRecipes(),
      api.listAlbums(),
      api.listPeople(),
    ]);
    // Photos that went away meanwhile (deleted on another PC, a folder
    // removed): nothing may still point at them.
    const have = new Set(photos.map((p) => p.id));
    if (this.viewerId != null && !have.has(this.viewerId)) {
      const list = this.viewerList ?? this.visible.map((p) => p.id);
      const at = list.indexOf(this.viewerId);
      this.viewerId = list.slice(at + 1).find((id) => have.has(id)) ?? list.slice(0, Math.max(at, 0)).findLast((id) => have.has(id)) ?? null;
    }
    if (this.viewerList?.some((id) => !have.has(id))) this.viewerList = this.viewerList.filter((id) => have.has(id));
    if ([...this.selection].some((id) => !have.has(id))) this.selection = new Set([...this.selection].filter((id) => have.has(id)));
    if (this.focusId != null && !have.has(this.focusId)) this.focusId = null;
    if (this.compare && !(have.has(this.compare.before) && have.has(this.compare.after))) this.compare = null;
    this.photos = photos;
    this.sources = sources;
    this.recipes = recipes;
    this.albums = albums;
    this.allPeople = people;
  }

  async loadPeople() {
    this.allPeople = await api.listPeople();
  }

  // ---- actions ----

  toast(text: string, tone: Toast['tone'] = 'info', action?: Toast['action']) {
    const t = { id: ++this.#toastId, text, tone, action };
    this.toasts = [...this.toasts.slice(-2), t];
    setTimeout(() => (this.toasts = this.toasts.filter((x) => x !== t)), tone === 'error' || action ? 6000 : 2600);
  }

  /** Optimistically patches photos (and their RAW+JPEG twins). */
  #patch(ids: number[], patch: Partial<Photo>) {
    const set = new Set(ids);
    for (const id of ids) {
      const twin = this.byId.get(id)?.pairId;
      if (twin != null) set.add(twin);
    }
    const before = this.photos;
    this.photos = this.photos.map((p) => (set.has(p.id) ? { ...p, ...patch } : p));
    return () => (this.photos = before);
  }

  /** Sets one field on photos (and their twins), with undo. */
  async #set(field: Field, ids: number[], value: Photo[Field], message: string | null) {
    if (!ids.length) return;
    const all = [...new Set(ids.flatMap((id) => [id, this.byId.get(id)?.pairId ?? id]))];
    const before = new Map(all.map((id) => [id, this.byId.get(id)?.[field] ?? null] as [number, Photo[Field]]));
    const revert = this.#patch(ids, { [field]: value });
    try {
      await this.#send(field, ids, value);
      this.#undo = [...this.#undo.slice(-99), { field, ids: all, before, after: value }];
      this.#redo = [];
      if (message) this.toast(message);
    } catch (e) {
      revert();
      this.toast(String(e), 'error');
    }
  }

  #send(field: Field, ids: number[], value: Photo[Field]) {
    switch (field) {
      case 'rating': return api.setRating(ids, value as number);
      case 'flag': return api.setFlag(ids, value as number);
      case 'label': return api.setLabel(ids, value as Label | null);
      case 'favorite': return api.setFavorite(ids, value as boolean);
    }
  }

  async undo() {
    const change = this.#undo.pop();
    if (!change) return this.toast('Nothing to undo');
    // Put each photo back how it was, in one call per earlier value.
    const groups = new Map<Photo[Field], number[]>();
    for (const [id, v] of change.before) groups.set(v, [...(groups.get(v) ?? []), id]);
    try {
      for (const [value, ids] of groups) {
        this.#patch(ids, { [change.field]: value });
        await this.#send(change.field, ids, value);
      }
      this.#redo.push(change);
      this.toast(`Undid ${describe(change)}`);
    } catch (e) {
      this.toast(String(e), 'error');
      await this.refresh();
    }
  }

  async redo() {
    const change = this.#redo.pop();
    if (!change) return this.toast('Nothing to redo');
    try {
      this.#patch(change.ids, { [change.field]: change.after });
      await this.#send(change.field, change.ids, change.after);
      this.#undo.push(change);
      this.toast(`Redid ${describe(change)}`);
    } catch (e) {
      this.toast(String(e), 'error');
      await this.refresh();
    }
  }

  /** Saves a crop, straightening and brightness (or with `null`, undoes them). */
  async saveEdit(id: number, edit: Edit | null) {
    try {
      const rows = await api.setEdit(id, edit);
      const fresh = new Map(rows.map((r) => [r.id, r]));
      this.photos = this.photos.map((p) => fresh.get(p.id) ?? p);
      this.toast(rows[0]?.edit ? 'Edit saved · the original file is untouched' : 'Back to the original');
      return true;
    } catch (e) {
      this.toast(String(e), 'error');
      return false;
    }
  }

  rate(rating: number, ids = this.targets) {
    return this.#set('rating', ids, rating, rating ? `${'★'.repeat(rating)}${ids.length > 1 ? ` · ${ids.length} photos` : ''}` : 'Rating cleared');
  }

  flag(flag: number, ids = this.targets) {
    return this.#set('flag', ids, flag, flag === 1 ? 'Marked as pick' : flag === -1 ? 'Rejected' : 'Flag cleared');
  }

  label(label: Label | null, ids = this.targets) {
    const current = ids.length === 1 ? this.byId.get(ids[0])?.label : undefined;
    return this.#set('label', ids, current === label ? null : label, null);
  }

  /** Toggles: favourites them unless they all already are. */
  favorite(ids = this.targets) {
    if (!ids.length) return;
    const on = !ids.every((id) => this.byId.get(id)?.favorite);
    return this.#set('favorite', ids, on, on ? 'Added to Favourites' : 'Removed from Favourites');
  }

  // ---- albums ----

  async createAlbum(name: string, ids: number[] = []) {
    try {
      const id = await api.createAlbum(name, ids);
      this.albums = await api.listAlbums();
      this.toast(ids.length ? `Added ${plural(ids.length, 'photo')} to “${name.trim()}”` : `Created “${name.trim()}”`);
      return id;
    } catch (e) {
      this.toast(String(e), 'error');
      return null;
    }
  }

  async addToAlbum(id: number, ids = this.targets) {
    if (!ids.length) return;
    await api.addToAlbum(id, ids);
    this.albums = await api.listAlbums();
    this.toast(`Added ${plural(ids.length, 'photo')} to “${this.albumById.get(id)?.name ?? 'album'}”`);
  }

  async removeFromAlbum(id: number, ids = this.targets) {
    if (!ids.length) return;
    await api.removeFromAlbum(id, ids);
    this.albums = await api.listAlbums();
    this.toast(`Removed ${plural(ids.length, 'photo')} from “${this.albumById.get(id)?.name ?? 'album'}”`);
  }

  async renameAlbum(id: number, name: string) {
    if (!name.trim()) return;
    try {
      await api.renameAlbum(id, name.trim());
      this.albums = await api.listAlbums();
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async deleteAlbum(id: number) {
    const name = this.albumById.get(id)?.name;
    await api.deleteAlbum(id);
    this.albums = await api.listAlbums();
    if (this.collection.type === 'album' && this.collection.id === id) this.setCollection({ type: 'all' });
    this.toast(`Deleted the album “${name}”. The photos are still in your library.`);
  }

  async edit(ids = this.targets) {
    if (!ids.length) return;
    try {
      const app = await api.openInEditor(ids);
      this.toast(`Opening ${ids.length > 1 ? plural(ids.length, 'photo') : ''} in ${app}`.replace('  ', ' '));
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async addSource(path: string) {
    try {
      const s = await api.addSource(path);
      this.sources = await api.listSources();
      this.collection = { type: 'source', id: s.id };
      this.toast(`Added ${s.label}. Indexing…`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async removeSource(id: number) {
    await api.removeSource(id);
    if (this.collection.type === 'source' && this.collection.id === id) this.collection = { type: 'all' };
    await this.refresh();
  }

  async saveSettings(s: Settings) {
    try {
      await api.saveSettings(s);
      this.settings = s;
      this.toast('Settings saved');
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Asks before doing something that can't be undone with Ctrl+Z. */
  /** `cancel` names the other answer; with it the question isn't a warning. */
  ask(title: string, body: string, action: string, cancel?: string): Promise<boolean> {
    this.confirmation?.resolve(false);
    return new Promise((resolve) => (this.confirmation = { title, body, action, cancel, calm: cancel != null, resolve }));
  }

  answer(ok: boolean) {
    this.confirmation?.resolve(ok);
    this.confirmation = null;
  }

  /** Moves photos to the Recycle Bin after asking. RAW twins go too. */
  async deletePhotos(ids = this.targets, what = 'photo') {
    if (!ids.length) return;
    const photos = ids.map((id) => this.byId.get(id)).filter((p) => !!p);
    const twins = photos.some((p) => p.pairId != null) ? ' RAW+JPEG twins go together.' : '';
    // Windows can't recycle from network drives; those go to a trash folder.
    const remote = photos.filter((p) => p.folder.startsWith('\\\\')).length;
    const they = ids.length === 1 ? 'It goes' : 'They go';
    const where =
      remote === 0
        ? `${they} to the Recycle Bin.`
        : remote === photos.length
          ? `${they} to a .fujicloud-trash folder in the library folder, since Windows has no Recycle Bin for network drives. Delete that folder to free up the space.`
          : `${they} to the Recycle Bin, or for network drives, to a .fujicloud-trash folder in the library folder.`;
    if (this.deleting) return this.toast('Still deleting the last ones: a moment');
    const ok = await this.ask(`Delete ${plural(ids.length, what)}?`, where + twins, 'Delete');
    if (!ok) return;
    this.deleting = { n: ids.length, done: 0, total: ids.length, what, where: remote === 0 ? 'the Recycle Bin' : remote === photos.length ? 'the library’s trash folder' : 'the trash' };
    try {
      const r = await api.deletePhotos(ids);
      const gone = new Set(r.ids);
      if (this.trash) this.loadTrash();
      const list = this.viewerList ?? this.visible.map((p) => p.id);
      if (this.viewerId != null && gone.has(this.viewerId)) {
        const at = list.indexOf(this.viewerId);
        const next = list.slice(at + 1).find((id) => !gone.has(id)) ?? list.slice(0, Math.max(at, 0)).findLast((id) => !gone.has(id));
        this.viewerId = next ?? null;
      }
      if (this.viewerList) this.viewerList = this.viewerList.filter((id) => !gone.has(id));
      this.photos = this.photos.filter((p) => !gone.has(p.id));
      this.selection = new Set([...this.selection].filter((id) => !gone.has(id)));
      if (this.focusId != null && gone.has(this.focusId)) this.focusId = null;
      const moved = ids.filter((id) => gone.has(id)).length;
      if (moved) this.toast(`Moved ${plural(moved, what)} to ${r.places.join(' and ') || 'the Recycle Bin'}`);
      if (r.failed.length) {
        this.toast(`${plural(r.failed.length, 'file')} couldn't be deleted: ${r.failed.slice(0, 3).join(', ')}${r.failed.length > 3 ? '…' : ''}`, 'error');
      }
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.deleting = null;
    }
  }

  /** Deletes every rejected photo (one tile per RAW+JPEG pair). */
  deleteRejected() {
    return this.deletePhotos(
      this.photos.filter((p) => p.flag === -1 && !this.folded(p)).map((p) => p.id),
      'rejected photo',
    );
  }

  /** Asks where, then exports copies of photos. */
  async exportPhotos(ids: number[], preset: ExportPreset, location: boolean) {
    const folder = await api.pickFolder(`Export ${plural(ids.length, 'photo')} to`);
    if (!folder) return;
    this.exportDialog = null;
    this.exporting = { done: 0, total: ids.length };
    try {
      const r = await api.exportPhotos(ids, preset, location, folder);
      const show = { label: 'Show folder', run: () => api.openFolder(folder) };
      if (r.files) this.toast(`Exported ${plural(r.files, 'file')}`, 'info', show);
      if (r.failed.length) {
        this.toast(`${plural(r.failed.length, 'photo')} couldn't be exported: ${r.failed.slice(0, 3).join(', ')}${r.failed.length > 3 ? '…' : ''}`, 'error');
      }
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.exporting = null;
    }
  }

  async rebuildThumbnails() {
    try {
      cacheVersion.n = await api.rebuildThumbnails();
      if (this.settings) this.settings = { ...this.settings, cacheVersion: cacheVersion.n };
      this.toast('Rebuilding thumbnails and previews. Photos fill back in as they are done.');
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async nameRecipe(key: string, name: string | null) {
    await api.nameRecipe(key, name);
    this.recipes = await api.listRecipes();
  }

  async setSmartSearch(enabled: boolean) {
    try {
      this.smart = await api.setSmartSearch(enabled);
      if (this.settings) this.settings = { ...this.settings, smartSearch: enabled };
      if (!enabled) this.smartHits = null;
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async setFaces(enabled: boolean) {
    try {
      this.faces = await api.setFaces(enabled);
      if (this.settings) this.settings = { ...this.settings, faces: enabled };
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async setReadText(enabled: boolean) {
    try {
      this.textStatus = await api.setReadText(enabled);
      if (this.settings) this.settings = { ...this.settings, readText: enabled };
      if (!enabled) this.textHits = null;
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async setPets(enabled: boolean) {
    try {
      this.petStatus = await api.setPets(enabled);
      if (this.settings) this.settings = { ...this.settings, pets: enabled };
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Where a person's (or pet's) page goes back to. */
  overviewOf(id: number): Collection {
    return this.personById.get(id)?.kind === 'pet' ? { type: 'pets' } : { type: 'people' };
  }

  /** Names a person or unnamed group; using a name already given merges them. */
  async namePerson(id: number, name: string) {
    if (!name.trim()) return;
    try {
      const now = await api.namePerson(id, name);
      await this.loadPeople();
      if (now !== id && this.collection.type === 'person' && this.collection.id === id) this.setCollection({ type: 'person', id: now });
      this.toast(now !== id ? `Added to ${name.trim()}` : `Named ${name.trim()}`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Says who one face is. */
  async nameFace(faceId: number, name: string) {
    if (!name.trim()) return;
    try {
      await api.nameFace(faceId, name);
      await this.loadPeople();
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** "Not this person" for these photos. */
  async removeFromPerson(id: number, photoIds: number[]) {
    try {
      await api.removeFromPerson(id, photoIds);
      await this.loadPeople();
      const name = this.personById.get(id)?.name ?? 'this person';
      this.toast(`Removed ${plural(photoIds.length, 'photo')} from ${name}`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** "Not this person, it's that one" (or a new name) for these photos. */
  async moveToPerson(from: number, photoIds: number[], to: { id: number } | { name: string }) {
    try {
      const id = await api.moveToPerson(from, photoIds, to);
      await this.loadPeople();
      this.selection = new Set();
      const p = this.personById.get(id);
      this.toast(`Moved ${plural(photoIds.length, 'photo')} to ${p?.name ?? (p?.kind === 'pet' ? 'another pet' : 'someone else')}`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Forgets a person's name; their faces go back to waiting for one. */
  /** One person found as several: makes them one. Keeps a name if any of them
   * has one; asks first when they have different names. */
  async mergePeople(ids: number[], into?: number) {
    const group = ids.map((id) => this.personById.get(id)).filter((p) => !!p);
    if (group.length < 2) return;
    const target =
      group.find((p) => p.id === into) ??
      [...group].sort((a, b) => Number(!!b.name) - Number(!!a.name) || b.photoIds.length - a.photoIds.length)[0];
    const names = [...new Set(group.map((p) => p.name).filter((n) => !!n))];
    const name = target.name ?? names[0] ?? null;
    if (names.length > 1) {
      const ok = await this.ask(
        `Merge ${names.join(' and ')}?`,
        `They become one person, called ${name}, with all of their photos together.`,
        'Merge',
      );
      if (!ok) return;
    }
    try {
      const now = await api.mergePeople(
        group.filter((p) => p !== target).map((p) => p.id),
        target.id,
      );
      await this.loadPeople();
      const c = this.collection;
      if (c.type === 'person' && group.some((p) => p.id === c.id)) this.setCollection({ type: 'person', id: now });
      this.toast(name ? `Merged into ${name}` : `Merged ${group.length} groups`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Back one screen: to where you were before this one. */
  back() {
    if (this.viewerId != null) return;
    for (;;) {
      const to = this.#history.pop();
      if (!to) break;
      // Somewhere that's since gone (an album deleted, a person merged away).
      if ((to.type === 'person' && !this.personById.has(to.id)) || (to.type === 'album' && !this.albumById.has(to.id))) continue;
      this.setCollection(to, true);
      return;
    }
    if (this.collection.type === 'person') this.setCollection(this.overviewOf(this.collection.id), true);
    else if (this.collection.type !== 'all') this.setCollection({ type: 'all' }, true);
  }

  /** Strangers out of the way; their new photos stay hidden too. */
  async hidePeople(ids: number[], hidden = true) {
    if (!ids.length) return;
    try {
      await api.hidePeople(ids, hidden);
      await this.loadPeople();
      const c = this.collection;
      if (hidden && c.type === 'person' && ids.includes(c.id)) this.setCollection(this.overviewOf(c.id));
      const who = ids.length === 1 ? (this.personById.get(ids[0])?.name ?? 'them') : `${ids.length} people`;
      if (hidden) this.toast(`Hid ${who}. New photos of them stay hidden too.`, 'info', { label: 'Undo', run: () => this.hidePeople(ids, false) });
      else this.toast(`${who === 'them' ? 'They' : who} will show again`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** "I don't know them", from one face in a photo. */
  async hideFace(faceId: number) {
    try {
      const id = await api.hideFace(faceId);
      await this.loadPeople();
      this.toast('Hidden. New photos of them stay hidden too.', 'info', { label: 'Undo', run: () => this.hidePeople([id], false) });
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async deletePerson(id: number) {
    try {
      const back = this.overviewOf(id);
      await api.deletePerson(id);
      await this.loadPeople();
      if (this.collection.type === 'person' && this.collection.id === id) this.setCollection(back);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Groups the unnamed faces (or pets) again around the ones you've named. */
  async regroupPeople(kind: Subject) {
    try {
      const loosened = await api.regroupPeople(kind);
      await this.loadPeople();
      const who = kind === 'pet' ? 'pets' : 'people';
      this.toast(
        loosened
          ? `Grouped again. ${plural(loosened, 'photo')} that didn't look like your named ${who} went back to be asked about.`
          : `Grouped again around your named ${who}.`,
      );
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Sends every photo through face (or pet) recognition again, keeping names or forgetting them. */
  /** "Match them for me": pets filed under the named one each is most like, boldly (or carefully again). */
  async matchPets(bold: boolean) {
    try {
      const moved = await api.matchPets(bold);
      if (this.settings) this.settings = { ...this.settings, petsBold: bold };
      await this.loadPeople();
      this.toast(
        bold
          ? moved
            ? `Filed ${plural(moved, 'photo')} under the pets they look most like. Wrong one? "Not this pet" puts it right, and teaches it.`
            : 'Nothing more to match: the rest look like none of your named pets.'
          : `Asking again when unsure.${moved ? ` ${plural(moved, 'photo')} went back to be named.` : ''}`,
        'info',
        bold && moved ? { label: 'Undo', run: () => this.matchPets(false) } : undefined,
      );
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async reidentify(kind: Subject, forgetNames: boolean) {
    const pets = kind === 'pet';
    if (forgetNames) {
      const ok = await this.ask(
        pets ? 'Forget every pet and start over?' : 'Forget everyone and start over?',
        `Every ${pets ? 'pet' : 'person'}, name and correction is forgotten, and all photos are searched for ${pets ? 'pets' : 'faces'} again from scratch. Photos and their files are not touched.`,
        'Start over',
      );
      if (!ok) return;
    }
    try {
      await api.reidentify(kind, forgetNames);
      await this.loadPeople();
      const status = pets ? this.petStatus : this.faces;
      this.toast(
        status?.enabled
          ? `Searching every photo for ${pets ? 'pets' : 'faces'} again${forgetNames ? '' : '. Names stay'}.`
          : `Done. Turn on ${pets ? 'pets' : 'face recognition'} to search the photos again.`,
      );
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** How the library is doing (looked up at start, after scans, and when opened). */
  health = $state.raw<Health | null>(null);
  healthOpen = $state(false);
  /** Things that want a look: shown as a count beside "Library health". */
  healthIssues = $derived.by(() => {
    const h = this.health;
    if (!h) return 0;
    const b = this.backup ?? h.backup;
    return (
      +!!h.databaseProblem +
      +(h.sidecarsOn && h.sidecarsOwed > 0 && !h.offline.length) +
      +(h.held > 0) +
      +(h.offline.length > 0) +
      +(h.unshown > 0) +
      +[h.smart, h.faces, h.pets, h.text].some((a) => a && a.unreadable > 0) +
      +(b.damaged.length + b.unreadable.length > 0) +
      +(!!b.target && !!b.error)
    );
  });

  async loadHealth(deep = false) {
    try {
      this.health = await api.libraryHealth(deep);
    } catch (e) {
      console.warn('library health', e);
    }
  }

  /** What's in the trash (loaded when the Trash is opened, and after deleting). */
  trash = $state.raw<Trash | null>(null);

  async loadTrash() {
    try {
      this.trash = await api.listTrash();
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async restoreTrash(ns: number[]) {
    try {
      const [n, failed] = await api.restoreTrash(ns);
      if (n) this.toast(`${plural(n, 'photo')} put back`);
      if (failed.length) this.toast(`Couldn't put back ${failed.slice(0, 3).join(', ')}${failed.length > 3 ? '…' : ''}`, 'error');
    } catch (e) {
      this.toast(String(e), 'error');
    }
    await this.loadTrash();
  }

  async emptyTrash(ns?: number[]) {
    const n = ns?.length ?? this.trash?.items.length ?? 0;
    if (!n) return;
    const ok = await this.ask(
      ns ? `Delete ${plural(n, 'photo')} for good?` : 'Empty the trash?',
      `${ns ? (n === 1 ? 'It' : 'They') : plural(n, 'photo')} will be deleted from the library's drive${ns ? '' : ', with their RAW files and sidecars'}. This can't be undone.`,
      ns ? 'Delete for good' : 'Empty trash',
    );
    if (!ok) return;
    try {
      const gone = await api.emptyTrash(ns);
      this.toast(`${plural(gone, 'photo')} deleted for good`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
    await this.loadTrash();
  }

  async loadReview() {
    try {
      const { changes, total } = await api.syncReview();
      this.review = changes;
      this.reviewTotal = total;
    } catch (e) {
      console.warn('sync review', e);
    }
  }

  /** Applies the changes in `apply` and rejects those in `reject`. */
  async resolveReview(apply: number[], reject: number[], everything = false, keepEverything = false) {
    if (this.reviewProgress) return;
    this.reviewProgress = { step: keepEverything ? 'checking' : 'applying', done: 0, total: everything || keepEverything ? this.reviewTotal : apply.length + reject.length };
    try {
      const done = await api.resolveSyncReview(apply, reject, everything, keepEverything);
      await this.loadReview();
      if (!this.review.length) this.reviewOpen = false;
      const parts = [
        done.applied && `${plural(done.applied, 'change')} accepted`,
        done.kept && `${done.kept.toLocaleString()} declined`,
        done.restored && `${plural(done.restored, 'photo')} put back`,
      ].filter(Boolean);
      if (parts.length) this.toast(parts.join(' · '));
      if (done.failed.length) {
        this.toast(
          `${done.failed.length === 1 ? done.failed[0] : plural(done.failed.length, 'photo')} couldn't be put back: not in the library folder's trash, so deleted for good on the other PC. Still waiting for a decision.`,
          'error',
        );
      }
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.reviewProgress = null;
    }
  }

  /** Chooses how big a model each analysis uses; a different size analyses photos again. */
  async setModels(choice: ModelChoice) {
    const before = this.models?.level;
    const after = choice === 'auto' ? this.models?.recommended : choice;
    const analysing = this.settings?.smartSearch || this.settings?.faces || this.settings?.pets;
    if (after && after !== before && analysing) {
      const texts = {
        light: [
          'Use the light models?',
          'Smart search switches to a lighter model that analyses photos about three times as fast but finds them from a description less often. Every photo is analysed again in the background. Names you\'ve given stay.',
          'Use light models',
        ],
        standard: [
          'Use the standard models?',
          'Smart search and faces switch to the standard models. Every photo is analysed again in the background. Names you\'ve given stay.',
          'Use standard models',
        ],
        best: [
          'Use the bigger models?',
          'Smart search and faces switch to bigger, more accurate models: about 2 GB to download, and every photo is analysed again in the background. Names you\'ve given stay.',
          'Use bigger models',
        ],
      } as const;
      const [title, body, button] = texts[after];
      const ok = await this.ask(title, body, button);
      if (!ok) return;
    }
    try {
      this.models = await api.setModels(choice);
      if (this.settings) this.settings = { ...this.settings, models: choice };
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async setSmartGpu(enabled: boolean) {
    try {
      this.smart = await api.setSmartGpu(enabled);
      if (this.settings) this.settings = { ...this.settings, smartGpu: enabled };
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  async checkForUpdate() {
    try {
      this.update = await api.checkForUpdate();
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Installs the downloaded update: the app closes and opens again, up to date. */
  async installUpdate() {
    try {
      await api.installUpdate();
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Where each analysis runs changes with what's switched on. */
  async refreshModels() {
    try {
      this.models = await api.getModels();
    } catch {
      // Shown again next time.
    }
  }

  async #searchSmart(query: string) {
    this.smartBusy = true;
    try {
      const hits = await api.searchSmart(query);
      // Ignore results for a query the user has already typed past.
      if (query === this.search.text) this.smartHits = { query, scores: toScores(hits) };
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.smartBusy = false;
    }
  }

  async findSimilar(id: number) {
    try {
      const hits = await api.similarPhotos(id);
      this.similarHits = { id, scores: toScores(hits) };
      this.viewerId = null;
      this.query = '';
      this.setCollection({ type: 'similar', id });
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** The before/after pair for a photo: an edit with its original, or an
   * original with its newest edit. */
  comparisonFor(p: Photo | undefined): { before: number; after: number } | null {
    if (!p) return null;
    if (p.editOf != null && this.byId.has(p.editOf)) return { before: p.editOf, after: p.id };
    const original = p.kind === 'raf' && p.pairId != null ? this.byId.get(p.pairId) : p;
    const edit = this.editsOf.get(p.id)?.[0] ?? (original ? this.editsOf.get(original.id)?.[0] : undefined);
    return edit ? { before: p.id, after: edit.id } : null;
  }

  /** What to compare for a selection: two photos side by side (original or
   * older one first), or one photo against its edit or original. */
  comparisonOf(ids: number[]): { before: number; after: number } | null {
    if (ids.length === 1) return this.comparisonFor(this.byId.get(ids[0]));
    if (ids.length !== 2) return null;
    const [a, b] = ids.map((id) => this.byId.get(id));
    if (!a || !b) return null;
    const rank = (p: Photo) => [p.editOf != null ? 1 : 0, p.takenAt ?? p.mtime, p.mtime];
    const [ra, rb] = [rank(a), rank(b)];
    const aFirst = ra[0] !== rb[0] ? ra[0] < rb[0] : ra[1] !== rb[1] ? ra[1] < rb[1] : ra[2] <= rb[2];
    return aFirst ? { before: a.id, after: b.id } : { before: b.id, after: a.id };
  }

  openCompare(pair: { before: number; after: number } | null) {
    if (pair) this.compare = pair;
  }

  showOnMap(p: Photo) {
    if (p.lat == null || p.lon == null) return;
    this.viewerId = null;
    this.mapFocus = { lat: p.lat, lon: p.lon, zoom: 13 };
    this.setCollection({ type: 'map' });
  }

  chooseGroup(group: GroupKey) {
    this.#groupChosen = true;
    this.group = group;
  }

  /** Where you've been, for going back (Esc, the mouse's back button). */
  #history: Collection[] = [];
  /** Something on the page that Esc lets go of first (faces picked to merge). */
  escHeld = false;

  setCollection(c: Collection, back = false) {
    if (!back && JSON.stringify(c) !== JSON.stringify(this.collection)) {
      this.#history.push(this.collection);
      if (this.#history.length > 60) this.#history.shift();
    }
    this.collection = c;
    this.selection = new Set();
    // The library may have changed since last time: look again.
    if (c.type === 'duplicates') this.findDuplicates();
    if (c.type === 'cleanup') this.findJunk();
  }

  async findDuplicates() {
    if (this.findingDuplicates) return;
    this.findingDuplicates = true;
    this.dupesProgress = null;
    try {
      this.duplicates = await api.findDuplicates();
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.findingDuplicates = false;
      this.dupesProgress = null;
    }
  }

  async findJunk() {
    if (this.findingJunk) return;
    this.findingJunk = true;
    this.junkProgress = null;
    try {
      this.junk = await api.findJunk();
    } catch (e) {
      this.toast(String(e), 'error');
    } finally {
      this.findingJunk = false;
      this.junkProgress = null;
    }
  }

  /** These aren't useless after all: they aren't offered again. */
  async keepJunk(ids: number[]) {
    if (!ids.length) return;
    const kept = new Set(ids);
    try {
      await api.keepJunk(ids);
      this.junk = (this.junk ?? []).filter((j) => !kept.has(j.id));
      this.selection = new Set([...this.selection].filter((id) => !kept.has(id)));
      this.toast(`Keeping ${plural(ids.length, 'photo')}`);
    } catch (e) {
      this.toast(String(e), 'error');
    }
  }

  /** Every photo Clean up is showing. */
  get junkShown(): number[] {
    return this.collection.type === 'cleanup' ? this.visible.map((p) => p.id) : [];
  }

  /** One section per reason a photo looks useless, the surest first. */
  #junkSections(list: Photo[]): Section[] {
    const why = new Map((this.junk ?? []).map((j) => [j.id, j.reason]));
    const kinds: [Junk['reason'], string, string][] = [
      ['black', 'Black', 'Nothing but darkness: the lens cap, a pocket'],
      ['blank', 'Blank', 'One flat tone with nothing in it'],
      ['blown', 'Blown out', 'Mostly burnt-out white'],
      ['blurry', 'Very blurry', 'No sharp edge anywhere in the picture'],
      ['soft', 'Probably blurry', 'Out of focus or shaken, going by the smart search model: look before deleting'],
    ];
    return kinds.flatMap(([reason, title, about]) => {
      const items = list.filter((p) => why.get(p.id) === reason);
      if (!items.length) return [];
      const ids = items.map((p) => p.id);
      return [
        {
          key: `junk-${reason}`,
          title,
          subtitle: `${plural(items.length, 'photo')} · ${about}`,
          items,
          action: { label: ids.length === 1 ? 'Move to trash' : `Move these ${ids.length} to trash`, run: () => this.deletePhotos(ids) },
          second: { label: ids.length === 1 ? 'Keep it' : 'Keep these', run: () => this.keepJunk(ids) },
        },
      ];
    });
  }

  /** Recently Added, by the day each photo arrived in the library. */
  #arrivalSections(list: Photo[]): Section[] {
    const sections: Section[] = [];
    const today = new Date();
    for (const p of list) {
      const d = new Date(p.addedAt * 1000);
      const key = `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
      let section = sections.at(-1);
      if (section?.key !== `arrived-${key}`) {
        const days = Math.round((new Date(today.toDateString()).getTime() - new Date(d.toDateString()).getTime()) / 86_400_000);
        const title = days === 0 ? 'Arrived today' : days === 1 ? 'Arrived yesterday' : `Arrived ${d.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'short' })}`;
        section = { key: `arrived-${key}`, title, subtitle: '', items: [] };
        sections.push(section);
      }
      section.items.push(p);
    }
    for (const s of sections) {
      const last = s.items[0];
      const time = new Date(last.addedAt * 1000).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
      s.subtitle = `${plural(s.items.length, 'photo')} · newest at ${time}`;
    }
    return sections;
  }


  #duplicateSections(list: Photo[]): Section[] {
    const shown = new Set(list.map((p) => p.id));
    return (this.duplicates ?? []).flatMap((g, i) => {
      const items = g.ids.filter((id) => shown.has(id)).map((id) => this.byId.get(id)!);
      if (items.length < 2) return [];
      const extras = items.slice(1).map((p) => p.id);
      const spare = this.#spares(items);
      // Only the keeper and its own twin: nothing here can go on its own.
      if (!spare.length) return [];
      const day = items[0].takenAt ? ` · ${formatDay(items[0].takenAt)}` : '';
      return [
        {
          key: `dupes-${i}`,
          title: g.exact ? 'Identical copies' : 'Copies of the same picture',
          subtitle: `${plural(items.length, 'photo')}${day}`,
          items,
          action: { label: spare.length === 1 ? 'Keep the first, delete the other' : `Keep the first, delete the other ${spare.length}`, run: () => this.deleteExtras(spare), danger: true },
          second: { label: extras.length === 1 ? 'Reject the extra' : `Reject the ${extras.length} extras`, run: () => this.flag(-1, extras) },
        },
      ];
    });
  }

  /**
   * A group's copies but the one marked KEEP, safe to delete: never one that
   * would take the keeper with it (deleting a photo takes its RAW or Live
   * Photo twin too).
   */
  #spares(items: Photo[]): number[] {
    const keeper = items[0];
    const keep = new Set([keeper.id, ...(keeper.pairId != null ? [keeper.pairId] : [])]);
    return items.slice(1).filter((p) => !keep.has(p.id) && (p.pairId == null || !keep.has(p.pairId))).map((p) => p.id);
  }

  /** Every duplicate group's copies but the one marked KEEP. */
  get allSpares(): number[] {
    return this.collection.type === 'duplicates' ? this.sections.flatMap((s) => this.#spares(s.items)) : [];
  }

  /** Deletes duplicates (asked first; to the Recycle Bin), then looks again. */
  async deleteExtras(ids: number[]) {
    if (!ids.length) return;
    await this.deletePhotos(ids, 'duplicate');
    if (this.collection.type === 'duplicates') {
      const gone = new Set(ids.filter((id) => !this.byId.has(id)));
      this.duplicates = (this.duplicates ?? []).map((g) => ({ ...g, ids: g.ids.filter((id) => !gone.has(id)) })).filter((g) => g.ids.length > 1);
    }
  }

  /** Rejects every duplicate but the keeper of each group. */
  rejectExtras() {
    const extras = this.sections.flatMap((s) => s.items.slice(1).map((p) => p.id));
    if (extras.length) this.flag(-1, extras);
  }

  open(id: number, list: number[] | null = null) {
    this.focusId = id;
    this.viewerList = list;
    this.viewerId = id;
  }
}

function describe(c: Change): string {
  const n = c.ids.length > 2 ? ` on ${plural(c.ids.length, 'photo')}` : '';
  switch (c.field) {
    case 'rating': return `rating${n}`;
    case 'flag': return `pick/reject${n}`;
    case 'label': return `colour label${n}`;
    case 'favorite': return `favourite${n}`;
  }
}

function toScores(hits: Hit[]) {
  return new Map(hits.map((h) => [h.id, h.score]));
}

export const store = new Store();
