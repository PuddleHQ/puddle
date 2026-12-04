# 0005: No base image of our own, run the team's own devcontainer image

Date: 2026-10-02

Status: accepted

## Decision

Puddle does not ship or require a base image. A workspace boots from whatever OCI image the team's
devcontainer already uses, including the stock `mcr.microsoft.com/devcontainers/*` images. Puddle
injects everything it needs inside the guest when the sandbox boots, instead of baking it into an
image.

`ghcr.io/infosupport/base-devimage-*` stays with upstream and does not come into this repository.

## Why

Upstream's `base-devimage` is `mcr.microsoft.com/devcontainers/base:debian` plus three kinds of
additions, and none of them is still needed in a microVM:

| What it adds | Why it existed | Under a microVM |
|---|---|---|
| Docker CLI, compose plugin, iptables | To talk to the filtered Docker socket, and for the NAT rule that forced egress through the proxy | There is no shared Docker daemon, so there is no socket to filter. The VM's network floor forces egress, not iptables. Nested containers need a real `dockerd`, which the image never had |
| `vscode` user without sudo, added to the `docker` group | Hardening for a container that shares the host kernel | The VM is the boundary. Root in the guest is not root on the host |
| Node 24, claude-code, codex, copilot, opencode, markitdown, `~/.claude` folders | Team tooling | A preference, not infrastructure. It belongs in the team's `devcontainer.json`, as features or in the team's own image |

Owning an image also means owning its release schedule, its CVE patches and a variant per IDE, with
no security benefit left. Teams already maintain a devcontainer, and Puddle runs it instead of
replacing it.

## Consequences

Puddle injects the following at boot, with `--mount-file` or SDK mounts plus a startup script, so
each of them must work on any image based on Debian, Ubuntu or Alpine:

1. The vsock shim must be a static binary (`puddle-agent`, musl, no runtime dependencies). The
   proof of concept's Python shim only worked because `python:3.12` has Python. Stock devcontainer
   images do not promise Python or `socat`, and relying on the image for an interpreter was only
   acceptable while we owned the image.
2. Every entry point gets the proxy environment, not only the startup script. SSH sessions (VS Code
   Remote-SSH, terminals) must see `HTTP(S)_PROXY` and `NO_PROXY`. Puddle writes
   `/etc/environment`, `/etc/profile.d/puddle.sh` or both at boot, and has to check that msb's SSH
   path reads them.
3. Once MITM path rules exist, Puddle's CA certificate goes into the distro's trust store at boot
   (`update-ca-certificates` differs between Debian and Alpine), plus `NODE_EXTRA_CA_CERTS` and
   similar variables for runtimes that ignore the system store.
4. Nested containers need `dockerd`. Either the image provides it (the devcontainers
   `docker-in-docker` feature) or Puddle injects it. A nested-Docker test decides which (see the
   update below).
5. The IDE server is never baked into the image. VS Code Remote-SSH downloads it through the proxy,
   so the VS Code update hosts are a default allowlist entry. This settles the earlier open question
   of baking the IDE server in or downloading it, in favour of the download.

Injecting at boot has one cost to watch. Everything that must happen before the user's first
process (the shim running, the environment written, the CA trusted) needs a startup hook in msb that
runs in a fixed order. If msb only offers "run this script as the entrypoint", Puddle has to chain
its hook and the image's own entrypoint itself.

## Supersedes

- The earlier plan to boot Huddle's base image (`ghcr.io/infosupport/base-devimage-<ide>`) as the
  rootfs, and the check that it boots. The new check is that a stock devcontainer image boots and
  Puddle's injected pieces work in it. The developer-experience and nested-Docker tests cover it by
  running on `mcr.microsoft.com/devcontainers/base:debian`.

## Update 2026-10-02

A nested-Docker test run on stock images settled two of the consequences above:

- 1: a prototype of the static shim (now `crates/puddle-agent`), injected with `--mount-file`,
  works unchanged on `devcontainers/base:debian` and `devcontainers/dotnet`.
- 4: a stock image with docker-ce installed in the guest passes the full set of nested tests, so
  `dockerd` can come from the team's image (for example the `docker-in-docker` feature). Puddle
  supplies the dedicated `/var/lib/docker` disk and the proxy environment for `dockerd` and nested
  containers (`proxies` in `~/.docker/config.json`).
