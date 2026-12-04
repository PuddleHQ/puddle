# 6. Runtime view

This page follows the building blocks of section 5 through the main scenarios. Each scenario names
the function that does each step, so a reader can follow it in the code. The scenarios are:

- [6.1 First start](#61-first-start)
- [6.2 Create a workspace and boot its VM](#62-create-a-workspace-and-boot-its-vm)
- [6.3 An outbound request: rule, Inbox and approval](#63-an-outbound-request-rule-inbox-and-approval)
- [6.4 A git operation with a credential added](#64-a-git-operation-with-a-credential-added)
- [6.5 Open an editor](#65-open-an-editor)
- [6.6 Stop, start and delete](#66-stop-start-and-delete)
- [6.7 Quit](#67-quit)
- [6.8 Upgrade](#68-upgrade)
- [6.9 Crash and start-up errors](#69-crash-and-start-up-errors)

Paths are relative to the repository root. Function names are given where a file holds more than
one step.

## 6.1 First start

The desktop app is one process. The Tauri shell and the host run in it together, and the window
shows the UI that the host's local API serves.

```mermaid
sequenceDiagram
    autonumber
    actor U as User
    participant App as puddle-app (shell)
    participant Host as puddle-host
    participant FS as Data folder
    participant RT as puddle-runtime
    participant St as puddle-store
    participant API as puddle-api
    participant UI as UI (window)

    U->>App: start Puddle
    App->>App: crash hook, no core dumps, kill-on-close job (Windows)
    App->>Host: prepare
    Host->>FS: create owner-only, take the data lock
    Host->>RT: open the bundled runtime: exact version and SHA-256
    Host->>Host: read company roots, bind the image pull proxy
    App->>Host: Host::start
    Host->>St: open puddle.db, run migrations
    Host->>Host: open the vault, build the route out, copy guest files
    Host->>Host: reconcile what a crashed run left
    Host->>Host: serve pull proxy, sweeper, network watchers, editor front
    Host->>API: bind 127.0.0.1 on a free port, new token
    App->>UI: open window on the API origin, token in a page script
    UI->>API: GET /api/first-run
    API-->>UI: not completed: welcome steps
```

1. **Process guards.** `crates/puddle-app/src/shell.rs` `run` installs the crash hook
   (`crates/puddle-app/src/crash.rs`), switches off core dumps and Windows Error Reporting
   (`crates/puddle-no-dump`), and on Windows puts the process in a kill-on-close job, so every VM
   process dies with Puddle (`crates/puddle-lifecycle/src/job.rs`).
2. **One instance.** The shell registers the Tauri single-instance plugin first, so a second launch
   focuses the running window instead of starting a second host (`shell.rs` `on_second_start`).
   Below that, the data lock refuses a second host on the same data folder and names the holder's
   process id (`crates/puddle-fs/src/lock.rs`).
3. **Prepare** (`crates/puddle-host/src/host/steps.rs` `prepare`) runs before any thread starts. It
   creates the data folder owner-only and locks it, raises the open-file limit
   (`crates/puddle-fd-limit`), binds the loopback image pull proxy, checks the bundled runtime and
   reads the company roots. The runtime check refuses a missing `msb`, a version other than the one
   Puddle was built for, or a file whose SHA-256 differs from the pinned one
   (`crates/puddle-runtime/src/runtime.rs`, `crates/puddle-runtime/src/digest.rs`). Puddle unpacks
   nothing, because the runtime runs from the install folder (section 7).
4. **Start** (`crates/puddle-host/src/host.rs` `Host::start`, with the steps in `START_STEPS` of
   `steps.rs`) runs these steps in order:
   - open the state, which applies a restore the user confirmed earlier, opens the store and so
     migrates the schema, and loads `workspaces.json`;
   - open the credential vault;
   - build the route out, which discovers the company proxy;
   - copy the guest agent and boot scripts into the guest share (`crates/puddle-host/src/boot.rs`
     `BootKit::new`);
   - empty Puddle's own SSH config and open the msb runtime;
   - reconcile what a crashed run left (6.9);
   - serve the background parts, which are the pull proxy, the store's sweeper, the network
     watchers and the editor front. The sweeper makes one pass at start and then runs every
     minute.
5. **Local API.** `crates/puddle-host/src/host/serve.rs` binds the API on `127.0.0.1` port 0, so the
   OS picks a free port, with a fresh token. It writes the URL and token to the owner-only `api.json`
   in the data folder. The log then says "Puddle is up".
6. **Window.** `crates/puddle-app/src/window.rs` `open_main` opens the API's URL, and the API serves
   the UI build embedded in the binary (`crates/puddle-api/src/ui.rs`). A page script hands the token
   to the page as a frozen `window.__PUDDLE__`, which `ui/src/lib/api/connection.ts` reads. The token
   never enters a guest.
7. **What the user sees first.** `ui/src/routes/+page.ts` asks `GET /api/first-run`. Until the
   welcome flow is done, the page sends the user to the step they were on. The steps are welcome,
   check, certificates, connect, interception, look and done (`ui/src/lib/welcome/steps.ts`). After
   the flow, the page sends the user to the workspace list. The check step runs `puddle doctor`'s
   checks through the API.

The `puddle` command line does not start a host and does not talk to a running one. `doctor`,
`backup`, `audit` and `user` work on the data folder directly. `secrets` takes the data lock and
refuses while a host runs (`crates/puddle/src/cmd/secrets.rs`). `puddle serve`, which would run a
host without a window, is a dormant cargo feature that release builds leave out
(`ci/check-dormant-release.sh`).

## 6.2 Create a workspace and boot its VM

```mermaid
sequenceDiagram
    autonumber
    participant UI
    participant API as puddle-api
    participant WS as HostWorkspaces (puddle-host)
    participant Vol as puddle-workspace
    participant MSB as puddle-compute-msb + msb
    participant Inj as Injection (puddle-host)
    participant Hook as puddle-boot
    participant Ag as puddle-agent (guest)
    participant Px as puddle-proxy

    UI->>API: POST /api/workspaces
    API->>WS: create (checks, new id, status created, busy Creating)
    API-->>UI: 202 with the workspace
    WS-->>UI: SSE status_changed
    WS->>Vol: prepare: volume ws-<id> if none
    WS->>MSB: pull the image through the pull proxy
    WS-->>UI: SSE workspace_progress (pulling_image, ...)
    WS->>Px: open the workspace's route (pipe or socket)
    WS->>Inj: begin: new CA for this workspace, logins, SSH host keys
    WS->>Hook: plan: proxy settings, trust bundle, session user, files
    Hook->>MSB: create sandbox: no network device, vsock port to the route
    Hook->>Ag: run boot.sh as root (gate Booting)
    Ag->>Px: connect over vsock, hello
    Hook-->>WS: hook exit 0: gate Ready
    WS->>WS: settle: SSH endpoint if allowed, pinned port forwards
    WS->>Ag: clone each repository in the guest (git through the proxy)
    WS->>WS: status running, audit workspace_op Create
    WS-->>UI: SSE status_changed, workspace_progress done
```

1. **Request.** The create form (`ui/src/lib/components/CreateWorkspaceForm.svelte`) sends
   `POST /api/workspaces` with the repositories, image, memory and CPUs. The handler
   `create_workspace` (`crates/puddle-api/src/routes/workspaces.rs`) checks the repositories and
   their hosts, then calls the `WorkspaceService` trait (`crates/puddle-services`), which
   `HostWorkspaces::create` implements (`crates/puddle-host/src/workspaces/service.rs`). It draws an
   id, records the workspace as `created` and busy with `Creating`, saves the list, sends
   `status_changed` and hands the work to a background task. The API answers `202` at once.
2. **Volume and image** (`crates/puddle-host/src/workspaces/boot.rs` `boot_new`). Puddle first
   copies folders the user imported from the computer onto the volume. `Workspaces::prepare`
   (`crates/puddle-workspace/src/workspaces.rs`) creates the volume `ws-<id>` if there is none. The
   runtime pulls the image through Puddle's pull proxy (`crates/puddle-proxy/src/pull.rs`), which
   takes the same route out as guest traffic and audits the pull as Puddle's own.
3. **Route and identity.** `BootKit::route` (`crates/puddle-host/src/boot.rs`) opens a per-workspace
   pipe or Unix socket (`crates/puddle-ipc`) and has the proxy serve it
   (`crates/puddle-proxy/src/route.rs`). Every stream that arrives there belongs to this workspace,
   and the guest never names itself. `Injection::begin` (`crates/puddle-host/src/injection.rs`) makes a
   new certificate authority for the workspace, in memory, on every start.
4. **Plan and sandbox.** `BootKit::plan` assembles what the guest gets: proxy settings for every
   common tool (`crates/puddle-guest-env`), the trust bundle with the company roots and the
   workspace CA (`crates/puddle-certs`), the session user, Git identity and editor settings.
   `BootKit::spec` builds the sandbox spec with memory, CPUs, a vsock port that leads to the route, the
   volume at `/workspace`, a root disk, a disk for Docker, and the boot files mounted under `/puddle/`
   (`crates/puddle-boot/src/assets.rs`). `crates/puddle-compute-msb/src/spec.rs` asserts that the
   sandbox has no network policy and switches the network device off.
5. **Boot hook and gate** (`crates/puddle-boot/src/hook.rs`). The hook opens the readiness gate as
   `Booting`, creates the sandbox, then runs `/puddle/boot.sh` as root with the plan on stdin. The
   script writes the files, updates the CA store, makes the session user `agent`, starts
   `puddle-agent` under a supervisor and waits until it listens, then runs the image's own
   entrypoint. Exit 0 sets the gate to `Ready`. Any other exit sets `Failed` with the script's error
   output and stops the sandbox. Until the gate is `Ready`, nothing gets exec or SSH
   (`crates/puddle-boot/src/gate.rs`).
6. **Agent link.** The agent dials the host over vsock and keeps a small pool of yamux sessions
   (`crates/puddle-agent/src/upstream.rs`). On its control stream it says hello with its protocol
   version (`crates/puddle-agent-proto/src/host.rs`).
7. **Settle and clone** (`crates/puddle-host/src/workspaces/settle.rs`,
   `crates/puddle-host/src/workspaces/create_and_grow.rs`). The SSH endpoint opens only if direct SSH
   is on for the workspace, and pinned port forwards come back. Puddle clones each repository from
   the form inside the guest with `git clone` run as the session user, so the clone goes through the
   proxy and gets its credential like any other git command (6.4). A failed clone raises a problem
   and does not fail the workspace.
8. **Done.** `conclude` (`crates/puddle-host/src/workspaces/plumbing.rs`) moves the status to
   `running`, writes a `workspace_op` audit record, and sends `status_changed` and the progress step
   `done`. A failure after the sandbox exists undoes the create. Puddle stops and removes the VM and
   deletes the volume if this create made it.

Progress reaches the UI as server-sent events on `GET /api/events`
(`crates/puddle-api/src/routes/events.rs`). Each frame is a JSON event whose `type` field names it
(`crates/puddle-types/src/event.rs`); the UI reads them in `ui/src/lib/api/sse.ts`. The progress
steps are `preparing_volume`, `pulling_image`, `unpacking_image`, `starting`, `syncing`, `cloning`,
then `done` or `failed`.

### Workspace states

Puddle keeps the status a user sees (`WorkspaceStatus`, `crates/puddle-types/src/event.rs`) apart
from the operation in progress. `crates/puddle-services/src/workspaces/phase.rs` holds the state
machine as `Idle(status)` or `Busy(operation, status)`, and only the transitions it admits happen.

```mermaid
stateDiagram-v2
    [*] --> created: create accepted
    created --> running: create done
    created --> [*]: create failed (removed)
    running --> draining: stop, or grow root disk
    draining --> stopped: stop done
    draining --> running: stop failed
    created --> starting: start
    stopped --> starting: start
    crashed --> starting: start
    draining --> starting: grow root disk restarts it
    starting --> running: start done
    starting --> crashed: start failed
    starting --> volume_missing: volume gone
    running --> crashed: VM died
    created --> [*]: delete
    stopped --> [*]: delete
    crashed --> [*]: delete
    volume_missing --> [*]: delete
```

Start and delete need a workspace that is down (`created`, `stopped`, `crashed` or
`volume_missing`). Stop needs `running`. The status `paused` exists in the type but no operation in
this machine leads to it.

## 6.3 An outbound request: rule, Inbox and approval

Code in the VM opens a connection to a host. Nothing in the VM can reach the network, so every
connection is a request to Puddle's proxy, which decides on the name before it looks the name up.

```mermaid
sequenceDiagram
    autonumber
    participant T as Tool in the guest
    participant Ag as puddle-agent
    participant Px as puddle-proxy
    participant NP as puddle-netpolicy
    participant St as puddle-store (Policy)
    participant UI as UI (Inbox)
    actor U as User
    participant Up as puddle-upstream
    participant S as Server

    T->>Ag: CONNECT host:443 to 127.0.0.1:3128
    Ag->>Px: same bytes on a yamux stream over vsock
    Px->>NP: check the name (literal IPs, blocked names)
    Px->>St: decide(workspace, host, port)
    alt no rule matches
        St->>St: pending row, audit PendingCreated
        St-->>UI: SSE pending_opened
        Px-->>T: 403 waiting for approval in Puddle
        U->>UI: allow (workspace or global, optional time limit)
        UI->>St: POST /api/pending/{id}/approve
        St->>St: new rule, row closed, audit PendingDecided
        St-->>UI: SSE pending_closed, rules_changed
        T->>Ag: retry
        Ag->>Px: CONNECT host:443
        Px->>St: decide: allowed by the new rule
    end
    Px->>NP: resolve once, check every address
    Px->>Up: connect direct or through the company proxy
    Up->>S: TCP
    Px-->>T: 200, then splice (or TLS terminated, 6.4)
    Px->>St: one connection record in the audit log
```

1. **Into the agent.** At boot Puddle points every common tool at the agent's listener on
   `127.0.0.1:3128`, through environment variables and config files for apt, Maven, Gradle, Docker
   and others (`crates/puddle-guest-env/src/render.rs`). Nested containers use the Docker bridge
   address. Transparent capture catches tools that ignore proxy settings. The agent's stub DNS asks
   the host about the name and answers with a stand-in address from `198.18.0.0/15`. nftables
   redirects connections to those addresses to the agent, which turns them back into a `CONNECT` by
   name (`crates/puddle-agent/src/capture/`). The agent does not parse requests. It adds the origin
   and program as headers and relays bytes (`crates/puddle-agent/src/serve.rs`).
2. **Across the boundary.** Each connection is one yamux stream over vsock. It arrives on the
   workspace's route, so the host knows the workspace without trusting anything the guest says
   (`crates/puddle-agent-proto/src/host.rs`, `crates/puddle-proxy/src/route.rs`).
3. **Read the target** (`crates/puddle-proxy/src/proxy.rs` `serve`). Above a per-workspace stream
   cap the proxy answers `503`. It reads the request head within a size and time bound and
   normalises the host name (`crates/puddle-netpolicy/src/name.rs`). It accepts `CONNECT` and
   absolute-form plain HTTP, and admits plain HTTP per request (`crates/puddle-proxy/src/plain.rs`).
4. **Name guard, then rules** (`crates/puddle-proxy/src/proxy/admit.rs`). The proxy refuses a
   literal address here, and a name that is blocked by itself, such as a name in a local category
   that is off or one of Puddle's own endpoints. Such a refusal never becomes a request in the Inbox
   (`crates/puddle-netpolicy/src/guard.rs`). Then the `Policy` trait
   (`crates/puddle-types/src/policy.rs`) asks the store. The store matches against an
   in-memory rule index and ranks matches by precedence, then pattern specificity, then workspace
   over global, then deny over allow (`crates/puddle-store/src/engine.rs`).
5. **No match.** The store records a pending request, or counts one more attempt on an open one for
   the same workspace, host and port, writes an audit record and sends `pending_opened` or
   `pending_updated` after the commit (`crates/puddle-store/src/store.rs` `record_pending`). The
   proxy answers at once with `403 Forbidden, waiting for approval in Puddle`, the body
   "`<host>` is waiting for approval in Puddle; approve it there, then retry", and the headers
   `x-puddle-decision: pending` and `x-puddle-pending: <id>`. The proxy does not hold the connection
   open. The tool gets the refusal with its reason and tries again later. A request never expires by
   age, so the Inbox keeps it until the user answers. A per-workspace cap on open requests bounds a
   flood without refusing anything new.
6. **The user's answer.** The Inbox calls `POST /api/pending/{id}/approve` or `.../deny`
   (`crates/puddle-api/src/routes/pending.rs`) with a scope (this workspace or every workspace), an
   optional rule set, whether subdomains are included, and an optional time limit. The UI offers
   limits from one hour to seven days (`ui/src/lib/decision/model.ts`). A global answer needs the
   right to change global rules. In one transaction, `Store::resolve_pending` adds the rule, closes
   this request and every other open one the new rule decides, writes the audit records and swaps in
   a new rule index. That index decides the tool's next try. Network requests have no one-time
   allow, so the shortest answer is a rule with a time limit.
7. **A rule already decides.** A deny is a `403` that names the rule (`x-puddle-decision: deny`,
   `x-puddle-rule`). On an allow, the proxy resolves the name once and classifies every address
   (`crates/puddle-netpolicy/src/classify.rs`). A private, loopback or link-local address needs its
   local category switched on and an exact allow. A blocked address gets a `403` with
   `x-puddle-blocked` and a message that names the setting. If the store cannot answer, the proxy
   fails closed and answers `503`.
8. **Route out** (`crates/puddle-proxy/src/upstream.rs` `connect_out`). The proxy connects directly
   to the checked addresses, or through the company proxy that PAC, WPAD or the environment names,
   with the user's sign-in where that proxy asks for it (`crates/puddle-upstream/src/chain.rs`). It
   then either splices the bytes end to end or terminates TLS (6.4). Terminating never allows
   anything, because the rules and the address guard have already run.
9. **Audit.** Every connection that reached a decision ends as one record in the store's audit log
   (`crates/puddle-store/src/recorder.rs`), which the Activity screen shows. The record holds the
   decision, the reason, the rule or request, the address connected to and the bytes each way.

A captured connection (step 1) cannot read an HTTP answer, so its refusal is a TCP reset. An SSH
client gets the refusal text instead (`crates/puddle-agent/src/capture/listen.rs`). The agent waits
up to 60 seconds for the proxy's answer to a captured connection.

## 6.4 A git operation with a credential added

The guest never holds a token. Git in the guest talks to the real host through the proxy. For a
host that has an identity, the proxy terminates TLS, adds the credential and sends the request on.

```mermaid
sequenceDiagram
    autonumber
    participant G as git in the guest
    participant Px as puddle-proxy (termination)
    participant CA as Workspace CA (puddle-ca)
    participant Inj as GitInjector (puddle-inject)
    participant Id as puddle-store (identities, lists)
    participant Sec as puddle-secrets
    participant H as Git host

    G->>Px: CONNECT github.com:443 (allowed by a rule, 6.3)
    Px->>H: TLS to the real host, certificate verified
    Px-->>G: TLS with a leaf for github.com signed by the workspace CA
    G->>Px: GET /owner/repo.git/info/refs?service=git-upload-pack
    Px->>Inj: decide(request)
    Inj->>Id: push and pull lists, identity for host and owner
    Inj->>Sec: token for that identity (OS store, gh, Git Credential Manager)
    Inj-->>Px: add Authorization
    Px->>H: request with the credential
    H-->>Px: response
    Px-->>G: response (a 401 on Puddle's credential becomes Puddle's refusal)
```

1. **Which hosts are decrypted.** The workspace's termination set holds the hosts of its identities,
   secrets and captured logins (`crates/puddle-host/src/injection.rs`). The proxy terminates only
   port 443 to a name in that set and splices everything else. If the user switched on decrypting
   every host, it terminates any name (`crates/puddle-proxy/src/terminate/mod.rs`
   `Termination::mode_for`).
2. **TLS.** The proxy reads the guest's ClientHello. On a host with a credential it refuses a name
   that does not match the `CONNECT` target. On a host decrypted only because of the switch it
   passes such a name through. It connects to the real server first, then answers the guest with a
   leaf signed by the workspace CA, which the boot hook put in the guest's trust bundle
   (`crates/puddle-proxy/src/terminate/session.rs`, `crates/puddle-ca/src/authority.rs`).
3. **Decide per request** (`crates/puddle-inject/src/injector.rs` `decide_git`). The path gives the
   repository and whether it is a push or a pull (`crates/puddle-inject/src/git_path.rs`). The
   injector checks the workspace's push and pull lists, and a miss is a `403` and a
   `git_access_denied` event. A request that already carries `Authorization` passes unchanged.
   Otherwise the injector chooses the identity by host, then owner
   (`crates/puddle-store/src/identity.rs` `resolve`), with three outcomes:
   - One identity covers the request. The injector checks the token's scope against host and
     organisation and adds the token.
   - No identity covers it. The request goes out without a credential, so public repositories work.
   - More than one could cover it. The answer is `409`, and the user must choose.
4. **Where the token comes from** (`crates/puddle-secrets/src/sources.rs`). The sources are the OS
   credential store, `gh auth token`, `git credential fill` for Git Credential Manager, and the
   Azure CLI. `crates/puddle-secrets/src/cache.rs` caches the token in memory. If the source cannot
   give a token, a read goes out without one and a write gets `502`.

**Git over SSH.** A guest that runs `git clone git@github.com:...` does not get a tunnel to the
host's SSH port. When the target is port 22 of a known git host or of a host with an identity, the
proxy acts as the SSH server itself, with host keys it keeps in memory
(`crates/puddle-proxy/src/ssh_git/session.rs`). It first admits the same name on port 443, so the
same rules apply. It accepts only `git-upload-pack` and `git-receive-pack`. It asks the same
`GitInjector` about an equivalent `info/refs` request, so the push and pull lists and the identity
choice are the same as over HTTPS. Then it turns the pkt-line stream into smart-HTTP requests and
sends them through the workspace's own TLS termination (`crates/puddle-proxy/src/ssh_git/bridge.rs`,
`crates/puddle-proxy/src/ssh_git/https.rs`). The token is added there. SSH to any other host is
refused with a reason.

**Logins of tools.** Tools that sign in themselves, such as Claude Code, GitHub, Microsoft Entra,
OpenAI Codex and Docker Hub, go through the same termination. On a token endpoint,
`crates/puddle-logins` stores the real token in the OS store and gives the tool a stand-in, through
the `ExchangeRewriter` trait of `crates/puddle-proxy/src/terminate/exchange.rs`. On later requests
the proxy swaps the stand-in for the real token on the way out. The proxy refuses a token endpoint
on a connection that is not decrypted, so the real token cannot reach the guest by accident.

## 6.5 Open an editor

### Browser editor

```mermaid
sequenceDiagram
    autonumber
    participant UI
    participant API as puddle-api
    participant App as puddle-app (launcher)
    participant Fr as puddle-front
    participant Ag as puddle-agent
    participant Ed as editor server (guest)

    Note over Ag,Ed: at boot the agent starts the editor server on 127.0.0.1:41337
    UI->>API: POST /api/workspaces/{id}/attach (browser)
    API->>App: open_browser(origin)
    App->>Fr: sign in with the editor's password, session cookie
    App->>App: new window on http://<id>.localhost:<front port>
    App->>Fr: HTTP and WebSocket from the window
    Fr->>Ag: yamux stream "editor" over vsock
    Ag->>Ed: 127.0.0.1:41337
```

1. **The editor server runs before anyone opens it.** At boot the agent starts the editor server the
   host chose and restarts it if it dies (`crates/puddle-agent/src/editor.rs`). Its password is new
   at every boot. code-server ships with Puddle and is mounted read-only at `/puddle/code-server`.
   Microsoft's VS Code server is chosen only if the user picked it and accepted Microsoft's terms in
   Puddle at the current terms version (`crates/puddle-settings/src/consent.rs`). The agent then
   downloads it through the proxy from Microsoft's update service and keeps it on the volume
   (`crates/puddle-agent/src/microsoft.rs`). The choice is read at each sandbox start.
2. **Open.** The UI calls `POST /api/workspaces/{id}/attach` with mode `browser`
   (`crates/puddle-api/src/routes/workspaces.rs`). The host computes the workspace's origin,
   `http://<id>.localhost:<front port>` (`crates/puddle-front/src/server.rs` `origin_of`). The desktop
   shell's launcher gets the editor password from the guest, signs in through the front, and opens
   a window on that origin with its own browser data folder (`crates/puddle-app/src/launcher.rs`). The
   password goes no further than that sign-in.
3. **Front** (`crates/puddle-front`). The front is one listener on `127.0.0.1`. Only the computer
   can reach it, and it is registered as one of Puddle's own endpoints, so no workspace can reach
   it. It accepts only the host names `<id>.localhost` and `<port>.<id>.localhost`. The second form
   reaches a port in the guest for the editor's port links, and only while the agent reports a
   process listening on that port or a forward to it is open. The front refuses foreign origins and
   cross-site fetches (`Sec-Fetch-Site: cross-site`) of a port. It holds no credential of its own.
   The editor server's own login stays in force, and a port's app has none unless it brings one.
   Each request becomes a yamux stream with the `editor` preamble to the agent,
   which connects to the editor server in the guest (`crates/puddle-front/src/editor.rs`).

### Desktop VS Code over SSH

```mermaid
sequenceDiagram
    autonumber
    participant VS as VS Code (Remote-SSH)
    participant Br as puddle ssh-bridge
    participant IPC as SSH endpoint (pipe or socket)
    participant SSH as puddle-ssh
    participant MSB as msb SSH server (SDK)
    participant G as Guest

    Note over IPC: opened at boot only if direct SSH is on
    VS->>Br: ssh puddle-<id> (ProxyCommand from Puddle's ssh config)
    Br->>IPC: relay stdin and stdout
    IPC->>SSH: one SSH connection per client
    SSH->>MSB: serve_connection (only when the gate is Ready)
    MSB->>G: session as the session user
```

1. **Direct SSH is a per-workspace switch, off by default.** Turning it on shows a trust dialog once.
   The dialog says that a desktop editor's remote side can run code with the user's rights on the
   computer and read the editor's secrets (`ui/src/lib/workspaces/direct-ssh.ts`). While it is off, Puddle opens no SSH
   endpoint and writes no SSH config entry, and the API refuses a desktop attach.
2. **Endpoint and config.** At boot, `open_ssh` (`crates/puddle-host/src/workspaces/access.rs`) opens
   an owner-only endpoint (`crates/puddle-ipc`). On Windows it is a named pipe whose access list
   holds only the current user. On Linux it is a socket file with mode `0600` in a `0700` folder. Puddle writes one
   `Host puddle-<id>` entry into its own SSH config file in the data folder, and adds one `Include`
   line for that file at the top of `~/.ssh/config` the first time
   (`crates/puddle-host/src/ssh_config.rs`). The entry sets `ProxyCommand` to `puddle ssh-bridge`, a
   login key of Puddle's, no agent or X11 forwarding and a known-hosts file per workspace.
3. **Open.** The attach call with mode `desktop` starts VS Code with a
   `vscode-remote://ssh-remote+puddle-<id>` folder URI (`crates/puddle-host/src/vscode.rs`).
   `puddle ssh-bridge` relays the SSH bytes to the endpoint (`crates/puddle/src/cmd/ssh_bridge.rs`,
   `crates/puddle-ssh/src/bridge.rs`). `crates/puddle-ssh` gives each client its own SSH connection
   to the msb SDK's SSH server (`crates/puddle-compute-msb/src/sandbox.rs`), with no idle timeout.
   There is no `sshd` in the image.

**Port forwards.** The Ports tab forwards a guest port to a port on `127.0.0.1` of the computer over
the agent's `forward` stream, not over SSH, so forwards work with direct SSH off. Pinned forwards
come back at every start (`crates/puddle-ports`). The host also builds `Ports` with
`with_auto_forward` (`crates/puddle-host/src/host.rs`). When the agent reports a new listening port
in a running workspace, the host forwards it to the same number on `127.0.0.1` if that number is
free, and closes the forward when the guest stops listening. Puddle does not reopen a port the user
closed while it keeps listening, leaves a pinned port to its pin, and skips a taken port without a
notice. The report is the guest's claim, so the guest decides which numbers Puddle tries
(`docs/spec/ports-and-front.md`).

## 6.6 Stop, start and delete

```mermaid
sequenceDiagram
    autonumber
    participant UI
    participant WS as HostWorkspaces
    participant Vol as puddle-workspace
    participant MSB as msb
    participant Inj as Injection
    participant St as puddle-store

    UI->>WS: POST .../stop
    WS->>Vol: trim the disk (fstrim)
    WS->>MSB: stop the VM (sandbox and volume kept)
    WS->>Inj: end: drop the CA, close the SSH endpoint, forwards
    WS-->>UI: stopped
    UI->>WS: POST .../start
    WS->>Inj: begin: a new CA
    WS->>MSB: start the kept sandbox, boot hook, gate
    WS-->>UI: running
    UI->>WS: GET .../delete-check
    WS->>Vol: maintenance sandbox: uncommitted, unpushed, stashes
    WS-->>UI: what would be lost, fingerprint
    UI->>WS: DELETE ... {confirm, fingerprint}
    WS->>Vol: check again, remove sandbox and volume
    WS->>St: delete the workspace's rules, requests, identities, env
    WS-->>UI: done
```

- **Stop** (`crates/puddle-host/src/workspaces/start_stop_delete.rs` `stop_work`). The status turns
  `draining`. Terminals end and the browser window closes. Puddle trims the disk so freed space goes
  back to the computer, then stops the VM. A forced stop raises a problem. Then `quiesce`
  (`crates/puddle-host/src/workspaces/access.rs`) releases what belonged to the running VM. The
  forwards close and their pins stay, the workspace CA and its TLS termination go away, and the SSH
  endpoint closes and its config entry goes too. The sandbox with its root disk and the volume stay.
- **Start.** A workspace that is down starts again in place. Puddle starts the kept sandbox with a
  new plan and a new CA (`restart_in_place`), and the boot hook and gate run as in 6.2. Puddle
  adopts a sandbox left by an earlier run when its route matches. If it cannot reuse the sandbox, it
  removes it and boots a new one on the same volume. A volume that is gone gives `volume_missing`.
  Puddle never recreates it empty, because an empty volume would hide the loss of the user's work.
- **Delete** (`delete_work`). Only a workspace that is down can be deleted. First a short-lived
  maintenance sandbox mounts the volume and lists uncommitted changes, unpushed commits and stashes
  (`crates/puddle-workspace/src/workspaces.rs` `check_delete`). The UI shows them and sends back the
  fingerprint of what the user saw. The delete checks again and refuses if anything changed. Then
  Puddle removes the sandbox and the volume. This is the only place that deletes a volume.
  `Store::delete_workspace` (`crates/puddle-store/src/store/workspaces.rs`) then deletes the
  workspace's rules with an audit record each, closes its open requests, and deletes its
  identities, environment, stand-ins and forwards, all in one transaction. The workspace's secret
  values leave the credential store. The next start retries leftovers that a failed step could not
  remove (`sweep_retired`).
- **Audit.** Create and delete always write a `workspace_op` record; stop and start write one only
  when they fail.

## 6.7 Quit

`RunEvent::Exit` runs `shell::stop` (`crates/puddle-app/src/shell.rs`). The editor windows close,
and the shell asks each guest to end its editor's extension hosts, waiting up to 10 seconds. Then
`Host::shutdown` (`crates/puddle-host/src/host.rs`, `SHUTDOWN_STEPS` in `steps.rs`) runs these steps
in a fixed order:

1. Refuse new workspace operations with "Puddle is shutting down", and give running ones a short
   grace period.
2. Trim and stop every VM in parallel, with at most 30 seconds for the trim and 45 for the stop
   (`crates/puddle-lifecycle/src/shutdown.rs`). Puddle remembers a disk it could not trim and
   reports it at the next start.
3. Drop every workspace CA, and close the SSH endpoints and routes.
4. Stop the API, the sweeper, the pull proxy, the front and the watchers.
5. Release the data lock last.

Quit stops the VMs and does not remove them, so the next start finds the sandboxes and volumes as
they were.

## 6.8 Upgrade

The Windows installer replaces the program files and leaves the data folder alone (section 7). It
refuses to run while Puddle or `msb` is running. The first start of the new version then handles
each part as follows.

- **Store.** The schema version is SQLite's `user_version`, and the migrations are an append-only
  list (`SCHEMA_VERSION` in `crates/puddle-store/src/schema.rs`, with the runner in
  `schema/migrations.rs`). Before migrating, the store writes a copy `puddle.db.pre-v<N>` and keeps
  the last two. All steps and the version bump run in one transaction, and a step that breaks a
  foreign key aborts it. The store refuses a database from a newer Puddle, and the app says that
  nothing in the data folder changed (`crates/puddle-app/src/shell.rs`).
- **Going back.** The database can go back to the `puddle.db.pre-v<N>` copy with an older Puddle
  installed. The MSI refuses a downgrade, so the user uninstalls the new version first, and the data
  folder stays. Everything written to the database since the upgrade is lost. `workspaces.json` and
  the settings documents have no copy. Puddle rewrites them in the new format at their next save,
  and an older Puddle refuses a newer file. The `msb/` home has no copy either. Those files come back
  only from a `puddle backup` taken before the upgrade. No command does this, and the steps are in
  [docs/backup.md](../backup.md#going-back-after-a-bad-upgrade).
- **Workspace list.** `workspaces.json` carries a version. Puddle reads an older version and upgrades
  it in memory, and refuses a newer one as written by a newer Puddle (`crates/puddle-host/src/state_files.rs`).
- **Runtime.** The new `msb` ships in the new install folder and is checked like any start (6.1).
  The runtime's own home, `MSB_HOME`, is the `msb/` folder of the data folder (section 7). It is not
  part of the install, and the new `msb` opens the sandboxes, volumes and database the old one left
  there. The `puddle.db.pre-v<N>` copy covers Puddle's store, not this home. A layout change in the
  home between two pinned `msb` versions is msb's own, and the only check is the MSI upgrade job
  with a workspace that has files (section 10).
- **Guest agent.** Every host start copies the installed agent into the guest share, so a workspace
  gets the new agent at its next start. The host spots a workspace that still runs the old agent
  from the agent's hello. The protocol mismatch shows as a problem that says to stop and start the
  workspace (`crates/puddle-host/src/agent_reports.rs`).

The app has no update check. A daily workflow builds and re-signs the freshness file that a future
update list would use (`crates/puddle-freshness`, `.github/workflows/freshness.yml`), but no
product code reads it, so Puddle makes no outbound call the user did not ask for.

## 6.9 Crash and start-up errors

**When Puddle dies.** On Windows the kill-on-close job ends every VM process with the shell. On Linux
the runtime's parent watchdog does it (`crates/puddle-lifecycle/src/job.rs`). The work stays on the
volumes. A panic writes a crash report to `crashes/` in the data folder, or to the temp folder if the
data folder is not writable, and keeps the newest few (`crates/puddle-app/src/crash.rs`). Puddle
writes no core dump and uploads nothing. A panic inside a background task ends that task, not the process.

**The next start reconciles** (`crates/puddle-lifecycle/src/reconcile.rs`, called from
`crates/puddle-host/src/host/reconcile.rs`) before it serves anything:

- It trims and stops Puddle-owned VMs that are still running.
- It removes sandbox records that the workspace list does not claim. It removes a volume only when
  the volume's create never finished. It keeps and reports an unknown volume, because removing a
  user's data on a guess is worse than leaving a stray disk.
- It sets each workspace's status from what it found, such as `crashed` or `volume_missing`, and
  raises the findings as problems the UI shows.
- It empties Puddle's SSH config file, completes deletes that did not finish and removes half-made
  pre-migration copies.

Pending requests are rows in the store and survive a crash like the rules do.

**Start-up errors.** Every failure while starting becomes a `HostError`
(`crates/puddle-host/src/error.rs`) with a sentence for the user. The app writes it to
`startup-error.txt` in the data folder and reports "Puddle did not start: `<reason>`" with the path
of that file (`crates/puddle-app/src/crash.rs`). A release build on Windows shows it in a message
box (`crates/puddle-app/src/main.rs`), and other builds print it to standard error. The common cases
are these.

| Cause                                        | What happens                                                                                                                                                                  | Code                                                                      |
| -------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| Second start                                 | The single-instance plugin focuses the running window; a second host on the same data folder is refused with the holder's process id                                          | `crates/puddle-app/src/shell.rs`, `crates/puddle-fs/src/lock.rs`          |
| Runtime missing, wrong version or wrong hash | Start refused; the message points to `puddle doctor`                                                                                                                          | `crates/puddle-runtime/src/runtime.rs`, `crates/puddle-host/src/error.rs` |
| Database from a newer Puddle                 | Start refused; nothing in the data folder changed                                                                                                                             | `crates/puddle-store/src/schema/migrations.rs`                            |
| Database unreadable                          | Start refused with the store's error; there is no repair step                                                                                                                 | `crates/puddle-store/src/store.rs`                                        |
| Port taken                                   | Cannot happen for the API and the pull proxy (the OS picks a free port). The editor front keeps its port across starts; if it is taken, it takes another and raises a problem | `crates/puddle-host/src/front.rs`                                         |
| No hypervisor (WHP or KVM)                   | Not checked at start: `puddle doctor` and the welcome check step test it and report it                                                                                        | `crates/puddle-doctor/src/diagnose.rs`                                    |

Problems found after the start are not start-up errors. A VM that died, an out-of-memory kill in the
guest, a disk nearly full and a protocol mismatch are events and problems that the UI shows
(`crates/puddle-types/src/event.rs`).
