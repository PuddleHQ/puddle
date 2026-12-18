#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/msi-reuse.sh with a fake `gh`: a hit downloads and verifies; no tag, a tag push without the
# opt-in, no artifact, a foreign branch, an expired artifact, a failed download and altered files all build.
# Prints ok only when every case passes.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/msi-reuse-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "msi-reuse-test: FAIL: $*" >&2; fail=1; }

# the artifact a source run kept: both folders with their sums
mkdir -p "$tmp/src/msi-out" "$tmp/src/msi-upgrade"
echo one >"$tmp/src/msi-out/Puddle_1.2.3_x64_en-US.msi"
echo two >"$tmp/src/msi-upgrade/Puddle_1.2.4_x64_en-US.msi"
(cd "$tmp/src/msi-out" && sha256sum -- *.msi >SHA256SUMS)
(cd "$tmp/src/msi-upgrade" && sha256sum -- *.msi >SHA256SUMS)

# fake gh: `api` prints $FAKE_ARTIFACTS; `run download <id> ... -D <dir>` copies the source (or fails / alters it)
cat >"$tmp/gh" <<'GH'
#!/usr/bin/env bash
case $1 in
api) [ "${FAKE_API_FAIL:-}" = 1 ] && exit 1; cat "$FAKE_ARTIFACTS" ;;
run)
    [ "${FAKE_DL_FAIL:-}" = 1 ] && exit 1
    while [ "$#" -gt 0 ]; do [ "$1" = -D ] && dir=$2; shift; done
    cp -r "$FAKE_SRC/." "$dir/"
    [ "${FAKE_ALTER:-}" = 1 ] && echo tampered >"$dir/msi-out/Puddle_1.2.3_x64_en-US.msi"
    exit 0
    ;;
esac
GH
chmod +x "$tmp/gh"

# arts <head branch> [expired]
arts() { echo "{\"artifacts\":[{\"expired\":${2:-false},\"workflow_run\":{\"id\":777,\"head_branch\":\"$1\"}}]}" >"$tmp/arts"; }
# t <label> <want hit> [VAR=value...]; each case restores into its own folder
n=0
t() {
    local label=$1 want=$2 got dir
    shift 2
    n=$((n + 1))
    dir=$tmp/work$n
    mkdir "$dir"
    : >"$tmp/out"
    env MSI_REUSE_GH="$tmp/gh" MSI_REUSE_TREE=0123456789abcdef0123456789abcdef01234567 GITHUB_REPOSITORY=o/r GITHUB_OUTPUT="$tmp/out" \
        FAKE_ARTIFACTS="$tmp/arts" FAKE_SRC="$tmp/src" RELEASE_TAG=v1.2.3 REF_NAME=task/x EVENT_NAME=workflow_dispatch "$@" \
        "$here/msi-reuse.sh" restore "$dir" >/dev/null 2>&1
    got=$(sed -n 's/^hit=//p' "$tmp/out")
    [ "$got" = "$want" ] || bad "$label: hit=$got, want $want"
    if [ "$want" = true ]; then
        [ -f "$dir/msi-out/Puddle_1.2.3_x64_en-US.msi" ] || bad "$label: MSI not restored"
    fi
}
arts develop
t "dry run, artifact from develop" true
arts main
t "artifact from main" true
arts task/x
t "artifact from this run's own branch" true
arts task/other
t "artifact from another branch" false
arts develop true
t "expired artifact" false
echo '{"artifacts":[]}' >"$tmp/arts"
t "no artifact" false
arts develop
t "no release tag" false RELEASE_TAG=
t "tag push without the opt-in" false EVENT_NAME=push
t "tag push with the opt-in" true EVENT_NAME=push REUSE_ON_TAG=on
t "listing fails" false FAKE_API_FAIL=1
t "download fails" false FAKE_DL_FAIL=1
t "files differ from their sums" false FAKE_ALTER=1
t "tag asks for another version" false RELEASE_TAG=v1.2.9
[ "$(env MSI_REUSE_TREE=0123456789abcdef0123456789abcdef01234567 RELEASE_TAG=v1.2.3 "$here/msi-reuse.sh" key)" = msi-built-0123456789abcdef0123-v1.2.3 ] || bad "key name"
[ "$fail" = 0 ] && echo ok
exit "$fail"
