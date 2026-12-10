#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# fuzz/ is its own Cargo workspace with its own lock file, so `cargo ... --locked` at the repository root never reads
# fuzz/Cargo.lock. A dependency added to a shared crate (puddle-types, puddle-agent, ...) that fuzz/ builds then leaves
# that lock without the new package, and the first `--locked` run in fuzz/ (check.sh clippy, the nightly fuzz job) fails with
# "cannot update the lock file ... because --locked was passed". `cargo metadata --locked` in fuzz/ resolves the tree
# without building anything and fails on exactly that.
#   scripts/check-fuzz-lock.sh   run from anywhere; passes when there is no fuzz/ workspace
# Self-test: scripts/check-fuzz-lock-test.sh. CARGO names the cargo to run (check.sh passes its own, e.g. a build-cache wrapper).
set -eu
cd "$(dirname "$0")/.."
[ -f fuzz/Cargo.toml ] || exit 0
if ! (cd fuzz && "${CARGO:-cargo}" metadata --locked --format-version 1 >/dev/null); then
    echo "fuzz-lock: fuzz/Cargo.lock is out of date with the manifests it resolves (fuzz/ is a separate workspace, so a root cargo run never updates it)." >&2
    echo "fuzz-lock: fix: cd fuzz && cargo metadata >/dev/null, then commit fuzz/Cargo.lock" >&2
    exit 1
fi
