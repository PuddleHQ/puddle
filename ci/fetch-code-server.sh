#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Puts the pinned code-server release in <dest-dir>, for the VM tests (PUDDLE_CODE_SERVER_DIR): the
# folder the host mounts read-only into guests. The download must match the SHA-256 pinned in
# ci/code-server.sha256; the changes in ci/code-server-patch.txt are then applied (ci/patch-code-server.sh).
# `cargo xtask code-server` builds the same folder for a release; this script needs no Rust build.
# Usage: ci/fetch-code-server.sh <dest-dir> [<version>]    version defaults to the first pinned one
# CODE_SERVER_BASE_URL replaces https://github.com/coder/code-server/releases/download (tests);
# FETCH_ATTEMPTS and FETCH_RETRY_BASE_S set the retry window (ci/fetch-retry.sh).
# Works in Linux sh and Git Bash. Network failures are retried (infrastructure) and each retry is
# printed; a checksum mismatch never is.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=ci/fetch-retry.sh
. "$here/fetch-retry.sh"
[ "$#" -ge 1 ] && [ "$#" -le 2 ] || { echo "usage: $0 <dest-dir> [<version>]" >&2; exit 2; }
dest=$1
version=${2:-}

# The pinned line: `<version> <asset> <sha256>`.
line=$(awk -v v="$version" '!/^#/ && NF >= 3 && (v == "" || $1 == v) { print; exit }' "$here/code-server.sha256")
[ -n "$line" ] || { echo "fetch-code-server: nothing pinned for ${version:-any version} in ci/code-server.sha256" >&2; exit 1; }
version=${line%% *}
rest=${line#* }
asset=${rest%% *}
want=${rest##* }

if [ -e "$dest" ] && [ -n "$(ls -A "$dest" 2>/dev/null)" ]; then
    echo "fetch-code-server: $dest exists and is not empty" >&2
    exit 1
fi
mkdir -p "$dest"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
base=${CODE_SERVER_BASE_URL:-https://github.com/coder/code-server/releases/download}
url="$base/v$version/$asset"
download fetch-code-server "$url" "$work/$asset" 600
# Hash from stdin: for a path with backslashes, Git Bash's sha256sum puts a backslash before the hash.
got=$(sha256sum < "$work/$asset" | cut -d' ' -f1)
if [ "$got" != "$want" ]; then
    echo "fetch-code-server: checksum mismatch for $asset: got $got, pinned $want" >&2
    exit 1
fi
# The same refusals as `cargo xtask code-server` (crates/xtask/src/code_server.rs): a link outside
# node_modules/.bin, any entry that is not a file, folder or link, and names that differ only in case.
# `tar -tv` lines: <mode> <owner> <size> <date> <time> <name>[ -> <target>]; field 6 on is the name.
tar -tvzf "$work/$asset" | awk '
    { t = substr($0, 1, 1); name = $0; for (i = 0; i < 5; i++) sub(/^[^ ]+ +/, "", name); sub(/ (->|link to) .*/, "", name) }
    t == "-" || t == "d" { next }
    (t == "l" || t == "h") && name ~ /\/node_modules\/\.bin\// { next }
    { print "fetch-code-server: " name " is a link or special entry outside node_modules/.bin, which the bundle does not carry"; bad = 1 }
    END { exit bad }' >&2 || exit 1
dup=$(tar -tzf "$work/$asset" | sed 's|/$||' | sort -u | awk '{ k = tolower($0) } k in seen { print $0 " and " seen[k]; exit } { seen[k] = $0 }')
[ -z "$dup" ] || { echo "fetch-code-server: $asset has names that differ only in case: $dup" >&2; exit 1; }
# Without the release's top folder, and without the command shims of node_modules/.bin (the only
# symbolic links in it; nothing uses them at run time).
tar -xzf "$work/$asset" -C "$dest" --strip-components=1 --exclude='*/node_modules/.bin'
for f in bin/code-server lib/node package.json LICENSE; do
    [ -f "$dest/$f" ] || { echo "fetch-code-server: $asset has no $f" >&2; exit 1; }
done
# Puddle's changes to the release (ci/code-server-patch.txt); the list's hash goes into code-server.json,
# so a folder patched with another list (or none) is never taken for this one.
"$here/patch-code-server.sh" "$dest"
patch=$(sha256sum < "$here/code-server-patch.txt" | cut -d' ' -f1)
printf '{\n  "version": "%s",\n  "asset": "%s",\n  "sha256": "%s",\n  "patch": "%s"\n}\n' "$version" "$asset" "$got" "$patch" >"$dest/code-server.json"
echo "fetch-code-server: $asset verified ($got), patched (ci/code-server-patch.txt $patch), installed in $dest" >&2
