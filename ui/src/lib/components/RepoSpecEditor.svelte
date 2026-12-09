<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import RepositoryAddress from "./RepositoryAddress.svelte";
  import type { Identity } from "#lib/identities/model.ts";
  import type { Preview } from "#lib/identities/preview.ts";
  import { pushBlockText, type RepoView } from "#lib/repos/model.ts";
  import {
    directoryFor,
    type RowDraft,
    type RowProblems,
  } from "#lib/workspaces/repo-rows.ts";
  import "#lib/theme/controls.css";

  // The fields that say how one repository is cloned into a workspace: where the code comes from,
  // its address, the directory, the Git identity and whether the workspace may push. The create
  // form opens it for one table row at a time; the Git page's add-repository dialog reuses it.
  // It changes `row` in place and leaves everything about the list (clashes, order, focus) to the
  // owner, which hears of a change through `onedit`.
  let {
    row = $bindable(),
    idBase,
    errors = {},
    identities,
    offered,
    selected,
    preview,
    mayUseFolders,
    desktop,
    choosing = false,
    onedit,
    onleave,
    onfolder,
    onpick,
  }: {
    row: RowDraft;
    /** Prefix of the field ids (`<idBase>-url`, `-directory`, ...). */
    idBase: string;
    /** What the owner knows is wrong with each field, shown under it. */
    errors?: RowProblems;
    /** Every identity the user has. */
    identities: Identity[];
    /** The ones that cover this row's address. */
    offered: Identity[];
    /** The identity the select shows: its id, or "" for Let Puddle choose. */
    selected: string;
    /** What the host will use for this row, when the address names a repository. */
    preview?: Preview | undefined;
    /** Whether a checkout on this computer may be the source. */
    mayUseFolders: boolean;
    /** Whether the folder dialog exists (the desktop app). */
    desktop: boolean;
    /** The folder dialog is open. */
    choosing?: boolean;
    /** Any field was changed by the user: the owner drops the errors it showed. */
    onedit?: () => void;
    /** The address field was left. */
    onleave?: () => void;
    /** Choose folder was pressed. */
    onfolder?: () => void;
    /** A repository was picked from the picker's listing. */
    onpick?: (
      repo: Pick<RepoView, "url" | "archived" | "role">,
      by: number | null,
    ) => void;
  } = $props();

  const id = (part: string) => `${idBase}-${part}`;
</script>

<div class="spec">
  <div class="source" role="radiogroup" aria-label="Where the code comes from">
    <label>
      <input
        type="radio"
        name={id("source")}
        value="address"
        bind:group={row.source}
        onchange={() => onedit?.()}
        data-testid="source-address"
      />
      Clone from an address
    </label>
    {#if mayUseFolders}
      <label>
        <input
          type="radio"
          name={id("source")}
          value="folder"
          bind:group={row.source}
          onchange={() => onedit?.()}
          data-testid="source-folder"
        />
        From a folder on this computer
      </label>
    {/if}
  </div>

  {#if row.source === "folder"}
    <div class="field">
      <label for={id("localPath")}>Folder of the checkout</label>
      <div class="with-action">
        <input
          class="input-fill"
          id={id("localPath")}
          type="text"
          autocomplete="off"
          spellcheck="false"
          placeholder="/home/you/project or C:\Users\you\project"
          bind:value={row.localPath}
          oninput={() => onedit?.()}
          aria-invalid={errors.localPath ? "true" : undefined}
          aria-describedby={errors.localPath
            ? id("localPath-error")
            : id("localPath-hint")}
        />
        {#if desktop}
          <button
            type="button"
            class="btn"
            data-testid="choose-folder"
            disabled={choosing}
            onclick={() => onfolder?.()}
          >
            Choose folder
          </button>
        {/if}
      </div>
      {#if errors.localPath}
        <p class="error" id={id("localPath-error")} role="alert">
          {errors.localPath}
        </p>
      {:else}
        <p class="hint" id={id("localPath-hint")}>
          Puddle copies your commits and branches from the .git folder.
          Uncommitted changes, untracked files such as .env, and hooks stay on
          this computer.
        </p>
      {/if}
    </div>
  {/if}

  <RepositoryAddress
    id={id("url")}
    bind:value={row.url}
    label={row.source === "folder"
      ? "Git repository (HTTPS, optional)"
      : "Git repository (HTTPS)"}
    {identities}
    error={errors.url ?? null}
    hint={row.source === "folder"
      ? "Left empty, the checkout's own origin is used. An SSH origin on GitHub, GitLab, Bitbucket or Azure DevOps is turned into its HTTPS address; for any other host, give the HTTPS address here."
      : "An HTTPS URL, owner/repo for GitHub, or an SSH address of GitHub, GitLab, Bitbucket or Azure DevOps (git@github.com:you/project.git); the repository is cloned over HTTPS."}
    picker={row.source === "address"}
    oninput={() => {
      row.listedBy = null;
      row.pushBlock = null;
      row.identity = null;
      onedit?.();
    }}
    onblur={() => onleave?.()}
    onPick={(repo, by) => onpick?.(repo, by)}
  />

  <div class="field">
    <label for={id("directory")}>Directory</label>
    <input
      id={id("directory")}
      type="text"
      autocomplete="off"
      spellcheck="false"
      placeholder={directoryFor({ ...row, directory: "" })}
      bind:value={row.directory}
      oninput={() => onedit?.()}
      aria-invalid={errors.directory ? "true" : undefined}
      aria-describedby={errors.directory
        ? id("directory-error")
        : id("directory-hint")}
    />
    {#if errors.directory}
      <p class="error" id={id("directory-error")} role="alert">
        {errors.directory}
      </p>
    {:else}
      <p class="hint" id={id("directory-hint")}>
        The folder it is cloned into, on the workspace's disk. It follows the
        address until you type one.
      </p>
    {/if}
  </div>

  <div class="field">
    <label for={id("identity")}>Git identity</label>
    <select
      id={id("identity")}
      value={selected}
      aria-describedby={preview ? id("identity-preview") : undefined}
      onchange={(event) => {
        row.identity = event.currentTarget.value;
      }}
    >
      <option value="">Let Puddle choose</option>
      {#if offered.length > 0}
        <optgroup label="Cover this repository">
          {#each offered as identity (identity.id)}
            <option value={String(identity.id)}>
              {identity.label}{identity.id === row.listedBy
                ? " (listed this repository)"
                : ""}
            </option>
          {/each}
        </optgroup>
      {/if}
      {#if identities.length > offered.length}
        <optgroup label="Other identities">
          {#each identities.filter((i) => !offered.some((o) => o.id === i.id)) as identity (identity.id)}
            <option value={String(identity.id)}>{identity.label}</option>
          {/each}
        </optgroup>
      {/if}
    </select>
    {#if preview}
      <p
        class="hint"
        class:warn={!preview.covered}
        id={id("identity-preview")}
        aria-live="polite"
      >
        {preview.text}
      </p>
    {/if}
  </div>

  <div class="boxes">
    <label class="choice">
      <input
        type="checkbox"
        bind:checked={row.push}
        disabled={!!row.pushBlock}
        aria-describedby={id("boxes-hint")}
      />
      Push
    </label>
  </div>
  <p class="hint" id={id("boxes-hint")}>
    The workspace can always fetch from this repository. Push says whether it
    may also send to it. You can change that later on its Git tab.
    {#if row.pushBlock}{pushBlockText(row.pushBlock)}{/if}
  </p>
</div>

<style>
  .spec,
  .field {
    display: grid;
    gap: var(--space-2);
  }
  .field {
    gap: var(--space-1);
  }
  .field > label,
  .choice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .field > label {
    font-weight: 600;
  }
  .hint,
  .error {
    margin: 0;
    font-size: var(--text-sm);
  }
  .hint {
    color: var(--color-text-muted);
  }
  .error {
    color: var(--color-danger);
  }
  .warn {
    color: var(--color-warning);
  }
  .boxes,
  .source {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
  }
  .source label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-size);
  }
  .with-action {
    display: flex;
    gap: var(--space-2);
    align-items: stretch;
  }
  .boxes .choice {
    min-height: var(--control-size);
  }
  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
