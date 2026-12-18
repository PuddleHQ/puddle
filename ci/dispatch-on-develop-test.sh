#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/dispatch-on-develop.sh with a fake `gh`: a workflow with no scheduled or manual run on
# develop's head is dispatched; a green or running one is not; a red one is again; a pull request or merge
# queue run does not count; a failed lookup dispatches nothing and exits 1. Also checks the workflow that
# calls it. Prints ok only when every case passes.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/dispatch-on-develop.sh"
tmp=$(mktemp -d "${TMPDIR:-/tmp}/dispatch-on-develop-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "dispatch-on-develop-test: FAIL: $*" >&2; fail=1; }

mkdir "$tmp/bin"
# fake gh: `api` prints a sha; `run list` applies the real --jq to $FAKE_RUNS (a JSON array); `workflow run` is logged.
cat >"$tmp/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "$*" >>"$FAKE_LOG"
case $1 in
api) echo deadbeef0123456789 ;;
run)
    [ "${FAKE_FAIL:-}" = 1 ] && exit 1
    jq=""
    while [ "$#" -gt 0 ]; do [ "$1" = --jq ] && jq=$2; shift; done
    jq -r "$jq" "$FAKE_RUNS"
    ;;
workflow) [ "${FAKE_DISPATCH_FAIL:-}" = 1 ] && exit 1; exit 0 ;;
esac
GH
chmod +x "$tmp/bin/gh"

# case <label> <runs json> <want dispatches> <want exit> [VAR=value]
case_() {
    local label=$1 runs=$2 want=$3 wantrc=$4 rc=0 got
    shift 4
    echo "$runs" >"$tmp/runs"
    : >"$tmp/log"
    env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_LOG="$tmp/log" FAKE_RUNS="$tmp/runs" "$@" "$script" vm-linux.yml >/dev/null 2>&1 || rc=$?
    got=$(grep -c '^workflow run vm-linux.yml -R o/r --ref develop$' "$tmp/log")
    [ "$got" = "$want" ] || bad "$label: $got dispatches, want $want"
    [ "$rc" = "$wantrc" ] || bad "$label: exit $rc, want $wantrc"
}

case_ "no run" '[]' 1 0
case_ "green nightly" '[{"event":"schedule","status":"completed","conclusion":"success"}]' 0 0
case_ "green manual run" '[{"event":"workflow_dispatch","status":"completed","conclusion":"success"}]' 0 0
case_ "running manual run" '[{"event":"workflow_dispatch","status":"in_progress","conclusion":null}]' 0 0
case_ "queued scheduled run" '[{"event":"schedule","status":"queued","conclusion":null}]' 0 0
case_ "red nightly runs again" '[{"event":"schedule","status":"completed","conclusion":"failure"}]' 1 0
case_ "cancelled run runs again" '[{"event":"workflow_dispatch","status":"completed","conclusion":"cancelled"}]' 1 0
case_ "green queue run does not count" '[{"event":"merge_group","status":"completed","conclusion":"success"},{"event":"pull_request","status":"completed","conclusion":"success"}]' 1 0
case_ "failed lookup" '[]' 0 1 FAKE_FAIL=1
case_ "failed dispatch" '[]' 1 1 FAKE_DISPATCH_FAIL=1
# the weekday gate: dispatches only on its day, and a bad day is a usage error
wcase() {
    local label=$1 today=$2 want=$3 rc=0 got
    echo '[]' >"$tmp/runs"
    : >"$tmp/log"
    env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_LOG="$tmp/log" FAKE_RUNS="$tmp/runs" DISPATCH_WEEKDAY="$today" "$script" --weekday 7 mutants.yml >/dev/null 2>&1 || rc=$?
    got=$(grep -c '^workflow run mutants.yml -R o/r --ref develop$' "$tmp/log")
    [ "$got" = "$want" ] || bad "$label: $got dispatches, want $want"
    [ "$rc" = 0 ] || bad "$label: exit $rc, want 0"
}
wcase "weekday gate, its day" 7 1
wcase "weekday gate, another day" 3 0
[ "$(env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r "$script" --weekday 9 mutants.yml >/dev/null 2>&1; echo $?)" = 2 ] || bad "a weekday outside 1-7 must exit 2"
[ "$(env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r "$script" --weekday 7 >/dev/null 2>&1; echo $?)" = 2 ] || bad "--weekday without a workflow must exit 2"
[ "$(env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r "$script" >/dev/null 2>&1; echo $?)" = 2 ] || bad "no argument must exit 2"
# --field reaches `gh workflow run` as -f, and a field without = is a usage error
echo '[]' >"$tmp/runs"
: >"$tmp/log"
env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_LOG="$tmp/log" FAKE_RUNS="$tmp/runs" "$script" --field release_tag=v1.2.3 release.yml >/dev/null 2>&1
grep -qx 'workflow run release.yml -R o/r --ref develop -f release_tag=v1.2.3' "$tmp/log" || bad "--field did not become -f release_tag=v1.2.3"
[ "$(env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r "$script" --field release_tag release.yml >/dev/null 2>&1; echo $?)" = 2 ] || bad "--field without = must exit 2"

# The workflow: a cron, develop's script, and the workflow named in nightly-signal's list.
wf="$here/../.github/workflows/develop-nightly.yml"
[ -f "$wf" ] || bad "no develop-nightly.yml"
grep -q '^  schedule:' "$wf" || bad "develop-nightly.yml has no schedule"
grep -q 'ref: develop' "$wf" || bad "develop-nightly.yml must check out develop (its cron runs the copy on main)"
for w in vm-linux vm-windows windows webkit; do
    grep -Eq "ci/dispatch-on-develop.sh .*\\b$w\\.yml" "$wf" || bad "develop-nightly.yml does not dispatch $w.yml"
done
grep -Eq 'ci/dispatch-on-develop.sh --field release_tag=.* release\.yml' "$wf" || bad "develop-nightly.yml does not dispatch the release dry run (release.yml with release_tag)"
grep -q 'ci/next-release-tag.sh' "$wf" || bad "develop-nightly.yml does not compute the dry run's tag with ci/next-release-tag.sh"
grep -Eq "ci/dispatch-on-develop.sh --weekday [1-7] mutants\\.yml" "$wf" || bad "develop-nightly.yml does not dispatch mutants.yml weekly"
grep -Eq "ci/dispatch-on-develop.sh --field hour_secs=60 --field max_msi_age_hours=12 soak-windows\\.yml" "$wf" || bad "develop-nightly.yml does not dispatch soak-windows.yml with the 12 minute day (hour_secs=60)"
grep -q "ci/nightly-sweep.sh .*soak-windows" "$here/../.github/workflows/nightly-signal.yml" || bad "nightly-signal.yml's sweep does not list soak-windows (a dispatched run fires no workflow_run)"
grep -q 'actions: write' "$wf" || bad "develop-nightly.yml needs actions: write"

[ "$fail" = 0 ] && echo ok
exit "$fail"
