# Puddle engineering standards

Puddle is a security tool that agents write most of. The gates below apply to every change, by a human or
an agent. A change is done when its behaviour is tested at the right tiers, `scripts/check.sh` passes, the
pull request's required checks pass, and it keeps the product [principles](principles.md). A change that
would break a principle does not land; open an issue instead.

Contents: [layout](#1-workspace-layout) · [toolchain](#2-toolchain) · [workflow](#3-workflow-for-agents-and-humans)
· [commits](#4-commits-and-pull-requests) · [code](#5-code) · [errors](#6-error-handling) ·
[logging](#7-logging) · [testing](#8-testing) · [coverage](#9-coverage) · [CI](#10-ci) ·
[licence headers](#11-licence-headers) · [dependencies](#12-dependencies) · [the UI](#13-the-ui-ui)

## 1. Workspace layout

One Cargo workspace holds one crate per component, so parallel work lands in different crates and rarely
collides.

| Crate | Kind | Owns |
|---|---|---|
| `crates/puddle-types` | lib | Shared IDs, wire types, errors that cross crate boundaries (validated names, guest files/env, memory size, events). No I/O. |
| `crates/puddle-settings` | lib | The settings model: global settings, per-workspace overrides and their resolution, the consent store; versioned documents with migrations and kept unknown fields. No storage, no I/O |
| `crates/puddle-compute` | lib | The compute-plane contract: `Runtime`/`Sandbox` traits, `FakeRuntime` (feature `fake`), the contract suite every runtime passes (feature `contract`). Other crates build on it (msb adapter, boot hook, workspace, lifecycle, ...) |
| `crates/puddle-compute-msb` | lib | The compute-plane traits over the msb SDK (the only crate that calls it): sandboxes, volumes, image pull (with Puddle's registry roots), exec, SSH, the memory setting; `SDK_OPTIONS` lists every SDK option set or defaulted (input to a sandbox-escape review). VM tests: the contract suite and the hostile-guest cases |
| `crates/puddle-runtime` | lib | The bundled msb runtime: runtime folder and private `MSB_HOME`, the `MSB_*` environment of a child msb process, the per-OS runtime file-name table and `GuestArch` (`check.sh platform-literals` keeps the names out of other crates), exact `<release>-puddle.N` version check from msb's embedded `.msbver`; the proxy environment that sends msb's image pulls through Puddle's pull proxy |
| `crates/puddle-boot` | lib | Boot hook (`guest/boot.sh`, `guest/agent-supervise.sh`, POSIX sh) and the readiness gate: no SSH or exec before the hook returns 0; applies provider `GuestFile`s/env as a list, and git author rules by remote (`includeIf hasconfig:remote.*.url`, one author file per rule) |
| `crates/puddle-netpolicy` | lib | The destination guard: strict host-name normalisation (IDNA, LDH, canonical IPs), address classes, the local-destination toggles and wildcard rule, the company-network category (the host's signals decide, through `CompanySignals`; the category is empty until the host supplies them), the registry of Puddle's own endpoints, block messages. Pure policy, no network I/O |
| `crates/puddle-ca` | lib | The per-workspace CA for credential injection: no name constraint (the decrypt set is the limit), `pathLen 0`, DNS names only, a key that is never exported or serialised, a bounded leaf cache per workspace, the guest trust bundle as a list of CAs. In memory only, no I/O |
| `crates/puddle-secrets` | lib | Where the host gets a secret: a closed list of sources (signed-in `gh` account, one Git credential for a host and an account or URL path, a pasted token in the OS store under Puddle's own name) behind one `Fetch` interface, run with every prompt off and a time limit; an in-memory cache with expiry; a fixed list of listing commands that return account names only. A source that needs a login is an error, never a window; only the user's own click can start a sign-in (`SignIns`: `gh auth login --web`, or Git Credential Manager allowed to open its window) |
| `crates/puddle-inject` | lib | The credential injector for Git hosts, the proxy's `Injector` hook for a workspace: reads the repository and the kind of access (fetch, push, LFS) from a request path in one canonical spelling and refuses any other, applies the workspace's push and pull lists, and adds the credential of the identity that covers the repository's owner when the request carries no `Authorization` of its own. Reads the identities and the table from the store and the secret from `puddle-secrets` at each request; holds none. A crate of its own because it needs the store, the secrets and the proxy's hook, which do not depend on one another |
| `crates/puddle-repos` | lib | Which repositories an identity's credentials reach, and who a credential's account is: GitHub's `GET /user/repos` (paged, following `Link` only to the same host and path) and Azure DevOps' organisation-wide list for each organisation a credential names, read on the host with the credential's own token through Puddle's company-proxy route (`HostApi`: no redirect followed, answers capped), kept in memory per credential (current for ten minutes, one read at a time, a host's rate limits honoured with a doubling wait, a list that cannot be refreshed served stale with the reason). `FakeApi` (feature `testing`) scripts a host's answers for tests. A new crate because it is neither a secret source (`puddle-secrets`) nor part of the API |
| `crates/puddle-logins` | lib | Captured logins: the built-in profiles of Claude Code and GitHub (data: token endpoints, token fields, hosts), the token-exchange rewriter that `puddle-proxy` calls for a login's token endpoint (it keeps the real tokens in the operating system's credential store, one entry for each workspace, profile and role, and gives the workspace stand-ins with the tokens' shape), and the notices when a login cannot be captured, through a trait the host implements |
| `crates/puddle-workspace` | lib | Workspace volume lifecycle (ADR 0006): one named disk volume `ws-<id>` per workspace at `/workspace` in its sandbox (checkouts in subdirectories, `.puddle/` beside them), Puddle's own holder tracking (one writer, refusal names the holder), cleanup after failed creates, `fstrim` on stop and "reclaim space", delete only after the unsaved-work check (`guest/delete-check.sh`) and an explicit confirmation; short-lived maintenance sandboxes `m--<id>` for stopped workspaces |
| `crates/puddle-guest-env` | lib | Boot-time proxy config: a pure function from proxy settings and the image env to the proxy `GuestEnv` and tool config `GuestFile`s (apt, sudo, Maven, Gradle, Docker CLI) the boot hook applies. No I/O |
| `crates/puddle-certs` | lib | Corporate root sync: reads the host's admin- and user-added `Root`/`CA` stores minus `Disallowed` (Windows; its `unsafe` CryptoAPI calls are in `platform/windows.rs`), selects (expired and distrusted out, each certificate once) and turns them plus Puddle's CAs into guest files, env and the bundle step `guest/ca-bundle.sh` (append to the image's bundle, never replace) |
| `crates/puddle-proxy` | lib | Egress proxy: CONNECT/HTTP, pending requests, toggles, TLS termination of bound hosts (`terminate`: guest leg, upstream leg, the `Injector` hook that `puddle-inject` implements, the registry of stand-ins swapped for their real values and put back in place of them in answers, the `ExchangeRewriter` hook that `puddle-logins` implements to read a login's token exchange), the registry of what each workspace decrypts (changed while it runs), upstream chaining, transparent capture; the image-pull proxy for Puddle's own registry traffic (loopback, per-run token, guard without rules) |
| `crates/puddle-upstream` | lib | The company proxy in front of Puddle: discovery (WinINet, WinHTTP PAC/WPAD, policy, env, per-epoch cache, change notification) in `discovery`; the chained connect (route hops, `CONNECT`/absolute form, `407` loop, Basic, host-side `host::connect`) in `chain`; TLS on top of it (`TlsClient`, `tls_connect`: the platform verifier plus corporate roots) in `tls`; proxy sign-in: the portable Negotiate/NTLM protocol over a `TokenSource` in `negotiate`, Windows SSPI as the logged-on user in `windows/sspi.rs`, the `ProxyAuth` seam (`NoAuth` on Unix) in `auth`; a snapshot for the network-health report (`Discovery::health`, `Chain::sign_ins`) in `health` and `signin`, with `redact` for text that comes from outside; feature `testing` has `FakeOs` and a scripted `FakeProxy` |
| `crates/puddle-store` | lib | SQLite schema and migrations, rules engine, grants, audit log, sweeper; Git identities (author, credential references, what each covers) and each workspace's identities, repository table and push and pull switches |
| `crates/puddle-api` | lib | axum API on 127.0.0.1 (plus the opt-in TLS network listener of remote serving, one named interface), SSE, bearer token and Host/Origin guard, the OpenAPI contract and its generated TypeScript (`openapi/`, ADR 0004); serves the built UI from the same origin (feature `embedded-ui`); the network-health report (`GET /api/network-health`) is built from `puddle-upstream` and `puddle-certs` in `network_health` |
| `crates/puddle-services` | lib | The service traits the host implements and the API serves (workspaces, credentials, repos, backup and restore, terminals, doctor, network health and the rest), the wire types they speak, `ApiError`, and the in-memory fakes and contract suite behind feature `testing`; `puddle-api` re-exports them while callers migrate |
| `crates/puddle-agent` | bin | Guest agent (static musl binary, ADR 0005): vsock to the host proxy; the stub DNS and stand-in table for tools that ignore the proxy settings (`capture/`); the listening-ports report and the guest end of the host's port forwards |
| `crates/puddle-agent-proto` | lib | The wire protocol between the agent and the host: yamux settings, stream kinds, control messages, the `resolve` lookup stream, the host-opened `forward` stream, host session, reset-preserving splice |
| `crates/puddle` | bin + lib | Host program `puddle(.exe)`: CLI (`doctor`, `ssh-bridge`, `backup`, `serve` around `puddle-host`) |
| `crates/xtask` | bin (dev) | `cargo xtask runtime` (the OS's runtime folder: the fork release's msb (Linux: `--msb` for a tag whose release has none) plus the firmware, on Linux under both names it needs; checksums, `licenses/`), `cargo xtask notices` (third-party notices; `--check` is a gate); never shipped |
| `crates/puddle-fs` | lib | Per-OS file-system seams: `data_dir()` (the `dirs` crate: `%LOCALAPPDATA%\puddle`, `$XDG_DATA_HOME/puddle`, `~/Library/Application Support/puddle`) and `private` (owner-only files and folders: `0600`/`0700` on Unix; on Windows a protected ACL with one entry for the current user, set at creation). Its `unsafe` (Win32 security calls) is in one module, `win`, which `puddle-ipc` shares for its pipe descriptor. Own crate because both the API and the runtime layout need it and neither may depend on the other |
| `crates/puddle-test-kit` | lib (dev) | Shared test helpers, a dev-dependency only (`scripts/quality-gate.py` fails a product crate that lists it, or `puddle-e2e`, `puddle-vm-tests` or a `*-test-support` crate, under `[dependencies]` or `[build-dependencies]`, also renamed, per target or through a workspace rename, and fails a manifest it cannot parse): `eventually` (a named wait, bounded below nextest's slow-timeout), `next_event_within`, `next_event_matching`, `no_event_for` and `no_event_matching` (channel reads), `bound_port` (a listener that stays bound), `TestDir` (a unique temporary folder), `cpu_time` (runs a synchronous call and returns the calling thread's CPU time, the clock for a bar on how much work a call does; `CLOCK_THREAD_CPUTIME_ID` / `GetThreadTimes` through the `cpu-time` crate), `capture_logs`, `capture_logs_at`, `capture_lines` and `scoped_default` (the log lines a test's thread wrote; a test never sets its own thread-scoped subscriber, because tracing then drops a line another thread reached first: the quality gate (`ban-log-capture`) fails `set_default`, `subscriber::with_default`, `dispatcher::with_default` and `impl Subscriber for` outside this crate) |
| `crates/puddle-appicon` | lib | Puddle's app icons: the built-in duck icons drawn at any size (`tiny-skia`, no unsafe code), and the check and resize of an image the user gives, both ending as a square RGBA icon the shell and the Settings preview show alike |
| `crates/puddle-no-dump` | lib | Keeps a Puddle process that holds credentials out of core files and crash dumps: `PR_SET_DUMPABLE 0` on Linux, a Windows Error Reporting exclusion on Windows; `PUDDLE_ALLOW_DUMPS=1` switches it off for diagnosis (`unsafe` only on Windows) |
| `crates/puddle-ssh-agent` | lib | A client for the SSH agent on the host (where it listens, which keys it holds, bounded list and sign requests) and the filtered agent a workspace may be given: signatures only for a login to an allowed host over a session Puddle saw, never for a Git host's key |
| `crates/puddle-process` | lib | Starts a child process the one way the host does: `command(program)` is `std::process::Command::new` with `CREATE_NO_WINDOW` on Windows (why, and the `spawn` gate: section 5, "Child processes"); tokio callers wrap it with `tokio::process::Command::from`. `tests/console_window.rs` starts a probe from a process without a console and checks it gets no window (Windows) |
| `crates/puddle-fd-limit` | lib | The open-file limit: `raise_open_file_limit` lifts the soft `RLIMIT_NOFILE` to the hard limit once at start (the guest agent also tries to lift the hard limit, as root in the guest) and `OpenFileLimit::log` says what the process got, warning when it is below what a busy workspace needs. Safe `rustix` calls on Unix; nothing to do on Windows, which has no per-process descriptor cap. Used by `puddle-agent` and `puddle-host` |
| `crates/puddle-freshness` | lib + bin | The signed freshness file of the update list: the JSON format (statement of project, sequence, issue and expiry times, signed with Ed25519 over the exact statement text), `verify` (trusted keys, expiry, a cap on the window, a sequence ceiling, no lower sequence than one already seen), `sign` and `refresh` (the next sequence, recovering after an expired file, never restarting over a file it cannot trust), and the `puddle-freshness` command the daily `freshness` workflow runs. Holds no key: the client compiles its public keys in, the workflow reads the seed from a repository secret |
| `crates/puddle-log` | lib | The log filter of Puddle's programs (`puddle serve`, the desktop app, the guest agent): the level `PUDDLE_LOG` asks for applies to Puddle's own crates, every other crate stays at `info` unless named (`PUDDLE_LOG=trace,hyper=debug`), so a trace log never carries a dependency's internals; the level can change while the program runs (`apply_setting`), the log file (`logs/puddle.log`, rolling) and `redact` and the log bundle writer (`write_bundle`) |
| `crates/puddle-ipc` | lib | Per-workspace host endpoints (named pipe / Unix socket) only the current user can open: owner-only DACL, first-instance check, random names, `0600` sockets in a `0700` dir. Its only `unsafe` is creating a pipe with a security descriptor (`windows/security.rs`); the descriptor helpers come from `puddle-fs` |
| `crates/puddle-ports` | lib | A workspace's ports: what listens in the guest, forwards from the guest to the host's loopback (listeners registered as Puddle's own), pinned forwards kept through a `Pins` store, who holds a port |
| `crates/puddle-front` | lib | The browser editor's front: one loopback listener (registered as Puddle's own) that routes `<workspace>.localhost` to the editor server in the guest through the agent's `editor` stream, with Microsoft's secret-key cookie, frame headers and a count of connected windows |
| `crates/puddle-ssh` | lib | A workspace's SSH endpoint (one runtime SSH connection per client, served only through the readiness gate, refusal line) and the `puddle ssh-bridge` relay |
| `crates/puddle-doctor` | lib | `puddle doctor`: host prerequisites (firmware virtualization, WHP/KVM, code integrity, job object), the bundled runtime (present, permitted, exact version), msb starting, a test boot of a 132-byte probe in a tiny root file system, Global Secure Access; each finding with its exact fix, text and JSON (`schema_version`). Checks are pure over a `Probe` (faked in tests); the Win32 calls (its only `unsafe`) are in `sys/windows.rs` |
| `crates/puddle-lifecycle` | lib | Shutdown and reconcile: trim and stop of every sandbox when Puddle exits, shutdown triggers (Ctrl-C, console close, signals), the front/worker split that keeps console events away from the VMs, the one kill-on-close job Puddle and every msb child run in (resource limits for sandbox escapes go there), reconcile at start that touches only Puddle-owned names. Its `unsafe` (Win32 job and console calls) is in `windows/sys.rs` |
| `crates/puddle-host` | lib | The host process as a library, the one composition root: a synchronous `prepare` (bind the image-pull proxy, pin the process environment, check the runtime pin, read the corporate roots) and an asynchronous `Host::start` (store, settings files, upstream chain with system sign-in then Basic, runtime, reconcile, pull proxy, sweeper, workspace service, API last) with a documented `Step` order for start and for shutdown (refuse operations, finish them, trim and stop every sandbox, close routes, stop the API). Holds the real `WorkspaceService` over `puddle-workspace`, `puddle-boot`, the egress route and the SSH endpoint, and the file-backed settings and workspace list. `puddle serve` and the desktop app both embed it; the machine and the runtime are traits so the order is tested on fakes. Credential injection wiring: a CA for each running sandbox (in memory, dropped at stop) whose certificate goes into the guest's trust, the registry of what each workspace decrypts (from its identities' credential hosts, recomputed when they change), the commit authors in the guest by remote (rewritten live), and the injector and secret cache every workspace shares |
| `crates/puddle-app` | bin + lib | The desktop shell: Tauri 2 around the SPA that `puddle-api` serves from its own origin; the Puddle host (`puddle-host`, as for `puddle serve`) runs in-process, and quitting stops every workspace; feature `fixture` adds an in-memory stand-in for developing the window. The main window has one Tauri permission, the native folder dialog (`dialog:allow-open` in the capability for the label `main`, limited to the API's loopback origin; an app ACL manifest in `build.rs`, tests in `tests/acl.rs`), stays on the API origin (`navigation.rs`) and gets the token from a start-up script. Linux builds need `libwebkit2gtk-4.1-dev`; a smoke test (`e2e/smoke.mjs`, over WebView2's DevTools Protocol) runs in the `windows` workflow on the fixture and on the host, beside `e2e/sandbox-window.mjs` (a workspace window attacked from its page), `e2e/clipboard-permission.mjs` (a script's clipboard read under deny, allow and ask) and `e2e/origins.mjs` (what the webview keeps per workspace origin across a restart, a new id and a delete); `wix/main.wxs` is the per-user MSI template, built by `ci/build-msi.sh` (the `msi` workflow) |
| `crates/puddle-e2e` | lib (tests) + bin `puddle-ui-fixture` | Harness for end-to-end and hostile-guest tests, and the UI fixture backend (section 13); never a dependency of product crates |
| `crates/puddle-vm-tests` | lib (tests) | VM test harness on the msb SDK: per-run prefix, private msb home, runtime pair, scoped backend; the `vm_*` tests of tiers K/W/R. Never a dependency of product crates |

`ui/` is the Svelte single-page app (section 13), not a crate.

**Dependency direction.** `compute`, `proxy`, `store` and `settings` depend on `puddle-types`, `api`
depends on them, and `puddle` depends on `api`. `netpolicy` depends on `types` and `settings`, and `proxy`
depends on `netpolicy` for its destination checks. `proxy` and `store` don't depend on each other's
internals. The proxy asks for decisions through a trait defined in `puddle-types` or the proxy crate,
`store` implements it, and `puddle` wires them together. `puddle-agent` is built for the guest and depends
only on `puddle-types` and `puddle-agent-proto`. On the host side, `proxy` also uses `puddle-agent-proto`,
and `puddle-ipc` for the per-workspace route it listens on. There are no cycles, and no product crate
depends on `puddle-e2e` or `puddle-vm-tests`.

**New crate.** Add one only when a component doesn't fit the table, and say why in the commit. Copy an
existing `Cargo.toml` (all `*.workspace = true` fields, `[lints] workspace = true`), add it to
`[workspace.dependencies]` if other crates use it, and add a row here.

**Inside a crate.** `src/lib.rs` keeps the public API small. Group modules by concept, not by kind
(`pending.rs`, not `structs.rs`). A binary keeps `main.rs` thin and puts its logic in the library, where
unit tests reach it (see `crates/puddle/src/cli.rs`).

## 2. Toolchain

- Rust **1.99.0** is pinned in `rust-toolchain.toml`, with edition **2024** and `rust-version = "1.99"`.
  A bump is its own commit (`build: bump toolchain to 1.x`), with every gate green on Linux and Windows.
- CI builds Windows releases with native MSVC. Locally, `cargo-xwin` cross-builds the MSVC target from
  Linux. `scripts/check.sh clippy-windows` cross-checks without linking through `cargo xwin clippy`, so C
  dependencies such as the bundled SQLite compile too. It needs `clang` on `PATH`, from a distro `clang`
  package or a conda-forge `clang` environment, and `llvm-rc` for the shell's Windows resources
  (`tauri-winres`). When `llvm-rc` isn't on `PATH`, the gate adds the newest `/usr/lib/llvm-*/bin` (the
  Debian and Ubuntu `llvm` package). cargo-xwin links `clang` as `clang-cl` and uses the toolchain's
  `llvm-tools` as `llvm-lib`.
- The gate tools are `cargo-nextest`, `cargo-llvm-cov`, `cargo-deny`, `typos-cli`, `cargo-xwin`,
  `shellcheck` and `cargo-about` (with `--features cli`). `.github/workflows/ci.yml` pins their versions;
  use the same or newer locally.
- **gitleaks** runs the `secrets` gate (see "Secret scanning" below). `ci/gitleaks.sha256` pins its
  version with a SHA-256 per platform, and the gate refuses any other. `ci/fetch-gitleaks.sh <dir on PATH>`
  downloads, verifies and installs it on Linux, macOS and Git Bash on Windows. It retries a failed download
  with a growing wait and reuses a verified archive from `GITLEAKS_CACHE_DIR`, which CI caches. gitleaks
  is a Go binary, not a Cargo or npm dependency, so `cargo deny` and the notices don't see it. It is
  MIT-licensed and only run, never shipped.
- **Node** 22 or newer (CI uses 24) is needed for one gate. `scripts/check.sh openapi` regenerates the API
  contract's TypeScript types with `openapi-typescript`, pinned in
  `crates/puddle-api/openapi/package-lock.json`, and compares them with the committed
  `ui/src/lib/api/schema.d.ts`. That is the one committed copy, because a second copy would give every pull
  request that adds a route two generated files to conflict in. Without Node the gate checks
  `openapi.json` only and says so; in CI (`CI` set) it fails instead. After changing a route or a wire
  type, run `cargo xtask openapi` and commit both files. Both files are generated and never merged by
  hand, so after a merge conflict in either, take the other side's version and run the command again.
- **Node 24** also runs the UI gates (`ui/`, section 13): `scripts/check.sh ui ui-licences ui-audit ui-e2e`.
  `ui/package.json` and `ui/package-lock.json` pin every npm package to an exact version. `ui-e2e` needs
  Playwright's browsers (`cd ui && npx playwright install --with-deps chromium webkit`); where WebKit can't
  start locally, it runs Chromium only and says so. The UI suite has no screenshot tests, because a pixel
  baseline depends on the machine's fonts and breaks whenever a screen gains a row. Instead the tests read
  computed styles and box sizes (padding, gaps, control heights, text sizes) and compare them with the
  design tokens, per density, in every browser project. The axe accessibility checks cover the rest.
- **WebKitGTK** (Linux only) is needed for `crates/puddle-app`: `sudo apt install libwebkit2gtk-4.1-dev`.
  The tray also needs `libayatana-appindicator3-1`, which it opens at run time, and its test needs `xvfb`:
  `sudo apt install libayatana-appindicator3-1 xvfb`. CI installs WebKitGTK and both tray packages in the
  same step; the tray test fails without either. Without WebKitGTK and outside CI, `scripts/check.sh`
  skips that one crate in its Linux gates (clippy, tests, docs, coverage) and says so; `clippy-windows`
  still checks it for the msvc target. Windows needs WebView2, which current Windows has.
- **Shared build cache** (optional, local only). With [mbx](https://mr-boxington.jdx.dev/) installed, run
  `mbx setup` once, or `mbx setup --local` to scope it to a mise project. Plain `cargo ...` then runs
  through mbx in every shell that has mise's command-wrappers directory or mbx's shim directory first on
  `PATH` (`mbx doctor` says which). Set `MBX_CACHE_DIR=<one shared dir>` so parallel worktrees share
  compiled output and one CPU and memory budget. Without the shim, `scripts/check.sh` still runs Cargo as
  `$CARGO` (default `cargo`), so `CARGO=mbx scripts/check.sh` works, and `mbx build|test|...` can replace
  `cargo ...`. Keep your own `CARGO_TARGET_DIR`; mbx leaves it alone. Cached files are read-only hard
  links, so delete the cache with `mbx gc` or after `chmod -R u+w`. Don't export `CARGO=mbx` in your
  shell, because mbx finds Cargo through `$CARGO` and would call itself. CI runs plain `cargo`.

  The `coverage` and `coverage-ratchet` gates always run plain `cargo`. They look it up past the shim's
  directories and ignore `$CARGO`, because a shared cache restores instrumented objects built in another
  checkout. From the second checkout on, mbx's report would count that checkout's files too and fail the
  ratchet. Only those gates need a plain target, about 27 GB per checkout; set `CARGO_TARGET_DIR` for it
  and delete it when done. Every other gate, and so `git push`, runs through mbx.

  If an mbx run already filled `<target>/llvm-cov-target`, its outputs are read-only hard links, and plain
  rustc stops with an error that the output file is not writable. The coverage gates unlink those files
  first (`coverage_unlock` in `scripts/check.sh`; the cache keeps its copy), and cargo rebuilds them.

## 3. Workflow for agents and humans

`develop` is the working branch. It takes changes only through pull requests merged by squash, so each
pull request is one commit on a linear history, with no merge commits, force-pushes or direct pushes.
`main` holds released versions only.

1. **Own worktree, own branch.** From the clone, run
   `git worktree add ../wt/<task> -b task/<task> origin/develop`. Use your own target dir
   (`CARGO_TARGET_DIR=<somewhere>/target/<task>`) so parallel builds don't block each other on the cargo
   lock. If the clone's identity isn't the project one, set it in the worktree (`git config user.name`,
   `user.email`).
2. **Enable the hooks** once per clone with `git config core.hooksPath .githooks`. pre-commit runs the fast
   gates, and pre-push runs the `pre-push` set, which is every gate but `ui-e2e`, `advisories` and
   `ui-audit` (see "Gate sets" below). Never skip them with `--no-verify`.
3. **Stay in your crate.** Touch other crates only where the task needs it. Parallel tasks collide in
   shared files (`Cargo.toml`, `Cargo.lock`, `puddle-types`, this file, CI), so keep changes to them small
   and land them early, in their own commit.
4. **Test first where it pays** (risk tests first). Write the test that pins the risky behaviour, see it
   fail, then make it pass.
5. **Open a pull request** to `develop`. Get `scripts/check.sh pre-push` green, run `git fetch origin` and
   `git merge origin/develop`, push your branch, open the pull request and turn on auto-merge with squash
   (`gh pr merge <n> --auto --squash`). It needs four checks: `linux (all gates)`,
   `windows-msvc (build, clippy, tests)`, `vm-linux (KVM, msb microVMs)` and
   `vm-windows (WHP, msb microVMs)`. It need not be up to date with `develop`, because the merge queue
   builds it on the tip of `develop` and squashes it once the checks pass. The squash commit takes the pull
   request's title and description, so write both as you would a commit message. Your branch's own history
   never lands, so merge `develop` into it instead of rebasing. Never force-push `develop` or `main`. If
   squash merging is ever off, the fallback is to merge the same pull request with rebase (`--rebase`),
   where each commit lands as it is.
6. **A red pull request** is fixed on its branch by whoever opened it. Fix a conflict with `develop` by
   merging `develop` into the branch and pushing. A red run on `develop` itself, such as two green pull
   requests that clash or a nightly, is fixed before anything else lands on top of it.
7. **Clean up.** Remove the worktree and its target dir when the task is done.

**Releases.** A release is a pull request from `develop` to `main`, which also runs the Windows job. The
owner merges it with a merge commit and tags `vX.Y.Z` on `main`.

## 4. Commits and pull requests

- **Conventional Commits.** Write `<type>(<scope>): <summary>` in the imperative, at most 72 characters.
  The types are `feat`, `fix`, `test`, `refactor`, `perf`, `docs`, `build` (Cargo, toolchain,
  dependencies), `ci` and `chore`. The scope is the crate without the `puddle-` prefix (`proxy`, `store`,
  `compute`, `api`, `agent`, `types`, `cli`, `e2e`), or `ws` for workspace-wide changes.
- The body says **why** and cites an ADR or spec section when one applies. It never refers to private
  planning notes, so it carries no task or decision IDs; the `commit-msg` hook rejects `T-NNN`/`D-NN`.
- A pull request holds one logical change, with its code and its tests. Every commit on `develop` is one
  squashed pull request that builds and passes the gates, so `git bisect` works.
- The author is the project identity (`Tijs van Kampen <puddle@tijsvankampen.be>`). An agent-written
  commit ends with a `Co-Authored-By:` trailer that names the model.
- No secrets, tokens, personal paths or client names go in code, tests, fixtures, logs or messages.
- Pull requests use the template in `.github/`. An external contributor's pull request also needs the CLA
  ([CONTRIBUTING.md](../CONTRIBUTING.md)).

## 5. Code

- **Lints.** `[workspace.lints]` in `Cargo.toml` turns on clippy `pedantic` plus a set of restriction
  lints (`unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `todo`, `print_stdout`, …), all denied
  in CI with `-D warnings`. To silence one, put `#[expect(lint, reason = "…")]` on the smallest item, or
  `cfg_attr(<cfg>, expect(..))` for a lint that fires under one cfg only. Never use `#[allow]` or
  `#![allow]`; the `ban-allow` gate fails both. Never silence a lint crate-wide without a written reason.
  `fuzz/` is its own workspace and carries a copy of this table, and `scripts/check.sh clippy` lints it
  too. Tests may unwrap, expect, panic and index (`clippy.toml`).
- **Unsafe.** Every crate root (`lib.rs`, `main.rs`, each `src/bin/*.rs` and `build.rs`) says
  `#![forbid(unsafe_code)]`, and the quality gate fails a root that does not. A crate that needs FFI on
  one platform, such as Windows pipe DACLs, says `#![cfg_attr(not(windows), forbid(unsafe_code))]`. A
  crate that needs it everywhere says `#![expect(unsafe_code, reason = "…")]`. Either way the crate keeps
  the workspace `deny` and puts each `unsafe` block in one small module behind
  `#[expect(unsafe_code, reason = "…")]`, with a `// SAFETY:` comment (`undocumented_unsafe_blocks` is on)
  and tests.
- **No panics in product code.** Return errors. Use `expect` only for true invariants, with
  `#[expect(clippy::expect_used, reason = "…")]` and a message that states the invariant.
- **Docs.** Every public item has a doc comment (`missing_docs`). A fallible public function has an
  `# Errors` section, and a panicking one a `# Panics` section. Doc examples are tests.
- **Async.** Use tokio. Never block in async code; use `spawn_blocking` for blocking I/O and SQLite. Every
  network wait has a timeout, and every spawned task has an owner that ends it on shutdown.
- **Platforms.** Host code builds and is tested on Linux and Windows. Platform code lives behind
  `#[cfg(windows)]` / `#[cfg(unix)]` in its own module with the same interface on both, so the logic above
  it is tested on both. Use `std::path`, never string-joined paths. Per-OS code is for real OS integration
  only. A workaround for a dependency's bug goes in our fork or an upstream draft, with a task to remove
  any stopgap. Prefer a maintained crate (licence- and `cargo deny`-clean, light tree) over our own per-OS
  code. Linux and macOS are separate cases, and `cfg(unix)` does not mean Linux.
- **Child processes.** Host code starts a program with `puddle_process::command(program)`, or with
  `tokio::process::Command::from(puddle_process::command(program))` for tokio, never with `Command::new`.
  The desktop app is a Windows GUI program without a console, so a console program it starts plainly opens
  a terminal window on the user's desktop. The helper sets `CREATE_NO_WINDOW` to prevent that. A caller
  that sets its own `creation_flags` must include `puddle_process::CREATION_FLAGS`. The `spawn` gate
  (`scripts/check-spawn.py`, in `fast`) fails any other process `Command::new` in the production code of
  the host crates. Tests, test harnesses, the guest agent and `xtask` are outside its scope. A site that
  must differ says why with `// spawn-ok: <reason>`.
- **Quality.** Every risky site says why, in place. The `quality` gate (`scripts/quality-gate.py`, in
  `pre-push` and in the Rust and light CI jobs) fails a site without its reason:

  - each `unsafe` block or impl carries `// SAFETY:`, and an `unsafe fn` a `# Safety` section;
  - each `#[allow]` and `#[expect]` carries a `reason = "…"`, and each `#[ignore]` a reason string;
  - each `unwrap` outside tests carries a comment, and each `let _ =` outside tests a comment on the line
    or within three lines above (`let _ = name;` is exempt);
  - each `expect` carries a message;
  - each fixed sleep in a test, outside a polling loop and a `start_paused` test, carries a comment saying
    whether it is an absence window, simulated latency or an ordering with no signal to wait on;
  - each `shellcheck disable` carries a `# why` (in `*.sh` and in workflow `run:` blocks), and each UI
    suppression a reason;
  - each `TODO`, `HACK` and `FIXME` names its owner (`TODO(name)`), an issue (`#123`) or a URL.

  There is no baseline and no count to hold, so adding a site with a good reason is fine. The gate is a
  scanner, not a parser. It checks that a reason is written, not that it is true, so review still reads
  the reason. `scripts/quality-gate.py --list` prints every site. A daily workflow (`quality.yml`,
  `ci/quality-issue.sh`) keeps one issue with the open code-scanning and Dependabot alerts, the sites
  missing a reason, and what changed since the day before.

- **Test shapes that raced before.** The `flake-*` kinds of `scripts/quality-gate.py` flag them, and
  `scripts/quality-gate.py --flakes` lists each rule with its count and the fix its error names:

  - a hand-rolled wait helper (the row says whether it lacks a name or a bound), or a wait loop, which is
    a `for`, `while` or `loop` that sleeps or yields between looks (`flake-w3`);
  - `file.lock()` in a test;
  - `try_recv()`;
  - a port picked and released (`flake-p1`). This also covers a dead address made by dropping a listener;
    `ReservedPort` holds one for the test instead;
  - a refused connect asserted after a server stopped (`flake-p3`); ask what the server answers with
    `http_status` instead;
  - a literal port bound or connected; bind port 0. The rule reads only addresses of this machine, a
    measured choice. Any 4 or 5 digit port near a socket call finds 5 lines in tests, all `.test` name
    authorities handed to a fake proxy or read from a captured list and none a socket, so a wider rule
    would need a `flake-ok:` per site and guard nothing;
  - a name built from the clock;
  - a wall-clock bar. A bar on a call's work goes on `cpu_time`'s result, in a variable named `*cpu*`
    bound from that call just above, which `flake-t1` accepts;
  - records matched by position;
  - a script written in-process and then made executable (`flake-e1`). A sibling test's fork copies the
    open descriptor and the exec fails with `Text file busy`; write it with
    `puddle_test_kit::write_executable`;
  - a child's piped stdin written with the result unwrapped (`flake-s1`). A child that exits before it
    reads closes the pipe, and the write fails with `BrokenPipe`; send it with
    `puddle_test_kit::feed_stdin`;
  - a reserved name (`.test`, `example.com`) in a test that reaches the real resolver;
  - a Unix path literal, or a path joined by hand with `format!`, in a test (`flake-f1`). It passes on
    Linux and fails on Windows; take a `tempfile` directory and `Path::join`;
  - an awaited page read asserted once. The scan reads a variable, and the ESLint selector reads
    `expect(await ...)`. A read kept as `(await loc.boundingBox())!` counts; a value derived from it does
    not.

  A site is accepted with `flake-ok: <why>` on its line or within three lines above, and in the UI also
  with `eslint-disable-next-line no-restricted-syntax -- <why>`. Each rule is one file,
  `scripts/flake-rules/<id>.rule`. A kind is counted, not failing, until its existing sites are fixed or
  reasoned. The rule's file then says `status: failing`, and an unreasoned site fails the `quality` gate
  like the others (`--flakes` shows which rules are failing). A new rule is a new file and a flip is one
  line in its own file, so branches that each add or flip a rule merge without a conflict
  (`scripts/flake-rules-test.sh` proves it).

  Two rules live in the linters. Clippy's `disallowed-methods` names `std::env::temp_dir` at workspace
  level `deny`. A site that must keep it says why in
  `#[expect(clippy::disallowed_methods, reason = ...)]`, and `scripts/flake-lints-test.sh` runs the rule
  at `warn`. An ESLint selector flags `expect(await ...)` in `ui/e2e` as an error, and
  `ui/scripts/expect-poll-codemod.ts` converts a site to `await expect.poll(() => ...)`. Each rule's
  self-test replays the original code of a flake it would have caught (`scripts/flake-fixtures/`).

  A wait in a test goes through `puddle-test-kit` as `eventually(what, within, probe)`. A wait that runs
  out panics with its `what`, at most 100 s in, before nextest ends the test. Read an event with
  `next_event_within` or `next_event_matching`, and show silence with `no_event_for`. A helper that only
  fills in a kit wait's probe is fine; a helper that waits by itself needs its reason.

- **Security-sensitive code** covers proxy decisions, credential injection, address classification, API
  auth, pipe and socket permissions, and anything that parses guest input. Treat all guest input as
  hostile, fail closed (deny on error), and add a hostile-guest test (§8) with the change.
- **Secrets** (credentials, API tokens) are wrapped in a type whose `Debug`/`Display` redact, such as
  `secrecy::SecretString`. They are never logged and never appear in errors or test snapshots.
- **Secret scanning.** `scripts/check.sh secrets` (pre-push and CI) runs gitleaks with the default rules
  plus `.gitleaks.toml`. What it scans depends on where it runs:

  - In CI it scans every commit `HEAD` can reach and no other branch. A pull request's `HEAD` there is its
    merge with the base, so that is the base's history plus every commit of the pull request. A finding
    on one pull request's branch fails that pull request only, never the others whose clones fetched it.
  - Locally and in the pre-push hook it scans the commits `HEAD` has that its base (`DIFF_BASE`, else
    `origin/develop`) lacks, so a dirty commit on another local branch never fails your push. With no
    base ref it scans all of `HEAD`'s history.
  - `PUDDLE_SECRETS_SCOPE=history` runs the CI scan locally, and `PUDDLE_SECRETS_SCOPE=all` audits every
    ref the clone has.

  Like every gate in the hook, it looks at the checked-out `HEAD`. A push of another branch from a clean
  `HEAD` is not scanned, and a secret already in the base is left for the CI scan to catch.

  Test credentials are made-up values, kept recognisable (`CANARY-<word>`, `user:puddle`), and need no
  special treatment unless a scanner flags them. A flagged fake gets an allowlist entry that fits its exact
  path and value, with the reason in the entry; the fixture itself stays as it is. A canary token and its
  allowlist entry land in one commit. The CI scan reads the whole history, so a commit that has the token
  without the entry fails on its own (bisect, cherry-picks, a branch cut before the entry).

  The gate's self-test (`scripts/check-secrets.sh --self-test`) proves each case above. A real-shaped
  token fails and a listed fake passes. A dirty side branch fails `all` and passes `head` and `history`,
  and another pull request's branch with a finding does not fail this one. A commit with only the canary
  fails, and one with both the canary and its entry passes. External scanners such as GitGuardian on the public repository may flag fakes the gate
  doesn't; dismiss those as false positives and leave the test as it is. A real secret that reached a
  commit is rotated first, then removed.

## 6. Error handling

- **Libraries.** Use typed errors with `thiserror`, one error enum per module or concern. Variants say what
  failed and carry the context needed to act (`path`, `workspace`, `host`). Errors that cross crates live
  in `puddle-types` or are converted at the boundary.
- **Binaries.** `puddle` maps errors to a user message and an exit code at the top. It may use `anyhow`
  only in `main`-level glue, never in the libraries; `deny.toml` bans it, with a list of the crates that
  may depend on it.
- Don't stringly-type errors. The `ban-result-string` gate fails a `Result<_, String>` in production code,
  and no comment excuses one; write a thiserror enum, or a boxed `dyn Error` for a closure the caller
  supplies. Don't discard errors; a `let _ =` on a `Result` needs a comment. Don't log *and* return the
  same error; the handler that consumes it logs it.
- Error messages are lower-case, have no trailing period, and never contain secret values. The quality
  gate fails a `#[error("...")]` that starts with a capital or ends with a period (`ban-error-capital`,
  `ban-error-period`), and a `#[serde(untagged)]` (`ban-untagged`, ADR 0002).

## 7. Logging

- Use `tracing` everywhere, and set up `tracing-subscriber` only in binaries. `println!` is linted outside
  CLI output.
- Log structured fields, not formatted strings: `info!(workspace = %id, host, "request approved")`. Open a
  span per workspace and per proxied connection, so a log line traces back to its request.
- Levels: `error` means Puddle can't do what the user asked, `warn` means degraded or retried, `info` is
  lifecycle and decisions (one line per approve or deny), `debug` is per-request detail, and `trace` is
  bytes and protocol frames, never on by default.
- `PUDDLE_LOG` sets the level of Puddle's crates for `puddle serve` and the desktop app, and
  `PUDDLE_AGENT_LOG` does so for the guest agent. Dependencies stay at `info` unless named
  (`trace,hyper=debug`), because a dependency's trace output doesn't follow the "Never log" rule below.
  Build a filter only through `puddle-log`. The desktop app also reads `RUST_LOG` when `PUDDLE_LOG` is not
  set. The setting `ui.log_level` (Settings, This computer) changes the level of a running program unless
  one of these variables pinned it. `puddle logs bundle` and the app's "Export log bundle" collect the log
  file with secrets cut out (`puddle_log::redact`). [logging.md](logging.md) describes the levels and the
  log bundle.
- Put a `debug!` at each decision, and before and after each step that talks to the outside, so a failure
  leaves a trace. Log which identity or source was used, never its value.
- **Never log** header values, credentials, tokens, cookies, request bodies, or full URLs with query
  strings. Hostnames and ports are fine. Tests assert this (§8, redaction).
- The **audit log** (store) is a product feature with its own schema and tests, not a `tracing` target.

## 8. Testing

### Tiers

| Tier | What | Where it lives | Runs |
|---|---|---|---|
| L0 static | fmt, clippy (Linux and msvc), deny (bans, licences, sources), advisories (RustSec, and npm as `ui-audit`; neither on pull requests to `develop`), typos, SPDX, shellcheck, secrets (gitleaks), standalone (no planning-note references, "Puddle" capitalised in prose), git-pins (no dependency pinned by a branch, no CI download without a retry), mutants-exclusions (no stale mutation exclusion), silent skips, rustdoc, API contract | `scripts/check.sh` | every push, every PR |
| L1 unit | one module's logic: parsers, rules, state machines, address classifier, path handling | a sibling `<module>/tests.rs`, declared `#[cfg(test)] mod tests;` (see the placement rule below) | every push (Linux); Windows: every PR that changes Rust, the merge queue, nightly, PRs to `main` |
| L2 integration, no VM | a real proxy and a real agent over a Unix socket / named pipe, fake guest client, fake upstreams; API over loopback; the hostile-guest **tier P** | `crates/<crate>/tests/*.rs`; cross-crate ones in `crates/puddle-e2e/tests/` | every push |
| L3 Linux KVM e2e (**K**) | a real msb microVM; the product's behaviours; hostile-guest **tier V** | `crates/puddle-vm-tests/tests/`, functions or files named `vm_*` | `vm-linux.yml`: every pull request to `develop`, by hand on any branch, nightly on `develop` |
| L4 Windows e2e (**W**) | the L3 scenarios on WHP plus Windows-only paths; hostile-guest **tier W** | same crate, same names | `vm-windows.yml` on the hosted `windows-2025` runner: every pull request to `develop`, by hand on any branch, nightly on `develop` |
| L4 real machine (**R**) | what hosted runners can't show: real client OS, mains power, sleep/resume, Defender, corporate network | same crate, named `vm_machine_*` | `ci/windows-e2e.ps1` on a real Windows machine, posts the `puddle/windows-e2e` status; before a release |
| L5 manual | VS Code attach, sleep/resume, network drop | release checklist | each release candidate |

### CI-only checks

Three checks run in CI only, on purpose, with no `scripts/check.sh` gate and no local run:
`terminal-keys-webkit.mjs` and `origins-webkit.mjs` (WebKitGTK driven by WebKitWebDriver under Xvfb), and
the secret-store contract test on a real keyring
(`ci/with-keyring.sh cargo test -p puddle-secrets --test store_contract`). Each needs system packages
(`webkit2gtk-driver`, a Secret Service daemon) that a developer machine and the host lane don't have, and
the CI job installs them per run. The pull request's required checks verify a change to the code behind
them; nothing verifies it before the push.

### Silent reverts

`scripts/check.sh silent-revert` (CI, pull requests only) fails a pull request that puts back the old text
of a commit already on develop without saying so. A rebuilt branch or a conflict resolved to the old side
did this once, and the installed-app walk stayed red for five days. A deliberate revert names the commit in
the pull request (`Reverts #<number>` or the commit's 8-character SHA). The gate skips a
`package-lock.json` or `Cargo.lock` change that touches only version, resolved, integrity and checksum
lines, because that is a dependency bump.

### Rules

- **New behaviour is tested at the lowest tier that can catch its bug, plus the tier that proves it
  works end to end.** A bug fix starts with a test that reproduces it.
- **Unit tests live in a sibling file, never inline.** A module `foo.rs` keeps its unit tests in
  `foo/tests.rs`, declared `#[cfg(test)] mod tests;`. A `lib.rs`, `main.rs` or `mod.rs` takes `tests.rs`
  beside it. Don't use `#[path]`; the sibling still sees the module's private items. A test helper module
  gets its own sibling the same way (`foo/<helper>.rs`). `scripts/check.sh quality` fails an inline
  `#[cfg(test)] mod name { }` block of any size and names the sibling form. Coverage tools skip `tests.rs`
  files, so their lines are not in the coverage totals.
- **Hostile-guest cases.** Every case in the hostile-guest suite is a named test (`hostile_<id>_…`) that
  asserts on the audit log, the API and the fake upstream's record. Write the tier P version with the
  feature. The V and W versions follow as VM tests on the `puddle-vm-tests` harness, named
  `vm_hostile_<id>_…` so the VM profile picks them up.
- **Property tests** (`proptest`) cover every parser and classifier that sees guest or network input.
  Fuzz targets cover the same once `cargo-fuzz` is set up.
- **Deterministic.** Don't `sleep` to wait for something; wait on the event, with a timeout. Gated tests
  use no real internet, only local fixtures with fixed responses. Bind port 0. Use temp dirs per test, a
  per-test `MSB_HOME` and unique sandbox and pipe names. Don't depend on test order.
- **VM tests** are named `vm_*` (function or test file). The default and `ci` nextest profiles leave them
  out, so the gates never need KVM. `cargo nextest run -p puddle-vm-tests --profile vm` runs only them, one
  at a time, never retried (`.config/nextest.toml`). They need `PUDDLE_VM_RUNTIME_DIR` (msb and libkrunfw,
  from `ci/fetch-msb.sh`) and take `PUDDLE_VM_PREFIX` and `PUDDLE_VM_ROOT`. Every sandbox name and the
  private msb home carry the prefix, so up to three runs share a host. Real-machine tests are named
  `vm_machine_*`.

  - A test that drives the pinned desktop VS Code on Remote-SSH (`VsCodeWindow` in `puddle-vm-tests`,
    Windows only, fetched by `ci/fetch-vscode.sh`, `PUDDLE_VSCODE_DIR`) is named `vm_vscode_*`. It is in no
    partition (`ci/vm-filter.sh`), and one nightly job of `vm-windows.yml` runs it.
  - A test that needs the runner's desktop for the real Edge and Firefox and the Windows trust
    confirmation, against a workspace (`vm_devcert_browsers.rs`), is named `vm_nightly_*` and runs in that
    same job.
  - A test that drives a browser client (`BrowserClient` and `Node` in `puddle-vm-tests`, which run
    headless Chromium and node on the test host, beside the VM) is named `vm_browser_*`. It runs on Linux
    only and needs `PUDDLE_VM_BROWSER_MODULES` (`ui/node_modules` after `npm ci --ignore-scripts`; Chromium
    from `npx playwright install chromium`). The driver and the browser build are the UI lockfile's
    Playwright, so there is no second pin and no second download. `vm-linux` restores the UI jobs'
    `ms-playwright` cache entry and installs the browser only on a partition that has a `vm_browser_*`
    test. A page's budget is a limit on a hang, never a bar on speed.

- **Redaction.** A test that handles a credential uses a canary value and asserts it never appears in
  logs, errors, audit entries or the guest's view.
- **Run tests with `cargo nextest run`, not `cargo test`.** The gates run nextest, one process per test.
  Plain `cargo test` runs a crate's tests in one shared process, and some suites (for example
  `cargo test -p puddle-agent`) flake there under load in a way nextest's process per test doesn't show.
  Reproduce and check a failure with `cargo nextest run -p <crate>`. Doctests are the one thing nextest
  doesn't run (`cargo test --doc`).
- **Flaky tests.** nextest never retries (`retries = 0`). Only the Windows nightly retries once, so one run
  names every flake, and a test that passes only on the retry fails that run. A test that fails without a
  code change is fixed or quarantined within a day. A quarantined test still runs but doesn't gate, has a
  linked issue, and stays quarantined for at most 14 days. Proxy, transparency and security tests can't be
  quarantined, because a flaky one is the bug.

  Two nightly workflows (rows in the section 10 table) find load-only failures a day after merge. `stress`
  (`ci/stress.sh`) runs the fast suites repeatedly on a starved machine; add each fixed flake to
  `ci/known-flakes.tsv`, so the yield report can tell a rediscovery from a new one. `fake-host-starved`
  (`ci/fake-host-starved.sh`) runs the `fake_host` binary as one process, 20 times on 2 CPUs beside busy
  loops, to catch a race between test threads of one process (a lock held by a forked copy of its
  descriptor), which nextest's process per test hides.

- **Skipped tests.** A test that returns early because something is missing passes without testing
  anything; the old second-user test did so on every run, unseen. A missing prerequisite takes one of
  three forms, and `scripts/check.sh silent-skips` fails any other:

  - For a tool or service a CI job provides, the test checks `PUDDLE_REQUIRE_<WHAT>`. It panics when the
    variable is set and the prerequisite is missing, and skips with a message when the variable is not
    set (a developer's machine). The workflow job that provides the prerequisite sets the variable, and
    the gate fails a variable no workflow sets.
  - For a platform fact, use `#[cfg(...)]` on the test, or Playwright's `test.skip(condition, "reason")`.
  - For something that is not a skip (a test that plays a role for another test, a hand-run measurement),
    put a `skip-ok: <reason>` comment on or above the line. `#[ignore = "reason"]` always carries its
    reason.

  The gate's header lists what it can't see: a skip deeper than 30 lines into a test, a helper that
  returns `None` without printing, and a flag set in a job that doesn't run the test. Review still asks
  whether CI runs the test behind a new skip.

- **Tests and DNS.** No test waits on a real resolver. On 2026-11-14 a dead LAN resolver on a build host
  turned tests red in many pull requests. The coverage gate runs the whole suite through
  `scripts/dead-resolver.sh`, a private mount namespace whose only nameserver logs each query and never
  answers; the gate fails and lists the names asked. Fix a failure by injecting the lookup
  (`HostOptions::host_lookup`, `front_resolver`, `puddle_api::NoNames`,
  `puddle_proxy::testing::StaticResolver`) or by using a name that needs no query (`localhost`, a name with
  a space, an IP literal).

  A built binary that a test runs resolves names itself. `puddle-agent connect` has a `test-lookup`
  feature that reads `PUDDLE_AGENT_TEST_LOOKUP`. Only the crate's dev-dependency on itself turns it on, so
  a release build lacks it (`scripts/check-test-hooks.sh` proves this with `cargo tree`). A test that
  starts a real doctor sets `az_search_path` (`SystemProbe::with_az_search_path`); otherwise the doctor
  runs the machine's `az`, which waits on the network. The same script fails a test file that builds
  `HostOptions::default()` or a `SystemProbe` without it, unless the site says `az-ok: <why>`.

  Reproduce a lane failure locally with `scripts/dead-resolver.sh cargo nextest run -p <crate>`. It needs
  passwordless sudo and `setpriv`; without them, outside CI, the script says so and runs the command as it
  is.

- Test names say the behaviour: `denied_request_is_held_until_approved`, not `test_pending_2`.
- Temp files go through `$TMPDIR`, never a hardcoded `/tmp`. When the target dir is outside the
  repository, `scripts/check.sh` points `$TMPDIR` at a directory under the target dir for the run and
  removes it afterwards (`CHECK_TMPDIR=DIR` picks another base), so a gate run can't fill a small shared
  `/tmp`. Put big fixtures in `tempfile` or `mktemp`, which read `$TMPDIR`.

## 9. Coverage

- `cargo llvm-cov nextest` measures Rust coverage over the whole workspace on Linux in every CI run, and
  vitest's v8 coverage (`npm test`) measures the UI.
- **The totals count only code compiled into what Puddle ships.** Every test runs, but the Rust totals
  (the floors, the ratchet, the CI job summary) leave out the files of the crates no shipped binary
  depends on (`cargo llvm-cov report --ignore-filename-regex`). `scripts/coverage-crates.txt` names the
  shipped binaries (`ship`) and the workspace crates that are not part of one (`test-only`: test harnesses
  and build tooling). `scripts/coverage-crates.py` takes the dependency closure of the shipped binaries
  from `cargo metadata` (normal and build dependencies, all features). It fails the `coverage` gate when a
  workspace crate is neither in the closure nor listed `test-only`, or when a `test-only` crate is in it. A
  new crate needs no entry while a shipped binary depends on it; a new harness crate gets a `test-only`
  line. The lcov report stays whole, so the diff gate and the 100 % crates still see every file.
- **Gate: lines at least 92 %, regions at least 90 %** (workspace totals; the floors live in
  `scripts/check.sh`), plus a **ratchet**. Coverage may not fall more than 0.05 points below
  `scripts/coverage-baseline.json`, the best value reached so far, rounded down to 0.1. The floors and the
  baseline only go up. Lowering either needs the owner's OK. A change that lowers the committed baseline
  fails the gate unless one of its commits carries the trailer `Owner-OK: coverage-baseline`, which the
  environment can't grant.
- **One unreadable profile file does not fail the gate.** A process stopped while it writes its `.profraw`
  file at exit leaves a short file, which fails the whole `llvm-profdata merge` although every test
  passed. A tolerant merge flag (`LLVM_PROFDATA_FLAGS=--failure-mode=all`) would have to be set for every
  `cargo llvm-cov report` call, because each one merges all the files again. So the `coverage` gate runs
  the tests through `scripts/coverage-run.sh`, then `cargo llvm-cov report`. The script checks every
  profile file with `llvm-profdata show` first, sets an unreadable one aside as `<file>.dropped`, and
  prints a `warning: <file>: <reason>; coverage profile dropped, ...` line per skipped file (a GitHub
  annotation in CI). With no readable file the report fails. The source tests' fake `gh`/`git` binary
  (`puddle-fake-tool`) ends with `_exit` and writes no profile file, because the tests kill it on a
  timeout and a kill during the exit-time write is what cuts a file. The ratchet and diff coverage fail
  when a material share of the counters went missing, but not for a loss under the 0.05-point wobble
  below, so read the warning.
- **The ratchet allows 0.05 points of wobble; the floors allow none.** Runs of the same code differ by a
  few hundredths, and a rerun that failed on that would cost a full check. Each total (lines, regions)
  passes while its printed value (two decimals) is at most 0.05 below the baseline, and the gate logs one
  line per total with how far below it measured and the allowed wobble. The allowance never moves the
  baseline, so repeated wobble can't wear it down. The diff gate (below) holds the lines a change adds. The
  owner accepted this allowance on 2026-10-08.
- **Raising the baseline is nightly, in its own pull request.** A pull request does not raise the
  baseline. A local `scripts/check.sh coverage` leaves the file alone in CI and rewrites it only on your
  machine; don't commit that, because a local run measures more than CI and would fail the ratchet there.
  The `coverage-baseline` workflow reads the coverage the CI gates measured on develop's tip (Rust and UI).
  When either is above its baseline (`scripts/coverage-baseline.json`, `ui/coverage-baseline.json`), it
  opens or updates one pull request, `build: raise the coverage baseline`, which goes through the merge
  queue like any other (`ci/raise-coverage-baseline.sh`, self-test `ci/raise-coverage-baseline-test.sh`),
  so two pull requests never conflict on the file. The ratchet reads two totals, so a drop in one crate
  hidden by a gain elsewhere passes it; the diff gate catches that.
- **Diff coverage: every line a change adds or changes must be executed by a test.** The `coverage` gate
  checks Rust lines against the llvm-cov lcov report, and the `ui` gate checks TypeScript and Svelte lines
  against vitest's lcov report. `scripts/check.sh diff-coverage` re-runs both on existing reports. The
  change is the working tree against a base commit: locally the merge base with `origin/develop`, in CI
  the PR's base or the push's previous head (`DIFF_BASE`). The tool is `ui/scripts/diff-coverage.ts`, our
  own code with no dependency and tests beside it.

  **A moved line is not a changed line.** The gate doesn't judge a run of added lines that the same diff
  removes elsewhere (same trimmed text and order, 20 letters and digits or more, each removed line used
  once), so a file split needs no exclusion entries. A line edited in the move is still a change. The gate
  has no coverage report of the base, so a moved line that a test covered before and no longer does shows
  only in the workspace ratchet.

  Two rules keep the gate honest about what a test run can show. The argument lines of a multi-line
  `tracing` macro call (`info!(`, `tracing::warn!(` ...; every line after the opener) are not judged: llvm-cov reads
  them as unrun even when the log shows the event; the opener is still judged. And an added test in a
  `src/` module whose path has a `vm_` segment fails the gate, because the default and `ci` nextest
  profiles skip it (it never runs and covers nothing); name the test `vm_*` if it is a VM test, else move it.

  A line that legitimately can't run in CI goes in its own crate's file under
  `scripts/diff-coverage-exclusions/` (`<crate>.txt`, `ui.txt` for the SPA). The gate refuses an entry
  whose path glob is outside its file's crate. One file per crate keeps two pull requests that touch
  different crates from conflicting in the same file. An entry reads
  `path glob | whole line, or * | [xN |] reason`, with one reason per entry, reviewed like code:

  - The text is the whole line, compared trimmed, never a part of one. Text under 20 characters is
    refused; pin a bare `)?;` or `}` to its statement by writing the line above first, joined with `\n`. A
    backslash escapes the next character (`\|` for a bar of the code, `\\` for a backslash).
  - The file may hold at most N matches of the text (`xN`, default 1), so a copy added later is no longer
    excused.
  - `*` excuses a whole file and is for code another OS or a VM runs.
  - Keep the entries sorted by path glob, then by the whole line; the gate fails an unsorted file and
    names the line. Put a new entry at its sorted place, not at the end, so two pull requests that add
    entries for different files merge without a conflict. The same holds for
    `scripts/full-coverage-exclusions.txt`.

  An entry fails the gate on every run, whatever the diff touches, when no file under its glob holds its
  text any more. The error names the exclusion file and line; delete the entry. An entry also fails when
  its glob names more than one file of the run's language (an entry is one reason for one file), or when
  no report of the run lists the one file it names. A line outside the report is never measured, so it
  can't fail and the entry excuses nothing; a test file such as `tests.rs` is not in the report. The fast
  gate's report holds some crates only (`--partial`), so there the second check is a note.

  An entry whose every line a test now runs (judged where the run measured the file) fails only when
  `--lcov` lists the reports of two or more runs (comma-separated) and every one of them ran every line; a
  report that misses one line keeps the entry, in any order. With one report the gate only prints a note,
  because a racy line (a `select!` arm, a timing path) reads covered in one run and not the next. The CI gate has one report, so it fails on text
  only. To find rotted excuses, run the gate by hand on the lcov artifacts of several recent runs (`ci`
  uploads `target/lcov.info` as `linux-test-results`, kept 14 days).

  The gate can't see lines with no coverage data (comments, declarations, code compiled out of the Linux
  run such as `cfg(windows)` lines), files absent from the report (listed as "not measured", never
  failed), branch or region detail inside a covered line, or whether a covered line is asserted. A pass
  means "a test ran it".

- **Diff coverage before the slow gates (pre-push).** `scripts/check.sh diff-coverage-fast` runs, with
  coverage, the tests of only the crates whose `.rs` files the change touches
  (`scripts/diff-coverage-crates.sh` names them), then the same diff-coverage tool on that report. An added
  line that no test runs fails in about half a minute (3 crates, warm build) to a few minutes, not after
  the whole `pre-push` set.

  It builds in the `coverage` gate's instrumented directory (`<target>/llvm-cov-target`), so third-party
  crates compile once, not once per gate (about 4.4 GB less disk on a warm lane). It selects the whole
  workspace like the `coverage` gate and narrows only the tests that run, with a nextest filterset on the
  touched crates, because a `-p` selection resolves other features for some third-party crates, so their
  builds would hash differently and be built twice. A report reads every test executable and profile file
  in the directory, and those an earlier run left bring old line numbers or counts, so the gate removes
  both before it runs and again when it ends; the libraries stay built. Its report is
  `<target>/diff-coverage-fast.lcov`.

  A change to `Cargo.toml`, `Cargo.lock` or `.cargo/` names no crate. A `.rs` file outside `crates/` skips
  the gate; the full gate measures it. A line that only another crate's tests run is reported as uncovered
  here and cleared by the full `coverage` gate; cover it from its own crate, or list it in
  `scripts/diff-coverage-exclusions/`. The gate never touches the `coverage` gate's `lcov.info`, and `all`
  (CI) doesn't run it.

- **Pure-logic crates stay at 100 % of their lines** (gate `coverage`, tool `ui/scripts/full-coverage.ts`).
  The crates listed in `scripts/full-coverage-crates.txt` are pure logic, with no operating-system, network
  or VM code. Each one fails the run on the first executable line under `src/` that no test of the
  workspace run executes, whatever the workspace total says. A crate joins the list once it measures 100 %
  and never leaves it. A line no test can reach, such as a fallback arm of an enum another crate marked
  non-exhaustive, goes in `scripts/full-coverage-exclusions.txt`, in the same format as the diff
  exclusions. Removing the arm is better, and an entry that matches nothing fails the gate. The gate
  counts lines only, because llvm-cov counts each `?` and each match arm as a region, and a region target
  would reward tests of the compiler's expansion. It can't see a line that ran without being asserted, or
  OS, network and VM code, which has its own tier.

  Property tests run from a fixed seed under coverage (`scripts/coverage-run.sh` sets
  `PROPTEST_RNG_SEED`), while ordinary test runs stay random and keep exploring. The executed lines are
  then the same on every run; otherwise a line that only a random case reaches would fail a pull request by
  chance. `scripts/check.sh coverage-determinism` (slow, in no gate set) runs the listed crates twice and
  fails on any line one run executed and the other did not. Run it after touching `coverage-run.sh`, a
  property test or a listed crate's tests.

- **The UI has the same ratchet.** `ui/coverage-baseline.json` holds the best lines, branches, functions
  and statements percentages, rounded down to 0.1. `ui/vite.config.ts` uses them as vitest's thresholds,
  so `npm test` fails under any of them, and `src/lib/**` must keep 100 % of its lines, functions and
  statements. `ui/scripts/ui-coverage-ratchet.ts` (gate `ui`) fails a lowered baseline without the
  `Owner-OK: coverage-baseline` trailer. Locally it raises the baseline when a run measures higher; don't
  commit that. CI only compares, and the nightly `coverage-baseline` workflow raises it in the same pull
  request as the Rust one, from the `ui` job's `coverage-summary.json`. There is no wobble allowance,
  because v8's counts are the same on every machine for the same code. The build tooling in `ui/scripts/`
  is in the report. Only the three files that start a dev server, a fixture binary or a browser
  (`dev-fixture.ts`, `fixture-binary.ts`, `webkit-probe.ts`) are excluded, in `ui/vite.config.ts`.
- **Expectation above the gate.** Security-sensitive modules (§5) aim for at least 95 % lines, and every
  branch of a decision (allow, deny, pending, each toggle) has a test. A change that lowers a crate's
  coverage says why in the commit.
- Code that can't run in CI (Windows-only code on Linux, VM paths) is covered by its own tier (Windows
  job, L3/L4), not excluded from the report. The totals exclude only the test-only crates above, never a
  single file, so a shipped crate's unreachable file is covered by its tier or listed in
  `scripts/diff-coverage-exclusions/`.

### Mutation testing

Line coverage says a test ran a line; a mutation run says a test would notice if the line were wrong.
`cargo-mutants` makes one small change at a time to product code (a `<` turned into `<=`, a function body
replaced by its default, a `&&` turned into `||`) and runs the crate's tests. A mutant the tests still pass
is **missed**, and a missed mutant is a missing test.

- **Which code.** Mutation runs cover the crates in `scripts/mutants-crates.txt`, the core logic whose
  wrong answer is a security or data bug (types, rules engine and store model, network policy, proxy,
  credential injection). A `crate` line lists the whole crate. `crate src/file.rs` lines list single
  files, one per line, with paths under the crate's directory, so a big crate joins file by file as each
  file's sweep has no missed mutant. A crate's lines all use one form. A crate too big for one job's time
  limit lists `crate shards=N` instead. The nightly then runs it as N jobs, one `cargo mutants --shard K/N`
  each, with the mutant list dealt out round-robin so the shards are equal in size, and the workflow is red
  when any shard has a missed mutant or a timeout. A crate or file joins the list when its sweep has no
  missed mutant, so the list only grows. The UI's `lib/**` joins through StrykerJS in the same way.
- **Per change.** `scripts/check.sh mutants` (in CI the `mutants` workflow, on pull requests) mutates only
  the lines the change adds or changes in the listed crates (`cargo mutants --in-diff`), so its cost
  follows the size of the change. Any missed mutant or timeout fails it. A line that only moved, as in a
  file split, is not a change. The script drops added lines that the same diff removes elsewhere (runs of
  at least 20 letters and digits, as git's `--color-moved`), so a split with no logic change has no
  mutants.
- **Nightly.** The `mutants` workflow sweeps every mutant of every listed crate, with one job per whole
  crate, per listed file or per shard of a crate that lists `shards=N`. A failure uploads `mutants.out/`,
  the missed list with the diff of each. `scripts/mutants.sh sweep --crate <name>` does the same by hand
  (`--file src/x.rs` for one file), and is also how a crate or file is triaged before it joins the list. A
  listed file's per-change run looks at changes in the listed files only.
- **A missed mutant is fixed with a test.** Read the mutant's diff (`mutants.out/diff/`), write the test
  that fails on it, and run the change again. Never mark the code as skipped.

  The one exception is an **equivalent mutant**, one no test can tell from the original because the result
  is the same for every input or only timing changes. Equivalent mutants go in `.cargo/mutants.toml` as an
  `exclude_re` entry with a comment that says why the mutant is equivalent, and are reviewed like a lint
  suppression. A mutant that only a test of a logging line or a timing could catch is not equivalent;
  assert the line or the timing.

  An entry names the function and the mutation text, never a line number. The `mutants-exclusions` gate
  fails an entry that names a literal line, because an edit above it would fail an unrelated change. It
  also fails an entry that matches no mutant, and one that matches mutants in more than one file; name the
  file in the entry, one entry per file. When two mutants read alike (the Windows and the Unix body of one
  function), give each body its own function name.

- **Test selection and the cache.** Mutants run through nextest's `mutants` profile, which runs the
  default profile's tests (so no VM tests) with four threads and a 1 GiB heap limit per test process. A
  mutant can make a loop allocate without end, and the limit fails that test instead of the machine. Each
  mutant runs in its own copy of the tree, `MUTANTS_JOBS` at a time.

  The nightly sweep skips a crate whose inputs hash like the last passing run's. The inputs are the
  committed trees of the crate and of every workspace crate it depends on (normal, build and dev),
  `Cargo.lock`, the toolchain pin, the mutants and nextest settings, `scripts/mutants.sh` and the
  cargo-mutants version (`scripts/mutants.sh --key <crate> [<file>]`; a file's key holds only that file's
  name). Only a passing run is recorded, so the cache can't hide a missed mutant, and any change under a
  dependency re-runs everything above it. On Sundays the nightly ignores the cache, runs everything, and
  says `MISMATCH` when a crate that has a cache entry fails.

- **No shared target directory.** `scripts/mutants.sh` unsets `CARGO_TARGET_DIR`. cargo-mutants tests
  several mutants at once, each in its own copy of the tree, and cargo names a workspace member's artifacts
  from its path inside the workspace, so copies that share a target directory overwrite each other's
  builds. Measured on `puddle-netpolicy`, the same tree gave a different set of survivors on each of three
  runs (and 16 instead of 29 unviable mutants) until each copy built into its own directory.
- **What it can't see.** A mutant in code no test reaches is missed, which is the point. Code that only a
  VM test or the Windows job reaches is judged by the Linux tests only, so a crate with such paths lists
  them as missed until a unit test covers them. Product code compiled only for tests (`testing.rs`,
  `tests/`) is not mutated. The run tells nothing about code outside the listed crates.

## 10. CI

**Gate sets.** `scripts/check.sh` runs named sets of gates, and `scripts/check.sh --list <set>` prints one
without running it.

| Set | Gates | Runs |
|---|---|---|
| `fast` | the gates `scripts/check.sh --list fast` prints (`fast_gates` in the script) | pre-commit hook |
| `pre-push` | `fast`, then `diff-coverage-fast`, then every other gate of `all` except `ui-e2e`, `advisories` and `ui-audit` | pre-push hook |
| `all` (the default) | every gate, `ui-e2e`, `advisories` and `ui-audit` included | `ci.yml` (every push and PR, except `advisories` and `ui-audit`, see below), by hand |

**Hook environment.** Git exports `GIT_DIR`, `GIT_INDEX_FILE` and `GIT_WORK_TREE` to every hook. Both
hooks clear them (`git rev-parse --local-env-vars`) before the gates start. Under a leaked `GIT_DIR`, a
`git init` in a temporary directory acts on the hook's repository, and from a linked worktree it sets the
shared `core.bare` to true. A test that runs git clears them again for its own calls. A shell test sources
`scripts/git-clean-env.sh`, and a Rust test removes them from its `Command` (`clean_git` in `puddle-e2e`).
`scripts/check-test-git-env.sh` (the `hooks` gate) fails a test file that runs git without doing so.

**Concurrent gates.** Within a set, `fast` runs first, one gate at a time, followed in `pre-push` by
`diff-coverage-fast`, and a failure stops the run. The rest runs as up to three streams at once
(`scripts/gate-sched.sh`): the Rust gates, the UI chain and the read-only scans. The list below has one
gate per line, and `gate_stream` in `scripts/gate-sched.sh` holds the same assignment:

- Rust: `layering`
- Rust: `git-env`
- Rust: `clippy`
- Rust: `clippy-windows`
- Rust: `dormant`
- Rust: `openapi`
- Rust: `rustdoc`
- Rust: `doc`
- Rust: `coverage`
- UI chain: `ui`
- UI chain: `ui-licences`
- UI chain: `ui-audit`
- UI chain: `ui-e2e`
- Scan: `quality`
- Scan: `secrets`
- Scan: `deny`
- Scan: `advisories`
- Scan: `notices`

`coverage` waits for `ui`, which builds the UI it tests against. When a gate finishes, its kept output is
printed whole under its `==> <gate>` line, followed by `-- <gate>: ok, N s`. A failed gate stops its own
stream only. The other streams finish, and the run exits with the status of the first failed gate in set
order, whose log is printed last. `PUDDLE_CHECK_SERIAL=1` runs the gates one by one and prints live, as a
set that fits one stream does anyway. The streams share one Cargo target directory, so two Cargo builds
queue on its lock. The gain is the UI chain and the scans running beside the Rust gates, not parallel
compilation.

`notices` is skipped when Cargo.lock, every Cargo.toml, `about.toml`, `ui/package-lock.json`, the xtask
sources and the cargo-about version are byte for byte those of the last passing run (stamp in the target
directory; `CHECK_NO_SKIP=1` runs it anyway).

A test target must not be named like a dependency (`scripts/target-names-test.sh`). `cargo llvm-cov`
clears old build output by target name, so a test called `http` made every coverage run rebuild the `http`
crate and everything that depends on it. No tracked directory may be named `target`
(`scripts/no-target-dirs-test.sh`, the `hooks` gate). Tools that clean, copy or ignore Cargo's output
folder by name also take a source module of that name, and two `target/tests.rs` files vanished from a
dozen task worktrees that way. Name the module for what it holds (`request_target`).

`ui-e2e` is the slowest gate (two browsers against the built UI) and the one that flakes most on a loaded
machine, so the `pre-push` set leaves it out and `ci.yml` runs it on the push. A red `ui-e2e` on
`develop` is fixed forward, like any red CI. No coverage number depends on it; coverage comes from the
`coverage` and `ui` gates, which `pre-push` runs. Run `scripts/check.sh all`, or
`ui-e2e` alone, before pushing a change that touches the UI's behaviour, routes or accessibility.

| Workflow | Trigger | Runner | Gates |
|---|---|---|---|
| `ci.yml` | push to `develop`/`main`, every PR, every merge queue run, nightly (the two advisories jobs only), manual (a newer push to a PR or `develop` cancels the run in flight; `main` never) | `ubuntu-24.04` | all of `scripts/check.sh all` (the `pre-push` set plus `ui-e2e`, `advisories` and `ui-audit`) in parallel jobs (Rust tests with coverage; Rust and repository gates; script self-tests (`hooks`); UI gates with the Chromium end-to-end tests; UI end-to-end tests on WebKit; RustSec advisories; npm advisories) plus `linux (all gates)`, the one result that needs them; every gate runs even if an earlier one fails |
| `windows.yml` | every PR to `develop` and `main` (a newer push to the PR cancels the run in flight), every merge queue run, nightly 02:37 UTC (a job skips if this workflow already has a green nightly or manual run on that commit; a merge queue run never counts), manual | `windows-2025` | parallel jobs (clippy; the tests built once into a nextest archive and run on four runners; doc tests and the secret scan; UI end-to-end on Edge; UI unit tests, the certificate check and the desktop shell smoke test; release build, MSVC: only on the nightly, on PRs to `main` and on manual runs from `develop`, so PRs to `develop` skip it) plus `windows-msvc (build, clippy, tests)`, the one result that needs them all. The nightly retries each failed test once and fails the run on every test that passed only on the retry (the "Nightly red" issue names it) |
| `mutants.yml` | every PR that touches `crates/`, the mutants settings or scripts (a newer push cancels the run in flight; not a required check yet), nightly 03:53 UTC, manual | `ubuntu-24.04` | `scripts/check.sh mutants` on a PR (the mutants on the changed lines of the crates and files in `scripts/mutants-crates.txt`); the nightly sweep, one job per listed crate, file or shard, uncached on Sundays |
| `windows-cache.yml` | push to `develop` that changes a `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` or `.cargo/config.toml`, manual | `windows-2025` | builds the test binaries once (no tests) so the pull requests' `windows.yml` runs restore a current `windows` Rust cache entry instead of an older one; only a run on `develop` saves it |
| `vm-linux.yml` | every PR to `develop` and to `main` (a newer push to the PR cancels the run in flight), every merge queue run, manual on any branch (`gh workflow run vm-linux.yml --ref <branch>`), nightly 03:07 UTC (a `schedule` trigger runs only on the default branch, `main`; `develop` gets its nightly from `develop-nightly.yml`; skipped if the commit already has a green nightly or manual run) | `ubuntu-24.04` (KVM) | VM tests, tier K: the test binaries are built once (`cargo nextest archive`) and run in 10 partitions on 10 runners, balanced by measured test time (`ci/vm-partition.sh` from `ci/vm-test-timings-linux.tsv`; nextest's name hash when that file is missing or stale, with a warning; refresh with `ci/vm-timings-refresh.sh`); `vm-linux (KVM, msb microVMs)` is the one result. Without KVM the job warns and skips as infrastructure; on a PR or a merge queue run it fails |
| `vm-windows.yml` | every PR to `develop` and to `main` (a newer push to the PR cancels the run in flight), every merge queue run, manual on any branch, nightly 03:23 UTC on `develop` (skipped if it already has a green nightly or manual run on that commit) | `windows-2025` (WHP) | VM tests, tier W: built once and run in 12 partitions on 12 runners, balanced by measured test time (`ci/vm-test-timings-windows.tsv`, same fallback and refresh); `vm-windows (WHP, msb microVMs)` is the one result. Without WHP the job warns and skips as infrastructure; on a PR or a merge queue run it fails |
| `webkit.yml` | nightly 04:53 UTC (skipped if it already has a green run on that commit), manual | `ubuntu-24.04` | the UI end-to-end tests on WebKit alone (`PUDDLE_E2E_PROJECTS=webkit`, `scripts/check.sh ui-e2e`): the half a merge queue run skips with `PUDDLE_TIER=on`. No required check; a red run opens "Nightly red: webkit" |
| `msi.yml` | PRs to `develop` and `main` that change the installer (the `msi.yml` paths), nightly 03:47 UTC (skipped if it already has a green run on that commit), manual | `windows-2025` | builds the per-user MSI (`ci/build-msi.sh`: runtime folder, code-server, guest agent, release shell, WiX), then `ci/msi-install-test.ps1` installs it silently, starts it, runs the system check, upgrades over an older MSI and uninstalls it; the MSI is kept as an artifact. The `usable` job then installs that MSI per user on a second runner and drives the installed app's real window with Windows UI Automation (`crates/puddle-app/e2e/usable.mjs`, `uia.mjs`, `uia.ps1`; a release build has no DevTools port), with the REST API for what no screen shows: an SSH remote is refused with the explicit message, the first-run steps and the New workspace form create a workspace from the lab's Forgejo (`puddle-lab-forgejo` over Gitea's pinned Windows release, fetched by `ci/fetch-forgejo.sh`, its root in the machine's store), the forge's request is allowed with the inbox's Allow button, the Connect step opens the browser editor in its own window and the window's content is read, `npm run build` and `npm test` run in the workspace, and `git push` reaches Forgejo with the injected credential while no token is in the guest, the audit log or the API. The job runs twice (matrix `network`): once direct, and once behind the lab's company network, where the machine's only way out is `puddle-lab --interceptor-ntlm --pac` (a PAC file as the user's `AutoConfigURL`, one mitmproxy that wants NTLM sign-in and inspects TLS, its root in the machine's store; Squid has no Windows build) and extra checks read the app's network-health report (PAC found, NTLM signed in, company root copied, route from the PAC, pulls through the proxy) and the proxy's own log (the sign-in and the decrypted clone and push). Not a required check |
| `develop-nightly.yml` | nightly 02:17 UTC (the copy on `main`), manual | `ubuntu-24.04` | `ci/dispatch-on-develop.sh` dispatches `vm-linux`, `vm-windows`, `windows` and `webkit` on `develop`'s head and the release dry run (`release.yml` with `release_tag` = the next patch of the newest release, from `ci/next-release-tag.sh`; it includes the msi suite, so the plain msi dispatch is gone), each unless that commit already has a green, queued or running scheduled or manual run; about 650 runner-minutes a day at most (170, 185, 170, 19 and 100). Each run is a manual run on `develop`, so a red one opens "Nightly red: <workflow> (develop)" through `nightly-signal.yml` (one issue per workflow and branch: the crons on `main` open and close "(main)" issues, so neither branch's green run closes the other's issue). `mutants` (2,237 runner-minutes, 303 minutes wall) is dispatched on Sundays only (`--weekday 7`, a day gate in the script) and is not a required check. `ci` (its nightly is the advisories jobs) is left out on purpose; add a workflow name to its `run:` line to give another one the same nightly on `develop` |
| `nightly-signal.yml` | when a scheduled run (or a manual run on `develop`) of `windows`, `vm-linux`, `vm-windows`, `webkit`, `msi`, `release` (the dry run on `develop`), `fuzz`, `perf`, `mutants`, `full-test`, `coverage-baseline`, `stress`, `fake-host-starved`, `live-contracts`, `real-tools` or `lab-forgejo` completes | `ubuntu-24.04` | `ci/nightly-issue.sh`: a failed run opens or rewrites the issue "Nightly red: <workflow>", a green run closes it, a cancelled run changes nothing. None of these runs is a required check, so this issue is how a red nightly gets seen. `ci/bisect-red.sh <workflow>.yml --good <sha> --bad <sha>` runs the workflow on each commit between the last green nightly and the red one (`--cleanup` deletes its branches); A run that `develop-nightly.yml` dispatches with `GITHUB_TOKEN` does not fire `workflow_run` when it ends (measured 2026-12-10), so a `sweep` job on a cron (`:11` and `:41`) runs `ci/nightly-sweep.sh`, which hands the newest finished manual run on `develop` of each dispatched workflow that ended in the last 45 minutes to the same script (`ci/nightly-sweep-test.sh` is its self-test). `ci/nightly-issue-test.sh` and `ci/bisect-red-test.sh` are the self-tests, and the first fails when a workflow with a schedule is neither watched nor listed as covered otherwise |
| `cache-gc.yml` | nightly 03:57 UTC, after each `develop` or merge queue run of `ci`, `windows`, `windows-cache` and the VM workflows, manual | `ubuntu-24.04` | deletes superseded rust-cache entries, stale branch caches and every merge queue cache (`ci/cache-gc.sh`) |
| `stress.yml` | nightly 04:41 UTC, manual | `ubuntu-24.04` | eleven jobs of three kinds that run the fast suites repeatedly on a starved machine (`ci/stress.sh`, pinned with `taskset` next to busy loops): nextest `--stress-count 20` on `fake_host`, the proxy suites and the agent's capture tests (six partitions of about 80 min each, one CPU with 6 busy loops); Playwright `--repeat-each 3` on chromium (CDP CPU throttle, `ui/e2e/cpu-throttle.ts`) and on webkit (two shards each, a job a shard of about 75 min, 2 CPUs with 2 loops); vitest with shuffled order and `--repeats 5` (2 CPUs with 2 loops). A failing test fails the job, which `nightly-signal` turns into the issue "Nightly red: stress". Each job uploads a row (`stress-yield-<kind>`: failures, how many are in `ci/known-flakes.tsv`, wall time, runner-min); `ci/stress-yield.py report --download 14` adds a fortnight up. Self-test `ci/stress-test.sh` |
| `fake-host-starved.yml` | nightly 05:17 UTC, manual | `ubuntu-24.04` | `ci/fake-host-starved.sh` runs the `puddle-host` `fake_host` test binary 20 times in a row as one process (the way plain `cargo test` does; under nextest's process per test a lock copied by `fork` cannot exist) pinned with `taskset` to 2 CPUs beside 4 busy loops. A failing run fails the job, which `nightly-signal` turns into the issue "Nightly red: fake-host-starved". The job keeps the first failure's log and, from a sampler on the other CPUs, the processes that had a `host.lock` open during that run (a holder whose parent also holds it is a forked copy) as the artifact `fake-host-starved-first-failure`. Self-test `ci/fake-host-starved-test.sh` |
| `perf.yml` | nightly 03:41 UTC, manual | `ubuntu-24.04` | the six `#[ignore]`d `terminate_suite` `perf::` tests in a release build (`--run-ignored only`): each prints its measurement and asserts a ceiling well above a workstation's number. Not a PR check, and nothing is cached |
| `live-contracts.yml` | nightly 04:23 UTC, manual on any branch, never on a pull request | `ubuntu-24.04` | two jobs against live third parties with made-up credentials (no account, no secret): the real Azure DevOps refusing a made-up token (`puddle-repos` `live_azure`, `#[ignore]`d, `--run-ignored only`; the list must read it as `token_rejected`) and the real Claude Code, GitHub CLI and Copilot CLI signing in and refreshing in a microVM (`vm_radar_login_tools_*`; each tool must call its token host and no host outside its login profile). A third party's outage turns the nightly red, never a pull request. |
| `real-tools.yml` | nightly 03:41 UTC, manual, and a pull request that changes `puddle-secrets`, `puddle-repos`, `ci/real-tools.sha256`, `ci/fetch-real-tools*`, `ci/github-rest/` or the workflow; not a required check | `windows-2025`, `ubuntu-24.04` | two jobs with made-up credentials (no account, no secret): the real GitHub CLI and Git Credential Manager (versions pinned with SHA-256 in `ci/real-tools.sha256`, installed by `ci/fetch-real-tools.sh`) on Windows, where `gh` signs in to a stand-in GitHub Enterprise Server on `localhost` and Git Credential Manager holds `github.com` credentials in Windows Credential Manager, and Puddle's discovery and sign-in must find the same account names, states and token sources (`puddle-secrets` `real_tools`, `#[ignore]`d and run with `--run-ignored only`: it changes the computer's credential stores); and the readers of `puddle-repos` against GitHub's REST description (the slice in `crates/puddle-repos/tests/data/github-rest-slice.json`, cut by `ci/github-rest/slice.py` from the commit pinned in `ci/github-rest/pin.txt`; `ci/github-rest/check.sh` proves the slice is what the pin gives, and on the nightly that GitHub's current description still says the same about `/user`, `/user/repos` and `/user/orgs`). |
| `lab-forgejo.yml` | nightly 04:41 UTC, manual on any branch, and a pull request (a fork's too) that touches the lab fixture, its pin, the workflow or the VM test; not a required check | `ubuntu-24.04` (job `forgejo`), `windows-2025` (job `windows`) | a real Forgejo with its own SSH server, started for the run (`ci/fetch-forgejo.sh` fetches the release pinned in `ci/forgejo.sha256`; `crates/puddle-e2e/src/lab/forgejo.rs`), with an account, token and SSH keys made for the run: no outside host, account or secret, so a fork's pull request can run it. `forgejo_lab` (the real `git` over HTTPS and `ssh` against it) and `vm_radar_forgejo_*` (in a microVM the guest clones, pushes and deletes a branch through the host's wiring, a push to an unlisted repository is refused, the guest is searched for the token). The `windows` job runs the same two against Gitea's pinned Windows release (Forgejo publishes none; `ci/fetch-forgejo.sh <dir> "" windows`) on a WHP runner, without the `ssh` half of `forgejo_lab`; a runner without WHP skips it as infrastructure, except on a pull request, where it fails. |
| `dependabot-notices-build.yml` | `pull_request` to `develop` from a Dependabot `/ui` npm PR that changes `ui/package.json` or its lockfile | `ubuntu-24.04` | builds the PR as the `ui-licences` gate does (`npm ci --ignore-scripts`, `npm run build`, `npm run licences`) and uploads `ui/THIRD-PARTY-NOTICES.txt` as an artifact when it changed. Read-only token, no secrets: it runs the PR's code and pushes nothing |
| `dependabot-notices.yml` | `workflow_run` after the build above succeeds on a Dependabot PR | `ubuntu-24.04` | runs `ci/dependabot-notices.sh` from `develop`, never the PR's code: checks that the PR is an own-repo Dependabot PR whose head is still the built commit, takes the artifact as data, pushes one `github-actions[bot]` commit (that file only, fast-forward) with plain git, dispatches `ci`, `windows`, `vm-linux` and `vm-windows` on the branch (a push with the workflow token starts no checks; a dispatch is the exception, and its checks attach to the head commit by name), and re-arms auto-merge for the new head if the PR had it. A forged file only turns `ui-licences` red, which regenerates and compares. Dependabot stops rebasing a branch with a foreign commit; the merge queue still tests the merge result |
| `dependabot-auto-merge.yml` | `pull_request_target` on PRs to `develop` from Dependabot | `ubuntu-24.04` | runs `ci/dependabot-auto-merge.sh` from `develop` (the PR's code is never checked out): arms `gh pr merge --auto --squash --match-head-commit` only on the `auto` group of the cargo, `/ui` and openapi-codegen entries, only when every commit is by `dependabot[bot]` and every update in the commit's `updated-dependencies` block is patch or minor (fork pins `microsandbox*`, `msb_krun*`, `libkrun*`, `russh*`, `imago*` and anything unknown stay manual). The PR then needs the required checks and the merge queue like any other |
| `merge-queue-sweep.yml` | `schedule` (every 10 min; GitHub drops many), `workflow_run` (when `ci`, `windows`, `vm-linux` or `vm-windows` completes; waits 150 s first) and `workflow_dispatch` | `ubuntu-24.04` | runs `ci/merge-queue-sweep.sh` from `develop` (no PR code): GitHub does not always hand an armed, green PR to the ruleset merge queue (community discussion 209348; a Dependabot PR armed by the workflow token sat green for 2 h), so for each open PR to `develop` with auto-merge on, merge state `CLEAN`, no queue entry and a last check older than 10 min it adds the head commit to the queue with the `enqueuePullRequest` mutation and reads the PR back, and when it is still outside the queue disables and re-arms auto-merge and reads it back again; the run fails when neither queued it. Applies to every PR, not only Dependabot's. The same run then cancels the in-progress `merge_group` runs of groups the queue dissolved (`ci/cancel-dissolved-groups.sh`: head commit not that of any queue entry, older than 15 min; reads the queue, cancels nothing when it cannot) |
| `ci-unit.yml` | called by `ci.yml`, never on its own | `ubuntu-24.04` | the light CI mode's Rust unit tier, job `unit`. It runs `fmt`, the quick gates, `clippy`, `deny` and `cargo nextest run --workspace --lib --all-features`. It restores the `gates` Rust cache and saves none, and a failure in a merge queue run cancels the rest of the group. Beside it, on a pull request whose .rs files under `crates/` changed, job `unit-coverage` runs `scripts/check.sh diff-coverage-fast` (the changed crates' tests with coverage; every added line must run or be listed in `scripts/diff-coverage-exclusions`) on the `rust` job's cache; the merge queue skips it. Job `unit-windows` runs `cargo nextest run -p <changed crates> --all-features --profile ci` on `windows-2025` (only those crates and their dependencies are built, not windows.yml's workspace archive), so a test that fails only on Windows fails the pull request; it restores the `windows` Rust cache and saves none, and the merge queue skips it. Off the mode it skips |
| `ci-unit-ui.yml` | called by `ci.yml`, never on its own | `ubuntu-24.04` | the light CI mode's UI unit tier, job `unit-ui`. It runs `scripts/check.sh ui` (format, lint, types, unit and component tests with coverage, build), `ui-licences`, and `ui-e2e` on Chromium for the specs `ui/scripts/e2e-select.ts` picks (the specs the change edits, the specs asserting copy it removes, the wrapping specs on a markup or style change; the merge queue run only the edited ones). A failure in a merge queue run cancels the rest of the group. Off the mode it skips |
| `ci-queue-tested.yml` | called by `ci.yml`, never on its own | `ubuntu-24.04` | job `queue-tested`. On a push to `develop`, with `PUDDLE_QUEUE_SKIP_PUSH=on`, it looks for a green merge queue run on the same commit and for every cache the heavy jobs would save. It outputs `skip=true` only when all of them exist, and any error or doubt gives `skip=false` |
| `ci-deferred.yml` | `pull_request` to `develop`; not a required check | `ubuntu-24.04` | the jobs `ci.yml` does not run on a pull request to `develop`, run when the pull request touches their inputs (`ci/scope.sh deferred`): `advisories` for a Cargo manifest or lock file, `deny.toml` or `ci/deny-fresh.sh`; `advisories-npm` for `ui/package.json`, its lock file or `ui/audit-exceptions.json`; `hooks` (the script self-tests) for `scripts/`, `ci/`, `.githooks/`, `.gitleaks.toml`, the workflows and actions, only in the light CI mode (outside it `ci.yml` runs `hooks`). A red one shows on the pull request and does not block the merge queue. Measured on develop pushes: about 50 s, 20 s and 150 s of runner time, side by side with the unit tier. |
| `coverage-baseline.yml` | nightly 06:27 UTC, manual with the input `dry_run`, default true | `ubuntu-24.04` | `ci/raise-coverage-baseline.sh` reads the coverage that `ci` measured on the tip of `develop`. When it is above `scripts/coverage-baseline.json` or `ui/coverage-baseline.json`, it opens one pull request, `build: raise the coverage baseline`, as the GitHub App `puddle-coverage-baseline`, and the merge queue lands it. It builds and tests nothing |
| `quality.yml` | daily 05:43 UTC, manual, never on a pull request | `ubuntu-24.04` | `ci/quality-issue.sh` keeps one issue with the open code-scanning alerts, the open Dependabot alerts and the sites that lack a written reason, and what changed since the day before. The secret `QUALITY_ALERTS_TOKEN` adds the Dependabot alerts. A finding never fails the run, and the pull request gate is `scripts/check.sh quality` |
| `secrets-audit.yml` | nightly 03:43 UTC, manual | `ubuntu-24.04` | clones every branch and scans all of it with `scripts/check-secrets.sh` and `PUDDLE_SECRETS_SCOPE=all`, because the pull request gate scans only a pull request's own history. `ci/secrets-audit-issue.sh` opens or rewrites one "Secrets audit" issue on a finding and closes it after a clean run. A scan that cannot run fails the job. `nightly-signal` does not watch it |
| `freshness.yml` | daily 04:17 UTC, manual | `ubuntu-24.04` | builds the signer of `crates/puddle-freshness`, reads the file on the branch, signs the next sequence number with an expiry seven days out and pushes `freshness.json` to the `freshness` branch with the workflow token. With no `FRESHNESS_SIGNING_KEY_SEED` secret it signs with the crate's placeholder seed and pushes to `freshness-placeholder`. It never starts a new sequence over a file it cannot read or that another key signed |
| `lab-override.yml` | daily 05:17 UTC, manual, never on a pull request | `ubuntu-24.04` | `ci/lab-override-check.py` fails when the newest mitmproxy release on PyPI allows the version that `ci/lab/overrides.txt` pins, which says the override can go. A PyPI outage is no failure. `nightly-signal` turns a red run into "Nightly red: lab-override" |
| `fork-upkeep.yml` | weekly Monday 05:17 UTC, manual | `ubuntu-24.04` | `ci/fork-upkeep.py` checks that every commit a shipped fork carries over its upstream has a label in `ci/fork-labels.tsv` and replays those commits on upstream's newest code in a scratch checkout. Nothing is pushed. `ci/fork-upkeep-issue.sh` opens or rewrites one issue on a conflict, a commit already upstream or a missing or stale label, and closes it on the first clean run. Only a crash fails the run |
| `refresh-image-pins.yml` | weekly Tuesday 05:43 UTC, manual with the input `dry_run`, default true | `ubuntu-24.04` | runs `ci/image-pins-test.sh`, then `ci/image-pins.sh refresh`. When the tag of the pinned default image points at a new digest it opens one pull request, `build: refresh the pinned default image digest`, as the coverage baseline app, with auto-merge off so a person reviews it. It never pushes to `develop` |
| `macos.yml` | pull requests to `develop` and `main` that touch `crates/puddle-doctor/` or the workflow, pushes to `develop` that do, nightly 03:47 UTC, manual | `macos-latest` | `cargo test -p puddle-doctor --locked`, which gives folders real ACL entries with `chmod +a` and reads them back through `ls -lde`, so the parser meets the macOS of the runner image. Not a required check |
| `fuzz.yml` | nightly 03:13 UTC with 600 s per target, Sunday 04:17 UTC with 3600 s per target, manual with the input `seconds`, at most 3600 | `ubuntu-24.04` | `cargo +nightly fuzz run` on each of the 12 targets in `fuzz/`, one matrix job per target, with `-max_total_time` and `-rss_limit_mb=2048`. A crash fails the job and uploads the input as an artifact, which is committed under `fuzz/corpus/<target>/`. Not a required check. The checked-in corpus is replayed on every push by the `fuzz_corpus` tests |
| `full-test.yml` | weekly Sunday 04:07 UTC, manual on any branch, a pull request to `develop` that gets the `full-test` label | `ubuntu-24.04` (KVM), `windows-2025` (WHP) | the real-tool radar. The Linux job runs the private feeds tests, then every `vm_radar_*` test except the Forgejo ones, one at a time and never retried, with Squid installed for the proxy test. The Windows job runs the private feeds tests with the Linux guest. It discovers and never blocks a merge |
| `soak.yml` | weekly Saturday 01:17 UTC, manual with the input `profile`, a pull request to `develop` or `main` that touches the soak files | `ubuntu-24.04`, or the self-hosted `kvm` runner when `PUDDLE_SOAK_RUNNER=self-hosted` is set | job `canary` proves that a build with `soak-planted-leak` fails a short run and a normal build passes it, on every trigger. Job `day` runs `puddle serve` with four busy workspaces, the day's events, the night and the morning. A hosted run takes 4.5 hours, a self-hosted run 12 hours and a pull request 10 minutes. It fails on any major finding, and a scheduled run waits for a commit whose `ci` run is green. Not a required check |
| `soak-windows.yml` | weekly Sunday 01:17 UTC, manual with the inputs `msi_run_id` and `hour_secs`, a pull request to `develop` or `main` that touches the soak files | `windows-2025` (WHP) | installs the MSI of an earlier `msi` run per user and drives a compressed day with `crates/puddle-app/e2e/soak-windows.mjs`, then `puddle-soak judge` reads handles, working set and commit charge. The day takes 5 hours. A pull request runs a 12 minute day three times, once clean and twice with a planted breakage that must fail only the check that guards against it. Not a required check |
| `company-network-windows.yml` | weekly Wednesday 04:41 UTC, manual on any branch | `windows-2025` (WHP) | `vm_company_network_*` and `vm_radar_company_network_*` through `cargo nextest run -p puddle-host --profile vm`, with mitmproxy as the NTLM-demanding interceptor. The guest's curl, git, npm and dotnet restore run with the toggle off and on. The radar half calls live package mirrors, so it never runs on a pull request. A runner without a usable hypervisor fails the job |
| `release.yml` | push of a tag `vX.Y.Z`, manual dry run with the input `release_tag` | `ubuntu-24.04`, and `windows-2025` through `msi.yml` | job `verify` checks the tag shape, that the tagged commit is on `main`, the workspace version, the release pin check and the release features. Job `build` calls `msi.yml` with the tag. Job `draft` creates a draft release with the MSI and `SHA256SUMS`, and job `publish` waits for the reviewer of the `release` environment. Only a tag push runs `draft` and `publish`, and a dry run makes no tag, draft or release. The nightly dispatches the dry run on `develop`. The msi job reuses the MSIs an earlier run kept for the same tree and tag (`ci/msi-reuse.sh`: artifact `msi-built-<tree>-<tag>`, source run on `develop`, `main` or the same branch, SHA256SUMS re-checked, install, upgrade and usable jobs still run); a tag push reuses only when the repository variable `PUDDLE_RELEASE_REUSE_MSI` is `on` |
| Dependabot | weekly, grouped, 3-day cooldown | not a workflow | opens PRs to `develop`; cargo, `/ui` and openapi-codegen split into `auto` (patch and minor, auto-merged by the workflow above) and `major` (manual), github-actions stays one manual group; its `/ci/login-tools` entry bumps the Claude Code and Copilot CLI versions the login tests run against (`ci/login-tools/package.json` and lockfile), and the bump PR's `linux` job runs those tests against the new release; its `/ci/lab` entry (the `uv` ecosystem, which keeps the universal uv-compiled file intact) bumps the mitmproxy the corporate-lab fixtures (`crates/puddle-e2e/src/lab`) run as the TLS interceptor and the NTLM proxy (`ci/lab/requirements.in`, compiled with hashes into `requirements.txt`) |

The repo is public, so standard hosted runners are free with no minute quota. They are still shared (20
concurrent jobs), and the Actions cache is capped at 10 GB for the whole repo. Only `develop` saves the
Rust cache (`save-if`), one entry per workflow, so task branches restore it and the cargo-xwin cache isn't
evicted. Each job of the nightly workflows gates itself (`ci/should-run.sh`) instead of in a separate job
that is billed a full minute. Cron times avoid the quarter hours, where GitHub's scheduler is busiest and
starts runs hours late. Every pull request to `develop` starts all four workflows, about 19 jobs at once,
just under the shared limit, so a second PR's jobs queue behind the first's. Each workflow has one result
job, named as one of the four required checks (section 3, step 5). `develop` requires only those names, so
partitions and jobs can change freely, and renaming a result job means changing the requirement in the
same change.

**Path scoping (`ci/scope.sh`).** A pull request to `develop` runs only the jobs its changed files can
affect. Each workflow starts with a short `scope` job that reads the PR's file list from the GitHub API and
sets `ci_rust`, `win_rust`, `ui` and `vm`; the heavy jobs skip on an explicit `false`.

- A docs-only or UI-only PR runs the light `ci` job (typos, spdx, shellcheck, standalone, secrets) instead
  of the Rust gates.
- A UI-only PR also skips the Windows Rust jobs and both VM workflows, and keeps the UI gates on both
  systems.
- A Rust-only PR skips the UI jobs when every changed crate is outside the closure of `puddle-e2e` and
  `puddle-app`, and skips the VM jobs when no changed crate is in the VM set.
- The VM jobs also skip when the only changes are workflows other than `vm-linux.yml` and `vm-windows.yml`
  (neither calls another workflow), or top-level test files of a crate that no `vm_*` test shares
  (`vm_unrelated`; the rest of the always-run list still runs them).

Everything runs for a push, the nightly, a manual run, a PR to `main`, a failed or empty file list, 300 or
more files, a path no rule names, and any path in the always-run list. That list holds `Cargo.lock` and
every manifest, `rust-toolchain.toml`, tool config, `.github/workflows/`, `ci/`, `scripts/` except the
three gate-data files, `crates/puddle-vm-tests/`, the API contract and its TypeScript types, and the
notices inputs. The result jobs keep their names and accept a skip only when `scope` said so
(`ci/scope.sh verdict`); a failed, cancelled or otherwise skipped job still fails them. `ci/scope-test.sh`
runs in the `hooks` gate, so in every hook and CI run, and the `ci` Rust job also runs it with the
crate-set check. It replays 58 merged PRs from `ci/scope-prs.txt`, plants unknown paths, and checks the
workflows against the verdict. A crate dependency change edits a `Cargo.toml`, which runs everything. The
two crate sets in `ci/scope.sh` follow `cargo metadata`, and the test checks them. A merge queue run is
scoped the same way, by the diff between the queue's base and the commit it tests (the compare API; any
doubt runs everything).

**Merge queue and the light pull request mode.** All four workflows also run on `merge_group`, so the four
required names report on the queue's commit too. Three repository variables switch the rest on; unset,
nothing changes.

- `PUDDLE_QUEUE=on` is set together with the merge queue rule on `develop`, never before it. A pull
  request to `develop` then runs the Linux jobs without the `git-env` and `notices` gates and the WebKit
  end-to-end job (`ui-webkit`). It runs the Windows test jobs (`windows tests`: the build, four nextest
  partitions, the doc tests and secret scan) when the PR changes Rust or fixture files (`win_rust`), so a
  Windows-only failure shows on the PR and not first in the queue. Windows clippy, the Windows UI job and
  both VM workflows skip, and their result jobs still report. A PR that changes no Rust skips the Windows
  tests too, and the result job accepts that like any scoped skip. The merge queue then runs the full set
  on the commit that lands, with nextest stopping at its first failure (`--max-fail 1`; a PR and the
  nightly run every test). The VM tiers (`vm-linux`, `vm-windows`) run in the queue only. `scope` sets
  `light=true`. The result jobs (`ci/scope.sh verdict`, specs marked `,queue`) and a last `full-steps` step
  in each job with skipped steps work the mode out again from the event, so a skip anywhere else still
  fails. A pull request to `main` always runs the full set.
- `PUDDLE_QUEUE_SKIP_PUSH=on` makes a push to `develop` whose commit a green merge queue run of `ci`
  tested skip the Rust, msvc and UI jobs when their cache entries already exist (job `queue-tested`,
  `ci/should-run.sh --queue-tested`; specs marked `,pushskip`). The advisories still run.
- `PUDDLE_TIER=on` makes a merge queue run skip three jobs that run nightly and on a pull request to `main`
  instead, and narrow a fourth. The three are the VM build and tests of `vm-windows`, the Windows UI job
  and the native Windows clippy job. `scope` sets `defer_vm_windows`, `defer_win_ui` and
  `defer_win_clippy` to `true` unless the group's diff pulls that job back into the queue (`escalates` in
  `ci/scope.sh`). The paths that do so are `crates/puddle-compute-msb/`, `crates/puddle-app/` for the UI
  job, any path with `windows` in its name for the VM and clippy jobs, and every always-run path, which
  covers the msb pin in `Cargo.toml`, `Cargo.lock` and `ci/msb-*`, `crates/puddle-vm-tests/` and the
  workflows. The result jobs keep their names and accept the skip only on a `merge_group` run with the
  variable exactly `on` and the output `true` (specs marked `,defer:<output>`). Their job summary says the
  check is not a test result for the skipped jobs. With the variable unset or any other value, everything
  runs in the queue as before. Rollback: `gh variable set PUDDLE_TIER --body off`.

  The same variable also skips the WebKit end-to-end job (`ui-webkit`) on a merge queue run (`scope`
  output `defer_linux_webkit`; the result job accepts the skip only with the variable `on` and the output
  `true`, spec `,defer:defer_linux_webkit`). A diff that touches markup, styles or the browser test setup
  keeps WebKit in the queue. Those paths are `ui/**/*.svelte`, `*.css`, `ui/src/app.html`, `ui/static/`,
  `ui/package.json`, the Playwright and Vite configs, and the e2e helpers `fixture.ts`, `fixture-build.ts`,
  `support.ts` and `warm-up.ts`. WebKit runs nightly in `webkit.yml`, and a pull request to `main` runs
  both browsers in `ci.yml`.

A failed job in a merge queue run cancels the rest of its merge group. Every job that does work ends with
the `cancel-group` step (`ci/cancel-group.sh`, which needs `actions: write` on the job). The step cancels
each run that has not completed on that queue branch, in all four workflows. Only a `failure` triggers it,
never a skipped or cancelled job, and pull request and push runs are untouched. The result jobs still run
`if: always()` and report red. A second failure in another job is cancelled with the rest and shows on the
requeue. Groups stacked on the failed group (their ref ends in its head sha, at every level) are cancelled
too, because GitHub rebuilds them but leaves their old runs going on runners nothing needs.
`actions: write` is job-wide, so on a pull request from this repository (not a fork) the build code of
those jobs holds a token that can cancel runs. It can't write code.

The `cancel-group` step first annotates the calling job with the failed job and step names
(`merge group cancelled: this job failed first`), in every workflow. The cancel ends that job as
`cancelled`, and the group's result checks say only that; PR 376's group on 2026-10-30 was a compile error
that showed as five cancelled runs. A cancelled job keeps only its annotations. So before the cancel, a
`vm-linux` partition that fails writes one `::error` per failed or stopped test and one for the run
deadline (`ci/vm-tests-report.sh log`, with the slowest passing tests and `ci/runner-speed.sh`'s figures
in the job summary). The result job prints them back (`ci/vm-tests-report.sh run`), so a red
`vm-linux (KVM, msb microVMs)` names the test instead of saying `cancelled`. Every VM test also has its own
12-minute cap and the whole run a deadline (`VM_TEST_DEADLINE`, 28 minutes in the queue), so a hang ends
with a name. When every test of a run is several times slower than usual, the runner is slow, not hung.
The deadline names the test it cut, and the slowest-tests list and the runner figures show the cause.

A runner that fills its disk dies with its job log; only the runner's own `_diag` log says
`No space left on device`. `ci/disk-watch.sh` writes what survives it:

- The `disk at start` step puts `df` and an annotation (under 60 GB free) in the job summary.
- `snap` steps (`if: always()`) after each heavy step of the `vm-linux` jobs and the Rust job put `df` and
  the size of the dirs a job fills there.
- `guard`, in the same step as the tests or the build, logs free space every 2 seconds to
  `disk-watch-*.log` (kept with the results). Under 30 GB free it takes a deep snapshot. Under 5 GB it
  annotates `::error` and stops cargo or nextest, so the job ends readable with its artifacts.

Self-test: `ci/disk-watch-test.sh`.

The VM no-hypervisor policy fails a merge queue run like a PR, and `verdict --nightly-skips` accepts a skip
only on a scheduled run. The `hooks` gate runs these self-tests: `ci/scope-test.sh` (light mode and merge
queue cases, a verdict matrix over every event and variable, the workflow wiring), `ci/should-run-test.sh`,
`ci/cancel-group-test.sh`, `ci/cache-gc-test.sh`, `ci/tools-cache-heal-test.sh`,
`ci/dependabot-auto-merge-test.sh`, `ci/merge-queue-sweep-test.sh`, `ci/cancel-dissolved-groups-test.sh`,
`ci/dependabot-notices-test.sh`, `ci/raise-coverage-baseline-test.sh`, `ci/test-vm-skip-policy.sh`,
`ci/vm-tests-report-test.sh` and `ci/vm-partition-test.sh`.

Actions are pinned to commit SHAs and must be GitHub-owned or on the repo's allow-list (selected actions,
SHA pinning required). An unpinned `uses:` ends as a `startup_failure` with no jobs. Workflows get
`contents: read` unless they need more.

VM jobs run on pull requests, never per push to a branch. Dispatch them on your task branch when you want
K/W evidence before opening the PR.

The msb runtime they boot is the SDK's fork tag (`ci/msb-tag.sh`, read from `Cargo.lock`). Its release
assets are pinned by SHA-256 in `ci/msb-runtime.sha256`, on Linux too (`msb-linux-x86_64`, built by the
fork's release job; a tag with none pinned is built from its pinned commit, with a warning). To bump the
fork tag, see the comment above the SDK lines in the root `Cargo.toml`; `puddle-runtime`'s expected
version follows from the lock. `puddle-runtime`'s build script builds the same pins into Puddle. At
start-up `BundledRuntime::open` hashes `msb` and the firmware and refuses any other bytes, so a bump of the
fork tag needs its lines in `ci/msb-runtime.sha256`, or the build has nothing to check against
(`DigestStatus::Unpinned`). `PUDDLE_DEV_ANY_RUNTIME=1` (development builds) accepts other files and says
so in `puddle doctor`.

### External downloads in CI

A required check must not go red because a host we don't run is down for an hour. On 2026-11-18
codeberg.org stopped resolving, the pinned Forgejo download failed on every pull request and on `develop`,
and nothing could merge. A pip read timeout and a failed submodule fetch had done the same in smaller ways.
Every file a workflow or a `ci/` script fetches from outside follows these rules:

1. **Pinned and verified.** A release binary or archive is pinned by SHA-256 in a `ci/<name>.sha256` file
   and checked by its `ci/fetch-<name>.sh` script, which refuses any other bytes. A Python package is
   pinned with `--require-hashes`, an npm package by its lockfile, and an action by commit SHA. The pin is
   the only trust, so a file from a cache or a mirror is used only when it matches.
2. **Retried.** Every download retries for minutes, not seconds: `ci/fetch-retry.sh`'s `download` (8
   tries, doubling pause up to 60 s), `curl --retry`, `wget --tries`,
   `pip install --retries 10 --timeout 60`, PowerShell `-MaximumRetryCount`. The `git-pins` gate runs
   `scripts/check-external-fetch.sh`, which fails a `curl`, `wget`, `pip install` or `Invoke-WebRequest`
   in `.github/` or `ci/` that has none of these. A probe whose failure is the answer (a speed test, a
   local server) says `fetch-ok: <reason>` on its line or in the comment right above it.
3. **Cached.** A pinned file that a required check downloads is kept in an Actions cache keyed on its pin
   file (`<name>-<os>-<hash of ci/<name>.sha256>`). The job runs `actions/cache/restore` before the fetch
   and `actions/cache/save` right after a miss, not at the end of the job, so a red test still saves it.
   The fetch script reads the cache through `FETCH_CACHE_DIR` (`cache_get` and `cache_put` in
   `ci/fetch-retry.sh`) and hashes the cached copy like a download. Once one run got the file, later runs
   need no host at all. `ci/cache-gc.sh` keeps the newest entry of each of these groups on `develop` and
   drops the ones a pin bump left behind.
4. **Mirrored when the host is not GitHub.** A download from a host other than GitHub, where the runners
   themselves live, has a second source. `download_from` in `ci/fetch-retry.sh` tries upstream three
   times, then the copy in a release of [PuddleHQ/ci-mirror](https://github.com/PuddleHQ/ci-mirror) named
   `<project>-v<version>`. That release holds the unmodified upstream asset with its licence text and a
   pointer to its source. Today the mirrored files are Forgejo (codeberg.org) and Gitea's Windows build
   (dl.gitea.com). A file whose licence allows no redistribution (JetBrains Gateway, desktop VS Code and
   its Marketplace packages) gets no mirror; the cache of rule 3 carries those jobs.
   `scripts/check-external-fetch.sh` fails a `ci/fetch-*.sh` script that downloads from a host other than
   GitHub (in the script or in the pin file it reads) and calls neither `download_from` nor `cache_get`.

**Bumping a pin of a mirrored file.** In the same change that edits the pin file, upload the new asset to a
new `ci-mirror` release
(`gh release create <project>-v<version> -R PuddleHQ/ci-mirror <asset> <asset>.sha256 <licence file> <source file>`).
Download the asset from upstream and check it against the new pin first. Without the mirror release the
fetch still works while upstream is up, and fails as before when it is not.

Package managers that already retry and cache on their own (`npm ci` with the setup-node cache, `cargo`
with the rust cache, `apt-get` through `ci/apt-retry.sh`) are outside the lint. A new kind of fetch gets a
retry and, when a required check depends on it, a cache.

## 11. Licence headers

Every source file starts with `SPDX-License-Identifier: AGPL-3.0-or-later` in its own comment syntax,
after a shebang if there is one. Manifests carry `license = "AGPL-3.0-or-later"` through the workspace.
`scripts/check-spdx.sh` enforces it. [CONTRIBUTING.md](../CONTRIBUTING.md#licence-headers) has the details
and the rules for third-party files.

## 12. Dependencies

- Declare versions once, in `[workspace.dependencies]`; crates use `dep = { workspace = true }`. Turn off
  default features you don't need.
- `cargo deny check` gates licences (only AGPL-3.0-or-later-compatible ones, listed in `deny.toml`),
  advisories, bans (no wildcards) and sources (crates.io only; Puddle's own forks on GitHub once added). A
  RustSec vulnerability, unmaintained or unsound advisory in any dependency, direct or transitive, fails
  the advisories check, and so does a yanked crate; see below for where it runs. An exception names the
  advisory or crate, the reason and a review date.
- **Advisories are checked where the answer matters, not on every pull request.** A new RustSec entry fails
  every open pull request at once, whatever it changes. Gate `deny` (bans, licences, sources) runs on every
  pull request. Gate `advisories` runs on pull requests to `main`, so a release never ships a known
  advisory, and on pushes to `develop` and `main`, nightly, and by hand. Pull requests to `develop` and
  merge queue runs skip it, so a pull request that adds a vulnerable dependency can land; the push to
  `develop` and the nightly catch it. The nightly (job `advisories` in `ci.yml`,
  `ci/advisories-issue.sh rust`) opens or rewrites one issue titled "Dependency advisories: cargo deny
  check advisories fails" with the advisory IDs, crates and a link to the run. It closes the issue on the
  first clean run and fails visibly. `pre-push` skips `advisories`; `scripts/check.sh advisories` runs it
  by hand.

  The gate checks `fuzz/Cargo.lock` too, because `fuzz/` is its own workspace and the root run never sees
  it. Both runs happen, either one fails the gate, and the nightly tracking issue lists the findings of
  both.

  The gate runs through `ci/deny-fresh.sh`, which runs `cargo deny fetch all` first. cargo-deny judges
  against the advisory database and registry index on disk, so an old copy lets a crate yanked since then
  pass locally and fail in the nightly. The script prints the database's age when it is over a day old or
  missing, and a fetch that fails (offline) warns and judges on the old copy. Self-test:
  `ci/deny-fresh-test.sh`, with a stand-in cargo-deny and the fixture `ci/fixtures/yanked.lock`.

- **npm advisories follow the same rule.** Gate `ui-audit` (`npm audit`, section 13) runs in its own job,
  `advisories (npm)`, on the same events as `advisories`: pull requests to `main`, pushes, nightly and by
  hand, never a pull request to `develop` or a merge queue run. The nightly keeps a second issue,
  "Dependency advisories: npm audit fails" (`ci/advisories-issue.sh npm`), with its own life cycle. There
  is one issue per source, closed on that source's first clean run and left untouched when npm can't
  answer. `pre-push` skips `ui-audit`.
- A git dependency is pinned by a tag or a full `rev`, never by `branch =`. A branch moves, and once its
  owner rebases it, the commit in `Cargo.lock` is off its history and every fresh fetch fails with
  "revision not found". Gate `git-pins` (`scripts/check-git-pins.sh`) fails on a `branch =` key in any
  `Cargo.toml` and on a `?branch=` source in `Cargo.lock`.
- **Third-party notices.** `cargo xtask notices --check` (gate `notices`) fails when a shipped dependency
  has no licence entry in cargo-about's report (`about.toml`, whose `accepted` list mirrors `deny.toml`).
  Release notices for Puddle and the bundled msb come from `cargo xtask runtime`.
- Prefer well-maintained crates already in the tree, and justify a new dependency in its commit.
- Code from elsewhere follows CONTRIBUTING's "Work you did not write".

## 13. The UI (`ui/`)

`ui/` is a SvelteKit single-page app (Svelte 5, TypeScript `strict`, `adapter-static`) that `puddle-api`
serves on its own origin (feature `embedded-ui`; ADR 0003). Every gate below is in `scripts/check.sh all`
and in `ci.yml` (Linux). Every one but `ui-e2e` and `ui-audit` is also in the `pre-push` set, and
`windows.yml` runs `ui` and `ui-e2e`.

Every text the app shows follows [UI copy](ui-copy.md): a text stays only when the reader acts on it
right now and the label, value or control does not already say it; a warning sits next to the action it is about.

Every page, card, table and dialog follows [UI layout](ui-layout.md): one frame of at most 100rem, four
page templates, columns and cards with a maximum width, and a stated cut or wrap rule for every value
the app did not write. The designs hold from 1024 px to 3440 px.

The helper words of each page are budgeted: `ui/e2e/word-budget.spec.ts` (Chromium, in `ui-e2e`) fails a page whose hint and
description words pass its entry in `ui/e2e/word-budget.json` by more than 10 percent or 5 words, the larger (2 words, or none at a budget of 0, for a budget of 10 or fewer), and a page
with no entry; lower a budget by editing the file after a cut.

| Gate | What |
|---|---|
| `ui` | `prettier --check`, `eslint` (with `eslint-plugin-svelte`), `svelte-check --fail-on-warnings` (Svelte's accessibility warnings fail), `vitest run --coverage`, `vite build` |
| `ui-e2e` | Playwright against the UI fixture backend (the real API on fake services, below), serving the built app: Chromium and WebKit on Linux, the installed Edge on Windows; axe (WCAG 2.0 to 2.2, A and AA) on every route in both themes; no CSP violations |
| `ui-licences` | every npm package in the bundle is MIT, ISC, Apache-2.0, BSD-2/3-Clause, 0BSD or OFL-1.1, and is in `ui/THIRD-PARTY-NOTICES.txt` (`cd ui && npm run build && npm run licences` rewrites it) |
| `ui-audit` | `npm audit --omit=dev --audit-level=moderate`, minus `ui/audit-exceptions.json` (id, reason, review-by date); not run on pull requests to `develop` (section 12) |

- **No HTML injection sinks.** `ui/src` has no `{@html`, `innerHTML`, `outerHTML`, `insertAdjacentHTML`,
  `setHTMLUnsafe`, `createContextualFragment`, `parseFromString`, `srcdoc` or `document.write` outside
  tests. `ban-html-sink` is a failing kind of the quality gate with no reason escape. The style policy lets
  the terminal emulator add `<style>` elements, which injected markup could otherwise reach. Render text
  with `{value}` interpolation or a component.
- **The fixture backend** (`puddle-ui-fixture`, `crates/puddle-e2e/src/ui_fixture/`) is the real
  `puddle-api` router on an in-memory store, a manual clock and in-memory settings. A JSON scenario seeds
  it (`ui/e2e/fixtures/*.json`: built-ins `default`, `empty`, `lived-in`, `corporate-network`,
  `company-proxy-env`, `company-network`, `network-trouble`, or any file), and scripts and a loopback
  control server drive it (emit an event, advance the clock, restart, reset). Develop screens with
  `cd ui && npm run dev:fixture`. E2e tests that only read use the shared server of
  `playwright.config.ts`. Tests that change state use `e2e/fixture.ts`, with a backend per worker, reset
  per test. A new API service gets its fake and a scenario field in `Fixture::build_state`. A new event
  needs nothing, because an `Event` in JSON is a step. The `history` step writes N connection records over
  a week, for the activity screen's long-log test.

  The binary embeds `ui/build` when it is compiled (`embedded-ui`, `#[allow_missing = true]`), so a fixture
  built before `ui/build` exists embeds nothing and answers every page with 404. Run `npm run build` in
  `ui/` first. A shared build cache (mbx, above) can hand back the empty-embed build, so after the UI
  build, change a `puddle-api` source file to force a recompile.

- **Coverage** (`ui/vite.config.ts`). The thresholds are `ui/coverage-baseline.json` (§9), and
  `src/lib/**` must keep 100 % of its lines, functions and statements. These folders must keep at least
  95 % of their lines and 90 % of their branches:

  - `src/lib/api/**` (client, event stream)
  - `src/lib/decision/**` (the four-outcome model)
  - `src/lib/rules/**` (filter, sort, expiry)
  - `src/lib/audit/**` (filters, the address, how a record reads, the drawn window)
  - `src/lib/workspaces/**` (what each state allows, form checks, settings choices)
  - `src/lib/settings/**` (consent wording, global settings choices)
  - `src/lib/network/**` (the network report in words, with a fix per problem)
  - `src/lib/notify/**` (notice list, event watcher)
  - `src/lib/identities/**` (how a source and its coverage read, the checks a form makes, clone addresses)

  Thresholds only go up.

- **The API client is generated.** `cargo xtask openapi` writes `ui/src/lib/api/schema.d.ts`, and the
  `openapi` gate checks it. Never hand-write a request.
- **Tokens only.** Components use the custom properties in `ui/src/lib/theme/tokens.css`, never a literal
  colour. Each section is one entry in `ui/src/lib/nav.ts`.
- **No secrets in the page.** The API token comes from `window.__PUDDLE__`, which the shell sets, and is
  never read from or written to a URL, cookie or storage.
