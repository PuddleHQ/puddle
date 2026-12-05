// SPDX-License-Identifier: AGPL-3.0-or-later
// What the activity log card says about the log's size and how long it is kept. Pure: nothing here
// touches the page or the network.
import type { components } from "#lib/api/schema.d.ts";
import { bytesLabel } from "./model.ts";

export type AuditSize = components["schemas"]["AuditSize"];

const DAY_MS = 86_400_000;

/** What the database file holds now: its size less the free pages. This is what fills the disk. */
function fileInUse(size: AuditSize): number {
  return size.file_bytes - size.free_bytes;
}

/** Whether the database file is over the size Puddle warns at. */
export function isLarge(size: AuditSize): boolean {
  return fileInUse(size) > size.warn_bytes;
}

/** The warning above the numbers; nothing while the log is a normal size. */
export function largeWarning(size: AuditSize): string | null {
  return isLarge(size)
    ? `The activity log is getting large: its file holds ${bytesLabel(fileInUse(size))}, and Puddle warns at ${bytesLabel(size.warn_bytes)}. Keep it for fewer days to make it smaller.`
    : null;
}

/** A count with its unit, "1 record" or "2 records". */
export function recordsLabel(count: number): string {
  return `${count.toLocaleString("en")} ${count === 1 ? "record" : "records"}`;
}

/** Records and bytes together, "12 records, 3.4 KB". */
export function growthLabel(records: number, bytes: number): string {
  return `${recordsLabel(records)}, ${bytesLabel(bytes)}`;
}

/** The average weekly growth per day, from the last 7 days. */
export function perDayLabel(size: AuditSize): string {
  return `${bytesLabel(Math.round(size.bytes_last_week / 7))} a day`;
}

/** How old the oldest record is, "about 3 days", or why there is none. */
export function oldestLabel(size: AuditSize, now: number): string {
  if (size.oldest_ts === null) return "No records yet";
  const days = Math.floor(Math.max(0, now - size.oldest_ts) / DAY_MS);
  const date = new Date(size.oldest_ts).toISOString().slice(0, 10);
  if (days === 0) return `${date} (today)`;
  return `${date} (${days} ${days === 1 ? "day" : "days"} ago)`;
}

/** What keeping the log for `days` deletes: nothing, or the records older than the cutoff. */
export type Deletion =
  { deletes: false } | { deletes: true; atLeast: number; oldestDays: number };

/**
 * Whether the new number of days deletes records now, and how many at least. The service reports
 * no count by age, so the bound comes from the last-day and last-week counts: a cutoff of one day
 * or less deletes at least every record older than a day, of a week or less every one older than a
 * week. A longer keep has no count, only the age of the oldest record.
 */
export function deletionFor(
  size: AuditSize,
  days: number,
  now: number,
): Deletion {
  if (size.oldest_ts === null || size.oldest_ts >= now - days * DAY_MS) {
    return { deletes: false };
  }
  const older =
    days <= 1
      ? size.records - size.records_last_day
      : days <= 7
        ? size.records - size.records_last_week
        : 0;
  return {
    deletes: true,
    atLeast: Math.max(0, older),
    oldestDays: Math.floor((now - size.oldest_ts) / DAY_MS),
  };
}

/** The sentence that says what a Save deletes; empty when it deletes nothing. */
export function deletionLabel(change: Deletion, days: number): string {
  if (!change.deletes) return "";
  const unit = days === 1 ? "day" : "days";
  const count =
    change.atLeast > 0
      ? `at least ${recordsLabel(change.atLeast)}, and every other one`
      : "every record";
  return `Saving deletes ${count} older than ${days} ${unit} (the oldest is ${change.oldestDays} ${change.oldestDays === 1 ? "day" : "days"} old). They can't be brought back.`;
}

/** The days typed in the box as a number, or why it is not one; the server judges the range. */
export function parseDays(
  text: string,
): { ok: true; days: number } | { ok: false; message: string } {
  const trimmed = text.trim();
  if (!/^-?\d+$/.test(trimmed)) {
    return { ok: false, message: "Type a whole number of days." };
  }
  const days = Number(trimmed);
  if (!Number.isSafeInteger(days)) {
    return { ok: false, message: "Type a whole number of days." };
  }
  return { ok: true, days };
}
