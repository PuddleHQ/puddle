// SPDX-License-Identifier: AGPL-3.0-or-later
// Three stream events become notices: a credential a workspace asked for that Puddle can't read
// ("sign in"), a push or fetch the workspace's repository table refused ("allow it"), and a Git
// host's `401` that no identity could answer ("attach an identity"). None opens a window or
// changes a list by itself: the sign-in is a link to the page with its
// button, and the table changes only when the user clicks the notice's action.
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import {
  asCredentialEvent,
  type CredentialSignInNeeded,
  type GitAccessDenied,
  type GitNoIdentity,
} from "#lib/identities/events.ts";
import { isStoredLine } from "#lib/identities/model.ts";
import { repoName } from "#lib/identities/repo.ts";
import { sentence } from "#lib/format/sentence.ts";
import type { Notifier } from "./notifier.ts";

/** What the sign-in notice needs to know of the identities. */
export interface IdentityLookup {
  bySource(description: string): { id: number } | undefined;
  /** Reads the identities if no screen has yet, so a notice can link to the right one. */
  ensureLoaded(): Promise<void>;
  /** Remembers that a workspace could not read this source, so the identity screens say "Sign in needed". */
  markSignedOut(description: string): void;
  onReadable(listener: (description: string) => void): () => void;
}

export interface CredentialNoticeDeps {
  notifier: Notifier;
  identities: IdentityLookup;
  api?: Pick<ApiClient, "GET" | "POST" | "PUT">;
}

const signInKey = (source: string) => `sign-in:${source}`;
const noIdentityKey = (e: GitNoIdentity) =>
  `git-no-identity:${e.workspace}:${e.host}`;
/** The refused repository as the request spelled it (the row's own key is lower-case). */
const shownName = (e: GitAccessDenied) =>
  repoName({ host: e.host, owner: e.owner, repo: e.shown });
const deniedKey = (e: GitAccessDenied) =>
  `git-denied:${e.workspace}:${e.access}:${e.host}/${e.owner}/${e.repo}`;

export class CredentialNotices {
  readonly #notifier: Notifier;
  readonly #identities: IdentityLookup;
  readonly #api: Pick<ApiClient, "GET" | "POST" | "PUT">;

  constructor(deps: CredentialNoticeDeps) {
    this.#notifier = deps.notifier;
    this.#identities = deps.identities;
    this.#api = deps.api ?? defaultApi;
  }

  /** Raises the notice an event calls for; false when the event is not one of these. */
  handle(raw: unknown): boolean {
    const event = asCredentialEvent(raw);
    if (!event) return false;
    if (event.type === "credential_sign_in_needed") void this.#signIn(event);
    else if (event.type === "git_no_identity") this.#noIdentity(event);
    else this.#denied(event);
    return true;
  }

  /** Listens for credentials that read again, and withdraws their notices. */
  start(): () => void {
    return this.#identities.onReadable((source) =>
      this.#notifier.resolve(signInKey(source)),
    );
  }

  async #signIn(event: CredentialSignInNeeded): Promise<void> {
    this.#identities.markSignedOut(event.source);
    // A source that reads again while the identities load has nothing left to sign in to.
    let readAgain = false;
    const stopWatching = this.#identities.onReadable((source) => {
      if (source === event.source) readAgain = true;
    });
    try {
      await this.#identities.ensureLoaded();
    } finally {
      stopWatching();
    }
    if (readAgain) return;
    const identity = this.#identities.bySource(event.source);
    const href = identity ? `/identities/${identity.id}` : "/identities";
    if (isStoredLine(event.source)) {
      this.#notifier.notify({
        key: signInKey(event.source),
        tone: "warning",
        title: `${event.host} did not accept a pasted token: ${event.source}.`,
        detail: `A workspace's request to ${event.host} was refused. There is no sign-in for a pasted token: Edit the identity and paste a new token.`,
        link: { href, label: "Edit" },
      });
      return;
    }
    this.#notifier.notify({
      key: signInKey(event.source),
      tone: "warning",
      title: `Sign-in needed: Puddle can't read ${event.source}.`,
      detail: `A workspace asked ${event.host} for it, so that request failed. Sign in from Identities; Puddle never opens a sign-in window by itself.`,
      link: { href, label: "Sign in" },
    });
  }

  #noIdentity(event: GitNoIdentity): void {
    this.#notifier.notify({
      key: noIdentityKey(event),
      tone: "warning",
      title: `${workspaces.labelOf(event.workspace)}: ${repoName(event)} answered 401, and no identity covers ${event.owner}.`,
      detail: `If it is a private repository, attach an identity that covers ${event.owner} on ${event.host} to the workspace; Puddle adds no credential on its own. A public repository answers without one.`,
      link: {
        href: `/workspaces/${encodeURIComponent(event.workspace)}/git`,
        label: "Git tab",
      },
    });
  }

  #denied(event: GitAccessDenied, failure?: string): void {
    const name = shownName(event);
    const refused = event.access === "push" ? "a push to" : "a fetch from";
    this.#notifier.notify({
      key: deniedKey(event),
      tone: "warning",
      title: `${workspaces.labelOf(event.workspace)}: ${refused} ${name} was refused.`,
      detail: `${failure ? `${failure} ` : ""}It is not in the workspace's allowed repositories for ${event.access}. Click the button to allow it, or open the workspace's Git tab > Repositories and tick ${event.access === "push" ? "Push" : "Pull"} for it.`,
      action: {
        label: `Allow ${event.access} for ${event.shown}`,
        run: () => this.#allow(event),
      },
      link: {
        href: `/workspaces/${encodeURIComponent(event.workspace)}/git`,
        label: "Git tab",
      },
    });
  }

  /** Lists the repository with the refused access on (and a row that exists keeps its other toggle). */
  async #allow(event: GitAccessDenied): Promise<void> {
    const name = shownName(event);
    try {
      const path = { params: { path: { id: event.workspace } } };
      const { data: git } = await this.#api.GET(
        "/api/workspaces/{id}/git",
        path,
      );
      if (!git) throw new Error("no answer");
      const row = git.repos.find(
        (r) =>
          r.host === event.host &&
          r.owner === event.owner &&
          r.repo === event.repo,
      );
      const pull = event.access === "pull";
      const result = row
        ? await this.#api.PUT("/api/workspaces/{id}/git/repos/{repo}", {
            params: { path: { id: event.workspace, repo: row.id } },
            body: { pull: pull || row.pull, push: !pull || row.push },
          })
        : await this.#api.POST("/api/workspaces/{id}/git/repos", {
            ...path,
            body: {
              host: event.host,
              owner: event.owner,
              repo: event.repo,
              pull,
              push: !pull,
            },
          });
      if (!result.data) {
        this.#denied(
          event,
          sentence(result.error?.message ?? `Puddle couldn't list ${name}`),
        );
        return;
      }
      // The notice says what changed, where the user is looking, whatever page that is.
      this.#notifier.notify({
        key: deniedKey(event),
        tone: "info",
        title: `${workspaces.labelOf(event.workspace)} may now ${event.access} ${name}.`,
        link: {
          href: `/workspaces/${encodeURIComponent(event.workspace)}/git`,
          label: "Git tab",
        },
      });
    } catch {
      this.#denied(
        event,
        `Puddle couldn't list ${name}: its service isn't answering.`,
      );
    }
  }
}
