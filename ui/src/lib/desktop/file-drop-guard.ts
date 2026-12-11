// SPDX-License-Identifier: AGPL-3.0-or-later
// A file dropped on the page outside a drop zone must not turn the window into that file (the
// webview's default is to open it), and must not do nothing either: it says where files go.

/** The notice a refused drop shows. */
export const FILE_DROP_NOTICE =
  "Puddle does not take dropped files here. Drop them in the editor's explorer, or use Paste on the workspace page.";

/** An element a file may be dropped on is marked with this attribute; the guard leaves it alone. */
export const FILE_DROP_ZONE = "data-file-drop-zone";

function carriesFiles(event: DragEvent): boolean {
  return Array.from(event.dataTransfer?.types ?? []).includes("Files");
}

function inZone(event: DragEvent): boolean {
  return (
    event.target instanceof Element &&
    event.target.closest(`[${FILE_DROP_ZONE}]`) !== null
  );
}

/** Guards `target` against file drops; returns the function that removes the guard. */
export function guardFileDrops(
  target: Window,
  notify: (message: string) => void,
): () => void {
  const over = (event: DragEvent) => {
    if (carriesFiles(event) && !inZone(event)) event.preventDefault();
  };
  const drop = (event: DragEvent) => {
    if (!carriesFiles(event) || inZone(event)) return;
    event.preventDefault();
    notify(FILE_DROP_NOTICE);
  };
  target.addEventListener("dragover", over);
  target.addEventListener("drop", drop);
  return () => {
    target.removeEventListener("dragover", over);
    target.removeEventListener("drop", drop);
  };
}
