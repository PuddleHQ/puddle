#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Prints the tag the next patch release would have: the newest published release vX.Y.Z with its patch plus
# one (v0.1.0 when there is none). develop-nightly.yml gives it to the release dry run as `release_tag`.
# Needs GH_TOKEN and GITHUB_REPOSITORY; NEXT_TAG_GH replaces `gh` in the self-test (ci/next-release-tag-test.sh).
# Exit 1 when the listing fails or the newest tag is not vX.Y.Z.
set -uo pipefail

gh=${NEXT_TAG_GH:-gh}
newest=$("$gh" release list -R "${GITHUB_REPOSITORY:?}" --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName // ""') ||
    { echo "next-release-tag: could not list the releases" >&2; exit 1; }
if [ -z "$newest" ]; then
    echo v0.1.0
    exit 0
fi
if [[ $newest =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    echo "v${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.$((BASH_REMATCH[3] + 1))"
else
    echo "next-release-tag: newest release '$newest' is not vX.Y.Z" >&2
    exit 1
fi
