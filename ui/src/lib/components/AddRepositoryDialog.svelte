<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { covering, type Identity } from "#lib/identities/model.ts";
  import { previewIdentity } from "#lib/identities/preview.ts";
  import { parseRepoUrl } from "#lib/identities/repo.ts";
  import { matchingUrl, pushBlock, type RepoView } from "#lib/repos/model.ts";
  import {
    identities as identityStore,
    type IdentitiesStore,
  } from "#lib/stores/identities.svelte.ts";
  import type { AddRepository } from "#lib/stores/checkouts.svelte.ts";
  import { resolveRepoAddress } from "#lib/workspaces/model.ts";
  import {
    directoryFor,
    directoryProblem,
    newRow,
    sameRepositoryKey,
    type RowDraft,
  } from "#lib/workspaces/repo-rows.ts";
  import type { HostCheck } from "#lib/workspaces/hosts.ts";
  import { tick } from "svelte";
  import FormDialog from "./FormDialog.svelte";
  import RepositoryHostsNotice from "./RepositoryHostsNotice.svelte";
  import RepoList from "./RepoList.svelte";
  import ChosenRepos from "./ChosenRepos.svelte";

  // "Add repository": the create form's repository list and its chosen row, for a running workspace. The checks are the
  // create form's, plus the two a running workspace adds: the directory may not exist on the disk
  // yet, and the repository may not already be on the list. `onSubmit` returns the service's
  // refusal as text, or `null` when the clone started (the dialog then closes).
  let {
    open = $bindable(false),
    entries,
    onDisk,
    identities = identityStore,
    onSubmit,
    workspace = undefined,
    hostCheck = undefined,
  }: {
    open?: boolean;
    /** The list's entries: their directories and addresses are taken. */
    entries: readonly { url: string; directory: string }[];
    /** The directories of the checkouts the listing found: taken too. */
    onDisk: readonly string[];
    identities?: Pick<IdentitiesStore, "identities" | "ensureLoaded">;
    onSubmit: (body: AddRepository) => Promise<string | null>;
    /** The workspace the repository is for, so its own rules count for the host check. */
    workspace?: string;
    /** For tests: the host check. */
    hostCheck?: HostCheck;
  } = $props();
  let hostBlocked = $state(false);

  const id = $props.id();
  /** The chosen repository, or `null` until one is picked or typed. */
  let chosen = $state<RowDraft | null>(null);
  const blank = newRow(0);
  const row = $derived(chosen ?? blank);
  let pull = $state(true);
  let touched = $state(false);
  let refusal = $state<string | null>(null);
  let busy = $state(false);

  let wasOpen = false;
  /** Counts the openings: an answer from an earlier one must not touch the dialog's current one. */
  let opening = 0;
  $effect(() => {
    if (open && !wasOpen) {
      opening += 1;
      busy = false;
      chosen = null;
      pull = true;
      touched = false;
      refusal = null;
      void identities.ensureLoaded();
    }
    wasOpen = open;
  });

  const resolved = $derived(resolveRepoAddress(row.url));
  /** The https:// address the field means, or what was typed while it names none. */
  const address = $derived("url" in resolved ? resolved.url : row.url.trim());
  const offered = $derived<Identity[]>(
    matchingUrl(identities.identities, address, row.listedBy),
  );
  const chosenForYou = $derived.by(() => {
    const parsed = parseRepoUrl(address);
    if (!parsed.ok || offered.length === 0) return null;
    const listed = offered.find((i) => i.id === row.listedBy);
    return (listed ?? covering(offered, parsed.host, parsed.owner))?.id ?? null;
  });
  const selected = $derived(row.identity ?? String(chosenForYou ?? ""));
  const preview = $derived.by(() => {
    const parsed = parseRepoUrl(address);
    if (!parsed.ok) return undefined;
    return previewIdentity(
      identities.identities,
      [],
      selected === "" ? null : Number(selected),
      parsed.host,
      parsed.owner,
    );
  });

  const target = $derived(directoryFor(row));
  const urlProblem = $derived.by(() => {
    if (chosen === null)
      return "Enter the repository's address, such as owner/repo or https://github.com/owner/repo.";
    if ("message" in resolved) return resolved.message;
    const key = sameRepositoryKey(row.url);
    const same = entries.find((e) => sameRepositoryKey(e.url) === key);
    return same
      ? `This repository is already on the list, as ${same.directory}.`
      : null;
  });
  const directoryError = $derived.by(() => {
    const typed = row.directory.trim();
    const bad = typed === "" ? null : directoryProblem(typed);
    if (bad) return bad;
    if (entries.some((e) => e.directory === target))
      return `${target} is already on the list. Use another directory.`;
    if (onDisk.includes(target))
      return `${target} already exists in the workspace: use another directory, or "Manage this" on that checkout.`;
    return null;
  });
  const shownUrl = $derived(chosen === null && !touched ? null : urlProblem);
  const shownDirectory = $derived(touched ? directoryError : null);
  const chosenKeys = $derived(
    new Set(chosen ? [sameRepositoryKey(chosen.url) ?? ""] : []),
  );

  async function pick(
    repo: Pick<RepoView, "url" | "archived" | "role">,
    by: number | null,
  ) {
    const next = newRow(0, repo.url);
    next.listedBy = by;
    next.pushBlock = pushBlock(repo);
    if (next.pushBlock) next.push = false;
    chosen = next;
    refusal = null;
    await tick();
    document.getElementById(`${id}-r0-directory`)?.focus();
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    touched = true;
    if (urlProblem || directoryError) {
      document
        .getElementById(urlProblem ? "new-ws-search" : `${id}-r0-directory`)
        ?.focus();
      return;
    }
    busy = true;
    const mine = opening;
    try {
      const typed = row.directory.trim();
      const answer = await onSubmit({
        kind: "clone",
        url: address,
        ...(typed === "" ? {} : { directory: typed }),
        ...(selected === "" ? {} : { identity_id: Number(selected) }),
        pull,
        push: row.push,
        ...(row.pushBlock ? { push_block: row.pushBlock } : {}),
      });
      if (mine !== opening) return;
      refusal = answer;
      if (answer === null) open = false;
    } finally {
      if (mine === opening) busy = false;
    }
  }
</script>

<FormDialog bind:open title="Add repository">
  <form onsubmit={submit} novalidate>
    <RepoList
      identities={identities.identities}
      chosen={chosenKeys}
      onpick={pick}
      onadd={(url) => pick({ url, archived: false, role: "unknown" }, null)}
      onunpick={() => (chosen = null)}
    />
    {#if shownUrl && chosen === null}
      <p class="error" role="alert">{shownUrl}</p>
    {/if}
    {#if chosen}
      <ChosenRepos
        rows={[chosen]}
        idBase="{id}-r"
        problems={() => ({
          ...(shownUrl ? { url: shownUrl } : {}),
          ...(shownDirectory ? { directory: shownDirectory } : {}),
        })}
        identities={identities.identities}
        offered={() => offered}
        shownIdentity={(r) => r.identity ?? ""}
        preview={() => preview}
        desktop={false}
        onedit={() => (refusal = null)}
        onfolder={() => {}}
        onremove={() => (chosen = null)}
      />
    {/if}

    <div class="boxes">
      <label class="choice">
        <input type="checkbox" bind:checked={pull} />
        Pull
      </label>
    </div>

    {#if refusal}<p class="error" role="alert">{refusal}</p>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={() => (open = false)}>
        Cancel
      </button>
      <button type="submit" class="btn primary" disabled={busy || hostBlocked}>
        Clone
      </button>
    </div>

    <!-- Below the buttons, so its late answer cannot move the button under a press. -->
    <RepositoryHostsNotice
      urls={[address]}
      {workspace}
      {...hostCheck ? { check: hostCheck } : {}}
      onBlocked={(b) => (hostBlocked = b)}
    />
  </form>
</FormDialog>

<style>
  .error {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--color-danger);
  }
  .boxes {
    display: flex;
    gap: var(--space-4);
  }
  .boxes .choice {
    min-height: var(--control-size);
  }
</style>
