# 9. Architecture decisions

This section records the decisions behind Puddle, grouped by theme. Each entry gives the context,
the options that were considered, the decision, its consequences and its status. When a numbered
record in [docs/adr/](../adr/README.md) exists, the entry here summarises it and the ADR stays the
source. Section 4 explains the strategy these decisions add up to. This section keeps the options
that were turned down, so that a later change can see what was already weighed.

Each entry has one of four statuses:

- accepted, built: decided and in the code on `develop`, which the entry names.
- accepted, dormant: built, but a cargo feature switches it off in the shipped build.
- accepted, not built yet: decided, while the code still does what the entry calls "today".
- superseded: replaced by a later entry and kept for its reasons.

Two ADRs carry the number 0007. One is [one rule list](../adr/0007-one-rule-list.md), and the other
is [login capture fails open](../adr/0007-login-capture-fails-open.md), which 0009 supersedes. Links
in these pages use the full file name so that the two cannot be confused.

## 9.1 Isolation and runtime

### 9.1.1 A microVM per workspace, on one bundled msb build

**Status:** accepted, built.

**Context.** Code in a workspace may be hostile, and the boundary must hold against root in the
guest. The main target is a Windows company computer, where virtualisation-based security and
Credential Guard are often on.

**Options considered.**

- Containers, which share the host kernel.
- A VM inside WSL2, which needs nested virtualisation that those Windows security features switch
  off.
- Hyper-V VMs that Puddle manages directly.
- Microsoft's own microVM runtime, whose microVM backends were experimental and ran no Linux guest.
- msb on the Windows Hypervisor Platform (WHP) and on KVM.

**Decision.** Each workspace runs in one msb microVM. Puddle bundles one exact msb build, checks
its version and hashes at start and refuses any other. It gives that build a private `MSB_HOME`, so
a user's own msb never mixes with Puddle's. Puddle stays on msb, and the other runtime is not a
second backend.

**Consequences.** Every install runs the runtime the tests ran. A runtime upgrade is a deliberate
change with its own boot and volume checks. Bugs in msb and libkrun are Puddle's to fix (9.1.3).

**Where:** `crates/puddle-compute-msb`, `crates/puddle-runtime`; section 2.1.

### 9.1.2 WHP is a prerequisite the developer enables, and the doctor explains it

**Status:** accepted, built.

**Context.** Switching WHP on takes an administrator and a reboot, once. Puddle is meant for many
users, so nobody can survey in advance which company computers allow it.

**Options considered.** A fleet survey with a guided IT process, a fallback runtime that needs no
WHP, or a hard prerequisite with a clear check.

**Decision.** WHP is a hard prerequisite. `puddle doctor` and the first-run system check name what
is missing and give the exact fix. Missing pieces include the hypervisor, the runtime, and software
that interferes, such as application control. Puddle does not guide the user through their IT
department.

**Consequences.** There is no second runtime to maintain. A computer where WHP cannot be enabled
cannot run Puddle, and the doctor says so.

**Where:** `crates/puddle-doctor`.

### 9.1.3 Public forks of msb and libkrun, tagged per upstream release

**Status:** accepted, built.

**Context.** Puddle found and fixed several runtime bugs, among them a vsock stall, tail loss and
SSH issues. Waiting for each fix to land upstream would block releases.

**Options considered.** Work around the bugs inside Puddle only, keep private patches, or keep
public forks that follow upstream.

**Decision.** The forks are public, live under the project's organisation and branch from upstream
`main`. On each upstream release, the patch stack is rebuilt on the release tag and tagged
`v<release>-puddle.N`. Puddle pins one tag exactly. A fix that matters goes into the fork, not into
a workaround.

**Consequences.** The forks are open source, which also meets the kernel's GPL source obligation.
Each upstream release costs a rebase. `deny.toml` allows git dependencies only from the forks.

**Where:** the pinned fork tag in the root `Cargo.toml`, and `deny.toml`.

### 9.1.4 The VMs stop with Puddle, and the sandbox and its root disk survive

**Status:** accepted, built.

**Context.** A VM that outlived Puddle would run with no proxy behind it. Reinstalling the tools in
a workspace after every restart of the app was not acceptable either.

**Options considered.**

- VMs that keep running in the background.
- VMs that stop with Puddle and are rebuilt at the next start, which loses the root disk.
- VMs that stop with Puddle, while the sandbox is kept and taken over at the next start.

**Decision.** Quitting Puddle trims and stops every VM. On Windows a kill-on-close job covers a
crash, and the next start reconciles leftovers. Puddle keeps the sandbox and its root disk. Each
workspace's route endpoint is the same at every run, so the next run takes over the stopped sandbox
instead of rebuilding it. Only an image change or an explicit reset loses the root disk, and neither
ever loses the volume.

**Consequences.** No VM runs without its proxy. Tools installed on the root disk survive restarts of
the app and of the computer.

**Where:** `crates/puddle-lifecycle`, the module docs of `crates/puddle-host/src/workspaces.rs`;
sections 6.6 and 6.7.

### 9.1.5 Fixed memory, a CPU default with a per-workspace slider

**Status:** accepted, built, except memory reclaim.

**Context.** msb gives a VM a fixed memory size, and returning unused guest memory to Windows needs
work in libkrun. A low CPU default made builds slow, and a hard upper limit did not fit large
computers.

**Options considered.** Host-sized memory defaults with active memory reclaim now, fixed memory for
the first versions, a fixed CPU count, or a higher CPU default with a slider at creation.

**Decision.** Each workspace has a fixed memory size, 8 GiB by default. Active memory reclaim waits
until after the first versions. A workspace gets four vCPUs by default, fewer on a computer with
fewer cores. A slider at creation goes up to a global maximum, which defaults to the computer's core
count and has no hard cap.

**Consequences.** Several workspaces at once can commit more memory than they use. Section 11 lists
this risk.

**Where:** `crates/puddle-types/src/memory.rs`, `crates/puddle-types/src/cpus.rs`, and
`max_cpus_on` in `crates/puddle-settings/src/global.rs`.

### 9.1.6 Kubernetes Services are not supported, and Puddle warns

**Status:** accepted, built.

**Context.** kind, k3d and minikube start in a workspace, but Services do not route. The shared
guest kernel lacks the netfilter and IPVS pieces that `kube-proxy` needs, and an image cannot bring
its own kernel.

**Options considered.** Change the configuration of the runtime's kernel, build Puddle's own
kernel, or document the limit and warn.

**Decision.** Puddle documents the limit and warns when the boot finds those tools. A kernel change
stays possible later.

**Where:** `crates/puddle-host/src/kubernetes.rs`; [docs/kubernetes.md](../kubernetes.md).

## 9.2 Network and rules

### 9.2.1 Puddle's own proxy is the only way out

**Status:** accepted, built.

**Context and options.** A runtime's built-in egress filter decides per domain at best. Puddle
needs a decision per request, a question to the user for an unknown host, a credential per request
and an audit record per connection.

**Decision.** The VM has no network device. The guest agent carries every connection over vsock to
Puddle's proxy, which decides it. The route a connection arrives on identifies the workspace. The
proxy decides a name before it looks the name up, and checks the resolved address again.

**Where:** section 4.2; `crates/puddle-proxy`, `crates/puddle-agent`, `crates/puddle-netpolicy`.

### 9.2.2 An unknown host is refused at once and waits for the user, and requests never expire

**Status:** accepted, built.

**Context.** A request that no rule covers needs the user's answer, which can take minutes or days.

**Options considered.** Hold the connection open until the user answers, refuse at once with a
clear message, or let pending requests expire after some days.

**Decision.** The connection gets an immediate `403` that names the pending request and how to
allow it. The request waits in the Inbox until the user allows, denies or dismisses it. It never
expires by age, only when its workspace is deleted. Holding connections open remains an option for
a fast-approve view or an automatic judge, and neither exists.

**Consequences.** Tools fail fast, and the user retries after approving. A tool that does not retry
needs a second run.

**Where:** `crates/puddle-proxy/src/proxy/admit.rs`, `crates/puddle-store/src/pending.rs`;
section 6.3.

### 9.2.3 Puddle denies nothing on its own

**Status:** accepted, built.

**Context.** Puddle cannot know which hosts a project needs, and users switch off a sandbox that
guesses wrong.

**Options considered.** Ship a default deny list of trackers and telemetry, or deny nothing and
ask.

**Decision.** Puddle refuses nothing by its own judgement, and an unknown host becomes a question.
Lists that block, such as a tracker list, ship as built-in rule sets that stay off until the user
switches them on. Puddle's own endpoints and local addresses are the exceptions (9.2.6).

**Where:** [principles](../principles.md), 2; `crates/puddle-store/src/catalogue.rs`.

### 9.2.4 One rule list with an explicit precedence

**Status:** accepted, built for the simple list. Nested rule sets and the rest of the rules rewrite
come later.

**Context.** Rules used to decide by a hidden order: specificity, workspace over global, deny over
allow, and sets that filled gaps. The screen could not answer "why was this allowed".

**Options considered.** Keep the implicit order and explain it, rank the rules of a rule set like
free-standing rules, or put an explicit precedence on every rule.

**Decision.** Every rule has a precedence from 1 to 9, 5 by default. The highest matching
precedence wins, even over a more specific rule. Built-in and System managed entries rank below
every user rule. Specificity only breaks ties.

**Consequences.** The rule list alone explains each decision. Warnings for overlapping rules at one
precedence, and a marker on a rule that a higher one fully covers, come with the rules rewrite and
are not built. See [ADR 0007, one rule list](../adr/0007-one-rule-list.md).

**Where:** `crates/puddle-services/src/wire/rules.rs`, `crates/puddle-store`.

### 9.2.5 System managed hosts follow the user's own choices

**Status:** accepted, built.

**Context.** Some features need hosts allowed, such as the editor server's downloads or an
editor's extension host for direct SSH. A blanket "VS Code" set would allow Microsoft's hosts for
users who never chose Microsoft's server.

**Options considered.** A built-in set per tool that the user switches on, or allows derived from
the settings, each shown with its reason.

**Decision.** A read-only "System managed" category is derived from the settings at start and after
every change. It allows Microsoft's server hosts only when the user chose that server and consented
to its terms, Open VSX for the bundled server, and each editor's hosts only when direct SSH is on
for that editor. The Rules screen lists each host with its reason.

**Where:** `crates/puddle-api/src/system_managed.rs`, `crates/puddle-store/src/store/sets/`.

### 9.2.6 Local destinations are allowed per category, and only by rules

**Status:** accepted, built.

**Context.** A workspace that reaches the host, the local network or a cloud metadata address may
be doing what the user intended, such as using a local database, or it may be an attack.

**Options considered.** Block local addresses for good, one "allow local network" switch, or a
switch per category that only permits.

**Decision.** Each category has one toggle, global with a per-workspace override, and all are off by
default. The categories are loopback, private network, link-local, metadata, special and company
network. A toggle only permits, and each local destination still needs an allow rule or an
approval. A wildcard rule does not reach a local address unless a separate setting allows it.
Puddle's own endpoints are not a category, and no toggle reaches them.

**Consequences.** Nothing on the local network opens up silently, also not through names such as
`nip.io` that map to any address.

**Where:** `crates/puddle-types/src/local.rs`, `crates/puddle-netpolicy/src/access.rs`,
`crates/puddle-netpolicy/src/endpoints.rs`.

### 9.2.7 Creating a workspace allows the hosts of its repositories

**Status:** accepted, built.

**Context.** The create step clones at its end. With no rule for the Git host, a new user's first
create failed with "could not clone" and needed an approval and a second try.

**Options considered.** Keep the failure, or treat the create as the approval.

**Decision.** The create form names the hosts it will allow for this workspace. Creating the
workspace grants them as visible rules, marked as made by the create. If a deny rule covers one of
the hosts, the create is blocked instead, because the create never overrides a deny. A repository
added to a workspace later goes through the Inbox like any new host.

**Where:** `crates/puddle-services/src/wire/repository_hosts.rs`.

### 9.2.8 Three interception modes decide which HTTPS hosts are decrypted

**Status:** accepted, built.

**Context.** Decrypting a host lets rules see methods and paths, but a tool with its own trust
store or certificate pinning fails on first contact.

**Options considered.** Decrypt only the hosts Puddle must, which are those with credentials,
secrets or logins. Decrypt everything. Or take a middle way with a pass-through list.

**Decision.** A global setting with a per-workspace override picks one of three modes. Puddle
decrypts every host, every host except a curated pass-through list, or only the hosts it has a
reason to read. The user picks in the first-run flow, where the middle mode is preselected. An
install that has not chosen keeps "only known hosts". When a tool refuses Puddle's certificate,
Puddle passes that host through for 12 hours and puts it on a Learned list, where the user can make
the exception permanent. Hosts with a credential are always decrypted.

**Consequences.** The curated list ships empty and fills from what users learn, so until then the
middle mode behaves like "every host".

**Where:** `crates/puddle-types/src/interception.rs`, `crates/puddle-proxy/src/terminate/intercept.rs`.

### 9.2.9 One CA per workspace, in memory, without name constraints

**Status:** accepted, built.

**Context.** Decrypting needs a certificate the guest trusts. A CA limited by name constraints
would need replacing whenever the decrypt set grows.

**Options considered.** A name-constrained CA per workspace, or an unconstrained CA per workspace
whose key never leaves the host's memory.

**Decision.** Each workspace gets its own CA. Puddle makes it in memory and never writes or exports
it. It has path length 0 and no name constraint. The decrypt set decides what is decrypted, and it
updates in a running workspace without a restart. A credential or secret can be bound to any host
name, including a self-hosted Git server, and the screen says that Puddle will decrypt that host.

**Consequences.** The guest's own certificate checks no longer catch a leaf for a host outside the
decrypt set, so Puddle's own checks are the guard. A leaked key could impersonate any name, but
only to that one workspace.

**Where:** `crates/puddle-ca/src/authority.rs`, `crates/puddle-proxy/src/terminate`.

### 9.2.10 Reserved `.invalid` names are answered at once

**Status:** accepted, built.

**Context.** Tests need names that never resolve. Real lookups of made-up names are slow and can
reach a private DNS server.

**Decision.** Following RFC 6761, Puddle never looks up a name under `.invalid` and fails it at
once. Tests use `.invalid` for fake names.

**Where:** `crates/puddle-proxy/src/destination.rs`.

## 9.3 Credentials, logins and Git

### 9.3.1 Credentials stay on the host and are added on the way out

**Status:** accepted, built.

**Context.** Any process in the workspace can read anything in the workspace, and that includes an
agent that was prompt-injected.

**Options considered.** Put credentials in the guest, through Git credential helpers or environment
variables, or keep them on the host and add them in the proxy.

**Decision.** The proxy decrypts only the hosts that need a credential and adds it per request. A
secret variable reaches the guest only as a stand-in. The proxy also swaps stand-ins back out of
answers, so a service that echoes a real secret does not leak it into the workspace. Where a tool
checks the shape of a token, such as its prefix, length or checksum, the stand-in keeps that shape.

**Consequences.** A credential the workspace never held cannot be stolen from it. The principle
that follows is that a real credential never reaches a workspace by any route Puddle can see.

**Where:** `crates/puddle-inject`, `crates/puddle-proxy/src/terminate/pipeline.rs`,
`crates/puddle-secrets`.

### 9.3.2 Login capture fails closed

**Status:** accepted, built. Supersedes the fail-open rule.

**Context.** A login made inside a workspace, for example by Claude Code or `gh auth login`, ends
with a token answer through the proxy. Sometimes capture cannot keep the token, because the store
is unavailable, Puddle cannot read the answer or the token is bound to a key. Puddle must then
either pass the answer or fail the login.

**Options considered.** Fail open, which lets the real token through and tells the user afterwards
and was the first rule. Or fail closed, which fails the login.

**Decision.** The login fails with a `502` that names the reason, Puddle drops the real answer, and
the user gets a notice. This includes an answer with a credential-like field that the service's
profile does not name. A UUID in such a field counts as an identifier, not a credential. The notice
and the log name the field and never the value.

**Where:** [ADR 0009](../adr/0009-login-capture-fails-closed.md) and the superseded
[fail-open record](../adr/0007-login-capture-fails-open.md); `crates/puddle-logins/src/logins/capture.rs`.

### 9.3.3 Conservative detection of unknown tokens, with a choice per field

**Status:** accepted, not built yet.

**Context.** Fail-closed capture blocks a whole login when a known service adds one token field
that Puddle has no entry for. Services without a capture profile are not decrypted at all, so their
tokens land in the workspace unseen. Every service signs in its own way, so a fixed list cannot keep
up, and blocking every unknown token would break many logins.

**Options considered.**

- Keep blocking, and fix each profile when it breaks.
- Replace every token-like field with a stand-in through a generic detector.
- Let unknown tokens through with a warning, which undoes fail-closed.
- A per-service switch that lets new fields through.

**Decision.** Puddle gets heuristics for what a token is, and they are very conservative on hosts
it has no profile for. For each field it detects, the user chooses to deny it, to approve it with a
stand-in while Puddle keeps the real value, or to approve it and let the value through unchanged.

**Consequences.** Today the code does what 9.3.2 says. An unnamed token in a profiled service's
answer fails the login. Tokens in other answers are only observed, with a warning that names the
kind of token and never the value, and nothing changes. The choice per field adds a decision the
user makes once per field, recorded like a rule.

**Where today:** `holds_unnamed_token` in `crates/puddle-logins/src/logins/refusal.rs`,
`crates/puddle-proxy/src/terminate/stand_in/scan.rs`.

### 9.3.4 Identities are first-class, with pull and push switches per repository

**Status:** accepted, built.

**Context.** A developer has several Git accounts, and a workspace may work on repositories of
several owners. Limiting what a token can reach is mainly the token's job, but an agent should not
push to an arbitrary repository the token happens to reach.

**Options considered.**

- One identity per workspace.
- Several identities per workspace, each covering named owners.
- No repository list in Puddle, so only the token's scope limits access.
- A push list.
- A push list and a pull list.

**Decision.** Identities have their own screen, and a workspace can have several. Each one covers
named owners or organisations on a host, or the rest of the host. Puddle refuses overlapping
coverage in one workspace. Each workspace has a repository table with a Pull and a Push switch per
repository. Two more switches apply to the whole workspace. "Only push to listed repositories" is on
by default. "Only pull from listed repositories" is off by default, so a fetch reaches whatever the
token can read. A request that no identity covers goes out without a credential, so public clones
need no sign-in.

**Consequences.** The push list covers Git pushes over HTTPS and SSH, not a service's REST API. A
user who wants to refuse API writes can add a method and path rule. When the workspace pushes to a
repository it just created or forked, Puddle refuses with a notice that says why and offers "Allow
push". Puddle does not parse each Git platform's API to list new repositories automatically.

**Where:** `crates/puddle-store/src/workspace_git.rs`, `crates/puddle-store/src/identity.rs`,
`crates/puddle-inject/src/injector.rs`.

### 9.3.5 Git over SSH ends at Puddle's proxy

**Status:** accepted, built.

**Context.** At first Puddle refused Git over SSH outright, with a clear message, to keep the
first version HTTPS only. Many developers use SSH remotes, and a key in the guest could be copied.

**Options considered.**

- Refuse SSH.
- Let SSH through to any host, with a key in the guest.
- A filtered SSH agent for all SSH hosts.
- Puddle acts as the Git host's SSH server for the hosts it serves.

**Decision.** For a Git host Puddle serves, the proxy answers as the SSH server. It reads each
upload or receive command with one strict grammar, applies the same pull and push lists as over
HTTPS, and reaches the real host with the identity's credential. The rules decide SSH to any other
name like every other connection. The guest never holds a key. Per-host pass-through with a
filtered agent stays a later option.

**Where:** `crates/puddle-proxy/src/ssh_git/mod.rs`.

### 9.3.6 Several repositories per workspace, and raw git always works

**Status:** accepted, built.

**Context.** A workspace used to have one repository address. Developers and agents clone more
repositories by hand. When a feature refuses because Puddle did not set something up, the sandbox
caused the failure.

**Options considered.** One repository per workspace, or a list of managed repositories with
anything else on the volume left alone.

**Decision.** A workspace has zero or more managed repositories. Each is cloned into its own
folder, and each workspace has a start folder. Puddle discovers the checkouts from the volume. The
user can adopt any checkout that Puddle did not create, and Puddle never gates it.

**Where:** `repositories` in `crates/puddle-services/src/workspaces.rs`,
`crates/puddle-workspace/src/checkouts.rs`.

### 9.3.7 Where secret values are kept

**Status:** accepted, built for the desktop. The file vault is for the dormant headless mode.

**Context.** Secrets need a store that survives restarts and stays out of the data folder. A
server without a desktop session has no usable OS credential store.

**Options considered.** Always the OS credential store, always an encrypted file, or a choice by
how Puddle is started.

**Decision.** The desktop uses the OS credential store. A host started headless defaults to an
encrypted file vault, whose key comes from a system credential. Puddle records the choice at the
first start and never switches it silently. A command moves values between stores.

**Where:** `keyring_store`, `file_vault` and `migrate` in `crates/puddle-secrets`, and
`secret_setup` in `crates/puddle-host/src/host.rs`.

## 9.4 Storage and data

### 9.4.1 A named disk volume per workspace

**Status:** accepted, built.

**Context.** The first plan bind-mounted a Windows folder into the VM. On msb that was broken,
because renames failed over virtiofs on NTFS, and it was 20 to 26 times slower than native. A
guest-local ext4 volume was as fast as an owned disk.

**Options considered.** A Windows folder shared into the VM, a copy of a host checkout, or a named
volume that the VM clones into.

**Decision.** Each workspace keeps its work on its own named volume `ws-<id>`. Code gets in by a
clone inside the VM through the proxy. The volume outlives every sandbox. Deleting a workspace is a
separate act, and Puddle first lists uncommitted changes, unpushed commits and stashes. Windows has
no live access to the tree.

**Consequences.** Builds are fast and file semantics are correct. Files reach Windows only through
Git, the editor or a copy. See [ADR 0006](../adr/0006-workspace-storage.md).

**Where:** `crates/puddle-workspace`.

### 9.4.2 Nested Docker on its own disk

**Status:** accepted, built.

**Decision.** Docker's data inside a workspace lives on a separate 20 GiB ext4 disk, not on the
layered root disk. Image layers then do not fill the root disk, and Docker gets a real file system.

**Where:** `crates/puddle-host/src/boot.rs`.

### 9.4.3 Git settings that survive a power cut

**Status:** accepted, built.

**Context.** A VM killed mid-write, by a power cut or a crash, can leave Git's index corrupt.

**Options considered.**

- Git's default, which loses the newest commits.
- `core.fsync=committed`, which makes bulk adds slow.
- `committed` with batch flushing, which left corrupt indexes in tests.
- `core.fsync=added` with batch flushing.

**Decision.** Workspace repositories use `core.fsync=added` and `core.fsyncMethod=batch`. In the
power-cut runs it was the only setting that never lost the index, at about 12 % more commit time.
A repair at boot stays as a second line of defence.

**Where:** `crates/puddle-boot/src/plan.rs`.

### 9.4.4 SQLite, with audit kept for a number of days

**Status:** accepted, built.

**Context.** Rules, requests and the audit log live in one local database. On a large host the
audit log could outgrow it.

**Options considered.** Move to a database server, cap the audit log per workspace, or count
retention in days and show its size.

**Decision.** SQLite stays. Audit retention is counted in days, 90 by default, and Puddle reports the
table's size. There is no per-workspace cap, because a hostile workspace could flood its own
records out.

**Where:** `crates/puddle-store`, `crates/puddle-store/src/store/audit_retention.rs`.

### 9.4.5 Backup and restore without secrets

**Status:** accepted, built.

**Decision.** The user backs up and restores from Settings, and the first-run setup offers an
import. A backup holds the database, the settings and the workspace list. Secrets and stored logins
stay in the OS credential store and are not in the backup, and the backup has no password. A
restore keeps a safety copy of what it replaces. An option to also export secrets, with a mandatory
strong password, may come later.

**Where:** `crates/puddle-services/src/backup.rs`, `crates/puddle/src/cmd/backup.rs`.

### 9.4.6 A generated id identifies, and names are only shown

**Status:** accepted, built.

**Context.** Using the typed workspace name as a key put user input into host names, volume names,
data folders and API paths.

**Decision.** Puddle generates a workspace's id at creation from random bits. The id is never
reused and never derived from the name. Every identifying use takes the id: the host name label,
the volume, the data folders, the API paths and the audit keys. The display name can change and
keys nothing. The rule covers every string a user types, not only the workspace name.

**Where:** `crates/puddle-services/src/workspaces.rs`, `crates/puddle-types/src/name.rs`.

## 9.5 The workspace experience

### 9.5.1 No base image, and a session user with sudo

**Status:** accepted, built.

**Decision.** A workspace boots the team's own devcontainer image, and the boot hook adds what
Puddle needs ([ADR 0005](../adr/0005-no-base-image.md)). Sessions run as `agent`, a plain user
with passwordless `sudo` ([ADR 0008](../adr/0008-non-root-session-user.md)).

### 9.5.2 The browser editor runs the bundled server by default, and Microsoft's after consent

**Status:** accepted, built.

**Context.** Microsoft's VS Code server gives the full Marketplace, with extensions such as C# Dev
Kit and Pylance, but it has its own licence and Puddle may not ship it.

**Options considered.** Only the open-source server, only Microsoft's, or the open-source server by
default and Microsoft's on the user's consent.

**Decision.** The bundled open-source server runs by default. One popup offers Microsoft's server,
links its terms and says that the user downloads it from Microsoft. On consent Puddle starts it and
records the consent with the version of the terms. Puddle never ships, caches or patches
Microsoft's server, and it recommends or installs no extensions.

**Where:** `crates/puddle-settings/src/global.rs`, `crates/puddle-settings/src/consent.rs`,
`crates/puddle-agent/src/editor.rs`.

### 9.5.3 Desktop editors attach through Puddle's own SSH config file

**Status:** accepted, built.

**Decision.** Puddle writes its host entries to a file of its own and adds one `Include` line to
the user's `~/.ssh/config`. It changes nothing else in that file. In an image whose `ssh_config`
does not read the drop-in folder, Puddle adds the `Include` line at the top, with a comment that
says Puddle added it.

**Where:** `crates/puddle-host/src/ssh_config.rs`, `crates/puddle-types/src/merge/sshconfig.rs`.

### 9.5.4 Managed tools with mise, off in the first release

**Status:** accepted, dormant.

**Decision.** Workspaces get mise, managed from a Tools card. The guest downloads mise instead of
Puddle bundling it, and a host-wide switch removes the whole managed layer. The first release ships
it switched off by a cargo feature. The code stays compiled, and a CI step checks that the shipped
build shows nothing of it.

**Open.** Turning the switch off must also remove mise from existing workspaces, not only from new
ones. How cleanly that can be done is not settled.

**Where:** feature `mise` in `crates/puddle-settings/Cargo.toml`, and `crates/puddle/Cargo.toml`.

## 9.6 The desktop app

### 9.6.1 Rust, Tauri, Svelte and a generated API contract

**Status:** accepted, built.

**Decision.** See section 4.2 and [ADR 0001](../adr/0001-frontend-stack.md),
[0002](../adr/0002-wire-format-and-types.md), [0003](../adr/0003-product-frontend.md) and
[0004](../adr/0004-api-contract.md). Angular was ruled out. The product's screens outgrew a
server-rendered UI. An OpenAPI contract generated from the Rust handlers replaced `ts-rs`.

### 9.6.2 Close to the tray

**Status:** accepted, built.

**Decision.** Closing the window keeps Puddle running in the tray, so workspaces keep working. Quit
stops everything. A setting makes the close button quit instead.

**Where:** `CloseBehaviour` in `crates/puddle-settings/src/values.rs`.

### 9.6.3 Settings grouped by what they reach

**Status:** accepted, not built yet.

**Context.** Settings come in three kinds. Application settings affect only Puddle on this
computer. Starting values are copied into new workspaces. Policies reach workspaces that already
exist. The pages mixed the three kinds, and Git and SSH sat on the editor page although they are
not editor settings.

**Options considered.** Three headings with the pages under them, six topic pages with a badge per
setting, or no change.

**Decision.** The settings list gets three headings: Puddle, defaults for new workspaces, and rules
for all workspaces. Each page opens with a sentence that names its kind. Git and SSH get a page of
their own. The disk-space warning is an application setting. Custom editor settings follow as a
separate feature.

**Consequences.** Today Settings has six topic pages: Appearance, Notifications, Workspaces,
Network, Editor and This computer. Git and SSH are on the Editor page.

**Where today:** `ui/src/lib/settings/pages.ts`.

### 9.6.4 A per-user MSI, restyled, signed later

**Status:** accepted. The per-user MSI is built. The restyle and signing are not built yet.

**Context.** Developers often have no administrator rights. The installer runs once per computer,
and the planned updater runs the MSI without its screens.

**Options considered.**

- A per-machine or a per-user install.
- A classic MSI wizard with Puddle's look.
- A WiX bootstrapper with a theme.
- Puddle's own setup program.
- Another installer format, such as NSIS or MSIX.

**Decision.** A per-user MSI that needs no administrator rights and installs under the user's local
programs folder. For the first stable version it stays the classic Windows wizard, restyled. The
restyle means Puddle's own artwork and banner instead of WiX's default, fewer screens with a
"default setup" and a "custom setup" path, plain steps, and the install log in a place the user can
find when something goes wrong. A custom shell would tie the installer to one frontend, and the
classic MSI keeps every option open. Code signing comes with the first stable version, and until
then the MSI is unsigned.

**Consequences.** Silent installs, upgrades and the updater path stay unchanged. Today the MSI uses
WiX's stock install-folder dialogs and sets no artwork.

**Where:** `crates/puddle-app/wix/main.wxs`, `crates/puddle-app/tauri.conf.json`.

### 9.6.5 The window's web view is locked down

**Status:** accepted, built.

**Decision.** The content security policy allows scripts and fetches only from Puddle's own
origin. It allows inline `<style>` elements for the terminal emulator only, and keeps `style-src`
itself at `'self'`. A gate rejects raw HTML insertion in the UI, which is the precondition that
would make inline styles dangerous. On Windows, Puddle switches off WebView2's crash-report upload.

**Where:** `crates/puddle-api/src/ui.rs`, `crates/puddle-app/src/webview_environment.rs`.

### 9.6.6 Puddle's own development certificate

**Status:** accepted, built.

**Decision.** Puddle makes its own localhost certificate, with one trust dialog. It does not reuse
an existing .NET development certificate, because reuse would need an export of .NET's key.

**Where:** `crates/puddle-certs/src/devcert`.

### 9.6.7 English only, WCAG 2.2 AA

**Status:** accepted, built.

**Decision.** The UI is English only for now, with dates and numbers in the system's locale. The
code does not build sentences by concatenation, so translation stays possible. WCAG 2.2 AA is the
pass-or-fail bar, checked with axe in both themes, keyboard-only tests, contrast, target size and
reduced motion. Puddle follows AAA criteria as guidance where they help every user.

**Where:** `ui/e2e`; section 8.10.

## 9.7 Scope, licence and delivery

### 9.7.1 No remote serving in the first release

**Status:** accepted, dormant.

**Decision.** `puddle serve` runs the host without a window, for browsers on other devices, with an
owner account and invites. It is built, but a cargo feature switches it off in the first release.
Without the feature the command is unknown and the usage text does not mention it. No code was
deleted.

**Where:** feature `serve` in `crates/puddle/Cargo.toml`; [serve.md](../serve.md).

### 9.7.2 AGPL-3.0-or-later, with a contributor licence agreement

**Status:** accepted.

**Options considered.** MIT, GPL, AGPL, a source-available licence, or dual licensing.

**Decision.** Puddle is open source under AGPL-3.0-or-later, chosen for its network clause. Whoever
offers a modified Puddle as a service must offer its source. A contributor licence agreement keeps
the option to relicense. There is no dual licensing for now.

**Where:** `LICENSE`, `CLA.md`.

### 9.7.3 Pull requests, a merge queue, squash merges

**Status:** accepted, built.

**Context.** Coding agents write most of the code and one maintainer reviews it, so the guarantee
must come from gates that run the same way for every change.

**Options considered.** Direct pushes, pull requests that run every test, or a merge queue with
quick tests on the pull request and the full set on the queue.

**Decision.** Every change reaches `develop` through a pull request. The merge queue tests the
merged tree and squashes it in. A release goes from `develop` to `main` with a merge commit.

**Where:** `merge_group` in `.github/workflows/ci.yml`; [STANDARDS.md](../STANDARDS.md), section 3.

### 9.7.4 Synthetic tests gate, and real tools are a radar

**Status:** accepted, built.

**Context.** Tests against real registries and tools drift with the internet and fail for reasons
outside the change.

**Decision.** The gate is deterministic synthetic tests. They use local servers and traffic shaped
like real tools at their widest. Real tools against real registries run as a non-blocking radar, on
demand and on a schedule, and each radar failure becomes a new synthetic case.

**Where:** `crates/puddle-e2e/tests/transparency.rs`, `.github/workflows/full-test.yml`; section 8.8.

### 9.7.5 Coverage counts shipped code only

**Status:** accepted, built.

**Decision.** Unit tests live in a sibling `<module>/tests.rs`, never inline. Test code is then
never in the coverage totals, and moving a file does not change the number. The totals leave out
test-only crates, and a gate fails when a crate is neither shipped nor listed as test-only.

**Where:** `scripts/coverage-crates.py`; [STANDARDS.md](../STANDARDS.md), "Testing".

### 9.7.6 Not chosen for now

- An automatic judge for pending requests. It would cut down manual approvals, but the code has no
  placeholder for it until its approval flow is designed.
- Windows access to a workspace's live files, as a drive or a share. This is a later, optional
  feature.
- Memory reclaim and a host-sized memory default (9.1.5).
