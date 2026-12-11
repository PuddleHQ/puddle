#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Runs the named workflows on develop's head by `workflow_dispatch`. GitHub starts a `schedule` trigger only
# from the default branch (main since the first release), so a workflow's own nightly cron tests main, never
# develop. This script, run by develop-nightly.yml, is the nightly for develop.
#
#   ci/dispatch-on-develop.sh [--weekday <1-7>] [--field <name>=<value>]... <workflow-file>...
#
# --field passes a workflow input to every dispatched workflow (`gh workflow run -f`): the release dry run
# (release.yml) needs `release_tag`.
#
# --weekday N (ISO, 1 = Monday .. 7 = Sunday, UTC) is a day gate: on any other day the script dispatches
# nothing and exits 0, so a daily cron can drive a weekly workflow (mutants: 2,237 runner-minutes, 303 wall).
# DISPATCH_WEEKDAY replaces today's number in the self-test.
#
# A workflow that already has a green, queued or running scheduled or manual run on develop's head is not
# dispatched again (a pull request or merge queue run never counts: in the light CI mode they skip the VM
# tests). A manual run on develop is what ci/nightly-issue.sh and nightly-signal.yml turn into the issue
# "Nightly red: <workflow>", and into its closing after a green run. Needs GH_TOKEN (`actions: write`) and
# GITHUB_REPOSITORY. Exit 1 when a lookup or a dispatch failed (the others are still tried).
# Self-test: ci/dispatch-on-develop-test.sh.
set -uo pipefail

usage="usage: dispatch-on-develop.sh [--weekday <1-7>] [--field <name>=<value>]... <workflow-file>..."
weekday=""
fields=()
while [ "$#" -gt 0 ]; do
    case $1 in
    --weekday)
        weekday=${2:-}
        case $weekday in [1-7]) ;; *) echo "$usage" >&2; exit 2 ;; esac
        shift 2
        ;;
    --field)
        case ${2:-} in ?*=*) fields+=(-f "$2") ;; *) echo "$usage" >&2; exit 2 ;; esac
        shift 2
        ;;
    *) break ;;
    esac
done
[ "$#" -gt 0 ] || { echo "$usage" >&2; exit 2; }
if [ -n "$weekday" ] && [ "${DISPATCH_WEEKDAY:-$(date -u +%u)}" != "$weekday" ]; then
    echo "not weekday $weekday (UTC): nothing to dispatch: $*"
    exit 0
fi
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}

sha=$(gh api "repos/$repo/commits/develop" --jq .sha) || { echo "could not read develop's head" >&2; exit 1; }
[ -n "$sha" ] || { echo "develop's head is empty" >&2; exit 1; }

rc=0
for wf in "$@"; do
    # runs of this workflow on develop's head that count: scheduled or manual, and green or not finished
    if ! n=$(gh run list -R "$repo" --workflow "$wf" --commit "$sha" --limit 50 --json event,status,conclusion \
        --jq '[.[] | select(.event == "schedule" or .event == "workflow_dispatch") | select(.status != "completed" or .conclusion == "success")] | length'); then
        echo "$wf: could not list the runs on ${sha:0:9}" >&2
        rc=1
        continue
    fi
    case $n in
    0) ;;
    [0-9]*)
        echo "$wf: already has a green or running scheduled or manual run on ${sha:0:9}"
        continue
        ;;
    *)
        echo "$wf: unreadable answer '$n'" >&2
        rc=1
        continue
        ;;
    esac
    if gh workflow run "$wf" -R "$repo" --ref develop ${fields[@]+"${fields[@]}"}; then
        echo "$wf: dispatched on develop (${sha:0:9})"
    else
        echo "$wf: dispatch failed" >&2
        rc=1
    fi
done
exit "$rc"
