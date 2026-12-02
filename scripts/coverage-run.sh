#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Runs the Rust tests with coverage (`cargo llvm-cov nextest --no-report <args>`) and sets aside the profile files
# that cannot be read, so the report step that follows merges readable files only (scripts/check.sh runs
# `cargo llvm-cov report` after this script). The instrumented runtime writes one `.profraw` file per process
# when it exits; a process stopped while it writes leaves a short or zeroed file, and `llvm-profdata merge`
# fails on one such file although every test passed. cargo-llvm-cov merges in several batches, so the merge's own
# `--failure-mode=all` does not help when one batch holds only unreadable files. Checking each file first does.
# A dropped file is renamed to `<name>.profraw.dropped` (kept as evidence, no longer merged) and named in a
# warning line (a GitHub annotation in CI), so a loss is never silent. When no readable file is left the report
# fails, and so does the ratchet and diff-coverage gate when the counters really went missing.
# usage: coverage-run.sh <cargo> <nextest args...>      Exit status: the test run's, else 0 (profile files are
# checked after a failed run too).
set -u

[ "$#" -gt 1 ] || {
    echo "usage: coverage-run.sh <cargo> <nextest args...>" >&2
    exit 2
}
cargo=$1
shift

# Property tests draw random cases, so which arm a run reaches would change from run to run, and a 100 % gate
# (scripts/full-coverage-crates.txt) would fail by chance on an arm only a proptest reaches. A fixed seed under
# coverage makes the line set the same every run; ordinary test runs keep their random seeds and keep exploring.
# Set PROPTEST_RNG_SEED to try another seed. Proptest reads the variable when it builds its default config.
PROPTEST_RNG_SEED=${PROPTEST_RNG_SEED:-20261028}
export PROPTEST_RNG_SEED

# The tests run with a resolver that never answers (scripts/dead-resolver.sh), so a test that waits on a real
# resolver fails here with the names it asked for. The crates are fetched first, with the real resolver; the
# build and the run that follow use none. Set COVERAGE_RUN_NO_DEAD_RESOLVER=1 for a run without it (the self-test
# stands in for cargo and has no use for it).
if [ -n "${COVERAGE_RUN_NO_DEAD_RESOLVER:-}" ]; then
    "$cargo" llvm-cov nextest --no-report "$@"
else
    "$cargo" fetch --locked || exit $?
    "$(dirname "$0")/dead-resolver.sh" "$cargo" llvm-cov nextest --no-report "$@"
fi
rc=$?
# A failed test run still gets its profile files checked below, so check.sh can report coverage and the
# full-coverage verdict of a red run (lines that landed uncovered during a red period); the exit status stays the
# tests'. A build failure leaves nothing to report: the missing tool or directory then exits with the tests' status.
fail_or() { [ "$rc" = 0 ] && exit "$1"; exit "$rc"; }

# llvm-profdata of the same LLVM as the instrumented code first: another version rejects its profile format.
profdata=${LLVM_PROFDATA:-}
[ -n "$profdata" ] || profdata=$(find "$(rustc --print sysroot)/lib/rustlib" -name llvm-profdata -type f 2>/dev/null | head -n 1)
[ -n "$profdata" ] || profdata=$(command -v llvm-profdata || true)
[ -n "$profdata" ] || {
    echo "coverage-run: llvm-profdata not found (rustup component add llvm-tools-preview)" >&2
    fail_or 2
}

# The profile files are in the target directory cargo-llvm-cov reports, or in its `llvm-cov-target` subdirectory
# (where `nextest` builds); both are searched, one level deep.
dir=$("$cargo" llvm-cov show-env --sh | sed -n "s/^export CARGO_LLVM_COV_TARGET_DIR=//p" | tr -d "'\"")
[ -d "$dir" ] || {
    echo "coverage-run: the profile directory '$dir' does not exist" >&2
    fail_or 2
}

tmp=$(mktemp -d "${TMPDIR:-/tmp}/coverage-run.XXXXXX") || fail_or 2
trap 'rm -rf "$tmp"' EXIT

# `llvm-profdata show` reads a whole file and fails on a bad one (`error: <file>: <reason>`); eight at a time,
# each failure one tab-separated line (short enough to be written whole).
export profdata
# shellcheck disable=SC2016 # the script text is for the inner shell
find "$dir" "$dir/llvm-cov-target" -maxdepth 1 -name '*.profraw' -type f -print0 2>/dev/null | xargs -0 -r -P 8 -n 32 sh -c '
    for f; do
        err=$("$profdata" show "$f" 2>&1 >/dev/null) && continue
        reason=${err#error: "$f": }
        printf "%s\t%s\n" "$f" "$(printf "%s" "$reason" | tr "\n\t" "  " | cut -c1-200)"
    done' sh >"$tmp/bad" 2>/dev/null

sort -u "$tmp/bad" | while IFS="$(printf '\t')" read -r file reason; do
    [ -n "$file" ] || continue
    mv -f "$file" "$file.dropped" 2>/dev/null || rm -f "$file"
    # The shape of llvm-profdata's own merge warning, which the host lanes' evidence block reads.
    msg="$file: $reason; coverage profile dropped, its counters are missing from the report"
    echo "warning: $msg" >&2
    [ -z "${GITHUB_ACTIONS:-}" ] || echo "::warning title=coverage profile dropped::$msg"
done
exit "$rc"
