<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount } from "svelte";
  import { imageDownload as defaultStore } from "#lib/stores/image-download.svelte.ts";
  import type { ImageDownload } from "#lib/stores/image-download.svelte.ts";
  import { byteCountText } from "#lib/workspaces/model.ts";
  import "#lib/theme/controls.css";

  let { store = defaultStore }: { store?: ImageDownload } = $props();

  onMount(() => store.start());

  const d = $derived(store.download);
  const count = $derived(
    d.bytes_done === null
      ? null
      : byteCountText({ done: d.bytes_done, total: d.bytes_total }),
  );
  const label = $derived(
    d.state === "unpacking" ? "Preparing the image" : "Downloading the image",
  );
</script>

<section class="step" aria-label="Workspace image">
  {#if store.running}
    <p class="line" role="status">
      <b>{label}</b>
      {#if count}<span class="muted">{count}</span>{/if}
    </p>
    {#if store.share !== null}
      <progress class="bar" max="100" value={store.share} aria-label={label}
      ></progress>
    {/if}
    <button type="button" class="btn" onclick={() => void store.cancel()}>
      Cancel
    </button>
  {:else if d.state === "ready"}
    <p class="line" role="status">
      The workspace image is downloaded. Your first workspace starts faster.
    </p>
  {:else}
    <p class="line">
      The first workspace downloads its image once, which can take a few
      minutes.
    </p>
    {#if d.state === "failed"}
      <p class="line failed" role="alert">
        The download stopped{d.reason ? `: ${d.reason}` : ""}. Starting it again
        continues where it stopped.
      </p>
    {/if}
    <button type="button" class="btn" onclick={() => void store.begin()}>
      Download the workspace image now
    </button>
    <p class="muted note">
      This fetches the image from its registry; nothing downloads until you
      click.
    </p>
  {/if}
  {#if store.problem}
    <p class="line failed" role="alert">{store.problem}</p>
  {/if}
</section>

<style>
  .step {
    display: grid;
    justify-items: start;
    gap: var(--space-2);
    margin: 0;
  }
  .line,
  .note {
    margin: 0;
  }
  .muted {
    color: var(--color-text-muted);
  }
  .note {
    font-size: var(--text-sm);
  }
  .failed {
    color: var(--color-danger);
  }
  .bar {
    width: min(20rem, 100%);
    height: 0.4rem;
  }
</style>
