// SPDX-License-Identifier: AGPL-3.0-or-later
// The click guard: a decision on a row counts only when the row has been drawn, and has stayed
// at the same place on the page, for the last SETTLE_MS. A guest chooses when a request arrives, so
// the list can move at the moment a person clicks; a click that lands on a row the person never read
// must not decide it. Scrolling moves a row on screen but not on the page, so it does not count.

/** How long a row must sit still before a click on it counts. */
export const SETTLE_MS = 500;

/**
 * The tests of everything else click a row the moment it is drawn, so their setup sets this global to
 * 0; the guard's own tests leave it at the real value. The page never sets it.
 */
const waitMs = (): number =>
  (globalThis as { __PUDDLE_SETTLE_MS__?: number }).__PUDDLE_SETTLE_MS__ ??
  SETTLE_MS;

interface Tracked {
  x: number;
  y: number;
  /** When the row was drawn or last moved, as `performance.now()` (monotonic: a wall-clock step must not move it; a test fakes it with the timers). */
  since: number;
  onRefuse: () => void;
}

const tracked = new Map<HTMLElement, Tracked>();
let mutations: MutationObserver | undefined;
let resizes: ResizeObserver | undefined;

/** Where the element sits on the page, not on the screen: scrolling leaves it unchanged. */
function place(el: HTMLElement): { x: number; y: number } {
  const box = el.getBoundingClientRect();
  return { x: box.left + window.scrollX, y: box.top + window.scrollY };
}

/** Re-measures one row; a row that moved starts its wait again. Returns whether it moved. */
function measure(el: HTMLElement, entry: Tracked): boolean {
  const at = place(el);
  if (Math.abs(at.x - entry.x) < 0.5 && Math.abs(at.y - entry.y) < 0.5)
    return false;
  entry.x = at.x;
  entry.y = at.y;
  entry.since = performance.now();
  return true;
}

function measureAll(): void {
  for (const [el, entry] of tracked) measure(el, entry);
}

function start(): void {
  if (mutations) return;
  // Both observers run before the next input event is handled, so a change of the page is seen
  // before the click that follows it. `check` measures again itself for a change they do not see
  // (a font that loads late moves a row without a mutation or a resize of the row).
  mutations = new MutationObserver(measureAll);
  mutations.observe(document.body, {
    childList: true,
    subtree: true,
    characterData: true,
    attributes: true,
  });
  resizes = new ResizeObserver(measureAll);
  resizes.observe(document.body);
  window.addEventListener("resize", measureAll);
}

function stop(): void {
  mutations?.disconnect();
  resizes?.disconnect();
  mutations = undefined;
  resizes = undefined;
  window.removeEventListener("resize", measureAll);
}

/**
 * Svelte action for the element of one row (or SSH question): it starts the wait when the row is
 * drawn. `onRefuse` runs when `settled` turns a click on it away.
 */
export function guarded(
  el: HTMLElement,
  options: { onRefuse: () => void },
): { update: (next: { onRefuse: () => void }) => void; destroy: () => void } {
  const at = place(el);
  tracked.set(el, {
    ...at,
    since: performance.now(),
    onRefuse: options.onRefuse,
  });
  start();
  resizes?.observe(el);
  return {
    update(next) {
      const entry = tracked.get(el);
      if (entry) entry.onRefuse = next.onRefuse;
    },
    destroy() {
      tracked.delete(el);
      resizes?.unobserve(el);
      if (tracked.size === 0) stop();
    },
  };
}

/**
 * Whether a click or key on the row counts now. A refusal changes nothing but calls the row's
 * `onRefuse`, which says so. An element that was never guarded counts (nothing to compare with).
 */
export function settled(el: HTMLElement | null | undefined): boolean {
  const entry = el ? tracked.get(el) : undefined;
  if (!el || !entry) return true;
  measure(el, entry);
  if (performance.now() - entry.since >= waitMs()) return true;
  entry.onRefuse();
  return false;
}
