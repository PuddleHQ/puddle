#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Self-test of ci/cache-gc.sh with a fake `gh` that serves a fixed cache list and records deletions:
# a merge queue entry goes whatever its age, a fresh pull request entry and the newest develop entry
# of a group stay, a superseded develop entry and a stale pull request entry go, and the cargo-xwin
# entry on develop stays. Prints ok only when every case passes.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/cache-gc-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0
bad() { echo "cache-gc-test: FAIL: $*" >&2; fail=1; }

now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
old=$(date -u -d '3 days ago' +%Y-%m-%dT%H:%M:%SZ)
older=$(date -u -d '4 days ago' +%Y-%m-%dT%H:%M:%SZ)
twohours=$(date -u -d '2 hours ago' +%Y-%m-%dT%H:%M:%SZ)
# id ref key created last-used
cat >"$tmp/caches.tsv" <<EOF
1	refs/heads/gh-readonly-queue/develop/pr-7-abc	node-cache-Linux-x64-npm-1	$now	$now
2	refs/heads/gh-readonly-queue/develop/pr-8-def	cargo-xwin-0.23.1-x86_64	$now	$now
3	refs/pull/7/merge	node-cache-Linux-x64-npm-2	$now	$now
4	refs/pull/6/merge	node-cache-Linux-x64-npm-3	$old	$old
5	refs/heads/develop	v0-rust-linux-0123abcd-4567ef01	$older	$now
6	refs/heads/develop	v0-rust-linux-89abcdef-01234567	$now	$now
7	refs/heads/develop	cargo-xwin-0.23.1-x86_64	$older	$older
8	refs/heads/gh-readonly-queue-lookalike	node-cache-Linux-x64-npm-4	$now	$now
9	refs/heads/develop	notices-ok-1111111111111111111111111111111111111111111111111111111111111111	$older	$now
10	refs/heads/develop	notices-ok-2222222222222222222222222222222222222222222222222222222222222222	$now	$now
11	refs/heads/develop	playwright-Linux-aaaa	$now	$now
12	refs/heads/develop	playwright-webkit-Linux-bbbb	$older	$now
13	refs/heads/develop	forgejo-Linux-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa	$older	$now
14	refs/heads/develop	forgejo-Linux-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb	$now	$now
15	refs/heads/develop	gateway-Linux-cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc	$older	$now
16	refs/heads/develop	codeql-overlay-base-database-1-c801913f1ee29663-javascript-2.27.4-aaaa-1-1	$older	$older
17	refs/heads/develop	codeql-overlay-base-database-1-c801913f1ee29663-javascript-2.27.5-bbbb-2-1	$now	$now
18	refs/heads/develop	codeql-overlay-base-database-1-5faf507a7f104e7c-java-2.27.5-cccc-3-1	$older	$now
19	refs/heads/develop	v0-rust-windows-clippy-0123abcd-4567ef01	$now	$now
EOF
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'GH'
#!/usr/bin/env bash
case "$*" in
*"-X DELETE"*)
    [ "${4##*/}" = "${FAKE_DELETE_FAIL:-}" ] && { echo "HTTP 404" >&2; exit 1; }
    echo "${4##*/}" >>"$FAKE_DELETED" ;;
*actions/caches*)
    while IFS=$'\t' read -r id ref key created used size; do
        jq -cn --argjson id "$id" --arg ref "$ref" --arg key "$key" --arg c "$created" --arg u "$used" --arg s "$size" \
            '{id: $id, ref: $ref, key: $key, created_at: $c, last_accessed_at: $u, size_in_bytes: (if $s == "" then 1000000 else ($s | tonumber) end)}'
    done <"$FAKE_CACHES"
    ;;
*cache/usage*) echo "cache total: 0 MB" ;;
*) exit 1 ;;
esac
GH
chmod +x "$tmp/bin/gh"

: >"$tmp/deleted"
if ! PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/caches.tsv" FAKE_DELETED="$tmp/deleted" \
    "$here/cache-gc.sh" >"$tmp/out" 2>&1; then
    bad "cache-gc.sh failed: $(cat "$tmp/out")"
fi
got=$(sort -n "$tmp/deleted" | tr '\n' ' ')
# 1, 2: queue refs, fresh; 4: a stale pull request entry; 5: a superseded develop rust entry.
# 8: a fresh entry on a branch whose name only starts like the queue prefix stays.
# 9: a superseded notices stamp on develop (10, the newest, stays).
# 11, 12: the Chromium and the WebKit browser entries are two groups, so the older one stays.
# 13: a pinned download superseded by a new pin (14) goes; 15, the only Gateway entry, stays.
# 16: an older CodeQL overlay database of a language (17, the newest, stays; 18 is the only Java one).
# 19: a windows-clippy entry, which nothing saves any more.
[ "$got" = "1 2 4 5 9 13 16 19 " ] || bad "deleted '$got', want '1 2 4 5 9 13 16 19 '"

# A delete that fails (the entry was evicted meanwhile) does not stop the others.
: >"$tmp/deleted"
if ! PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/caches.tsv" FAKE_DELETED="$tmp/deleted" FAKE_DELETE_FAIL=1 \
    "$here/cache-gc.sh" >"$tmp/out" 2>&1; then
    bad "cache-gc.sh stopped at a failed delete: $(cat "$tmp/out")"
fi
got=$(sort -n "$tmp/deleted" | tr '\n' ' ')
[ "$got" = "2 4 5 9 13 16 19 " ] || bad "after a failed delete: deleted '$got', want '2 4 5 9 13 16 19 '"

: >"$tmp/deleted"
PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/caches.tsv" FAKE_DELETED="$tmp/deleted" DRY_RUN=1 \
    "$here/cache-gc.sh" >"$tmp/out" 2>&1 || bad "DRY_RUN=1 failed"
[ ! -s "$tmp/deleted" ] || bad "DRY_RUN=1 deleted entries"
grep -q 'gh-readonly-queue/develop/pr-7-abc' "$tmp/out" || bad "DRY_RUN=1 does not list the queue entry"
# The inventory lists every entry, deleted or kept, with ref, size and times.
grep -q '^  cargo-xwin-0.23.1-x86_64  refs/heads/develop  1  ' "$tmp/out" || bad "the inventory lacks the develop cargo-xwin entry"
[ "$(grep -c '^  ' "$tmp/out")" = 19 ] || bad "the inventory should list all 19 entries: $(cat "$tmp/out")"

# Families outside the wanted set, hash-keyed groups and copies of the trunk's keys (BUDGET_MB high, so only the rules act):
h64a=$(printf 'a%.0s' $(seq 64)); h64b=$(printf 'b%.0s' $(seq 64)); h64c=$(printf 'c%.0s' $(seq 64)); s40a=$(printf 'a%.0s' $(seq 40)); s40b=$(printf 'b%.0s' $(seq 40))
cat >"$tmp/fam.tsv" <<EOF
41	refs/heads/develop	v0-rust-stress-Linux-x64-0123abcd-4567ef01	$now	$now
42	refs/heads/develop	v0-rust-macos-doctor-Darwin-arm64-0123abcd-4567ef01	$now	$now
43	refs/heads/develop	v0-rust-gates-Linux-x64-0123abcd-4567ef01	$now	$now
44	refs/heads/develop	apt-debs-ui-webkit--$h64a	$older	$now
45	refs/heads/develop	apt-debs-ui-webkit--$h64b	$now	$now
46	refs/heads/develop	apt-debs-gates--$h64a	$now	$now
47	refs/heads/develop	codeql-trap-1-2.27.6-javascript-$s40a	$older	$now
48	refs/heads/develop	codeql-trap-1-2.27.6-javascript-$s40b	$now	$now
49	refs/heads/main	codeql-trap-1-2.27.6-javascript-$s40a	$now	$now
50	refs/heads/main	gateway-Linux-$h64a	$now	$now
51	refs/heads/develop	gateway-Linux-$h64a	$now	$now
52	refs/pull/9/merge	node-cache-Linux-x64-npm-$h64a	$now	$now
53	refs/heads/develop	node-cache-Linux-x64-npm-$h64a	$now	$now
54	refs/pull/9/merge	node-cache-Linux-x64-npm-$h64b	$now	$now
55	refs/heads/fix/npm-keys	node-cache-Windows-x64-npm-$h64a	$now	$now
56	refs/heads/main	node-cache-Windows-x64-npm-$h64a	$now	$now
57	refs/heads/release/v9	node-cache-Windows-x64-npm-$h64a	$now	$now
58	refs/pull/10/merge	node-cache-Linux-x64-npm-$h64b	$twohours	$now
59	refs/heads/develop	node-cache-Windows-x64-npm-$h64c	$older	$now
61	refs/heads/release/v9	node-cache-Linux-x64-npm-$h64b	$twohours	$now
EOF
: >"$tmp/deleted"
PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/fam.tsv" FAKE_DELETED="$tmp/deleted" BUDGET_MB=100000 \
    "$here/cache-gc.sh" >"$tmp/out" 2>&1 || bad "family run failed: $(cat "$tmp/out")"
got=$(sort -n "$tmp/deleted" | tr '\n' ' ')
# 41, 42: rust-cache families outside the wanted set (43, gates, stays). 44, 47: older apt-debs and codeql-trap entries of
# a group on develop (45, 46, 48 stay; 49 is main's own copy and stays, as do main's gateway entry 50 and the release/* copy 57).
# 52, 55: pull request and task branch copies of a key the trunk holds; 54 is the pull request's own key and stays.
# 58: a pull request's own npm entry older than an hour goes (54 is fresh and stays; release/* 61 is left to the two-day rule).
# 59: the older Windows npm entry on develop is its own group, so the newer Linux one (53) does not supersede it.
[ "$got" = "41 42 44 47 52 55 58 " ] || bad "families: deleted '$got', want '41 42 44 47 52 55 58 '"

# The budget: over BUDGET_MB the cheapest-to-rebuild trunk entries go first (mutants, gates, linux, windows); small
# ones (node, playwright) never. The sixth column of the fake list is the size in bytes.
cat >"$tmp/big.tsv" <<EOF
21	refs/heads/develop	v0-rust-linux-0123abcd-4567ef01	$now	$now	2000000000
22	refs/heads/develop	v0-rust-gates-0123abcd-4567ef01	$now	$now	3000000000
23	refs/heads/develop	v0-rust-mutants-0123abcd-4567ef01	$now	$now	3000000000
24	refs/heads/develop	v0-rust-windows-0123abcd-4567ef01	$now	$now	3000000000
25	refs/heads/develop	node-cache-Linux-x64-npm-9	$now	$now	50000000
EOF
budget_run() { # budget -> the deleted ids, sorted
    : >"$tmp/deleted"
    PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/big.tsv" FAKE_DELETED="$tmp/deleted" BUDGET_MB="$1" \
        "$here/cache-gc.sh" >"$tmp/out" 2>&1 || bad "budget run failed: $(cat "$tmp/out")"
    sort -n "$tmp/deleted" | tr '\n' ' '
}
got=$(budget_run 9000); [ "$got" = "23 " ] || bad "budget 9000: deleted '$got', want '23 '"
got=$(budget_run 6000); [ "$got" = "22 23 " ] || bad "budget 6000: deleted '$got', want '22 23 ' (windows survives)"
got=$(budget_run 4000); [ "$got" = "21 22 23 " ] || bad "budget 4000: deleted '$got', want '21 22 23 '"
got=$(budget_run 20000); [ -z "$got" ] || bad "budget 20000: deleted '$got', want nothing"

# The default budget leaves room for one more save of the largest entry: an inventory shaped like the real one
# (gates 3616 MB, rust-linux 2696, rust-stress 1220, rust-macos-doctor 655; 8.2 GB, under the old 9500 MB budget)
# must end at or under 10000 MB including one more save of the largest entry.
cat >"$tmp/real.tsv" <<EOF
31	refs/heads/develop	v0-rust-gates-0123abcd-4567ef01	$now	$now	3616000000
32	refs/heads/develop	v0-rust-linux-0123abcd-4567ef01	$now	$now	2696000000
33	refs/heads/develop	v0-rust-stress-0123abcd-4567ef01	$now	$now	1220000000
34	refs/heads/develop	v0-rust-macos-doctor-0123abcd-4567ef01	$now	$now	655000000
35	refs/heads/develop	node-cache-Linux-x64-npm-9	$now	$now	50000000
EOF
: >"$tmp/deleted"
PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=o/r FAKE_CACHES="$tmp/real.tsv" FAKE_DELETED="$tmp/deleted" \
    "$here/cache-gc.sh" >"$tmp/out" 2>&1 || bad "default budget run failed: $(cat "$tmp/out")"
left=$(awk -F'\t' -v d="$(tr '\n' ' ' <"$tmp/deleted")" 'BEGIN { n = split(d, a, " "); for (i = 1; i <= n; i++) gone[a[i]] = 1 }
    !($1 in gone) { t += $6 } END { print int(t / 1000000) }' "$tmp/real.tsv")
[ $((left + 3616)) -le 10000 ] || bad "default budget: $left MB left, plus one 3616 MB save passes 10000 MB"

if [ "$fail" = 0 ]; then
    echo "cache-gc-test: ok"
else
    exit 1
fi
