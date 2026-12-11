<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { absoluteTime, relativeTime } from "#lib/format/relative-time.ts";
  import { displayPath } from "#lib/decision/request-path.ts";
  import type {
    RequestList,
    RequestsResult,
    Row,
  } from "#lib/stores/pending.svelte.ts";
  import "#lib/theme/controls.css";

  let {
    row,
    now,
    waitingReason = null,
    load,
  }: {
    row: Row;
    now: number;
    /** Why it can't be approved yet, in the words the row already uses. */
    waitingReason?: string | null;
    load: (id: number) => Promise<RequestsResult>;
  } = $props();

  const request = $derived(row.request);
  let list = $state<RequestList | null>(null);
  let failure = $state<string | null>(null);
  let raw = $state(false);
  let revealed = $state<Record<number, boolean>>({});
  let full = $state<Record<number, boolean>>({});

  // A repeat of the request bumps `attempts`: read the list again, the panel stays where it is.
  $effect(() => {
    void request.attempts;
    const id = request.id;
    let stale = false;
    void load(id).then((result) => {
      if (stale) return;
      if (result.ok) {
        list = result.list;
        failure = null;
      } else failure = result.message;
    });
    return () => {
      stale = true;
    };
  });

  const destination = $derived(
    request.port === 0 ? request.host : `${request.host}:${request.port}`,
  );
  const times = (ms: number) => ({
    iso: new Date(ms).toISOString(),
    title: absoluteTime(ms),
    rel: relativeTime(ms, now),
  });
  const first = $derived(times(request.first_seen));
  const last = $derived(times(request.last_seen));
  const rawText = $derived(
    JSON.stringify({ request, requests: list }, null, 2),
  );
</script>

<section class="detail" aria-label="Details of the request for {request.host}">
  <p class="summary" data-testid="detail-summary">
    Workspace <b class="mono">
      {workspaces.labelOf(request.workspace)}
    </b>{#if request.program}, program
      <span class="mono" title="The program that asked, as the guest named it">
        {request.program}
      </span>,{/if}
    asked for <span class="mono">{destination}</span>
    {request.attempts}
    {request.attempts === 1 ? "time" : "times"}, first
    <time datetime={first.iso} title={first.title}>{first.rel}</time>, last
    <time datetime={last.iso} title={last.title}>{last.rel}</time>.
  </p>
  {#if waitingReason}<p class="why">{waitingReason}</p>{/if}
  {#if request.exact_only}
    <p class="why">
      It resolves to a local address: only an exact allow works.
    </p>
  {/if}

  <h3>Requests</h3>
  {#if failure}
    <p class="muted" role="status">{failure}</p>
  {:else if list === null}
    <p class="muted">Loading&hellip;</p>
  {:else if list.groups.length === 0}
    <p class="muted">No request was recorded for this one yet.</p>
  {:else}
    <ul class="groups">
      {#each list.groups as group, i (i)}
        {@const t = times(group.last_ts)}
        <li>
          {#if group.method === null || group.path === null}
            <span>
              HTTPS connection to <span class="mono">{destination}</span>
            </span>
          {:else}
            {@const shown = displayPath(group.path, {
              reveal: revealed[i] === true,
              full: full[i] === true,
            })}
            <span class="mono">{group.method} {shown.text}</span>
            {#if shown.hidden}
              <button
                type="button"
                class="link"
                onclick={() => (revealed[i] = true)}
              >
                Show hidden part
              </button>
            {/if}
            {#if shown.cut}
              <button
                type="button"
                class="link"
                onclick={() => (full[i] = true)}
              >
                Show full
              </button>
            {/if}
            {#if group.path_truncated}<span class="muted">
                (cut by Puddle)
              </span>{/if}
          {/if}
          <span class="muted">
            ×{group.count}, last
            <time datetime={t.iso} title={t.title}>{t.rel}</time>
          </span>
        </li>
      {/each}
    </ul>
    {#if list.more > 0}<p class="muted">and {list.more} more</p>{/if}
    {#if list.groups.some((g) => g.method === null)}
      <p class="muted">
        For a connection with no path, Puddle saw the address only: the request
        was encrypted and Puddle could not read it (the tool did not trust
        Puddle's certificate, used HTTP/2 only, or went to another port).
      </p>
    {/if}
  {/if}
  <p class="muted">
    Headers, query strings and bodies are never recorded: that is by design.
  </p>

  <button
    type="button"
    class="link"
    aria-expanded={raw}
    onclick={() => (raw = !raw)}
  >
    {raw ? "Hide raw record" : "Show raw record"}
  </button>
  {#if raw}<pre class="raw" data-testid="detail-raw">{rawText}</pre>{/if}
</section>

<style>
  .detail {
    grid-column: 1 / -1;
    margin-top: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--color-surface-raised);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
    display: grid;
    gap: var(--space-2);
  }
  .detail p,
  .detail h3,
  .detail ul {
    margin: 0;
  }
  h3 {
    font-size: var(--text-sm);
  }
  .muted {
    color: var(--color-text-muted);
  }
  .groups {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--space-1);
  }
  .groups li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    overflow-wrap: anywhere;
  }
  .link {
    background: none;
    border: 0;
    padding: 0;
    color: var(--color-accent);
    text-decoration: underline;
    cursor: pointer;
    font: inherit;
    justify-self: start;
  }
  .raw {
    margin: 0;
    overflow: auto;
    max-height: 20rem;
    font-family: var(--font-mono);
  }
</style>
