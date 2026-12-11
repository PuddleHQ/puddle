<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { accentStyle } from "#lib/theme/workspace-colours.ts";
  import DecisionControl from "./DecisionControl.svelte";
  import HostName from "./HostName.svelte";
  import {
    LOCAL_LABELS,
    companySignalText,
    type LocalCategory,
  } from "#lib/decision/local-labels.ts";
  import type { Choice } from "#lib/decision/model.ts";
  import { guarded, settled } from "#lib/decision/settled.ts";
  import { ruleSets } from "#lib/stores/rule-sets.svelte.ts";
  import { suggestedSet } from "#lib/rules/sets.ts";
  import RefusedClick from "./RefusedClick.svelte";
  import { absoluteTime, relativeTime } from "#lib/format/relative-time.ts";
  import type { Row } from "#lib/stores/pending.svelte.ts";
  import "#lib/theme/controls.css";

  let {
    row,
    now,
    current = false,
    blockedBy = null,
    optionsOpen = false,
    menuOpen = null,
    onDecide,
    onMore,
    onMenu,
    onFocusRow,
  }: {
    row: Row;
    /** Epoch ms the relative times are measured against; the page ticks it every 30 s. */
    now: number;
    /** The row the A, D and Enter keys act on. */
    current?: boolean;
    /** The switched-off local toggle that makes this request unapprovable (R-14). */
    blockedBy?: LocalCategory | null;
    optionsOpen?: boolean;
    /** Which duration menu (Allow's or Deny's) is open on this row. */
    menuOpen?: "allow" | "deny" | null;
    onDecide: (row: Row, choice: Choice) => void;
    onMore: (row: Row, anchor: HTMLElement) => void;
    onMenu: (row: Row, effect: "allow" | "deny", anchor: HTMLElement) => void;
    onFocusRow: (row: Row) => void;
  } = $props();

  const request = $derived(row.request);
  let element = $state<HTMLElement>();
  let refused = $state(0);
  // A click counts only on a row that has stood still for half a second; the A and D
  // keys ask the same module for the same row, so a refusal of either shows the line.
  const decide = (choice: Choice) => {
    if (settled(element)) onDecide(row, choice);
  };
  // The first time is worth a word only when it says something the last one does not.
  const firstDiffers = $derived(
    request.attempts > 1 &&
      relativeTime(request.first_seen, now) !==
        relativeTime(request.last_seen, now),
  );
  const accent = $derived(workspaces.byId(request.workspace)?.accent ?? null);
  const why = $derived(companySignalText(request.company_signal));
  // A built-in set that is off and would allow this host: a way to answer a whole toolchain at once.
  const suggestion = $derived(
    suggestedSet(ruleSets.sets, request.host, request.workspace),
  );
</script>

<li
  class="req"
  class:ws-accented={accent}
  style={accentStyle(accent)}
  class:current
  data-request-id={request.id}
  aria-current={current ? "true" : undefined}
  tabindex="-1"
  onfocusin={() => onFocusRow(row)}
  bind:this={element}
  use:guarded={{ onRefuse: () => (refused += 1) }}
>
  <p class="dest">
    <HostName
      host={request.host}
      port={request.port}
      registrable={row.domain}
    />{#if request.port === 0}<span
        class="port srv"
        title="Asked for a service record (SRV) to find where to connect; no port is known yet"
      >
        name lookup (SRV)
      </span>{/if}
  </p>
  <p class="facts">
    <b class="mono">
      {workspaces.labelOf(request.workspace)}
    </b>{#if request.program}&nbsp;<span
        class="program"
        title="The program that asked, as the guest named it"
      >
        ({request.program})
      </span>{/if} · {request.attempts}
    {request.attempts === 1 ? "try," : "tries, last"}
    <time
      datetime={new Date(request.last_seen).toISOString()}
      title={absoluteTime(request.last_seen)}
    >
      {relativeTime(request.last_seen, now)}
    </time>{#if firstDiffers}, first
      <time
        datetime={new Date(request.first_seen).toISOString()}
        title={absoluteTime(request.first_seen)}
      >
        {relativeTime(request.first_seen, now)}
      </time>{/if}
  </p>
  <DecisionControl
    target={{
      host: request.host,
      registrableDomain: row.domain,
      suffixAccepted: request.suffix_offer_accepted,
    }}
    workspace={request.workspace}
    {optionsOpen}
    {menuOpen}
    denyOnly={blockedBy !== null}
    onDecide={decide}
    onMore={(anchor) => onMore(row, anchor)}
    onMenu={(effect, anchor) => onMenu(row, effect, anchor)}
  />
  <RefusedClick count={refused} />
  {#if suggestion && blockedBy === null}
    <p class="suggest">
      The rule set <a href="/rules"><b>{suggestion.name}</b></a> is off and allows
      this host. Switching it on allows the whole toolchain at once.
    </p>
  {/if}
  {#if blockedBy === "company_network"}
    <p class="blocked">
      This is <b>on your company network</b>{#if why}: {why}{/if}. Company
      network destinations are switched off for this workspace, so this can't be
      approved yet.
      <a
        class="btn"
        href="/workspaces/{request.workspace}/settings#local-destinations"
      >
        Open the company network switch
      </a>
      Turning it on only makes it approvable; it will still need your approval after
      that.
    </p>
  {:else if blockedBy}
    <p class="blocked">
      <b>{LOCAL_LABELS[blockedBy]}</b> destinations are switched off, so this
      can't be approved yet. Turn on
      <a href="/settings/network#local-destinations">
        {LOCAL_LABELS[blockedBy]}
      </a>
      in Settings to make it approvable; it will still need your approval after that.
    </p>
  {/if}
</li>

<style>
  .req {
    display: grid;
    grid-template-columns: minmax(min-content, 1fr) auto;
    column-gap: var(--space-4);
    align-items: center;
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--color-border-subtle);
    border-inline-start: 3px solid transparent;
  }
  .req:last-child {
    border-bottom: 0;
  }
  .req.current {
    border-inline-start-color: var(--color-accent);
    background: var(--color-accent-subtle);
  }
  .req:focus {
    outline: none;
  }
  .req:focus-visible {
    outline: var(--focus-ring);
    outline-offset: -2px;
  }
  .dest,
  .facts {
    grid-column: 1;
    min-width: 0;
  }
  .req > :global(.control) {
    grid-column: 2;
    grid-row: 1 / span 2;
  }
  p {
    margin: 0;
  }
  .dest {
    overflow-wrap: break-word;
  }
  .port.srv {
    margin-inline-start: var(--space-2);
    font-family: inherit;
    font-size: var(--text-sm);
  }
  .facts {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .suggest,
  .blocked {
    grid-column: 1 / -1;
    margin-top: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--color-surface-raised);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
  }
  @media (max-width: 760px) {
    .req {
      grid-template-columns: 1fr;
    }
    .req > :global(.control) {
      grid-column: 1;
      grid-row: auto;
      margin-top: var(--space-2);
    }
  }
</style>
