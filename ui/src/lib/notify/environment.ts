// SPDX-License-Identifier: AGPL-3.0-or-later
// Notices for two background failures a workspace's tabs cannot show unless they are open: a
// change to its variables or secrets that did not reach it while it ran, and a kept port forward
// that could not be opened again at a start. Each says why and links to the tab that fixes it.
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { asEnvFailed } from "#lib/environment/events.ts";
import {
  asPortForwardFailed,
  asPortListening,
  asPortPinsUnreadable,
} from "#lib/workspaces/ports.ts";
import { tabHref } from "#lib/workspaces/tabs.ts";
import type { Notifier } from "./notifier.ts";

export class EnvironmentNotices {
  readonly #notifier: Notifier;
  readonly #portNotice: () => boolean;

  /** `portNotice` says whether a port that began to listening is announced (read at each event). */
  constructor(notifier: Notifier, portNotice: () => boolean) {
    this.#notifier = notifier;
    this.#portNotice = portNotice;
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
    const listening = asPortListening(raw);
    if (listening) {
      // Handled, but silent: the port stays on the Ports tab either way.
      if (!this.#portNotice()) return true;
      const name = workspaces.labelOf(listening.workspace);
      const forwarded = listening.host_port !== null;
      this.#notifier.notify({
        key: `listening:${listening.workspace}:${listening.guest_port}`,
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
