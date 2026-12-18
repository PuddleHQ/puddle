// SPDX-License-Identifier: AGPL-3.0-or-later
// Putting host files into a workspace from its page: a Ctrl+V of files copied in the file manager
// uploads each one to the workspace's `/workspace/uploads` and says where it landed. One upload
// route serves this and any later drop zone.
import { api } from "#lib/api/client.ts";
import { readFailure } from "#lib/stores/read-failure.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";

export type Uploaded =
  | { ok: true; name: string; path: string }
  | { ok: false; name: string; reason: string };

/** Sends one file; the answer names the path it got (a taken name is numbered, never replaced). */
export async function uploadFile(
  workspaceId: string,
  file: File,
  folder?: string,
): Promise<Uploaded> {
  try {
    const { data, error, response } = await api.POST(
      "/api/workspaces/{id}/uploads/{name}",
      {
        params: {
          path: { id: workspaceId, name: file.name },
          ...(folder === undefined ? {} : { query: { folder } }),
        },
        // The file goes as it is; the typed body is a byte list, which the serializer skips.
        body: file as unknown as number[],
        bodySerializer: (body: unknown) => body as BodyInit,
        headers: { "Content-Type": "application/octet-stream" },
      },
    );
    return data
      ? { ok: true, name: file.name, path: data.path }
      : { ok: false, name: file.name, reason: readFailure(error, response) };
  } catch {
    return {
      ok: false,
      name: file.name,
      reason: readFailure(undefined, undefined),
    };
  }
}

/** The files a paste carries (none for a paste of text). */
export function pastedFiles(event: ClipboardEvent): File[] {
  return Array.from(event.clipboardData?.files ?? []);
}

/** The pages of a workspace that take pasted files: the overview and the terminal. */
export const PASTE_TABS: readonly string[] = ["", "terminal"];

/**
 * Uploads the files of a paste one after the other, with a toast for each: where it landed (with
 * a button that copies the path) or why it did not.
 */
export async function uploadPasted(
  workspaceId: string,
  files: readonly File[],
  copy: (text: string) => Promise<void> = (text) =>
    navigator.clipboard.writeText(text),
): Promise<void> {
  for (const file of files) {
    const progress = toasts.push(`Uploading ${file.name}…`, { ms: 600_000 });
    const result = await uploadFile(workspaceId, file);
    toasts.dismiss(progress);
    if (result.ok) {
      toasts.push(`Uploaded ${result.name} to ${result.path}`, {
        ms: 10_000,
        action: {
          label: "Copy path",
          run: () => copy(result.path).catch(() => undefined),
        },
      });
    } else {
      toasts.push(`Could not upload ${result.name}. ${result.reason}`, {
        tone: "error",
        ms: 10_000,
      });
    }
  }
}
