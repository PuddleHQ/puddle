// SPDX-License-Identifier: AGPL-3.0-or-later
// Notices for two background failures a workspace's tabs cannot show unless they are open: a
// change to its variables or secrets that did not reach it while it ran, and a kept port forward
// that could not be opened again at a start. Each says why and links to the tab that fixes it.
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { asEnvFailed } from "#lib/environment/events.ts";
import {
  asPortForwardFailed,
  asPortListening,
  asPortsChanged,
  asPortPinsUnreadable,
} from "#lib/workspaces/ports.ts";
import { tabHref } from "#lib/workspaces/tabs.ts";
import type { Notifier } from "./notifier.ts";

/** What a listening notice said, so a later change of the workspace's ports can end it. */
interface Announced {
  workspace: string;
  port: number;
  /** It said the port is open on this computer. */
  forwarded: boolean;
}

const listeningKey = (workspace: string, port: number) =>
  `listening:${workspace}:${port}`;

export class EnvironmentNotices {
  readonly #notifier: Notifier;
  readonly #portNotice: () => boolean;
  readonly #api: Pick<ApiClient, "GET">;
  readonly #announced = new Map<string, Announced>();

  /** `portNotice` says whether a port that began to listening is announced (read at each event). */
  constructor(
    notifier: Notifier,
    portNotice: () => boolean,
    api: Pick<ApiClient, "GET"> = defaultApi,
  ) {
    this.#notifier = notifier;
    this.#portNotice = portNotice;
    this.#api = api;
  }

  /**
   * Ends the listening notices of `workspace` that no longer hold: the port stopped listening,
   * its forward closed, or the workspace stopped. Reads the list once; a failed read leaves them.
   * Only notices raised before the read began are judged: a newer one is about a newer state.
   */
  async #endStale(workspace: string): Promise<void> {
    const judged = [...this.#announced].filter(
      ([, a]) => a.workspace === workspace,
    );
    if (judged.length === 0) return;
    try {
      const { data } = await this.#api.GET("/api/workspaces/{id}/ports", {
        params: { path: { id: workspace } },
      });
      if (!data) return;
      for (const [key, a] of judged) {
        const row = data.ports.find((p) => p.guest_port === a.port);
        const holds =
          data.running && row?.listening && (!a.forwarded || row.forwarded);
        if (holds) continue;
        this.#announced.delete(key);
        this.#notifier.resolve(key);
      }
    } catch {
      // The notice stays until the next change of the ports.
    }
  }

  /** Raises the notice for one of the two events; false for any other event. */
  handle(raw: unknown): boolean {
    const env = asEnvFailed(raw);
    if (env) {
      this.#notifier.notify({
        key: `env:${env.workspace}`,
        tone: "warning",
        title: `A change to the environment of ${workspaces.labelOf(env.workspace)} did not reach it.`,
        detail: env.reason,
        link: {
          href: tabHref(env.workspace, "environment"),
          label: "Open the environment",
        },
      });
      return true;
    }
    const port = asPortForwardFailed(raw);
    if (port) {
      this.#notifier.notify({
        key: `port:${port.workspace}:${port.guest_port}`,
        tone: "warning",
        title: `Port ${port.guest_port} of ${workspaces.labelOf(port.workspace)} could not be forwarded to 127.0.0.1:${port.host_port}.`,
        detail: port.reason,
        link: {
          href: tabHref(port.workspace, "ports"),
          label: "Open the ports",
        },
      });
      return true;
    }
    const pins = asPortPinsUnreadable(raw);
    if (pins) {
      this.#notifier.notify({
        key: `port-pins:${pins.workspace}`,
        tone: "warning",
        title: `The kept port forwards of ${workspaces.labelOf(pins.workspace)} could not be read, so none was opened.`,
        detail: `${pins.reason}. They stay saved and are tried again at the next start.`,
        link: {
          href: tabHref(pins.workspace, "ports"),
          label: "Open the ports",
        },
      });
      return true;
    }
    const changed = asPortsChanged(raw);
    if (changed !== null) {
      void this.#endStale(changed);
      return true;
    }
    const listening = asPortListening(raw);
    if (listening) {
      // Handled, but silent: the port stays on the Ports tab either way.
      if (!this.#portNotice()) return true;
      const name = workspaces.labelOf(listening.workspace);
      const forwarded = listening.host_port !== null;
      const key = listeningKey(listening.workspace, listening.guest_port);
      this.#announced.set(key, {
        workspace: listening.workspace,
        port: listening.guest_port,
        forwarded,
      });
      this.#notifier.notify({
        key,
        tone: "info",
        title: forwarded
          ? `Port ${listening.guest_port} of ${name} is open on this computer at 127.0.0.1:${listening.host_port}.`
          : `Port ${listening.guest_port} of ${name} started listening.`,
        detail: forwarded
          ? "Puddle forwarded it on its own. Stop the forward or turn this off in the workspace's settings."
          : "It is not forwarded. Forward it from the Ports tab to open it on this computer.",
        link: {
          href: tabHref(listening.workspace, "ports"),
          label: forwarded ? "Open the ports" : "Forward it",
        },
      });
      return true;
    }
    return false;
  }
}
