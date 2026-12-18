// SPDX-License-Identifier: AGPL-3.0-or-later
// Where a search result lands: the setting's own control, scrolled into view and focused, so the
// keyboard is on the field the user looked for and not on the link they used to get there.

const FIELD =
  "input:not([type=hidden]):not(:disabled), select:not(:disabled), textarea:not(:disabled), button:not(:disabled), a[href], [tabindex]:not([tabindex='-1'])";

// A row with no control (a figure, a heading) takes focus through a tabindex of its own.
const TAKES_FOCUS = "[tabindex]";

/** The control an element id names: the element itself when it can take focus, else the first inside it. */
export function controlOf(id: string): HTMLElement | null {
  const el = document.getElementById(id);
  if (el === null) return null;
  if (el.matches(FIELD)) return el;
  return (
    el.querySelector<HTMLElement>(FIELD) ??
    (el.matches(TAKES_FOCUS) ? el : el.querySelector<HTMLElement>(TAKES_FOCUS))
  );
}

/**
 * Focuses the control of the setting with this element id once it is on the page (a page renders
 * after its settings load), trying on each animation frame from the next one up to `frames` times. Returns a function
 * that stops the wait.
 */
export function focusSetting(id: string, frames = 120): () => void {
  let left = frames;
  let handle = 0;
  const attempt = () => {
    const control = controlOf(id);
    if (control !== null) {
      // A control inside a closed disclosure cannot take focus until it is open.
      const closed = control.closest("details");
      if (closed !== null) closed.open = true;
      control.focus();
      control.scrollIntoView({ block: "center" });
      return;
    }
    left -= 1;
    if (left > 0) handle = requestAnimationFrame(attempt);
  };
  // Not at once: after a link to a hash on the page SvelteKit moves focus to the page, which would
  // undo this; the next frame comes after that.
  handle = requestAnimationFrame(attempt);
  return () => cancelAnimationFrame(handle);
}
