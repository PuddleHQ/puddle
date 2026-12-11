// SPDX-License-Identifier: AGPL-3.0-or-later
// The settings of one workspace and where each is, for the search box of the workspace Settings tab.
// Each `id` is the element id of the row on its page (WorkspaceSettingsTable and the cards in it);
// a test renders every part and checks both ways: an entry whose id is not on its page, and a row
// of a page that is not here.

import type { Part } from "#lib/components/WorkspaceSettingsTable.svelte";
import { LOCAL_LABELS } from "#lib/decision/local-labels.ts";
import { DIRECT_SSH_LABEL } from "#lib/workspaces/direct-ssh.ts";
import { tabHref } from "#lib/workspaces/tabs.ts";

/** The pages of the Settings tab that are not the table: a result opens the page, with no hash. */
export type PageSlug = "environment" | "shell-init" | "ssh-agent";

export interface WorkspaceSettingEntry {
  /** The element id of the setting on its page; the search links to `<page>#<id>`. A page entry's id is `page-<slug>` and has no element. */
  id: string;
  part: Part | PageSlug;
  label: string;
  /** More words that should find it. */
  words: string;
}

/** The page of the workspace each part of the table is on, as the tab and page names. */
export const PART_WHERE: Readonly<Record<Part | PageSlug, string>> = {
  environment: "Environment",
  "shell-init": "Shell init",
  "ssh-agent": "SSH agent",
  general: "General",
  credentials: "Credentials",
  editor: "Editor",
  network: "Network",
  ports: "Ports",
};

const PART_SLUG: Readonly<Record<Part | PageSlug, string>> = {
  environment: "environment",
  "shell-init": "shell-init",
  "ssh-agent": "ssh-agent",
  general: "settings",
  credentials: "credentials",
  editor: "editor",
  network: "network",
  ports: "ports",
};

const entry = (
  part: Part | PageSlug,
  id: string,
  label: string,
  words = "",
): WorkspaceSettingEntry => ({ id, part, label, words });

const LOCAL_WORDS: Record<keyof typeof LOCAL_LABELS, string> = {
  loopback: "localhost 127.0.0.1 local address",
  private: "lan 192.168 10. home office",
  link_local: "169.254 automatic address",
  metadata: "169.254.169.254 cloud instance credentials",
  special: "multicast reserved broadcast",
  company_network: "vpn intranet corporate",
};

export const WORKSPACE_SETTINGS: readonly WorkspaceSettingEntry[] = [
  entry("general", "ws-memory", "Memory", "ram gigabytes resources"),
  entry("general", "ws-cpus", "CPUs", "cores processors threads resources"),
  entry(
    "general",
    "ws-direct-ssh",
    DIRECT_SSH_LABEL,
    "vs code jetbrains access",
  ),
  entry(
    "general",
    "ws-tool-mise",
    "Manage this workspace's tools with mise",
    "tools installed versions",
  ),
  entry(
    "general",
    "ws-tool-repo_code",
    "Let mise run the repository's own code",
    "tools trust mise.toml",
  ),
  entry("general", "ws-colour", "Colour", "accent workspace colour advanced"),
  entry(
    "general",
    "start-folder",
    "Start folder",
    "directory path open advanced",
  ),
  entry("general", "session-user", "User", "run as account session advanced"),
  entry("general", "ws-image", "Image", "details container advanced"),
  entry("general", "ws-root-disk", "Root disk", "details size full advanced"),
  entry("general", "ws-disk", "Disk", "details size full volume advanced"),
  entry(
    "general",
    "ws-disk-space",
    "Disk space",
    "reclaim reset grow bigger root disk details advanced",
  ),
  entry("general", "ws-delete", "Delete workspace", "remove danger"),

  entry(
    "credentials",
    "ws-capture",
    "Keep logins made in this workspace",
    "capture stand-in token",
  ),
  entry(
    "credentials",
    "ws-foreign-warning",
    "Warn when a tool sends a token of its own",
    "credential foreign",
  ),
  entry("credentials", "ws-kept-logins", "Kept logins", "forget saved"),

  entry(
    "editor",
    "ws-clipboard",
    "Pages reading the clipboard",
    "paste copy editor window",
  ),
  entry("editor", "ws-editor-theme", "Editor colour theme", "dark light"),
  entry("editor", "ws-editor-font-size", "Font size (pixels)", "text editor"),
  entry(
    "editor",
    "ws-editor-extensions",
    "Extensions to install",
    "publisher plugins vsix",
  ),
  entry(
    "editor",
    "ws-editor-keybindings",
    "Key bindings",
    "keyboard shortcuts",
  ),
  entry(
    "editor",
    "ws-editor-custom-settings",
    "Custom editor settings",
    "json settings.json",
  ),

  ...(Object.keys(LOCAL_LABELS) as (keyof typeof LOCAL_LABELS)[]).map((c) =>
    entry(
      "network",
      `ws-local-${c}`,
      LOCAL_LABELS[c],
      `local destinations ${LOCAL_WORDS[c]}`,
    ),
  ),
  entry(
    "network",
    "ws-interception-mode",
    "Which hosts to decrypt",
    "interception tls proxy",
  ),

  entry(
    "ports",
    "ws-ports-auto-forward",
    "Forward new ports to this computer on their own",
    "port forwarding automatic",
  ),

  entry(
    "environment",
    "page-environment",
    "Environment",
    "variables env vars secrets api keys dotenv",
  ),
  entry(
    "shell-init",
    "page-shell-init",
    "Shell init",
    "init script startup script bashrc profile login shell",
  ),
  entry(
    "ssh-agent",
    "page-ssh-agent",
    "SSH agent",
    "ssh keys agent forwarding git host key",
  ),
];

/** The settings whose name or words contain every word typed, in list order. */
export function searchWorkspaceSettings(
  query: string,
): WorkspaceSettingEntry[] {
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return [];
  return WORKSPACE_SETTINGS.filter((s) => {
    const hay = `${s.label} ${s.words} ${PART_WHERE[s.part]}`.toLowerCase();
    return terms.every((t) => hay.includes(t));
  });
}

/** The address a search result opens for a workspace. */
export const workspaceSettingHref = (
  workspaceId: string,
  s: WorkspaceSettingEntry,
): string => {
  const page = tabHref(workspaceId, PART_SLUG[s.part]);
  return s.id.startsWith("page-") ? page : `${page}#${s.id}`;
};

/** Whether an id is a workspace setting of this part, so a hash that names one lands on it. */
export const isWorkspaceSetting = (part: Part, id: string): boolean =>
  WORKSPACE_SETTINGS.some((s) => s.part === part && s.id === id);
