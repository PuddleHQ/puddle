#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Every tracked source file must carry an SPDX licence identifier in its first two lines (the
# second allows for a shebang), and the identifier must be the licence of the file's crate (from
# `cargo metadata`), or of the workspace root for a file outside every crate. Generated files, lock
# files and documents are exempt (CONTRIBUTING.md, "Licence headers").
#
# Files that come from elsewhere keep their own identifier: the folders in `own_licence` below.
# Add a folder only with a licence file or a written reason beside it.
set -eu
cd "$(dirname "$0")/.."

# Folders whose files keep their own licence. ci/msb-repros is the Puddle fork's own test material
# for microsandbox (Apache-2.0, the fork's licence); vendor/ holds third-party crates.
own_licence='^(vendor|ci/msb-repros)/'

root=$(pwd)
# One "<crate dir relative to the root><TAB><licence>" line per workspace member; "." is the root.
# The output does not depend on the toolchain, so a machine without the pinned one (the light CI
# job) falls back to stable.
metadata() {
    cargo metadata --no-deps --format-version 1 --offline 2>/dev/null ||
        RUSTUP_TOOLCHAIN=stable cargo metadata --no-deps --format-version 1 --offline
}
crates=$(metadata | python3 -I -c '
import json, os, sys
root = sys.argv[1]
for p in json.load(sys.stdin)["packages"]:
    if p["license"] is None:
        sys.exit("crate %s has no licence in cargo metadata" % p["name"])
    print("%s\t%s" % (os.path.relpath(os.path.dirname(p["manifest_path"]), root), p["license"]))
' "$root")
root_licence=$(printf '%s\n' "$crates" | awk -F'\t' '$1 == "." { print $2 }')
if [ -z "$root_licence" ]; then
    root_licence=$(sed -n 's/^license = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
fi
[ -n "$root_licence" ] || { echo "no workspace licence found" >&2; exit 1; }

missing=0
# One awk process reads every file's first two lines itself (getline), so the script forks a handful
# of times, not about eight per tracked file: thousands of forks failed with "Cannot fork" under
# heavy memory reclaim when many workers ran at once. The licence a file must carry is the
# longest crate dir that is a prefix of the path, else the root's.
git ls-files -- '*.rs' '*.toml' '*.sh' '*.ps1' '*.yml' '*.yaml' '*.ts' '*.js' \
    '*.svelte' '*.html' '*.css' '.githooks/*' '.config/*' | awk -v crates="$crates" -v def="$root_licence" \
    -v own="$own_licence" '
    BEGIN {
        n = split(crates, rows, "\n")
        for (i = 1; i <= n; i++) {
            split(rows[i], kv, "\t")
            if (kv[1] != "." && kv[1] != "") { dir[++ncrate] = kv[1]; lic[ncrate] = kv[2] }
        }
    }
    function expected(f,   i, best, want) {
        best = 0; want = def
        for (i = 1; i <= ncrate; i++)
            if (index(f, dir[i] "/") == 1 && length(dir[i]) > best) { best = length(dir[i]); want = lic[i] }
        return want
    }
    {
        f = $0
        if ((getline first < f) < 0) next
        line = first
        if (index(line, "SPDX-License-Identifier:") == 0) {
            line = ""
            if ((getline second < f) > 0 && index(second, "SPDX-License-Identifier:") > 0) line = second
        }
        close(f)
        first = ""; second = ""
        if (line == "") { print "missing SPDX header: " f > "/dev/stderr"; bad = 1; next }
        if (f ~ own) next
        gsub(/\r/, "", line)
        sub(/.*SPDX-License-Identifier:[ \t]*/, "", line)
        sub(/[ \t]*(-->|\*\/)[ \t]*$/, "", line)
        want = expected(f)
        if (line != want) { print "wrong SPDX identifier: " f " says " line ", its crate is " want > "/dev/stderr"; bad = 1 }
    }
    END { exit bad }' || missing=1
[ "$missing" -eq 0 ] && echo "SPDX headers ok"
exit "$missing"
