// SPDX-License-Identifier: AGPL-3.0-or-later
// The destinations Puddle refuses by design (UDP that is not DNS, and IPv6), grouped for the
// workspace's Network tab. Pure: the records come from the audit API, nothing here reads it.
import type { AuditEntry } from "#lib/audit/model.ts";

/** The reason codes of a refusal that no rule can change. */
export const REFUSED_REASONS = ["udp_unsupported", "ipv6_unsupported"] as const;
export type RefusedReason = (typeof REFUSED_REASONS)[number];

/** How far back the list looks. */
export const REFUSED_WINDOW_MS = 3_600_000;

/** One plain sentence per reason. */
export const REFUSED_SENTENCES: Record<RefusedReason, string> = {
  udp_unsupported:
    "Puddle carries only TCP and DNS, so a tool that sends UDP (QUIC, WireGuard or NTP, for example) gets no answer.",
  ipv6_unsupported:
    "Puddle does not carry IPv6, so a tool that connects to an IPv6 address gets a refusal.",
};

export const REFUSED_LABELS: Record<RefusedReason, string> = {
  udp_unsupported: "UDP",
  ipv6_unsupported: "IPv6",
};

export interface RefusedDestination {
  reason: RefusedReason;
  /** `192.0.2.9:9999` or `[2001:db8::9]:443`. */
  destination: string;
  /** How many records name it (the agent reports a destination at most once every 10 seconds). */
  count: number;
  /** Epoch ms of the newest record. */
  lastSeen: number;
}

export function isRefusedReason(value: string): value is RefusedReason {
  return (REFUSED_REASONS as readonly string[]).includes(value);
}

function destinationOf(host: string, port: number | null): string {
  const name = host.includes(":") ? `[${host}]` : host;
  return port === null ? name : `${name}:${port}`;
}

/** The refused destinations in `entries`, the most recently seen first. */
export function refusedDestinations(
  entries: readonly AuditEntry[],
): RefusedDestination[] {
  const found = new Map<string, RefusedDestination>();
  for (const { record } of entries) {
    if (
      record.type !== "connection" ||
      record.decision !== "blocked" ||
      record.host === null ||
      !isRefusedReason(record.reason)
    )
      continue;
    const destination = destinationOf(record.host, record.port);
    const key = `${record.reason} ${destination}`;
    const seen = found.get(key);
    if (seen) {
      seen.count += 1;
      seen.lastSeen = Math.max(seen.lastSeen, record.ts);
    } else {
      found.set(key, {
        reason: record.reason,
        destination,
        count: 1,
        lastSeen: record.ts,
      });
    }
  }
  return [...found.values()].sort(
    (a, b) =>
      b.lastSeen - a.lastSeen || a.destination.localeCompare(b.destination),
  );
}

/** Activity filtered on one workspace and one reason, over the same hour. */
export function refusedActivityHref(
  workspace: string,
  reason: RefusedReason,
): string {
  const params = new URLSearchParams({
    workspace,
    q: reason,
    range: "1h",
  });
  return `/activity?${params.toString()}`;
}
