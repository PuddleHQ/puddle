// SPDX-License-Identifier: AGPL-3.0-or-later
// Where a search result lands: the setting's own control, scrolled into view and focused, so the
// keyboard is on the field the user looked for and not on the link they used to get there.

const FIELD =
  "input:not([type=hidden]), select, textarea, button, a[href], [tabindex]:not([tabindex='-1'])";

/** The control an element id names: the element itself when it can take focus, else the first inside it. */
export function controlOf(id: string): HTMLElement | null {
  const el = document.getElementById(id);
  if (el === null) return null;
  return el.matches(FIELD) ? el : el.querySelector<HTMLElement>(FIELD);
}

/**
 * Focuses the control of the setting with this element id once it is on the page (a page renders
 * after its settings load), trying on each animation frame up to `frames` times. Returns a function
 * that stops the wait.
 */
export function focusSetting(id: string, frames = 120): () => void {
  let left = frames;
  let handle = 0;
  const attempt = () => {
    const control = controlOf(id);
    if (control !== null) {
      control.focus();
      control.scrollIntoView({ block: "center" });
      return;
    }
    left -= 1;
    if (left > 0) handle = requestAnimationFrame(attempt);
  };
  attempt();
  return () => cancelAnimationFrame(handle);
}
