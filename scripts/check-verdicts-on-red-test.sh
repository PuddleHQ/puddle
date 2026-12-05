#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of the `coverage` and `ui` gates of scripts/check.sh when something in them is red: the diff-coverage verdict must still
# be printed, and the gate must still fail. The real check.sh runs in a scratch tree with stubbed tools (cargo, node, npm, the
# coverage runner), each exiting with a status the test sets, so no build or test runs. Cases: ratchet red, full-coverage red, diff-coverage
# red, all green (must pass), tests red (coverage gate), vitest red (ui gate). Before the change `set -e` ended both gates at the first red
# step and the diff-coverage verdict never printed (a push run to develop then accepted uncovered lines in light CI mode, 2026-12-04).
# Not seen: what the real ratchet or diff-coverage script say (their own tests cover that).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/check-verdicts-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/scripts/test-fail.sh"
# A hook (git-env's victim variables) must not steer anything below.
# shellcheck disable=SC2046 # the list is words by design
unset $(git rev-parse --local-env-vars)

tree=$tmp/tree
mkdir -p "$tree/scripts" "$tree/ui/scripts" "$tree/ui/coverage" "$tree/bin" "$tree/target"
cp "$here/scripts/check.sh" "$here/scripts/gate-sched.sh" "$tree/scripts/"
# The helpers check.sh sources or runs that matter here are stubbed below; copy the rest of what it reads at start-up.
for f in "$here"/scripts/check-tmp-guard.sh "$here"/scripts/tmp-guard.sh; do [ ! -f "$f" ] || cp "$f" "$tree/scripts/"; done
printf 'pass\n' >"$tree/scripts/coverage-crates.py"
# shellcheck disable=SC2016 # the stub's own $TESTS_RC, not this shell's
printf '#!/bin/sh\nexit "${TESTS_RC:-0}"\n' >"$tree/scripts/coverage-run.sh"
printf '#!/bin/sh\necho base0\n' >"$tree/scripts/diff-base.sh"
printf 'fake\n' >"$tree/scripts/full-coverage-crates.txt"
: >"$tree/scripts/full-coverage-exclusions.txt"
: >"$tree/scripts/diff-coverage-exclusions"
chmod +x "$tree"/scripts/*.sh "$tree/scripts/coverage-crates.py"

# cargo: `llvm-cov report ... --output-path F` writes F; every call is logged to $CARGO_LOG; a call whose arguments contain
# $CARGO_FAIL fails (status 1); everything else succeeds.
cat >"$tree/bin/cargo" <<'STUB'
#!/bin/sh
echo "$*" >>"${CARGO_LOG:-/dev/null}"
prev=
for a in "$@"; do
    [ "$prev" != --output-path ] || echo "SF:x" >"$a"
    prev=$a
done
case " $* " in *" ${CARGO_FAIL:-no-such-arg} "*) exit 1 ;; esac
exit 0
STUB
# node: names the script it runs and exits with that script's status from the environment.
cat >"$tree/bin/node" <<'STUB'
#!/bin/sh
case $1 in
*/coverage-ratchet.ts) echo "stub: coverage ratchet"; exit "${RATCHET_RC:-0}" ;;
*/ui-coverage-ratchet.ts) echo "stub: ui ratchet"; exit "${RATCHET_RC:-0}" ;;
*/full-coverage.ts) echo "stub: full-coverage"; exit "${FULLCOV_RC:-0}" ;;
*/diff-coverage.ts)
    label=
    while [ $# -gt 0 ]; do [ "$1" != --label ] || label=$2; shift; done
    echo "stub: VERDICT $label"
    exit "${DIFFCOV_RC:-0}" ;;
*) exit 0 ;;
esac
STUB
# npm: `npm test` is vitest: it leaves an lcov report and exits with UI_TEST_RC; every other command succeeds.
cat >"$tree/bin/npm" <<'STUB'
#!/bin/sh
if [ "$1" = test ]; then
    mkdir -p coverage
    echo "SF:x" >coverage/lcov.info
    exit "${UI_TEST_RC:-0}"
fi
exit 0
STUB
chmod +x "$tree/bin/cargo" "$tree/bin/node" "$tree/bin/npm"
for t in uname dirname basename awk sed grep cat mkdir rm date cp mktemp find tee head tail sort tr wc sleep nproc python3 sh git env; do
    p=$(command -v "$t" 2>/dev/null || true)
    [ -z "$p" ] || ln -sf "$p" "$tree/bin/$t"
done

# run <name> <gate> [VAR=value...]: the real script on the stubbed tree; output in $tmp/<name>.out, status in $tmp/<name>.rc.
run() {
    name=$1 gate=$2
    shift 2
    rc=0
    (cd "$tree" && env -u CI -u DIFF_BASE -u GITHUB_ACTIONS PATH="$tree/bin" CARGO_TARGET_DIR="$tree/target" \
        CHECK_LOAD_WAIT=0 PUDDLE_CHECK_SERIAL=1 "$@" scripts/check.sh "$gate") >"$tmp/$name.out" 2>&1 || rc=$?
    echo "$rc" >"$tmp/$name.rc"
}
rc() { cat "$tmp/$1.rc"; }
said() { grep -q "$2" "$tmp/$1.out" || fail "$1: expected '$2' in: $(cat "$tmp/$1.out")"; }

# All green: both gates pass and print the diff-coverage verdict.
run cov-green coverage
[ "$(rc cov-green)" = 0 ] || fail "green coverage gate failed: $(cat "$tmp/cov-green.out")"
said cov-green 'VERDICT diff-coverage (rust)'
run ui-green ui
[ "$(rc ui-green)" = 0 ] || fail "green ui gate failed: $(cat "$tmp/ui-green.out")"
said ui-green 'VERDICT diff-coverage (ui)'

# Each red step fails the gate and the diff-coverage verdict is still printed.
for red in RATCHET_RC FULLCOV_RC DIFFCOV_RC; do
    run "cov-$red" coverage "$red=1"
    [ "$(rc "cov-$red")" != 0 ] || fail "coverage gate passed with $red=1"
    said "cov-$red" 'VERDICT diff-coverage (rust)'
done
said cov-FULLCOV_RC 'stub: coverage ratchet'
said cov-RATCHET_RC 'stub: full-coverage'
for red in RATCHET_RC DIFFCOV_RC; do
    run "ui-$red" ui "$red=1"
    [ "$(rc "ui-$red")" != 0 ] || fail "ui gate passed with $red=1"
    said "ui-$red" 'VERDICT diff-coverage (ui)'
done

# Red tests: the gate fails and the diff-coverage verdict (of the red run) is printed.
run cov-tests coverage TESTS_RC=7
[ "$(rc cov-tests)" = 7 ] || fail "red tests did not fail the coverage gate with their status: $(cat "$tmp/cov-tests.out")"
said cov-tests 'VERDICT diff-coverage (rust, red run)'
run ui-tests ui UI_TEST_RC=1
[ "$(rc ui-tests)" != 0 ] || fail "red vitest did not fail the ui gate"
said ui-tests 'VERDICT diff-coverage (ui, red run)'

# A gate that runs several unrelated steps runs the rest after a red one and still fails.
# gate, the failing cargo argument, and a later cargo call that must still have been made.
later() {
    name=$1 gate=$2 fail=$3 want=$4
    : >"$tmp/$name.cargo"
    run "$name" "$gate" CARGO_LOG="$tmp/$name.cargo" CARGO_FAIL="$fail"
    [ "$(rc "$name")" != 0 ] || fail "$name: the $gate gate passed with a red '$fail' step: $(cat "$tmp/$name.out")"
    grep -q -- "$want" "$tmp/$name.cargo" || fail "$name: the $gate gate stopped at '$fail' and never ran '$want': $(cat "$tmp/$name.cargo")"
}
later test-red test --workspace tokio-yamux
later dormant-red dormant dormant properties
echo "check-verdicts-on-red-test: ok"
