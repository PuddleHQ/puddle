#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Applies the changes listed in ci/code-server-patch.txt to an unpacked code-server release (the
# folder ci/fetch-code-server.sh fills). `cargo xtask code-server` applies the same list in Rust.
# Each change replaces a text that must occur exactly once in its file; a missing or repeated text
# fails with its count and changes nothing in that file.
# Usage: ci/patch-code-server.sh <release-dir> [<patch-list>]    list defaults to ci/code-server-patch.txt
# Works in Linux sh and Git Bash.
set -eu

[ "$#" -ge 1 ] && [ "$#" -le 2 ] || { echo "usage: $0 <release-dir> [<patch-list>]" >&2; exit 2; }
dir=$1
list=${2:-$(cd "$(dirname "$0")" && pwd)/code-server-patch.txt}
fail() { echo "patch-code-server: $*" >&2; exit 1; }
[ -f "$list" ] || fail "no patch list $list"

# Replaces PATCH_FIND by PATCH_REPLACE in $1, only when it occurs exactly once.
apply() {
    target=$dir/$1
    [ -f "$target" ] || fail "$1: no such file in $dir"
    # Command substitution drops a trailing newline: an empty result means the file ends with one.
    if [ -z "$(tail -c 1 "$target")" ]; then ended=1; else ended=0; fi
    rc=0
    awk -v ended="$ended" '
        BEGIN { find = ENVIRON["PATCH_FIND"]; repl = ENVIRON["PATCH_REPLACE"]; n = 0 }
        {
            out = ""; rest = $0
            while ((i = index(rest, find)) > 0) { n++; out = out substr(rest, 1, i - 1) repl; rest = substr(rest, i + length(find)) }
            printf "%s%s", (NR > 1 ? "\n" : ""), out rest
        }
        END { if (ended == 1 && NR > 0) printf "\n"; if (n != 1) { print n > "/dev/stderr"; exit 3 } }
    ' "$target" >"$target.patched" 2>"$target.count" || rc=$?
    count=$(cat "$target.count")
    rm -f "$target.count"
    if [ "$rc" != 0 ]; then
        rm -f "$target.patched"
        [ "$rc" = 3 ] || fail "$1: awk failed (exit $rc)"
        fail "$1: the text to find occurs $count times, expected once (a new code-server release? check ci/code-server-patch.txt): $PATCH_FIND"
    fi
    # Keep the file's mode: write over it instead of moving the new file in.
    cat "$target.patched" >"$target"
    rm -f "$target.patched"
    echo "patch-code-server: $1 patched" >&2
}

file='' find='' n=0
while IFS= read -r line || [ -n "$line" ]; do
    case $line in
        '#'* | '') ;;
        'file '*) [ -z "$file" ] || fail "file ${line#file } follows file $file with no find/replace"; file=${line#file } ;;
        'find '*) [ -n "$file" ] && [ -z "$find" ] || fail "find with no file line before it: $line"; find=${line#find } ;;
        'replace '*)
            [ -n "$find" ] || fail "replace with no find line before it: $line"
            PATCH_FIND=$find PATCH_REPLACE=${line#replace }
            export PATCH_FIND PATCH_REPLACE
            apply "$file"
            n=$((n + 1)) file='' find=''
            ;;
        *) fail "$list: not a file, find, replace or comment line: $line" ;;
    esac
done <"$list"
[ -z "$file" ] || fail "$list ends inside the change for $file"
[ "$n" -gt 0 ] || fail "$list lists no change"
