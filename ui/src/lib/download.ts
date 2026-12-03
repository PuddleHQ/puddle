// SPDX-License-Identifier: AGPL-3.0-or-later
// Hands a file the page holds to the browser's download. One place, so a blocked download
// cleans up the same way everywhere.

/**
 * Offers `blob` to the user as a download named `name`. Throws when the browser blocks the click;
 * the link is gone and the blob's address revoked by then. Otherwise the address stays valid for
 * `keepMs`: some web views start the download after the click returns and drop it if the address
 * is gone.
 */
export function download(blob: Blob, name: string, keepMs: number): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  try {
    link.click();
  } catch (e) {
    URL.revokeObjectURL(url);
    throw e;
  } finally {
    link.remove();
  }
  setTimeout(() => URL.revokeObjectURL(url), keepMs);
}
