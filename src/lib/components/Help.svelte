<script lang="ts">
  // A small ⓘ beside a setting: hover it, focus it or tap it for what the
  // setting does, in plain words, with an example.
  import Icon from './Icon.svelte';

  let { text, example }: { text: string; example?: string } = $props();
  let open = $state(false);
  let pinned = $state(false);
  let button = $state<HTMLButtonElement>();
  let at = $state({ x: 0, y: 0, below: true });

  function show() {
    const r = button?.getBoundingClientRect();
    if (!r) return;
    const width = 300;
    const x = Math.min(Math.max(12, r.left + r.width / 2 - width / 2), innerWidth - width - 12);
    // Above when there's no room below.
    const below = r.bottom + 180 < innerHeight;
    at = { x, y: below ? r.bottom + 8 : r.top - 8, below };
    open = true;
  }
  function hide() {
    if (!pinned) open = false;
  }
</script>

<svelte:window
  onkeydowncapture={(e) => {
    // Before anything else hears Esc: it closes this, not the screen behind.
    if (open && e.key === 'Escape') {
      pinned = open = false;
      e.stopImmediatePropagation();
    }
  }}
  onpointerdown={(e) => {
    if (pinned && !button?.contains(e.target as Node)) pinned = open = false;
  }}
/>

<button
  bind:this={button}
  class="help"
  type="button"
  aria-label="What's this?"
  aria-expanded={open}
  onmouseenter={show}
  onmouseleave={hide}
  onfocus={show}
  onblur={() => (pinned = open = false)}
  onclick={(e) => {
    // Inside a label, a click would also flip its switch.
    e.preventDefault();
    e.stopPropagation();
    pinned = !pinned;
    if (pinned) show();
    else open = false;
  }}
>
  <Icon name="info" size={13} />
</button>
{#if open}
  <div class="tip" role="tooltip" class:above={!at.below} style:left="{at.x}px" style:top="{at.y}px">
    <p>{text}</p>
    {#if example}<p class="example"><strong>For example:</strong> {example}</p>{/if}
  </div>
{/if}

<style>
  .help {
    display: inline-grid;
    place-items: center;
    width: 18px;
    height: 18px;
    margin-left: 4px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: none;
    color: var(--text-3);
    vertical-align: -3px;
    cursor: help;
  }
  .help:hover,
  .help:focus-visible,
  .help[aria-expanded='true'] {
    color: var(--accent);
    background: rgba(255, 255, 255, 0.06);
  }
  .tip {
    position: fixed;
    z-index: 200;
    width: 300px;
    padding: 10px 12px;
    border-radius: 10px;
    background: #2a2a2e;
    box-shadow:
      0 10px 30px rgba(0, 0, 0, 0.45),
      0 0 0 1px rgba(255, 255, 255, 0.08);
    color: var(--text);
    font-size: 12.5px;
    font-weight: 400;
    line-height: 1.45;
    text-align: left;
    white-space: normal;
    pointer-events: none;
    animation: pop 120ms ease-out;
  }
  .tip.above {
    transform: translateY(-100%);
  }
  .tip p {
    margin: 0;
  }
  .example {
    margin-top: 6px !important;
    color: var(--text-2);
  }
  .example strong {
    color: var(--text);
    font-weight: 600;
  }
  @keyframes pop {
    from {
      opacity: 0;
    }
  }
</style>
