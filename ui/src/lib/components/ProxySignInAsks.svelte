<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { guarded, settled } from "#lib/decision/settled.ts";
  import RefusedClick from "./RefusedClick.svelte";
  import "#lib/theme/controls.css";

  let {
    hosts,
    onAnswer,
  }: {
    /** Proxy hosts the network announced that wait for the answer. */
    hosts: readonly string[];
    onAnswer: (host: string, allow: boolean) => void;
  } = $props();

  // Each question counts a click only after it has stood still for half a second.
  const refused = $state<Record<string, number>>({});
  const answer = (event: MouseEvent, host: string, allow: boolean) => {
    const item = (event.currentTarget as HTMLElement).closest<HTMLElement>(
      "li.ask",
    );
    if (settled(item)) onAnswer(host, allow);
  };
</script>

<section class="asks" aria-labelledby="proxy-asks-h">
  <h2 id="proxy-asks-h">Proxy sign-in</h2>
  <ul>
    {#each hosts as host (host)}
      <li
        class="ask"
        data-proxy-host={host}
        use:guarded={{
          onRefuse: () => (refused[host] = (refused[host] ?? 0) + 1),
        }}
      >
        <p class="what">
          Sign in to the proxy <b class="mono host">{host}</b> with your Windows account?
        </p>
        <div class="acts">
          <button
            type="button"
            class="btn allow"
            aria-label="Allow signing in to {host}"
            onclick={(e) => answer(e, host, true)}
          >
            Allow
          </button>
          <button
            type="button"
            class="btn deny"
            aria-label="Deny signing in to {host}"
            onclick={(e) => answer(e, host, false)}
          >
            Deny
          </button>
        </div>
        <RefusedClick count={refused[host] ?? 0} />
      </li>
    {/each}
  </ul>
</section>

<style>
  .asks {
    margin-bottom: var(--space-4);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
    max-width: 64rem;
  }
  h2 {
    margin: 0;
    font-size: var(--text-md);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .ask {
    display: grid;
    gap: var(--space-2);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--color-border-subtle);
  }
  .ask:last-child {
    border-bottom: 0;
  }
  p {
    margin: 0;
  }
  .what {
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
