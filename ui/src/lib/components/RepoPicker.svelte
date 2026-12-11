<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, untrack } from "svelte";
  import RepoSourceStatus from "./RepoSourceStatus.svelte";
  import type { Identity } from "#lib/identities/model.ts";
  import { traits, type RepoView } from "#lib/repos/model.ts";
  import { RepoLists } from "#lib/stores/repos.svelte.ts";
  import "#lib/theme/controls.css";

  // The create form's list of repositories you can reach: a search over every identity's lists.
  // Picking a repository fills the address and tells the form which identity listed it. A typed
  // address still works without it. It starts open for a row with no address yet (the way in),
  // and closed under one that has an address.
  let {
    identities,
    onPick,
    store = new RepoLists(),
    startOpen = false,
  }: {
    identities: readonly Identity[];
    onPick: (repo: RepoView, listedBy: number | null) => void;
    store?: RepoLists;
    startOpen?: boolean;
  } = $props();

  // The host already holds every list it read from the Git host (100 a page), so asking for a
  // long page costs a local read, not a request to GitHub: show all, up to what the API allows.
  const PICKER_LIMIT = 500;

  // Several pickers can be open at once (one per row of the create form).
  const uid = $props.id();
  let opened = $state(untrack(() => startOpen));
  let search = $state("");
  let typing: ReturnType<typeof setTimeout> | undefined;

  function toggled(event: Event) {
    opened = (event.currentTarget as HTMLDetailsElement).open;
    // A list kept from the last open is stale and no longer hears renewals: read it again, quietly.
    if (opened)
      void store.load({ limit: PICKER_LIMIT }, store.status === "ready");
    if (!opened) {
      clearTimeout(typing);
      store.stop();
    }
  }

  function onSearch() {
    clearTimeout(typing);
    typing = setTimeout(() => {
      void store.load({ query: search.trim(), limit: PICKER_LIMIT }, true);
    }, 150);
  }

  // Open from the start: read the lists once it shows, as a toggle would.
  onMount(() => {
    if (opened) void store.load({ limit: PICKER_LIMIT }, false);
    return () => {
      clearTimeout(typing);
      store.stop();
    };
  });

  const listing = $derived(store.listing);
  const sources = $derived(listing?.sources ?? []);
  const repos = $derived(listing?.repos ?? []);
  const summary = $derived.by(() => {
    if (store.status === "loading" && listing === null) {
      return store.slow
        ? "Still asking your Git hosts…"
        : "Reading the lists from your Git hosts…";
    }
    if (listing === null) return "";
    if (listing.total === 0) {
      return store.shownQuery === ""
        ? "None of your identities reaches a repository yet."
        : `No repository matches “${store.shownQuery}”.`;
    }
    return listing.total > repos.length
      ? `Showing ${repos.length} of ${listing.total}. Type to narrow it.`
      : `${listing.total} ${listing.total === 1 ? "repository" : "repositories"}.`;
  });
  const trouble = $derived(
    sources.filter(
      (s) => s.problem !== null || s.notes.length > 0 || s.state !== "ok",
    ),
  );
</script>

<details class="picker" open={opened} ontoggle={toggled}>
  <summary>Choose from your repositories</summary>
  {#if opened}
    <div class="body">
      <div class="field">
        <label for="repo-pick-search-{uid}">Search your repositories</label>
        <input
          id="repo-pick-search-{uid}"
          type="search"
          autocomplete="off"
          spellcheck="false"
          placeholder="Part of a name"
          bind:value={search}
          oninput={onSearch}
        />
      </div>
      <p class="summary" role="status">{summary}</p>
      {#if store.message}
        <p class="problem" role="alert">{store.message}</p>
      {/if}
      {#if repos.length > 0}
        <ul class="repos" aria-label="Your repositories">
          {#each repos as repo (repo.url)}
            <li>
              <button
                type="button"
                class="pick"
                onclick={() => onPick(repo, repo.identities[0] ?? null)}
              >
                <span class="name mono" title={repo.full_name}>
                  {repo.full_name}
                </span>
                <span class="meta">{traits(repo).join(" · ")}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
      {#if trouble.length > 0}
        <ul class="sources" aria-label="How current each list is">
          {#each trouble as source (`${source.identity_id}|${source.credential}|${source.organisation}`)}
            <RepoSourceStatus
              {source}
              identity={identities.find((i) => i.id === source.identity_id)}
              now={store.now}
            />
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
</details>

<style>
  .picker {
    display: grid;
    gap: var(--space-2);
  }
  summary {
    cursor: pointer;
    font-weight: 600;
  }
  .body {
    display: grid;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .summary {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .problem {
    color: var(--color-danger);
  }
  .repos,
  .sources {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .repos {
    max-height: 14rem;
    overflow-y: auto;
  }
  .pick {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-3);
    width: 100%;
    min-height: var(--control-size);
    padding: var(--space-1) var(--space-3);
    text-align: left;
    background: var(--color-surface);
    color: var(--color-text);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
    font: inherit;
    cursor: pointer;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pick:hover {
    background: var(--color-surface-raised);
  }
  .meta {
    flex: none;
    white-space: nowrap;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
</style>
