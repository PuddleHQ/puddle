#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of scripts/check-fuzz-lock.sh on a throwaway repository whose fuzz/ workspace depends only on path crates (no network):
# a current fuzz/Cargo.lock passes; a shared crate that gains a dependency fuzz/Cargo.lock does not list fails and names the fix;
# regenerating the lock passes again; a tree with no fuzz/ passes. Not seen: the registry or git dependencies of the real fuzz/.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/scripts/test-fail.sh"

# The throwaway repository sits outside the checkout, so rustup would not see rust-toolchain.toml and a machine with no default
# toolchain (the host-check sandbox) could not run cargo at all ("rustup could not choose a version of cargo"): pin the checkout's channel.
channel=$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' "$here/rust-toolchain.toml" 2>/dev/null | head -n 1)
if [ -n "$channel" ]; then
    RUSTUP_TOOLCHAIN=$channel
    export RUSTUP_TOOLCHAIN
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/fuzzlock.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/scripts" "$tmp/crates/shared/src" "$tmp/crates/extra/src" "$tmp/fuzz/src"
cp "$here/scripts/check-fuzz-lock.sh" "$tmp/scripts/"
printf '[package]\nname = "extra"\nversion = "0.1.0"\nedition = "2021"\n' >"$tmp/crates/extra/Cargo.toml"
printf '[package]\nname = "shared"\nversion = "0.1.0"\nedition = "2021"\n' >"$tmp/crates/shared/Cargo.toml"
printf '[package]\nname = "fuzz"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../crates/shared" }\n[workspace]\n' >"$tmp/fuzz/Cargo.toml"
: >"$tmp/crates/extra/src/lib.rs"
: >"$tmp/crates/shared/src/lib.rs"
: >"$tmp/fuzz/src/lib.rs"
(cd "$tmp/fuzz" && cargo generate-lockfile --offline >/dev/null 2>&1) || fail "could not build the fixture lock file"

run() { "$tmp/scripts/check-fuzz-lock.sh" 2>&1; }

out=$(run) || fail "a current fuzz/Cargo.lock failed: $out"

# The shared crate gains a dependency, as puddle-types gained psl: only the root lock would change, fuzz/Cargo.lock is now stale.
printf '[dependencies]\nextra = { path = "../extra" }\n' >>"$tmp/crates/shared/Cargo.toml"
rc=0
out=$(run) || rc=$?
[ "$rc" = 1 ] || fail "a stale fuzz/Cargo.lock exited $rc, not 1: $out"
case $out in *"fuzz/Cargo.lock is out of date"*"cargo metadata"*) ;; *) fail "the failure does not name the stale lock and the fix: $out" ;; esac

(cd "$tmp/fuzz" && cargo metadata --offline --format-version 1 >/dev/null 2>&1)
out=$(run) || fail "a regenerated fuzz/Cargo.lock failed: $out"

mv "$tmp/fuzz" "$tmp/fuzz-gone"
out=$(run) || fail "a tree with no fuzz/ failed: $out"
echo "check-fuzz-lock-test: ok"
