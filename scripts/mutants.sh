#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Mutation testing with cargo-mutants (docs/STANDARDS.md, "Mutation testing"). Usage:
#   scripts/mutants.sh diff [<base>]       the mutants on lines the change adds or changes, in the
#                                          listed crates only (the per-landing gate; `check.sh mutants`);
#                                          lines that only moved (below) are not changes
#   scripts/mutants.sh sweep [options]     every mutant of the listed crates (the nightly run)
#       --shard K/N      run shard K of N (cargo-mutants splits the mutant list; K counts from 0)
#       --crate NAME     only this crate (it need not be in the list: how a new crate is triaged)
#       --file PATH      with --crate: only this file, a path under the crate's directory (src/h2.rs)
#       --cache DIR      skip a crate whose inputs hashed the same as in a run that passed (below)
#       --uncached       ignore the cache and run everything (the weekly run that proves the cache)
#   scripts/mutants.sh --list              prints the listed crates
#   scripts/mutants.sh --units             prints the sweep's units, `CRATE`, `CRATE FILE` or `CRATE @K/N` per line
#   scripts/mutants.sh --matrix            prints the sweep's units as the workflow's job matrix: one-line JSON, a list of
#                                          {crate, file, shard, name} objects (needs jq; the workflow uses it as `matrix.include`)
#   scripts/mutants.sh --key CRATE [FILE|-] [K/N]
#                                          prints the cache key of the crate (or of one file unit, or one shard) (clean tree only)
# The crates are in scripts/mutants-crates.txt: a `CRATE` line lists the whole crate, `CRATE FILE` lines
# (FILE under the crate's directory, one per line) list only those files, so a big crate joins file by file
# while the rest is still being swept. A crate has either form, not both. `CRATE shards=N` lists the whole
# crate as N units, one per cargo-mutants shard (`--shard K/N`, which deals the mutant list out round-robin, so
# the shards are of equal size), for a crate whose sweep does not fit one job's time limit; each shard has its own
# cache entry and the run fails when any shard has a missed mutant or a timeout. Settings are in .cargo/mutants.toml. Results go to
# $MUTANTS_OUT (default <target dir>/mutants-out); a survivor or a timeout fails the run (exit 2 or 3
# from cargo-mutants, passed on), and the missed mutants are printed as `file:line: description`. Exit 4 (the unmutated
# tree fails its tests) prints `baseline failed` and the failing tests instead; no mutant was tested then.
#
# Moved lines (`diff` only): a file split cuts code out of one place and pastes it in another, and a diff shows every
# pasted line as added, so a PR that only moves the largest files would mutate all of them (PR #1961 held 287 mutants for a
# split with no logic change). An added line is dropped from the patch when it is a run of lines the same diff removes
# elsewhere: the trimmed text equal, each removed line used once (a copy, whose original stays, is not a move), the run
# of adjacent added lines at least 20 letters and digits long (git's own `--color-moved` bar, so a lone `}` never counts).
# A function that moved whole and unchanged then has no changed line and no mutant; one edited line in it keeps the
# function's mutants. The run's order on the removed side is not checked: its lines are unchanged text either way.
#
# Cache (a sweep only): a crate's result is reused only when every input that can change it is
# byte-identical to the last passing run: the committed trees of the crate and of every workspace crate
# it depends on (normal, build and dev, transitively), Cargo.lock, rust-toolchain.toml,
# .cargo/mutants.toml, .config/nextest.toml, this script and the cargo-mutants version. The key is
# conservative on purpose (a change to a dependency re-runs every crate above it) and a dirty tree
# never uses it. A failed or empty `cargo tree` gives no key: `--key` exits 1 and a sweep runs that crate uncached and records nothing. Only a passing run is recorded, so a cache never hides a survivor. `--uncached` runs
# everything and, when a crate has a cache entry, says so if the two outcomes differ (the weekly run).
#
# Cargo home: `diff` and `sweep` run cargo with a private CARGO_HOME, a fresh directory per run that is removed
# when the run ends (and made only when a mutation run is about to start, so a cache hit costs nothing). Cargo serialises on a lock in the package cache of its CARGO_HOME, and on a host where
# several runs share ~/.cargo a mutant's tests could wait on another run's lock until the mutant timed out
# without a single test having started. The private home is seeded from the shared one (its registry, git and
# config.toml, copied with reflinks where the file system has them; elsewhere a plain copy, a minute for a few GB, small beside a sweep), then `cargo fetch --locked` downloads
# whatever is still missing, once, before the first mutant. MUTANTS_SHARED_CARGO_HOME=1 keeps the caller's
# CARGO_HOME instead. The toolchains stay where they are (RUSTUP_HOME is pinned to the caller's).
#
# Temp dir: cargo-mutants copies the tree once per job (and each copy builds its own target dir), by default into
# the system temp dir; on a host where /tmp is a RAM-backed tmpfs a run filled it (7 and 13 GB copies at once) and
# every other process that wrote there failed. `diff` and `sweep` therefore set TMPDIR to a fresh directory under
# /var/tmp/puddle-mutants-UID (disk, not tmpfs; MUTANTS_TMPDIR=DIR uses DIR/mutants-tmp.* instead), removed when the
# run ends, which also holds the private cargo home. The default is short on purpose: under a long target path the boot
# tests' socket paths pass the 107-byte limit and the unmutated baseline of puddle-host fails with PathTooLong. The jobs are capped so the copies fit: MUTANTS_JOBS (default 2) is lowered to the free
# space of that directory divided by MUTANTS_JOB_GB (default 14, at least 1 job); MUTANTS_FREE_GB overrides the
# measured free space (the self-test uses it). The copies and the builds stay there, but the test processes get the
# TMPDIR the caller had (PUDDLE_TEST_TMPDIR, read by scripts/cap-test-memory.sh), so a host that keeps TMPDIR in RAM
# runs the tests' fixtures in RAM here as in the other gates; a caller with no TMPDIR leaves the tests on the copy's disk.
set -eu

cd "$(dirname "$0")/.."
# The real cargo: CARGO if set, else the first `cargo` on PATH that is not mbx's wrapper (a directory with `mbx-target`) and not a
# mise `command-wrappers/bin`: under those the cargo-mutants copies fail with "could not find the real Cargo". Plain `cargo` if none.
find_cargo() {
    ifs_saved=$IFS
    IFS=:
    for dir in $PATH; do
        [ -n "$dir" ] && [ -x "$dir/cargo" ] || continue
        [ ! -e "$dir/mbx-target" ] || continue
        case $dir in */command-wrappers/bin) continue ;; esac
        IFS=$ifs_saved
        echo "$dir/cargo"
        return
    done
    IFS=$ifs_saved
    echo cargo
}
cargo="${CARGO:-$(find_cargo)}"
unset CARGO
target="${CARGO_TARGET_DIR:-target}"
out="${MUTANTS_OUT:-$target/mutants-out}"
# cargo-mutants gives each of its parallel jobs its own copy of the tree and, unless told otherwise, that
# copy's own target directory. A shared CARGO_TARGET_DIR made them race: cargo names a workspace member's
# artifacts from its path inside the workspace, so every copy writes the same files, and one job tested
# another job's mutant (a different set of mutants survived on each of two runs). So it is not passed on.
unset CARGO_TARGET_DIR
list=scripts/mutants-crates.txt
# The home cargo would use without our private one, taken before it is replaced.
shared_home="${CARGO_HOME:-${HOME:-}/.cargo}"
# Mutants tested at the same time (each copies the tree and builds it): MUTANTS_JOBS, default 2.
jobs="${MUTANTS_JOBS:-2}"

# The list's entries, comments and blank lines dropped: `CRATE` or `CRATE FILE` per line.
entries() { sed 's/#.*//' "$list" | awk 'NF { print $1, ($2 ~ /^shards=/ ? "" : $2) }'; }
# The shard count of a crate that lists `shards=N`, else empty.
shards_of() { sed 's/#.*//' "$list" | awk -v c="$1" '$1 == c && $2 ~ /^shards=/ { sub("shards=", "", $2); print $2 }'; }
crates() { entries | awk '!seen[$1]++ { print $1 }'; }
# The listed files of a crate under the crate's directory, empty when the whole crate is listed.
files_of() { entries | awk -v c="$1" '$1 == c && NF > 1 { print $2 }'; }
# The sweep's units: a whole crate, or one file of a crate that lists files.
# A sharded crate is N units `CRATE @K/N`.
units() {
    entries | sed 's/ $//' | while read -r c f; do
        n=$(shards_of "$c")
        if [ -n "$n" ] && [ -z "$f" ]; then
            k=0
            while [ "$k" -lt "$n" ]; do
                echo "$c @$k/$n"
                k=$((k + 1))
            done
        else
            echo "${c}${f:+ $f}"
        fi
    done
}
# A path as one word for file and directory names: src/h2.rs -> src-h2-rs.
slug() { printf '%s\n' "$1" | tr '/.' '--'; }

# Refuses a list that is malformed: more than two words on a line, a crate listed both whole and by file,
# or `shards=N` with anything but a positive number.
check_list() {
    sed 's/#.*//' "$list" | awk 'NF > 2 { bad = 1; print "mutants: " $0 ": a line is CRATE, CRATE FILE or CRATE shards=N" > "/dev/stderr" }
        NF == 2 && $2 ~ /^shards=/ && $2 !~ /^shards=[1-9][0-9]*$/ { bad = 1; print "mutants: " $0 ": shards=N needs a positive number" > "/dev/stderr" }
        NF == 1 || $2 ~ /^shards=/ { whole[$1] = 1 } NF == 2 && $2 !~ /^shards=/ { part[$1] = 1 }
        END { for (c in whole) if (c in part) { bad = 1; print "mutants: " c " is listed whole and by file" > "/dev/stderr" }
              exit bad }'
}

# The workspace crates a crate depends on, itself included, one per line.
closure() {
    tree=$("$cargo" tree -p "$1" -e normal,build,dev --prefix none --offline 2>/dev/null) || {
        echo "mutants: cargo tree -p $1 failed, so the crate has no cache key" >&2
        return 1
    }
    list=$(echo "$tree" | awk '$1 ~ /^puddle/ { print $1 }' | sort -u)
    [ -n "$list" ] || {
        echo "mutants: cargo tree -p $1 lists no workspace crate, so the crate has no cache key" >&2
        return 1
    }
    echo "$list"
}

# The cache key of a crate, or of one file unit of it ($2, `-` for none), or of one shard of it ($3): a hash of the committed trees of its closure and the shared inputs.
crate_key() {
    deps=$(closure "$1") || return 1
    {
        for c in $deps; do
            printf '%s %s\n' "$c" "$(git rev-parse "HEAD:crates/$c")"
        done
        # The files the run covers (the unit's one file, else every listed file): a unit's key does not
        # change when another file joins the list.
        if [ -n "${2:-}" ] && [ "$2" != - ]; then echo "$2"; else files_of "$1"; fi
        # Which shard of the mutant list the run covers (a unit's key differs per shard).
        echo "shard ${3:-}"
        for f in Cargo.lock rust-toolchain.toml .cargo/mutants.toml .config/nextest.toml scripts/mutants.sh; do
            printf '%s %s\n' "$f" "$(git rev-parse "HEAD:$f")"
        done
        "$cargo" mutants --version
    } | sha256sum | cut -d' ' -f1
}

report() {
    # $1 is the run's mutants.out, $2 the exit status of cargo-mutants. Status 4 is a failing unmutated baseline: no mutant was tested,
    # so the result files are empty; say that, with the failing tests from the baseline log, instead of listing survivors.
    if [ "${2:-0}" = 4 ]; then
        echo "mutants: baseline failed: the tests fail in the unmutated tree, so no mutant was tested ($1)" >&2
        [ -z "${GITHUB_ACTIONS:-}" ] || echo "::error title=mutants baseline failed::the tests fail in the unmutated tree; no mutant was tested" >&2
        if [ -f "$1/log/baseline.log" ]; then
            grep -E '^[[:space:]]*FAIL |^test .* \.\.\. FAILED$' "$1/log/baseline.log" | sed 's/^[[:space:]]*/  failing: /' | sort -u >&2 || true
        fi
        return 0
    fi
    # Prints the survivors of the run in $1 as `file:line: what`.
    for f in missed.txt timeout.txt; do
        [ -s "$1/$f" ] || continue
        echo "--- $f ($1)" >&2
        cat "$1/$f" >&2
    done
}

# Reads `git diff -U0 --no-renames` on stdin and writes a patch of the added lines that did not only move (see the
# header): one hunk per run of kept lines, `@@ -0,0 +N,K @@`, under its file's headers. A file with nothing kept is left out.
drop_moved() {
    awk '
    function trim(t) { gsub(/^[ \t]+|[ \t]+$/, "", t); return t }
    function alnum(t) { gsub(/[^A-Za-z0-9]/, "", t); return length(t) }
    function flush_block(   k) {
        # One block of adjacent matchable added lines is a move when it is long enough; else give its lines back.
        if (bn == 0) return
        if (balnum >= 20) { for (k = 0; k < bn; k++) moved[bidx[k]] = 1 }
        else { for (k = 0; k < bn; k++) avail[btext[k]]++ }
        bn = 0; balnum = 0
    }
    BEGIN { bn = 0; balnum = 0 }
    /^diff --git / { inhunk = 0; path = ""; next }
    !inhunk && /^\+\+\+ / { path = ($0 == "+++ /dev/null") ? "" : substr($0, 7); next }
    !inhunk && /^--- / { next }
    /^@@ / {
        inhunk = 1; hunk++
        n = $3; sub(/^\+/, "", n); sub(/,.*/, "", n); newno = n + 0
        next
    }
    inhunk && /^-/ { t = trim(substr($0, 2)); avail[t]++; next }
    inhunk && /^\+/ {
        na++; apath[na] = path; aline[na] = newno; ahunk[na] = hunk; atext[na] = trim(substr($0, 2)); raw[na] = substr($0, 2)
        newno++
        next
    }
    END {
        prev = 0
        for (i = 1; i <= na; i++) {
            adjacent = (i > 1 && ahunk[i] == ahunk[i - 1])
            if (!adjacent) { flush_block() }
            if (avail[atext[i]] > 0) {
                avail[atext[i]]--
                btext[bn] = atext[i]; bidx[bn] = i; bn++; balnum += alnum(atext[i])
            } else { flush_block() }
        }
        flush_block()
        cur = ""; last = -1
        for (i = 1; i <= na; i++) {
            if (moved[i] || apath[i] == "") continue
            if (apath[i] != cur) {
                cur = apath[i]; last = -1
                printf "diff --git a/%s b/%s\n--- a/%s\n+++ b/%s\n", cur, cur, cur, cur
            }
            j = i; while (j + 1 <= na && !moved[j + 1] && apath[j + 1] == cur && aline[j + 1] == aline[j] + 1 && ahunk[j + 1] == ahunk[i]) j++
            printf "@@ -0,0 +%d,%d @@\n", aline[i], j - i + 1
            for (k = i; k <= j; k++) print "+" raw[k]
            i = j
        }
    }'
}

# Removes what the run made; the private cargo home sits inside the private TMPDIR.
cleanup() { rm -rf "${work_tmp:-}"; }

# Points TMPDIR at a fresh directory under the target dir (see the header) and lowers $jobs to what fits there.
private_tmp() {
    [ -z "${work_tmp:-}" ] || return 0
    base="${MUTANTS_TMPDIR:-/var/tmp/puddle-mutants-$(id -u)}"
    case $base in /*) ;; *) base="$PWD/$base" ;; esac
    mkdir -p "$base"
    work_tmp=$(mktemp -d "$base/mutants-tmp.XXXXXX")
    trap cleanup EXIT
    # The caller's own TMPDIR (a RAM directory on the hosts that set one) goes to the test processes alone, through
    # scripts/cap-test-memory.sh: their fixtures are small and fsync-heavy, and under the target dir a disk shared with
    # other runs made each fsync wait for its journal (a store test took 67 s that runs in 2 s in the default profile).
    if [ -z "${PUDDLE_TEST_TMPDIR:-}" ] && [ -n "${TMPDIR:-}" ] && [ -d "$TMPDIR" ]; then
        PUDDLE_TEST_TMPDIR="$TMPDIR"
        export PUDDLE_TEST_TMPDIR
    fi
    export TMPDIR="$work_tmp"
    free_gb="${MUTANTS_FREE_GB:-$(df -Pk "$work_tmp" | awk 'NR == 2 { print int($4 / 1048576) }')}"
    case $free_gb in
    '' | *[!0-9]*) echo "mutants: cannot read the free space of $base, keeping $jobs job(s)" >&2 && return 0 ;;
    esac
    fit=$((free_gb / ${MUTANTS_JOB_GB:-14}))
    [ "$fit" -ge 1 ] || fit=1
    if [ "$fit" -lt "$jobs" ]; then
        echo "mutants: ${free_gb} GB free in $base: running $fit job(s) instead of $jobs" >&2
        jobs=$fit
    fi
}

# Points CARGO_HOME at a private, seeded copy of the shared one (see the header). Removed with the private TMPDIR.
private_cargo_home() {
    [ "${MUTANTS_SHARED_CARGO_HOME:-0}" != 1 ] || return 0
    [ -z "${home:-}" ] || return 0
    [ -n "${RUSTUP_HOME:-}" ] || ! [ -n "${HOME:-}" ] || export RUSTUP_HOME="$HOME/.rustup"
    home=$(mktemp -d "${TMPDIR:-/tmp}/mutants-cargo-home.XXXXXX")
    for item in registry git config.toml; do
        [ -e "$shared_home/$item" ] || continue
        cp -a --reflink=auto "$shared_home/$item" "$home/$item" 2>/dev/null || cp -a "$shared_home/$item" "$home/$item"
    done
    export CARGO_HOME="$home"
    "$cargo" fetch --locked >&2
}

mode=${1:-}
[ "$#" -eq 0 ] || shift
check_list || exit 2
case $mode in
--list)
    crates
    ;;
--units)
    units
    ;;
--matrix)
    units | jq -R 'split(" ") | (.[1] // "") as $x |
        if ($x | startswith("@")) then {crate: .[0], file: "", shard: $x[1:], name: ("shard-" + ($x[1:] | gsub("/"; "of")))}
        else {crate: .[0], file: $x, shard: "", name: ($x | gsub("[/.]"; "-"))} end' | jq -sc .
    ;;
--key)
    crate_key "$1" "${2:-}" "${3:-}"
    ;;
diff)
    base=${1:-}
    [ -n "$base" ] || base=$(git merge-base HEAD origin/develop)
    mkdir -p "$out"
    patch="$out/change.diff"
    raw="$out/change-raw.diff"
    : >"$raw"
    status=0
    args=
    for c in $(crates); do
        args="$args -p $c"
        paths=
        for f in $(files_of "$c"); do paths="$paths crates/$c/$f"; done
        # shellcheck disable=SC2086 # paths are words by design (no spaces in the list)
        git diff -U0 --no-renames "$base" -- ${paths:-crates/$c/} >>"$raw"
    done
    if ! grep -q '^@@' "$raw"; then
        echo "mutants: no change in the listed crates ($(crates | tr '\n' ' ')), nothing to mutate"
        exit 0
    fi
    drop_moved <"$raw" >"$patch"
    if ! grep -q '^@@' "$patch"; then
        echo "mutants: the change in the listed crates only moves lines, nothing to mutate"
        exit 0
    fi
    private_tmp
    private_cargo_home
    # shellcheck disable=SC2086 # -p flags are words by design
    "$cargo" mutants $args --in-diff "$patch" -j "$jobs" --output "$out/diff" || status=$?
    report "$out/diff/mutants.out" "$status"
    exit "$status"
    ;;
sweep)
    shard='' only='' onlyfile='' cache='' uncached=0
    while [ "$#" -gt 0 ]; do
        case $1 in
        --shard) shard=$2 && shift 2 ;;
        --crate) only=$2 && shift 2 ;;
        --file) onlyfile=$2 && shift 2 ;;
        --cache) cache=$2 && shift 2 ;;
        --uncached) uncached=1 && shift ;;
        *) echo "mutants: unknown option $1" >&2 && exit 2 ;;
        esac
    done
    [ -z "$onlyfile" ] || [ -n "$only" ] || { echo "mutants: --file needs --crate" >&2 && exit 2; }
    # One unit per line, "CRATE", "CRATE FILE" or "CRATE @K/N" (one shard of a crate that lists shards=N). --crate alone is the crate as listed (all its listed
    # files in one run, or the whole crate when it lists none); with --file it is that one file.
    if [ -n "$onlyfile" ]; then
        todo="$only $onlyfile"
    elif [ -n "$only" ]; then
        todo=$only
    else
        todo=$(units)
    fi
    status=0
    while read -r c f; do
        # The files this run covers, and the names its output and cache entry carry; a shard unit, or --shard,
        # adds the shard to both.
        us=$shard
        case $f in @*) us=${f#@} f='' ;; esac
        if [ -n "$f" ]; then
            files=$f name=$c-$(slug "$f") dir=$out/$c/$(slug "$f")
        else
            files=$(files_of "$c") name=$c dir=$out/$c
        fi
        if [ -n "$us" ]; then
            name=$name-shard-$(echo "$us" | tr '/' '-') dir=$dir/shard-$(echo "$us" | tr '/' '-')
        fi
        key=
        if [ -n "$cache" ] && [ -z "$(git status --porcelain --untracked-files=no)" ]; then
            # No usable key (cargo tree failed): run the crate uncached and record nothing.
            key=$(crate_key "$c" "${f:--}" "$us") || key=
            if [ -n "$key" ] && [ "$uncached" = 0 ] && [ -e "$cache/$name-$key.ok" ]; then
                echo "mutants: $name unchanged since a passing run ($key), skipped"
                continue
            fi
        fi
        shard_args=
        [ -z "$us" ] || shard_args="--shard $us"
        file_args=
        for x in $files; do file_args="$file_args -f crates/$c/$x"; done
        mkdir -p "$dir"
        private_tmp
        private_cargo_home
        rc=0
        # shellcheck disable=SC2086 # shard_args and file_args are words by design
        "$cargo" mutants -p "$c" -j "$jobs" $shard_args $file_args --output "$dir" </dev/null || rc=$?
        report "$dir/mutants.out" "$rc"
        if [ "$rc" -ne 0 ]; then
            status=$rc
            [ -n "$key" ] && [ -e "$cache/$name-$key.ok" ] &&
                echo "mutants: MISMATCH: $name passed with this cache key before and fails now (key $key)" >&2
        elif [ -n "$key" ]; then
            mkdir -p "$cache"
            : >"$cache/$name-$key.ok"
        fi
    done <<EOF
$todo
EOF
    exit "$status"
    ;;
*)
    echo "usage: scripts/mutants.sh diff [<base>] | sweep [--shard K/N] [--crate C [--file F]] [--cache DIR] [--uncached] | --list | --units | --matrix" >&2
    exit 2
    ;;
esac
