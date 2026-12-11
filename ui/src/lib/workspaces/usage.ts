// SPDX-License-Identifier: AGPL-3.0-or-later
// What the Overview's resource bars say, from the usage answer and the workspace's own figures.
import type { WorkspaceUsage } from "#lib/stores/workspace-usage.svelte.ts";
import { formatMib } from "./model.ts";

/** Percent of `of` that `used` is, whole numbers within 0 to 100; `null` when `of` is empty. */
export function percent(used: number, of: number): number | null {
  if (of <= 0) return null;
  return Math.max(0, Math.min(100, Math.round((used * 100) / of)));
}

/** `37 % of 4 vCPUs`: the CPU bar's share is of every vCPU the workspace has. */
export function cpuBar(
  usage: WorkspaceUsage,
): { percent: number; label: string } | null {
  if (usage.cpu_percent === null || usage.cpus <= 0) return null;
  const share = percent(usage.cpu_percent, usage.cpus * 100) ?? 0;
  return { percent: share, label: `${share} % of ${vcpus(usage.cpus)}` };
}

/** `1 vCPU`, `4 vCPUs`. */
export const vcpus = (n: number): string =>
  `${n} ${n === 1 ? "vCPU" : "vCPUs"}`;

/** `1.2 GiB of 4 GiB`, with the share for the bar; `null` when the figure is missing. */
export function figureBar(
  figure: WorkspaceUsage["memory"],
): { percent: number; label: string } | null {
  if (!figure) return null;
  return {
    percent: percent(figure.used_mib, figure.total_mib) ?? 0,
    label: `${formatMib(figure.used_mib)} of ${formatMib(figure.total_mib)}`,
  };
}
