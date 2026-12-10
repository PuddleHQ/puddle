#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Sourced by ci/scope-test.sh: the `deferred` outputs of ci/scope.sh (ci-deferred.yml).
# shellcheck shell=bash disable=SC2154 # `bad`, `scope` and `tmp` are shared with ci/scope-test.sh, which sources this file
# deferred_want <label> <expected "advisories advisories_npm hooks"> <light|full> <paths...>
deferred_want() {
    local label=$1 exp=$2 mode=$3 got
    shift 3
    local on=off
    [ "$mode" = light ] && on=on
    got=$(printf '%s\n' "$@" | env "PUDDLE_LIGHT_CI=$on" GITHUB_EVENT_NAME=pull_request PR_BASE_REF=develop "$scope" deferred-classify | sort |
        awk -F= '{v[$1]=$2} END {print v["advisories"], v["advisories_npm"], v["hooks"]}')
    [ "$got" = "$exp" ] || bad "deferred $label: got '$got', want '$exp'"
}
deferred_want "docs only" "false false false" light docs/a.md
deferred_want "crate source only" "false false false" light crates/puddle-store/src/lib.rs
deferred_want "root lock file" "true false false" light Cargo.lock
deferred_want "fuzz lock file" "true false false" light fuzz/Cargo.lock
deferred_want "crate manifest" "true false false" light crates/puddle-store/Cargo.toml
deferred_want "deny config" "true false false" full deny.toml
deferred_want "ui lock file" "false true false" light ui/package-lock.json
deferred_want "ui audit exceptions" "false true false" full ui/audit-exceptions.json
deferred_want "ui source only" "false false false" light ui/src/lib/a.ts
deferred_want "script, light CI mode" "false false true" light scripts/check-spdx-test.sh
deferred_want "ci script, light CI mode" "false false true" light ci/fetch-gitleaks.sh
deferred_want "workflow, light CI mode" "false false true" light .github/workflows/ci.yml
deferred_want "script, full mode: ci.yml's hooks job runs" "false false false" full scripts/check-spdx-test.sh
deferred_want "empty list runs everything its mode allows" "true true true" light
deferred_want "empty list, full mode" "true true false" full
mapfile -t big < <(seq 1 300 | sed 's|^|docs/f|')
deferred_want "300 files run everything" "true true true" light "${big[@]}"
# The whole script: a pull request to develop with a fake `gh` file list, and the fail-open on a list that cannot be read.
printf 'Cargo.lock\nscripts/x.sh\n' >"$tmp/deferred-files.txt"
out=$(env PUDDLE_LIGHT_CI=on GITHUB_EVENT_NAME=pull_request PR_BASE_REF=develop PR_NUMBER=7 GITHUB_REPOSITORY=o/r \
    PATH="$tmp/bin:$PATH" FAKE_HEAD=abc123 FAKE_FILES="$tmp/deferred-files.txt" "$scope" deferred 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')
[ "$out" = "advisories=true advisories_npm=false hooks=true " ] || bad "deferred: whole script on a pull request: got '$out'"
out=$(env PUDDLE_LIGHT_CI=on GITHUB_EVENT_NAME=pull_request PR_BASE_REF=develop PR_NUMBER=7 GITHUB_REPOSITORY=o/r \
    PATH="$tmp/bin:$PATH" FAKE_MODE=error "$scope" deferred 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')
[ "$out" = "advisories=true advisories_npm=true hooks=true " ] || bad "deferred: an unreadable file list must run everything: got '$out'"
out=$(env -u PR_NUMBER GITHUB_EVENT_NAME=push PUDDLE_LIGHT_CI=on "$scope" deferred 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')
[ "$out" = "advisories=true advisories_npm=true hooks=false " ] || bad "deferred: another event: got '$out'"
