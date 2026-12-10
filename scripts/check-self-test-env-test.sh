#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Every script self-test that scripts/check.sh and scripts/hooks-gate.list run must pass with the environment of a pull request job
# (PR_TITLE, PR_BODY, PR_NUMBER, GH_TOKEN, GITHUB_TOKEN set, as ci.yml sets them for the silent-revert step), not only in a shell that
# has none of them: a self-test builds its own fixture, so a value it inherits from the caller changes what the fixture means. The
# silent-revert self-test passed locally and failed in CI that way, because the real pull request title replaced its fixture's subjects.
# This runs each wired self-test with those variables set; a failing one must unset them (or set its own) before building its fixture.
#   scripts/check-self-test-env-test.sh
# Not seen: a self-test that nothing wires into check.sh or hooks-gate.list (CI never runs it either), and variables other than these.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/scripts/test-fail.sh"

# `<path> --self-test` (a Python script is run by python3 -I, as check.sh does) or `<path> self-test` (ci/fork-upkeep.py).
cmds=$(grep -ohE '(scripts|ci)/[A-Za-z0-9_./-]+ (--self-test|self-test)' scripts/check.sh scripts/hooks-gate.list | sort -u)
n=$(printf '%s\n' "$cmds" | grep -c .)
# Fewer than this means the scan above stopped matching how the wiring is written, not that the repository lost its self-tests.
[ "$n" -ge 20 ] || fail "found only $n wired self-tests in scripts/check.sh and scripts/hooks-gate.list: the scan no longer matches"
printf '%s\n' "$cmds" | grep -qx 'scripts/check-silent-revert.sh --self-test' || fail "the silent-revert self-test is not among the wired ones"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/selftestenv.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

i=0
printf '%s\n' "$cmds" | {
    while IFS= read -r line; do
        i=$((i + 1))
        script=${line%% *}
        arg=${line#* }
        case $script in *.py) run="python3 -I $script $arg" ;; *) run="$script $arg" ;; esac
        (
            PR_TITLE='ci: x' PR_BODY='ci: x' PR_NUMBER=1 GH_TOKEN=x GITHUB_TOKEN=x
            export PR_TITLE PR_BODY PR_NUMBER GH_TOKEN GITHUB_TOKEN
            # shellcheck disable=SC2086 # $run is a command and its arguments, split on purpose
            $run >"$tmp/$i.log" 2>&1 || echo "$?" >"$tmp/$i.rc"
        ) &
        echo "$line" >"$tmp/$i.cmd"
        # A few at a time: the self-tests build throwaway repositories and share nothing.
        [ $((i % 6)) -ne 0 ] || wait
    done
    wait
}

bad=0
for cmdfile in "$tmp"/*.cmd; do
    idx=$(basename "$cmdfile" .cmd)
    [ -f "$tmp/$idx.rc" ] || continue
    bad=$((bad + 1))
    echo "self-test with PR_TITLE='ci: x' set failed (status $(cat "$tmp/$idx.rc")): $(cat "$cmdfile")" >&2
    tail -n 15 "$tmp/$idx.log" >&2
done
[ "$bad" = 0 ] || fail "$bad of $n self-tests depend on the caller's PR environment: unset PR_TITLE PR_BODY PR_NUMBER GH_TOKEN GITHUB_TOKEN at the top of the self-test, before building its fixture"
echo "check-self-test-env-test: ok ($n self-tests with the PR environment set)"
