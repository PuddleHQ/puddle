// SPDX-License-Identifier: AGPL-3.0-or-later
// The emulator: xterm.js behind the small `Screen` the session talks to. It lives as long as its
// sub-tab, so leaving the Terminal tab keeps the scrollback; a view mounts it into the page
// and takes it out again. The only clipboard add-on is write-only: an OSC 52 request to set the
// clipboard is honoured up to a size cap and announced, a request to read it is answered with
// nothing. No file or image add-on is loaded, so an image protocol does nothing.
import {
  ClipboardAddon,
  type IClipboardProvider,
} from "@xterm/addon-clipboard";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal, type IDisposable } from "@xterm/xterm";
import type { PortEntry } from "#lib/workspaces/ports.ts";
import { terminalFontSize } from "./font-size.svelte.ts";
import { keyAction, type KeyAction } from "./keys.ts";
import { hoverText, judgeLink } from "./links.ts";
import { readLook } from "./theme.ts";
import type { Size } from "./wire.ts";

/** What the session needs of an emulator. */
export interface Screen {
  /** Draws `bytes`, then calls `done` (the page acknowledges once they are drawn). */
  write(bytes: Uint8Array, done: () => void): void;
  /** A separator line, for a restart in the same sub-tab. */
  separator(): void;
  /** Stops reading keys: the terminal ended. */
  disable(): void;
  enable(): void;
  size(): Size;
  /** What the user typed, as the bytes to send; `onBinary` is mouse reports beyond 127. */
  onInput(listener: (text: string) => void): void;
  onBinary(listener: (bytes: Uint8Array) => void): void;
  onResize(listener: (size: Size) => void): void;
  onTitle(listener: (title: string) => void): void;
  onBell(listener: () => void): void;
  dispose(): void;
  /** The page shows what a hovered link goes to; `null` when the pointer leaves it. */
  onHover: (text: string | null) => void;
  /** F6: focus goes out of the terminal. */
  onLeave: () => void;
  /** Ctrl+Shift+F: the page opens its find bar. */
  onFind: () => void;
  /** Looks for `query` in the scrollback (any case) and selects the match; `incremental` keeps the current match while the query grows. `false` when there is none. */
  find(
    query: string,
    direction: "next" | "previous",
    incremental?: boolean,
  ): boolean;
  /** Drops the match highlights; the selection stays. */
  clearFind(): void;
  /** The match count changed: `index` of the current match (-1 when none), `count` of all. */
  onFindResults: (index: number, count: number) => void;
  /** Sets the text size in pixels and refits. */
  setFontSize(px: number): void;
  /** Puts the emulator in `host` (once; later calls move it) and fits it. */
  mount(host: HTMLElement): void;
  /** Takes the emulator out of the page, keeping its contents. */
  unmount(): void;
  fit(): void;
  /** Applies the UI's colours and font as the tokens resolve under `host` now. */
  applyLook(host: HTMLElement): void;
  setScreenReaderMode(on: boolean): void;
  label(text: string): void;
  focus(): void;
  /** Copies the selection as plain text; `false` with nothing selected. */
  copy(): boolean;
  /** Types the clipboard's text into the shell, as a paste does; reads it only on this user action. */
  paste(): Promise<void>;
  selectAll(): void;
  clear(): void;
  hasSelection(): boolean;
  /** A program set the clipboard (OSC 52): `chars` long, `undo` clears it again; `refused` when over the cap. */
  onClipboardWrite: (event: ClipboardWrite) => void;
}

export type ClipboardWrite =
  | { kind: "copied"; chars: number; undo: () => void }
  | { kind: "refused"; chars: number };

/** The most characters one OSC 52 request may put on the clipboard. */
export const OSC52_CAP = 100_000;

/** What links in the output need from the page. */
export interface LinkContext {
  forwards(): readonly PortEntry[];
  /** Opens `url` in the default browser. */
  open(url: string): void;
}

/** Match highlights; the add-on wants #RRGGBB, and the emulator keeps the text readable on them. */
const MATCH_COLOURS = {
  matchBackground: "#7a6a00",
  matchOverviewRuler: "#7a6a00",
  activeMatchBackground: "#b35c00",
  activeMatchColorOverviewRuler: "#b35c00",
};

const SEPARATOR = `\r\n\u001b[2m${"-".repeat(32)}\u001b[0m\r\n`;

export class XtermScreen implements Screen {
  readonly term: Terminal;
  onHover: (text: string | null) => void = () => {};
  onLeave: () => void = () => {};
  onFind: () => void = () => {};
  onFindResults: (index: number, count: number) => void = () => {};
  onClipboardWrite: (event: ClipboardWrite) => void = () => {};
  readonly #fit = new FitAddon();
  readonly #search = new SearchAddon();
  readonly #listeners: IDisposable[] = [];

  constructor(links: LinkContext) {
    const hover = (_event: MouseEvent, text: string) =>
      this.onHover(hoverText(judgeLink(text, links.forwards())));
    const leave = () => this.onHover(null);
    const activate = (event: MouseEvent, text: string) => {
      if (!event.ctrlKey) return;
      const verdict = judgeLink(text, links.forwards());
      if (verdict.kind === "open") links.open(verdict.url);
    };
    this.term = new Terminal({
      scrollback: 10_000,
      minimumContrastRatio: 4.5,
      fontSize: terminalFontSize.size,
      allowProposedApi: true, // the find add-on's match highlights
      cursorBlink: false,
      linkHandler: { activate, hover, leave, allowNonHttpProtocols: false },
    });
    this.term.loadAddon(this.#fit);
    this.term.loadAddon(this.#search);
    this.#listeners.push(
      this.#search.onDidChangeResults(({ resultIndex, resultCount }) =>
        this.onFindResults(resultIndex, resultCount),
      ),
    );
    this.term.loadAddon(new ClipboardAddon(undefined, this.#osc52()));
    this.term.loadAddon(new WebLinksAddon(activate, { hover, leave }));
    this.term.attachCustomKeyEventHandler((event) => this.#onKey(event));
  }

  /** Write only: a read request gets an empty answer, so the guest never sees the host clipboard. */
  #osc52(): IClipboardProvider {
    return {
      readText: () => "",
      writeText: async (_selection, text) => {
        if (text.length > OSC52_CAP) {
          this.onClipboardWrite({ kind: "refused", chars: text.length });
          return;
        }
        try {
          await navigator.clipboard.writeText(text);
        } catch {
          return;
        }
        this.onClipboardWrite({
          kind: "copied",
          chars: text.length,
          undo: () => void navigator.clipboard.writeText("").catch(() => {}),
        });
      },
    };
  }

  #onKey(event: KeyboardEvent): boolean {
    if (event.type !== "keydown") return true;
    const action: KeyAction = keyAction(
      {
        key: event.key,
        ctrlKey: event.ctrlKey,
        shiftKey: event.shiftKey,
        altKey: event.altKey,
        metaKey: event.metaKey,
        altGraph: event.getModifierState("AltGraph"),
      },
      this.term.hasSelection(),
    );
    switch (action) {
      case "copy":
        event.preventDefault();
        this.copy();
        return false;
      case "copy-clear":
        event.preventDefault();
        if (this.copy()) this.term.clearSelection();
        return false;
      case "paste":
        // The webview's own paste event from this key press feeds the emulator; no clipboard permission.
        return false;
      case "find":
        event.preventDefault();
        this.onFind();
        return false;
      case "size-up":
        event.preventDefault();
        terminalFontSize.step(1);
        return false;
      case "size-down":
        event.preventDefault();
        terminalFontSize.step(-1);
        return false;
      case "size-reset":
        event.preventDefault();
        terminalFontSize.reset();
        return false;
      case "leave":
        event.preventDefault();
        this.onLeave();
        return false;
      case "shell-cancel":
        event.preventDefault();
        return true;
      case "shell":
        return true;
    }
  }

  mount(host: HTMLElement): void {
    if (this.term.element === undefined) this.term.open(host);
    else if (this.term.element.parentElement !== host) {
      host.append(this.term.element);
    }
    this.fit();
  }

  unmount(): void {
    this.term.element?.remove();
  }

  fit(): void {
    this.#fit.fit();
  }

  applyLook(host: HTMLElement): void {
    const { theme, fontFamily } = readLook(host);
    this.term.options.theme = theme;
    this.term.options.fontFamily = fontFamily;
  }

  setFontSize(px: number): void {
    if (this.term.options.fontSize === px) return;
    this.term.options.fontSize = px;
    this.fit();
  }

  find(
    query: string,
    direction: "next" | "previous",
    incremental = false,
  ): boolean {
    const options = { incremental, decorations: MATCH_COLOURS };
    return direction === "next"
      ? this.#search.findNext(query, options)
      : this.#search.findPrevious(query, options);
  }

  clearFind(): void {
    this.#search.clearDecorations();
  }

  setScreenReaderMode(on: boolean): void {
    this.term.options.screenReaderMode = on;
  }

  label(text: string): void {
    this.term.textarea?.setAttribute("aria-label", text);
  }

  focus(): void {
    this.term.focus();
  }

  /**
   * Copies the selection as plain text through the webview's own copy event, which the emulator
   * answers with the selection. With nothing selected it does nothing. The emulator listens for
   * that event on its own element, and the event goes to the focused element: the right-click
   * menu's Copy button holds focus when it is chosen, so focus moves back first (without
   * it `execCommand` returned true and the clipboard stayed as it was).
   */
  copy(): boolean {
    if (!this.term.hasSelection()) return false;
    if (!this.term.element?.contains(document.activeElement)) this.term.focus();
    return document.execCommand("copy");
  }

  async paste(): Promise<void> {
    // The right-click menu is a user gesture, so the webview may read the clipboard. A refusal
    // (no permission, an empty clipboard) leaves the screen as it was; Ctrl+Shift+V still pastes.
    try {
      const text = await navigator.clipboard.readText();
      if (text !== "") this.term.paste(text);
    } catch {
      // nothing to paste
    }
  }

  selectAll(): void {
    this.term.selectAll();
  }

  clear(): void {
    this.term.clear();
  }

  hasSelection(): boolean {
    return this.term.hasSelection();
  }

  write(bytes: Uint8Array, done: () => void): void {
    this.term.write(bytes, done);
  }

  separator(): void {
    this.term.write(SEPARATOR);
  }

  disable(): void {
    this.term.options.disableStdin = true;
  }

  enable(): void {
    this.term.options.disableStdin = false;
  }

  size(): Size {
    return { cols: this.term.cols, rows: this.term.rows };
  }

  onInput(listener: (text: string) => void): void {
    this.#listeners.push(this.term.onData(listener));
  }

  onBinary(listener: (bytes: Uint8Array) => void): void {
    this.#listeners.push(
      this.term.onBinary((text) =>
        listener(Uint8Array.from(text, (c) => c.charCodeAt(0))),
      ),
    );
  }

  onResize(listener: (size: Size) => void): void {
    this.#listeners.push(
      this.term.onResize(({ cols, rows }) => listener({ cols, rows })),
    );
  }

  onTitle(listener: (title: string) => void): void {
    this.#listeners.push(this.term.onTitleChange(listener));
  }

  onBell(listener: () => void): void {
    this.#listeners.push(this.term.onBell(listener));
  }

  dispose(): void {
    for (const l of this.#listeners) l.dispose();
    this.term.dispose();
  }
}
