<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { untrack } from "svelte";
  import type { Identity } from "#lib/identities/model.ts";
  import type { RepoView } from "#lib/repos/model.ts";
  import { resolveRepoAddress } from "#lib/workspaces/model.ts";
  import RepoPicker from "./RepoPicker.svelte";

  // The repository address field every "add a repository" form shares: the label and the address
  // box, the refusal or the hint under it (an `owner/repo` shorthand says which address it means),
  // and the search over the repositories the identities reach. The form owns the checks; this only
  // shows `error` and takes what is typed or picked.
  let {
    id,
    value = $bindable(""),
    label,
    identities,
    error = null,
    hint,
    picker = true,
    oninput = undefined,
    onblur = undefined,
    onPick,
  }: {
    /** The address input's id; the refusal is `<id>-error` and the hint `<id>-hint`. */
    id: string;
    value?: string;
    label: string;
    identities: readonly Identity[];
    /** The refusal to show now, or `null`. */
    error?: string | null;
    /**
     * What the field accepts, shown while there is no refusal and no shorthand to expand. An
     * address in `backticks` shows as code, which breaks anywhere so it never pushes the page wide.
     */
    hint: string;
    /** Whether the "Choose from your repositories" search shows. */
    picker?: boolean;
    oninput?: () => void;
    onblur?: () => void;
    onPick: (repo: RepoView, listedBy: number | null) => void;
  } = $props();

  // Whether the row had no address when it opened: decided once, so typing does not move the list.
  const startsEmpty = untrack(() => value.trim() === "");
  const resolved = $derived(resolveRepoAddress(value));
  const willClone = $derived(
    "url" in resolved && resolved.url !== value.trim()
      ? `Will clone ${resolved.url}`
      : null,
  );
  const hintParts = $derived(
    (willClone ?? hint)
      .split(/`([^`]+)`/)
      .map((text, i) => ({ text, code: i % 2 === 1 })),
  );
</script>

{#snippet addressField()}
  <div class="field">
    <label for={id}>{label}</label>
    <input
      {id}
      type="text"
      inputmode="url"
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
      placeholder="https://github.com/you/project.git"
      bind:value
      {oninput}
      {onblur}
      aria-invalid={error ? "true" : undefined}
      aria-describedby={error ? `${id}-error` : `${id}-hint`}
    />
    {#if error}
      <p class="error" id="{id}-error" role="alert">{error}</p>
    {:else}
      <p class="hint" id="{id}-hint" aria-live="polite">
        {#each hintParts as part, i (i)}{#if part.code}<code>
              {part.text}
            </code>{:else}{part.text}{/if}{/each}
      </p>
    {/if}
  </div>
{/snippet}

<!-- The list comes first when the row has no address yet: choosing is the way in, typing the other. -->
{#if picker && startsEmpty}
  <RepoPicker {identities} {onPick} startOpen />
  {@render addressField()}
{:else}
  {@render addressField()}
  {#if picker}
    <RepoPicker {identities} {onPick} />
  {/if}
{/if}

<style>
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .hint,
  .error {
    margin: 0;
    font-size: var(--text-sm);
  }
  .hint {
    color: var(--color-text-muted);
  }
  .hint code {
    font: inherit;
    overflow-wrap: anywhere;
  }
  .error {
    color: var(--color-danger);
  }
</style>
