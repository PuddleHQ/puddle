#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Usage: ci/install-toolchain.sh
# Installs the toolchain rust-toolchain.toml pins and removes every other rustup toolchain from the runner.
# Swatinem/rust-cache hashes `rustc -vV` of every installed toolchain into its cache key. The hosted runner image
# ships a `stable` toolchain whose patch version differs between the image versions in the pool (1.100.0 on image
# 20261122.23.1, 1.100.1 on 20261129.29.1), so a run on the newer image found no entry saved from the older one and
# built everything cold: 9 to 11 min instead of 6 to 8 for the coverage step, and a cold 3 min 5 s test binary in the
# boot.sh root step. With only the pinned toolchain left, the key does not depend on the image.
# Also run before the cache lookup in ci-queue-tested.yml, whose key must match the one the jobs of ci.yml save.
set -euo pipefail
rustup toolchain install
# the repository's `rust-toolchain.toml` picks the pinned toolchain inside the checkout; a default keeps `cargo`
# working from any other folder once `stable` is gone
pinned=$(rustup show active-toolchain | awk 'NR == 1 { print $1 }')
rustup default "$pinned"
rustup toolchain list --quiet | while read -r name; do
    [ "$name" = "$pinned" ] || rustup toolchain uninstall "$name" </dev/null
done
rustc --version
