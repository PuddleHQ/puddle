<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import {
    checkHosts,
    hostList,
    type HostCheck,
    type RepositoryHost,
  } from "#lib/workspaces/hosts.ts";

  // Under the repository addresses of a form: an info box naming the hosts the create will allow
  // for the workspace, and an error box naming the rule that blocks one. `blocked` tells the form
  // to grey out its button. The answer is asked for 120 ms after the typing stops and a line says it is pending.
  let {
    urls,
    workspace = undefined,
    check = checkHosts,
    onBlocked = undefined,
    delay = 120,
  }: {
    urls: readonly string[];
    workspace?: string | undefined;
    check?: HostCheck;
    onBlocked?: (blocked: boolean) => void;
    delay?: number;
  } = $props();

  let hosts = $state<RepositoryHost[]>([]);
  let pending = $state(false);

  // The notes sit at the end of a scrollable dialog. When the answer drops a line (a row removed,
  // an address edited) the dialog's scroll position clamps and every row above moves down with
  // it, so a press that began on a row's button ends on nothing. The slot therefore never gets
  // shorter than the tallest it has been: a late answer can grow it, never move what is above.
  let slotHeight = $state(0);
  let held = $state(0);
  $effect(() => {
    if (slotHeight > held) held = slotHeight;
  });

  const wanted = $derived(
    urls.map((u) => u.trim()).filter((u) => u.startsWith("https://")),
  );
  const key = $derived(JSON.stringify(wanted));

  $effect(() => {
    const asked: string[] = JSON.parse(key);
    if (asked.length === 0) {
      hosts = [];
      pending = false;
      return;
    }
    let live = true;
    pending = true;
    const timer = setTimeout(async () => {
      try {
        const answer = await check(asked, workspace);
        if (live) hosts = answer ?? [];
      } catch {
        // A failed check keeps the last answer: clearing it would lift a "blocked" box.
      } finally {
        if (live) pending = false;
      }
    }, delay);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });

  const fresh = $derived(hosts.filter((h) => h.state === "new"));
  const refused = $derived(hosts.filter((h) => h.state === "blocked"));
  $effect(() => {
    onBlocked?.(refused.length > 0);
  });
</script>

<div
  class="slot"
  class:held={held > 0}
  style:min-height={held > 0 ? `${held}px` : undefined}
  bind:clientHeight={slotHeight}
>
  {#each refused as host (host.host)}
    <p class="error" role="alert" data-testid="hosts-blocked">
      {host.blocked_by ?? `${host.host} is blocked by a rule.`}
    </p>
  {/each}
  {#if pending && fresh.length === 0 && refused.length === 0}
    <p class="hint" data-testid="hosts-pending" aria-live="polite">
      Checking the repository hosts...
    </p>
  {/if}
  {#if fresh.length > 0}
    <p class="hint" data-testid="hosts-new">
      Creating this allows {hostList(fresh.map((h) => h.host))} for this workspace,
      so the clone does not wait for you. You can remove the rule on the Rules screen.
    </p>
  {/if}
</div>

<style>
  .slot {
    display: grid;
    gap: var(--space-4);
    align-content: start;
  }
  .slot:not(.held):empty {
    display: none;
  }
</style>
