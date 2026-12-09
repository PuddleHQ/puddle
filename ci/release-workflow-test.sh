#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Guards the one rule of .github/workflows/release.yml that must never break: a dispatch (a dry run) cannot
# make a draft, a release or a deployment. Fails when a job of release.yml that can write (any `: write` permission,
# `write-all`, an `environment:`, a `secrets.` reference or `secrets:`, `gh release create|edit|upload|delete|delete-asset`) lacks the
# tag-push guard below, when the workflow's default permission is not `contents: read`, or when msi.yml
# (which release.yml calls) can write at all. Then it plants the guard's removal in a copy and checks that
# this test catches it. Usage: ci/release-workflow-test.sh [root]  (root defaults to the repository).
set -uo pipefail

root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
guard="    if: github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')"
writes=': write$|write-all|^ *environment:|secrets[.:]|gh release (create|edit|upload|delete)'

# check <release.yml> <msi.yml>: prints one line per broken rule, nothing when both are safe.
check() {
    local release=$1 msi=$2
    [ "$(awk '/^permissions:$/ { getline; print; exit }' "$release")" = '  contents: read' ] ||
        echo "$release: the workflow's default permission is not contents: read"
    awk -v guard="$guard" -v writes="$writes" -v file="$release" '
        function done_job() {
            if (job != "" && writer != "" && !guarded)
                printf "%s: job %s can write (%s) without the tag-push guard\n", file, job, writer
        }
        /^jobs:$/ { injobs = 1; next }
        injobs && /^  [A-Za-z0-9_-]+:$/ { done_job(); job = $1; sub(/:$/, "", job); writer = ""; guarded = 0; next }
        injobs && job != "" {
            if ($0 == guard) guarded = 1
            if (writer == "" && $0 ~ writes) { writer = $0; gsub(/^ +/, "", writer) }
        }
        END { done_job() }
    ' "$release"
    grep -nE "$writes" "$msi" | sed "s|^|$msi: called by release.yml and can write: |"
}

fail=0
out=$(check "$root/.github/workflows/release.yml" "$root/.github/workflows/msi.yml")
if [ -n "$out" ]; then
    printf '%s\n' "$out" >&2
    fail=1
fi

# The test must catch a draft job that lost its guard.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
grep -vxF "$guard" "$root/.github/workflows/release.yml" >"$tmp/release.yml"
planted=$(check "$tmp/release.yml" "$root/.github/workflows/msi.yml")
if ! grep -q 'job draft can write' <<<"$planted" || ! grep -q 'job publish can write' <<<"$planted"; then
    echo "release-workflow-test: FAIL: the check did not catch draft and publish without their guard" >&2
    fail=1
fi

# The draft job attests the MSI and SHA256SUMS, verifies them before it creates the draft, and is the only job
# that can mint an identity token or write attestations.
rel="$root/.github/workflows/release.yml"
draft=$(awk '/^  draft:$/ { on = 1; next } /^  [A-Za-z0-9_-]+:$/ { on = 0 } on' "$rel")
grep -qE '^ *uses: actions/attest@[0-9a-f]{40} ' <<<"$draft" ||
    { echo "release-workflow-test: FAIL: draft does not attest with a pinned actions/attest" >&2; fail=1; }
subjects=$(grep -A4 'subject-path:' <<<"$draft" || true)
for subject in '_x64_en-US.msi' 'dist/SHA256SUMS'; do
    [[ "$subjects" == *"$subject"* ]] ||
        { echo "release-workflow-test: FAIL: the attestation subjects miss $subject" >&2; fail=1; }
done
grep -q 'gh attestation verify' <<<"$draft" ||
    { echo "release-workflow-test: FAIL: draft does not run gh attestation verify" >&2; fail=1; }
verify_line=$(grep -n 'gh attestation verify' <<<"$draft" | head -1 | cut -d: -f1)
create_line=$(grep -n 'gh release create' <<<"$draft" | head -1 | cut -d: -f1)
{ [ -n "$verify_line" ] && [ -n "$create_line" ] && [ "$verify_line" -lt "$create_line" ]; } ||
    { echo "release-workflow-test: FAIL: gh attestation verify does not run before gh release create" >&2; fail=1; }
others=$(grep -cE '^ *(id-token|attestations): write' "$rel" || true)
[ "$others" = 2 ] && [ "$(grep -cE '^ *(id-token|attestations): write' <<<"$draft")" = 2 ] ||
    { echo "release-workflow-test: FAIL: id-token and attestations write must appear on the draft job only" >&2; fail=1; }
grep -qE 'id-token|attestations' "$root/.github/workflows/msi.yml" &&
    { echo "release-workflow-test: FAIL: msi.yml must not ask for id-token or attestations" >&2; fail=1; }

if [ "$fail" = 0 ]; then echo "release-workflow-test: ok"; else exit 1; fi
