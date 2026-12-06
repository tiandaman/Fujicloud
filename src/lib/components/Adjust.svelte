<script lang="ts">
  // Crop, straighten and brightness for one photo. Nothing is done to the
  // file: the edit is kept in the library and its sidecar, and pictures are
  // made from the original with it.
  import { untrack } from 'svelte';
  import { api } from '../api';
  import { store } from '../store.svelte';
  import Icon from './Icon.svelte';
  import { windowDrag } from '../window';
  import type { Edit, Photo } from '../types';

  let { photo, onclose }: { photo: Photo; onclose: () => void } = $props();

  const PANEL = 132;
  const TOP = 56;
  const MARGIN = 36;

  /** A crop: its middle (from the picture's middle) and size, in the straightened view, in picture pixels. */
  interface Box {
    x: number;
    y: number;
    w: number;
    h: number;
  }

  let vw = $state(innerWidth);
  let vh = $state(innerHeight);
  /** The picture's own size (the preview's pixels). */
  let W = $state(0);
  let H = $state(0);
  // The edit as it stands when opened, kept to read back from once the picture's size is known.
  const start: Edit | null = untrack(() => (photo.edit ? { ...photo.edit } : null));
  let angle = $state(start?.crop ? start.angle : 0);
  let exposure = $state(start?.exposure ?? 0);
  let box = $state<Box>({ x: 0, y: 0, w: 0, h: 0 });
  /** The crop as last set by hand, before straightening shrank it to fit. */
  let wanted: Box = { x: 0, y: 0, w: 0, h: 0 };
  /** Width over height the crop keeps to, if any. */
  let ratio = $state<number | null>(null);
  let ratioName = $state('Free');
  let dragging = $state<string | null>(null);
  let saving = $state(false);

  const rad = $derived((angle * Math.PI) / 180);

  /** Where a point of the straightened view (from the middle) is on the picture. */
  function toPicture(qx: number, qy: number, a = rad) {
    const c = Math.cos(a);
    const s = Math.sin(a);
    return [W / 2 + qx * c + qy * s, H / 2 - qx * s + qy * c];
  }

  function fits(b: Box, a = rad) {
    const e = 0.5;
    for (const [sx, sy] of [[-1, -1], [1, -1], [1, 1], [-1, 1]]) {
      const [px, py] = toPicture(b.x + (sx * b.w) / 2, b.y + (sy * b.h) / 2, a);
      if (px < -e || py < -e || px > W + e || py > H + e) return false;
    }
    return true;
  }

  const lerp = (a: Box, b: Box, t: number): Box => ({
    x: a.x + (b.x - a.x) * t,
    y: a.y + (b.y - a.y) * t,
    w: a.w + (b.w - a.w) * t,
    h: a.h + (b.h - a.h) * t,
  });

  /** As far from `from` (which fits) towards `to` as still fits. */
  function limit(from: Box, to: Box) {
    if (fits(to)) return to;
    let lo = 0;
    let hi = 1;
    for (let i = 0; i < 24; i++) {
      const mid = (lo + hi) / 2;
      if (fits(lerp(from, to, mid))) lo = mid;
      else hi = mid;
    }
    return lerp(from, to, lo);
  }

  /** `b` made smaller about its middle (and moved in, if need be) until it fits. */
  function shrink(b: Box): Box {
    if (fits(b)) return b;
    const [px, py] = toPicture(b.x, b.y);
    const centre = px >= 0 && py >= 0 && px <= W && py <= H ? b : { ...b, x: 0, y: 0 };
    const tiny = { ...centre, w: 0.001, h: 0.001 };
    return limit(tiny, centre);
  }

  /** The largest crop of `r` (or the picture's own shape) about the middle. */
  function largest(r: number | null): Box {
    const shape = r ?? W / H;
    const w = Math.max(W, H) * 2;
    return shrink({ x: 0, y: 0, w, h: w / shape });
  }

  function fromEdit(e: Edit | null): Box {
    if (!e?.crop) return { x: 0, y: 0, w: W, h: H };
    const [l, t, r, b] = e.crop;
    const a = (e.angle * Math.PI) / 180;
    const c = Math.cos(a);
    const s = Math.sin(a);
    const dx = (r - l) * W;
    const dy = (b - t) * H;
    const cx = ((l + r) / 2) * W - W / 2;
    const cy = ((t + b) / 2) * H - H / 2;
    return { x: cx * c - cy * s, y: cx * s + cy * c, w: dx * c - dy * s, h: dx * s + dy * c };
  }

  function toEdit(): Edit | null {
    const [l, t] = toPicture(box.x - box.w / 2, box.y - box.h / 2);
    const [r, b] = toPicture(box.x + box.w / 2, box.y + box.h / 2);
    const whole = Math.abs(angle) < 0.01 && box.w >= W - 1 && box.h >= H - 1;
    const crop: Edit['crop'] = whole ? null : [l / W, t / H, r / W, b / H];
    if (!crop && Math.abs(exposure) < 0.005) return null;
    return { crop, angle: crop ? angle : 0, exposure };
  }

  function loaded(e: Event) {
    const img = e.currentTarget as HTMLImageElement;
    W = img.naturalWidth;
    H = img.naturalHeight;
    box = wanted = shrink(fromEdit(start));
  }

  // ---- how it's laid out ----------------------------------------------------------

  const areaW = $derived(vw);
  const areaH = $derived(vh - PANEL - TOP);
  const k = $derived.by(() => {
    if (!W) return 1;
    const c = Math.abs(Math.cos(rad));
    const s = Math.abs(Math.sin(rad));
    return Math.min((areaW - MARGIN * 2) / (W * c + H * s), (areaH - MARGIN * 2) / (W * s + H * c));
  });
  const cx = $derived(areaW / 2);
  const cy = $derived(TOP + areaH / 2);
  const brightness = $derived(Math.pow(2, exposure / 2.2));

  // ---- by hand ------------------------------------------------------------------

  let from: { mode: string; x: number; y: number; box: Box } | null = null;

  function grab(mode: string) {
    return (e: PointerEvent) => {
      e.preventDefault();
      e.stopPropagation();
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
      from = { mode, x: e.clientX, y: e.clientY, box: { ...box } };
      dragging = mode;
    };
  }

  function move(e: PointerEvent) {
    if (!from) return;
    const dx = (e.clientX - from.x) / k;
    const dy = (e.clientY - from.y) / k;
    const b = from.box;
    if (from.mode === 'move') {
      box = limit(b, { ...b, x: b.x + dx, y: b.y + dy });
      return;
    }
    const min = Math.min(W, H) * 0.05;
    const m = from.mode;
    let l = b.x - b.w / 2;
    let r = b.x + b.w / 2;
    let t = b.y - b.h / 2;
    let bottom = b.y + b.h / 2;
    if (m.includes('l')) l = Math.min(l + dx, r - min);
    if (m.includes('r')) r = Math.max(r + dx, l + min);
    if (m.includes('t')) t = Math.min(t + dy, bottom - min);
    if (m.includes('b')) bottom = Math.max(bottom + dy, t + min);
    if (ratio) {
      const sideways = m.includes('l') || m.includes('r');
      const upDown = m.includes('t') || m.includes('b');
      if (sideways) {
        const h = (r - l) / ratio;
        if (m.includes('t')) t = bottom - h;
        else if (m.includes('b')) bottom = t + h;
        else {
          t = b.y - h / 2;
          bottom = b.y + h / 2;
        }
      } else if (upDown) {
        const w = (bottom - t) * ratio;
        l = b.x - w / 2;
        r = b.x + w / 2;
      }
    }
    box = limit(b, { x: (l + r) / 2, y: (t + bottom) / 2, w: r - l, h: bottom - t });
  }

  function release() {
    if (!from) return;
    from = null;
    dragging = null;
    wanted = { ...box };
  }

  function straighten(value: number) {
    angle = Math.max(-45, Math.min(45, value));
    box = shrink(wanted);
  }

  function pick(name: string, r: number | null) {
    ratioName = name;
    ratio = r;
    if (r) box = wanted = largest(r);
  }

  /** Portrait for landscape, and back. */
  function turnRatio() {
    if (!ratio || ratio === 1) return;
    ratio = 1 / ratio;
    box = wanted = largest(ratio);
  }

  function reset() {
    angle = 0;
    exposure = 0;
    ratio = null;
    ratioName = 'Free';
    box = wanted = { x: 0, y: 0, w: W, h: H };
  }

  async function save() {
    if (saving || !W) return;
    saving = true;
    const edit = toEdit();
    const same = JSON.stringify(edit) === JSON.stringify(start);
    if (same || (await store.saveEdit(photo.id, edit))) onclose();
    saving = false;
  }

  function onKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).closest('input[type="number"], textarea')) return;
    if (e.key === 'Escape') onclose();
    else if (e.key === 'Enter') save();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  const ratios: [string, number | null][] = [
    ['Free', null],
    ['Original', null],
    ['Square', 1],
    ['4:5', 4 / 5],
    ['3:2', 3 / 2],
    ['16:9', 16 / 9],
  ];

  const sign = (v: number, digits: number) => `${v > 0 ? '+' : v < 0 ? '−' : ''}${Math.abs(v).toFixed(digits)}`;
</script>

<svelte:window bind:innerWidth={vw} bind:innerHeight={vh} onkeydown={onKey} />

<div class="adjust" role="dialog" aria-modal="true" aria-label="Crop and adjust">
  <header class="top" use:windowDrag>
    <button class="btn ghost" onclick={onclose}>Cancel</button>
    <div class="title">
      <strong>Crop &amp; adjust</strong>
      <span class="muted truncate">{photo.name} · the original file is never changed</span>
    </div>
    <div class="right">
      <button class="btn ghost" onclick={reset} disabled={!W}>Reset</button>
      <button class="btn primary" onclick={save} disabled={!W || saving}>{saving ? 'Saving…' : 'Done'}</button>
    </div>
  </header>

  <div class="area" role="presentation" onpointermove={move} onpointerup={release} onpointercancel={release}>
    <img
      class="picture"
      class:ready={W > 0}
      src={api.plainUrl(photo)}
      alt={photo.name}
      draggable="false"
      onload={loaded}
      style:left="{cx - (W * k) / 2}px"
      style:top="{cy - (H * k) / 2}px"
      style:width="{W * k}px"
      style:height="{H * k}px"
      style:transform="rotate({angle}deg)"
      style:filter="brightness({brightness})"
    />
    {#if W}
      <div
        class="crop"
        class:active={dragging != null}
        style:left="{cx + (box.x - box.w / 2) * k}px"
        style:top="{cy + (box.y - box.h / 2) * k}px"
        style:width="{box.w * k}px"
        style:height="{box.h * k}px"
        role="slider"
        aria-label="Crop"
        aria-valuenow={Math.round((box.w / W) * 100)}
        tabindex="-1"
        onpointerdown={grab('move')}
      >
        <div class="thirds" class:fine={dragging === 'level'}></div>
        {#each ['tl', 'tr', 'bl', 'br'] as c (c)}
          <span class="corner {c}" role="presentation" onpointerdown={grab(c)}></span>
        {/each}
        {#each ['t', 'b', 'l', 'r'] as s (s)}
          <span class="edge {s}" role="presentation" onpointerdown={grab(s)}></span>
        {/each}
      </div>
    {:else}
      <div class="wait muted">Opening…</div>
    {/if}
  </div>

  <footer class="panel">
    <div class="ratios" role="radiogroup" aria-label="Shape">
      {#each ratios as [name, r] (name)}
        <button
          class="chip"
          class:on={ratioName === name}
          role="radio"
          aria-checked={ratioName === name}
          onclick={() => pick(name, name === 'Original' ? W / H : r)}
        >
          {name}
        </button>
      {/each}
      <button class="chip turn" title="Portrait or landscape" disabled={!ratio || ratio === 1} onclick={turnRatio}>
        <Icon name="sync" size={13} />
      </button>
    </div>
    <label class="slider">
      <span class="name"><Icon name="level" size={15} /> Straighten</span>
      <input
        type="range"
        min="-45"
        max="45"
        step="0.1"
        value={angle}
        oninput={(e) => straighten(+(e.currentTarget as HTMLInputElement).value)}
        onpointerdown={() => (dragging = 'level')}
        onpointerup={() => (dragging = null)}
        ondblclick={() => straighten(0)}
      />
      <span class="value tabular">{sign(angle, 1)}°</span>
    </label>
    <label class="slider">
      <span class="name"><Icon name="sun" size={15} /> Brightness</span>
      <input
        type="range"
        min="-3"
        max="3"
        step="0.05"
        bind:value={exposure}
        ondblclick={() => (exposure = 0)}
      />
      <span class="value tabular">{sign(exposure, 2)}</span>
    </label>
  </footer>
</div>

<style>
  .adjust {
    position: fixed;
    inset: 0;
    z-index: 70;
    background: #0b0b0c;
    user-select: none;
  }
  .top {
    position: absolute;
    inset: 0 0 auto 0;
    height: 56px;
    display: grid;
    grid-template-columns: 1fr minmax(0, auto) 1fr;
    align-items: center;
    gap: 16px;
    padding: 0 calc(var(--controls-w) + 6px) 0 14px;
    z-index: 2;
  }
  .title {
    display: flex;
    flex-direction: column;
    align-items: center;
    min-width: 0;
    line-height: 1.25;
  }
  .title .muted {
    font-size: 12px;
    max-width: 52vw;
  }
  .right {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .btn.ghost {
    background: transparent;
    box-shadow: none;
    color: var(--text-2);
  }
  .btn.ghost:hover {
    background: var(--hover);
    color: var(--text);
  }
  .area {
    position: absolute;
    inset: 0;
    overflow: hidden;
    touch-action: none;
  }
  .picture {
    position: absolute;
    opacity: 0;
    transition: opacity 160ms;
  }
  .picture.ready {
    opacity: 1;
  }
  .wait {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
  }
  .crop {
    position: absolute;
    cursor: move;
    box-shadow:
      0 0 0 1px rgba(255, 255, 255, 0.9),
      0 0 0 9999px rgba(11, 11, 12, 0.62);
  }
  .thirds {
    position: absolute;
    inset: 0;
    opacity: 0.35;
    transition: opacity 160ms;
    background:
      linear-gradient(to right, transparent calc(33.33% - 0.5px), rgba(255, 255, 255, 0.7) calc(33.33% - 0.5px), rgba(255, 255, 255, 0.7) calc(33.33% + 0.5px), transparent calc(33.33% + 0.5px), transparent calc(66.66% - 0.5px), rgba(255, 255, 255, 0.7) calc(66.66% - 0.5px), rgba(255, 255, 255, 0.7) calc(66.66% + 0.5px), transparent calc(66.66% + 0.5px)),
      linear-gradient(to bottom, transparent calc(33.33% - 0.5px), rgba(255, 255, 255, 0.7) calc(33.33% - 0.5px), rgba(255, 255, 255, 0.7) calc(33.33% + 0.5px), transparent calc(33.33% + 0.5px), transparent calc(66.66% - 0.5px), rgba(255, 255, 255, 0.7) calc(66.66% - 0.5px), rgba(255, 255, 255, 0.7) calc(66.66% + 0.5px), transparent calc(66.66% + 0.5px));
  }
  .crop.active .thirds {
    opacity: 0.9;
  }
  .thirds.fine {
    background-image:
      repeating-linear-gradient(to right, transparent 0 calc(12.5% - 0.5px), rgba(255, 255, 255, 0.55) calc(12.5% - 0.5px) 12.5%),
      repeating-linear-gradient(to bottom, transparent 0 calc(12.5% - 0.5px), rgba(255, 255, 255, 0.55) calc(12.5% - 0.5px) 12.5%);
  }
  .corner {
    position: absolute;
    width: 22px;
    height: 22px;
    border: 0 solid white;
  }
  .corner.tl {
    left: -3px;
    top: -3px;
    border-width: 3px 0 0 3px;
    cursor: nwse-resize;
  }
  .corner.tr {
    right: -3px;
    top: -3px;
    border-width: 3px 3px 0 0;
    cursor: nesw-resize;
  }
  .corner.bl {
    left: -3px;
    bottom: -3px;
    border-width: 0 0 3px 3px;
    cursor: nesw-resize;
  }
  .corner.br {
    right: -3px;
    bottom: -3px;
    border-width: 0 3px 3px 0;
    cursor: nwse-resize;
  }
  .edge {
    position: absolute;
  }
  .edge.t,
  .edge.b {
    left: 22px;
    right: 22px;
    height: 14px;
    cursor: ns-resize;
  }
  .edge.t {
    top: -7px;
  }
  .edge.b {
    bottom: -7px;
  }
  .edge.l,
  .edge.r {
    top: 22px;
    bottom: 22px;
    width: 14px;
    cursor: ew-resize;
  }
  .edge.l {
    left: -7px;
  }
  .edge.r {
    right: -7px;
  }
  .edge::after {
    content: '';
    position: absolute;
    background: white;
    border-radius: 2px;
  }
  .edge.t::after,
  .edge.b::after {
    left: calc(50% - 12px);
    width: 24px;
    height: 3px;
    top: 4px;
  }
  .edge.l::after,
  .edge.r::after {
    top: calc(50% - 12px);
    height: 24px;
    width: 3px;
    left: 4px;
  }
  .panel {
    position: absolute;
    inset: auto 0 0 0;
    height: 132px;
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    grid-template-rows: auto auto;
    gap: 12px 32px;
    align-content: center;
    padding: 0 max(28px, calc(50vw - 420px));
    background: linear-gradient(to top, rgba(11, 11, 12, 0.96), rgba(11, 11, 12, 0.82));
    border-top: 0.5px solid var(--sep);
  }
  .ratios {
    grid-column: 1 / -1;
    display: flex;
    justify-content: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .chip {
    height: 28px;
    padding: 0 12px;
    border-radius: 14px;
    color: var(--text-2);
    background: var(--bg-input);
    font-size: 12.5px;
    font-weight: 500;
  }
  .chip:hover:not(:disabled) {
    color: var(--text);
    background: var(--active);
  }
  .chip.on {
    color: white;
    background: var(--accent);
  }
  .chip.turn {
    display: inline-grid;
    place-items: center;
    width: 28px;
    padding: 0;
  }
  .chip:disabled {
    opacity: 0.35;
  }
  .slider {
    display: grid;
    grid-template-columns: auto 1fr 52px;
    align-items: center;
    gap: 12px;
    font-size: 13px;
  }
  .slider .name {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    color: var(--text-2);
    width: 104px;
  }
  .slider .value {
    text-align: right;
    color: var(--text);
  }
  .slider input {
    width: 100%;
    accent-color: var(--accent);
  }
  @media (max-width: 720px) {
    .panel {
      grid-template-columns: 1fr;
      height: auto;
      padding: 12px 16px;
    }
  }
</style>
