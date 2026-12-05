#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# The `rustdoc` gate narrowed to the crates a change touches, for the light CI mode's unit job (ci-unit.yml): light mode skips the
# heavy `gates` job, so a public doc linking a private item or a broken intra-doc link was first seen on the develop push.
# Same build as `scripts/check.sh rustdoc` (RUSTDOCFLAGS="-D warnings", --no-deps --all-features --locked), but `-p` the changed
# crates only. Changed crates come from scripts/diff-coverage-crates.sh against scripts/diff-base.sh; no changed .rs file runs
# nothing, and a changed .rs file outside crates/ (the helper prints `*`) runs the whole workspace.
# Scope is sound for this lint class: rustdoc does not follow a link into a dependency's private items.
# Env: CARGO (default cargo; the self-test stubs it). Test: scripts/rustdoc-changed-test.sh.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cargo=${CARGO:-cargo}
base=$("$here/diff-base.sh")
[ -n "$base" ] || {
    echo "rustdoc-changed: no diff base (set DIFF_BASE or fetch origin/develop)" >&2
    exit 1
}
crates=$("$here/diff-coverage-crates.sh" "$base")
if [ -z "$crates" ]; then
    echo "rustdoc-changed: no Rust file changed, nothing to document"
    exit 0
fi
if [ "$crates" = '*' ]; then
    echo "rustdoc-changed: a changed Rust file sits outside crates/: documenting the whole workspace"
    set -- --workspace
else
    set --
    for c in $crates; do set -- "$@" -p "$c"; done
    echo "rustdoc-changed: documenting $crates"
fi
RUSTDOCFLAGS="-D warnings" "$cargo" doc "$@" --no-deps --all-features --locked
