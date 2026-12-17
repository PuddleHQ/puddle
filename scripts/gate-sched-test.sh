#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of the concurrent gate runner (scripts/gate-sched.sh) with stub gates, and of the skip of
# the `notices` gate (scripts/check.sh, with a stub cargo in a scratch repository). What it checks:
# gates of different streams overlap; each gate's output stays whole under its `==> <gate>` line;
# any failing stream fails the run with the earliest failed gate's status and log last; a stream
# stops at its first failure; a gate that needs another waits for it and is skipped when it failed;
# PUDDLE_CHECK_SERIAL=1 and a single stream run inline in order; the serial prefix stops the run; CHECK_FAIL_FAST=1
# stops the other streams at the first failure.
# What it cannot see: real gates (each has its own CI step), the timing of a loaded host (the
# overlap check is a rendezvous, so it does not depend on speed), a signal reaching the gates' children.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gate-sched-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$(dirname "$0")/../scripts/test-fail.sh"
# A hook (git-env's victim variables) must not steer the git commands below.
# shellcheck disable=SC2046 # the list is words by design
unset $(git rev-parse --local-env-vars)
# A run under CHECK_FAIL_FAST=1 (a check machine) would stop the scenarios below at their first failure; only S7 asks for it.
unset CHECK_FAIL_FAST

# scenario <name> <serial gates> <gate>...: runs the scheduler with stub gates in the background.
# A gate's behaviour is the file $tmp/<name>/spec/<gate>: "<seconds> <exit status> [<rendezvous>]". The
# stub prints a line, waits, prints another; it records its start and end times. With a rendezvous count N
# it also waits, after it started, until N gates of the scenario have started: that happens only when
# they run at the same time, whatever the host's speed. A scheduler that ran them one after another
# would never get there, so the wait gives up after 120 s and the gate fails.
scenario() {
    name=$1 serial=$2
    shift 2
    d=$tmp/$name
    mkdir -p "$d/spec"
    (
        trap 'echo $? >"$d/rc"' EXIT
        export CHECK_GATE_DONE_DIR="$d/done"
        # shellcheck source=scripts/gate-sched.sh
        . "$here/scripts/gate-sched.sh"
        run_gate() {
            echo "==> $1"
            read -r secs rc meet <"$d/spec/$1"
            date +%s >"$d/start.$1"
            printf '%s' "${CHECK_GATE_DONE_DIR:-unset}" >"$d/env.$1"
            echo "$1 begins"
            tries=0
            while [ -n "${meet:-}" ] && [ "$(find "$d" -name 'start.*' | wc -l)" -lt "$meet" ]; do
                tries=$((tries + 1))
                [ "$tries" -le 120 ] || return 99
                sleep 1
            done
            sleep "$secs"
            echo "$1 ends"
            date +%s >"$d/end.$1"
            return "$rc"
        }
        before_concurrent() { :; }
        serial_gates=$serial
        run_gates "$@"
    ) >"$d/out" 2>"$d/err" &
}
spec() { printf '%s\n' "$3" >"$tmp/$1/spec/$2"; } # spec <scenario> <gate> "<seconds> <status>"

# S1: three streams overlap (each gate waits for the other two to have started), and each gate's lines
# stay together.
mkdir -p "$tmp/s1/spec"
for g in clippy ui notices; do spec s1 $g "0 0 3"; done
scenario s1 "" clippy ui notices
# S2: two failures in two streams; a stream stops at its first failure; the third stream completes.
mkdir -p "$tmp/s2/spec"
spec s2 clippy "1 0"; spec s2 doc "1 3"; spec s2 coverage "1 0"
spec s2 ui "1 0"; spec s2 ui-e2e "1 4"; spec s2 notices "1 0"
scenario s2 "" clippy ui doc ui-e2e coverage notices
# S3: coverage waits for ui; ui fails: coverage is skipped, ui's status is the run's.
mkdir -p "$tmp/s3/spec" "$tmp/s3b/spec"
spec s3 ui "2 0"; spec s3 coverage "1 0"; spec s3 clippy "1 0"
scenario s3 "" clippy ui coverage
spec s3b ui "1 5"; spec s3b coverage "1 0"; spec s3b clippy "1 0"
scenario s3b "" clippy ui coverage
# S4: PUDDLE_CHECK_SERIAL=1 runs inline in the given order, with none of the scheduler's lines.
mkdir -p "$tmp/s4/spec"
spec s4 clippy "0 0"; spec s4 ui "0 0"; spec s4 notices "0 0"
PUDDLE_CHECK_SERIAL=1 scenario s4 "" clippy ui notices
# S5: the serial prefix stops the run at its first failure; the same gate twice runs once.
mkdir -p "$tmp/s5/spec"
spec s5 fmt "0 2"; spec s5 typos "0 0"; spec s5 clippy "0 0"; spec s5 ui "0 0"
scenario s5 "fmt typos" fmt typos fmt clippy ui
# S6: a gate of the run that is not in the prefix list (hooks) goes to the streams even when it stands between two prefix gates:
# the prefix gates after it still run first, one at a time, and hooks overlaps the other streams.
mkdir -p "$tmp/s6/spec"
spec s6 fmt "0 0"; spec s6 hooks "0 0 2"; spec s6 typos "0 0"; spec s6 clippy "0 0 2"
scenario s6 "fmt typos" fmt hooks typos clippy
# S7: CHECK_FAIL_FAST=1: quality fails at once; the slow gates of the other streams are stopped, not waited for, and the gate queued
# behind them never starts. The run's status is quality's.
mkdir -p "$tmp/s7/spec"
spec s7 quality "0 6"; spec s7 coverage "60 0"; spec s7 ui "60 0"; spec s7 openapi "0 0"
CHECK_FAIL_FAST=1 scenario s7 "" quality coverage openapi ui
# S8 to S11: mutants gets a stream of its own only when the host has room (mutants_spare): load under 60 % of the cores and 40 GB free.
# S8 idle host: mutants and clippy overlap (rendezvous). S9 busy host (5-minute load 6 on 8 cores): mutants queues behind clippy in the rust stream.
# S10 idle but short of disk: queues too. S11 forced on (CHECK_MUTANTS_PARALLEL=1) on a busy host: overlaps.
echo "0.10 1.00 3.00 1/200 1" >"$tmp/load-idle"
echo "0.10 6.00 3.00 1/200 1" >"$tmp/load-busy"
for n in s8 s9 s10 s11; do
    mkdir -p "$tmp/$n/spec"
    spec $n clippy "1 0"; spec $n mutants "1 0"; spec $n notices "0 0"
done
spec s8 clippy "0 0 3"; spec s8 mutants "0 0 3"; spec s8 notices "0 0 3"; spec s11 clippy "0 0 3"; spec s11 mutants "0 0 3"; spec s11 notices "0 0 3"
CHECK_LOAD_CORES=8 CHECK_LOADAVG_FILE=$tmp/load-idle CHECK_MUTANTS_FREE_GB=100 scenario s8 "" clippy mutants notices
CHECK_LOAD_CORES=8 CHECK_LOADAVG_FILE=$tmp/load-busy CHECK_MUTANTS_FREE_GB=100 scenario s9 "" clippy mutants notices
CHECK_LOAD_CORES=8 CHECK_LOADAVG_FILE=$tmp/load-idle CHECK_MUTANTS_FREE_GB=39 scenario s10 "" clippy mutants notices
CHECK_MUTANTS_PARALLEL=1 CHECK_LOAD_CORES=8 CHECK_LOADAVG_FILE=$tmp/load-busy CHECK_MUTANTS_FREE_GB=1 scenario s11 "" clippy mutants notices
wait

rc_of() { cat "$tmp/$1/rc"; }
lines_of() { grep -c "$2" "$tmp/$1/out" || true; }

# S1
[ "$(rc_of s1)" = 0 ] || fail "s1: exit $(rc_of s1)"
for g in clippy ui notices; do
    [ "$(lines_of s1 "^==> $g\$")" = 1 ] || fail "s1: $g's ==> line is not there exactly once"
    # begins, ends and the ok line follow the header with nothing between them
    grep -A3 "^==> $g\$" "$tmp/s1/out" | tail -n 3 | tr '\n' '|' | grep -q "^$g begins|$g ends|-- $g: ok, [0-9]* s|\$" ||
        fail "s1: the output of $g is split or incomplete"
done
for g in clippy ui notices; do
    [ -e "$tmp/s1/start.$g" ] || fail "s1: $g never started: the gates did not overlap"
done
grep -q '^check: 3 streams' "$tmp/s1/out" || fail "s1: no summary line"

for g in clippy ui notices; do
    [ -e "$tmp/s1/done/$g" ] || fail "s1: no gate-done marker for $g"
done
# A gate's own processes never see the marker directory: a check.sh that a gate starts would write markers for gates that are not done.
for g in clippy ui notices; do
    [ "$(cat "$tmp/s1/env.$g")" = unset ] || fail "s1: gate $g saw CHECK_GATE_DONE_DIR ($(cat "$tmp/s1/env.$g"))"
done

# S2
[ "$(rc_of s2)" = 3 ] || fail "s2: exit $(rc_of s2), expected the earliest failure's 3 (doc)"
grep -q '^-- coverage: skipped' "$tmp/s2/out" || fail "s2: coverage ran or was not reported after doc failed"
grep -q '^-- notices: ok' "$tmp/s2/out" || fail "s2: the misc stream did not finish"
[ ! -e "$tmp/s2/start.coverage" ] || fail "s2: coverage started after its stream failed"
[ "$(grep '^==> ' "$tmp/s2/out" | tail -n 1)" = "==> doc" ] || fail "s2: the earliest failed gate (doc) is not the last ==> line"
[ "$(grep '^==> ' "$tmp/s2/out" | tail -n 2 | head -n 1)" = "==> ui-e2e" ] || fail "s2: failures are not printed in reverse run order"
grep -q '^check: failed: doc ui-e2e' "$tmp/s2/out" || fail "s2: failed gates not listed in run order"

# a gate that failed has ended too (its marker is there); a skipped one never ran (none)
for g in clippy doc ui ui-e2e notices; do
    [ -e "$tmp/s2/done/$g" ] || fail "s2: no gate-done marker for $g"
done
[ ! -e "$tmp/s2/done/coverage" ] || fail "s2: a gate-done marker for the skipped coverage"

# S3
[ "$(rc_of s3)" = 0 ] || fail "s3: exit $(rc_of s3)"
[ "$(cat "$tmp/s3/start.coverage")" -ge "$(cat "$tmp/s3/end.ui")" ] || fail "s3: coverage started before ui finished"
[ "$(rc_of s3b)" = 5 ] || fail "s3b: exit $(rc_of s3b), expected ui's 5"
grep -q '^-- coverage: skipped (needs ui' "$tmp/s3b/out" || fail "s3b: coverage was not skipped for the failed ui"
[ ! -e "$tmp/s3b/start.coverage" ] || fail "s3b: coverage ran without ui"
[ ! -e "$tmp/s3b/done/coverage" ] || fail "s3b: a gate-done marker for the skipped coverage"

# S4
[ "$(rc_of s4)" = 0 ] || fail "s4: exit $(rc_of s4)"
[ "$(grep '^==> ' "$tmp/s4/out" | tr '\n' ' ')" = "==> clippy ==> ui ==> notices " ] || fail "s4: gates not run in order"
! grep -q '^--\|^check:' "$tmp/s4/out" || fail "s4: the inline run printed scheduler lines"

for g in clippy ui notices; do
    [ -e "$tmp/s4/done/$g" ] || fail "s4: no gate-done marker for the inline gate $g"
done

# S5
[ "$(rc_of s5)" = 2 ] || fail "s5: exit $(rc_of s5), expected fmt's 2"
[ ! -e "$tmp/s5/start.typos" ] && [ ! -e "$tmp/s5/start.clippy" ] || fail "s5: a gate ran after the prefix failed"
[ ! -e "$tmp/s5/done/typos" ] && [ ! -e "$tmp/s5/done/clippy" ] || fail "s5: a marker for a gate that never ran"

# S6
[ "$(rc_of s6)" = 0 ] || fail "s6: exit $(rc_of s6)"
[ "$(cat "$tmp/s6/end.typos")" -le "$(cat "$tmp/s6/start.hooks")" ] || fail "s6: hooks started before the prefix gate typos ended"
[ -e "$tmp/s6/start.hooks" ] && [ -e "$tmp/s6/start.clippy" ] || fail "s6: hooks and clippy did not overlap (rendezvous)"
grep -q '^-- hooks: ok' "$tmp/s6/out" || fail "s6: hooks was not reported"

# S7
[ "$(rc_of s7)" = 6 ] || fail "s7: exit $(rc_of s7), expected quality's 6"
grep -q '^check: fail fast (CHECK_FAIL_FAST=1): quality failed' "$tmp/s7/out" || fail "s7: no fail-fast line"
for g in coverage ui openapi; do
    grep -q "^-- $g: STOPPED (fail fast" "$tmp/s7/out" || fail "s7: $g was not reported as stopped"
    [ ! -e "$tmp/s7/end.$g" ] || fail "s7: $g ran to its end after quality failed"
done
[ ! -e "$tmp/s7/start.openapi" ] || fail "s7: openapi started after quality failed"
[ "$(grep '^==> ' "$tmp/s7/out" | tail -n 1)" = "==> quality" ] || fail "s7: the failed gate's log is not printed last"
[ "$(($(date +%s) - $(cat "$tmp/s7/start.quality")))" -lt 50 ] || fail "s7: the run waited for the slow gates"

# The notices skip: a scratch repository with this check.sh and a stub cargo and cargo-about.
n=$tmp/notices
mkdir -p "$n/scripts" "$n/bin" "$n/crates/xtask/src" "$n/ui" "$n/crates/a"
cp "$here/scripts/check.sh" "$here/scripts/gate-sched.sh" "$n/scripts/"
printf '# lock\n' >"$n/Cargo.lock"
printf 'accepted = []\n' >"$n/about.toml"
printf '{}\n' >"$n/ui/package-lock.json"
printf '[package]\nname = "a"\n' >"$n/crates/a/Cargo.toml"
printf 'fn main() {}\n' >"$n/crates/xtask/src/main.rs"
printf '#!/bin/sh\necho "cargo-about 0.0.0"\n' >"$n/bin/cargo-about"
cat >"$n/bin/cargo" <<'STUB'
#!/bin/sh
# Stub cargo: records the call; fails when asked to (STUB_OFFLINE_RC / STUB_ONLINE_RC).
echo "$*" >>"$(dirname "$0")/calls"
for a; do
    [ "$a" != --offline ] || exit "${STUB_OFFLINE_RC:-0}"
done
exit "${STUB_ONLINE_RC:-0}"
STUB
chmod +x "$n/bin/cargo" "$n/bin/cargo-about"
(cd "$n" && git init -q && git add . && git -c user.email=t@example.org -c user.name=t commit -q -m init)
notices() { # notices <rc file>: one run of the gate; prints its output
    (cd "$n" && CARGO="$n/bin/cargo" CARGO_TARGET_DIR="$n/target" PATH="$n/bin:$PATH" sh scripts/check.sh notices 2>&1)
}
calls() { [ -f "$n/bin/calls" ] && wc -l <"$n/bin/calls" || echo 0; }

out=$(notices) || fail "notices: the first run failed: $out"
[ "$(calls)" = 1 ] || fail "notices: expected one cargo call on the first run, got $(calls)"
grep -q -- '--offline' "$n/bin/calls" || fail "notices: the first call was not offline"
out=$(notices) || fail "notices: the second run failed: $out"
printf '%s\n' "$out" | grep -q 'notices: skipped' || fail "notices: an unchanged run was not skipped"
[ "$(calls)" = 1 ] || fail "notices: the skipped run called cargo"
echo "# changed" >>"$n/Cargo.lock"
out=$(notices) || fail "notices: the run after a lock change failed: $out"
[ "$(calls)" = 2 ] || fail "notices: a changed Cargo.lock did not run the gate"
for f in about.toml ui/package-lock.json crates/a/Cargo.toml crates/xtask/src/main.rs; do
    out=$(notices) # re-stamp on the current bytes
    before=$(calls)
    echo "# $f changed" >>"$n/$f"
    notices >/dev/null || fail "notices: the run after a change of $f failed"
    [ "$(calls)" = $((before + 1)) ] || fail "notices: a change of $f did not run the gate"
done
before=$(calls)
CHECK_NO_SKIP=1 notices >/dev/null || fail "notices: CHECK_NO_SKIP=1 run failed"
[ "$(calls)" = $((before + 1)) ] || fail "notices: CHECK_NO_SKIP=1 did not run the gate"
# A failing run leaves no stamp, so the next run runs again; the offline failure falls back online.
echo "# broken" >>"$n/Cargo.lock"
before=$(calls)
STUB_OFFLINE_RC=1 STUB_ONLINE_RC=1 notices >/dev/null && fail "notices: a failing gate passed"
[ "$(calls)" = $((before + 2)) ] || fail "notices: a failing offline run was not retried online"
STUB_OFFLINE_RC=1 STUB_ONLINE_RC=1 notices >/dev/null && fail "notices: a failed run left a stamp that skipped the next"
before=$(calls)
out=$(STUB_OFFLINE_RC=1 notices) || fail "notices: the online fallback did not pass: $out"
[ "$(calls)" = $((before + 2)) ] || fail "notices: the offline failure did not fall back to the online run"
# The stamp CI keeps in a cache entry: `--stamp-key notices` prints what a pass writes, CHECK_STAMP_DIR moves the
# file out of target/, and a stamp restored from an entry skips the gate.
echo "# stamp dir" >>"$n/Cargo.lock"
key=$(cd "$n" && PATH="$n/bin:$PATH" sh scripts/check.sh --stamp-key notices) || fail "stamp-key: the key was not printed"
[ -n "$key" ] || fail "stamp-key: empty key"
before=$(calls)
(cd "$n" && CHECK_STAMP_DIR="$n/stamps" CARGO="$n/bin/cargo" CARGO_TARGET_DIR="$n/target2" PATH="$n/bin:$PATH" sh scripts/check.sh notices >/dev/null 2>&1) ||
    fail "stamp-dir: the run with CHECK_STAMP_DIR failed"
[ "$(calls)" = $((before + 1)) ] || fail "stamp-dir: a stamp elsewhere skipped the first run"
[ "$(cat "$n/stamps/notices")" = "$key" ] || fail "stamp-key: the stamp is not the printed key"
[ ! -e "$n/target2/check-stamps" ] || fail "stamp-dir: a stamp was written under target/ despite CHECK_STAMP_DIR"
out=$(cd "$n" && CHECK_STAMP_DIR="$n/stamps" CARGO="$n/bin/cargo" CARGO_TARGET_DIR="$n/target2" PATH="$n/bin:$PATH" sh scripts/check.sh notices 2>&1) ||
    fail "stamp-dir: the restored-stamp run failed: $out"
printf '%s\n' "$out" | grep -q 'notices: skipped' || fail "stamp-dir: a stamp restored from a cache entry did not skip the gate"
[ "$(calls)" = $((before + 1)) ] || fail "stamp-dir: the skipped run called cargo"
echo "# stamp dir 2" >>"$n/Cargo.lock"
[ "$(cd "$n" && PATH="$n/bin:$PATH" sh scripts/check.sh --stamp-key notices)" != "$key" ] || fail "stamp-key: a changed Cargo.lock kept the key"
(cd "$n" && sh scripts/check.sh --stamp-key clippy >/dev/null 2>&1) && fail "stamp-key: an unknown gate was accepted"
# A diff-coverage-fast that has nothing to measure ends that gate, not the run: the gate after it still runs. A scratch repository with
# this check.sh, stub scripts for what the gate asks (the crates the diff touches) and a stub `standalone` gate.
d=$tmp/dcf
mkdir -p "$d/scripts" "$d/bin"
cp "$here/scripts/check.sh" "$here/scripts/gate-sched.sh" "$d/scripts/"
printf '#!/bin/sh\necho HEAD\n' >"$d/scripts/diff-base.sh"
cat >"$d/scripts/diff-coverage-crates.sh" <<'STUB'
#!/bin/sh
printf '%s' "${STUB_CRATES:-}"
STUB
cat >"$d/scripts/check-standalone.sh" <<'STUB'
#!/bin/sh
echo "$0 $*" >>"$(dirname "$0")/../standalone.calls"
STUB
printf '#!/bin/sh\nexit 0\n' >"$d/scripts/check-product-name.sh"
mkdir -p "$d/ci"
# Every ci/*-test.sh that check.sh names gets a stub, so a test added there cannot break this scratch run.
ci_tests=$(grep -o 'ci/[A-Za-z0-9_-]*-test\.sh' "$here/scripts/check.sh" | sort -u)
[ -n "$ci_tests" ] || fail "ci stubs: check.sh names no ci/*-test.sh, the grep that derives the stubs found nothing"
for t in $ci_tests; do printf '#!/bin/sh\nexit 0\n' >"$d/$t"; done
printf '#!/bin/sh\nexit 1\n' >"$d/bin/pkg-config"
chmod +x "$d"/scripts/*.sh "$d"/ci/*.sh "$d/bin/pkg-config"
(cd "$d" && git init -q && git add . && git -c user.email=t@example.org -c user.name=t commit -q -m init)
dcf() { # dcf <crates the stub reports> <gate>...: one run of check.sh; prints its output
    crates=$1
    shift
    : >"$d/standalone.calls"
    (cd "$d" && env CI= STUB_CRATES="$crates" PATH="$d/bin:$PATH" sh scripts/check.sh "$@" 2>&1)
}
for crates in "" "*"; do
    out=$(dcf "$crates" diff-coverage-fast standalone) || fail "diff-coverage-fast (crates '$crates') then standalone: the run failed: $out"
    [ -s "$d/standalone.calls" ] || fail "diff-coverage-fast (crates '$crates') ended the run: standalone, named after it, never ran"
    printf '%s\n' "$out" | grep -q '^==> standalone$' || fail "diff-coverage-fast (crates '$crates'): standalone did not start"
done
if [ "$(uname -s)" = Linux ]; then
    out=$(dcf puddle-app diff-coverage-fast standalone) || fail "diff-coverage-fast (only puddle-app) then standalone: the run failed: $out"
    printf '%s\n' "$out" | grep -q 'only puddle-app changed' || fail "diff-coverage-fast (only puddle-app): the skip was not taken"
    [ -s "$d/standalone.calls" ] || fail "diff-coverage-fast (only puddle-app) ended the run: standalone never ran"
fi
echo "gate-sched-test: ok"

# S8 to S11
for n in s8 s9 s10 s11; do [ "$(rc_of $n)" = 0 ] || fail "$n: exit $(rc_of $n)"; done
grep -q 'stream rust: clippy$' "$tmp/s8/err" || fail "s8: clippy is not alone in the rust stream"
grep -q 'stream mut: mutants' "$tmp/s8/err" || fail "s8: no mut stream on an idle host"
for n in s9 s10; do
    ! grep -q 'stream mut' "$tmp/$n/err" || fail "$n: mutants got its own stream without room"
    grep -q 'stream rust: clippy mutants' "$tmp/$n/err" || fail "$n: mutants is not queued in the rust stream"
    [ "$(cat "$tmp/$n/start.mutants")" -ge "$(cat "$tmp/$n/end.clippy")" ] || fail "$n: mutants started before clippy ended"
done
grep -q 'stream mut: mutants' "$tmp/s11/err" || fail "s11: forced parallel mutants has no stream"
