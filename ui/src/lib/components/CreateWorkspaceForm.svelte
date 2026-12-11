<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import AccentPicker from "./AccentPicker.svelte";
  import { WorkspaceSettings } from "#lib/stores/workspace-settings.svelte.ts";
  import type { AccentColour } from "#lib/theme/workspace-colours.ts";
  import { onMount, tick, untrack } from "svelte";
  import { goto } from "$app/navigation";
  import RepoSpecEditor from "./RepoSpecEditor.svelte";
  import RepositoryHostsNotice from "./RepositoryHostsNotice.svelte";
  import { allowedNotice, type HostCheck } from "#lib/workspaces/hosts.ts";
  import { covering, type Identity } from "#lib/identities/model.ts";
  import { previewIdentity, type Preview } from "#lib/identities/preview.ts";
  import {
    clearDraft,
    saveDraft,
    savedDraft,
    type LikeDraft,
    type WorkspaceDraft,
  } from "#lib/workspaces/draft.ts";
  import { parseRepoUrl } from "#lib/identities/repo.ts";
  import {
    matchingUrl,
    pushBlock,
    type PushBlock,
    type RepoView,
  } from "#lib/repos/model.ts";
  import { RepoLists } from "#lib/stores/repos.svelte.ts";
  import {
    identities as identityStore,
    type IdentitiesStore,
  } from "#lib/stores/identities.svelte.ts";
  import { session } from "#lib/session/session.svelte.ts";
  import { toasts } from "#lib/stores/toasts.svelte.ts";
  import {
    globalSettings as globalSettingsStore,
    type GlobalSettings,
  } from "#lib/stores/global-settings.svelte.ts";
  import {
    defaultImage as defaultImageStore,
    type DefaultImage,
  } from "#lib/stores/default-image.svelte.ts";
  import { cpuLabel } from "#lib/settings/cpus.ts";
  import { inDesktopApp, pickFolder } from "#lib/desktop/folder-picker.ts";
  import {
    workspaces,
    type Field,
    type RowRefusal,
    type NewWorkspace,
    type WorkspaceStore,
  } from "#lib/stores/workspaces.svelte.ts";
  import {
    nameProblem,
    parseMemoryGib,
    formatMib,
    isIncompleteAddress,
    resolveRepoAddress,
    scratchName,
    suggestName,
    type Workspace,
  } from "#lib/workspaces/model.ts";
  import {
    checkRows,
    clashes,
    rowProblems,
    directoryFor,
    cleanPath,
    withoutCredentials,
    folderOf,
    MAX_REPOSITORIES,
    newRow,
    startFolderProblem,
    type RowDraft,
    type RowProblems,
  } from "#lib/workspaces/repo-rows.ts";
  import "#lib/theme/controls.css";

  let {
    store = workspaces,
    identities = identityStore,
    prefill = null,
    onCreated,
    onCancel,
    embedded = false,
    empty = false,
    like = null,
    settings = globalSettingsStore,
    hostCheck = undefined,
    defaultImage = defaultImageStore,
    applyAccent = saveAccent,
  }: {
    store?: Pick<WorkspaceStore, "create"> &
      Partial<Pick<WorkspaceStore, "list">>;
    /** The identities to offer; the screens' own store unless a test brings one. */
    identities?: Pick<IdentitiesStore, "identities" | "ensureLoaded"> &
      Partial<Pick<IdentitiesStore, "status">>;
    /**
     * A repository to start from, as "Create a workspace for this" gives it: its address and the
     * identity that listed it. Give a new object each time the form should take one.
     */
    prefill?: {
      url: string;
      identity: number | null;
      pushBlock?: PushBlock | null;
    } | null;
    /** Called with the new workspace (still being created) once the service accepted it. */
    onCreated?: (workspace: Workspace) => void;
    /** Called when Cancel is pressed, after the draft was dropped. */
    onCancel?: () => void;
    /** Shown under another screen's h1 (the empty Workspaces page): the title is an h2, so the page keeps one h1. */
    embedded?: boolean;
    /** Opens with no repository row, for a workspace with an empty disk; the name suggested is `scratch-N`. */
    empty?: boolean;
    /** Opens filled from an existing workspace (see `draftFromWorkspace`); taken once, as a restored draft is. */
    like?: LikeDraft | null;
    /** The global settings, which say how many CPUs a workspace may have and gets by default. */
    settings?: Pick<GlobalSettings, "view" | "load">;
    /** For tests: the host check. */
    hostCheck?: HostCheck;
    /** What the default image is, read each time the form opens (the host may only know it after the first download). */
    defaultImage?: Pick<DefaultImage, "image" | "description" | "load">;
    /** Saves the chosen colour on the new workspace; the answer says whether it was kept. */
    applyAccent?: (id: string, accent: AccentColour) => Promise<boolean>;
  } = $props();
  let accent = $state<AccentColour | null>(untrack(() => like)?.accent ?? null);
  let hostBlocked = $state(false);

  type FormField = Exclude<Field, "repo_url">;

  // An unsent draft from the last visit comes back; a repository handed in replaces its rows.
  const kept: WorkspaceDraft | null =
    untrack(() => prefill) || untrack(() => empty)
      ? null
      : (untrack(() => like) ?? savedDraft());
  // A draft the handed-in repository replaces is said so on the screen, not dropped silently.
  const replacedDraft = (draft: WorkspaceDraft | null, ignoredUrl = "") =>
    !!draft &&
    (draft.rows.length > 1 ||
      draft.rows.some(
        (r) =>
          (r.url.trim() !== "" && r.url !== ignoredUrl) ||
          r.directory.trim() !== "",
      ) ||
      [draft.name, draft.image, draft.memoryGib, draft.startFolder].some(
        (text) => text.trim() !== "",
      ) ||
      draft.cpusChosen !== null);
  let draftReplaced = $state(
    (untrack(() => prefill) !== null || untrack(() => like) !== null) &&
      replacedDraft(savedDraft()),
  );
  let nextKey = Math.max(0, ...(kept?.rows.map((r) => r.key) ?? [])) + 1;
  const fresh = (url = "") => newRow(nextKey++, url);

  /** The row a handed-in repository makes, or an empty one. */
  function firstRow(): RowDraft {
    const given = untrack(() => prefill);
    const row = fresh(given?.url ?? "");
    if (given) {
      row.listedBy = given.identity;
      blockPush(row, given.pushBlock ?? null);
    }
    return row;
  }

  let rows = $state<RowDraft[]>(
    kept
      ? // What stopped a push is looked up again from the repository lists (see `blockRestored`).
        kept.rows.map((row) => ({ ...row, pushBlock: null }))
      : untrack(() => empty)
        ? []
        : [firstRow()],
  );
  let name = $state(kept?.name ?? "");
  let nameTouched = $state(kept?.nameTouched ?? false);
  let image = $state(kept?.image ?? "");
  let memoryGib = $state(kept?.memoryGib ?? "");
  /** The count the slider was moved to; `null` while it is still on the default. */
  let cpusChosen = $state<number | null>(kept?.cpusChosen ?? null);
  let startFolder = $state(kept?.startFolder ?? "");
  let errors = $state<Partial<Record<FormField, string>>>({});
  /** What each row was refused for, by the row's key: after a submit, or the service's words. */
  let rowErrors = $state<Record<number, RowProblems>>({});
  let working = $state(false);
  /** The key of the row whose fields are open (the first, so one repository costs no extra click); the rest are one line each. */
  let editing = $state<number | null>(untrack(() => rows[0]?.key ?? null));
  // The first repository is already in the rows, so only a later change of it replaces them.
  let taken: typeof prefill = untrack(() => prefill);

  // Reads the identities when the screen opens, so the ones that cover an address can be offered.
  // The CPU limits are read each time the screen opens: the maximum can change in Settings.
  onMount(() => {
    void blockRestored();
    void identities.ensureLoaded();
    void settings.load(true);
    void defaultImage.load();
  });

  // The draft follows every edit, so leaving the screen keeps what was typed.
  $effect(() => {
    const draft = $state.snapshot({
      rows,
      name,
      nameTouched,
      image,
      memoryGib,
      cpusChosen,
      startFolder,
    });
    if (!done) saveDraft(draft);
  });
  const limits = $derived(settings.view?.effective_limits ?? null);
  /** What a new workspace gets when the field is empty, as the field's placeholder. */
  const defaultMemory = $derived.by(() => {
    const mib = settings.view?.effective.memory.value;
    return mib === undefined ? "Use the default" : formatMib(mib);
  });
  /** What the slider shows: the count it was moved to, else what a new workspace gets by default. */
  const cpusShown = $derived.by(() => {
    const count = cpusChosen ?? settings.view?.effective.cpus.value ?? 1;
    // The maximum can have been lowered since a draft was saved.
    return limits === null ? count : Math.min(count, limits.max_cpus);
  });

  // A repository handed in by "Create a workspace for this" becomes the only row, once (the first
  // one when the screen opens, so the focus the screen takes on mount lands on a row that stays).
  $effect(() => {
    if (prefill && prefill !== taken) {
      const draft = $state.snapshot({
        rows,
        name,
        nameTouched,
        image,
        memoryGib,
        cpusChosen,
        startFolder,
      });
      if (replacedDraft(draft, taken?.url)) draftReplaced = true;
      taken = prefill;
      const row = fresh(prefill.url);
      row.listedBy = prefill.identity;
      blockPush(row, prefill.pushBlock ?? null);
      rows = [row];
      editing = row.key;
      rowErrors = {};
    }
  });

  /** The https:// address a row's field means, or what was typed while it names none. */
  function addressOf(row: RowDraft): string {
    const resolved = resolveRepoAddress(row.url);
    return "url" in resolved ? resolved.url : row.url.trim();
  }

  // A definite refusal shows at the keystroke that causes it, with no timer and no host call. Only
  // the half-typed shorthand ("sharkdp" on the way to "sharkdp/fd") waits until the field is left.
  /** The rows whose address field was left, by row key. */
  let left = $state<Record<number, boolean>>({});
  /** The refusal of a non-empty address; an empty one waits for Create. */
  function addressProblem(row: RowDraft): string | undefined {
    if (row.url.trim() === "") return undefined;
    const resolved = resolveRepoAddress(row.url);
    if (!("message" in resolved)) return undefined;
    if (isIncompleteAddress(resolved.message) && !left[row.key])
      return undefined;
    return resolved.message;
  }

  // What two rows share is flagged as you type, before any submit.
  const live = $derived(clashes(rows));
  const problem = (row: RowDraft, field: keyof RowProblems) =>
    rowErrors[row.key]?.[field] ??
    (field === "url" ? addressProblem(row) : undefined) ??
    live.get(row.key)?.[field];

  const problemsOf = (row: RowDraft): RowProblems => {
    const found: RowProblems = {};
    for (const field of ["localPath", "url", "directory"] as const) {
      const text = problem(row, field);
      if (text !== undefined) found[field] = text;
    }
    return found;
  };

  const offeredFor = (row: RowDraft) =>
    matchingUrl(identities.identities, addressOf(row), row.listedBy);
  /**
   * What the form chooses itself for a row: the identity that listed the repository, else the one
   * that covers its owner best (as the host does when none is chosen).
   */
  function chosenForYou(row: RowDraft): number | null {
    const parsed = parseRepoUrl(addressOf(row));
    const offered = offeredFor(row);
    if (!parsed.ok || offered.length === 0) return null;
    const listed = offered.find((i) => i.id === row.listedBy);
    return (listed ?? covering(offered, parsed.host, parsed.owner))?.id ?? null;
  }
  /** A chosen identity ("" is Let Puddle choose) that was deleted since (a restored draft) is dropped once the list is read. */
  const stillThere = (id: string): boolean =>
    id === "" ||
    (identities.status !== undefined && identities.status !== "ready") ||
    identities.identities.some((i) => String(i.id) === id);
  const selectedFor = (row: RowDraft): string =>
    row.identity !== null && stillThere(row.identity)
      ? row.identity
      : String(chosenForYou(row) ?? "");

  /**
   * What each row will get, as the host will choose it: a row's identity joins the workspace's
   * list for the rows after it. Empty until the identities are read, and for an address that
   * names no repository yet.
   */
  const previews = $derived.by(() => {
    const out: Record<number, Preview> = {};
    if (identities.status && identities.status !== "ready") return out;
    const onList: Identity[] = [];
    for (const row of rows) {
      const parsed = parseRepoUrl(addressOf(row));
      if (!parsed.ok) continue;
      const picked = selectedFor(row);
      const preview = previewIdentity(
        identities.identities,
        onList,
        picked === "" ? null : Number(picked),
        parsed.host,
        parsed.owner,
      );
      out[row.key] = preview;
      const joined = preview.identity;
      if (joined && !onList.some((i) => i.id === joined.id))
        onList.push(joined);
    }
    return out;
  });

  // Until the user types a name, it follows the first repository.
  $effect(() => {
    if (nameTouched) return;
    const first = rows[0];
    if (!first) {
      name = scratchName(store.list ?? []);
      return;
    }
    // From a folder with no address typed, the folder's name stands in for the address's.
    const folder =
      first?.source === "folder" && first.url.trim() === ""
        ? folderOf(first.localPath)
        : null;
    name = suggestName(folder === null ? (first?.url ?? "") : `/${folder}`);
  });

  // The suggested name arrives selected, so the first thing typed replaces it. A click's mouse-up
  // would collapse that selection, so the one that follows the focusing click is cancelled.
  let selectedByFocus = false;
  function selectSuggestedName(e: FocusEvent) {
    if (nameTouched) return;
    (e.currentTarget as HTMLInputElement).select();
    selectedByFocus = true;
  }
  function keepSuggestedNameSelected(e: MouseEvent) {
    if (!selectedByFocus) return;
    selectedByFocus = false;
    e.preventDefault();
  }

  /** Drops the draft: what was sent, or what Cancel gives up. */
  let done = false;
  function discard() {
    done = true;
    clearDraft();
  }

  // Focus starts on the first address, as the dialog did.
  onMount(() => {
    if (editing !== null) focus(`new-ws-r${editing}-url`);
  });

  const focus = (id: string) => document.getElementById(id)?.focus();
  const rowId = (row: RowDraft, part: string) => `new-ws-r${row.key}-${part}`;

  async function addRow() {
    if (rows.length >= MAX_REPOSITORIES) return;
    const row = fresh();
    rows = [...rows, row];
    editing = row.key;
    await tick();
    focus(rowId(row, "url"));
  }

  // The folder dialog exists only in the desktop app; a cancel leaves the field as it was.
  const desktop = inDesktopApp();
  let choosing = $state(false);
  async function chooseFolder(row: RowDraft) {
    choosing = true;
    try {
      const folder = await pickFolder("Folder of the checkout");
      if (folder !== null) {
        row.localPath = folder;
        rowErrors = { ...rowErrors, [row.key]: {} };
      }
    } catch {
      toasts.push("The folder dialog could not open. Type the path instead.", {
        tone: "error",
      });
    } finally {
      choosing = false;
    }
  }

  async function removeRow(at: number) {
    const gone = rows[at];
    rows = rows.filter((_, i) => i !== at);
    if (gone && editing === gone.key) editing = null;
    await tick();
    const next = rows[at];
    if (next) focus(rowId(next, "edit"));
    else focus("new-ws-add");
  }

  /** Opens the row's fields (closing the one that was open), or closes them again. */
  async function toggleEdit(row: RowDraft) {
    if (editing === row.key) return closeEdit(row);
    editing = row.key;
    await tick();
    focus(rowId(row, "url"));
  }

  async function closeEdit(row: RowDraft) {
    editing = null;
    await tick();
    focus(rowId(row, "edit"));
  }

  /** The address the table shows: what the row will clone, or what is missing. */
  function summaryAddress(row: RowDraft): string {
    const address = withoutCredentials(addressOf(row));
    if (address !== "") return address;
    return row.source === "folder" && row.localPath.trim() !== ""
      ? cleanPath(row.localPath)
      : "No address yet";
  }

  /** One line for the table: how the repository gets there, whether it can push, and as whom. */
  function willHappen(row: RowDraft): string {
    const how =
      row.source === "folder" ? "Copies the checkout" : "Clones the repository";
    const identity = previews[row.key]?.identity;
    return [
      how,
      row.push ? "can push" : "fetch only",
      ...(identity ? [`as ${identity.label}`] : []),
    ].join(", ");
  }

  /**
   * A restored draft keeps no push blocks, so the repository lists say again which of its rows
   * name an archived or read-only repository. A row whose address was edited meanwhile is left alone.
   */
  async function blockRestored() {
    const restored = kept ? rows.filter((r) => r.url.trim() !== "") : [];
    if (restored.length === 0) return;
    const lists = new RepoLists();
    try {
      for (const row of restored) {
        const at = row.url;
        const want = parseRepoUrl(addressOf(row));
        if (!want.ok) continue;
        await lists.load(
          { query: `${want.owner}/${want.repo}`, limit: 100 },
          true,
        );
        const found = lists.listing?.repos.find((repo) => {
          const got = parseRepoUrl(repo.url);
          return (
            got.ok &&
            got.host === want.host &&
            got.owner === want.owner &&
            got.repo === want.repo
          );
        });
        if (found && row.url === at) blockPush(row, pushBlock(found));
      }
    } finally {
      lists.stop();
    }
  }

  /** Sets or clears what stops a push to the row's repository; a blocked row is not pushed to. */
  function blockPush(row: RowDraft, block: PushBlock | null) {
    row.pushBlock = block;
    if (block) row.push = false;
  }

  function picked(
    row: RowDraft,
    repo: Pick<RepoView, "url" | "archived" | "role">,
    by: number | null,
  ) {
    row.url = repo.url;
    row.listedBy = by;
    blockPush(row, pushBlock(repo));
    row.identity = null;
    if (row === rows[0]) focus("new-ws-name");
    else focus(rowId(row, "directory"));
  }

  function check() {
    const found: Partial<Record<FormField, string>> = {};
    const label = nameProblem(name, null, store.list ?? []);
    if (label) found.name = label;
    const folder = startFolderProblem(startFolder);
    if (folder) found.start_folder = folder;
    const memory = parseMemoryGib(memoryGib);
    if (!memory.ok) found.memory_mib = memory.message;
    // What is shown after the submit is what the rows cannot show themselves; two rows that
    // share a directory are flagged as you type (`live`), so the flag clears when one changes.
    const shown: Record<number, RowProblems> = {};
    for (const [key, p] of rowProblems(rows)) shown[key] = p;
    const bad: Record<number, RowProblems> = {};
    for (const [key, p] of checkRows(rows)) bad[key] = p;
    return { found, bad, shown };
  }

  /** The first field with a problem, in the order on screen. */
  function firstBad(
    found: Partial<Record<FormField, string>>,
    bad: Record<number, RowProblems>,
  ): string | null {
    for (const row of rows) {
      if (bad[row.key]?.localPath) return rowId(row, "localPath");
      if (bad[row.key]?.url) return rowId(row, "url");
      if (bad[row.key]?.directory) return rowId(row, "directory");
    }
    if (found.name) return "new-ws-name";
    if (found.start_folder) return "new-ws-start_folder";
    if (found.memory_mib) return "new-ws-memory_mib";
    return null;
  }

  async function showAndFocus(id: string | null) {
    const owner = id?.match(/^new-ws-r(\d+)-/);
    if (owner) editing = Number(owner[1]);
    await tick();
    if (id) focus(id);
  }

  /** Writes the colour into a workspace's own settings. */
  async function saveAccent(id: string, colour: AccentColour) {
    const own = new WorkspaceSettings();
    await own.load(id);
    return (await own.change({ accent: colour })).ok;
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (working) return;
    const { found, bad, shown } = check();
    errors = found;
    rowErrors = shown;
    const first = firstBad(found, bad);
    if (first) {
      await showAndFocus(first);
      return;
    }
    const memory = parseMemoryGib(memoryGib);
    const folder = startFolder.trim();
    const body: NewWorkspace = {
      name,
      repositories: rows.map((row) => {
        const identity = selectedFor(row);
        const directory = row.directory.trim();
        const local = row.source === "folder" ? cleanPath(row.localPath) : "";
        return {
          url: addressOf(row),
          ...(local === "" ? {} : { local_path: local }),
          ...(directory === "" ? {} : { directory }),
          ...(identity === "" ? {} : { identity_id: Number(identity) }),
          ...(row.push ? {} : { push: false }),
          ...(row.pushBlock ? { push_block: row.pushBlock } : {}),
        };
      }),
      ...(folder === "" ? {} : { start_folder: folder }),
      ...(image.trim() === "" ? {} : { image: image.trim() }),
      ...(memory.ok && memory.mib !== null ? { memory_mib: memory.mib } : {}),
      // Without the limits the slider is not shown, and the workspace follows the global default.
      ...(limits === null ? {} : { cpus: cpusShown }),
    };
    working = true;
    const result = await store.create(body);
    working = false;
    if (result.ok) {
      discard();
      warnAboutIdentities(result.value);
      const allowed = allowedNotice(result.value.allowed_hosts);
      if (allowed) toasts.push(allowed, { ms: 10_000 });
      if (accent !== null && !(await applyAccent(result.value.id, accent)))
        toasts.push(
          "The workspace was made, but its colour was not saved. Choose it again in the workspace's settings.",
          { ms: 10_000 },
        );
      onCreated?.(result.value);
      return;
    }
    await refuse(result.message, result.field ?? "form", result.at);
  }

  /** Puts the service's refusal where it belongs: at a row when it names one, else at its field. */
  async function refuse(message: string, field: Field, at?: RowRefusal) {
    const row = at ? rows[at.row - 1] : undefined;
    if (at && row) {
      rowErrors = { [row.key]: { [at.input]: message } };
      errors = {};
      await showAndFocus(rowId(row, at.input));
      return;
    }
    // An address refusal that names no row is the one row's, when there is only one.
    const only = rows.length === 1 ? rows[0] : undefined;
    if (field === "repo_url" && only) {
      rowErrors = { [only.key]: { url: message } };
      errors = {};
      await showAndFocus(rowId(only, "url"));
      return;
    }
    const target = field === "repo_url" ? "form" : field;
    errors = { [target]: message };
    rowErrors = {};
    if (target !== "form") await showAndFocus(`new-ws-${target}`);
  }

  /** Nothing covers some repository, so it got the default identity: say so, and where to change it. */
  function warnAboutIdentities(made: Workspace) {
    const warnings = made.identities.flatMap((i) =>
      i.warning ? [i.warning] : [],
    );
    const [first] = warnings;
    if (!first) return;
    const rest = warnings.length - 1;
    const id = made.id;
    toasts.push(
      rest > 0
        ? `${first} ${rest} more ${rest === 1 ? "repository has" : "repositories have"} the same trouble.`
        : first,
      {
        ms: 20_000,
        action: {
          label: "Open Git tab",
          run: () => goto(`/workspaces/${encodeURIComponent(id)}/git`),
        },
      },
    );
  }
</script>

<section class="screen" aria-labelledby="new-ws-title">
  <svelte:element
    this={embedded ? "h2" : "h1"}
    id="new-ws-title"
    class:embedded
  >
    New workspace
  </svelte:element>
  <p class="lead">
    Puddle clones your repositories into a fresh workspace with its own disk.
  </p>
  {#if draftReplaced}
    <p class="hint" id="new-ws-replaced">
      {like ? "This copy replaced" : "This repository replaced"} the draft you had
      not sent.
    </p>
  {/if}
  <div class="layout">
    <form onsubmit={submit} novalidate>
      {#if rows.length === 0}
        <p class="hint" id="new-ws-none">
          No repository: this makes an ordinary workspace with an empty disk.
        </p>
      {/if}

      {#if rows.length > 0}
        <table class="repos" aria-label="Repositories">
          <thead>
            <tr>
              <th scope="col">Repository</th>
              <th scope="col">Branch</th>
              <th scope="col">Directory</th>
              <th scope="col">What will happen</th>
              <th scope="col"><span class="visually-hidden">Actions</span></th>
            </tr>
          </thead>
          <tbody>
            {#each rows as row, at (row.key)}
              {@const shownProblem =
                problem(row, "url") ??
                problem(row, "localPath") ??
                problem(row, "directory")}
              <tr data-testid="repo-row" class:open={editing === row.key}>
                <td class="address" data-label="Repository">
                  {summaryAddress(row)}
                </td>
                <td data-label="Branch">Default branch</td>
                <td data-label="Directory"><code>{directoryFor(row)}</code></td>
                <td class:bad={!!shownProblem} data-label="What will happen">
                  {shownProblem ?? willHappen(row)}
                </td>
                <td class="row-actions">
                  <button
                    type="button"
                    class="btn"
                    id={rowId(row, "edit")}
                    aria-label="Edit repository {at + 1}"
                    aria-expanded={editing === row.key}
                    disabled={working}
                    onclick={() => toggleEdit(row)}
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    class="btn"
                    aria-label="Remove repository {at + 1}"
                    disabled={working}
                    onclick={() => removeRow(at)}
                  >
                    Remove
                  </button>
                </td>
              </tr>
              {#if editing === row.key}
                <tr class="editor">
                  <td colspan="5">
                    <fieldset class="repo" disabled={working}>
                      <legend>Repository {at + 1}</legend>
                      <RepoSpecEditor
                        row={rows[at]!}
                        idBase="new-ws-r{row.key}"
                        errors={problemsOf(row)}
                        identities={identities.identities}
                        offered={offeredFor(row)}
                        selected={selectedFor(row)}
                        preview={previews[row.key]}
                        mayUseFolders={session.mayUseServerFolders}
                        {desktop}
                        {choosing}
                        onedit={() => {
                          rowErrors = { ...rowErrors, [row.key]: {} };
                        }}
                        onleave={() => (left = { ...left, [row.key]: true })}
                        onfolder={() => chooseFolder(row)}
                        onpick={(repo, by) => picked(row, repo, by)}
                      />
                      <div>
                        <button
                          type="button"
                          class="btn"
                          onclick={() => closeEdit(row)}
                        >
                          Done
                        </button>
                      </div>
                    </fieldset>
                  </td>
                </tr>
              {/if}
            {/each}
          </tbody>
        </table>
      {/if}

      <div>
        <button
          type="button"
          class="btn"
          id="new-ws-add"
          disabled={working || rows.length >= MAX_REPOSITORIES}
          onclick={addRow}
        >
          {rows.length === 0 ? "Add a repository" : "Add another repository"}
        </button>
      </div>

      <div class="field">
        <label for="new-ws-name">Name</label>
        <input
          id="new-ws-name"
          type="text"
          autocomplete="off"
          spellcheck="false"
          bind:value={name}
          onfocus={selectSuggestedName}
          onmouseup={keepSuggestedNameSelected}
          oninput={() => {
            nameTouched = true;
          }}
          aria-invalid={errors.name ? "true" : undefined}
          aria-describedby={errors.name
            ? "new-ws-name-error"
            : "new-ws-name-hint"}
        />
        {#if errors.name}
          <p class="error" id="new-ws-name-error" role="alert">{errors.name}</p>
        {:else}
          <p class="hint" id="new-ws-name-hint">
            What Puddle shows for this workspace; you can change it later.
          </p>
        {/if}
      </div>

      <fieldset class="resources">
        <legend>Resources</legend>
        <p class="hint">
          The defaults suit most work; change them here or later in the
          workspace's settings.
        </p>
        <div class="field">
          <label for="new-ws-start_folder">Start folder</label>
          <input
            id="new-ws-start_folder"
            type="text"
            autocomplete="off"
            spellcheck="false"
            placeholder="/workspace"
            bind:value={startFolder}
            oninput={() => {
              const { start_folder: _gone, ...rest } = errors;
              errors = rest;
            }}
            aria-invalid={errors.start_folder || startFolderProblem(startFolder)
              ? "true"
              : undefined}
            aria-describedby="new-ws-start_folder-hint"
          />
          <p
            class={errors.start_folder || startFolderProblem(startFolder)
              ? "error"
              : "hint"}
            id="new-ws-start_folder-hint"
            role={errors.start_folder ? "alert" : undefined}
          >
            {errors.start_folder ??
              startFolderProblem(startFolder) ??
              "A folder under the workspace root, such as api/src. New terminals start there and the editor opens it."}
          </p>
        </div>
        <div class="field">
          <label for="new-ws-image">Image</label>
          <input
            id="new-ws-image"
            type="text"
            autocomplete="off"
            spellcheck="false"
            placeholder={defaultImage.image ?? "Default development image"}
            bind:value={image}
            aria-invalid={errors.image ? "true" : undefined}
            aria-describedby={errors.image
              ? "new-ws-image-error"
              : image.trim() === "" && defaultImage.description
                ? "new-ws-image-hint"
                : undefined}
          />
          {#if errors.image}
            <p class="error" id="new-ws-image-error" role="alert">
              {errors.image}
            </p>
          {:else if image.trim() === "" && defaultImage.description}
            <p class="hint" id="new-ws-image-hint">
              Default: {defaultImage.description}
            </p>
          {/if}
        </div>
        <div class="field">
          <label for="new-ws-memory_mib">Memory (GiB)</label>
          <input
            id="new-ws-memory_mib"
            type="text"
            inputmode="decimal"
            autocomplete="off"
            placeholder={defaultMemory}
            bind:value={memoryGib}
            aria-invalid={errors.memory_mib ? "true" : undefined}
            aria-describedby="new-ws-memory_mib-hint"
          />
          <p
            class={errors.memory_mib ? "error" : "hint"}
            id="new-ws-memory_mib-hint"
            role={errors.memory_mib ? "alert" : undefined}
          >
            {errors.memory_mib ??
              "You can change it later; it applies at the next start."}
          </p>
        </div>
        {#if limits}
          <div class="field">
            <label for="new-ws-cpus">CPUs</label>
            <div class="slider">
              <input
                class="input-fill"
                id="new-ws-cpus"
                type="range"
                min="1"
                max={limits.max_cpus}
                step="1"
                value={cpusShown}
                aria-valuetext={cpuLabel(cpusShown)}
                aria-invalid={errors.cpus ? "true" : undefined}
                aria-describedby="new-ws-cpus-hint"
                oninput={(e) => {
                  cpusChosen = Number(e.currentTarget.value);
                  const { cpus: _gone, ...rest } = errors;
                  errors = rest;
                }}
              />
              <output for="new-ws-cpus" aria-live="off">{cpusShown}</output>
            </div>
            <p
              class={errors.cpus ? "error" : "hint"}
              id="new-ws-cpus-hint"
              role={errors.cpus ? "alert" : undefined}
            >
              {errors.cpus ??
                `This computer has ${limits.host_cpus}. The count is the workspace's own and applies from its first start; you can change it later. JetBrains Gateway needs at least 4.`}
            </p>
          </div>
        {/if}
        <div class="field">
          <span>Colour</span>
          <AccentPicker
            label="Workspace colour"
            value={accent}
            onchange={(c) => (accent = c)}
          />
          <p class="hint">
            Marks the workspace in the list, on its page, in its terminals and
            on its requests. You can change it later.
          </p>
        </div>
      </fieldset>

      {#if errors.form}
        <p class="error" role="alert">{errors.form}</p>
      {/if}

      <p class="visually-hidden" role="status">
        {working ? "Creating the workspace." : ""}
      </p>

      <div class="actions">
        {#if onCancel}
          <button
            type="button"
            class="btn"
            disabled={working}
            onclick={() => {
              discard();
              onCancel();
            }}
          >
            Cancel
          </button>
        {/if}
        <button
          type="submit"
          class="btn primary"
          disabled={working || hostBlocked}
        >
          {working ? "Creating…" : "Create workspace"}
        </button>
      </div>

      <!-- Below the buttons: the answer arrives after the typing stops, and a note above them
         would push the button away from a press already under way. -->
      <RepositoryHostsNotice
        urls={rows.map(addressOf)}
        {...hostCheck ? { check: hostCheck } : {}}
        onBlocked={(b) => (hostBlocked = b)}
      />
    </form>

    <!-- After the form in the markup, so the tab order is the visual order; it holds nothing to focus. -->
    <aside class="summary" aria-labelledby="new-ws-summary-title">
      <h2 id="new-ws-summary-title">What will be created</h2>
      <dl>
        <dt>Name</dt>
        <dd>{name.trim() === "" ? "Not named yet" : name.trim()}</dd>
        <dt>Repositories</dt>
        <dd>
          {#if rows.length === 0}
            None: an empty disk
          {:else}
            <ul>
              {#each rows as row (row.key)}
                <li>{summaryAddress(row)}</li>
              {/each}
            </ul>
          {/if}
        </dd>
        <dt>Image</dt>
        <dd>
          {#if image.trim() || defaultImage.image}
            <code>{image.trim() || defaultImage.image}</code>
          {:else}
            Default development image
          {/if}
        </dd>
        <dt>Memory</dt>
        <dd>
          {memoryGib.trim() === "" ? defaultMemory : `${memoryGib.trim()} GiB`}
        </dd>
        {#if limits}
          <dt>CPUs</dt>
          <dd>{cpusShown}</dd>
        {/if}
      </dl>
    </aside>
  </div>
</section>

<style>
  .screen {
    container-type: inline-size;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4);
    align-items: start;
  }
  /* The form keeps at least 40rem (room for the repository table) next to the 18rem summary and
     the gap, so from a 60rem screen the summary sits beside it: a 1280 px window leaves the
     screen 61rem wide (the sidebar and padding take 19rem). Narrower, the summary goes under the
     form. The container is the screen, so the dialog stacks too. */
  @container (min-width: 60rem) {
    .layout {
      grid-template-columns: minmax(0, 1fr) 18rem;
    }
    .summary {
      position: sticky;
      top: var(--space-4);
    }
  }
  .summary {
    padding: var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
  }
  .summary h2 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-lg);
    font-weight: 600;
  }
  .summary dl {
    display: grid;
    gap: var(--space-1);
    margin: 0;
  }
  .summary dt {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .summary dd {
    margin: 0 0 var(--space-2);
    overflow-wrap: anywhere;
  }
  .summary ul {
    margin: 0;
    padding-left: var(--space-4);
  }
  .embedded {
    font-size: var(--text-lg);
    font-weight: 600;
  }
  .lead {
    margin: 0 0 var(--space-4);
    color: var(--color-text-muted);
  }
  .screen :global(form) {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4);
  }
  .screen :global(fieldset) {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  .screen :global(legend) {
    padding: 0;
    margin-bottom: var(--space-1);
    font-weight: 600;
  }
  .screen :global(.field) {
    display: grid;
    gap: var(--space-1);
  }
  .screen :global(.field > label),
  .screen :global(.choice) {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .screen :global(.field > label) {
    font-weight: 600;
  }
  .screen :global(.hint) {
    margin: 0;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .screen :global(.error) {
    margin: 0;
    color: var(--color-danger);
    font-size: var(--text-sm);
  }
  .screen :global(.actions) {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .resources {
    gap: var(--space-3);
  }
  .slider {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .slider output {
    min-width: 2.5ch;
    font-variant-numeric: tabular-nums;
    text-align: right;
  }
  .repo {
    padding: var(--space-3);
    border: 1px solid var(--color-border-subtle);
    border-radius: var(--radius-md);
  }
  .repos {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-sm);
  }
  .repos th {
    text-align: left;
    font-weight: 600;
    color: var(--color-text-muted);
  }
  .repos th,
  .repos td {
    overflow-wrap: anywhere;
    padding: var(--space-2);
    border-bottom: 1px solid var(--color-border-subtle);
    vertical-align: top;
  }
  .repos .address {
    overflow-wrap: anywhere;
  }
  .repos .bad {
    color: var(--color-danger);
  }
  .row-actions .btn {
    white-space: normal;
  }
  .row-actions .btn + .btn {
    margin-left: var(--space-1);
  }
  /* Too narrow for five columns: each row becomes a block of labelled lines. */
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
    .repos td[data-label]::before {
      content: attr(data-label) ": ";
      color: var(--color-text-muted);
    }
    .repos td {
      border-bottom: 0;
    }
    .repos tr {
      border-bottom: 1px solid var(--color-border-subtle);
    }
  }
  .repos .editor td {
    padding: 0;
  }
  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
