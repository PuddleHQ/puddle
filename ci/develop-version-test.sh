#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/develop-version.sh: a develop build sorts above the newest release, a numbered workspace is
# left alone, and a bad tag or build number is refused.
set -uo pipefail

script=$(cd "$(dirname "$0")" && pwd)/develop-version.sh
fail=0
bad() { echo "develop-version-test: FAIL: $*" >&2; fail=1; }
want() { # want <expected> <args...>
    expected=$1
    shift
    got=$("$script" "$@" 2>/dev/null) || got="exit $?"
    [ "$got" = "$expected" ] || bad "$*: wanted '$expected', got '$got'"
}

want 0.0.475 0.0.0 475
want 0.0.475 0.0.0 475 ""
want 0.2.475 0.0.0 475 v0.1.0
want 0.2.475 0.0.0 475 v0.1.7
want 1.1.9 0.0.0 9 v1.0.3
want 0.1.0 0.1.0 475 v0.1.0
want 0.0.0 0.0.0 "" v0.1.0
for args in "0.0.0 x1 v0.1.0" "0.0.0 70000 v0.1.0" "0.0.0 5 0.1.0" "0.0.0 5 v0.1" "0.0.0 5 v0.1.0.1" "0.0.0 5 v0.255.0" "0.0.0"; do
    # shellcheck disable=SC2086
    if "$script" $args >/dev/null 2>&1; then bad "accepted: $args"; fi
done

# The reason of the 1603: the stamp must compare above the release it follows (field by field, numerically).
v=$("$script" 0.0.0 1 v0.1.0)
[ "$(printf '%s\n%s\n' 0.1.0 "$v" | sort -V | tail -n 1)" = "$v" ] || bad "$v does not sort above 0.1.0"

if [ "$fail" = 0 ]; then echo "develop-version-test: ok"; else exit 1; fi
