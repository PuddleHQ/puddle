<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts" module>
  /** Which of the Settings tab's pages a table is: each part holds the rows that belong there. */
  export type Part = "general" | "network" | "credentials" | "ports" | "editor";
</script>

<script lang="ts">
  import AccentPicker from "#lib/components/AccentPicker.svelte";
  import type { AccentColour } from "#lib/theme/workspace-colours.ts";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import EditorOverrideRow from "#lib/components/EditorOverrideRow.svelte";
  import InterceptionSetting from "#lib/components/InterceptionSetting.svelte";
  import RootDiskControls from "#lib/components/RootDiskControls.svelte";
  import KeptLoginsList from "#lib/components/KeptLoginsList.svelte";
  import SessionUserSetting from "#lib/components/SessionUserSetting.svelte";
  import SshCommand from "#lib/components/SshCommand.svelte";
  import StartFolderSetting from "#lib/components/StartFolderSetting.svelte";
  import UnknownFields from "#lib/components/UnknownFields.svelte";
  import { page } from "$app/state";
  import {
    LOCAL_LABELS,
    type LocalCategory,
  } from "#lib/decision/local-labels.ts";
  import {
    EMPTY_MEANS,
    extensionsText,
    fontSizeText,
    parseExtensions,
    parseFontSize,
    parseCustomSettings,
    parseKeybindings,
    parseTheme,
    type EditorField,
    type EditorSettings,
  } from "#lib/settings/editor.ts";
  import { focusSetting } from "#lib/settings/focus.ts";
  import { isWorkspaceSetting } from "#lib/workspaces/settings-search.ts";
  import { KeptLogins } from "#lib/stores/kept-logins.svelte.ts";
  import { WorkspaceSettings } from "#lib/stores/workspace-settings.svelte.ts";
  import { workspaceActions as actions } from "#lib/stores/workspace-actions.svelte.ts";
  import { workspaces } from "#lib/stores/workspaces.svelte.ts";
  import { DIRECT_SSH_LABEL } from "#lib/workspaces/direct-ssh.ts";
  import {
    allows,
    diskLabel,
    diskWarned,
    rootDiskLabel,
    rootDiskReading,
  } from "#lib/workspaces/model.ts";
  import {
    ALLOW_OPTIONS,
    CLIPBOARD_OPTIONS,
    SWITCH_OPTIONS,
    cpuChoices,
    fromOnOff,
    memoryChoices,
    onOff,
    sourceLabel,
    type Clipboard,
    type Layer,
    type Option,
    type Source,
  } from "#lib/workspaces/settings.ts";
  import "#lib/theme/controls.css";

  let { part }: { part: Part } = $props();

  const id = $derived(page.params["id"] ?? "");
  const workspace = $derived(workspaces.list.find((w) => w.id === id));
  const settings = new WorkspaceSettings();
  const kept = new KeptLogins();

  let saved = $state<string | null>(null);
  let problem = $state<string | null>(null);
  let restartHint = $state(false);
  let cpusHint = $state(false);
  let captureHint = $state(false);
  /** The Details disclosure starts closed; a link to `#details` opens it. */
  let detailsOpen = $state(false);
  $effect(() => {
    if (part === "general" && page.url.hash === "#details") detailsOpen = true;
  });
  const fid = $props.id();

  // A link to a setting (a search result) lands on its control once the rows are there.
  // `ready` is its own value so a save, which replaces the settings, does not pull focus back.
  const ready = $derived(
    workspace !== undefined && settings.effective !== null,
  );
  $effect(() => {
    const target = page.url.hash.replace(/^#/, "");
    if (ready && isWorkspaceSetting(part, target)) return focusSetting(target);
  });

  // Reload only for another workspace, not on every status change of this one.
  const wid = $derived(workspace?.id);
  $effect(() => {
    if (wid) void settings.load(wid);
  });

  // The kept logins come from Puddle's own record, so the list is cheap to read again when the
  // workspace starts or stops (a login made while it ran is recorded by then).
  const keptId = $derived(workspace?.id);
  const keptStatus = $derived(workspace?.status);
  $effect(() => {
    void keptStatus;
    if (keptId && part === "credentials") void kept.load(keptId, true);
  });

  // Direct SSH can change from the connect step too: read the overrides again when it does.
  const directSsh = $derived(workspace?.direct_ssh);
  let lastDirectSsh: boolean | undefined;
  $effect(() => {
    const now = directSsh;
    if (lastDirectSsh !== undefined && now !== lastDirectSsh && wid) {
      void settings.load(wid, true);
    }
    lastDirectSsh = now;
  });

  const CATEGORIES: LocalCategory[] = [
    "loopback",
    "private",
    "company_network",
    "link_local",
    "metadata",
    "special",
  ];

  /** One line of the table: its value in effect, what the dropdown offers and how a choice is saved. */
  interface SettingRow {
    key: string;
    label: string;
    hint?: string;
    value: string;
    options: Option<string>[];
    source: Source;
    /** Saves a choice; false when it was refused, and the dropdown goes back to `value`. */
    pick: (choice: string) => Promise<boolean>;
    /** Follows the global setting (or Puddle's default) again. */
    reset: () => Promise<boolean>;
    resetLabel?: string;
  }
  interface Group {
    part: Part;
    /** The anchor of the group, for a link from elsewhere. */
    anchor?: string;
    title: string;
    rows: SettingRow[];
  }

  /** Saves a patch of the overrides and says so; a refusal is shown and returns false. */
  async function save(
    patch: Partial<Layer> | ((overrides: Layer) => Partial<Layer>),
    what: string,
  ) {
    saved = null;
    problem = null;
    const result = await settings.change(patch);
    if (result.ok) saved = `${what} saved.`;
    else problem = result.message;
    return result.ok;
  }

  /** A restart note only for a change that waits for the next start of a running workspace. */
  function note(kind: "memory" | "cpus" | "capture" | null, ok: boolean) {
    const running = ok && workspace?.status === "running";
    restartHint = kind === "memory" && running;
    cpusHint = kind === "cpus" && running;
    captureHint = kind === "capture" && running;
  }

  /** On asks the trust text first; off and the global setting save at once. */
  async function saveDirectSsh(value: boolean | null) {
    if (value === true && workspace) {
      actions.requestDirectSsh(workspace, true);
      return false;
    }
    const ok = await save({ direct_ssh: value }, DIRECT_SSH_LABEL);
    if (ok) await workspaces.refresh();
    return ok;
  }

  async function saveAccent(value: AccentColour | null) {
    const ok = await save({ accent: value }, "Colour");
    if (ok) await workspaces.refresh();
  }

  async function savePorts(value: boolean | null) {
    saved = null;
    problem = null;
    const result = await settings.changePorts({ auto_forward: value });
    if (result.ok) saved = "Automatic port forwarding saved.";
    else problem = result.message;
    return result.ok;
  }

  async function saveTool(
    key: "mise" | "repo_code",
    value: boolean | null,
    what: string,
  ) {
    saved = null;
    problem = null;
    const result = await settings.changeTools({ [key]: value });
    if (result.ok) saved = `${what} saved.`;
    else problem = result.message;
    return result.ok;
  }

  /** A yes-or-no row: `save` takes true, false, or null to follow the global setting again. */
  function yesNo(
    key: string,
    label: string,
    resolved: { value: boolean; source: Source },
    options: Option<string>[],
    saveValue: (value: boolean | null) => Promise<boolean>,
    hint?: string,
  ): SettingRow {
    return {
      key,
      label,
      ...(hint ? { hint } : {}),
      value: onOff(resolved.value),
      options,
      source: resolved.source,
      pick: (choice) => saveValue(fromOnOff(choice)),
      reset: () => saveValue(null),
    };
  }

  /**
   * Saves one editor default as this workspace's own. The group goes whole (the API replaces the
   * layer), and a field left empty is "none" where that is a value (extensions, key bindings) and
   * the global value again where it is not.
   */
  function saveEditor<K extends EditorField>(
    key: K,
    value: EditorSettings[K],
    what: string,
  ) {
    const next =
      value === null ? (EMPTY_MEANS[key] as EditorSettings[K]) : value;
    return save((o) => ({ editor: { ...o.editor, [key]: next } }), what);
  }

  /** Makes one editor default follow the global value again. */
  function resetEditor(key: EditorField, what: string) {
    return save((o) => ({ editor: { ...o.editor, [key]: null } }), what);
  }

  /** The groups of this page's part, from the settings in effect. */
  function groupsOf(
    effective: NonNullable<typeof settings.effective>,
  ): Group[] {
    const local = CATEGORIES.map((category) =>
      yesNo(
        `local-${category}`,
        LOCAL_LABELS[category],
        effective.local_toggles[category],
        ALLOW_OPTIONS,
        (value) =>
          save(
            (o) => ({
              local_toggles: { ...o.local_toggles, [category]: value },
            }),
            LOCAL_LABELS[category],
          ),
      ),
    );
    const out: Group[] = [
      {
        part: "general",
        title: "Resources",
        rows: [
          {
            key: "memory",
            label: "Memory",
            hint: "Applies at the next start.",
            value: String(effective.memory.value),
            options: memoryChoices(effective.memory.value),
            source: effective.memory.source,
            pick: async (choice) => {
              const ok = await save({ memory: Number(choice) }, "Memory");
              note("memory", ok);
              return ok;
            },
            reset: async () => {
              const ok = await save({ memory: null }, "Memory");
              note("memory", ok);
              return ok;
            },
          },
          {
            key: "cpus",
            label: "CPUs",
            hint: "Applies at the next start.",
            value: String(effective.cpus.value),
            options: cpuChoices(settings.maxCpus, effective.cpus.value),
            source: effective.cpus.source,
            pick: async (choice) => {
              const ok = await save({ cpus: Number(choice) }, "CPUs");
              note("cpus", ok);
              return ok;
            },
            reset: async () => {
              const ok = await save({ cpus: null }, "CPUs");
              note("cpus", ok);
              return ok;
            },
          },
        ],
      },
      {
        part: "general",
        title: "Access",
        rows: [
          yesNo(
            "direct-ssh",
            DIRECT_SSH_LABEL,
            effective.direct_ssh,
            ALLOW_OPTIONS,
            saveDirectSsh,
            "Lets desktop VS Code, JetBrains and other SSH clients connect.",
          ),
        ],
      },
      {
        part: "editor",
        anchor: "editor",
        title: "Editor",
        rows: [
          {
            key: "clipboard",
            label: "Pages reading the clipboard",
            hint: "Whether pages in the editor window may read it.",
            value: effective.clipboard_read.value,
            options: CLIPBOARD_OPTIONS,
            source: effective.clipboard_read.source,
            pick: (choice) =>
              save({ clipboard_read: choice as Clipboard }, "Clipboard"),
            reset: () => save({ clipboard_read: null }, "Clipboard"),
          },
        ],
      },
      {
        part: "network",
        anchor: "local-destinations",
        title: "Local destinations: whether requests to them may be approved",
        rows: local,
      },
      {
        part: "credentials",
        title: "Logins and credentials",
        rows: [
          yesNo(
            "capture",
            "Keep logins made in this workspace",
            effective.capture_logins,
            SWITCH_OPTIONS,
            async (value) => {
              const ok = await save({ capture_logins: value }, "Login capture");
              note("capture", ok);
              return ok;
            },
            "Puddle holds the real token; the workspace gets a stand-in. Applies at the next start.",
          ),
          yesNo(
            "foreign-warning",
            "Warn when a tool sends a token of its own",
            effective.warn_foreign_credentials,
            SWITCH_OPTIONS,
            (value) =>
              save({ warn_foreign_credentials: value }, "Credential warning"),
            "Names the site and kind of token, never the token.",
          ),
        ],
      },
      {
        part: "ports",
        anchor: "port-forwarding",
        title: "Ports",
        rows: [
          {
            key: "ports-auto-forward",
            label: "Forward new ports to this computer on their own",
            hint: "Off: you get a Forward button instead.",
            value: onOff(settings.ports.auto_forward ?? true),
            options: SWITCH_OPTIONS,
            source:
              settings.ports.auto_forward === null ? "default" : "workspace",
            pick: (choice) => savePorts(fromOnOff(choice)),
            reset: () => savePorts(null),
            resetLabel: "Use the default",
          },
        ],
      },
    ];
    if (settings.globalMise) {
      const tool = (
        key: "mise" | "repo_code",
        label: string,
        what: string,
        hint: string,
      ): SettingRow => {
        const own = settings.tools[key] ?? null;
        return {
          key: `tool-${key}`,
          label,
          hint,
          value: onOff(own ?? true),
          options: SWITCH_OPTIONS,
          source: own === null ? "default" : "workspace",
          pick: (choice) => saveTool(key, fromOnOff(choice), what),
          reset: () => saveTool(key, null, what),
          resetLabel: "Use the default",
        };
      };
      out.push({
        part: "general",
        anchor: "tools",
        title: "Tools",
        rows: [
          tool(
            "mise",
            "Manage this workspace's tools with mise",
            "Tools with mise",
            "Off leaves installed tools as they are.",
          ),
          tool(
            "repo_code",
            "Let mise run the repository's own code",
            "Running repository code",
            "Off: mise does not trust the repository's mise.toml.",
          ),
        ],
      });
    }
    return out.filter((g) => g.part === part);
  }

  /** A dropdown changed: save it, and put it back when the save was refused. */
  async function choose(row: SettingRow, select: HTMLSelectElement) {
    if (!(await row.pick(select.value))) select.value = row.value;
  }
</script>

{#if workspace}
  {#if settings.status === "loading"}
    <p class="muted">Loading settings&hellip;</p>
  {:else if settings.status === "failed" || !settings.overrides || !settings.effective || !settings.global}
    <div role="alert">
      <p class="muted">Couldn't read this workspace's settings.</p>
      {#if settings.reason}<p class="error">{settings.reason}</p>{/if}
    </div>
  {:else}
    {#if part === "general"}
      <UnknownFields fields={settings.unknownFields} />
    {/if}

    <div class="status" aria-live="polite">
      {#if saved}<p class="saved">{saved}</p>{/if}
      {#if problem}<p class="error" role="alert">{problem}</p>{/if}
      {#if restartHint}
        <p>The new memory applies the next time the workspace starts.</p>
      {/if}
      {#if cpusHint}
        <p>The new CPU count applies the next time the workspace starts.</p>
      {/if}
      {#if captureHint}
        <p>The new login setting applies the next time the workspace starts.</p>
      {/if}
    </div>

    <div class="scroll">
      <table aria-label="Settings of {workspace.name}">
        <thead>
          <tr>
            <th scope="col">Setting</th>
            <th scope="col">Value</th>
            <th scope="col">From</th>
          </tr>
        </thead>
        {#each groupsOf(settings.effective) as group (group.title)}
          <tbody>
            <tr class="group">
              <th scope="colgroup" colspan="3" id={group.anchor}>
                {group.title}
              </th>
            </tr>
            {#each group.rows as row (row.key)}
              <tr id="ws-{row.key}" data-setting={row.key}>
                <th scope="row">
                  <span id="{fid}-{row.key}">{row.label}</span>
                  {#if row.hint}
                    <span class="hint" id="{fid}-{row.key}-hint">
                      {row.hint}
                    </span>
                  {/if}
                </th>
                <td>
                  <select
                    class="pick"
                    aria-labelledby="{fid}-{row.key}"
                    aria-describedby={row.hint
                      ? `${fid}-${row.key}-hint`
                      : undefined}
                    value={row.value}
                    onchange={(e) => void choose(row, e.currentTarget)}
                  >
                    {#each row.options as option (option.value)}
                      <option value={option.value}>{option.label}</option>
                    {/each}
                  </select>
                </td>
                <td class="from">
                  {#if row.source !== "default"}<span class="meta wrap">
                      {sourceLabel(row.source)}
                    </span>{/if}
                  {#if row.source === "workspace"}
                    <button
                      type="button"
                      class="reset"
                      aria-label="{row.resetLabel ??
                        'Use the global setting'} again for {row.label}"
                      onclick={() => void row.reset()}
                    >
                      {row.resetLabel ?? "Use global"}
                    </button>
                  {/if}
                </td>
              </tr>
            {/each}
            {#if group.title === "Access" && workspace.direct_ssh}
              <tr>
                <td colspan="3"><SshCommand {workspace} /></td>
              </tr>
            {/if}
          </tbody>
        {/each}
        {#if part === "editor"}
          <tbody>
            <EditorOverrideRow
              id="editor-theme"
              label="Editor colour theme"
              hint="Empty follows the system colour scheme."
              value={settings.effective.editor.colour_theme.value ?? ""}
              source={settings.effective.editor.colour_theme.source}
              parse={parseTheme}
              onsave={(v) =>
                v === null
                  ? resetEditor("colour_theme", "Editor colour theme")
                  : saveEditor("colour_theme", v, "Editor colour theme")}
              onreset={() => resetEditor("colour_theme", "Editor colour theme")}
            />
            <EditorOverrideRow
              id="editor-font-size"
              label="Font size (pixels)"
              hint="From 8 to 40."
              value={fontSizeText(settings.effective.editor.font_size.value)}
              source={settings.effective.editor.font_size.source}
              parse={parseFontSize}
              onsave={(v) =>
                v === null
                  ? resetEditor("font_size", "Font size")
                  : saveEditor("font_size", v, "Font size")}
              onreset={() => resetEditor("font_size", "Font size")}
            />
            <EditorOverrideRow
              id="editor-extensions"
              label="Extensions to install"
              hint="One publisher.name per line. Replaces the global list."
              value={extensionsText(settings.effective.editor.extensions.value)}
              source={settings.effective.editor.extensions.source}
              parse={parseExtensions}
              multiline
              onsave={(v) => saveEditor("extensions", v, "Extensions")}
              onreset={() => resetEditor("extensions", "Extensions")}
            />
            <EditorOverrideRow
              id="editor-keybindings"
              label="Key bindings"
              hint="A JSON array. Replaces the global bindings."
              value={settings.effective.editor.keybindings.value ?? ""}
              source={settings.effective.editor.keybindings.source}
              parse={parseKeybindings}
              multiline
              onsave={(v) => saveEditor("keybindings", v, "Key bindings")}
              onreset={() => resetEditor("keybindings", "Key bindings")}
            />
            <EditorOverrideRow
              id="editor-custom-settings"
              label="Custom editor settings"
              hint="A JSON object, no comments. Replaces the global settings."
              value={settings.effective.editor.settings.value ?? ""}
              source={settings.effective.editor.settings.source}
              parse={parseCustomSettings}
              multiline
              onsave={(v) =>
                saveEditor("settings", v, "Custom editor settings")}
              onreset={() => resetEditor("settings", "Custom editor settings")}
            />
          </tbody>
        {/if}
        {#if part === "credentials"}
          <tbody>
            <tr>
              <td colspan="3">
                <KeptLoginsList
                  store={kept}
                  workspaceId={workspace.id}
                  workspaceLabel={workspace.name}
                  reload={() => void kept.load(workspace.id)}
                />
              </td>
            </tr>
          </tbody>
        {/if}
        {#if part === "network"}
          <tbody>
            <tr>
              <td colspan="3"><InterceptionSetting id={workspace.id} /></td>
            </tr>
          </tbody>
        {/if}
        {#if part === "general"}
          {@const rootFull = diskWarned(workspace, "root")}
          {@const volumeFull = diskWarned(workspace, "volume")}
          <tbody>
            <tr class="group">
              <th scope="colgroup" colspan="3" id="advanced">Advanced</th>
            </tr>
            <tr id="ws-colour">
              <th scope="row">Colour</th>
              <td colspan="2">
                <AccentPicker
                  label="Workspace colour"
                  value={settings.effective.accent.value}
                  onchange={saveAccent}
                />
                <p class="hint">
                  Marks this workspace in the list, on its page, in its
                  terminals and on its requests. Applies at once.
                </p>
              </td>
            </tr>
            <tr>
              <td colspan="3"><StartFolderSetting {workspace} /></td>
            </tr>
            <tr>
              <td colspan="3"><SessionUserSetting {workspace} /></td>
            </tr>
            <tr>
              <td colspan="3">
                <details id="details" class="details" bind:open={detailsOpen}>
                  <summary>
                    <span class="label">Details</span>
                    <span class="hint">
                      Image, disk size and disk space{rootFull || volumeFull
                        ? " (a disk is nearly full)"
                        : ""}.
                    </span>
                  </summary>
                  <dl>
                    <div id="ws-image" tabindex="-1">
                      <dt>Image</dt>
                      <dd class="mono image" title={workspace.image}>
                        {workspace.image.split("@")[0]}
                      </dd>
                    </div>
                    {#if rootDiskLabel(workspace) !== null}
                      <div id="ws-root-disk" tabindex="-1">
                        <dt>Root disk</dt>
                        <dd class:full={rootFull}>
                          {rootDiskLabel(workspace)}{rootDiskReading(
                            workspace,
                          )}{rootFull ? " (nearly full)" : ""}
                        </dd>
                      </div>
                    {/if}
                    <div id="ws-disk" tabindex="-1">
                      <dt>Disk</dt>
                      <dd class:full={volumeFull}>
                        {diskLabel(workspace)}{volumeFull
                          ? " (nearly full)"
                          : ""}
                      </dd>
                    </div>
                    <div id="ws-disk-space" tabindex="-1">
                      <dt>Disk space</dt>
                      <dd><RootDiskControls {workspace} /></dd>
                    </div>
                  </dl>
                </details>
              </td>
            </tr>
          </tbody>
          <tbody class="danger">
            <tr class="group">
              <th scope="colgroup" colspan="3" id="danger">Danger</th>
            </tr>
            <tr id="ws-delete">
              <th scope="row">
                Delete workspace
                <span class="hint">
                  {#if workspace.status === "volume_missing"}
                    The disk is already gone; this removes the workspace from
                    Puddle.
                  {:else}
                    Removes the workspace and its disk.
                  {/if}
                </span>
              </th>
              <td colspan="2">
                <button
                  type="button"
                  class="btn deny"
                  disabled={!allows(workspace, "delete") &&
                    workspace.status !== "running"}
                  onclick={() => void actions.askDelete(workspace)}
                >
                  <Trash2 aria-hidden="true" size={16} />{actions.checking ===
                  workspace.id
                    ? "Checking…"
                    : "Delete workspace…"}
                </button>
                {#if !allows(workspace, "delete") && workspace.status !== "running" && workspace.busy === null}
                  <p class="why">Stop the workspace before deleting it.</p>
                {/if}
              </td>
            </tr>
          </tbody>
        {/if}
      </table>
    </div>
  {/if}
{/if}

<style>
  .muted {
    margin: 0 0 var(--space-3);
    color: var(--color-text-muted);
  }
  .status {
    min-height: 1.5rem;
    margin-bottom: var(--space-2);
  }
  .status p {
    margin: 0;
  }
  .saved {
    color: var(--color-success);
  }
  .error {
    color: var(--color-danger);
  }
  /* A table too wide for the window scrolls inside its own box, never the page. */
  .scroll {
    overflow-x: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
  }
  thead th {
    padding: var(--space-2) var(--space-3);
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    text-align: start;
  }
  tbody th,
  tbody td {
    padding: var(--space-3);
    border-top: 1px solid var(--color-border-subtle);
    text-align: start;
    vertical-align: top;
  }
  tbody th[scope="row"] {
    width: 40%;
    font-weight: 600;
  }
  tr.group th {
    padding-top: var(--space-6);
    border-top: 0;
    border-bottom: 2px solid var(--color-border);
    font-size: var(--text-md);
  }
  .hint {
    display: block;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    font-weight: 400;
  }
  .pick {
    max-width: 100%;
  }
  .from {
    white-space: nowrap;
  }
  .reset {
    margin-inline-start: var(--space-2);
    padding: 0;
    border: 0;
    background: none;
    color: var(--color-accent);
    font: inherit;
    font-size: var(--text-sm);
    text-decoration: underline;
    cursor: pointer;
  }
  /* The full name is the title; a name wider than the cell is cut with an ellipsis, not broken. */
  .image {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .details summary {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-2);
    min-height: 24px;
    cursor: pointer;
  }
  .details .label {
    font-weight: 600;
  }
  .details dl {
    display: grid;
    gap: var(--space-3);
    margin: var(--space-3) 0 0;
  }
  .details dl > div {
    display: grid;
    grid-template-columns: minmax(7rem, 14rem) minmax(0, 1fr);
    gap: var(--space-3);
  }
  .details dt {
    font-weight: 600;
  }
  .details dd {
    margin: 0;
    min-width: 0;
  }
  .full {
    color: var(--color-warning);
    font-weight: 600;
  }
  .danger tr.group th {
    border-bottom-color: var(--color-danger);
    color: var(--color-danger);
  }
  .why {
    margin: var(--space-2) 0 0;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }

  @media (max-width: 760px) {
    tbody th[scope="row"] {
      width: auto;
    }
    .from {
      white-space: normal;
    }
    .details dl > div {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--space-1);
    }
    .pick {
      width: 100%;
      min-width: 0;
    }
  }
</style>
