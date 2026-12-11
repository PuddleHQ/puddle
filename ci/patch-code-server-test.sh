#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Tests ci/patch-code-server.sh on small folders: the change applied once, and a missing, repeated or
# already applied text refused with the file left as it was. Also checks the real list applies to a
# file holding its find texts.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$(dirname "$0")/../scripts/test-fail.sh"
patch=$here/patch-code-server.sh

list=$tmp/list.txt
printf '# a comment\n\nfile a/b.js\nfind close(){stop()\nreplace close(){q.clear();stop()\n' >"$list"
mk() { # mk <name> <content printf format>: a release folder with a/b.js
    mkdir -p "$tmp/$1/a"
    # shellcheck disable=SC2059 # the format is the fixture
    printf "$2" >"$tmp/$1/a/b.js"
}

mk once 'x=1;\nclass P{close(){stop()}}\nend\n'
chmod 640 "$tmp/once/a/b.js"
"$patch" "$tmp/once" "$list" 2>"$tmp/err" || fail "a text found once was not patched: $(cat "$tmp/err")"
[ "$(cat "$tmp/once/a/b.js")" = "$(printf 'x=1;\nclass P{close(){q.clear();stop()}}\nend')" ] || fail "wrong result: $(cat "$tmp/once/a/b.js")"
[ "$(tail -c 1 "$tmp/once/a/b.js" | od -An -c | tr -d ' ')" = '\n' ] || fail "the final newline was lost"
[ "$(stat -c %a "$tmp/once/a/b.js" 2>/dev/null || echo 640)" = 640 ] || fail "the file mode changed"
[ "$(ls "$tmp/once/a")" = b.js ] || fail "temp files left: $(ls "$tmp/once/a")"
grep -q 'a/b.js patched' "$tmp/err" || fail "the change is not reported"

mk nonl 'close(){stop()}'
"$patch" "$tmp/nonl" "$list" 2>/dev/null || fail "a file without a final newline was not patched"
[ "$(od -An -c "$tmp/nonl/a/b.js" | tr -d ' \n' | tail -c 2)" = ')}' ] || fail "a final newline was added"

refused() { # refused <name> <content> <count named>: patching fails, names the count, leaves the file
    mk "$1" "$2"
    cp "$tmp/$1/a/b.js" "$tmp/$1.orig"
    if "$patch" "$tmp/$1" "$list" 2>"$tmp/err"; then fail "$1: was patched"; fi
    grep -q "a/b.js: the text to find occurs $3 times, expected once" "$tmp/err" || fail "$1: the refusal does not name the count: $(cat "$tmp/err")"
    cmp -s "$tmp/$1/a/b.js" "$tmp/$1.orig" || fail "$1: the file changed"
    [ "$(ls "$tmp/$1/a")" = b.js ] || fail "$1: temp files left: $(ls "$tmp/$1/a")"
}
refused missing 'class P{close(){halt()}}\n' 0
refused twice 'close(){stop()}\nclose(){stop()}\n' 2
refused sameline 'close(){stop()}close(){stop()}\n' 2
# A second run finds the text gone: a patched folder is never patched again.
"$patch" "$tmp/once" "$list" 2>"$tmp/err" && fail "an already patched file was patched again"
grep -q "occurs 0 times" "$tmp/err" || fail "the second run does not name the missing text: $(cat "$tmp/err")"

mkdir -p "$tmp/nofile"
"$patch" "$tmp/nofile" "$list" 2>"$tmp/err" && fail "a missing file was accepted"
grep -q "a/b.js: no such file" "$tmp/err" || fail "the missing file is not named: $(cat "$tmp/err")"

badlist() { # badlist <list content> <word the refusal names>
    # shellcheck disable=SC2059 # the format is the fixture
    printf "$1" >"$tmp/bad.txt"
    mk bad 'close(){stop()}\n'
    "$patch" "$tmp/bad" "$tmp/bad.txt" 2>"$tmp/err" && fail "list accepted: $1"
    grep -q "$2" "$tmp/err" || fail "list $1: the refusal does not say $2: $(cat "$tmp/err")"
}
badlist 'find close(){stop()\nreplace x\n' 'find with no file'
badlist 'file a/b.js\nreplace x\n' 'replace with no find'
badlist 'file a/b.js\nfind close(){stop()\n' 'ends inside the change'
badlist '# nothing\n' 'lists no change'
badlist 'file a/b.js\nsubstitute x\n' 'not a file, find, replace'

# The real list: a release holding each find text once is patched.
mkdir -p "$tmp/real"
awk '/^file /{ f = substr($0, 6) } /^find /{ print f "\t" substr($0, 6) }' "$here/code-server-patch.txt" >"$tmp/finds"
[ -s "$tmp/finds" ] || fail "ci/code-server-patch.txt lists no change"
while IFS="$(printf '\t')" read -r file find; do
    mkdir -p "$(dirname "$tmp/real/$file")"
    printf 'a;%s;b\n' "$find" >>"$tmp/real/$file"
done <"$tmp/finds"
"$patch" "$tmp/real" 2>"$tmp/err" || fail "the real list did not apply: $(cat "$tmp/err")"
awk '/^file /{ f = substr($0, 6) } /^replace /{ print f "\t" substr($0, 9) }' "$here/code-server-patch.txt" >"$tmp/repls"
while IFS="$(printf '\t')" read -r file repl; do
    grep -qF "$repl" "$tmp/real/$file" || fail "$file does not hold the replacement"
done <"$tmp/repls"

echo "patch-code-server-test: ok"
