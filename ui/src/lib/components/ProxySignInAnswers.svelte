<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import {
    proxySignInQuestions,
    type ProxySignInQuestionsStore,
  } from "#lib/stores/proxy-sign-in-questions.svelte.ts";
  import "#lib/theme/controls.css";

  // The answers to "sign in to the proxy <host> with your Windows account?" for proxies the network
  // announced. The question is asked in the inbox; here an answer is reviewed and taken back.
  let { store = proxySignInQuestions }: { store?: ProxySignInQuestionsStore } =
    $props();
  let failure = $state<string | null>(null);

  $effect(() => store.start());

  async function forget(host: string) {
    failure = null;
    const result = await store.forget(host);
    if (!result.ok) failure = result.message;
  }
</script>

{#if store.status === "failed"}
  <div role="alert">
    <p class="muted">Couldn't read the Windows sign-in answers.</p>
    {#if store.reason}<p class="error">{store.reason}</p>{/if}
  </div>
{:else if store.status === "ready" && store.answers.length > 0}
  <h3>Windows sign-in</h3>
  <p class="desc">Removing an answer asks again at the next sign-in.</p>
  <ul class="list" aria-label="Windows sign-in answers">
    {#each store.answers as answer (answer.host)}
      <li>
        <span class="mono">{answer.host}</span>
        <span class="muted">{answer.allow ? "Allowed" : "Denied"}</span>
        <button
          type="button"
          class="btn"
          aria-label="Remove the answer for {answer.host}"
          onclick={() => forget(answer.host)}
        >
          Remove
        </button>
      </li>
    {/each}
  </ul>
  {#if failure}<p class="error" role="alert">{failure}</p>{/if}
{/if}

<style>
  .list {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .list li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }
  .mono {
    overflow-wrap: anywhere;
  }
  .desc,
  .muted {
    margin: 0;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .error {
    margin: 0;
    color: var(--color-danger);
  }
</style>
