// SPDX-License-Identifier: AGPL-3.0-or-later
// A stand-in for the identities, workspace Git and credentials endpoints, for unit and component
// tests, in the shape openapi-fetch returns them. It keeps real state (so a change shows up in the
// next read) and refuses a collision the way the host does. Not shipped (tests import it).
import type {
  AccountProfile,
  Credential,
  CredentialDraft,
  FoundAccounts,
  Identity,
  Source,
} from "#lib/identities/model.ts";
import { describeSource } from "#lib/identities/model.ts";
import type {
  RepoRow,
  WorkspaceGit,
} from "#lib/stores/workspace-git.svelte.ts";
import { copy } from "./copy.ts";

export function ghSource(account = "me", host = "github.com"): Source {
  return { kind: "gh", host, account };
}

export function credential(
  over: Partial<Credential> & { owners?: string[]; rest?: boolean } = {},
): Credential {
  const { owners, rest, ...fields } = over;
  return {
    host: "github.com",
    source: ghSource(),
    covers: { owners: owners ?? [], rest_of_host: rest ?? true },
    last_check: null,
    ...fields,
  };
}

/** What the host answers for a credential it has not read yet. */
function withoutRecord(drafts: CredentialDraft[]): Credential[] {
  return drafts.map((c) => ({ ...c, last_check: null }));
}

export function profile(over: Partial<AccountProfile> = {}): AccountProfile {
  return {
    account: null,
    name: null,
    email: null,
    notes: [],
    organisations: [],
    problem: null,
    ...over,
  };
}

export function identity(id: number, over: Partial<Identity> = {}): Identity {
  return {
    id,
    label: `Identity ${id}`,
    author: { name: `Name ${id}`, email: `id${id}@example.com` },
    credentials: [credential()],
    signing: "none",
    is_default: id === 1,
    workspaces: [],
    created_at: 1_000,
    changed_at: 1_000,
    ...over,
  };
}

export function repoRow(id: number, over: Partial<RepoRow> = {}): RepoRow {
  return {
    id,
    host: "github.com",
    owner: "acme",
    repo: `repo-${id}`,
    pull: true,
    push: true,
    push_block: null,
    created_at: 1_000,
    ...over,
  };
}

interface Git {
  ids: number[];
  repos: RepoRow[];
  /** The workspace's own switch; `null` follows the default. */
  push: boolean | null;
  pull: boolean | null;
}

type Body = Record<string, unknown>;
interface Init {
  params?: { path: Record<string, string | number> };
  body?: Body;
}

export class FakeIdentities {
  identities: Identity[] = [];
  git: Record<string, Git> = {};
  /** The default of the two switches for new workspaces. */
  gitDefaults = { only_push_listed: true, only_pull_listed: false };
  found: FoundAccounts = { accounts: [], problems: [] };
  /** Lines (`describeSource`) of the credentials that cannot be read. */
  unreadable = new Set<string>();
  signIn: { code: string | null; url: string | null } = {
    code: "ABCD-1234",
    url: "https://github.com/login/device",
  };
  /** When set, the next sign-in answers only after it (a slow browser start); the answer is the one set when it began. */
  signInGate: Promise<void> | null = null;
  /** What a sign-in does to `unreadable`: it makes the credential readable, as a finished one does. */
  signInFixes = true;
  /** Lines (`describeSource`) of the credentials whose token the Git host refuses, with its words. */
  hostRefuses = new Map<string, string>();
  /** What the Git host says of an account, by `describeSource`; a source left out answers a problem. */
  profiles: Record<string, AccountProfile> = {};
  /** When set, a profile answer waits for it (a slow host). */
  profileGate: Promise<void> | null = null;
  tokens: string[] = [];
  calls: string[] = [];
  bodies: unknown[] = [];
  down = false;
  /** Refuse the next write with this status and message. */
  refuse: { status: number; message: string; error?: string } | null = null;
  #id = 100;
  #row = 500;

  private reply(status: number, data?: unknown, error?: string) {
    const response = { status, ok: status < 400 } as Response;
    if (status < 400) return { data: copy(data), response };
    const refusal = this.refuse;
    this.refuse = null;
    return {
      error: {
        error:
          refusal?.error ?? error ?? (status === 422 ? "invalid" : "internal"),
        message: refusal?.message ?? "refused",
      },
      response,
    };
  }

  #ws(name: string | number | undefined): Git {
    const key = String(name);
    return (this.git[key] ??= { ids: [], repos: [], push: null, pull: null });
  }

  #view(name: string): WorkspaceGit {
    const g = this.#ws(name);
    return {
      workspace: name,
      identities: g.ids
        .map((id) => this.identities.find((i) => i.id === id))
        .filter((i): i is Identity => i !== undefined),
      repos: g.repos,
      only_push_listed: g.push ?? this.gitDefaults.only_push_listed,
      only_pull_listed: g.pull ?? this.gitDefaults.only_pull_listed,
      push_from: g.push === null ? "default" : "own",
      pull_from: g.pull === null ? "default" : "own",
    };
  }

  /** The host's refusal when two identities of one list cover the same place, or `null`. */
  #collision(ids: number[]): string | null {
    const list = ids
      .map((id) => this.identities.find((i) => i.id === id))
      .filter((i): i is Identity => i !== undefined);
    for (const [at, a] of list.entries()) {
      for (const b of list.slice(at + 1)) {
        for (const x of a.credentials) {
          for (const y of b.credentials) {
            if (x.host !== y.host) continue;
            const owner = x.covers.owners.find((o) =>
              y.covers.owners.includes(o),
            );
            if (owner) {
              return `${a.label} and ${b.label} both cover ${x.host}/${owner}; narrow one`;
            }
            if (x.covers.rest_of_host && y.covers.rest_of_host) {
              return `${a.label} and ${b.label} both cover the rest of ${x.host}; narrow one`;
            }
          }
        }
      }
    }
    return null;
  }

  #sync(): void {
    this.identities = this.identities.map((i) => ({
      ...i,
      workspaces: Object.entries(this.git)
        .filter(([, g]) => g.ids.includes(i.id))
        .map(([name]) => name),
    }));
  }

  GET = async (path: string, init: Init = {}) => {
    this.calls.push(`GET ${path}`);
    if (this.down) throw new TypeError("down");
    this.#sync();
    if (path === "/api/identities")
      return this.reply(200, { identities: this.identities });
    if (path === "/api/credentials/found") return this.reply(200, this.found);
    if (path === "/api/identities/git-defaults")
      return this.reply(200, this.gitDefaults);
    if (path === "/api/workspaces/{id}/git") {
      return this.reply(200, this.#view(String(init.params?.path["id"])));
    }
    return this.reply(404);
  };

  POST = async (path: string, init: Init = {}) => {
    this.calls.push(`POST ${path}`);
    this.bodies.push(init.body);
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    const body = init.body ?? {};
    switch (path) {
      case "/api/credentials/profile": {
        await this.profileGate;
        const line = describeSource(body["source"] as Source);
        return this.reply(
          200,
          this.profiles[line] ??
            profile({
              problem: {
                code: "unreachable",
                message: "the host could not be reached",
                needs_sign_in: false,
              },
            }),
        );
      }
      case "/api/identities": {
        const made = identity(this.#id++, {
          label: String(body["label"]),
          author: body["author"] as Identity["author"],
          credentials: withoutRecord(body["credentials"] as CredentialDraft[]),
          is_default: this.identities.length === 0,
        });
        if (
          this.identities.some(
            (i) => i.label.toLowerCase() === made.label.toLowerCase(),
          )
        ) {
          return this.reply(409, undefined, "conflict");
        }
        this.identities = [...this.identities, made];
        return this.reply(201, made);
      }
      case "/api/repos/refresh": {
        const id = body["identity_id"] as number | undefined;
        const sources = this.identities
          .filter((i) => id === undefined || i.id === id)
          .flatMap((i) =>
            i.credentials.map((c, at) => {
              const why = this.hostRefuses.get(describeSource(c.source));
              return {
                identity_id: i.id,
                credential: at,
                host: c.host,
                organisation: null,
                state: why === undefined ? "fresh" : "unavailable",
                refreshed_at: null,
                retry_at: null,
                problem:
                  why === undefined
                    ? null
                    : {
                        code: "token_rejected",
                        message: why,
                        needs_sign_in: false,
                      },
                notes: [],
                repo_count: 0,
              };
            }),
          );
        return this.reply(200, { sources });
      }
      case "/api/credentials/check": {
        const source = body["source"] as Source;
        const line = describeSource(source);
        return this.reply(
          200,
          this.unreadable.has(line)
            ? {
                readable: false,
                problem: "not signed in, or the sign-in has expired",
                // As the host answers for the Azure CLI: no sign-in button, the step instead.
                needs_sign_in: source.kind !== "az_cli",
                fix_step:
                  source.kind === "az_cli"
                    ? `Run \`az login --tenant ${source.tenant}\` in a terminal and finish the sign-in.`
                    : null,
              }
            : {
                readable: true,
                problem: null,
                needs_sign_in: false,
                fix_step: null,
              },
        );
      }
      case "/api/credentials/stored": {
        const id = `tok-fake-${this.#id++}`;
        this.tokens.push(id);
        return this.reply(201, {
          source: {
            kind: "stored",
            id,
            host: body["host"],
            org: body["org"] ?? null,
          },
        });
      }
      case "/api/credentials/sign-in": {
        const source = body["source"] as Source;
        if (source.kind === "stored") return this.reply(422);
        const answer = this.signIn;
        const gate = this.signInGate;
        this.signInGate = null;
        await gate;
        if (this.signInFixes) this.unreadable.delete(describeSource(source));
        return this.reply(200, answer);
      }
      case "/api/workspaces/{id}/identities": {
        const g = this.#ws(init.params?.path["id"]);
        const next = [...g.ids, Number(body["identity"])];
        const clash = this.#collision(next);
        if (clash) return this.#clash(clash);
        g.ids = next;
        this.#sync();
        return this.reply(200, this.#view(String(init.params?.path["id"])));
      }
      case "/api/workspaces/{id}/repositories": {
        const g = this.#ws(init.params?.path["id"]);
        const [, owner = "", repo = ""] =
          /^https:\/\/github\.com\/([^/]+)\/([^/]+?)(?:\.git)?$/.exec(
            String(body["url"]),
          ) ?? [];
        if (
          g.repos.some(
            (r) =>
              r.owner === owner.toLowerCase() && r.repo === repo.toLowerCase(),
          )
        )
          return this.#clash(
            "that repository is already on the list",
            "conflict",
            409,
          );
        g.repos = [
          ...g.repos,
          repoRow(this.#row++, {
            host: "github.com",
            owner: owner.toLowerCase(),
            repo: repo.toLowerCase(),
            pull: body["pull"] as boolean,
            push: body["push"] as boolean,
            push_block: (body["push_block"] as RepoRow["push_block"]) ?? null,
          }),
        ];
        return this.reply(202, {});
      }
      case "/api/workspaces/{id}/git/repos": {
        const g = this.#ws(init.params?.path["id"]);
        const dup = g.repos.some(
          (r) =>
            r.host === body["host"] &&
            r.owner === body["owner"] &&
            r.repo === body["repo"],
        );
        if (dup)
          return this.#clash(
            "that repository is already listed",
            "conflict",
            409,
          );
        const row = repoRow(this.#row++, body as Partial<RepoRow>);
        g.repos = [...g.repos, row];
        return this.reply(201, row);
      }
    }
    return this.reply(404);
  };

  #clash(message: string, error = "identity_collision", status = 409) {
    return {
      error: { error, message },
      response: { status, ok: false } as Response,
    };
  }

  PUT = async (path: string, init: Init = {}) => {
    this.calls.push(`PUT ${path}`);
    this.bodies.push(init.body);
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    const body = init.body ?? {};
    const id = Number(init.params?.path["id"]);
    switch (path) {
      case "/api/identities/git-defaults": {
        const next = { ...this.gitDefaults };
        if (typeof body["only_push_listed"] === "boolean")
          next.only_push_listed = body["only_push_listed"];
        if (typeof body["only_pull_listed"] === "boolean")
          next.only_pull_listed = body["only_pull_listed"];
        this.gitDefaults = next;
        return this.reply(200, this.gitDefaults);
      }
      case "/api/identities/order": {
        const ids = body["ids"] as number[];
        this.identities = ids.map((i) =>
          this.identities.find((x) => x.id === i)!,
        );
        return this.reply(200, { identities: this.identities });
      }
      case "/api/identities/{id}": {
        const found = this.identities.find((i) => i.id === id);
        if (!found) return this.reply(404);
        const next = {
          ...found,
          label: String(body["label"]),
          author: body["author"] as Identity["author"],
          credentials: withoutRecord(body["credentials"] as CredentialDraft[]),
        };
        this.identities = this.identities.map((i) => (i.id === id ? next : i));
        return this.reply(200, next);
      }
      case "/api/identities/{id}/default": {
        if (!this.identities.some((i) => i.id === id)) return this.reply(404);
        this.identities = this.identities.map((i) => ({
          ...i,
          is_default: i.id === id,
        }));
        return this.reply(
          200,
          this.identities.find((i) => i.id === id),
        );
      }
      case "/api/workspaces/{id}/identities": {
        const ids = body["ids"] as number[];
        const clash = this.#collision(ids);
        if (clash) return this.#clash(clash);
        this.#ws(init.params?.path["id"]).ids = ids;
        this.#sync();
        return this.reply(200, this.#view(String(init.params?.path["id"])));
      }
      case "/api/workspaces/{id}/git/switches": {
        const g = this.#ws(init.params?.path["id"]);
        if (typeof body["only_push_listed"] === "boolean")
          g.push = body["only_push_listed"];
        if (typeof body["only_pull_listed"] === "boolean")
          g.pull = body["only_pull_listed"];
        if (body["use_default_push"] === true) g.push = null;
        if (body["use_default_pull"] === true) g.pull = null;
        return this.reply(200, this.#view(String(init.params?.path["id"])));
      }
      case "/api/workspaces/{id}/git/repos/{repo}": {
        const g = this.#ws(init.params?.path["id"]);
        const row = g.repos.find(
          (r) => r.id === Number(init.params?.path["repo"]),
        );
        if (!row) return this.reply(404);
        const next = {
          ...row,
          pull: Boolean(body["pull"]),
          push: Boolean(body["push"]),
        };
        g.repos = g.repos.map((r) => (r.id === row.id ? next : r));
        return this.reply(200, next);
      }
    }
    return this.reply(404);
  };

  DELETE = async (path: string, init: Init = {}) => {
    this.calls.push(`DELETE ${path}`);
    if (this.down) throw new TypeError("down");
    if (this.refuse) return this.reply(this.refuse.status);
    const id = Number(init.params?.path["id"]);
    switch (path) {
      case "/api/identities/{id}": {
        const found = this.identities.find((i) => i.id === id);
        if (!found) return this.reply(404);
        this.identities = this.identities.filter((i) => i.id !== id);
        // Like the host: a pasted token goes only when no identity reads it any more.
        const stillRead = new Set(
          this.identities.flatMap((i) =>
            i.credentials.flatMap((c) =>
              c.source.kind === "stored" ? [c.source.id] : [],
            ),
          ),
        );
        const gone = found.credentials.flatMap((c) =>
          c.source.kind === "stored" && !stillRead.has(c.source.id)
            ? [c.source.id]
            : [],
        );
        this.tokens = this.tokens.filter((t) => !gone.includes(t));
        const detached = Object.entries(this.git)
          .filter(([, g]) => g.ids.includes(id))
          .map(([name]) => name);
        for (const g of Object.values(this.git))
          g.ids = g.ids.filter((i) => i !== id);
        return this.reply(200, { detached_from: detached, tokens_left: [] });
      }
      case "/api/credentials/stored/{id}": {
        this.tokens = this.tokens.filter((t) => t !== init.params?.path["id"]);
        return this.reply(204);
      }
      case "/api/workspaces/{id}/identities/{identity}": {
        const g = this.#ws(init.params?.path["id"]);
        const identity = Number(init.params?.path["identity"]);
        if (!g.ids.includes(identity)) return this.reply(404);
        g.ids = g.ids.filter((i) => i !== identity);
        return this.reply(200, this.#view(String(init.params?.path["id"])));
      }
      case "/api/workspaces/{id}/git/repos/{repo}": {
        const g = this.#ws(init.params?.path["id"]);
        const row = Number(init.params?.path["repo"]);
        if (!g.repos.some((r) => r.id === row)) return this.reply(404);
        g.repos = g.repos.filter((r) => r.id !== row);
        return this.reply(204);
      }
    }
    return this.reply(404);
  };
}
