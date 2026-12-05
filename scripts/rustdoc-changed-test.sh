#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of scripts/rustdoc-changed.sh with a stubbed cargo on a throwaway repository: the changed crates (and only those) are
# passed as -p with the check.sh rustdoc flags, no .rs change runs nothing, a change outside crates/ runs the workspace, and a
# cargo that fails (a rustdoc error) fails the script.
set -eu
for v in $(git rev-parse --local-env-vars); do unset "$v"; done
unset DIFF_BASE GITHUB_EVENT_NAME CARGO
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/test-fail.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
repo=$root/repo
mkdir -p "$repo/scripts" "$repo/crates/alpha/src" "$repo/crates/beta/src" "$repo/xtask/src"
cp "$here/rustdoc-changed.sh" "$here/diff-base.sh" "$here/diff-coverage-crates.sh" "$repo/scripts/"
for c in alpha beta; do
    printf '[package]\nname = "puddle-%s"\nversion = "0.0.0"\n' "$c" >"$repo/crates/$c/Cargo.toml"
    echo '//! doc' >"$repo/crates/$c/src/lib.rs"
done
echo 'fn main() {}' >"$repo/xtask/src/main.rs"
# the stub records its arguments and the flags, and fails the way a rustdoc error does when STUB_RUSTDOC_FAIL is set
cat >"$root/cargo" <<'S'
#!/bin/sh
echo "args: $* flags: ${RUSTDOCFLAGS:-}" >"$STUB_OUT"
[ -z "${STUB_RUSTDOC_FAIL:-}" ] || { echo "error: public documentation links to private item" >&2; exit 101; }
S
chmod +x "$root/cargo"
cd "$repo"
git init -q .
git add -A
git -c user.name=t -c user.email=t@t commit -qm base
DIFF_BASE=$(git rev-parse HEAD)
export DIFF_BASE CARGO="$root/cargo" STUB_OUT="$root/out"
run() { : >"$STUB_OUT"; sh scripts/rustdoc-changed.sh >"$root/log" 2>&1; }

run || fail "no change: the script failed: $(cat "$root/log")"
[ ! -s "$STUB_OUT" ] || fail "no change: cargo ran: $(cat "$STUB_OUT")"

echo '//! changed' >>crates/alpha/src/lib.rs
run || fail "one crate: the script failed: $(cat "$root/log")"
[ "$(cat "$STUB_OUT")" = 'args: doc -p puddle-alpha --no-deps --all-features --locked flags: -D warnings' ] ||
    fail "one crate: unexpected cargo call: $(cat "$STUB_OUT")"

echo '//! changed' >>crates/beta/src/lib.rs
run || fail "two crates: the script failed"
[ "$(cat "$STUB_OUT")" = 'args: doc -p puddle-alpha -p puddle-beta --no-deps --all-features --locked flags: -D warnings' ] ||
    fail "two crates: unexpected cargo call: $(cat "$STUB_OUT")"

STUB_RUSTDOC_FAIL=1 run && fail "a rustdoc error did not fail the script"
grep -q 'private item' "$root/log" || fail "the rustdoc error is missing from the output: $(cat "$root/log")"

echo '// changed' >>xtask/src/main.rs
run || fail "outside crates/: the script failed"
[ "$(cat "$STUB_OUT")" = 'args: doc --workspace --no-deps --all-features --locked flags: -D warnings' ] ||
    fail "outside crates/: unexpected cargo call: $(cat "$STUB_OUT")"
echo "rustdoc-changed-test: ok"
