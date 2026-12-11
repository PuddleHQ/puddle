<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, tick } from "svelte";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import { terminalFontSize } from "#lib/terminal/font-size.svelte.ts";
  import type { TerminalSession } from "#lib/terminal/session.svelte.ts";
  import type { Size } from "#lib/terminal/wire.ts";

  // The emulator of one session, in the page. The emulator belongs to the session (it keeps the
  // scrollback while another tab is in view); this mounts it, keeps it fitted, follows the theme,
  // and offers the right-click menu (Copy, Paste, Select all, Clear) and the address of a hovered link.
  let {
    session,
    workspaceName,
    screenReader = false,
    focusOnOpen = false,
    onReady,
    onLeave,
  }: {
    session: TerminalSession;
    workspaceName: string;
    screenReader?: boolean;
    /** Focus the terminal once it is in the page (a terminal the user just asked for). */
    focusOnOpen?: boolean;
    /** The first measured size of a session that has not connected yet. */
    onReady: (size: Size) => void;
    /** F6: focus goes to the sub-tab row. */
    onLeave: () => void;
  } = $props();

  let host: HTMLDivElement | undefined = $state();
  let hovered = $state<string | null>(null);
  let menu = $state<{ x: number; y: number } | null>(null);
  let canCopy = $state(false);
  let menuEl: HTMLDivElement | undefined = $state();

  let findOpen = $state(false);
  let query = $state("");
  let findIndex = $state(-1);
  let findCount = $state<number | null>(null);
  let findInput: HTMLInputElement | undefined = $state();

  const screen = $derived(session.screen);
  const name = $derived(`Terminal ${session.number}, ${workspaceName}`);

  onMount(() => {
    const target = host as HTMLDivElement;
    const look = () => screen.applyLook(document.body);
    screen.onHover = (text) => (hovered = text);
    screen.onLeave = onLeave;
    screen.onFind = () => {
      findOpen = true;
      void tick().then(() => {
        findInput?.focus();
        findInput?.select();
      });
    };
    screen.onFindResults = (index, count) => {
      findIndex = index;
      findCount = count;
    };
    screen.onClipboardWrite = (event) => {
      if (event.kind === "refused") {
        toasts.push(
          `Terminal tried to copy ${event.chars} characters; over the limit, so nothing was copied`,
          { tone: "error" },
        );
      } else {
        toasts.push(`Terminal copied ${event.chars} characters`, {
          action: { label: "Undo", run: event.undo },
          ms: 8000,
        });
      }
    };
    look();
    screen.mount(target);
    screen.label(name);
    if (session.state === "idle") onReady(screen.size());
    if (focusOnOpen) screen.focus();
    const resized = new ResizeObserver(() => screen.fit());
    resized.observe(target);
    // A theme, palette or density change moves attributes on the root element.
    const restyled = new MutationObserver(look);
    restyled.observe(document.documentElement, { attributes: true });
    const scheme = globalThis.matchMedia("(prefers-color-scheme: dark)");
    scheme.addEventListener("change", look);
    return () => {
      resized.disconnect();
      restyled.disconnect();
      scheme.removeEventListener("change", look);
      screen.onHover = () => {};
      screen.onLeave = () => {};
      screen.onClipboardWrite = () => {};
      screen.onFind = () => {};
      screen.onFindResults = () => {};
      screen.unmount();
    };
  });

  $effect(() => {
    screen.setScreenReaderMode(screenReader);
  });
  $effect(() => {
    screen.label(name);
  });
  $effect(() => {
    screen.setFontSize(terminalFontSize.size);
  });

  const found = $derived(
    query === "" || findCount === null
      ? ""
      : findCount === 0
        ? "No matches"
        : `${findIndex + 1} of ${findCount}`,
  );

  function search(direction: "next" | "previous", incremental = false) {
    if (query === "") {
      screen.clearFind();
      findIndex = -1;
      findCount = null;
    } else if (!screen.find(query, direction, incremental)) {
      findIndex = -1;
      findCount = 0;
    }
  }

  function closeFind() {
    findOpen = false;
    query = "";
    findIndex = -1;
    findCount = null;
    screen.clearFind();
    screen.focus();
  }

  function findKey(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeFind();
    } else if (event.key === "Enter") {
      event.preventDefault();
      search(event.shiftKey ? "previous" : "next");
    }
  }

  function openMenu(event: MouseEvent) {
    event.preventDefault();
    canCopy = screen.hasSelection();
    const box = (host as HTMLDivElement).getBoundingClientRect();
    menu = { x: event.clientX - box.left, y: event.clientY - box.top };
    void tick().then(() => {
      clampMenu(box);
      menuEl
        ?.querySelector<HTMLButtonElement>("button:not(:disabled)")
        ?.focus();
    });
  }

  // Keeps the whole menu inside the part of the terminal box that is on screen.
  function clampMenu(box: DOMRect) {
    const right = Math.min(box.width, window.innerWidth - box.left);
    const bottom = Math.min(box.height, window.innerHeight - box.top);
    menu =
      menu && menuEl
        ? {
            x: Math.max(0, Math.min(menu.x, right - menuEl.offsetWidth)),
            y: Math.max(0, Math.min(menu.y, bottom - menuEl.offsetHeight)),
          }
        : menu;
  }

  function closeMenu(refocus = true) {
    menu = null;
    if (refocus) screen.focus();
  }

  function choose(action: "copy" | "paste" | "all" | "clear") {
    if (action === "copy") screen.copy();
    else if (action === "paste") void screen.paste();
    else if (action === "all") screen.selectAll();
    else screen.clear();
    closeMenu();
  }

  function menuKey(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      closeMenu();
      return;
    }
    const step =
      event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    event.preventDefault();
    const items = [
      ...(menuEl as HTMLDivElement).querySelectorAll<HTMLButtonElement>(
        "button:not(:disabled)",
      ),
    ];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    items[(at + step + items.length) % items.length]?.focus();
  }
</script>

<div class="view">
  {#if findOpen}
    <div class="find" role="search" aria-label="Find in terminal">
      <input
        type="text"
        class="find-input"
        aria-label="Find in terminal"
        autocomplete="off"
        spellcheck="false"
        bind:this={findInput}
        bind:value={query}
        oninput={() => search("next", true)}
        onkeydown={findKey}
      />
      <span class="find-count" role="status">{found}</span>
      <button
        type="button"
        class="find-button"
        onclick={() => search("previous")}
      >
        Previous
      </button>
      <button type="button" class="find-button" onclick={() => search("next")}>
        Next
      </button>
      <button type="button" class="find-button" onclick={closeFind}>
        Close
      </button>
    </div>
  {/if}
  <div
    class="screen"
    bind:this={host}
    role="group"
    aria-label={name}
    oncontextmenu={openMenu}
  ></div>
  {#if menu}
    <div
      class="menu"
      role="menu"
      aria-label="Terminal actions"
      tabindex="-1"
      bind:this={menuEl}
      style:left="{menu.x}px"
      style:top="{menu.y}px"
      onkeydown={menuKey}
      onpointerdown={(e) => e.preventDefault()}
      onfocusout={(e) => {
        if (!menuEl?.contains(e.relatedTarget as Node | null)) closeMenu(false);
      }}
    >
      <button
        type="button"
        class="menu-item"
        role="menuitem"
        disabled={!canCopy}
        onclick={() => choose("copy")}
      >
        Copy
      </button>
      <button
        type="button"
        class="menu-item"
        role="menuitem"
        onclick={() => choose("paste")}
      >
        Paste
      </button>
      <button
        type="button"
        class="menu-item"
        role="menuitem"
        onclick={() => choose("all")}
      >
        Select all
      </button>
      <button
        type="button"
        class="menu-item"
        role="menuitem"
        onclick={() => choose("clear")}
      >
        Clear
      </button>
    </div>
  {/if}
  <p class="link" aria-live="off">{hovered ?? ""}</p>
</div>

<style>
  .view {
    position: relative;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .find {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-2);
  }
  .find-input {
    flex: 1 1 8rem;
    min-width: 0;
    min-height: var(--control-size);
    padding: 0 var(--space-2);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
  }
  .find-count {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .find-button {
    min-width: var(--control-size);
    min-height: var(--control-size);
    padding: 0 var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    background: var(--color-surface-raised);
    color: var(--color-text);
    font: inherit;
    white-space: nowrap;
    cursor: pointer;
  }
  .find-button:hover,
  .find-button:focus-visible {
    background: var(--color-accent-subtle);
  }
  .screen {
    height: min(60vh, 40rem);
    min-height: 12rem;
    padding: var(--space-2);
    overflow: hidden;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    background: var(--color-surface);
  }
  .screen :global(.xterm) {
    height: 100%;
  }
  .menu {
    position: absolute;
    z-index: 10;
    display: flex;
    flex-direction: column;
    min-width: 9rem;
    padding: var(--space-1);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    background: var(--color-surface-raised);
  }
  .menu-item {
    min-height: var(--control-size);
    padding: var(--space-1) var(--space-3);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-text);
    font: inherit;
    text-align: start;
    cursor: pointer;
  }
  .menu-item:hover:not(:disabled),
  .menu-item:focus-visible {
    background: var(--color-accent-subtle);
  }
  .menu-item:disabled {
    color: var(--color-text-muted);
    cursor: default;
  }
  .link {
    min-height: 1.5em;
    margin: var(--space-1) 0 0;
    color: var(--color-text-muted);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
</style>
