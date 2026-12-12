// SPDX-License-Identifier: AGPL-3.0-or-later
// The three interception modes in plain words: one name and one warning each, shared by the
// workspace row, the global setting and the first-run step so they never disagree.
import type { components } from "#lib/api/schema.d.ts";

export type Mode = components["schemas"]["InterceptionMode"];

/** In the order the choice is offered. */
export const MODES: readonly Mode[] = [
  "all",
  "all_except_curated",
  "known_only",
];

/** What the mode is called in a list. */
export const MODE_NAMES: Record<Mode, string> = {
  all: "All HTTPS traffic",
  all_except_curated: "All except sites known to break",
  known_only: "Only where a rule needs it",
};

/** What the mode costs: shown wherever the mode is chosen or in force. */
export const MODE_WARNINGS: Record<Mode, string> = {
  all:
    "Method and path rules work on every host. A tool with its own " +
    "trust store fails on first contact with each host.",
  all_except_curated:
    "As above, except a list of hosts known to break, which pass through.",
  known_only: "On other hosts a rule can only allow or deny the whole host.",
};

/** What the first-run step preselects and skipping the setup takes. */
export const DEFAULT_MODE: Mode = "all_except_curated";

/** What "learn from rejections" does, said next to its switch. */
export const LEARNING_NOTE =
  "When a tool refuses Puddle's certificate for a host, Puddle passes that host " +
  "through for 12 hours and puts it on the learned list of the workspace, where " +
  "you can make it permanent or try decrypting it again.";
