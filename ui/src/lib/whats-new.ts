// SPDX-License-Identifier: AGPL-3.0-or-later
// The "what's new" banner after an upgrade: what to do for the version this window runs, given the
// version it last saw. Nothing here fetches; the banner links the release's notes on GitHub.
import { REPOSITORY_URL } from "#lib/nav.ts";

type Parsed = { core: [number, number, number]; pre: string | null };

function parse(text: string): Parsed | null {
  const m = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/.exec(text.trim());
  if (!m) return null;
  return {
    core: [Number(m[1]), Number(m[2]), Number(m[3])],
    pre: m[4] ?? null,
  };
}

/** Orders two versions: negative when `a` is older than `b`. A pre-release is older than its release. */
function compare(a: Parsed, b: Parsed): number {
  for (let i = 0; i < 3; i++) {
    if (a.core[i] !== b.core[i]) return a.core[i]! - b.core[i]!;
  }
  if (a.pre === b.pre) return 0;
  if (a.pre === null) return 1;
  if (b.pre === null) return -1;
  return a.pre < b.pre ? -1 : 1;
}

/**
 * What the window does at launch: `announce` shows the banner (and records the version), `record`
 * only records it (a fresh install, or a downgrade, so a later upgrade shows its banner), `none`
 * leaves everything alone (the same version, a version that can't be read, or not knowing yet
 * whether this is a fresh install).
 */
export type Decision = "announce" | "record" | "none";

/**
 * `setUp` tells a fresh install from an upgrade when no version was stored: the first-run flow has
 * been through (true), has not (false), or Puddle could not say (null). Builds before the stored
 * version existed (v0.2.0, v0.2.1) left nothing behind but that fact, so an install that has been
 * set up and stores no version is an upgrade from one of them.
 */
export function decide(
  last: string | null,
  current: string,
  setUp: boolean | null,
): Decision {
  const now = parse(current);
  if (!now) return "none";
  const before = last === null ? null : parse(last);
  if (!before) {
    if (setUp === null) return "none";
    return setUp ? "announce" : "record";
  }
  const order = compare(before, now);
  if (order === 0) return "none";
  return order < 0 ? "announce" : "record";
}

/** The release's notes page on GitHub; the release tag is `v` plus the version. */
export const releaseNotesUrl = (version: string): string =>
  `${REPOSITORY_URL}/releases/tag/v${encodeURIComponent(version)}`;
