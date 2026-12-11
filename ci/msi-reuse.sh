#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Reuse of a built MSI across runs of the same tree (msi.yml, the release dry run). The msi job keeps the MSIs
# it built in an artifact named msi-built-<tree>-<release tag>, <tree> being `git rev-parse HEAD^{tree}`: the same
# tree stamped for the same tag builds the same MSIs, so a later run (a rerun after a red install or usable
# job, the tag run after the nightly dry run on the same tree) downloads them and skips the 55 to 78 minute
# build. The later run still installs, upgrades and runs the usable bar on what it downloaded, and checks the
# files against the SHA256SUMS kept with them, so it re-verifies; it does not trust the earlier run's tests.
#
#   ci/msi-reuse.sh key                 prints the artifact name for this checkout and RELEASE_TAG
#   ci/msi-reuse.sh restore <temp dir>  looks for that artifact and, on a hit, downloads it into
#                                       <temp dir>/msi-out and <temp dir>/msi-upgrade and verifies both
#                                       against their SHA256SUMS; writes `hit=true|false` and `key=` to
#                                       $GITHUB_OUTPUT. Any doubt (no tag, API error, bad sums, wrong file
#                                       name) is `hit=false`: the job builds, a guess never skips the build.
#
# Only a release dry run or tag run (RELEASE_TAG set) reuses: any other run stamps its run number into the
# programs, so no two runs build the same MSI. The source run must be on develop, on main, or on this run's
# own branch (REF_NAME), so a run on someone else's branch cannot feed a release. A tag push
# (EVENT_NAME=push) reuses only when REUSE_ON_TAG=on (repository variable PUDDLE_RELEASE_REUSE_MSI): the
# draft's provenance attestation then names the tag run for an MSI an earlier run built.
# Environment: GH_TOKEN (actions: read), GITHUB_REPOSITORY, RELEASE_TAG, REF_NAME, EVENT_NAME, REUSE_ON_TAG,
# MSI_REUSE_GH replaces `gh` and MSI_REUSE_TREE the tree hash in the self-test (ci/msi-reuse-test.sh).
set -uo pipefail

gh=${MSI_REUSE_GH:-gh}
tag=${RELEASE_TAG:-}
tree=${MSI_REUSE_TREE:-$(git rev-parse 'HEAD^{tree}')} || exit 1
key="msi-built-${tree:0:20}-${tag:-none}"

out() { [ -z "${GITHUB_OUTPUT:-}" ] || echo "$1" >>"$GITHUB_OUTPUT"; }
miss() {
    echo "msi-reuse: $1: building"
    out hit=false
    out "key=$key"
    exit 0
}

case ${1:-} in
key)
    echo "$key"
    exit 0
    ;;
restore) dir=${2:?usage: msi-reuse.sh restore <temp dir>} ;;
*)
    echo "usage: msi-reuse.sh key | restore <temp dir>" >&2
    exit 2
    ;;
esac

[ -n "$tag" ] || miss "no release tag (the stamp holds the run number)"
if [ "${EVENT_NAME:-}" = push ] && [ "${REUSE_ON_TAG:-}" != on ]; then
    miss "a tag run builds its own MSI unless PUDDLE_RELEASE_REUSE_MSI is on"
fi
branch=${REF_NAME:-develop}
src=$("$gh" api "repos/${GITHUB_REPOSITORY:?}/actions/artifacts?name=$key&per_page=30" |
    jq -r --arg branch "$branch" '[.artifacts[] | select(.expired == false) | select(.workflow_run.head_branch as $b | $b == "develop" or $b == "main" or $b == $branch)] | .[0].workflow_run.id // ""') ||
    miss "could not list the artifacts"
case $src in
"") miss "no earlier run kept $key" ;;
*[!0-9]*) miss "unreadable run id '$src'" ;;
esac
"$gh" run download "$src" -R "$GITHUB_REPOSITORY" -n "$key" -D "$dir" || miss "could not download $key from run $src"
version=${tag#v}
for d in msi-out msi-upgrade; do
    [ -f "$dir/$d/SHA256SUMS" ] || miss "$d has no SHA256SUMS"
    (cd "$dir/$d" && sha256sum -c SHA256SUMS >&2) || miss "$d does not match its SHA256SUMS"
done
[ -f "$dir/msi-out/Puddle_${version}_x64_en-US.msi" ] || miss "msi-out has no Puddle_${version}_x64_en-US.msi"
echo "msi-reuse: reusing the MSIs of run $src ($key)"
out hit=true
out "key=$key"
