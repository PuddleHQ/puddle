#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Picks the run whose MSI the Windows soak installs. Prints the run id on stdout (the reason on stderr), exit 1
# when there is none.
#
#   ci/soak-msi-run.sh [--max-age-hours <n>]
#
# The MSI is the `puddle-msi` artifact of a run on develop. It is kept by msi.yml runs AND by release.yml runs
# (release.yml calls msi.yml, and the artifacts of a called workflow belong to the caller's run), so the nightly
# release dry run of develop-nightly.yml (02:17 UTC) is the run that keeps each night's MSI; a lookup that read
# only msi.yml runs found it only through a manual msi dispatch. One API call lists the artifacts of both. A run's
# conclusion is not asked: the MSI is uploaded even when a later install job is red, and the soak judges the
# installed app itself.
#
# Without --max-age-hours the newest unexpired MSI on develop wins (the weekly and by-hand runs). With it, a
# candidate counts only when it was built from develop's current head, or less than <n> hours ago (the nightly
# passes 12: the 02:17 dry run is 3 h old at 05:17; a head that did not change since an earlier night has no
# new dry run, its MSI is older but still of that head). An older MSI is no answer: the run fails red instead
# of soaking last week's build.
# Environment: GH_TOKEN, GITHUB_REPOSITORY; SOAK_MSI_NOW (epoch seconds) replaces the clock in the self-test.
# Self-test: ci/soak-msi-run-test.sh.
set -uo pipefail

max=""
case ${1:-} in
--max-age-hours)
    max=${2:-}
    case $max in '' | *[!0-9]*) echo "usage: soak-msi-run.sh [--max-age-hours <n>]" >&2; exit 2 ;; esac
    ;;
'') ;;
*) echo "usage: soak-msi-run.sh [--max-age-hours <n>]" >&2; exit 2 ;;
esac
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}

head=$(gh api "repos/$repo/commits/develop" --jq .sha) || { echo "could not read develop's head" >&2; exit 1; }
cands=$(gh api "repos/$repo/actions/artifacts?name=puddle-msi&per_page=100" \
    --jq '[.artifacts[] | select(.expired | not) | select(.workflow_run.head_branch == "develop") | [.workflow_run.id, .workflow_run.head_sha, .created_at] | @tsv] | .[]') ||
    { echo "could not list the puddle-msi artifacts" >&2; exit 1; }
now=${SOAK_MSI_NOW:-$(date -u +%s)}

# the API lists newest first
while IFS=$'\t' read -r run sha at; do
    [ -n "$run" ] || continue
    ts=$(date -u -d "$at" +%s) || continue
    age_h=$(((now - ts) / 3600))
    if [ -n "$max" ] && [ "$sha" != "$head" ] && [ "$age_h" -ge "$max" ]; then
        continue
    fi
    echo "soak-msi-run: run $run, built from ${sha:0:9} (develop's head is ${head:0:9}), $age_h h old" >&2
    echo "$run"
    exit 0
done <<<"$cands"

if [ -n "$max" ]; then
    echo "soak-msi-run: no unexpired puddle-msi from develop's head ${head:0:9} or from the last $max h: did the 02:17 release dry run (release.yml, which keeps the MSI) run and reach its MSI upload? Pass msi_run_id to soak an older one." >&2
else
    echo "soak-msi-run: no unexpired puddle-msi artifact on develop; pass msi_run_id" >&2
fi
exit 1
