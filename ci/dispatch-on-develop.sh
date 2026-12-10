#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Runs the named workflows on develop's head by `workflow_dispatch`. GitHub starts a `schedule` trigger only
# from the default branch (main since the first release), so a workflow's own nightly cron tests main, never
# develop. This script, run by develop-nightly.yml, is the nightly for develop.
#
#   ci/dispatch-on-develop.sh <workflow-file>...
#
# A workflow that already has a green, queued or running scheduled or manual run on develop's head is not
# dispatched again (a pull request or merge queue run never counts: in the light CI mode they skip the VM
# tests). A manual run on develop is what ci/nightly-issue.sh and nightly-signal.yml turn into the issue
# "Nightly red: <workflow>", and into its closing after a green run. Needs GH_TOKEN (`actions: write`) and
# GITHUB_REPOSITORY. Exit 1 when a lookup or a dispatch failed (the others are still tried).
# Self-test: ci/dispatch-on-develop-test.sh.
set -uo pipefail

[ "$#" -gt 0 ] || { echo "usage: dispatch-on-develop.sh <workflow-file>..." >&2; exit 2; }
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
    if gh workflow run "$wf" -R "$repo" --ref develop; then
        echo "$wf: dispatched on develop (${sha:0:9})"
    else
        echo "$wf: dispatch failed" >&2
        rc=1
    fi
done
exit "$rc"
