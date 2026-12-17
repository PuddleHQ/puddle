<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import type { Identity } from "#lib/identities/model.ts";
  import type { Preview } from "#lib/identities/preview.ts";
  import {
    directoryFor,
    withoutCredentials,
    type RowDraft,
    type RowProblems,
  } from "#lib/workspaces/repo-rows.ts";
  import "#lib/theme/controls.css";

  // The repositories of the new workspace, one line each, edited where they stand: the directory,
  // the Git identity and whether the workspace may push sit next to the repository, so nothing
  // needs an Edit button. A row from a folder on this computer also shows its path and its origin.
  // It changes each `row` in place; the list (order, clashes, focus) belongs to the form.
  let {
    rows,
    idBase,
    problems,
    identities,
    offered,
    shownIdentity,
    preview,
    disabled = false,
    onedit,
    onfolder,
    onremove,
    desktop,
    choosing = false,
  }: {
    rows: RowDraft[];
    /** Prefix of the field ids (`<idBase><key>-directory`, `-identity`, ...). */
    idBase: string;
    /** What is wrong with a row, by field. */
    problems: (row: RowDraft) => RowProblems;
    identities: readonly Identity[];
    /** The identities that cover a row's address. */
    offered: (row: RowDraft) => Identity[];
    /** What the identity select shows: its id, or "" for Auto. */
    shownIdentity: (row: RowDraft) => string;
    preview: (row: RowDraft) => Preview | undefined;
    disabled?: boolean;
    /** A field of the row was changed by the user. */
    onedit: (row: RowDraft) => void;
    /** Choose folder was pressed on a row. */
    onfolder?: (row: RowDraft) => void;
    onremove: (at: number) => void;
    desktop: boolean;
    choosing?: boolean;
  } = $props();

  const id = (row: RowDraft, part: string) => `${idBase}${row.key}-${part}`;

  /** `owner/name` on github.com, else the address without its scheme and `.git`. */
  function short(row: RowDraft): string {
    const address = withoutCredentials(row.url.trim());
    const bare = address
      .replace(/^[a-z][a-z0-9+.-]*:\/\//i, "")
      .replace(/\.git$/, "");
    if (row.source === "folder" && bare === "") return "";
    return bare.replace(/^github\.com\//i, "");
  }

  /** What names the row for a screen reader. */
  const label = (row: RowDraft): string => short(row) || row.localPath.trim();

  /** What Auto means for the row: the identity the form or the host will use. */
  function autoLabel(row: RowDraft): string {
    const who = preview(row)?.identity;
    return who ? `Auto: ${who.label}` : "Auto";
  }

  function blockWord(row: RowDraft): string | null {
    if (row.pushBlock === "archived") return "archived";
    return row.pushBlock === "read" ? "read only" : null;
  }
</script>

<table class="repos" aria-label="Repositories">
  <colgroup>
    <col />
    <col class="col-dir" />
    <col class="col-id" />
    <col class="col-push" />
    <col class="col-x" />
  </colgroup>
  <thead>
    <tr>
      <th scope="col">Repository</th>
      <th scope="col">Directory</th>
      <th scope="col">Identity</th>
      <th scope="col">Push</th>
      <th scope="col"><span class="visually-hidden">Remove</span></th>
    </tr>
  </thead>
  <tbody>
    {#each rows as row, at (row.key)}
      {@const mine = problems(row)}
      {@const shown = mine.localPath ?? mine.url ?? mine.directory}
      {@const view = preview(row)}
      {@const covers = offered(row)}
      <tr data-testid="repo-row" class:bad={!!shown}>
        <td class="address" data-label="Repository">
          {#if row.source === "folder"}
            <div class="folder">
              <div class="with-action">
                <input
                  id={id(row, "localPath")}
                  type="text"
                  class="input-fill"
                  autocomplete="off"
                  spellcheck="false"
                  placeholder="/home/you/project or C:\Users\you\project"
                  aria-label="Folder of the checkout"
                  bind:value={row.localPath}
                  oninput={() => onedit(row)}
                  {disabled}
                  aria-invalid={mine.localPath ? "true" : undefined}
                />
                {#if desktop}
                  <button
                    type="button"
                    class="btn"
                    data-testid="choose-folder"
                    disabled={choosing || disabled}
                    onclick={() => onfolder?.(row)}
                  >
                    Choose folder
                  </button>
                {/if}
              </div>
              <input
                id={id(row, "url")}
                type="text"
                class="input-wide"
                inputmode="url"
                autocomplete="off"
                spellcheck="false"
                placeholder="origin address (HTTPS, optional)"
                aria-label="Git repository (HTTPS, optional)"
                bind:value={row.url}
                oninput={() => {
                  row.listedBy = null;
                  row.pushBlock = null;
                  row.identity = null;
                  onedit(row);
                }}
                {disabled}
                aria-invalid={mine.url ? "true" : undefined}
              />
            </div>
          {:else}
            <span class="name mono" title={withoutCredentials(row.url.trim())}>
              {short(row)}
            </span>
          {/if}
        </td>
        <td data-label="Directory">
          <input
            id={id(row, "directory")}
            class="input-wide"
            type="text"
            autocomplete="off"
            spellcheck="false"
            aria-label="Directory of {label(row)}"
            placeholder={directoryFor({ ...row, directory: "" })}
            bind:value={row.directory}
            oninput={() => onedit(row)}
            {disabled}
            aria-invalid={mine.directory ||
            (row.source === "address" && mine.url)
              ? "true"
              : undefined}
          />
        </td>
        <td data-label="Identity">
          <select
            id={id(row, "identity")}
            class="input-wide"
            aria-label="Git identity of {label(row)}"
            value={shownIdentity(row)}
            {disabled}
            onchange={(event) => {
              row.identity = event.currentTarget.value;
            }}
          >
            <option value="">{autoLabel(row)}</option>
            {#if covers.length > 0}
              <optgroup label="Cover this repository">
                {#each covers as identity (identity.id)}
                  <option value={String(identity.id)}>
                    {identity.label}{identity.id === row.listedBy
                      ? " (listed this repository)"
                      : ""}
                  </option>
                {/each}
              </optgroup>
            {/if}
            {#if identities.length > covers.length}
              <optgroup label="Other identities">
                {#each identities.filter((i) => !covers.some((o) => o.id === i.id)) as identity (identity.id)}
                  <option value={String(identity.id)}>{identity.label}</option>
                {/each}
              </optgroup>
            {/if}
          </select>
        </td>
        <td data-label="Push">
          <label class="choice">
            <input
              type="checkbox"
              aria-label="Push to {label(row)}"
              bind:checked={row.push}
              disabled={disabled || !!row.pushBlock}
            />
            {blockWord(row) ?? "push"}
          </label>
        </td>
        <td class="x">
          <button
            type="button"
            class="btn remove"
            id={id(row, "remove")}
            aria-label="Remove repository {at + 1}"
            {disabled}
            onclick={() => onremove(at)}
          >
            ×
          </button>
        </td>
      </tr>
      {#if shown || (view && !view.covered)}
        <tr class="note">
          <td colspan="5">
            {#if mine.localPath}
              <p class="error" role="alert">{mine.localPath}</p>
            {/if}
            {#if mine.url}
              <p class="error" role="alert">{mine.url}</p>
            {/if}
            {#if mine.directory}
              <p class="error" role="alert">{mine.directory}</p>
            {/if}
            {#if view && !view.covered && !shown}
              <p class="warn">{view.text}</p>
            {/if}
          </td>
        </tr>
      {/if}
    {/each}
  </tbody>
</table>

<style>
  .repos {
    width: 100%;
    table-layout: fixed;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  .repos .col-dir {
    width: 24%;
  }
  .repos .col-id {
    width: 28%;
  }
  .repos .col-push {
    width: 6.5rem;
  }
  .repos .col-x {
    width: 3rem;
  }
  .repos th {
    text-align: left;
    font-weight: 600;
    color: var(--color-text-muted);
  }
  .repos th,
  .repos td {
    padding: var(--space-2);
    border-bottom: 1px solid var(--color-border-subtle);
    vertical-align: middle;
  }
  .repos tr:has(+ .note) td {
    border-bottom: 0;
    padding-bottom: 0;
  }
  .name {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .folder {
    display: grid;
    gap: var(--space-1);
  }
  .with-action {
    display: flex;
    gap: var(--space-2);
  }
  .choice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    white-space: nowrap;
  }
  .x {
    text-align: right;
  }
  .note td {
    padding-top: var(--space-1);
  }
  .error,
  .warn {
    margin: 0;
    font-size: var(--text-sm);
  }
  .error {
    color: var(--color-danger);
  }
  .warn {
    color: var(--color-warning);
  }
  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
  /* Too narrow for five columns: each row becomes a block of labelled fields. */
  @container (max-width: 40rem) {
    .repos,
    .repos tbody,
    .repos tr,
    .repos td {
      display: block;
    }
    .repos thead {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
    .repos td {
      border-bottom: 0;
    }
    .repos td[data-label]::before {
      content: attr(data-label);
      display: block;
      color: var(--color-text-muted);
    }
    .repos tr {
      border-bottom: 1px solid var(--color-border-subtle);
    }
    .repos .x {
      text-align: left;
    }
  }
</style>
