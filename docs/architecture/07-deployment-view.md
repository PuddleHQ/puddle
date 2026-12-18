# 7. Deployment view

This page says what gets installed where, what runs on which machine and what Puddle writes to disk.
It ends with the build that turns a commit into a tested installer. Paths are relative to the
repository root, except paths on the user's computer or in the guest.

## 7.1 One computer, one process, many VMs

Puddle has no server side. Everything runs on the developer's computer, under the developer's own
account, with no administrator rights and no service.

```mermaid
flowchart TB
    subgraph pc [Developer's computer, user account]
        subgraph install [Install folder]
            shell[puddle-app.exe<br/>shell + host]
            cli["bin/puddle.exe<br/>command line, ssh-bridge"]
            rtf["runtime/<br/>msb, libkrunfw, puddle-agent, code-server"]
        end
        subgraph data [Data folder]
            db[(puddle.db)]
            files["settings/, workspaces.json, api.json,<br/>front/, ssh/, logs/, crashes/, webview/"]
            share["guest-share/puddle/"]
            msbhome["msb/<br/>sandboxes, root disks, volumes, images"]
        end
        proc((Puddle process))
        vmp((msb VM process<br/>one per running workspace))
        os[(OS credential store,<br/>certificate store)]
    end
    subgraph vm [Workspace microVM]
        mounts["/puddle/: agent, boot.sh, code-server"]
        ws["/workspace: the volume"]
    end

    shell --> proc
    proc -- "starts, stops" --> vmp
    vmp --> vm
    proc --> db & files & os
    rtf -. "copied at start" .-> share
    share -. "mounted read-only" .-> mounts
    msbhome -. "disks" .-> ws
```

| Node                      | What runs there                                                                                                                                                                                                                                                                                       | Code                                                                      |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| **Puddle process**        | The Tauri shell, the host with its store, proxy, API, front and SSH endpoints, and every Puddle thread. An OS file lock allows one per data folder. The user starts it, or it starts at sign-in. A setting decides whether closing the window quits it or leaves it running in the tray (`crates/puddle-app/src/desktop.rs`). | `crates/puddle-app`, `crates/puddle-host`, `crates/puddle-fs/src/lock.rs` |
| **msb VM processes**      | The bundled runtime runs one process per running sandbox, which hosts the VM through WHP on Windows or KVM on Linux. On Windows they sit in Puddle's kill-on-close job. On Linux the runtime's parent watchdog ends them with Puddle.                                                                  | `crates/puddle-compute-msb`, `crates/puddle-lifecycle/src/job.rs`         |
| **Workspace microVM**     | The workspace's image, Puddle's boot hook, the guest agent and the editor server. It has no network device, and vsock is its only link to the host.                                                                                                                                                  | `crates/puddle-boot`, `crates/puddle-agent`                               |
| **`puddle` command line** | Short-lived. `doctor`, `backup`, `audit`, `user` and `secrets` work on the data folder. `ssh-bridge` is the SSH `ProxyCommand` that desktop editors start.                                                                                                                                            | `crates/puddle`                                                           |

Puddle installs no Windows service and no system daemon. Nothing of Puddle runs while the user is
signed out, and nothing needs elevation. The only machine-wide prerequisite is the hypervisor, as
7.2 and 7.3 describe.

## 7.2 Windows

Windows is the first supported host.

**Installer.** `ci/build-msi.sh` builds a per-user MSI, `Puddle_<version>_x64_en-US.msi`, from the
WiX template `crates/puddle-app/wix/main.wxs`. The MSI:

- installs into `%LOCALAPPDATA%\Programs\Puddle` with `InstallScope="perUser"`, so it asks for no
  administrator rights, and adds a Start menu shortcut, no desktop shortcut and no change to `PATH`;
- carries `puddle-app.exe`, the command line as `bin\puddle-<target>.exe` and the `runtime\` folder
  of 7.4;
- refuses to install or upgrade while `puddle-app.exe` or `msb.exe` runs, and asks the user to quit
  Puddle from its tray icon;
- stops before any change, with one sentence, while a per-machine Puddle (`ALLUSERS=1`, an IT
  deployment) is registered: only an administrator can remove it (`PuddleMachineScan` reads the
  UpgradeCode under `HKLM\SOFTWARE\Classes\Installer\UpgradeCodes`), so a standard user would
  otherwise meet error 1310 or a password prompt;
- upgrades in place through `MajorUpgrade` and refuses a downgrade;
- needs the WebView2 runtime and fails with a message when it is missing, because it ships no
  bootstrapper (`webviewInstallMode: skip` in `crates/puddle-app/tauri.conf.json`);
- removes the start-at-sign-in entry on uninstall and never touches the data folder.

The MSI is not signed yet. No workflow or script signs it.

**What Windows gives Puddle.**

| Need                      | From                                                                                                        | Code                                           |
| ------------------------- | ----------------------------------------------------------------------------------------------------------- | ---------------------------------------------- |
| Hypervisor                | Windows Hypervisor Platform, probed with `WHvGetCapability`                                                 | `crates/puddle-doctor/src/sys/windows.rs`      |
| Window                    | WebView2, with an environment of Puddle's own that never uploads crash dumps                                | `crates/puddle-app/src/webview_environment.rs` |
| Secrets                   | Windows Credential Manager, `gh`, Git Credential Manager                                                    | `crates/puddle-secrets`                        |
| Company proxy and sign-in | WinINet and WinHTTP settings, PAC and WPAD, policy; SSPI for Negotiate and NTLM                             | `crates/puddle-upstream`                       |
| Company roots             | The `Root` and `CA` stores: the roots an administrator or the user added, minus the disallowed ones         | `crates/puddle-certs/src/store.rs`             |
| Owner-only endpoints      | Named pipes `\\.\pipe\puddle-<install id>-<workspace>` with an access list that holds only the current user | `crates/puddle-ipc`                            |
| VMs die with Puddle       | A kill-on-close job object                                                                                  | `crates/puddle-lifecycle/src/job.rs`           |
| No crash dumps            | Windows Error Reporting excludes Puddle's executables                                                       | `crates/puddle-no-dump`                        |

## 7.3 Linux and macOS

CI builds and tests **Linux** on every pull request, with unit tests and with the VM tests on KVM
runners. No Linux package is built yet, and the repository's build scripts make no `.deb`, `.rpm` or
AppImage. Linux hosts are planned for a later release (`README.md`). The code paths exist already:
KVM through `/dev/kvm`, owner-only Unix sockets with mode `0600` in a `0700` folder, the Secret
Service for the credential store, proxy settings from the environment, and the runtime's parent
watchdog in place of the job object. Two pieces are Windows-only so far. Puddle reads company roots
from the system only on Windows, and the snapshot is empty on other hosts
(`crates/puddle-certs/src/lib.rs`). It also adds the development certificate to the user's trust
store only on Windows (7.5).

**macOS** is kept possible and is not supported. The runtime's file table has a macOS row, `msb`
and `libkrunfw.5.dylib` (`crates/puddle-runtime/src/platform.rs`), but no runtime folder is built for
it, and `puddle doctor` reports the hypervisor check as not supported yet
(`crates/puddle-doctor/src/diagnose.rs`). A `macos.yml` workflow runs only the doctor's
macOS-specific tests.

## 7.4 The bundled runtime and the guest files

The install folder's `runtime/` holds everything the VMs need, pinned at build time.

| File                               | What it is                                                     | Where it goes                                                                    |
| ---------------------------------- | -------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| `msb.exe` / `msb`                  | The microVM runtime, from Puddle's public fork of microsandbox | Run from the install folder, never unpacked                                      |
| `libkrunfw.dll` / `libkrunfw.so.5` | The guest kernel as a library, from Puddle's fork of libkrunfw | Beside `msb`                                                                     |
| `puddle-agent`                     | The guest agent, a static Linux (musl) program                 | Copied to the guest share at every host start, mounted at `/puddle/puddle-agent` |
| `code-server/`                     | The open-source browser editor server: `code-server.tar.zst` (one archive of about 5900 files) and `code-server.json` | Unpacked into the guest share at the first start after an install or an update that brings another archive, mounted read-only at `/puddle/code-server` |
| Licences and third-party notices   | What the bundled programs require                              | Stay in the install folder                                                       |

code-server travels as one archive because Windows Installer and the virus scanner pay per file at every
install and update: with the tree in the package an update took about 170 s on a machine with Defender on,
90 s of it spent checking the old files. The host unpacks the archive in the background into
`code-server.partial` and renames it into place; the archive's SHA-256 in `code-server.json` is the key, so an
update with the same archive unpacks nothing. The unpack starts when the program starts, so it runs while the
first-run steps are on screen; one thread reads the archive and two to eight write the files at once, because the
scanner charges per written file (about 27 s with Defender on a 4-core runner, 7 s with it off). A workspace start
that comes sooner waits for it and shows "Preparing the editor".
The unpacked folder is a cache in the data folder: a plain uninstall keeps it with the data, "remove everything"
deletes it. A development run's `PUDDLE_CODE_SERVER_DIR` names a plain folder, which is linked or copied as before.

At every start `crates/puddle-runtime` checks that `msb` is exactly the version Puddle was built
for. It also checks that the SHA-256 of `msb` and of the firmware library match the pinned values in
`ci/msb-runtime.sha256`. On Linux it hashes the copy of the library that msb loads. It refuses a
missing firmware file, and a build without those pins fails. Puddle ignores the user's own `MSB_*`
environment variables, so it cannot pick up a different runtime on the machine.

The check catches a wrong or corrupted install and a runtime swapped before Puddle starts. It runs
once at start, so it does not stop code that replaces the files later, or code that can already
write the install folder. The guest agent is in the same pin list, but the start check does not
hash it. The guest is `x86_64`. The code names an `aarch64` guest, but no build makes one.

Every VM mounts the boot files `boot.sh` and `agent-supervise.sh` and the agent read-only under
`/puddle/`, from the data folder's `guest-share/puddle/` (`crates/puddle-boot/src/assets.rs`,
`crates/puddle-host/src/boot.rs`). Puddle adds nothing to the image itself.

**The image.** Puddle ships no base image. A workspace boots the image the user or the team names.
The default is `mcr.microsoft.com/devcontainers/base:debian`, pinned by digest
(`crates/puddle-workspace/src/workspaces.rs`), and the short-lived maintenance VMs for delete checks
and imports use it too. A weekly pull request refreshes the pin
(`.github/workflows/refresh-image-pins.yml`, `ci/image-pins.sh`). The runtime pulls images through
Puddle's loopback pull proxy, so a pull takes the same route out as all other traffic, through the
company proxy where there is one.

## 7.5 The data folder

Each user has one owner-only data folder: `%LOCALAPPDATA%\puddle` on Windows, with an access list
that holds only the current user, and `$XDG_DATA_HOME/puddle`, normally `~/.local/share/puddle`, on
Linux, with mode `0700` (`crates/puddle-fs/src/data_dir.rs`). `crates/puddle-host/src/paths.rs`
names the paths inside it.

| Path                            | Holds                                                                                                                                             |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `puddle.db`                     | SQLite store: rules, pending requests, the audit log, identities and repository lists, users; `puddle.db.pre-v<N>` copies from before a migration |
| `settings/`                     | The versioned global settings and per-workspace overrides, recorded consents                                                                      |
| `workspaces.json`               | The workspace list, versioned                                                                                                                     |
| `api.json`                      | The local API's URL and bearer token, for local clients                                                                                           |
| `front/`                        | The editor front's port, kept across starts, and its key halves for Microsoft's editor server                                                     |
| `ssh/`                          | Puddle's SSH config (one entry per workspace with direct SSH on), the login key, known-hosts files per workspace                                  |
| `guest-share/puddle/`           | The agent, boot scripts and code-server, as mounted into every VM                                                                                 |
| `msb/`                          | The runtime's own home: its configuration and database, the sandboxes with their logs and, in the runtime's own layout, disks and images          |
| `webview/`                      | Browser data of the editor windows                                                                                                                |
| `logs/`                         | The log file `puddle.log`, rolled over at 8 MiB with one older file kept (`crates/puddle-log`, [docs/logging.md](../logging.md))                   |
| `crashes/`, `startup-error.txt` | Crash reports (newest few) and the last start-up error                                                                                            |
| `dev-cert/`                     | The localhost development certificate (see below)                                                                                                 |
| lock and holder files           | The single-host lock and the process id that holds it                                                                                             |

**Disks of a workspace.** Each workspace has three disks (`crates/puddle-host/src/boot.rs`). The
volume `ws-<id>` is mounted at `/workspace`, is 32 GiB by default
(`crates/puddle-workspace/src/workspaces.rs`), outlives every VM and goes away only on an explicit
delete. A sparse 16 GiB root disk keeps what is installed outside the volume across stops. A 20 GiB
disk holds Docker's data inside the VM. Puddle trims the disks on stop and on quit, so freed space
goes back to the computer.

**Not in the data folder.** Secret values such as tokens, captured logins and workspace secrets are
in the OS credential store, never on disk in the folder. The key of each workspace's certificate
authority exists only in the host's memory, and the host makes a new one at every VM start
(`crates/puddle-ca`). `puddle backup` copies the database, settings and workspace list, not the
volumes and not the credential store (`crates/puddle/src/cmd/backup.rs`).

**Outside the data folder.** Puddle writes two things outside it, both on the user's request. The
first time a workspace gets direct SSH, it adds an `Include` line for its SSH config at the top of
`~/.ssh/config` (`crates/puddle-host/src/ssh_config.rs`). On Windows, after one Windows confirmation
in the welcome flow, it puts the localhost development certificate in the current user's `Root`
store. That certificate is a leaf for loopback names and cannot sign anything. A server in a
workspace can then serve HTTPS to the host's browser on a forwarded port, and no certificate
authority key exists anywhere for it (`crates/puddle-certs/src/devcert/mod.rs`).

## 7.6 Ports, endpoints and certificates

| Endpoint             | Where                                                                           | Who can reach it                                             | Code                                                  |
| -------------------- | ------------------------------------------------------------------------------- | ------------------------------------------------------------ | ----------------------------------------------------- |
| Local API            | `127.0.0.1`, a port the OS picks at every start                                 | Local clients with the bearer token; Host and Origin checked | `crates/puddle-api/src/server.rs`                     |
| Editor front         | `127.0.0.1`, a port picked once and kept in `front/`                            | The editor windows, as `<id>.localhost:<port>`               | `crates/puddle-front`                                 |
| Image pull proxy     | `127.0.0.1`, a port the OS picks, with a token per run                          | The runtime's registry client                                | `crates/puddle-proxy/src/pull.rs`                     |
| Port forwards        | `127.0.0.1:<port the user chose>`                                               | Anything on the computer                                     | `crates/puddle-ports`                                 |
| Workspace route      | A named pipe or Unix socket per workspace; the VM reaches it as vsock port 5000 | That workspace's VM only                                     | `crates/puddle-ipc`, `crates/puddle-host/src/boot.rs` |
| SSH endpoint         | A second pipe or socket per workspace, only with direct SSH on                  | The current user (`puddle ssh-bridge`)                       | `crates/puddle-ipc`, `crates/puddle-ssh`              |
| Guest proxy listener | `127.0.0.1:3128` in the guest (and `172.17.0.1:3128` for nested containers)     | Processes in the VM                                          | `crates/puddle-agent/src/config.rs`                   |

Puddle registers all of its own listeners with the proxy as Puddle endpoints, so a guest cannot
reach them, even by a name that resolves to loopback (`crates/puddle-netpolicy/src/guard.rs`).

| Certificate                | Made                                 | Kept                           | Trusted by                                     |
| -------------------------- | ------------------------------------ | ------------------------------ | ---------------------------------------------- |
| Workspace CA               | At every VM start, one per workspace | Host memory only               | That workspace's guest (its CA bundle)         |
| Company roots              | By the company                       | The host's certificate store   | Every guest (copied into its CA bundle)        |
| Localhost development leaf | Once per user, valid 365 days        | `dev-cert/` in the data folder | The host's browser (Windows user `Root` store) |

## 7.7 The build as a deployment

Every change reaches `develop` through a pull request and the merge queue. GitHub-hosted runners
test it on `ubuntu-24.04` with KVM and on `windows-2025` with WHP. The workflows are in
`.github/workflows/`.

```mermaid
flowchart LR
    pr[Pull request] --> scope[ci/scope.sh:<br/>what the diff needs]
    scope --> ci[ci.yml<br/>Linux gates, Rust tests,<br/>UI unit and browser tests]
    scope --> win[windows.yml<br/>MSVC build, clippy, tests]
    scope --> vml[vm-linux.yml<br/>VM tests on KVM]
    scope --> vmw[vm-windows.yml<br/>VM tests on WHP]
    ci & win & vml & vmw --> mq[Merge queue] --> dev[develop]
    dev --> nightly[Nightly: full set, MSI,<br/>mutants, fuzz, stress, soak, perf]
    nightly --> msi[MSI artefact:<br/>install, upgrade, uninstall tested]
```

| Workflow                                                                                 | Runs on                                            | What it proves                                                                                                                           |
| ---------------------------------------------------------------------------------------- | -------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `ci.yml`                                                                                 | Pull requests, queue, `develop`, nightly           | Repository gates, Rust tests with coverage, the UI's checks and browser tests                                                            |
| `windows.yml`                                                                            | Pull requests, queue, nightly                      | Windows build with MSVC, clippy and tests; a release build nightly and on pull requests to `main`                                        |
| `vm-linux.yml`, `vm-windows.yml`                                                         | Pull requests, queue, nightly                      | Real microVMs on KVM and WHP (`crates/puddle-vm-tests`)                                                                                  |
| `msi.yml`                                                                                | Nightly, installer changes, by hand                | Builds the MSI, installs it, upgrades from the last kept MSI with a workspace in place, drives the app through UI Automation, uninstalls |
| `webkit.yml`, `macos.yml`                                                                | Scheduled or on change                             | The UI in WebKit; the doctor's macOS checks                                                                                              |
| `real-tools.yml`, `live-contracts.yml`, `lab-forgejo.yml`, `company-network-windows.yml` | Scheduled or by hand                               | Real tools through the proxy, contracts with live services, a git host lab, company proxy fixtures on Windows                            |
| `mutants.yml`, `fuzz.yml`, `stress.yml`, `soak.yml`, `soak-windows.yml`, `perf.yml`      | Pull requests (mutants, changed lines) and nightly | Test strength, parser robustness, load and long runs                                                                                     |
| `release.yml`                                                                            | A pushed `vX.Y.Z` tag, by hand (dry run)           | Release checks, the MSI built and tested under the tag's version, a draft release published after approval                               |
| `freshness.yml`                                                                          | Daily                                              | Re-signs the freshness file (Ed25519) on its own branch                                                                                  |
| `fork-upkeep.yml`, `refresh-image-pins.yml`                                              | Weekly                                             | Replays the forks' patches on their upstreams; refreshes the image pin                                                                   |

**What the scope step does.** `ci/scope.sh` turns the changed paths into one switch per job and runs
everything when in doubt. Repository variables change the split between pull request, merge queue
and nightly. With `PUDDLE_LIGHT_CI=on`, pull requests and queue runs take only the unit tier, and
the full set runs on every push to `develop` and when dispatched by hand. Whatever the split, every
check name still reports, so the set of required checks does not change.

**Dependencies built elsewhere.** `msb` and `libkrunfw` come from the release jobs of Puddle's public
forks of microsandbox, libkrun, libkrunfw, russh and imago. They are pinned by tag in `Cargo.toml`
and by hash in `ci/msb-runtime.sha256`. `ci/fetch-msb.sh` can build a Linux `msb` from source when
no asset is pinned. Release builds may not switch on the dormant `serve` or `mise` features
(`ci/check-dormant-release.sh`).

**Releases.** `release.yml` runs on a pushed `vX.Y.Z` tag. It checks that the tagged commit is on
`main` and that the release pins hold (`cargo xtask release-pins`). It calls `msi.yml` with the tag,
so the MSI is built and tested under that version, and creates a draft release with the MSI and
`SHA256SUMS`. The draft is published only after the reviewer of the `release` environment approves
the run. A dispatch of `release.yml` is a dry run that verifies and builds and makes no tag, draft or
release (`ci/release-workflow-test.sh` guards this). Nothing signs the MSI yet. Until a release is
published, the upgrade test starts from the MSI kept from `develop` (`ci/fetch-baseline-msi.sh`).
`main` holds released versions only (`CONTRIBUTING.md`).
