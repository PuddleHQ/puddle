#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/soak-msi-run.sh with a fake `gh` that applies the real --jq to canned artifact lists: no MSI,
# an old MSI, a fresh MSI from a release run, an old MSI of develop's own head, an expired one, a branch run,
# and the no-limit mode. Prints ok only when every case passes.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/soak-msi-run.sh"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/soak-msi-run-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "soak-msi-run-test: FAIL: $*" >&2; fail=1; }

mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'GH'
#!/usr/bin/env bash
path=$2
jq=""
while [ "$#" -gt 0 ]; do [ "$1" = --jq ] && jq=$2; shift; done
case $path in
*commits/develop) echo headhead00000 ;;
*) jq -r "$jq" "$FAKE_ARTIFACTS" ;;
esac
GH
chmod +x "$tmp/bin/gh"
now=$(date -u -d 2026-12-12T05:17:00Z +%s)

art() { # run sha created_at [branch] [expired]
    printf '{"expired":%s,"created_at":"%s","workflow_run":{"id":%s,"head_sha":"%s","head_branch":"%s"}}' "${5:-false}" "$3" "$1" "$2" "${4:-develop}"
}
# case <label> <artifacts json array> <want run or none> <args...>
case_() {
    local label=$1 arts=$2 want=$3 got rc=0
    shift 3
    echo "{\"artifacts\":$arts}" >"$tmp/arts"
    got=$(env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_ARTIFACTS="$tmp/arts" SOAK_MSI_NOW="$now" "$script" "$@" 2>"$tmp/err") || rc=$?
    if [ "$want" = none ]; then
        [ "$rc" = 1 ] && [ -z "$got" ] || bad "$label: got '$got' exit $rc, want none exit 1"
    else
        [ "$got" = "$want" ] || bad "$label: got '$got' (exit $rc), want $want: $(cat "$tmp/err")"
    fi
}

night=$(art 900 aaaaaaaa1 2026-12-12T03:40:00Z)
old=$(art 800 bbbbbbbb2 2026-12-07T10:52:00Z)
oldhead=$(art 700 headhead00000 2026-12-09T10:52:00Z)
case_ "no MSI" '[]' none --max-age-hours 12
case_ "only an old MSI (nightly)" "[$old]" none --max-age-hours 12
case_ "fresh MSI from tonight's release run" "[$night,$old]" 900 --max-age-hours 12
case_ "old MSI of develop's own head" "[$oldhead,$old]" 700 --max-age-hours 12
case_ "an expired fresh MSI is skipped" "[$(art 901 aaaaaaaa1 2026-12-12T03:40:00Z develop true),$old]" none --max-age-hours 12
case_ "a branch run is skipped" "[$(art 902 cccccccc3 2026-12-12T03:40:00Z task/x),$old]" none --max-age-hours 12
case_ "no limit: the newest" "[$old,$night]" 800
case_ "no limit: none at all" '[]' none
echo '{"artifacts":[]}' >"$tmp/arts"
env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_ARTIFACTS="$tmp/arts" "$script" --max-age-hours x >/dev/null 2>&1
[ "$?" = 2 ] || bad "a bad age is a usage error"
# the workflows use it
grep -q 'ci/soak-msi-run.sh' "$here/../.github/workflows/soak-windows.yml" || bad "soak-windows.yml does not call ci/soak-msi-run.sh"
grep -q 'max_msi_age_hours=12' "$here/../.github/workflows/develop-nightly.yml" || bad "develop-nightly.yml does not pass max_msi_age_hours"
[ "$fail" = 0 ] && echo "soak-msi-run-test: ok"
exit "$fail"
