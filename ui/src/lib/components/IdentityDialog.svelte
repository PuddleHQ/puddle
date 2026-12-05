<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { tick, untrack } from "svelte";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import {
    authorDiffers,
    authorFill,
    credentialChip,
    describeSource,
    authorProblem,
    identityProblem,
    labelProblem,
    type AccountProfile,
    type Coverage,
    type CredentialDraft,
    type Identity,
    type Source,
  } from "#lib/identities/model.ts";
  import type { IdentitiesStore } from "#lib/stores/identities.svelte.ts";
  import CoverageEditor from "./CoverageEditor.svelte";
  import CredentialEditor from "./CredentialEditor.svelte";
  import FormDialog from "./FormDialog.svelte";

  // Makes an identity or changes one: its name, the author Git writes into commits and its
  // credentials. Nothing reaches the service until Save; a token pasted while the dialog is open
  // is kept at once (it has to go somewhere) and removed again if the identity is not saved.
  let {
    open = $bindable(false),
    mode,
    identity = null,
    store,
    onSaved,
  }: {
    open?: boolean;
    mode: "create" | "edit";
    identity?: Identity | null;
    store: IdentitiesStore;
    onSaved: (identity: Identity) => void;
  } = $props();

  const id = $props.id();
  let label = $state("");
  let name = $state("");
  let email = $state("");
  let credentials = $state.raw<CredentialDraft[]>([]);
  let adding = $state(false);
  /** The credential whose coverage is being changed; its token stays where it is. */
  let changing = $state.raw<CredentialDraft | null>(null);
  /** What the Git host said of the account being added: offered for the author, never forced. */
  let offered = $state.raw<AccountProfile | null>(null);
  let problem = $state<{
    field: "label" | "name" | "email" | "form";
    message: string;
  } | null>(null);
  // A refusal of a field that holds something shows as it is typed; an empty field waits for Save.
  const typed = $derived.by(() => {
    const others = store.identities
      .filter((i) => i.id !== identity?.id)
      .map((i) => i.label);
    const bad = label.trim() === "" ? null : labelProblem(label, others);
    if (bad) return { field: "label" as const, message: bad };
    const author =
      email.trim() === "" || name.trim() === ""
        ? null
        : authorProblem(name, email);
    return author ? { field: "email" as const, message: author } : null;
  });
  const shown = $derived(problem ?? typed);
  let busy = $state(false);
  let saved = false;
  /** Tokens pasted since the dialog opened, by the line that names them. */
  let pasted = $state.raw<Source[]>([]);

  // Start fresh each time the dialog opens, not each time the live row is replaced: a refresh of
  // the identity list while the user types must not wipe the form.
  let wasOpen = false;
  $effect(() => {
    if (open && !wasOpen) {
      untrack(() => {
        label = identity?.label ?? "";
        name = identity?.author.name ?? "";
        email = identity?.author.email ?? "";
        credentials = identity?.credentials ?? [];
        adding = false;
        changing = null;
        offered = null;
        problem = null;
        pasted = [];
        saved = false;
      });
    }
    wasOpen = open;
  });

  // A dialog closed any other way than Save takes back the tokens it kept.
  $effect(() => {
    if (!open && !saved && pasted.length > 0) {
      const leftover = pasted;
      pasted = [];
      for (const source of leftover) void store.forgetToken(source);
    }
  });

  function remove(credential: CredentialDraft) {
    if (changing === credential) changing = null;
    credentials = credentials.filter((c) => c !== credential);
    const line = describeSource(credential.source);
    const mine = pasted.find((s) => describeSource(s) === line);
    if (mine) {
      pasted = pasted.filter((s) => s !== mine);
      void store.forgetToken(mine);
    }
  }

  /** Fills empty author fields from the account; typed text stays until the button is pressed. */
  function profiled(profile: AccountProfile) {
    offered = profile;
    ({ name, email } = authorFill({ name, email }, profile, false));
  }

  function useAccount() {
    if (offered) ({ name, email } = authorFill({ name, email }, offered, true));
  }

  function recovered(credential: CredentialDraft, covers: Coverage) {
    credentials = credentials.map((c) =>
      c === credential ? { ...c, covers } : c,
    );
    changing = null;
  }

  function added(credential: CredentialDraft, stored: Source | null) {
    credentials = [...credentials, credential];
    if (stored) pasted = [...pasted, stored];
    adding = false;
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    const others = store.identities
      .filter((i) => i.id !== identity?.id)
      .map((i) => i.label);
    const found = identityProblem({ label, name, email }, others);
    problem = found;
    if (found) {
      await tick();
      document.getElementById(`${id}-${found.field}`)?.focus();
      return;
    }
    if (adding) {
      problem = {
        field: "form",
        message:
          "Add or cancel the credential you are adding first, or Save leaves it out.",
      };
      return;
    }
    busy = true;
    try {
      const request = {
        label: label.trim(),
        author: { name: name.trim(), email: email.trim() },
        credentials,
      };
      // Closing while the request runs must not take back the tokens it saves.
      saved = true;
      const result =
        mode === "edit" && identity
          ? await store.update(identity.id, request)
          : await store.create(request);
      if (!result.ok) {
        saved = false;
        problem = { field: "form", message: result.message };
        if (!open) {
          const leftover = pasted;
          pasted = [];
          for (const source of leftover) void store.forgetToken(source);
        }
        return;
      }
      // A token this edit took away stays for the host to judge: its update removes the token
      // unless another identity or an environment secret still reads it.
      open = false;
      onSaved(result.value);
    } finally {
      busy = false;
    }
  }
</script>

<FormDialog
  bind:open
  title={mode === "create" ? "Add identity" : "Edit identity"}
  description="An identity is who commits and signs in: the author Git writes into commits, and the credentials Puddle adds to Git requests as they leave a workspace. The secrets stay on this computer."
>
  <form id="{id}-form" onsubmit={submit} novalidate>
    <div class="field">
      <label for="{id}-label">Identity name</label>
      <input
        id="{id}-label"
        type="text"
        autocomplete="off"
        maxlength="64"
        placeholder="Work"
        bind:value={label}
        aria-invalid={shown?.field === "label" ? "true" : undefined}
        aria-describedby={shown?.field === "label" ? `${id}-error` : undefined}
      />
    </div>
    <fieldset>
      <legend>Commit author</legend>
      <div class="field">
        <label for="{id}-name">Author name</label>
        <input
          id="{id}-name"
          type="text"
          autocomplete="off"
          bind:value={name}
          aria-invalid={shown?.field === "name" ? "true" : undefined}
          aria-describedby={shown?.field === "name" ? `${id}-error` : undefined}
        />
      </div>
      <div class="field">
        <label for="{id}-email">Author email</label>
        <input
          id="{id}-email"
          type="text"
          inputmode="email"
          autocomplete="off"
          bind:value={email}
          aria-invalid={shown?.field === "email" ? "true" : undefined}
          aria-describedby={shown?.field === "email"
            ? `${id}-error`
            : undefined}
        />
      </div>
      {#if offered && authorDiffers({ name, email }, offered)}
        <div>
          <button type="button" class="btn" onclick={useAccount}>
            Use this account's name and address
          </button>
        </div>
      {/if}
    </fieldset>
  </form>

  <section class="creds" aria-labelledby="{id}-creds">
    <h3 id="{id}-creds">Credentials</h3>
    {#if credentials.length === 0}
      <p class="hint">
        None yet. Without one, Git requests from a workspace go out without a
        sign-in, which works for public repositories.
      </p>
    {:else}
      <ul>
        {#each credentials as credential (describeSource(credential.source))}
          <li>
            <span>{credentialChip(credential)}</span>
            <button
              type="button"
              class="btn"
              aria-label="Change coverage of {credentialChip(credential)}"
              disabled={busy || changing === credential}
              onclick={() => (changing = credential)}
            >
              Change coverage
            </button>
            <button
              type="button"
              class="btn"
              aria-label="Remove {credentialChip(credential)}"
              disabled={busy}
              onclick={() => remove(credential)}
            >
              <Trash2 aria-hidden="true" size={14} />Remove
            </button>
            {#if changing === credential}
              <CoverageEditor
                host={credential.host}
                covers={credential.covers}
                onSave={(covers) => recovered(credential, covers)}
                onCancel={() => (changing = null)}
              />
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if adding}
      <CredentialEditor
        {store}
        existing={credentials}
        onAdd={added}
        onProfile={profiled}
        onCancel={() => (adding = false)}
      />
    {:else}
      <div>
        <button
          type="button"
          class="btn"
          disabled={busy}
          onclick={() => (adding = true)}
        >
          Add a credential
        </button>
      </div>
    {/if}
  </section>

  {#if shown}
    <p class="error" id="{id}-error" role="alert">{shown.message}</p>
  {/if}
  <div class="actions">
    <button type="button" class="btn" onclick={() => (open = false)}>
      Cancel
    </button>
    <button type="submit" form="{id}-form" class="btn primary" disabled={busy}>
      {mode === "create" ? "Add identity" : "Save"}
    </button>
  </div>
</FormDialog>

<style>
  .creds {
    display: grid;
    gap: var(--space-2);
  }
  h3 {
    font-size: var(--text-md);
  }
  ul {
    display: grid;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-2);
    background: var(--color-surface-raised);
    border-radius: var(--radius-md);
    overflow-wrap: anywhere;
  }
  .hint {
    margin: 0;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .error {
    margin: 0;
    color: var(--color-danger);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
