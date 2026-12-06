<script lang="ts">
  // A small ⓘ beside a setting: hover it, focus it or tap it for what the
  // setting does, in plain words, with an example.
  import Icon from './Icon.svelte';

  let { text, example, quiet = false }: { text: string; example?: string; quiet?: boolean } = $props();
  let open = $state(false);
  let pinned = $state(false);
  let button = $state<HTMLElement>();
  let at = $state({ x: 0, y: 0, below: true });

  function show() {
    const r = button?.getBoundingClientRect();
    if (!r) return;
    const width = Math.min(300, innerWidth - 24);
    // Centred on the ⓘ, kept inside the window.
    const x = Math.min(Math.max(12, r.left + r.width / 2 - width / 2), innerWidth - width - 12);
    // Above when there's no room below.
    const below = r.bottom + 180 < innerHeight;
    at = { x, y: below ? r.bottom + 8 : r.top - 8, below };
    open = true;
  }

  /** Shown at the top of the page, so a dialog it sits in (moved by a
   *  transform, or cutting off what overflows it) can't push it aside. */
  function portal(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy: () => node.remove() };
  }
  function toggle(e: Event) {
    // Inside a label or a button, a click would also do what that does.
    e.preventDefault();
    e.stopPropagation();
    pinned = !pinned;
    if (pinned) show();
    else open = false;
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

<!-- A span acting as a button, so it can sit inside a button or a label. -->
<span
  bind:this={button}
  class="help"
  class:quiet
  role="button"
  tabindex="0"
  aria-label="What's this?"
  aria-expanded={open}
  onmouseenter={show}
  onmouseleave={hide}
  onfocus={show}
  onblur={() => (pinned = open = false)}
  onclick={toggle}
  onkeydown={(e) => {
    if (e.key === 'Enter' || e.key === ' ') toggle(e);
  }}
>
  <Icon name="info" size={13} />
</span>
{#if open}
  <div class="tip" use:portal role="tooltip" class:above={!at.below} style:left="{at.x}px" style:top="{at.y}px">
    <p>{text}</p>
    {#if example}<p class="example"><strong>For example:</strong> {example}</p>{/if}
  </div>
{/if}

<style>
  .help {
    flex: none;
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
  /* In a list, only while the row is pointed at. */
  .help.quiet {
    opacity: 0;
  }
  :global(:hover) > .help.quiet,
  .help.quiet:focus-visible,
  .help.quiet[aria-expanded='true'] {
    opacity: 1;
  }
  .tip {
    position: fixed;
    z-index: 200;
    width: min(300px, calc(100vw - 24px));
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
