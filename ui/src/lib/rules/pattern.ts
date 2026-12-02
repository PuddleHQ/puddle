// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * `*.example.com` for a suffix pattern (stored as `.example.com`, `example.com` or already
 * `*.example.com`), the host itself for an exact one. The one spelling every table, filter and
 * message uses.
 */
export function patternLabel(pattern: {
  pattern: string;
  pattern_kind: "exact" | "suffix";
}): string {
  if (pattern.pattern_kind !== "suffix" || pattern.pattern.startsWith("*")) {
    return pattern.pattern;
  }
  return `*${pattern.pattern.startsWith(".") ? "" : "."}${pattern.pattern}`;
}
