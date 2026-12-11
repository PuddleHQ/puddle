#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Keeps the repo's Actions caches under GitHub's 10 GB cap, so the 137 MB cargo-xwin entry (a miss
# costs a 14-minute MSVC CRT download) is never evicted. Deletes, newest kept:
#   - on develop/main, all but the newest entry of each rust-cache / msb build / node / notices-stamp / pinned-download
#     group (forgejo-, gateway-, vscode-, gitleaks-<os>[-<arch>]-<pin hash>) (an old
#     Cargo.lock hash leaves a 1-3 GB entry behind that nothing restores any more);
#   - on develop/main, an entry of those groups unused for a week (a group whose key was renamed
#     leaves its last entry behind, and the newest-of-group rule keeps it for ever);
#   - on develop/main, every windows-clippy entry (nothing saves one any more: 1.4 GB for a job that light CI skips);
#     CodeQL's overlay databases (one per language and CodeQL version per run, 5 to 105 MB each) are a group too, so
#     only the newest per language stays;
#   - on develop/main, every rust-cache entry of a family outside the wanted set (linux, windows, fuzz, gates, mutants:
#     stress and macos-doctor, saved nightly, held 1.9 GB on 2026-12-10), and the older apt-debs-* and codeql-trap-* entries
#     of a group (apt-debs keys carry a hash of the workflow files, so every edit left 60 to 138 MB behind);
#   - on a task branch or pull request ref, an entry whose key develop or main holds too (the run reads the trunk's copy; the
#     pull refs held 12 identical 46 MB npm entries). Never main's own copy of develop's key: main is the default branch, so
#     the release runs on main and release/* read main's entries, and release/* refs are left to the two-day rule;
#   - on a task branch or pull request ref, a node-cache (npm) entry older than an hour: every PR and branch saves its own
#     46 MB copy when its lockfile differs from develop's, 68 of them (3.5 GB) filled the budget on 2026-12-11 and the
#     2 GB windows Rust entry was deleted as "over the budget" on every run; the rebuild is one npm ci;
#   - on any other ref (task branches, pull requests), entries not used for two days;
#   - on a merge queue ref (refs/heads/gh-readonly-queue/...), every entry at once: only a rerun of
#     that one queue entry could read it, and the steps that save on a miss on any ref (npm,
#     cargo-xwin, the msb build) would otherwise add hundreds of MB per landing.
# Never touches the cargo-xwin entry on develop (so entries of older cargo-xwin versions stay, about 137 MB each). DRY_RUN=1 lists instead of deleting.
# Self-test: ci/cache-gc-test.sh. The entries left must fit the budget, 10000 MB minus the largest entry (at least RESERVE_MB, 3700), so one more save of it fits; BUDGET_MB overrides.
# Needs GH_TOKEN, GITHUB_REPOSITORY and, to delete, `actions: write`.
set -euo pipefail

repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY not set}
gone=""
cutoff=$(date -u -d '2 days ago' +%Y-%m-%dT%H:%M:%SZ)
week=$(date -u -d '7 days ago' +%Y-%m-%dT%H:%M:%SZ)
hour=$(date -u -d '1 hour ago' +%Y-%m-%dT%H:%M:%SZ)

# One line per entry before anything is deleted: GitHub publishes no eviction log, and this workflow runs after
# every develop push, so these lines (in the run's summary) are the sample of what was there and when it was last read.
# GitHub evicts entries between the listing and the delete, so a 404 here is normal: say it and go on.
delete_cache() {
    gh api -X DELETE "repos/$repo/actions/caches/$1" --silent || echo "  (could not delete $1; it may be gone already, the run goes on)"
}

echo "inventory (key, ref, MB, created, last used):"
gh api --paginate "repos/$repo/actions/caches?per_page=100" --jq '.actions_caches[]' |
    jq -r '"  \(.key)  \(.ref)  \(.size_in_bytes / 1000000 | floor)  \(.created_at)  \(.last_accessed_at)"' || echo "  (the inventory failed; the clean-up below goes on)"

while IFS=$'\t' read -r id ref key size; do
        echo "delete $id  $ref  $key  $((size / 1000000)) MB"
        gone="$gone$id "
        [ "${DRY_RUN:-}" = "1" ] || delete_cache "$id"
    done < <(gh api --paginate "repos/$repo/actions/caches?per_page=100" --jq '.actions_caches[]' |
    jq -rs --arg cutoff "$cutoff" --arg week "$week" --arg hour "$hour" '
      def group: if (.key | test("^v0-rust-.*-[0-9a-f]{8}-[0-9a-f]{8}$"))
                   then .key | sub("-[0-9a-f]{8}-[0-9a-f]{8}$"; "")
                 elif (.key | startswith("msb-linux-")) then "msb-linux"
                 elif (.key | test("^node-cache-.*-[0-9a-f]+$")) then .key | sub("-[0-9a-f]+$"; "")
                 elif (.key | startswith("playwright-webkit-")) then "playwright-webkit"
                 elif (.key | startswith("playwright-")) then "playwright"
                 elif (.key | startswith("notices-ok-")) then "notices-ok"
                 elif (.key | startswith("vm-guest-env-tools-")) then "vm-guest-env-tools"
                 elif (.key | test("^codeql-overlay-base-database-1-[0-9a-f]+-[a-z-]+-[0-9]+\\.[0-9]+\\.[0-9]+-")) then .key | sub("-[0-9]+\\.[0-9]+\\.[0-9]+-.*$"; "")
                 elif (.key | test("^(forgejo|gateway|vscode|gitleaks|wix|apt-debs)-.*-[0-9a-f]{64}$")) then .key | sub("-[0-9a-f]{64}$"; "")
                 elif (.key | test("^codeql-trap-.*-[0-9a-f]{40}$")) then .key | sub("-[0-9a-f]{40}$"; "")
                 else null end;
      def trunk: .ref == "refs/heads/develop" or .ref == "refs/heads/main";
      ( [ .[] | select(trunk and (group != null)) | . + {g: group} ]
        | group_by([.ref, .g])
        | map(sort_by(.created_at) | reverse | .[1:][]) ) as $old
      | ( [ .[] | select(trunk and (group != null) and (.last_accessed_at < $week)) ] ) as $orphans
      | ( [ .[] | select((trunk | not) and (.last_accessed_at < $cutoff)) ] ) as $stale
      | ( [ .[] | select(.ref | startswith("refs/heads/gh-readonly-queue/")) ] ) as $queue
      | ( [ .[] | select((trunk | not) and (.ref | startswith("refs/heads/release/") | not)
                         and (.key | startswith("node-cache-")) and (.created_at < $hour)) ] ) as $npm
      | ( [ .[] | select(trunk and (.key | startswith("v0-rust-windows-clippy-"))) ] ) as $unsaved
      | ( [ .[] | select(trunk and (.key | startswith("v0-rust-"))
                         and (.key | test("^v0-rust-(linux|windows|fuzz|gates|mutants)-([A-Za-z0-9_]+-)*[0-9a-f]{8}-[0-9a-f]{8}$") | not)) ] ) as $unwanted
      | ( [ .[] | select(trunk) | .key ] ) as $trunkkeys
      | ( [ .[] | select((trunk | not) and (.ref | startswith("refs/heads/gh-readonly-queue/") | not)
                         and (.ref | startswith("refs/heads/release/") | not)
                         and (.key as $k | $trunkkeys | any(. == $k))) ] ) as $dups
      | ($old + $orphans + $stale + $queue + $npm + $unsaved + $unwanted + $dups | unique_by(.id))[] | [.id, .ref, .key, .size_in_bytes] | @tsv')

# Budget: GitHub stops saving ANY new entry (a fresh unique key included) once the repo holds more than 10 GB, whatever
# the 20 GB storage-limit setting says, and reports it as "Unable to reserve cache ... another job may be creating this
# cache" (2026-11-24: usage 10.75 GB, a probe could not save; after deleting a 3.1 GB entry the same probe saved
# both a fresh key and the forgejo key). So what is left after the deletions above must fit BUDGET_MB. Over it, drop
# trunk entries that are cheapest to rebuild first (clippy, mutants, fuzz, gates, linux, windows; oldest use first
# within a kind; windows last: its cold archive build is 24 to 32 minutes against 10 to 14 for the Linux jobs). Never the small ones whose loss costs a download.
# The budget is the cap minus the largest entry a workflow saves, so one more save of it still fits: a fixed 9500
# left 500 MB while one gates save is 3.6 GB (2026-12-03: usage 12.3 GB, saves refused). The largest entry is read from
# the inventory before the deletions (the gates entry may be the one this run deletes), never below RESERVE_MB
# (the gates entry's size), so a run that deleted it still reserves its room. BUDGET_MB overrides all of it.
reserve_mb=${RESERVE_MB:-3700}
gh api --paginate "repos/$repo/actions/caches?per_page=100" --jq '.actions_caches[]' |
    jq -rs --arg gone "$gone" --arg budget "${BUDGET_MB:-}" --argjson reserve "$reserve_mb" '
      def rank: if (.key | test("^v0-rust-.*clippy")) then 1
                elif (.key | test("^v0-rust-mutants")) then 2
                elif (.key | test("^v0-rust-fuzz")) then 3
                elif (.key | test("^v0-rust-gates")) then 4
                elif (.key | test("^v0-rust-linux")) then 5
                elif (.key | test("^v0-rust-windows")) then 6
                else null end;
      ($gone | split(" ") | map(select(. != "") | tonumber)) as $g
      | [ .[] | select(.id as $i | $g | index($i) | not) ] as $left
      | ($left | map(.size_in_bytes) | add // 0) as $total
      | ([ .[] | .size_in_bytes / 1000000 | ceil ] | max // 0 | if . < $reserve then $reserve else . end) as $largest
      | (if $budget == "" then 10000 - $largest else ($budget | tonumber) end) as $budget_mb
      | ($budget_mb * 1000000) as $cap
      | if $total <= $cap then empty else
          ( [ $left[] | select((.ref == "refs/heads/develop" or .ref == "refs/heads/main") and (rank != null)) ]
            | sort_by([rank, .last_accessed_at])
            | reduce .[] as $e ({left: $total, out: []};
                if .left > $cap then {left: (.left - $e.size_in_bytes), out: (.out + [$e])} else . end)
            | .out[] | [.id, .ref, .key, .size_in_bytes] | @tsv )
        end' |
    while IFS=$'\t' read -r id ref key size; do
        echo "delete $id  $ref  $key  $((size / 1000000)) MB  (over the budget)"
        [ "${DRY_RUN:-}" = "1" ] || delete_cache "$id"
    done

gh api "repos/$repo/actions/cache/usage" --jq '"cache total: \(.active_caches_size_in_bytes / 1000000 | floor) MB in \(.active_caches_count) entries (saves stop above 10000 MB)"'
