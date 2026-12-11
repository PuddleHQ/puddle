<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { page } from "$app/state";
  import { APP_NAME, NAV, REPOSITORY_URL, sectionFor } from "#lib/nav.ts";
  import { session } from "#lib/session/session.svelte.ts";
  import { admin } from "#lib/stores/admin.svelte.ts";
  import { live } from "#lib/stores/live.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { about } from "#lib/stores/about.svelte.ts";
  import { onMount } from "svelte";
  import AboutDialog from "./AboutDialog.svelte";
  import DuckMark from "./DuckMark.svelte";

  const current = $derived(sectionFor(page.url.pathname)?.href);
  // "3 - 1 running": what the list holds and how much of it is up, shown once it is read.
  const running = $derived(
    workspaces.list.filter((w) => w.status === "running").length,
  );
  const count = $derived(
    workspaces.status === "ready" && workspaces.list.length > 0
      ? `${workspaces.list.length}${running > 0 ? ` \u00b7 ${running} running` : ""}`
      : null,
  );

  let aboutOpen = $state(false);
  // "Puddle dev" for a build that was not stamped; "Puddle" alone while the host has not answered.
  const versionLabel = $derived(
    about.shown === null ? APP_NAME : `${APP_NAME} ${about.shown}`,
  );
  onMount(() => void about.load());
</script>

<aside class="sidebar">
  <p class="brand">
    <DuckMark size={28} />
    <span>{APP_NAME}</span>
  </p>
  <nav aria-label="Main">
    <ul>
      {#each NAV.filter((entry) => !entry.owner || admin.available) as item (item.href)}
        <li>
          <a
            href={item.href}
            aria-current={current === item.href ? "page" : undefined}
          >
            <span>{item.label}</span>
            {#if item.href === "/workspaces" && count}
              <span class="totals" data-testid="workspaces-count">{count}</span>
            {/if}
            {#if item.badge === "pending" && live.open > 0}
              <span class="badge" data-testid="pending-badge">
                <span aria-hidden="true">{live.open}</span>
                <span class="visually-hidden">{live.open} pending</span>
              </span>
            {/if}
          </a>
        </li>
      {/each}
    </ul>
  </nav>
  <div class="footer">
    {#if session.mode === "signed-in" && session.user}
      <p class="who">
        <span class="visually-hidden">Signed in as</span>
        {session.user.name}
        <button
          type="button"
          class="signout"
          onclick={() => void session.signOut()}
        >
          Sign out
        </button>
      </p>
    {/if}
    <p class="version">
      <a
        href={REPOSITORY_URL}
        rel="noreferrer"
        class="version-link"
        data-testid="sidebar-version"
      >
        {versionLabel}
      </a>
      <button
        type="button"
        class="about"
        aria-label="About Puddle"
        onclick={() => (aboutOpen = true)}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" />
          <path d="M8 7v4.5M8 4.5v1" stroke="currentColor" stroke-width="1.5" />
        </svg>
      </button>
    </p>
  </div>
</aside>

<AboutDialog bind:open={aboutOpen} />

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    width: var(--sidebar-width);
    flex: none;
    /* The bar stays in the window while the page scrolls; a tall menu scrolls inside it. */
    position: sticky;
    top: 0;
    align-self: flex-start;
    height: 100vh;
    height: 100dvh;
    overflow-y: auto;
    padding: var(--space-4);
    background: var(--color-surface);
    border-inline-end: 1px solid var(--color-border-subtle);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    margin: 0;
    color: var(--color-text-muted);
  }
  .signout {
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .version {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  a.version-link {
    display: inline-flex;
    align-items: center;
    min-height: var(--target-min);
    padding: 0;
    color: inherit;
  }
  a.version-link:hover {
    background: none;
    text-decoration: underline;
  }
  .about {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: var(--target-min);
    min-height: var(--target-min);
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    cursor: pointer;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0;
    font-size: var(--text-lg);
    font-weight: 600;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  a {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-md);
    color: var(--color-text);
    text-decoration: none;
  }
  a:hover {
    background: var(--color-surface-raised);
  }
  a[aria-current="page"] {
    background: var(--color-accent-subtle);
    font-weight: 600;
  }
  .totals {
    margin-inline-start: auto;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    font-weight: 400;
    white-space: nowrap;
  }
  .badge {
    margin-inline-start: auto;
    min-width: 1.5rem;
    padding: 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    font-size: var(--text-sm);
    text-align: center;
  }
  .footer {
    margin-top: auto;
  }
  /* A phone-width window has no room for a column beside the page: the bar goes on top. */
  @media (max-width: 760px) {
    .sidebar {
      z-index: 5;
      height: auto;
      align-self: stretch;
      width: auto;
      flex-flow: row wrap;
      align-items: center;
      border-inline-end: none;
      border-block-end: 1px solid var(--color-border-subtle);
      container-type: inline-size;
    }
    nav,
    li {
      min-width: 0;
      max-width: 100%;
    }
    ul {
      flex-flow: row wrap;
    }
    .footer {
      margin-top: 0;
      margin-inline-start: auto;
    }
  }
  /* At a large text size the bar is a few words wide: "Workspaces 3 · 1 running" would not fit one line,
     and the same counts are on the Workspaces page. */
  @container (max-width: 16rem) {
    .totals {
      display: none;
    }
  }
</style>
