// SPDX-License-Identifier: AGPL-3.0-or-later
// The global settings as the screen shows them: the wording of the Microsoft server consent,
// what each control offers, and how an edit becomes the whole document the API replaces.
import type { components } from "#lib/api/schema.d.ts";
import { formatMib } from "#lib/workspaces/model.ts";

type S = components["schemas"];
export type GlobalView = S["GlobalSettingsView"];
export type GlobalBody = Required<S["GlobalSettingsRequest"]>;
export type Layer = S["SettingsLayer"];
export type Ui = S["UiPrefs"];
export type VsCodeServer = S["VsCodeServer"];
export type GlobalTools = S["GlobalTools"];
export type Limits = S["Limits"];
export type Consent = S["Consent"];
export type ServerChoice = NonNullable<VsCodeServer["server"]>;
export type CloseBehaviour = NonNullable<Ui["close_behaviour"]>;

/** The API's own words for a damaged settings file, from whichever read said so. */
export function unreadableReason(
  ...errors: ({ error: string; message: string } | undefined)[]
): string | null {
  return (
    errors.find((e) => e?.error === "settings_unreadable")?.message ?? null
  );
}

/** The licence the user accepts. Its URL is also the version of the terms recorded with the consent. */
export const MS_TERMS_URL = "https://code.visualstudio.com/license/server";
export const MS_TERMS_VERSION = MS_TERMS_URL;

/** The words of the enable popup. The first sentence is fixed: the user's licensee consent covers it. */
export const MS_POPUP = {
  title: "Use Microsoft's VS Code server?",
  statement: "Puddle downloads the server from Microsoft",
  rest: "and starts it in your workspace. By continuing you accept the Microsoft VS Code Server licence terms as your own licence. Puddle does not ship, change or keep a copy of the server.",
  licenceLink: "Microsoft VS Code Server licence terms",
  telemetry: "Allow the server to send telemetry to Microsoft",
  accept: "Accept and use Microsoft's server",
  decline: "Keep code-server",
} as const;

/** The toast after the user accepts the popup: what was chosen, what happens next, how to undo it. */
export const microsoftChosenToast = (telemetry: boolean): string =>
  "Microsoft's VS Code server is on. You accepted Microsoft's licence terms, and " +
  `telemetry is ${telemetry ? "on" : "off"}. ` +
  "Puddle downloads the server from Microsoft the next time you open isolated VS Code, " +
  "so that first open can take a little longer: approve Microsoft's download hosts in the Inbox " +
  "when they ask. You can go back to code-server in Settings.";

export const CODE_SERVER_NOTE =
  "Some extensions may not be listed: it is not Microsoft's official VS Code, so it uses the Open VSX registry instead of Microsoft's Marketplace.";
export const MICROSOFT_NOTE =
  "Microsoft's VS Code server, downloaded by Puddle from Microsoft.";

export const serverNote = (server: ServerChoice): string =>
  server === "microsoft" ? MICROSOFT_NOTE : CODE_SERVER_NOTE;

/** Whether choosing Microsoft's server must first show the popup: no consent for these exact terms. */
export function needsMicrosoftConsent(consent: Consent): boolean {
  return !(
    consent.state === "granted" && consent.terms_version === MS_TERMS_VERSION
  );
}

/** The server in use: an unset choice is code-server. */
export const serverOf = (view: GlobalView): ServerChoice =>
  view.vscode_server.server ?? "code_server";

export const GLOBAL_MEMORY_MIB: readonly number[] = [
  2048, 4096, 8192, 12_288, 16_384, 24_576, 32_768,
];

/** Sizes to offer for the default memory, with the one in effect added when it is not standard. */
export function memorySizes(
  current: number,
): { value: number; label: string }[] {
  const sizes = new Set([...GLOBAL_MEMORY_MIB, current]);
  return [...sizes]
    .sort((a, b) => a - b)
    .map((mib) => ({ value: mib, label: formatMib(mib) }));
}

export const GRACE_MIN = 30;
export const GRACE_MAX = 86_400;

/** The reconnection grace in seconds from what was typed, or the reason it cannot be used. */
export function parseGrace(
  text: string,
): { ok: true; secs: number } | { ok: false; message: string } {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed))
    return { ok: false, message: "Enter a whole number of seconds." };
  const secs = Number(trimmed);
  if (secs < GRACE_MIN || secs > GRACE_MAX)
    return {
      ok: false,
      message: `Use between ${GRACE_MIN} and ${GRACE_MAX} seconds.`,
    };
  return { ok: true, secs };
}

export const DISK_WARNING_MIN = 50;
export const DISK_WARNING_MAX = 100;
export const DISK_WARNING_DEFAULT = 95;

/** The disk warning threshold in percent from what was typed, or the reason it cannot be used. */
export function parseDiskWarning(
  text: string,
): { ok: true; percent: number } | { ok: false; message: string } {
  const trimmed = text.trim().replace(/\s*%$/, "");
  if (!/^\d+$/.test(trimmed))
    return { ok: false, message: "Enter a whole number of percent." };
  const percent = Number(trimmed);
  if (percent < DISK_WARNING_MIN || percent > DISK_WARNING_MAX)
    return {
      ok: false,
      message: `Use between ${DISK_WARNING_MIN} and ${DISK_WARNING_MAX} percent.`,
    };
  return { ok: true, percent };
}

export type LogLevel = NonNullable<Ui["log_level"]>;

export const LOG_LEVEL_OPTIONS: { value: LogLevel; label: string }[] = [
  { value: "error", label: "Errors only" },
  { value: "warn", label: "Warnings" },
  { value: "info", label: "Normal (default)" },
  { value: "debug", label: "Debug: detail for each step" },
  { value: "trace", label: "Trace: every step, very long" },
];

export const CLOSE_OPTIONS: { value: CloseBehaviour; label: string }[] = [
  { value: "tray", label: "Keep running in the tray" },
  { value: "quit", label: "Quit Puddle" },
];

export const LOCAL_EXPLAIN: Record<string, string> = {
  loopback:
    "Services on your own machine, like a database in Docker Desktop. Turning this on also lets the workspace reach any service listening on this computer's 127.0.0.1, and the ports other workspaces forwarded to this computer.",
  private: "Your home or office network (10.x, 192.168.x, ...).",
  company_network:
    "Destinations your company's VPN, private-access client or DNS suffixes mark as internal. Puddle reads those signals on Windows only; on other systems this switch changes nothing.",
  link_local: "169.254.x.x and fe80::, usually device discovery.",
  metadata: "Instance metadata endpoints such as 169.254.169.254.",
  special: "Carrier-grade NAT, benchmarking and similar ranges.",
};

/**
 * The document a save sends: today's values, with the parts being changed replaced, and the
 * revision they were read at, so the service refuses it if someone else changed them since.
 */
export function bodyFrom(
  view: GlobalView,
  patch: {
    layer?: Partial<Omit<Layer, "editor">> & {
      editor?: Partial<NonNullable<Layer["editor"]>>;
    };
    toggles?: Partial<NonNullable<Layer["local_toggles"]>>;
    server?: Partial<VsCodeServer>;
    ui?: Partial<Ui>;
    tools?: Partial<GlobalTools>;
    limits?: Partial<Limits>;
  } = {},
): GlobalBody {
  return {
    workspace_defaults: {
      ...view.workspace_defaults,
      ...patch.layer,
      // The editor group is one object on the wire, but a patch names only the fields it changes.
      editor: {
        ...view.workspace_defaults.editor,
        ...patch.layer?.editor,
      },
      local_toggles: {
        ...view.workspace_defaults.local_toggles,
        ...patch.layer?.local_toggles,
        ...patch.toggles,
      },
    },
    vscode_server: { ...view.vscode_server, ...patch.server },
    ui: { ...view.ui, ...patch.ui },
    tools: { ...view.tools, ...patch.tools },
    limits: { ...view.limits, ...patch.limits },
    revision: view.revision,
  };
}

/**
 * Whether Puddle manages tools with mise in workspaces: an unset global switch is on, and a build
 * without the mise layer (the v0.1 build) never does.
 */
export const miseManaged = (view: GlobalView): boolean =>
  view.mise_available && (view.tools.mise ?? true);
