#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Tests ci/crate-sources-check.sh with a fake `cargo` on PATH (sources present, sources absent), and
# that .github/workflows/windows.yml runs it in the nextest job right after the fetch step.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/../scripts/test-fail.sh"

mkdir -p "$tmp/bin"
cat >"$tmp/bin/cargo" <<'STUB'
#!/bin/sh
echo "$*" >"$FAKE_DIR/args"
if [ "${FAKE_SOURCES:-yes}" = no ]; then
    echo "error: failed to load source for dependency \`msb-imago\`" >&2
    exit 101
fi
STUB
chmod +x "$tmp/bin/cargo"
export FAKE_DIR="$tmp"

rc=0
PATH="$tmp/bin:$PATH" "$here/crate-sources-check.sh" >"$tmp/out" 2>"$tmp/err" || rc=$?
[ "$rc" = 0 ] || fail "present sources exited $rc"
[ "$(cat "$tmp/args")" = "metadata --locked --offline --format-version 1" ] || fail "cargo ran with '$(cat "$tmp/args")'"

rc=0
FAKE_SOURCES=no PATH="$tmp/bin:$PATH" "$here/crate-sources-check.sh" >"$tmp/out" 2>"$tmp/err" || rc=$?
[ "$rc" = 1 ] || fail "absent sources exited $rc"
grep -q "crate sources missing: cargo fetch step was dropped" "$tmp/err" || fail "the message is not printed"
grep -q "msb-imago" "$tmp/err" || fail "cargo's own error is not shown"

# The workflow: the check is the step right after the fetch step of the nextest job.
wf="$here/../.github/workflows/windows.yml"
fetch=$(grep -n 'ci/cargo-fetch.sh' "$wf" | head -1 | cut -d: -f1)
[ -n "$fetch" ] || fail "windows.yml no longer runs ci/cargo-fetch.sh"
sed -n "$((fetch + 1)),$((fetch + 6))p" "$wf" | grep -q 'run: ci/crate-sources-check.sh' ||
    fail "windows.yml does not run ci/crate-sources-check.sh right after the fetch step"

echo "crate-sources-check-test: ok"
