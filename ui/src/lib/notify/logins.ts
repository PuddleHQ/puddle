// SPDX-License-Identifier: AGPL-3.0-or-later
// The notice for a login made inside a workspace that Puddle could not capture, or could not
// use after a restart. Capture is on by default and is meant to be invisible, so every case where
// it does not work says so: the first five fail the login (the real token never reaches the
// workspace, the tool is told why and asks again), the next two mean the login already in the
// workspace does not work (the tool will ask for a new sign-in, or its stand-in is refused), and
// an unnamed problem says only that.
import { workspaces } from "#lib/stores/workspaces.svelte.ts";
import { api as defaultApi, type ApiClient } from "#lib/api/client.ts";
import type { components } from "#lib/api/schema.d.ts";
import { sentence } from "#lib/format/sentence.ts";
import type { Notifier } from "./notifier.ts";
import type { NoticeAction } from "./notices.svelte.ts";

type Event = components["schemas"]["Event"];
export type LoginProblem = Extract<Event, { type: "login_problem" }>;
type Kind = components["schemas"]["LoginProblemKind"];

const KINDS: readonly Kind[] = [
  "store_unavailable",
  "unexpected_answer",
  "unusable_token",
  "bound_token",
  "unnamed_token",
  "unreadable",
  "capture_off",
  "unknown",
];

const WHY: Record<Kind, string> = {
  store_unavailable:
    "Puddle can't keep tokens in this computer's credential store, so it stopped the sign-in: the real token never reached this workspace. Unlock the credential store or start it, then sign in again inside the workspace.",
  unexpected_answer:
    "Puddle could not read the service's answer, so it stopped the sign-in: the real token never reached this workspace. Try signing in again; if it keeps failing, the service changed how it answers.",
  unusable_token:
    "the token has a form Puddle cannot imitate, so it stopped the sign-in: the real token never reached this workspace. If you need this service in the workspace, turn login capture off in the workspace settings; the real token then lands in the workspace.",
  bound_token:
    "the service ties its token to a key of the tool's own, which Puddle cannot stand in for, so it stopped the sign-in: the real token never reached this workspace. If you need this service in the workspace, turn login capture off in the workspace settings; the real token then lands in the workspace.",
  unnamed_token:
    "the service's answer carries a token Puddle does not know how to keep, so it stopped the sign-in: the real token never reached this workspace. If you need this service in the workspace, turn login capture off in the workspace settings; the real token then lands in the workspace.",
  unreadable:
    "Puddle could not read the login it kept for this workspace from the credential store, so the tool will ask you to sign in again. Sign in inside the workspace to keep a new login.",
  capture_off:
    "login capture is off for this workspace, but the login was made while it was on, so the workspace holds a stand-in that no service accepts. Turn login capture on in the workspace settings and restart the workspace to use it again, or sign in again inside the workspace.",
  unknown:
    "Puddle ran into a problem with this login that this version cannot describe. The login may not work and may not be protected. Signing in again inside the workspace may help.",
};

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null;

/** The event when it is a login problem with the right field types; anything else is ignored. */
export function asLoginProblem(raw: unknown): LoginProblem | null {
  if (!isObject(raw) || raw["type"] !== "login_problem") return null;
  const kind = raw["kind"];
  return typeof raw["workspace"] === "string" &&
    typeof raw["service"] === "string" &&
    typeof kind === "string" &&
    KINDS.includes(kind as Kind)
    ? (raw as LoginProblem)
    : null;
}

export const loginKey = (e: LoginProblem) =>
  `login:${e.workspace}:${e.service}:${e.kind}`;

const keptLogin = (kind: Kind) =>
  kind === "unreadable" || kind === "capture_off";

function titleFor(e: LoginProblem): string {
  const login = `${e.service} login in ${workspaces.labelOf(e.workspace)}`;
  if (keptLogin(e.kind)) return `${login} can't be used.`;
  if (e.kind === "unknown") return `${login} has a problem.`;
  return `${login} was stopped.`;
}

/** The confirmation before a kept login is forgotten, from the notice and from the settings list. */
export function forgetConfirm(label: string, service: string) {
  return {
    title: `Forget the ${service} login in ${label}?`,
    summary: `Puddle deletes the ${service} sign-in it saved for ${label} from this computer's credential store.`,
    detail: `${service} inside ${label} stops working with its current login and asks you to sign in again. Other workspaces and other services are not touched.`,
    confirmLabel: "Forget login",
  };
}

/**
 * Forgets the login Puddle kept for a service: its saved tokens leave the credential store. A
 * failure throws the API's own words (a store that refuses says how to try again). Nothing kept
 * any more (forgotten from another window, or the workspace is gone) counts as done: what the
 * click wanted is true.
 */
export async function forgetKeptLogin(
  api: Pick<ApiClient, "DELETE">,
  workspace: string,
  service: string,
): Promise<void> {
  let result;
  try {
    result = await api.DELETE("/api/workspaces/{id}/logins/{service}", {
      params: { path: { id: workspace, service } },
    });
  } catch {
    throw new Error("Puddle's service isn't answering. Try again.");
  }
  if (result.response.status === 404) return;
  if (result.error) {
    throw new Error(
      sentence(result.error.message || "Puddle couldn't forget the login"),
    );
  }
}

/** Ends the notices about a kept login that was just forgotten. */
export function endKeptLoginNotices(
  notifier: Pick<Notifier, "resolve">,
  workspace: string,
  service: string,
): void {
  for (const kind of ["capture_off", "unreadable"] as const) {
    notifier.resolve(
      loginKey({ type: "login_problem", workspace, service, kind }),
    );
  }
}

export class LoginNotices {
  readonly #notifier: Notifier;
  readonly #api: Pick<ApiClient, "DELETE">;

  constructor(notifier: Notifier, api: Pick<ApiClient, "DELETE"> = defaultApi) {
    this.#notifier = notifier;
    this.#api = api;
  }

  /** The button that forgets the login a kept-login notice is about; the notice goes with it. */
  #forget(e: LoginProblem): NoticeAction {
    return {
      label: `Forget ${e.service} login`,
      confirm: forgetConfirm(workspaces.labelOf(e.workspace), e.service),
      run: async () => {
        await forgetKeptLogin(this.#api, e.workspace, e.service);
        endKeptLoginNotices(this.#notifier, e.workspace, e.service);
      },
    };
  }

  /** Raises the notice a login problem calls for; false when the event is not one. */
  handle(raw: unknown): boolean {
    const event = asLoginProblem(raw);
    if (!event) return false;
    this.#notifier.notify({
      key: loginKey(event),
      tone: "warning",
      title: titleFor(event),
      detail: WHY[event.kind][0]!.toUpperCase() + WHY[event.kind].slice(1),
      ...(keptLogin(event.kind) ? { action: this.#forget(event) } : {}),
      link: {
        href: `/workspaces/${encodeURIComponent(event.workspace)}/settings`,
        label: "Workspace settings",
      },
    });
    return true;
  }
}
