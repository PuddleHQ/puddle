#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# The last step of each stress job (.github/workflows/stress.yml): adds the night's row for one kind to
# target/stress/yield.tsv (ci/stress-yield.py) and to the job summary, and lists the failing tests.
# Needs STRESS_JOB_START (epoch seconds, set by the job's first step), STRESS_TIME_LIMIT_MIN (the job's
# timeout-minutes), GITHUB_SHA, GITHUB_RUN_ID. A job that used 80 % or more of its limit gets a warning: a job
# cancelled at its limit never reaches this step (chromium went unread four nights, 150 min limit).
set -euo pipefail
kind=${1:?usage: stress-record.sh <rust|playwright|vitest>}
here=$(cd "$(dirname "$0")" && pwd)
out=${STRESS_OUT:-$here/../target/stress}
mkdir -p "$out"
summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}
limit_min=${STRESS_TIME_LIMIT_MIN:?set it to the timeout-minutes of the job}
job_seconds=$(($(date +%s) - ${STRESS_JOB_START:?}))
{
    echo "### Stress yield ($kind)"
    python3 "$here/stress-yield.py" record "$out" "$kind" --sha "${GITHUB_SHA:?}" --run-id "${GITHUB_RUN_ID:?}" \
        --job-seconds "$job_seconds"
} >>"$summary"
if [ $((job_seconds * 100)) -ge $((limit_min * 60 * 80)) ]; then
    msg="stress ($kind) took $((job_seconds / 60)) of its $limit_min minute limit: shard it or raise the limit before it is cancelled"
    echo "::warning title=stress job near its time limit::$msg"
    printf '\n**Warning:** %s.\n' "$msg" >>"$summary"
fi
# The report file names the failing tests; the same section the summary gets, and one warning each.
if [ -f "$out/$kind/result.env" ]; then
    report=$(sed -n 's/^REPORT=//p' "$out/$kind/result.env")
    [ -f "$out/$kind/$report" ] && python3 "$here/flaky-report.py" --stress "$kind" "$out/$kind/$report" >>"$summary"
fi
exit 0
