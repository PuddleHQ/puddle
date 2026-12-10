#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/nightly-sweep.sh with a stub `gh` and a stub ci/nightly-issue.sh (copied next to a copy of the
# sweep) that record their calls. Not seen: the real `gh`, the cron.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/nightly-sweep-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$(dirname "$0")/../scripts/test-fail.sh"

cp "$here/nightly-sweep.sh" "$tmp/nightly-sweep.sh"
cat >"$tmp/nightly-issue.sh" <<'STUB'
#!/bin/sh
echo "$*" >>"$ISSUE_LOG"
[ "$1" = broken ] && exit 1
exit 0
STUB
cat >"$tmp/gh" <<'STUB'
#!/bin/sh
echo "$*" >>"$GH_LOG"
case "$*" in
*broken.yml*) exit 1 ;;
*vm-linux.yml*) printf '%s\t%s\t%s\t%s\n' failure https://example.test/runs/11 redsha 2026-12-10T21:40:00Z ;;
*webkit.yml*) printf '%s\t%s\t%s\t%s\n' success https://example.test/runs/22 greensha 2026-12-10T21:10:00Z ;;
*old.yml*) printf '%s\t%s\t%s\t%s\n' failure https://example.test/runs/33 oldsha 2026-12-10T10:00:00Z ;;
esac
STUB
chmod +x "$tmp/gh" "$tmp/nightly-sweep.sh" "$tmp/nightly-issue.sh"
export GH_LOG="$tmp/gh.log" ISSUE_LOG="$tmp/issue.log" NIGHTLY_GH="$tmp/gh"
NIGHTLY_NOW=$(date -u -d 2026-12-10T21:50:00Z +%s)
export NIGHTLY_NOW

sweep() { : >"$GH_LOG"; : >"$ISSUE_LOG"; got=0; "$tmp/nightly-sweep.sh" "$@" >"$tmp/out" 2>&1 || got=$?; }

sweep 90 vm-linux webkit old none
[ "$got" = 0 ] || fail "exit $got: $(cat "$tmp/out")"
grep -q -- '--branch develop --event workflow_dispatch --status completed' "$GH_LOG" || fail "run list not scoped to finished manual runs on develop: $(cat "$GH_LOG")"
grep -qx 'vm-linux failure https://example.test/runs/11 redsha develop' "$ISSUE_LOG" || fail "red run not handed over: $(cat "$ISSUE_LOG")"
grep -qx 'webkit success https://example.test/runs/22 greensha develop' "$ISSUE_LOG" || fail "green run not handed over: $(cat "$ISSUE_LOG")"
[ "$(wc -l <"$ISSUE_LOG")" = 2 ] || fail "a run outside the window or no run must not be handed over: $(cat "$ISSUE_LOG")"
grep -q 'old: newest run ended' "$tmp/out" || fail "old run: no skip line"
sweep 20 webkit
[ ! -s "$ISSUE_LOG" ] || fail "a run older than the window must be skipped"
sweep 90 broken
[ "$got" = 1 ] || fail "a failing gh must exit 1, got $got"
[ "$("$tmp/nightly-sweep.sh" 90 >/dev/null 2>&1; echo $?)" = 2 ] || fail "wrong argument count must exit 2"
echo "nightly-sweep-test: ok"
