// SPDX-License-Identifier: AGPL-3.0-or-later
import type { AccentColour } from "#lib/theme/workspace-colours.ts";
import { copyName, type Workspace } from "./model.ts";
import {
  directoryOf,
  newRow,
  withoutCredentials,
  type RowDraft,
} from "./repo-rows.ts";

/**
 * What the New workspace screen holds, kept while you leave it and come back (a link elsewhere, the
 * back button). It lives in memory only: a reload starts fresh, and nothing here is a secret.
 */
export interface WorkspaceDraft {
  rows: RowDraft[];
  name: string;
  nameTouched: boolean;
  image: string;
  memoryGib: string;
  cpusChosen: number | null;
  startFolder: string;
}

let saved: WorkspaceDraft | null = null;

export const savedDraft = (): WorkspaceDraft | null => saved;
export const saveDraft = (draft: WorkspaceDraft): void => {
  saved = draft;
};
export const clearDraft = (): void => {
  saved = null;
};

/** A draft that also carries the colour, for the form opened from an existing workspace. */
export type LikeDraft = WorkspaceDraft & { accent: AccentColour | null };

/**
 * What "New workspace like this" fills the create form with, from a workspace's record.
 * Copied: the repositories (each cloned fresh from its address, with its directory when that is not
 * the one the address gives), the name (`<name> 2`, the next free), image, memory, the workspace's
 * own CPU count (`cpus`: `null` follows the default) and colour, and the start folder. Nothing else
 * comes along: no identity or login (each row chooses as a new one does), no password (an address
 * loses any user name and password), no file of the disk.
 */
export function draftFromWorkspace(
  w: Workspace,
  all: readonly Pick<Workspace, "name">[],
  cpus: number | null,
): LikeDraft {
  return {
    rows: w.repositories.map((repo, i) => {
      const url = withoutCredentials(repo.url);
      const row = newRow(i + 1, url);
      if (repo.directory !== directoryOf(url)) row.directory = repo.directory;
      return row;
    }),
    name: copyName(w.name, all),
    nameTouched: true,
    image: w.image,
    memoryGib: String(w.memory_mib / 1024),
    cpusChosen: cpus,
    startFolder: w.start_folder ?? "",
    accent: w.accent,
  };
}
