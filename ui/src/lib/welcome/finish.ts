// SPDX-License-Identifier: AGPL-3.0-or-later
// Ends the first-run flow: records that it is done and opens the workspace list. The list opens
// even when Puddle could not keep that, so a failing service never traps the user in the flow;
// the toast says why, and that the flow may come back. `to` is where the user goes next; null
// leaves that to the caller.
import { goto } from "$app/navigation";
import { firstRun } from "#lib/stores/first-run.svelte.ts";
import { toasts } from "#lib/stores/toasts.svelte.ts";

export async function finishFlow(
  to: string | null = "/workspaces",
): Promise<void> {
  const result = await firstRun.complete();
  if (!result.ok) {
    toasts.push(
      `Puddle couldn't record that setup is done: ${result.message} It may show again next time.`,
      { tone: "error" },
    );
  }
  if (to !== null) await goto(to);
}
