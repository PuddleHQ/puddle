<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, type Snippet } from "svelte";
  import RepoSourceStatus from "./RepoSourceStatus.svelte";
  import type { Identity } from "#lib/identities/model.ts";
  import { traits, type RepoView } from "#lib/repos/model.ts";
  import { RepoLists } from "#lib/stores/repos.svelte.ts";
  import { resolveRepoAddress } from "#lib/workspaces/model.ts";
  import { sameRepositoryKey } from "#lib/workspaces/repo-rows.ts";
  import "#lib/theme/controls.css";

  // The create form's way in for repositories: one field that searches every repository your
  // identities reach and also takes a pasted address, and the list under it, one line each. A
  // checked line is a repository of the workspace; unchecking it takes it out again. The form owns
  // the rows; this only shows what is chosen and says what was picked or typed.
  let {
    identities,
    chosen,
    full = false,
    onpick,
    onadd,
    onunpick,
    actions = undefined,
    store = new RepoLists(),
  }: {
    identities: readonly Identity[];
    /** The repositories already chosen, as `sameRepositoryKey` spells them. */
    chosen: ReadonlySet<string>;
    /** The workspace holds as many repositories as it can: nothing more can be checked. */
    full?: boolean;
    /** A repository of the list was checked. */
    onpick: (repo: RepoView, listedBy: number | null) => void;
    /** An address that is in no list was typed and added. */
    onadd: (url: string) => void;
    /** A chosen repository was unchecked (its key). */
    onunpick: (key: string) => void;
    /** What sits beside the count, such as the form's "From folder…". */
    actions?: Snippet;
    store?: RepoLists;
  } = $props();

  // The host already holds every list it read from the Git host (100 a page), so asking for a
  // long page costs a local read, not a request to GitHub: show all, up to what the API allows.
  const LIMIT = 500;

  let search = $state("");
  let active = $state(0);
  let typing: ReturnType<typeof setTimeout> | undefined;
  /** The refusal of an address Enter could not take. */
  let refused = $state<string | null>(null);

  onMount(() => {
    void store.load({ limit: LIMIT }, false);
    return () => {
      clearTimeout(typing);
      store.stop();
    };
  });

  function onInput() {
    refused = null;
    active = 0;
    clearTimeout(typing);
    typing = setTimeout(() => {
      // A password in a typed address stays out of the request and out of "No match for ...".
      if (typedProblem !== null) return;
      void store.load({ query: search.trim(), limit: LIMIT }, true);
    }, 150);
  }

  const listing = $derived(store.listing);
  const sources = $derived(listing?.sources ?? []);
  const repos = $derived(listing?.repos ?? []);

  /** What the typed text means as an address: it names a repository, or a credential was typed in. */
  const typed = $derived.by(() => {
    const text = search.trim();
    if (text === "" || !/[/.@:]/.test(text) || /\s/.test(text)) return null;
    return resolveRepoAddress(text);
  });
  const typedUrl = $derived(
    typed && "url" in typed && !chosen.has(sameRepositoryKey(typed.url) ?? "")
      ? typed.url
      : null,
  );
  const typedProblem = $derived(
    typed && "message" in typed && /:\/\/|@/.test(search)
      ? typed.message
      : null,
  );
  const problem = $derived(typedProblem ?? refused);

  const items = $derived([
    ...(typedUrl ? [{ add: typedUrl } as const] : []),
    ...repos.map((repo) => ({ repo })),
  ]);

  const count = $derived.by(() => {
    if (store.status === "loading" && listing === null) {
      return store.slow ? "Still asking your Git hosts…" : "Reading lists…";
    }
    if (listing === null) return "";
    if (listing.total === 0) {
      return store.shownQuery === ""
        ? "No repository yet."
        : `No match for “${store.shownQuery}”.`;
    }
    const base =
      listing.total > repos.length
        ? `${repos.length} of ${listing.total}`
        : `${listing.total} ${listing.total === 1 ? "repository" : "repositories"}`;
    return sources.some((s) => s.state !== "ok")
      ? `${base} · incomplete`
      : base;
  });
  const trouble = $derived(
    sources.filter(
      (s) => s.problem !== null || s.notes.length > 0 || s.state !== "ok",
    ),
  );

  function take(item: (typeof items)[number] | undefined): boolean {
    if (!item) return false;
    if ("add" in item) {
      onadd(item.add);
      search = "";
      onInput();
      return true;
    }
    const key = sameRepositoryKey(item.repo.url) ?? item.repo.url;
    if (chosen.has(key)) onunpick(key);
    else if (!full) onpick(item.repo, item.repo.identities[0] ?? null);
    return true;
  }

  function onKey(event: KeyboardEvent) {
    if (event.key === "Enter") {
      // Ctrl+Enter creates the workspace: the form hears it as it bubbles.
      if (event.ctrlKey || event.metaKey) return;
      event.preventDefault();
      if (!take(items[active]) && typed && "message" in typed)
        refused = typed.message;
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const last = Math.max(0, items.length - 1);
      active = Math.min(
        last,
        Math.max(0, active + (event.key === "ArrowDown" ? 1 : -1)),
      );
      document
        .querySelector(`[data-list-index="${active}"]`)
        ?.scrollIntoView?.({ block: "nearest" });
    }
  }

  const keyOf = (repo: RepoView) => sameRepositoryKey(repo.url) ?? repo.url;
</script>

<div class="list">
  <div class="top">
    <input
      id="new-ws-search"
      class="search"
      type="text"
      inputmode="url"
      autocomplete="off"
      spellcheck="false"
      aria-label="Search or paste a URL"
      placeholder="Search or paste a URL"
      aria-invalid={problem ? "true" : undefined}
      aria-describedby={problem ? "new-ws-search-error" : undefined}
      bind:value={search}
      oninput={onInput}
      onkeydown={onKey}
    />
    {@render actions?.()}
    <span class="count" role="status">{count}</span>
  </div>
  {#if problem}
    <p class="error" id="new-ws-search-error" role="alert">{problem}</p>
  {/if}
  {#if store.message}
    <p class="error" role="alert">{store.message}</p>
  {/if}
  {#if full}
    <p class="hint">100 repositories at most.</p>
  {/if}
  {#if items.length > 0}
    <ul class="repos" aria-label="Your repositories">
      {#each items as item, at ("add" in item ? `add|${item.add}` : item.repo.url)}
        {@const key = "add" in item ? "" : keyOf(item.repo)}
        {@const isChosen = "repo" in item && chosen.has(key)}
        <li class:active={at === active} data-list-index={at}>
          <label>
            <input
              type="checkbox"
              tabindex="-1"
              checked={isChosen}
              disabled={full && !isChosen}
              onchange={() => {
                active = at;
                take(item);
              }}
            />
            {#if "add" in item}
              <span class="name mono" title={item.add}>Add {item.add}</span>
            {:else}
              <span class="name mono" title={item.repo.full_name}>
                {item.repo.owner}/<b>{item.repo.name}</b>
              </span>
              {#each traits(item.repo) as trait (trait)}
                <span class="chip">{trait}</span>
              {/each}
              <span class="who">
                {identities.find((i) => i.id === item.repo.identities[0])
                  ?.label ?? ""}
              </span>
            {/if}
          </label>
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

<style>
  .list {
    display: grid;
    gap: var(--space-2);
    min-width: 0;
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .search {
    flex: 1;
    min-width: 0;
  }
  .count {
    flex: none;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .hint {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .error {
    color: var(--color-danger);
    font-size: var(--text-sm);
  }
  .repos,
  .sources {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .sources {
    display: grid;
    gap: var(--space-1);
  }
  .repos {
    /* Six rows show at once; the rest scrolls. */
    max-height: 15.5rem;
    overflow-y: auto;
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  .repos li + li {
    border-top: 1px solid var(--color-border-subtle);
  }
  .repos li.active {
    background: var(--color-surface-raised);
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-size);
    padding: 0 var(--space-3);
    cursor: pointer;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chip {
    flex: none;
    padding: 0 var(--space-2);
    border: 1px solid var(--color-border-subtle);
    border-radius: 999px;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .who {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-align: right;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
</style>
