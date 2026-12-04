# Puddle

Rubber ducks welcome.

Puddle runs each devcontainer workspace in its own microVM on Windows (Linux hosts from v1), with
Puddle's own proxy as the only way out of the VM. Outbound connections go to domains you allowed,
per workspace or globally; anything else waits in an approval inbox until you allow or deny it. It
is a native Rust program with a Tauri desktop app, built and tested on Windows and Linux, and builds
on [microsandbox](https://github.com/superradcompany/microsandbox) for the microVMs.

The idea follows [Huddle](https://github.com/infosupport/huddle); Puddle is written from scratch and
shares no code with it.

**Status:** v0.1 beta, for Windows. Expect rough edges; the known ones are listed under
[Known limitations](#known-limitations). Linux hosts, remote serving and an update check come later.

## Install

Needs Windows with the Windows Hypervisor Platform (WHP) enabled (Windows features, "Windows
Hypervisor Platform", then restart).

1. Download `Puddle_<version>_x64_en-US.msi` and `SHA256SUMS` from the release page.
2. Check the hash in PowerShell and compare it with the line in `SHA256SUMS`:
   `Get-FileHash -Algorithm SHA256 .\Puddle_<version>_x64_en-US.msi`
3. Run the MSI. It installs per user and needs no administrator rights.
4. The installer is not signed, so Windows SmartScreen warns about an unknown publisher. Choose
   "More info", then "Run anyway", only after the hash matches.
5. Start Puddle. The first-run page names anything that is missing; `puddle doctor` runs the same
   checks from a terminal.

New versions are installed by hand: Puddle has no update check yet.

## Known limitations

- The installer is not signed: SmartScreen warns, and some antivirus tools distrust unsigned programs.
- On a Windows guest, a request that keeps its connection alive costs about 15 ms (about 0.5 ms on
  Linux). Nothing fails.
- Memory per workspace is fixed (8 GiB by default) and is not given back while the VM runs, so several
  workspaces can commit more than the host has.
- Tested against one company-network shape (PAC, NTLM sign-in, TLS inspection); others may differ.
- No log file yet.
- Windows only.

The full list: [docs/architecture/11-risks-and-technical-debt.md](docs/architecture/11-risks-and-technical-debt.md).

## Branches

- `develop`: where work happens. Open pull requests against it.
- `main`: released versions only.

## Development

Rust, pinned in `rust-toolchain.toml` (rustup installs it on first use). Tools for the gates:
`cargo install --locked cargo-nextest cargo-llvm-cov cargo-deny typos-cli` (or `cargo binstall`).

```sh
git config core.hooksPath .githooks   # once per clone: fast gates on commit, the pre-push set on push
scripts/check.sh                      # every gate CI runs (the pre-push set plus UI e2e and the RustSec and npm advisory checks): fmt, typos, SPDX, clippy, deny, advisories, docs, tests + coverage
cargo nextest run                     # tests only
cargo run -p puddle -- --version
```

What the product promises its users and never does, which every change keeps:
[docs/principles.md](docs/principles.md).
Layout, coding and testing rules, coverage thresholds and the workflow for agents and humans:
[docs/STANDARDS.md](docs/STANDARDS.md).
How Puddle is built, in the arc42 sections (context, building blocks, runtime, deployment,
cross-cutting concepts, glossary): [docs/architecture/](docs/architecture/README.md).
Architecture decisions and why: [docs/adr/](docs/adr/README.md).
Git over SSH remotes, what works and the limits: [docs/git-over-ssh.md](docs/git-over-ssh.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Contributions need a signed [CLA](CLA.md). Security
problems: [SECURITY.md](SECURITY.md).

## Licence

Copyright (C) 2026 Tijs van Kampen and contributors.

Puddle is licensed under the GNU Affero General Public License, version 3 or (at your option) any later
version: see [LICENSE](LICENSE). SPDX: `AGPL-3.0-or-later`. Bundled third-party components keep
their own licences. If you run a modified Puddle as a service for other people, the AGPL requires you to offer them its source.
