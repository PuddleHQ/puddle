# 8. Cross-cutting concepts

This page covers the rules that apply across many building blocks. Each subsection says what the
rule is, why it exists and which code owns it. [docs/STANDARDS.md](../STANDARDS.md) stays the source
for the coding, testing and CI rules. This page names them and shows how they fit together.

## 8.1 Security and secrets model

Puddle protects the user's credentials, protects the user's machine and network from code in a
workspace, and keeps the user in control of what leaves. The model has four trust zones.

```mermaid
flowchart LR
    subgraph guest [Workspace VM: untrusted]
        code[Any code, root included]
        agent[Guest agent]
    end
    subgraph host [Puddle host process: trusted]
        proxy[Egress proxy and destination guard]
        inject[Injector, login vault]
        api[Local API]
    end
    subgraph os [Host OS stores]
        keyring[(OS credential store)]
        data[(Data folder, owner-only)]
    end
    ui[UI page in the desktop window]
    net[(Internet, company network)]

    code --> agent -- "vsock route = identity" --> proxy
    proxy -- "rule decided, address checked" --> net
    inject -- "real credential added on the host" --> proxy
    inject --> keyring
    ui -- "loopback, bearer token" --> api
    api --> data
```

**The workspace is untrusted and holds no keys.** Code in a workspace may be hostile and may be root
in the guest. A socket in the guest has one way out, the vsock route to a per-workspace endpoint on
the host. The table of boundary crossings below lists the channels that are not sockets. The
endpoint a connection arrives on is the workspace's identity, and nothing the guest says changes it
(`crates/puddle-ipc/src/lib.rs`). The endpoints are owner-only, with a protected access list on
Windows and `0600` sockets in `0700` folders on Unix, and have random or install-specific names. The
proxy fails closed, so when it cannot read the policy it answers `503`
(`crates/puddle-proxy/src/lib.rs`). Before it asks any rule, `crates/puddle-netpolicy` blocks IP
literals, `localhost` and cloud metadata names. After resolution it checks every address against its
class: loopback, private, link-local, company network or one of Puddle's own listeners. Local
categories are off by default. With one switched on, only an exact allow reaches it, so a broad
suffix rule cannot open the user's LAN by accident.

**Credentials stay on the host.** Puddle never puts a real credential into the guest's environment,
files or memory, because the guest can send anything it holds anywhere. Each kind of credential
takes another path:

- The injector adds Git and HTTP credentials to a decrypted request on the host
  (`crates/puddle-inject`), for the repositories the matching identity covers.
- Puddle swaps logins captured in the guest for stand-ins. This covers Claude Code, GitHub,
  Microsoft Entra, OpenAI Codex and Docker Hub. The real tokens go to the OS credential store, and
  the proxy swaps them back only toward that service's own hosts (`crates/puddle-logins`).
- Environment secrets reach the guest as stand-ins too, and the real value lives only in the
  proxy's registry (`crates/puddle-host/src/environment.rs`).
- Repository listing uses tokens on the host only (`crates/puddle-repos`).

**Where secrets are kept.** `crates/puddle-secrets` reads from three sources: the `gh` account
token, `git credential fill`, and tokens the user pasted. It keeps pasted tokens in the OS store
through the `keyring` crate. That store is Credential Manager on Windows, with local, non-roaming
persistence, the Secret Service on Linux and the Keychain on macOS. A host with no usable OS store
falls back to an AES-256-GCM file vault whose key comes from a systemd credential or an owner-only
key file. Puddle makes this choice once per install and records it in
`<data>/secrets/store.json`. SQLite holds no secret values, only ids that
point into the store (`crates/puddle-store/src/schema.rs`). In memory, `Secret` and `ApiToken`
redact themselves in `Debug`, have no `Display` or `Serialize`, and are zeroed on drop. [docs/secrets.md](../secrets.md) is the user's guide to the two stores.

**TLS termination keys never touch disk.** Each running workspace gets its own certificate authority
(`crates/puddle-ca`). The host creates it in memory with path length 0 and a key that cannot be
exported, and drops it when the workspace stops. Only the public certificate enters the guest's
trust bundle. A stolen leaf certificate is worth nothing outside that one workspace and that one
run.

**The local API.** The API listens on `127.0.0.1` on a port the OS picks
(`crates/puddle-api/src/server.rs`). Every request passes three checks in order
(`crates/puddle-api/src/auth.rs`):

1. The `Host` header must be the loopback address or `localhost` with the API's port, or the
   answer is `421`. This stops DNS rebinding.
2. An `Origin`, if sent, must be the API's own origin, or the answer is `403`. The API has no CORS.
3. A bearer token must match, compared in constant time, or the answer is `401`.

The token is 32 random bytes, new at every start (`crates/puddle-api/src/token.rs`). State changes
use only `POST`, `PUT` and `DELETE` with `application/json` bodies, so a cross-site form or image
request cannot reach them. Authorization is one route table in `crates/puddle-api/src/authz.rs`. The
API refuses a route missing from it, and another user's resource answers as if it did not exist.

A client gets the token in one of two ways.

- **The desktop window** gets it from a Tauri initialisation script that sets a frozen
  `window.__PUDDLE__`, and only when the page's origin is the API's own
  (`crates/puddle-app/src/window.rs`). The UI reads it from there and never from a URL, cookie or
  browser storage (`ui/src/lib/api/connection.ts`).
- **The connection file** `<data>/api.json` holds `{version, url, token}`. Every host writes it
  after binding the API. `HostConfig::new` turns it on by default (`crates/puddle-host/src/config.rs`),
  so the desktop app writes it as well as `puddle serve`, and `crates/puddle-host/src/host/serve.rs`
  calls `ConnectionInfo::write`. The write goes through `puddle_fs::private::write_atomic`, which
  creates a random-named temporary file owner-only, syncs it and renames it into place. Owner-only
  means `0600` on Unix and a protected access list with one entry for the current user on Windows.
  The reader refuses a file that others can read. A clean quit deletes the file once the API has
  stopped (`ServedHandle::shutdown` in `crates/puddle-host/src/host/serve.rs`), in the desktop app and
  in `puddle serve`. A crash or a kill skips that step and leaves the file behind. The next start
  overwrites it, and a backup leaves it out. Its readers are developer tools, namely the UI's
  `npm run dev` proxy and the end-to-end and soak test programs. The `puddle` command line does not
  read it. The data folder has the same owner-only protection, `0700` or a protected entry for the
  current user on Windows, so other local accounts cannot read the file. A file left by a crash holds
  a dead token, because each start generates a new one. Code that runs as the same user is out of
  scope in the [threat model](threat-model.md#1-scope-assets-and-attackers), and it can read the token from process memory anyway.

**The desktop window** has one Tauri permission, the folder picker
(`crates/puddle-app/capabilities/main.json`). It keeps navigation on the API's origin and denies new
windows (`crates/puddle-app/src/window.rs`). The API serves the UI with `X-Frame-Options: DENY` and
a strict Content Security Policy that allows scripts by hash and no objects or framing
(`crates/puddle-api/src/ui.rs`). A quality-gate rule keeps HTML injection sinks out of the UI.

**Files on disk.** `crates/puddle-fs/src/private` is the one module that knows how each OS says "only
this user". The connection file, the database, the settings files, the workspace list and the
per-run endpoint folders all go through it. Start-up repairs or refuses a data folder that others
can read (`crates/puddle-host/src/data_folder.rs`).

**Memory.** `crates/puddle-no-dump` stops the host process from being dumped or traced, because a
dump would hold decrypted traffic and tokens. It sets `PR_SET_DUMPABLE` to 0 on Linux and adds a
Windows Error Reporting exclusion on Windows. `PUDDLE_ALLOW_DUMPS=1` turns this off for debugging.

**In the repository.** `scripts/check-secrets.sh` runs gitleaks on every push and over the history in
CI. Test credentials are canary values that the allowlist in `.gitleaks.toml` names exactly, and
tests that handle a credential assert that the canary never shows up in a log, error, audit record
or the guest's view.

**Boundary crossings.** The proxy decides every socket the guest opens. Other channels also cross the
VM boundary, and the proxy does not decide them. This table is the whole list, and a new channel
gets a row here before it ships.

| Channel | Direction | Who decides | Residual | Test |
| --- | --- | --- | --- | --- |
| Editor page (the guest's editor server page in a host web view) | Guest content, loaded and run on the host; its sub-resource requests leave on the host's network | The front adds only `frame-ancestors` and `X-Frame-Options`; the window guards navigation and permissions (`crates/puddle-front/src/proxy.rs`, `crates/puddle-app/src/sandbox_window.rs`). No rule is asked | A compromised editor page can send data to any host with an `img` or `fetch` request, past the proxy and its rules. Planned: a content security policy that limits the page to the workspace's own origin | Planned with the policy; none today |
| External links from the editor page | Guest to host | The window opens the link in the default browser; no per-link prompt and no rate limit | Any link the page opens leaves the VM's rules; the user's browser then sees it. Accepted in the [threat model](threat-model.md#8-attach-and-repository-content); a limit is planned | None for a limit |
| Desktop SSH attach | Host to guest (the user's client connects in); guest code runs in the editor server | The user, per workspace; off by default, and the workspace is marked trusted while it is on | Code the guest put in its editor server can run a command on the host through the client, as the [threat model](threat-model.md#4-credentials) records. Accepted | Live desktop check |
| Automatic port forwards | Guest to host: each port that begins to listen after the workspace has booted is bound on the host's `127.0.0.1` under the same number | The workspace's `ports.auto_forward` setting (default on; off gives a notice with a Forward button instead). Puddle never opens a guest port below 1024, at most 32 automatic forwards are open per workspace (the rest get the notice), each automatic forward raises a notice, and with remote serving on nothing opens on its own (the server's loopback is shared) | While the setting is on, a guest can take a port from 1024 up that the user's own tools expect, and any local process can use the forward. A guest can open nothing below 1024, nothing on a non-loopback address and nothing for a port it did not report listening. With the setting off or remote serving on, a guest opens no port on the host | `a_port_below_the_floor_is_listed_and_neither_forwarded_nor_announced`, `automatic_forwards_stop_at_the_cap_and_the_rest_get_a_notice_without_a_forward`, `a_workspace_forwards_on_its_own_unless_its_setting_or_remote_serving_says_otherwise` |
| Front port names (`<port>.<id>.localhost`) | Host loopback to any guest port | Nobody checks a forward or a listening report; the route carries no credential | Any local process, and any page that knows the workspace id, reaches every port the guest has open | None today |
| Image pulls | Host to registry, for the image the user chose | The user's workspace settings; the host pulls over the company-proxy route, not the guest | The guest asks for nothing here; the residual is the registry's content, which runs in the guest | A guest reaching the pull proxy is refused (section 10.2, containment) |
| Clipboard | Page to host (read), host to page (write) | The window's permission handler; the default today allows a read, while the [threat model](threat-model.md#8-attach-and-repository-content) says it asks | A compromised editor page can read what the user copied. Fix: ask by default, or record it as accepted | None today |
| Guest text in notices and problem titles | Guest to the user's screen | The host shows the text; it is not always marked as the guest's | A guest can word a notice to mislead. Fix: label the guest part | None today |

The table states the design as built, and "planned" marks a fix that is not built yet.

_Owned by:_ `puddle-ipc`, `puddle-netpolicy`, `puddle-proxy` (route identity, destination guard),
`puddle-inject`, `puddle-logins`, `puddle-secrets`, `puddle-ca`, `puddle-api` (`auth.rs`, `authz.rs`,
`token.rs`, `ui.rs`), `puddle-fs` (`private`), `puddle-no-dump`, `puddle-app` (`window.rs`,
`capabilities/`). Background: [principles 4 and 8](../principles.md), section 4.2.

## 8.2 Identity: ids and names

**Ids key everything, and names are display text.** A workspace's id is 8 characters of lower-case
Crockford base32 from 40 random bits, starting with a letter, so it is a valid DNS label
(`WorkspaceId` in `crates/puddle-types/src/name.rs`). It never changes and is never reused. The id
names the sandbox, the volume (`ws-<id>`), the per-workspace settings file, rule scopes, events and
the editor's host name. The name the user types (`DisplayName` in
`crates/puddle-services/src/workspaces.rs`, 1 to 60 characters, trimmed, no control characters) keys
nothing. A rename changes metadata only, keeps the volume and the sandbox, and restarts nothing. Nothing of the name goes into the id, so a name with spaces, accents or a word a filesystem
rejects can never break a path or a VM name.

| Thing                 | Id                                         | Where                                      |
| --------------------- | ------------------------------------------ | ------------------------------------------ |
| Workspace             | `WorkspaceId`, 8 random Crockford chars    | `crates/puddle-types/src/name.rs`          |
| Repository entry      | `EntryId`, same form, unique per workspace | `crates/puddle-types/src/name.rs`          |
| Rule, pending request | `RuleId`, `PendingId` (`i64` row ids)      | `crates/puddle-types/src/policy.rs`        |
| Git identity          | `IdentityId` (`i64`)                       | `crates/puddle-store/src/identity.rs`      |
| User, device          | `UserId`, `DeviceId` (`i64`)               | `crates/puddle-store/src/users.rs`         |
| Stored credential     | `<kind>-<128-bit hex>`                     | `crates/puddle-services/src/stored_ids.rs` |

**On the wire** every path, query parameter, event and rule scope uses the id, as in
`/api/workspaces/{id}`, `/api/workspaces/{id}/repositories/{entry}` and `/api/rules/{id}`. A rename
is `PATCH /api/workspaces/{id}` and changes `name` only (`crates/puddle-services/src/wire/workspaces.rs`).
The command line and typed input accept either the exact id or the name, matched case-insensitively.

**Uniqueness of names** is a usability rule, not an identity rule. Workspace names are unique per
owner, case-insensitively. Code checks this (`crates/puddle-services/src/workspaces.rs`), because the
workspace list lives in `<data>/workspaces.json`, not in SQLite. Identity labels, rule set names and
user names live in the database, which gives each a case-insensitive unique index
(`crates/puddle-store/src/schema.rs`).

**Names in history.** The audit log copies the workspace's name into each record as it was at the
time (`workspace_names`), so a renamed or deleted workspace still reads
the way the user knew it.

**Git identity** is a separate concept. It is a commit author, with a name and email, plus credential
bindings that each say which hosts, owners or organisations they cover (`crates/puddle-store/src/identity.rs`).
Identities attach to a workspace in order, two with overlapping coverage cannot attach to the same
workspace, and the injector picks the one that covers the repository's owner.

_Owned by:_ `puddle-types` (`name.rs`, `policy.rs`), `puddle-services` (`workspaces.rs`,
`stored_ids.rs`), `puddle-store` (`identity.rs`, `users.rs`). Background:
[ADR 0006](../adr/0006-workspace-storage.md).

## 8.3 Audit log

The audit log is a product feature, not a log level. The UI and `puddle audit` call it the activity
log. It shows the user what each workspace reached and what changed the rules. It is not a
`tracing` target, and it has its own schema and tests.

**What is recorded** (`AuditRecord` in `crates/puddle-store/src/audit.rs`):

- every connection decision, with host, port, resolved address, upstream hop, decision, outcome,
  reason, rule and rule set, method, path without its query, protocol (HTTP or Git over SSH), Git
  operation and bytes up and down;
- pending requests created, decided, expired or suppressed;
- rule and rule set changes, and changes to the system-managed hosts;
- workspace operations: create, delete, rename, start, stop, identity, repository and SSH agent
  events, and retention changes and prunes;
- settings changes: one `settings_changed` record per save that changed something. It names each
  setting with its new and old value, and for a path or free text (the SSH agent endpoint, editor
  key bindings, settings and extensions) only that it changed. The settings screens, the consent
  answers, the decrypt switch, its never-decrypt lists and the pass-through limits write it
  (`crates/puddle-api/src/routes/settings_audit.rs`). A workspace's start folder, shell init and
  variables, and the app icon image are not settings in this sense and write nothing.

User management writes to a separate `admin_audit` table.

**What is never recorded.** No field can hold a header, a body, a query string or a credential
value. Credential fields carry kinds and ids only. Each record is one JSON line made in one place
(`to_line`), capped at 4096 bytes with each string field capped at 1024. The JSON Lines format is a
public contract for scripts and exports ([ADR 0002](../adr/0002-wire-format-and-types.md)).

**How it is written.** The proxy writes through the `ConnectionLog` trait
(`crates/puddle-types/src/connection.rs`), which the store's `ConnectionRecorder` implements
(`crates/puddle-store/src/recorder.rs`), so the proxy does not depend on the store. A record that
fails to write is dropped and raises the `connection-records` problem until a write succeeds again.
The proxy never stalls a connection on the audit log. Connection records are limited to 200 per
workspace per second, with a summary record that counts what was left out, so a guest in a loop
cannot flood the database.

**Retention.** Puddle deletes records by age only. The user sets the age, 90 days by default and up to
3650 (`crates/puddle-store/src/store/audit_retention.rs`). The sweeper prunes at most once an hour in
chunks and writes an `AuditTrimmed` record. Past 2 GiB Puddle raises the `audit-size` warning and
deletes nothing on its own, because dropping history without a word is worse than a big file. The other
deletion is the merge of more than 5000 waiting connection records of one workspace into one summary
(`crates/puddle-store/src/store/audit.rs`).

**How it is read.** `GET /api/audit` pages and filters by workspace, type, outcome, host, free text
and time. A user reads only their own records (`crates/puddle-api/src/routes/audit.rs`). Reads use a
separate read-only database connection, so a long scan never blocks the writer. The Activity screen
(`ui/src/routes/activity/`) can export the filtered records as NDJSON. `puddle audit status|prune`
works beside a running host (`crates/puddle/src/cmd/audit.rs`).

_Owned by:_ `puddle-store` (`audit.rs`, `recorder.rs`, `store/audit.rs`, `store/audit_retention.rs`,
`sweeper.rs`), `puddle-api` (`routes/audit.rs`). Section 6.3 follows one connection into the log.

## 8.4 Persistence and migrations

**What is stored where.** All paths are under the data folder and come from
`crates/puddle-host/src/paths.rs`.

| Data                                                      | Form                                                    | Owner                             |
| --------------------------------------------------------- | ------------------------------------------------------- | --------------------------------- |
| Rules, pending requests, audit, identities, users, env    | SQLite `puddle.db`                                      | `puddle-store`                    |
| Workspace list                                            | `workspaces.json`                                       | `puddle-host` (`files.rs`)        |
| Global and per-workspace settings                         | `settings/global.json`, `settings/workspaces/<id>.json` | `puddle-host`, `puddle-settings`  |
| Secret values                                             | OS credential store or vault                            | `puddle-secrets`, `puddle-logins` |
| Workspace files                                           | msb disk volume `ws-<id>` under Puddle's private `msb/` | `puddle-compute-msb`              |
| API connection file, restore staging, quit trims, markers | small files                                             | `puddle-host`                     |

**One writer.** Only one host runs per data folder. `DataLock` takes an OS advisory lock on
`host.lock` (`crates/puddle-fs/src/lock.rs`) at the first start step and holds it until exit. Admin
commands that change users take the same lock. So the host can cache the JSON files in memory as
their only writer.

**SQLite.** `crates/puddle-store` uses `rusqlite` with the bundled SQLite, in WAL mode with
`synchronous=normal`, a 5 s busy timeout, incremental auto-vacuum and every write in an `IMMEDIATE`
transaction. Store calls run on `spawn_blocking`, never on the async runtime's threads. The WAL needs
a local disk, so the data folder must not be on a network share ([docs/backup.md](../backup.md)).

**Migrations** are an append-only list of SQL steps, with the steps in
`crates/puddle-store/src/schema.rs` and the runner in `schema/migrations.rs`. The version is
`PRAGMA user_version`, 36 today (`SCHEMA_VERSION`). Nobody edits a step once it is released, because
an installed database already ran it. Before an upgrade the store copies the database with
`VACUUM INTO` to `puddle.db.pre-v<N>` and keeps the two newest copies. It then runs all pending steps
in one transaction with foreign keys off and checks them afterwards. A step that breaks a foreign key
aborts the whole upgrade. The store refuses a database newer than the program
(`StoreError::SchemaTooNew`) and never downgrades it, and the desktop app says so in words at
start-up.

**JSON state files** (`crates/puddle-host/src/state_files.rs`) are written atomically and owner-only. A file
that exists but does not parse is an error and is never read as empty, so a damaged settings file
cannot reset the user's choices unnoticed. Settings documents carry their own version and migrate the
same way, with append-only steps in `crates/puddle-settings/src/migrate.rs`. Migration keeps unknown
fields and refuses a newer version.

**Backup and restore.** `puddle backup` and the "Back up now" button in Settings copy the database
with `VACUUM INTO` on a read-only connection (`crates/puddle-store/src/backup.rs`). They leave out
sign-in secrets, credentials, per-machine files and the workspace volumes. A restore is previewed,
staged and applied at the next start ([docs/backup.md](../backup.md)). Workspace data lives on the volume and
survives rebuilds, restarts and crashes ([ADR 0006](../adr/0006-workspace-storage.md)).

_Owned by:_ `puddle-store` (`schema.rs`, `store.rs`, `backup.rs`), `puddle-host` (`paths.rs`,
`files.rs`, `data_folder.rs`, `backup/`), `puddle-fs` (`lock.rs`, `private`), `puddle-settings`
(`migrate.rs`).

## 8.5 Error handling and what the user sees

Principle 6, "nothing fails silently", says that every refusal, hold and failure tells the user what
happened, why, and the way out ([docs/principles.md](../principles.md)).

**In Rust** ([STANDARDS §6](../STANDARDS.md)), libraries use typed `thiserror` enums, one per module
or concern, that carry the context needed to act. Only binary glue uses `anyhow`, and `deny.toml`
lists the crates that may use it. No code returns `Result<_, String>`. The code that consumes an
error logs it, not every layer that passes it on. Messages are lower-case without a trailing period and never
hold a secret. The quality gate (`scripts/quality-gate.py`) enforces the string, capital, period and
`untagged` rules. A shared `ValidationError` in `crates/puddle-types/src/error.rs` cuts the echoed
value to 64 characters, because it may come from a hostile guest.

**At the API**, every error has one JSON shape, `ApiErrorBody { error, message, field, row }`
(`crates/puddle-services/src/error.rs`). `error` is a stable snake-case code (`invalid`, `conflict`,
`not_found`, `settings_changed`, `rate_limited`, ...) mapped to its HTTP status. `field` and `row`
let a form put the message beside the input that caused it. `From` implementations map each service
and store error to a code at that one boundary. An internal error logs its detail on the server and
tells the client only "internal error; see Puddle's log", and a panic in blocking work becomes a
`500`, not a dead server. `429` carries `Retry-After`.

**In the UI**, errors reach the user in four ways.

| Surface                       | Used for                                                                     | Code                                              |
| ----------------------------- | ---------------------------------------------------------------------------- | ------------------------------------------------- |
| Inline message beside a field | a refused form value (`field`, `row` of the error body)                      | the form components                               |
| Toast with an error tone      | an action that failed, with an optional action button                        | `ui/src/lib/components/Toast.svelte`              |
| Notice from a problem         | a background failure nobody asked for (sweep, clean-up, start step)          | `ui/src/lib/notify/problems.ts`, `Notices.svelte` |
| Error page                    | a page that could not load or broke; "Details" with stack and "Copy details" | `ui/src/routes/+error.svelte`                     |

A read that fails shows the API's own message, else a sentence about the status, else "Puddle's
service isn't answering" (`ui/src/lib/stores/read-failure.ts`).

**Problems** are the host's channel for failures that belong to no request. `Problems::raise` in
`crates/puddle-types/src/problems.rs` logs at `warn`, keeps one entry per key or per key and
workspace, and sends `problems_changed` only when the list changes. `GET /api/problems` lists them.

**Unexpected errors in the page** (`ui/src/hooks.client.ts`, `ui/src/lib/errors/report.ts`) go to
`/api/ui-errors`, at most 20 per page load, de-duplicated and honouring `Retry-After`. The server
removes credentials in URLs, query strings, auth words, secret-named keys and token-shaped words. It
bounds the reports, keeps the last 50 and logs them at `warn` (`crates/puddle-api/src/ui_errors.rs`).
The "App errors" page in Settings lists them.

**Start-up errors** cannot use the UI. The desktop app writes `startup-error.txt` in the data folder
with the version, the platform, the reason and the line "nothing was sent anywhere". It prints to
stderr and exits 1, and a Windows release build also shows a message box
(`crates/puddle-app/src/main.rs`, `crates/puddle-app/src/crash.rs`). The command line maps errors to
a message and an exit code at the top (`crates/puddle/src/main.rs`). Usage errors exit 2, and
`doctor` exits 1 when a check fails and 3 when it could not run.
The next launch reads both the crash files and `startup-error.txt` (`crates/puddle-log/src/crashes.rs`):
the main window shows one dismissable notice (`GET /api/crash-notice`), and the log bundle carries the files.
Section 6.9 walks through these paths.

_Owned by:_ `puddle-services` (`error.rs`), `puddle-types` (`error.rs`, `problems.rs`), `puddle-api`
(`ui_errors.rs`), `puddle-app` (`main.rs`, `crash.rs`), the UI's `lib/errors`, `lib/notify` and
`+error.svelte`.

## 8.6 Observability: logs, crash reports, diagnostics

**Logs** ([STANDARDS §7](../STANDARDS.md)) use `tracing` everywhere. Only binaries set up the
subscriber, and log lines use structured fields instead of formatted strings. The levels mean this:

| Level   | Meaning                                |
| ------- | -------------------------------------- |
| `error` | Puddle cannot do what the user asked   |
| `warn`  | Something was degraded or retried      |
| `info`  | Lifecycle, and one line per decision   |
| `debug` | Detail per request                     |
| `trace` | Bytes and frames                       |

Puddle never logs header values, credentials, tokens, cookies, bodies or URLs with query strings. It
does log hostnames and ports.

`crates/puddle-log` is the one place that builds a filter. `ScopedFilter` applies the requested level
to Puddle's own crates only and keeps dependencies at `info` unless one is named, as in
`trace,hyper=debug`. The rule above does not bind a dependency's trace output, which can print
headers. `PUDDLE_LOG` sets the filter for `puddle serve` and the desktop app, and the desktop app
falls back to `RUST_LOG`. `PUDDLE_AGENT_LOG` sets it for the guest agent. A log level setting in the
app applies to a running Puddle, and a level set by variable wins over it for that run. Logs go to
stderr and to `logs/puddle.log` in the data folder, which rolls over at 8 MiB
(`crates/puddle-log/src/file.rs`). `puddle logs bundle` and Settings export a log bundle, and
`crates/puddle-log/src/redact.rs` removes secrets from every text that goes into it, as a second
line behind the rule above. The proxy has spans per workspace and per proxied connection (`route`,
`conn`, `resolve`, `pull` in `crates/puddle-proxy`), so a proxy line can be traced to its workspace.
[docs/logging.md](../logging.md) is the user's guide to all of this.

**Crash reports.** The desktop app installs a panic hook (`crates/puddle-app/src/crash.rs`, chained
through `crates/puddle-types/src/panic_hook.rs`). It writes `<data>/crashes/crash-<ms>-<pid>.txt`
with the version, platform, thread, location, message and backtrace, and keeps the newest 10.
`puddle-no-dump` blocks native dumps on purpose (section 8.1). Crash reports stay on the computer,
and Puddle sends no telemetry. The settings model has opt-in consents for telemetry and crash
reports ([principle 8](../principles.md)), but no code sends either today.

**Diagnostics.** `puddle doctor` (`crates/puddle-doctor`, also `GET /api/doctor`) checks
virtualisation, the hypervisor, code integrity, the bundled runtime and a test boot, disk space, data
folder modes, disk encryption, the SSH agent, the Azure CLI and the credential store. It reports as
text or as versioned JSON. `GET /api/health` answers version, API version and UI build. Problems (section 8.5)
and the audit log (section 8.3) are the user-facing record of what went wrong and what happened.

_Owned by:_ `puddle-log`, `puddle-app` (`crash.rs`, `shell.rs`), `puddle-no-dump`, `puddle-doctor`,
`puddle-api` (`routes/meta.rs`, `routes/doctor.rs`).

## 8.7 Configuration and settings

**Settings are the user's, and limits are settings** ([principle 3](../principles.md)). Every
restriction on what a workspace may reach is a setting the user can change in the UI, not a
configuration file or a rebuild.

**The model** (`crates/puddle-settings`) has no I/O. `GlobalSettings` holds one user's defaults and
`WorkspaceSettings` the overrides of one workspace. Each value resolves as workspace override, then
global, then the built-in default, in one function, `resolve`, so every screen and every consumer
agrees on the effective value. Documents are versioned and migrated (section 8.4).

**Storage and API.** `FileSettings` in `crates/puddle-host/src/state_files.rs` keeps them as JSON files under
`settings/`. `GET` and `PUT /api/settings` and `/api/settings/workspaces/{workspace}`
(`crates/puddle-api/src/routes/settings.rs`) carry a `revision`. A save over settings that changed
since the page read them gets `409 settings_changed` instead of overwriting another window's change.

**When a change takes effect.** Local-destination switches are read again on every connection. A
settings change re-derives the system-managed hosts and re-applies direct SSH. The system-managed
hosts are the hosts the user's own choices need, such as the editor server or direct SSH
(`crates/puddle-api/src/system_managed.rs`). Memory, CPUs, login capture, managed tools and
environment variables apply at the workspace's next start, and the UI marks them so.

**Process configuration** is separate from user settings. `puddle serve` has one option table
(`crates/puddle/src/cmd/serve/options.rs`). Each option has a flag, a `PUDDLE_*` environment
variable, a config-file key and a default. The options are the port, connection file, data folder,
secret store, log level and the dormant remote-serving options. The data folder comes from
`--data-dir`, then `PUDDLE_DATA_DIR`, then the config file, then the per-user default. That default
is `%LOCALAPPDATA%\puddle` on Windows and `$XDG_DATA_HOME/puddle` or `~/.local/share/puddle` on
Linux. `backup`, `doctor` and `audit` use the same order (`crates/puddle/src/cmd/data_folder.rs`). The desktop app reads only a few
variables, most of them for development builds (`crates/puddle-app/src/shell.rs`).

_Owned by:_ `puddle-settings`, `puddle-host` (`files.rs`, `config.rs`), `puddle-api`
(`routes/settings.rs`, `system_managed.rs`), `puddle` (`cmd/serve/options.rs`, `cmd/data_folder.rs`),
`puddle-fs` (`data_dir.rs`). UI: `ui/src/routes/settings/`.

## 8.8 Testing strategy and CI tiers

Principle 10, "quality is not negotiable", says that every behaviour is tested at the tier where it
can break, and that nobody weakens a failing test or gate to land a change. The rules are in
[STANDARDS §8 to §10](../STANDARDS.md), and this table maps them.

| Tier                         | What                                                                                                    | Where                                            |
| ---------------------------- | ------------------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| L0 static                    | fmt, clippy (Linux and MSVC), deny, typos, SPDX, shellcheck, secrets, standalone, quality, API contract | `scripts/check.sh`                               |
| L1 unit                      | one module's logic, in a sibling `tests.rs`                                                             | `crates/*/src/**/tests.rs`                       |
| L2 integration, no VM        | real proxy and agent over a socket, fake upstreams, API over loopback; hostile guest tier P             | `crates/*/tests/`, `crates/puddle-e2e/tests/`    |
| L3 Linux KVM                 | real msb microVMs; hostile guest tier V                                                                 | `crates/puddle-vm-tests`, tests named `vm_*`     |
| L4 Windows WHP, real machine | the same scenarios on Windows; Defender, sleep, company network                                         | same crate; `vm_machine_*`, `ci/windows-e2e.ps1` |
| L5 manual                    | editor attach, sleep and resume, network drop                                                           | release checklist                                |

**Rules that shape the code.** A bug fix starts with a test that reproduces it. Unit tests live in a
sibling file, never inline. Hostile-guest cases are named tests that assert on the audit log, the API
and the fake upstream. Tests are deterministic. They use no `sleep` to wait, no real internet and no
real DNS, and the coverage gate runs under `scripts/dead-resolver.sh` to enforce that. They bind port
0 and use per-test temp folders and msb homes. Tests run under `cargo nextest`, one process per
test, with no retries. A skipped test must say why in one of three forms the `silent-skips` gate
accepts. Test support lives in dev-only crates: `puddle-test-kit`, `puddle-host-test-support`,
`puddle-proxy-test-support`, `puddle-compute-msb-test-support`, `puddle-e2e` and `puddle-vm-tests`.
The quality gate fails a product crate that lists one of the test kits under `[dependencies]`, and
`scripts/check-test-hooks.sh` proves that a release build lacks the test hooks.

**Coverage and mutation.** `cargo llvm-cov nextest` over the workspace has fixed floors and a
baseline in `scripts/coverage-baseline.json` that may only go up. Every changed line must run under
a test, which the diff coverage gate checks, and pure-logic crates stay at 100 % of lines. The UI has
the same rising baseline through vitest. `scripts/mutants.sh` runs cargo-mutants on the security
crates (`scripts/mutants-crates.txt`), on the changed lines of a pull request and as a nightly
sweep.

**CI tiers.** `scripts/check.sh` runs named gate sets: `fast` in the pre-commit hook, `pre-push`, and
`all` in CI. `ci/scope.sh` reads a pull request's changed paths and turns off the jobs they cannot
affect, so a docs-only change runs no VM tests. It runs everything on an unknown path, a large diff
or any other event. Each workflow has one verdict job, `linux (all gates)` in `ci.yml`,
`windows-msvc`, `vm-linux` and `vm-windows`. A verdict job accepts a skipped job only when the scope
said so, and the verdict jobs are the checks the merge queue requires. With the repository variable
`PUDDLE_LIGHT_CI=on`, a pull request and a merge queue run get only the unit tier: fmt, clippy, the
library unit tests and the UI unit checks. Every push to `develop` still runs the whole of
`ci.yml`, and the heavy workflows run by dispatch. The nightly workflows are not required checks,
so `nightly-signal.yml` opens an issue when one goes red. They run the VM suites, stress on a
starved machine, soak, fuzz, mutants, perf, real tools, live contracts and WebKit.

**UI tests.** Vitest tests logic and components. Playwright runs against the fixture backend in
Chromium and WebKit on Linux and in Edge on Windows. The fixture backend is the real `puddle-api`
router on an in-memory store (`crates/puddle-e2e/src/ui_fixture/`).

_Owned by:_ `scripts/check.sh`, `scripts/quality-gate.py`, `ci/scope.sh`, `ci/should-run.sh`,
`.github/workflows/`, `.config/nextest.toml`, the test-only crates, `ui/playwright.config.ts`,
`ui/vite.config.ts`.

## 8.9 API and wire types

One HTTP and server-sent-events API on loopback serves the UI, the end-to-end harnesses and the
tests, so there is one contract to test ([ADR 0002](../adr/0002-wire-format-and-types.md),
[ADR 0004](../adr/0004-api-contract.md)).

**Wire rules.** The API uses JSON over HTTP, not gRPC. Fields are snake_case, and unit enums are
snake-case strings. The event stream is one internally tagged enum on `type`, and other tagged
enums use `type`, `kind`, `state` or `in`. `#[serde(untagged)]` is banned, because it makes errors
unreadable and the schema ambiguous, and no code uses `#[serde(flatten)]`. Timestamps are epoch
milliseconds, in `ts` on events and in `*_ms` fields elsewhere, such as `created_at_ms` and `at_ms`.
Opaque ids are strings, and row ids may be integers. `null` is always serialised, never skipped, so
a client sees every field. Every body is a named struct and requests use
`deny_unknown_fields`, so a typo in a client is an error, not an ignored field. Event-stream changes
are additive. Wire types live in one module, `crates/puddle-services/src/wire.rs` and `wire/`; the
event enum is in `crates/puddle-types/src/event.rs`.

**OpenAPI first.** The handlers describe themselves with `utoipa` (`crates/puddle-api/src/openapi.rs`),
and the spec is committed as `crates/puddle-api/openapi/openapi.json`. `cargo xtask openapi` writes it
and generates the UI's `ui/src/lib/api/schema.d.ts` with `openapi-typescript`. The `openapi` gate
fails when either is stale, and `scripts/check-wire-docs.sh` fails a changed doc comment on a schema
type whose spec was not regenerated. The UI client is `openapi-fetch` over the generated types, so
nobody writes a request by hand. The event stream has a small hand-written reader typed from the
same schema (`ui/src/lib/api/sse.ts`). `API_VERSION` follows semantic versioning, with a minor bump
for additive changes and a major bump for breaking ones. `/api/health` serves it, and paths carry
no version.

**The agent protocol** (`crates/puddle-agent-proto`) is the other wire. It uses yamux streams over
vsock, each opened with a versioned preamble, and a control stream whose first message is the agent's
`Hello` with its protocol version. New message types do not bump the version, because unknown types
are ignored. On a version mismatch the host ignores the agent's reports, sends it nothing and shows a
problem, and the agent is replaced at the workspace's next start (section 6.8).

_Owned by:_ `puddle-services` (`wire.rs`, `wire/`, `error.rs`), `puddle-types` (`event.rs`),
`puddle-api` (`openapi.rs`, `openapi/`), `xtask` (`openapi.rs`), `puddle-agent-proto`, the UI's
`lib/api`.

## 8.10 Accessibility and language

Gates, not review alone, hold the UI to WCAG 2.2 level AA ([STANDARDS §13](../STANDARDS.md)):

- `svelte-check --fail-on-warnings` in the `ui` gate, so Svelte's accessibility warnings fail.
- axe (`@axe-core/playwright`, WCAG 2.0 to 2.2, A and AA) in the `ui-e2e` gate
  (`ui/e2e/support.ts`), plus colour contrast across the palettes (`ui/e2e/palette.spec.ts`).
  `ui/e2e/shell.spec.ts` scans the six sidebar sections and the 404 page in the light and dark
  themes, and each other route is scanned by the spec of its own feature. A unit test
  (`ui/scripts/axe-routes.test.ts`) fails when no spec that calls axe names a page under
  `src/routes`, so a new route needs a scan. The test holds a short list of known gaps.
- Tests cover keyboard paths. `ui/e2e/shell.spec.ts` checks a skip link first and then the section
  links in order, and the specs of the dialogs and forms check Tab and Escape.
- Components use only the colour tokens in `ui/src/lib/theme/tokens.css`, which define light and
  dark values; `ui/src/lib/theme/base.css` styles `:focus-visible` and honours
  `prefers-reduced-motion`.

**Language.** The UI is English only and has no translation framework. The page declares `lang="en"`,
and `Intl` formats dates and numbers. Adding translations would need a new decision.

_Owned by:_ `ui/` (`lib/theme`, `e2e/`), `scripts/check.sh` (`ui`, `ui-e2e` gates).

## 8.11 Performance budgets

Principle 1 says the sandbox is invisible to the work inside it, so tests measure the costs Puddle
adds against fixed ceilings. A budget is a limit that catches a regression or a hang. It is set well
above what a workstation measures and is not a speed target.

| Budget                                                                                                                   | Where                                               | Runs                              |
| ------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------- | --------------------------------- |
| TLS termination costs at most 2x the wall time of a spliced connection (HTTP/1.1 and HTTP/2); scrubbing at most 2x plain | `crates/puddle-proxy/tests/terminate_suite/perf.rs` | nightly `perf.yml`, release build |
| Memory per idle proxied connection: 170 to 320 KiB RSS by kind                                                           | same file                                           | nightly `perf.yml`                |
| Median round trip of small kept-alive requests through the proxy at most 20 ms                                           | same file                                           | nightly `perf.yml`                |
| Each polled API call under 100 ms CPU at p95 with 100,000 audit records, 1000 rules, 1000 pending                        | `crates/puddle-host/tests/fake_host/api_latency.rs` | nightly `perf.yml`                |
| Initial UI JavaScript at most 250,000 bytes gzipped, CSS at most 50,000                                                  | `ui/scripts/bundle-budget.ts`                       | `ui` gate, every UI change        |
| The rules screen with 1000 rules draws within 2 s (scaled by a load factor)                                              | `ui/e2e/inbox-at-volume.spec.ts`                    | `ui-e2e` gate                     |

The timing tests run nightly, not on pull requests, because shared runners are too noisy for a
timing gate. Resource defaults are settings, not budgets. A workspace gets 8 GiB of memory and 4
vCPUs, at most half the host's cores (`crates/puddle-types/src/memory.rs`,
`crates/puddle-types/src/cpus.rs`).

_Owned by:_ `puddle-proxy` and `puddle-host` perf tests, `.github/workflows/perf.yml`,
`ui/scripts/bundle-budget.ts`, `ui/scripts/load-budget.ts`.
