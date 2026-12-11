#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Signals the develop runs that develop-nightly.yml dispatched. Usage:
#   ci/nightly-sweep.sh <window minutes> <workflow name>...
# A workflow_dispatch made with GITHUB_TOKEN does not fire the `workflow_run` trigger when it ends
# (measured 2026-12-10: dispatched webkit and windows runs on develop ended and nightly-signal.yml
# started no run), so the red signal for those runs would never come. nightly-signal.yml therefore also
# runs this on a cron: for each workflow it takes the newest manual run on develop that finished in the
# last <window> minutes and hands it to ci/nightly-issue.sh, which is idempotent (a red run rewrites the
# open issue, a green one closes it, a cancelled one changes nothing). Runs that finished earlier were
# handled by an earlier sweep. Exits 1 when `gh` or a hand-off fails.
#
# Environment: GH_TOKEN (actions: read, issues: write), GITHUB_REPOSITORY; NIGHTLY_GH replaces `gh` in the
# self-test (ci/nightly-sweep-test.sh); NIGHTLY_NOW is the clock (epoch seconds) in the self-test.
set -uo pipefail

[ "$#" -ge 2 ] || { echo "usage: nightly-sweep.sh <window minutes> <workflow name>..." >&2; exit 2; }
window=$1
shift
here=$(cd "$(dirname "$0")" && pwd)
gh=${NIGHTLY_GH:-gh}
now=${NIGHTLY_NOW:-$(date -u +%s)}
status=0

for workflow in "$@"; do
    row=$("$gh" run list --workflow "$workflow.yml" --branch develop --event workflow_dispatch --status completed --limit 1 \
        --json conclusion,url,headSha,updatedAt --jq '.[0] | select(. != null) | [.conclusion, .url, .headSha, .updatedAt] | @tsv') || {
        status=1
        continue
    }
    [ -n "$row" ] || { echo "nightly-sweep: $workflow: no finished manual run on develop"; continue; }
    IFS=$'\t' read -r conclusion url sha updated <<<"$row"
    age=$(((now - $(date -u -d "$updated" +%s)) / 60))
    if [ "$age" -gt "$window" ]; then
        echo "nightly-sweep: $workflow: newest run ended $age min ago (window $window): skipped"
        continue
    fi
    "$here/nightly-issue.sh" "$workflow" "$conclusion" "$url" "$sha" develop || status=1
done
exit $status
