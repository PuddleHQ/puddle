// SPDX-License-Identifier: AGPL-3.0-or-later
// The third-party licence texts, a lazy chunk the About section fetches when it is opened. On its
// own so a test can make the fetch fail (a tab left open across an upgrade asks for a chunk that
// is gone): vitest cannot mock a `?raw` import by its path.

/** The text of THIRD-PARTY-NOTICES.txt; rejects when its chunk cannot be fetched. */
export async function noticesText(): Promise<string> {
  return (await import("../../../../THIRD-PARTY-NOTICES.txt?raw")).default;
}
