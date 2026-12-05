#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Usage: PUDDLE_REQUIRE_ROOT=1 ci/boot-sh-root.sh
# Runs guest/boot.sh's root-only paths (crates/puddle-boot/tests/boot_sh_root.rs): the real `chown` calls against a
# fake root folder, ownership read back with `stat`. The test binary is built as the current user, so root never
# writes into `target/`, and run under `sudo` with one thread (the hook scans `/proc` for its own processes).
# The build takes about 5 s on a warm `target/` and over 3 min on a cold one, so the caller's time limit must cover the
# cold build. The five tests take about 1 s; `timeout` ends a root run that hangs after 2 min instead.
set -euo pipefail
sudo -n true
bin=$(cargo test --locked -p puddle-boot --test boot_sh_root --no-run --message-format=json |
    jq -r 'select(.executable != null).executable')
test -x "$bin"
tmp=$(mktemp -d)
sudo -n timeout 120 env PUDDLE_REQUIRE_ROOT="${PUDDLE_REQUIRE_ROOT:?set by the workflow step}" TMPDIR="$tmp" "$bin" --test-threads=1
