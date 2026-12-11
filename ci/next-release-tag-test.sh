#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/next-release-tag.sh with a fake `gh`. Prints ok only when every case passes.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/next-release-tag-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "next-release-tag-test: FAIL: $*" >&2; fail=1; }
cat >"$tmp/gh" <<'GH'
#!/usr/bin/env bash
[ "${FAKE_FAIL:-}" = 1 ] && exit 1
echo "$FAKE_TAG"
GH
chmod +x "$tmp/gh"
# t <label> <newest tag> <want out> <want rc> [VAR=value]
t() {
    local label=$1 got rc=0
    got=$(env NEXT_TAG_GH="$tmp/gh" GITHUB_REPOSITORY=o/r FAKE_TAG="$2" "${@:5}" "$here/next-release-tag.sh" 2>/dev/null) || rc=$?
    [ "$got" = "$3" ] || bad "$label: got '$got', want '$3'"
    [ "$rc" = "$4" ] || bad "$label: exit $rc, want $4"
}
t "patch bump" v0.2.1 v0.2.2 0
t "two digit patch" v1.10.9 v1.10.10 0
t "no release yet" "" v0.1.0 0
t "not a release tag" v0.2.1-puddle.1 "" 1
t "listing fails" v0.2.1 "" 1 FAKE_FAIL=1
[ "$fail" = 0 ] && echo ok
exit "$fail"
