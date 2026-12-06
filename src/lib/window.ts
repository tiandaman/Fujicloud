// The window has no Windows title bar: the app's own top bars move it, and
// WindowControls draws minimise, maximise and close.
import { api } from './api';

type Win = import('@tauri-apps/api/window').Window;
let win: Promise<Win> | null = null;

/** The app's window (none in the browser preview). */
export function appWindow(): Promise<Win> | null {
  if (!api.native) return null;
  win ??= import('@tauri-apps/api/window').then((m) => m.getCurrentWindow());
  return win;
}

const CONTROLS = 'button, a, input, select, textarea, label, [role="slider"], [role="button"], [role="option"], [contenteditable], .no-drag';

/** Dragging an empty part of `node` moves the window; double-clicking it maximises or restores. */
export function windowDrag(node: HTMLElement) {
  const w = appWindow();
  let ready: Win | null = null;
  w?.then((x) => (ready = x));
  const down = (e: MouseEvent) => {
    if (e.button !== 0 || !ready || (e.target as HTMLElement).closest(CONTROLS)) return;
    e.preventDefault();
    if (e.detail === 2) ready.toggleMaximize();
    else ready.startDragging();
  };
  node.addEventListener('mousedown', down);
  return { destroy: () => node.removeEventListener('mousedown', down) };
}
