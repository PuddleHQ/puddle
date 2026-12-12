<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { patternLabel } from "#lib/rules/pattern.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import LoadNotice from "#lib/components/LoadNotice.svelte";
  import { onMount } from "svelte";
  import { page } from "$app/state";
  import Undo2 from "@lucide/svelte/icons/undo-2";
  import DecisionFlow from "#lib/components/DecisionFlow.svelte";
  import InboxShortcuts from "#lib/components/InboxShortcuts.svelte";
  import RequestRow from "#lib/components/RequestRow.svelte";
  import ProxySignInAsks from "#lib/components/ProxySignInAsks.svelte";
  import SshAgentAsks from "#lib/components/SshAgentAsks.svelte";
  import Toast from "#lib/components/Toast.svelte";
  import { decidedSentence, expiryPhrase } from "#lib/decision/decided.ts";
  import { joinProviderGroups } from "#lib/decision/group-action.ts";
  import { LOCAL_LABELS } from "#lib/decision/local-labels.ts";
  import { narrowest, type Effect } from "#lib/decision/model.ts";
  import { settled } from "#lib/decision/settled.ts";
  import { globalSettings } from "#lib/stores/global-settings.svelte.ts";
  import {
    countByWorkspace,
    filterRows,
    loadInboxFilter,
    saveInboxFilter,
  } from "#lib/decision/workspace-filter.ts";
  import WorkspaceFilter from "#lib/components/WorkspaceFilter.svelte";
  import { browserStorage } from "#lib/theme/theme.ts";
  import {
    groupRows,
    limitGroups,
    pending,
    slices,
  } from "#lib/stores/pending.svelte.ts";
  import { proxySignInQuestions } from "#lib/stores/proxy-sign-in-questions.svelte.ts";
  import { ruleSets } from "#lib/stores/rule-sets.svelte.ts";
  import {
    sshAgentAsks,
    type SshAgentAnswer,
    type SshAgentAsk,
  } from "#lib/stores/ssh-agent-asks.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import "#lib/theme/controls.css";

  let now = $state(Date.now());
  let currentId = $state<number | null>(null);
  let flow = $state<ReturnType<typeof DecisionFlow>>();
  let heading = $state<HTMLElement>();
  /** Rows whose detail panel is open, by request id; a row that is decided or gone drops out of the list below. */
  let expandedIds = $state<number[]>([]);
  const toggleExpanded = (id: number, open?: boolean) => {
    const isOpen = expandedIds.includes(id);
    const want = open ?? !isOpen;
    if (want && !isOpen) expandedIds = [...expandedIds, id];
    if (!want && isOpen) expandedIds = expandedIds.filter((x) => x !== id);
  };

  // A long list is drawn in slices, so the first rows are on screen at once: the first slice,
  // then the rest a slice per frame, each after the paint of the one before. Every frame costs a style, layout and paint pass besides the
  // rows themselves, so the later slices are big: 500 rows draw in three frames, none over 150 ms.
  let limit = $state(slices.first);
  /** The A, D, J and K keys: a Settings switch, on until the user turns it off. */
  const shortcuts = $derived(globalSettings.view?.ui.inbox_shortcuts ?? true);
  // Singleton groups of one provider suffix (storage accounts) read as one group, so a burst of
  // them can be answered at once; see `joinProviderGroups`.
  // The workspace filter: the chosen workspace (remembered), or all. It narrows the list, so the
  // keys, the slices and the group actions all work on what is shown; the sidebar badge and the
  // tray count stay global, since they read the store, not this list.
  let chosen = $state<string | null>(loadInboxFilter(browserStorage()));
  const counts = $derived(countByWorkspace(pending.rows));
  // A remembered workspace that has since been deleted filters nothing.
  const filter = $derived(
    chosen !== null &&
      workspaces.status === "ready" &&
      !workspaces.byId(chosen) &&
      !counts.has(chosen)
      ? null
      : chosen,
  );
  const options = $derived(
    [...new Set([...counts.keys(), ...(filter === null ? [] : [filter])])]
      .map((id) => ({
        id,
        label: workspaces.labelOf(id),
        count: counts.get(id) ?? 0,
      }))
      .sort(
        (a, b) => a.label.localeCompare(b.label) || a.id.localeCompare(b.id),
      ),
  );
  const visibleRows = $derived(filterRows(pending.rows, filter));
  function choose(workspace: string | null) {
    chosen = workspace;
    saveInboxFilter(browserStorage(), workspace);
  }
  const groups = $derived(joinProviderGroups(groupRows(visibleRows)));
  const shownGroups = $derived(limitGroups(groups, limit));
  /** All of a group's rows, of which the page may draw only the first ones. */
  const rowsOf = (domain: string) =>
    groups.find((g) => g.domain === domain)?.rows ?? [];
  const flat = $derived(shownGroups.flatMap((g) => g.rows));
  const activeId = $derived(
    flat.some((r) => r.request.id === currentId)
      ? currentId
      : (flat[0]?.request.id ?? null),
  );
  // The highlighted row is pinned the moment it is drawn, so a request that arrives later above it
  // (a guest chooses when) never becomes the row A or D acts on; only the user's own move does.
  $effect(() => {
    if (currentId !== activeId) currentId = activeId;
  });
  onMount(() => {
    const stop = pending.start();
    const stopSets = ruleSets.start();
    const stopAsks = sshAgentAsks.start();
    const stopProxyAsks = proxySignInQuestions.start();
    // The requests name workspaces by id; the page says their names, so it needs the list on a
    // first load too, not only after the Workspaces page has read it.
    const stopWorkspaces = workspaces.start();
    const clock = setInterval(() => {
      now = Date.now();
    }, 30_000);
    return () => {
      stop();
      stopSets();
      stopAsks();
      stopProxyAsks();
      stopWorkspaces();
      clearInterval(clock);
    };
  });

  // For the e2e speed bar: the store marks when the data arrived; this marks when the first
  // slice of rows has been rendered and painted, and when the last one has.
  const afterPaint = (run: () => void) =>
    requestAnimationFrame(() => setTimeout(run, 0));
  let markedFirst = false;
  let markedAll = false;
  $effect(() => {
    if (pending.status !== "ready") return;
    if (!markedFirst) {
      markedFirst = true;
      afterPaint(() => performance.mark("puddle:inbox-painted"));
    }
    if (limit < visibleRows.length) {
      // The next slice waits for the paint of the rows already drawn, so a big slice never
      // delays the first paint.
      let timer: ReturnType<typeof setTimeout> | undefined;
      const frame = requestAnimationFrame(() => {
        timer = setTimeout(() => {
          limit += slices.next;
        }, 0);
      });
      return () => {
        cancelAnimationFrame(frame);
        clearTimeout(timer);
      };
    }
    if (!markedAll) {
      markedAll = true;
      afterPaint(() => performance.mark("puddle:inbox-all-painted"));
    }
  });

  const rowElement = (id: number) =>
    document.querySelector<HTMLElement>(`[data-request-id="${id}"]`);

  // A system notification opens the window at `/inbox?request=<id>`: that request is the current
  // one and has the focus, once the list is in. A request decided meanwhile is simply not there.
  // The address can change while this page is open (a notification clicked in this tab).
  let wanted = $state<number | null>(null);
  $effect(() => {
    const id = Number(page.url.searchParams.get("request"));
    if (Number.isSafeInteger(id) && id > 0) wanted = id;
  });
  $effect(() => {
    if (wanted === null || pending.status !== "ready") return;
    const id = wanted;
    wanted = null;
    // The row may sit below the slice drawn so far: widen the slice to cover it.
    // A request the filter hides is one the user was told about: show every workspace.
    const target = pending.rows.find((r) => r.request.id === id);
    if (target && filter !== null && target.request.workspace !== filter)
      choose(null);
    const index = groupRows(visibleRows)
      .flatMap((g) => g.rows)
      .findIndex((r) => r.request.id === id);
    if (index < 0) return;
    if (index >= limit) limit = index + 1;
    currentId = id;
    afterPaint(() => rowElement(id)?.focus());
  });

  async function answerAsk(ask: SshAgentAsk, answer: SshAgentAnswer) {
    const result = await sshAgentAsks.answer(ask, answer);
    if (!result.ok) toasts.push(result.message, { tone: "error", ms: 8000 });
  }

  async function answerProxy(host: string, allow: boolean) {
    const result = await proxySignInQuestions.answer(host, allow);
    if (!result.ok) toasts.push(result.message, { tone: "error", ms: 8000 });
  }

  function request(id: number | null) {
    return pending.rows.find((r) => r.request.id === id);
  }

  function quick(effect: Effect) {
    // Only the row the user sees as current, never whichever row happens to be first now.
    if (currentId === null || currentId !== activeId) return;
    const row = request(currentId);
    if (!row) return;
    const blocked = pending.blockedBy(row.request);
    if (effect === "allow" && blocked) {
      toasts.push(
        `Can't allow ${row.request.host} yet: ${LOCAL_LABELS[blocked]} destinations are switched off in Settings.`,
        { tone: "error", ms: 8000 },
      );
      return;
    }
    // The key obeys the click guard of the row it acts on.
    if (!settled(rowElement(row.request.id))) return;
    flow?.decide(row, narrowest(effect));
  }

  /** Shift+A and Shift+D: open the duration menu of the current row's Allow or Deny. */
  function durationMenu(effect: Effect) {
    if (currentId === null || currentId !== activeId) return;
    const row = request(currentId);
    if (!row) return;
    const blocked = pending.blockedBy(row.request);
    if (effect === "allow" && blocked) return quick(effect);
    const anchor = rowElement(row.request.id)?.querySelector<HTMLElement>(
      `[data-caret="${effect}"]`,
    );
    if (anchor) flow?.durations(row, effect, anchor);
  }

  function move(step: 1 | -1) {
    if (flat.length === 0) return;
    const index = flat.findIndex((r) => r.request.id === activeId);
    const next = flat[Math.min(Math.max(index + step, 0), flat.length - 1)];
    if (!next) return;
    currentId = next.request.id;
    rowElement(next.request.id)?.focus();
  }

  function onKeydown(event: KeyboardEvent) {
    if (
      event.defaultPrevented ||
      event.ctrlKey ||
      event.metaKey ||
      event.altKey
    )
      return;
    const target = event.target instanceof HTMLElement ? event.target : null;
    if (target?.closest("input, textarea, select, [contenteditable='true']"))
      return;
    if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
    // The single letters are a Settings switch, on by default; Enter and the arrows on a row are plain keyboard use.
    const plain = ["Enter", "ArrowRight", "ArrowLeft"].includes(event.key);
    if (!plain && !shortcuts) return;
    switch (event.key) {
      case "a":
      case "A":
        event.preventDefault();
        // A held key repeats: one press decides one row.
        if (!event.repeat) {
          if (event.shiftKey) durationMenu("allow");
          else quick("allow");
        }
        return;
      case "d":
      case "D":
        event.preventDefault();
        if (!event.repeat) {
          if (event.shiftKey) durationMenu("deny");
          else quick("deny");
        }
        return;
      case "j":
      case "J":
        event.preventDefault();
        move(1);
        return;
      case "k":
      case "K":
        event.preventDefault();
        move(-1);
        return;
      case "ArrowRight":
      case "ArrowLeft": {
        // On a row (or nowhere) the arrows open and close its detail; in a button or link they keep their meaning.
        const onRow =
          target === null ||
          target === document.body ||
          target.matches("li.req");
        if (!onRow || activeId === null) return;
        event.preventDefault();
        toggleExpanded(activeId, event.key === "ArrowRight");
        return;
      }
      case "Enter": {
        // Enter on a button or link keeps its own meaning; on a row (or nowhere) it opens options.
        const onRow =
          target === null ||
          target === document.body ||
          target.matches("li.req");
        const row = request(activeId);
        if (onRow && row && pending.blockedBy(row.request) === null) {
          event.preventDefault();
          const anchor = rowElement(row.request.id)?.querySelector<HTMLElement>(
            "[data-more]",
          );
          if (anchor) flow?.more(row, anchor);
        }
        return;
      }
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="head">
  <div class="title">
    <h1 tabindex="-1" bind:this={heading}>Inbox</h1>
    <InboxShortcuts singleKeys={shortcuts} />
  </div>
  <p class="sub">
    Requests that matched no rule. Each stays here until you decide. Meanwhile
    the tool that asked is told the host is waiting for approval, and can retry.
  </p>
  {#if pending.status === "ready" && pending.allowedToday > 0}
    <p class="muted" data-testid="allowed-today">
      {pending.allowedToday}
      {pending.allowedToday === 1 ? "request" : "requests"} allowed by rules today.
    </p>
  {/if}
</div>

{#if pending.status === "ready" && pending.loadError}
  <LoadNotice what="the requests" message={pending.loadError} stale />
{/if}

{#if pending.status === "loading"}
  <p class="muted">Loading requests&hellip;</p>
{:else if pending.status === "failed"}
  <LoadNotice what="the requests" message={pending.loadError} />
{:else if pending.groups.length === 0 && sshAgentAsks.asks.length === 0 && proxySignInQuestions.waiting.length === 0}
  <section class="empty">
    <h2>All quiet</h2>
    <p>Nothing is waiting. New requests from your workspaces appear here.</p>
    <p>
      A download that fails with a bare 403 (for example <code>curl -f</code> or rustup)
      means a host waits for approval: it shows up here.
    </p>
  </section>
{:else}
  {#if options.length > 1 || filter !== null}
    <WorkspaceFilter
      {options}
      total={pending.count}
      selected={filter}
      onSelect={choose}
    />
  {/if}
  {#if groups.length === 0 && filter !== null}
    <section class="empty" data-testid="filter-empty">
      <h2>All quiet here</h2>
      <p>
        Nothing is waiting for <span class="mono">
          {workspaces.labelOf(filter)}
        </span>.
        {#if pending.count > 0}
          {pending.count}
          {pending.count === 1 ? "request is" : "requests are"} waiting in other workspaces.
        {/if}
      </p>
    </section>
  {/if}
  {#each shownGroups as group (group.domain)}
    <section class="group" aria-labelledby="group-{group.domain}">
      <div class="group-head">
        <h2 id="group-{group.domain}" class="domain">
          {#each group.domain.split(/(?<=\.)/) as label, i (i)}{label}<wbr
            />{/each}
        </h2>
        <span class="chip">{group.total} waiting</span>
        {#if group.total > 1}
          <span class="group-actions">
            <button
              type="button"
              class="btn allow"
              aria-label="Allow all {group.total} requests for {group.domain}"
              onclick={() => flow?.decideGroup(rowsOf(group.domain), "allow")}
            >
              Allow all {group.total}
            </button>
            <button
              type="button"
              class="btn deny"
              aria-label="Deny all {group.total} requests for {group.domain}"
              onclick={() => flow?.decideGroup(rowsOf(group.domain), "deny")}
            >
              Deny all {group.total}
            </button>
          </span>
        {/if}
      </div>
      <ul>
        {#each group.rows as row (row.request.id)}
          <RequestRow
            {row}
            {now}
            current={row.request.id === activeId}
            blockedBy={pending.blockedBy(row.request)}
            optionsOpen={flow?.optionsOpenFor(row.request.id) ?? false}
            expanded={expandedIds.includes(row.request.id)}
            onToggle={(r) => toggleExpanded(r.request.id)}
            loadRequests={(id) => pending.requestsOf(id)}
            menuOpen={flow?.menuOpenFor(row.request.id) ?? null}
            onMore={(r, anchor) => flow?.more(r, anchor)}
            onMenu={(r, effect, anchor) => flow?.durations(r, effect, anchor)}
            onDecide={(r, choice) => flow?.decide(r, choice)}
            onFocusRow={(r) => {
              currentId = r.request.id;
            }}
          />
        {/each}
      </ul>
    </section>
  {/each}
{/if}

<!-- Below the rows, never above: a section that appears above them would push every row down
     under the pointer, and a guest chooses when it appears. -->
{#if proxySignInQuestions.waiting.length > 0}
  <ProxySignInAsks
    hosts={proxySignInQuestions.waiting}
    onAnswer={answerProxy}
  />
{/if}
{#if sshAgentAsks.asks.length > 0}
  <SshAgentAsks asks={sshAgentAsks.asks} {now} onAnswer={answerAsk} />
{/if}

{#each pending.full as workspace (workspace)}
  <p class="full" role="status">
    <b>
      <span class="mono">{workspaces.labelOf(workspace)}</span> has {pending.openLimit}
      waiting requests
    </b>, the most Puddle lists. If it asks about more hosts, they are listed
    once you answer some. Allowing or denying a domain with its subdomains
    clears many at once.
  </p>
{/each}

{#if pending.decided.length > 0}
  <section class="decided" aria-labelledby="decided-h">
    <h2 id="decided-h">Decided just now</h2>
    <ul>
      {#each pending.decided as d (d.ruleId)}
        <li>
          <span class="chip {d.effect}">
            {d.effect === "allow" ? "allowed" : "denied"}
          </span>
          <span class="what">
            <span class="mono">
              {patternLabel({
                pattern: d.pattern,
                pattern_kind: d.patternKind,
              })}
            </span>
            for {d.workspace === null
              ? "every workspace"
              : `workspace ${workspaces.labelOf(d.workspace)}`},
            {expiryPhrase(d.expiresAt)}
            {#if d.alsoClosed > 0}<span class="muted">
                · also closed {d.alsoClosed} other
              </span>{/if}
          </span>
          <button
            type="button"
            class="btn"
            aria-label="Undo: {decidedSentence(d, undefined, (id) =>
              workspaces.spokenLabelOf(id),
            )}"
            onclick={() => void flow?.undo(d)}
          >
            <Undo2 aria-hidden="true" size={16} />Undo
          </button>
        </li>
      {/each}
    </ul>
  </section>
{/if}

<DecisionFlow bind:this={flow} heading={() => heading} />
<Toast />

<style>
  .head {
    display: grid;
    gap: var(--space-1);
    margin-bottom: var(--space-4);
  }
  .title {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }
  .sub,
  .muted {
    margin: 0;
    color: var(--color-text-muted);
  }
  .full {
    margin: 0 0 var(--space-4);
    padding: var(--space-3) var(--space-4);
    background: var(--color-surface-raised);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  .group,
  .decided {
    margin-bottom: var(--space-4);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  /* An empty screen is plain words on the page, not a box. */
  .empty {
    padding-block: var(--space-4);
  }
  .empty h2,
  .empty p {
    margin: 0 0 var(--space-2);
  }
  .group-head {
    display: flex;
    /* The count drops below the domain before the domain is squeezed into breaking inside a label. */
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .group-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-inline-start: auto;
  }
  .domain {
    font-family: var(--font-mono);
    font-size: var(--text-md);
    overflow-wrap: anywhere;
  }
  .chip {
    padding: 0 var(--space-2);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-pill);
    font-size: var(--text-sm);
    color: var(--color-text);
    white-space: nowrap;
  }
  .chip.allow {
    color: var(--color-success);
    border-color: var(--color-success);
  }
  .chip.deny {
    color: var(--color-danger);
    border-color: var(--color-danger);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .decided h2 {
    padding: var(--space-3) var(--space-4);
    font-size: var(--text-md);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .decided li {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-4);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .decided li:last-child {
    border-bottom: 0;
  }
  .decided .what {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
