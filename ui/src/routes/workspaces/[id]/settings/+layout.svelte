<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { page } from "$app/state";
  import {
    PART_WHERE,
    searchWorkspaceSettings,
    workspaceSettingHref,
  } from "#lib/workspaces/settings-search.ts";
  import {
    SETTINGS_SECTIONS,
    activeSection,
    tabHref,
  } from "#lib/workspaces/tabs.ts";

  let { children } = $props();

  const id = $derived(page.params["id"] ?? "");
  const current = $derived(activeSection(page.url.pathname, id));

  let query = $state("");
  const results = $derived(searchWorkspaceSettings(query));
  const searching = $derived(query.trim() !== "");
</script>

<div class="settings">
  <div class="side">
    <input
      class="input-wide"
      type="search"
      aria-label="Search this workspace's settings"
      placeholder="Search settings"
      autocomplete="off"
      bind:value={query}
    />
    {#if searching}
      <section aria-label="Search results">
        {#if results.length === 0}
          <p class="muted">No setting matches "{query.trim()}".</p>
        {:else}
          <ul class="results">
            {#each results as hit (hit.id)}
              <li>
                <a
                  href={workspaceSettingHref(id, hit)}
                  onclick={() => (query = "")}
                >
                  {hit.label}<span class="where">{PART_WHERE[hit.part]}</span>
                </a>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {:else}
      <nav aria-label="Workspace settings">
        <ul>
          {#each SETTINGS_SECTIONS as section (section.slug)}
            <li>
              <a
                href={section.slug === ""
                  ? tabHref(id, "settings")
                  : tabHref(id, section.slug)}
                aria-current={current === section.slug ? "page" : undefined}
              >
                {section.label}
              </a>
            </li>
          {/each}
        </ul>
      </nav>
    {/if}
  </div>
  <div class="body">{@render children()}</div>
</div>

<style>
  .settings {
    display: grid;
    grid-template-columns: 11rem minmax(0, 1fr);
    gap: var(--space-6);
    align-items: start;
  }
  /* A grid with no column template sizes its one column to the widest child, and the search box
     is about 20 characters wide by default: without minmax(0, 1fr) the column outgrows the 11rem
     track and the links' fills run over the page beside it. */
  .side {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-2);
    min-width: 0;
  }
  .muted {
    margin: 0;
    color: var(--color-text-muted);
  }
  .where {
    display: block;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  nav ul,
  .results {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  a {
    display: block;
    padding: var(--space-2) var(--space-3);
    border-inline-start: 3px solid transparent;
    color: var(--color-text);
    text-decoration: none;
  }
  a:hover {
    background: var(--color-surface-raised);
  }
  a[aria-current="page"] {
    border-inline-start-color: var(--color-accent);
    font-weight: 600;
  }
  .body {
    min-width: 0;
  }
  @media (max-width: 760px) {
    .settings {
      grid-template-columns: minmax(0, 1fr);
    }
    nav ul {
      display: flex;
      flex-wrap: wrap;
    }
    a {
      border-inline-start: 0;
      border-bottom: 3px solid transparent;
    }
    a[aria-current="page"] {
      border-bottom-color: var(--color-accent);
    }
  }
</style>
