<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { onMount, tick } from "svelte";
  import { page } from "$app/state";
  import ArrowDown from "@lucide/svelte/icons/arrow-down";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import {
    coverageText,
    covering,
    type Identity,
  } from "#lib/identities/model.ts";
  import { parseRepoUrl, repoName } from "#lib/identities/repo.ts";
  import RepositoriesSection from "#lib/components/RepositoriesSection.svelte";
  import RepositoryAddress from "#lib/components/RepositoryAddress.svelte";
  import {
    pushBlock,
    pushBlockText,
    type PushBlock,
  } from "#lib/repos/model.ts";
  import { identities } from "#lib/stores/identities.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import {
    WorkspaceGitStore,
    type RepoRow,
  } from "#lib/stores/workspace-git.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { resolveRepoAddress } from "#lib/workspaces/model.ts";
  import "#lib/theme/controls.css";

  const id = $derived(page.params["id"] ?? "");
  const workspace = $derived(workspaces.list.find((w) => w.id === id));
  const wid = $derived(workspace?.id);
  const store = new WorkspaceGitStore();
  const fid = $props.id();

  let attachChoice = $state("");
  let identityProblem = $state<string | null>(null);
  let repoUrl = $state("");
  let newPull = $state(true);
  let newPush = $state(true);
  // What the picked repository's listing says stops a push to it; the Push box is off and greyed.
  let newPushBlock = $state<PushBlock | null>(null);
  let cloneNow = $state(true);
  let adding = $state(false);
  let repoProblem = $state<string | null>(null);
  let switchProblem = $state<string | null>(null);
  let rowProblem = $state<string | null>(null);
  let repoHeading = $state<HTMLElement>();

  onMount(() => identities.start());
  $effect(() => {
    if (wid) return store.start(wid);
  });

  /** The picked repository no longer stands: its block goes, and Push is back to ticked. */
  function clearPushBlock() {
    if (newPushBlock === null) return;
    newPushBlock = null;
    newPush = true;
  }

  const git = $derived(store.git);
  const attachedIds = $derived(git?.identities.map((i) => i.id) ?? []);
  const available = $derived(
    identities.identities.filter((i) => !attachedIds.includes(i.id)),
  );
  // Nothing to attach and nothing attached: the tab says what that means in one line and one
  // button, and shows no dropdown until there is something to choose.
  const noIdentity = $derived(
    identities.status === "ready" &&
      identities.identities.length === 0 &&
      (git?.identities.length ?? 0) === 0,
  );
  // The workspace's own repositories (its list), read as the repository table spells them.
  const listed = $derived(
    (workspace?.repositories ?? []).map((entry) => ({
      entry,
      parsed: parseRepoUrl(entry.url),
    })),
  );
  // Listed addresses Puddle could not read, so it listed no repository and chose no identity.
  const unreadable = $derived(
    git && git.identities.length === 0 && git.repos.length === 0
      ? listed.flatMap((l) => (l.parsed.ok ? [] : [{ ...l, parsed: l.parsed }]))
      : [],
  );
  // One entry for each listed repository that no identity on the workspace covers.
  const uncovered = $derived(
    git
      ? listed.flatMap((l) =>
          l.parsed.ok &&
          covering(git.identities, l.parsed.host, l.parsed.owner) === null
            ? [{ entry: l.entry, parsed: l.parsed }]
            : [],
        )
      : [],
  );

  async function attach(event: SubmitEvent) {
    event.preventDefault();
    identityProblem = null;
    const chosen = Number.parseInt(attachChoice, 10);
    if (Number.isNaN(chosen)) {
      identityProblem = "Pick an identity to add.";
      return;
    }
    const result = await store.attach(chosen);
    if (!result.ok) identityProblem = result.message;
    else attachChoice = "";
  }

  async function detach(identity: Identity) {
    identityProblem = null;
    const result = await store.detach(identity.id);
    if (!result.ok) identityProblem = result.message;
  }

  async function move(identity: Identity, by: -1 | 1) {
    identityProblem = null;
    const result = await store.moveIdentity(identity.id, by);
    if (!result.ok) identityProblem = result.message;
    await tick();
    const active = document.activeElement;
    if (
      !active ||
      active === document.body ||
      (active instanceof HTMLButtonElement && active.disabled)
    ) {
      document
        .querySelector(`[data-identity-id="${identity.id}"]`)
        ?.querySelector<HTMLElement>("[data-move]:not(:disabled)")
        ?.focus();
    }
  }

  async function setSwitch(
    which: "only_push_listed" | "only_pull_listed",
    on: boolean,
  ) {
    switchProblem = null;
    const result = await store.setSwitches({ [which]: on });
    if (!result.ok) switchProblem = result.message;
  }

  async function useDefault(which: "use_default_push" | "use_default_pull") {
    switchProblem = null;
    const result = await store.setSwitches({ [which]: true });
    if (!result.ok) switchProblem = result.message;
  }

  async function toggle(row: RepoRow, pull: boolean, push: boolean) {
    rowProblem = null;
    const result = await store.setToggles(row, pull, push);
    if (!result.ok) rowProblem = result.message;
  }

  async function removeRow(row: RepoRow) {
    rowProblem = null;
    const result = await store.removeRepo(row);
    if (!result.ok) {
      rowProblem = result.message;
      return;
    }
    toasts.push(`Removed ${repoName(row)} from the list.`);
    await tick();
    repoHeading?.focus();
  }

  async function addRepo(event: SubmitEvent) {
    event.preventDefault();
    repoProblem = null;
    // The create form's rules: `owner/repo` means GitHub, an SSH address means its HTTPS twin.
    const resolved = resolveRepoAddress(repoUrl);
    if ("message" in resolved) {
      repoProblem = resolved.message;
      document.getElementById(`${fid}-url`)?.focus();
      return;
    }
    const parsed = parseRepoUrl(resolved.url);
    if (!parsed.ok) {
      repoProblem = parsed.message;
      document.getElementById(`${fid}-url`)?.focus();
      return;
    }
    adding = true;
    try {
      const result = cloneNow
        ? await store.cloneRepo({
            url: resolved.url,
            pull: newPull,
            push: newPush,
            ...(newPushBlock ? { push_block: newPushBlock } : {}),
          })
        : await store.addRepo({
            host: parsed.host,
            owner: parsed.owner,
            repo: parsed.repo,
            pull: newPull,
            push: newPush,
            ...(newPushBlock ? { push_block: newPushBlock } : {}),
          });
      if (!result.ok) {
        repoProblem = result.message;
        document.getElementById(`${fid}-url`)?.focus();
        return;
      }
      toasts.push(
        cloneNow
          ? `Cloning ${repoName(parsed)}.`
          : `Listed ${repoName(parsed)}.`,
      );
      repoUrl = "";
      clearPushBlock();
    } finally {
      adding = false;
    }
  }
</script>

{#if git && workspace}
  <section aria-labelledby="{fid}-ids">
    <h2 id="{fid}-ids">Identities</h2>
    <p class="muted">
      Git requests from this workspace use the credential of the identity that
      covers the repository's owner. When a repository's remotes match several
      identities, the first one here is the commit author.
    </p>
    {#if !noIdentity}
      {#each unreadable as { entry, parsed } (entry.directory)}
        <p class="warn" role="status">
          Puddle couldn't read the address of {entry.directory}, so it listed no
          repository and chose no identity. {parsed.message} Add them here.
        </p>
      {/each}
      {#each uncovered as { entry, parsed } (entry.directory)}
        <p class="warn" role="status">
          No identity here covers {parsed.host}/{parsed.owner}, so a private
          clone or push of {entry.directory} will fail. Add one that covers it, or
          give an identity on the
          <a href="/identities">Identities page</a> that coverage.
        </p>
      {/each}
    {/if}
    {#if noIdentity}
      <p class="none">
        This workspace can read public repositories only.
        <a class="btn" href="/identities">Create an identity</a>
      </p>
    {:else if git.identities.length === 0}
      <p class="muted">
        No identity is on this workspace. Git requests go out without a sign-in,
        which works for public repositories only.
      </p>
    {:else}
      <ol class="ids" aria-label="Identities of {workspace.name}, in order">
        {#each git.identities as identity, index (identity.id)}
          <li data-identity-id={identity.id}>
            <div class="what">
              <b><a href="/identities/{identity.id}">{identity.label}</a></b>
              <span class="muted">
                {identity.author.name} &lt;{identity.author.email}&gt;
              </span>
              <span class="muted">
                {#if identity.credentials.length === 0}No credentials{:else}
                  {identity.credentials
                    .map((c) => `${c.host}: ${coverageText(c.covers, c.host)}`)
                    .join("; ")}{/if}
              </span>
            </div>
            <div class="acts">
              <button
                type="button"
                class="btn"
                data-move="up"
                aria-label="Move {identity.label} up"
                disabled={index === 0}
                onclick={() => move(identity, -1)}
              >
                <ArrowUp aria-hidden="true" size={16} />
              </button>
              <button
                type="button"
                class="btn"
                data-move="down"
                aria-label="Move {identity.label} down"
                disabled={index === git.identities.length - 1}
                onclick={() => move(identity, 1)}
              >
                <ArrowDown aria-hidden="true" size={16} />
              </button>
              <button
                type="button"
                class="btn"
                aria-label="Remove {identity.label} from {workspace.name}"
                onclick={() => detach(identity)}
              >
                Remove
              </button>
            </div>
          </li>
        {/each}
      </ol>
    {/if}
    {#if !noIdentity && available.length > 0}
      <form class="attach" onsubmit={attach} novalidate>
        <div class="field">
          <label for="{fid}-attach">Add an identity</label>
          <select
            id="{fid}-attach"
            disabled={available.length === 0}
            onchange={(e) => (attachChoice = e.currentTarget.value)}
            aria-describedby={identityProblem ? `${fid}-ids-error` : undefined}
          >
            <option value="" selected={attachChoice === ""}>
              {available.length === 0
                ? identities.identities.length === 0
                  ? "No identities yet"
                  : "Every identity is on this workspace"
                : "Choose\u2026"}
            </option>
            {#each available as identity (identity.id)}
              <option
                value={String(identity.id)}
                selected={attachChoice === String(identity.id)}
              >
                {identity.label}
              </option>
            {/each}
          </select>
        </div>
        <button type="submit" class="btn" disabled={available.length === 0}>
          Add identity
        </button>
      </form>
    {/if}
    {#if identityProblem}
      <p class="error" id="{fid}-ids-error" role="alert">{identityProblem}</p>
    {/if}
  </section>

  <RepositoriesSection {workspace} />

  <section aria-labelledby="{fid}-repos">
    <h2 id="{fid}-repos" tabindex="-1" bind:this={repoHeading}>
      Allowed repositories
    </h2>
    <div class="switches">
      <div class="switch">
        <label>
          <input
            type="checkbox"
            role="switch"
            checked={git.only_push_listed}
            onchange={(e) => {
              const next = e.currentTarget.checked;
              e.currentTarget.checked = git.only_push_listed;
              void setSwitch("only_push_listed", next);
            }}
          />
          Only push to allowed repositories
        </label>
        <p class="muted">
          {git.only_push_listed
            ? "A push is allowed only to a repository whose Push box is ticked. This checks Git pushes only: a token in the workspace can still change a repository through the GitHub API. Turning this off lets the workspace push to any repository its credential can write to, which is less safe."
            : "Off: a push may go to any repository the credential can write to, and the Push boxes change nothing."}
          {#if git.push_from === "default"}
            It follows the default for new workspaces.
          {:else}
            <button
              type="button"
              class="btn"
              aria-label="Use the default again for Only push to allowed repositories"
              onclick={() => void useDefault("use_default_push")}
            >
              Use the default again
            </button>
          {/if}
        </p>
      </div>
      <div class="switch">
        <label>
          <input
            type="checkbox"
            role="switch"
            checked={git.only_pull_listed}
            onchange={(e) => {
              const next = e.currentTarget.checked;
              e.currentTarget.checked = git.only_pull_listed;
              void setSwitch("only_pull_listed", next);
            }}
          />
          Only pull from allowed repositories
        </label>
        <p class="muted">
          {git.only_pull_listed
            ? "A fetch is allowed only from a repository whose Pull box is ticked."
            : "Off: a fetch may go to any repository the credential can read, and the Pull boxes change nothing."}
          {#if git.pull_from === "default"}
            It follows the default for new workspaces.
          {:else}
            <button
              type="button"
              class="btn"
              aria-label="Use the default again for Only pull from allowed repositories"
              onclick={() => void useDefault("use_default_pull")}
            >
              Use the default again
            </button>
          {/if}
        </p>
      </div>
    </div>
    {#if switchProblem}
      <p class="error" role="alert">{switchProblem}</p>
    {/if}

    {#if git.repos.length === 0}
      <p class="muted">
        No repository is listed.{git.only_push_listed
          ? " With Only push to allowed repositories on, nothing can be pushed."
          : ""}
      </p>
    {:else}
      <div class="wrap">
        <table aria-label="Repositories of {workspace.name}">
          <thead>
            <tr>
              <th scope="col">Repository</th>
              <th scope="col" class:inactive={!git.only_pull_listed}>Pull</th>
              <th scope="col" class:inactive={!git.only_push_listed}>Push</th>
              <th scope="col"><span class="visually-hidden">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {#each git.repos as row (row.id)}
              <tr data-repo-id={row.id}>
                <td class="mono name">{repoName(row)}</td>
                <td>
                  <input
                    type="checkbox"
                    aria-label="Pull {repoName(row)}"
                    checked={row.pull}
                    onchange={(e) => {
                      const next = e.currentTarget.checked;
                      e.currentTarget.checked = row.pull;
                      void toggle(row, next, row.push);
                    }}
                  />
                </td>
                <td>
                  <input
                    type="checkbox"
                    aria-label="Push {repoName(row)}"
                    checked={row.push}
                    disabled={!!row.push_block}
                    aria-describedby={row.push_block
                      ? `${fid}-push-block-${row.id}`
                      : undefined}
                    onchange={(e) => {
                      const next = e.currentTarget.checked;
                      e.currentTarget.checked = row.push;
                      void toggle(row, row.pull, next);
                    }}
                  />
                  {#if row.push_block}
                    <span class="muted note" id="{fid}-push-block-{row.id}">
                      {pushBlockText(row.push_block)}
                    </span>
                  {/if}
                </td>
                <td class="actions">
                  <button
                    type="button"
                    class="btn"
                    aria-label="Remove {repoName(row)} from the list"
                    onclick={() => removeRow(row)}
                  >
                    Remove
                  </button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
    {#if rowProblem}
      <p class="error" role="alert">{rowProblem}</p>
    {/if}

    <form class="add" onsubmit={addRepo} novalidate>
      <RepositoryAddress
        id="{fid}-url"
        bind:value={repoUrl}
        label="Add a repository"
        identities={identities.identities}
        error={repoProblem}
        hint="The list holds for Git over HTTPS and over SSH to GitHub, GitLab, Bitbucket and Azure DevOps. An address like `git@github.com:owner/repo.git` is listed as the same repository as its HTTPS address; owner/repo means GitHub."
        oninput={() => {
          repoProblem = null;
          clearPushBlock();
        }}
        onPick={(repo) => {
          repoUrl = repo.url;
          repoProblem = null;
          newPushBlock = pushBlock(repo);
          if (newPushBlock) newPush = false;
        }}
      />
      <div class="add-row">
        <label class="choice">
          <input type="checkbox" bind:checked={newPull} />Pull
        </label>
        <label class="choice">
          <input
            type="checkbox"
            bind:checked={newPush}
            disabled={newPushBlock !== null}
            aria-describedby={newPushBlock ? `${fid}-push-block` : undefined}
          />Push
        </label>
        <label class="choice">
          <input type="checkbox" bind:checked={cloneNow} />Clone immediately
        </label>
        <button type="submit" class="btn" disabled={adding}>
          Allow repository
        </button>
      </div>
    </form>
    {#if newPushBlock}
      <p class="muted note" id="{fid}-push-block">
        {pushBlockText(newPushBlock)}
      </p>
    {/if}
    <p class="muted note">
      With Clone immediately on, Puddle clones the repository into the running
      workspace now and lists it. Off, it only lists the repository, so Git may
      use it; the code is not fetched.
    </p>
  </section>

  <p class="muted note">
    Credentials stay on this computer: Puddle adds them to Git requests (over
    HTTPS, or over SSH to a Git host Puddle serves) as they leave the workspace,
    and the workspace never holds them. Opening the workspace in desktop VS Code
    is different: code in it can then read the editor's own secrets, including a
    signed-in GitHub token, so only attach workspaces you trust. Isolated VS
    Code keeps the workspace isolated.
  </p>
{:else if store.status === "failed"}
  <p class="muted">Couldn't read the Git settings yet. Trying again.</p>
{:else}
  <p class="muted">Loading Git settings&hellip;</p>
{/if}

<style>
  section {
    max-width: var(--page-reading-width);
    display: grid;
    gap: var(--space-3);
    margin-bottom: var(--space-6);
  }
  h2 {
    font-size: var(--text-lg);
  }
  h2:focus {
    outline: none;
  }
  p {
    margin: 0;
  }
  .muted {
    color: var(--color-text-muted);
  }
  .note {
    max-width: var(--page-reading-width);
    font-size: var(--text-sm);
  }
  .none {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
    margin: 0;
  }
  .warn {
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--color-warning);
    border-radius: var(--radius-md);
    color: var(--color-text);
  }
  .error {
    color: var(--color-danger);
    font-size: var(--text-sm);
  }
  .ids {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .ids li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-3);
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  .what {
    display: grid;
    gap: var(--space-1);
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    gap: var(--space-2);
  }
  .attach {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-3);
  }
  .add {
    display: grid;
    gap: var(--space-3);
  }
  .add-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-3);
  }
  .add :global(.field > label) {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }
  .field {
    display: grid;
    gap: var(--space-1);
  }
  .field label {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
  }

  .choice {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--control-size);
  }
  .switches {
    display: grid;
    gap: var(--space-3);
  }
  .switch label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    font-weight: 600;
  }
  .wrap {
    overflow-x: auto;
    background: var(--color-surface);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  th,
  td {
    padding: var(--space-1) var(--space-3);
    text-align: start;
    border-bottom: 1px solid var(--color-border-subtle);
    vertical-align: middle;
  }
  tbody tr:last-child td {
    border-bottom: 0;
  }
  th.inactive {
    color: var(--color-text-muted);
    font-weight: 400;
  }
  .name {
    overflow-wrap: anywhere;
  }
  .actions {
    text-align: end;
  }
</style>
