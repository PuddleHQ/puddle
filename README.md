# Puddle

Puddle runs coding agents in an isolated environment on your computer, where they reach only the
servers you approve and never see your credentials.

**Isolated runtime.** A workspace is a microVM with its own disk, holding the repositories you
create it from. Your files stay on your computer, and the VM has no network of its own. You work
in it through VS Code, in a browser window or attached from desktop VS Code.

**Firewall.** Every connection leaves through Puddle's proxy. A server you have allowed passes.
Any other waits in an inbox until you allow or deny it, and your answer becomes a rule for that
workspace or for all of them. Puddle logs every decision.

**Credential injection.** Git tokens, package-feed tokens and logins stay on your computer. The
proxy adds them to requests as they leave, and the workspace only holds a placeholder.

Puddle is a native Rust program with a Tauri desktop app, and it runs its microVMs on
[microsandbox](https://github.com/superradcompany/microsandbox). The idea comes from
[Huddle](https://github.com/infosupport/huddle).

Version 0.1 is a beta for Windows. Linux hosts, remote serving and an update check come later.
The [known limitations](docs/architecture/11-risks-and-technical-debt.md) and the release notes
list what to expect.

## Install

Puddle needs Windows with the Windows Hypervisor Platform turned on. Open Windows features, tick
Windows Hypervisor Platform, and restart.

1. Download `Puddle_<version>_x64_en-US.msi` and `SHA256SUMS` from the
   [releases page](https://github.com/PuddleHQ/puddle/releases).
2. In PowerShell, run `Get-FileHash -Algorithm SHA256 .\Puddle_<version>_x64_en-US.msi` and
   compare the result with the line in `SHA256SUMS`.
3. Run the MSI. It installs for your user only and needs no administrator rights.
   If a Puddle that was installed for every user of the computer (by IT or with `ALLUSERS=1`) is
   still there, the installer says so and stops without changing anything: ask an administrator to
   remove that copy once (Settings, Apps), then run the installer again.
4. Windows SmartScreen warns about an unknown publisher, because the installer is not signed. If
   the hash matched, choose More info, then Run anyway.
5. Start Puddle. The first-run page lists anything that is missing. `puddle doctor` runs the
   same checks in a terminal.

To check a download came from the release workflow, not only that the hash matches, install the
[GitHub CLI](https://cli.github.com) and run, in the folder with the files:

```
gh attestation verify Puddle_<version>_x64_en-US.msi -R PuddleHQ/puddle
gh attestation verify SHA256SUMS -R PuddleHQ/puddle
```

Each command prints the workflow run that built the file. An error means do not run the MSI.

Puddle does not check for updates yet. Install a new version the same way.

## First use

A workspace reaches only the hosts you approve. When a tool in a workspace fails with a bare
`403` (a download run with `curl -f`, or rustup's installer, shows only `error: 403`), a host
waits for approval: look in the Inbox, allow it, and run the command again.

## Building from source

Puddle builds with the Rust version pinned in `rust-toolchain.toml`. rustup installs it on first
use. The gates need a few more tools.

```sh
cargo install --locked cargo-nextest cargo-llvm-cov cargo-deny typos-cli
git config core.hooksPath .githooks   # once per clone
scripts/check.sh                      # every gate CI runs
cargo nextest run                     # tests only
cargo run -p puddle -- --version
```

Work happens on `develop`, so open pull requests against it. `main` holds released versions only.

## Documentation

- [Architecture](docs/architecture/README.md) explains how Puddle is built, in arc42 sections.
- [Architecture decisions](docs/adr/README.md) record why.
- [Git over SSH](docs/git-over-ssh.md) covers what works and the limits.
- [Kubernetes](docs/kubernetes.md) explains why Services do not route in a workspace and the ways around it.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Contributions need a signed [CLA](CLA.md). The
[principles](docs/principles.md) state what Puddle promises its users and never does, and every
change keeps them. [Standards](docs/STANDARDS.md) set the layout, coding and testing rules for
human and agent contributors. Report security problems as [SECURITY.md](SECURITY.md) describes,
not in a public issue.

## Licence

Copyright (C) 2026 Tijs van Kampen and contributors. Puddle is licensed under the
[AGPL-3.0-or-later](LICENSE). Bundled third-party components keep their own licences.
