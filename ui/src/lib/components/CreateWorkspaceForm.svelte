<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import AccentPicker from "./AccentPicker.svelte";
  import InfoTip from "./InfoTip.svelte";
  import { WorkspaceSettings } from "#lib/stores/workspace-settings.svelte.ts";
  import type { AccentColour } from "#lib/theme/workspace-colours.ts";
  import { onMount, tick, untrack } from "svelte";
  import { goto } from "$app/navigation";
  import RepoList from "./RepoList.svelte";
  import ChosenRepos from "./ChosenRepos.svelte";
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
    resolveRepoAddress,
    scratchName,
    suggestName,
    type Workspace,
  } from "#lib/workspaces/model.ts";
  import {
    checkRows,
    clashes,
    rowProblems,
    cleanPath,
    withoutCredentials,
    folderOf,
    MAX_REPOSITORIES,
    newRow,
    sameRepositoryKey,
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

  // A row with no address and no folder (an old draft's empty row) is no repository.
  let rows = $state<RowDraft[]>(
    kept
      ? // What stopped a push is looked up again from the repository lists (see `blockRestored`).
        kept.rows
          .filter((row) => row.url.trim() !== "" || row.localPath.trim() !== "")
          .map((row) => ({ ...row, pushBlock: null }))
      : untrack(() => prefill)
        ? [firstRow()]
        : [],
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
  /** The Options are folded until one of their fields is wrong. */
  let optionsOpen = $state(false);
  let formElement = $state<HTMLFormElement | undefined>();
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
  /** The summary's size line: the CPUs, when they can be chosen, and the memory. */
  const sizeText = $derived(
    [
      ...(limits ? [`${cpusShown} CPUs`] : []),
      memoryGib.trim() === "" ? defaultMemory : `${memoryGib.trim()} GiB`,
    ].join(" · "),
  );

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
      rowErrors = {};
    }
  });

  /** The https:// address a row's field means, or what was typed while it names none. */
  function addressOf(row: RowDraft): string {
    const resolved = resolveRepoAddress(row.url);
    return "url" in resolved ? resolved.url : row.url.trim();
  }

  // What two rows share is flagged as you type, before any submit.
  const live = $derived(clashes(rows));
  const problem = (row: RowDraft, field: keyof RowProblems) =>
    rowErrors[row.key]?.[field] ?? live.get(row.key)?.[field];

  const problemsOf = (row: RowDraft): RowProblems => {
    const found: RowProblems = {};
    for (const field of ["localPath", "url", "directory"] as const) {
      const text = problem(row, field);
      if (text !== undefined) found[field] = text;
    }
    return found;
  };

  /** What stops Create, one line each, for the summary: a click goes to the field. */
  const toFix = $derived.by(() => {
    const out: { id: string; label: string }[] = [];
    rows.forEach((row, at) => {
      const mine = problemsOf(row);
      const part = mine.localPath
        ? "localPath"
        : mine.url
          ? urlPart(row)
          : mine.directory
            ? "directory"
            : null;
      if (part)
        out.push({ id: rowId(row, part), label: `Repository ${at + 1}` });
    });
    for (const [field, label, id] of [
      ["name", "Name", "new-ws-name"],
      ["start_folder", "Start folder", "new-ws-start_folder"],
      ["image", "Image", "new-ws-image"],
      ["memory_mib", "Memory", "new-ws-memory_mib"],
      ["cpus", "CPUs", "new-ws-cpus"],
    ] as const)
      if (errors[field]) out.push({ id, label });
    return out;
  });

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

  // Focus starts on the search field, where a repository is found or pasted.
  onMount(() => focus("new-ws-search"));

  const focus = (id: string) => document.getElementById(id)?.focus();
  const rowId = (row: RowDraft, part: string) => `new-ws-r${row.key}-${part}`;

  /** The repositories chosen, as the list spells them to tell which of its lines are checked. */
  const chosenKeys = $derived(
    new Set(rows.map((r) => sameRepositoryKey(r.url) ?? r.url)),
  );
  const full = $derived(rows.length >= MAX_REPOSITORIES);

  /** Adds a repository: a line of the list that was checked, or an address that was typed. */
  function addRepo(
    repo: Pick<RepoView, "url" | "archived" | "role">,
    by: number | null,
  ) {
    if (full) return;
    const row = fresh(repo.url);
    row.listedBy = by;
    blockPush(row, pushBlock(repo));
    rows = [...rows, row];
  }

  function unpick(key: string) {
    rows = rows.filter((r) => (sameRepositoryKey(r.url) ?? r.url) !== key);
  }

  // The folder dialog exists only in the desktop app; a cancel adds nothing. A browser tab adds an
  // empty folder row to type the path into.
  const desktop = inDesktopApp();
  let choosing = $state(false);
  async function addFolder() {
    if (!desktop) {
      const row = fresh();
      row.source = "folder";
      rows = [...rows, row];
      await tick();
      focus(rowId(row, "localPath"));
      return;
    }
    const row = fresh();
    row.source = "folder";
    await chooseFolder(row, () => (rows = [...rows, row]));
  }
  async function chooseFolder(row: RowDraft, then?: () => void) {
    choosing = true;
    try {
      const folder = await pickFolder("Folder of the checkout");
      if (folder !== null) {
        row.localPath = folder;
        rowErrors = { ...rowErrors, [row.key]: {} };
        then?.();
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
    rows = rows.filter((_, i) => i !== at);
    await tick();
    const next = rows[at] ?? rows[at - 1];
    if (next) focus(rowId(next, "remove"));
    else focus("new-ws-search");
  }

  /** The address the summary shows: what the row will clone, or what is missing. */
  function summaryAddress(row: RowDraft): string {
    const address = withoutCredentials(addressOf(row));
    if (address !== "") return address;
    return row.source === "folder" && row.localPath.trim() !== ""
      ? cleanPath(row.localPath)
      : "No address yet";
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
      if (bad[row.key]?.url) return rowId(row, urlPart(row));
      if (bad[row.key]?.directory) return rowId(row, "directory");
    }
    if (found.name) return "new-ws-name";
    if (found.start_folder) return "new-ws-start_folder";
    if (found.memory_mib) return "new-ws-memory_mib";
    return null;
  }

  /** The field a refusal of the row's address is shown at: only a folder row has an address field. */
  const urlPart = (row: RowDraft) =>
    row.source === "folder" ? "url" : "directory";

  async function showAndFocus(id: string | null) {
    if (id && /^new-ws-(start_folder|image|memory_mib|cpus)$/.test(id))
      optionsOpen = true;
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
      await showAndFocus(
        rowId(row, at.input === "url" ? urlPart(row) : at.input),
      );
      return;
    }
    // An address refusal that names no row is the one row's, when there is only one.
    const only = rows.length === 1 ? rows[0] : undefined;
    if (field === "repo_url" && only) {
      rowErrors = { [only.key]: { url: message } };
      errors = {};
      await showAndFocus(rowId(only, urlPart(only)));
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

<!-- Ctrl+Enter creates from anywhere on the screen. -->
<svelte:window
  onkeydown={(e) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      formElement?.requestSubmit();
    }
  }}
/>

<section class="screen" aria-labelledby="new-ws-title">
  <svelte:element
    this={embedded ? "h2" : "h1"}
    id="new-ws-title"
    class:embedded
  >
    New workspace
  </svelte:element>
  {#if draftReplaced}
    <p class="hint" id="new-ws-replaced">
      {like ? "This copy replaced" : "This repository replaced"} the draft you had
      not sent.
    </p>
  {/if}
  <form bind:this={formElement} onsubmit={submit} novalidate>
    <div class="layout">
      <div class="main">
        <RepoList
          identities={identities.identities}
          chosen={chosenKeys}
          {full}
          onpick={addRepo}
          onadd={(url) =>
            addRepo({ url, archived: false, role: "unknown" }, null)}
          onunpick={unpick}
        >
          {#snippet actions()}
            {#if session.mayUseServerFolders}
              <button
                type="button"
                class="btn"
                id="new-ws-folder"
                disabled={working || choosing || full}
                onclick={addFolder}
              >
                From folder…
              </button>
            {/if}
          {/snippet}
        </RepoList>

        {#if rows.length === 0}
          <p class="hint" id="new-ws-none">No repository: empty disk.</p>
        {:else}
          <ChosenRepos
            {rows}
            idBase="new-ws-r"
            problems={problemsOf}
            identities={identities.identities}
            offered={offeredFor}
            shownIdentity={(row) => row.identity ?? ""}
            preview={(row) => previews[row.key]}
            disabled={working}
            {desktop}
            {choosing}
            onedit={(row) => {
              rowErrors = { ...rowErrors, [row.key]: {} };
            }}
            onfolder={(row) => chooseFolder(row)}
            onremove={removeRow}
          />
        {/if}

        <!-- Under the rows: the answer arrives after the typing stops, and a note above them
           would push a row away from a press already under way. -->
        <RepositoryHostsNotice
          urls={rows.map(addressOf)}
          {...hostCheck ? { check: hostCheck } : {}}
          onBlocked={(b) => (hostBlocked = b)}
        />

        <div class="field name">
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
            aria-describedby={errors.name ? "new-ws-name-error" : undefined}
          />
          {#if errors.name}
            <p class="error" id="new-ws-name-error" role="alert">
              {errors.name}
            </p>
          {/if}
        </div>

        <details class="options" bind:open={optionsOpen}>
          <summary>
            Options
            <span class="hint">
              · CPUs, memory, image, start folder, colour
            </span>
          </summary>
          <div class="resources">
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
                aria-invalid={errors.start_folder ||
                startFolderProblem(startFolder)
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
                  "Under the workspace root, such as api/src."}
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
                aria-describedby={errors.memory_mib
                  ? "new-ws-memory_mib-hint"
                  : undefined}
              />
              {#if errors.memory_mib}
                <p class="error" id="new-ws-memory_mib-hint" role="alert">
                  {errors.memory_mib}
                </p>
              {/if}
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
                  {#if errors.cpus}
                    {errors.cpus}
                  {:else}
                    Of {limits.host_cpus}.
                    <InfoTip about="CPUs">
                      <p>JetBrains Gateway needs at least 4.</p>
                    </InfoTip>
                  {/if}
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
            </div>
          </div>
        </details>

        {#if errors.form}
          <p class="error" role="alert">{errors.form}</p>
        {/if}
      </div>

      <!-- After the main column in the markup, so the tab order is the visual order. -->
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
          <dt>Size</dt>
          <dd>{sizeText}</dd>
          <dt>Image</dt>
          <dd>
            {#if image.trim() || defaultImage.image}
              <code>{image.trim() || defaultImage.image}</code>
            {:else}
              Default development image
            {/if}
          </dd>
        </dl>

        {#if toFix.length > 0}
          <ul class="to-fix" aria-label="To fix">
            {#each toFix as item (item.id)}
              <li>
                <button
                  type="button"
                  class="link"
                  onclick={() => showAndFocus(item.id)}
                >
                  {item.label}
                </button>
              </li>
            {/each}
          </ul>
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
            {working
              ? "Creating…"
              : rows.length === 0
                ? "Create empty workspace"
                : "Create workspace"}
          </button>
        </div>
      </aside>
    </div>
  </form>
</section>

<style>
  .screen {
    container-type: inline-size;
  }
  /* The columns have a width of their own and stay left: on a wide monitor the page gets margin,
     not longer fields. Under 60rem the summary goes under the form; the container is the screen,
     so the dialog stacks too. */
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-4);
    align-items: start;
    max-width: 62rem;
  }
  @container (min-width: 60rem) {
    .layout {
      grid-template-columns: minmax(0, 44rem) 17rem;
    }
    .summary {
      position: sticky;
      top: var(--space-4);
    }
  }
  .main {
    display: grid;
    gap: var(--space-4);
    min-width: 0;
  }
  .name {
    max-width: 24rem;
  }
  .summary {
    display: grid;
    gap: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
  }
  .summary h2 {
    margin: 0;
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
  .to-fix {
    display: grid;
    gap: var(--space-1);
    padding: 0;
    list-style: none;
  }
  .summary .to-fix {
    padding-left: 0;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--color-danger);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .embedded {
    font-size: var(--text-lg);
    font-weight: 600;
  }
  .screen :global(form) {
    display: grid;
    gap: var(--space-4);
  }
  .screen :global(fieldset) {
    display: grid;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  .screen :global(.field) {
    display: grid;
    gap: var(--space-1);
  }
  .screen :global(.field > label) {
    display: flex;
    align-items: center;
    gap: var(--space-2);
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
  .options > summary {
    cursor: pointer;
    font-weight: 600;
  }
  .options > summary .hint {
    font-weight: 400;
  }
  .resources {
    display: grid;
    gap: var(--space-3);
    margin-top: var(--space-3);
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
  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
</style>
