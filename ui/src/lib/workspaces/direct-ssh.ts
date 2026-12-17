// SPDX-License-Identifier: AGPL-3.0-or-later
// The words about direct SSH, in one place: the trust text shown once when it is turned on, and
// the labels the connect step, the workspace settings and the global settings share.

/** What the switch is called wherever it appears. */
export const DIRECT_SSH_LABEL = "Allow direct SSH";

/** The global default's name: the first-run step and the Workspaces settings page both use it. */
export const DIRECT_SSH_DEFAULT_LABEL = `${DIRECT_SSH_LABEL} by default`;

/** What the switch opens up, in the words of someone who has not met SSH. */
export const DIRECT_SSH_HINT =
  "The first connection asks you to approve the editor's server download in the Inbox.";

/** The trust text: said once, when the switch is turned on. */
export const TRUST_DETAIL =
  "Code in the workspace, its repository included, runs with your rights on this computer when you connect with desktop VS Code: it can read your VS Code secrets, a signed-in GitHub token included, and run commands here through a local terminal. Turning the switch off later does not undo what already ran. Only allow it for code you trust. Puddle adds one Include line to the top of ~/.ssh/config and changes nothing else; your settings there for all hosts (extra keys, RemoteForward, SendEnv, SetEnv) apply to these connections.";

export interface TrustWords {
  title: string;
  summary: string;
  detail: string;
  confirmLabel: string;
}

/** The confirmation for one workspace. */
export const trustWordsFor = (name: string): TrustWords => ({
  title: `Allow direct SSH to ${name}?`,
  summary: `${name} becomes a trusted workspace: desktop VS Code and other SSH tools can connect to it.`,
  detail: TRUST_DETAIL,
  confirmLabel: DIRECT_SSH_LABEL,
});

/** The confirmation for the global default: it reaches every workspace that sets no switch of its own. */
export const TRUST_WORDS_GLOBAL: TrustWords = {
  title: `${DIRECT_SSH_DEFAULT_LABEL}?`,
  summary:
    "Turns direct SSH on for every workspace that has no switch of its own, new and existing. This effectively gives the sandbox remote code execution on the host device, breaking every security boundary.",
  detail: TRUST_DETAIL,
  confirmLabel: "Allow by default",
};

/** The badge text on a workspace that has direct SSH on. */
export const TRUSTED_LABEL = "Trusted";
export const TRUSTED_TITLE =
  "Direct SSH is on: desktop VS Code and other SSH tools can connect, and code in this workspace can reach this computer through them.";

/** The entry Puddle writes into its ssh config for a workspace: the user, key and bridge are in it. */
export const sshCommand = (id: string): string => `ssh puddle-${id}`;
