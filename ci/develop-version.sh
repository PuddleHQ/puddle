#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# The version a develop build reports, so it sorts above every published release (Windows Installer refuses
# to upgrade a newer installed version down to an older one: msiexec 1603, which failed the upgrade job from
# v0.1.0 for builds stamped 0.0.<run number>).
#
#   ci/develop-version.sh <workspace version> <build number> [<newest release tag>]
#
# Prints the version ci/build-msi.sh stamps. A numbered workspace version, or no build number, is printed as is
# (the build number only stamps the unversioned develop line, 0.0.0). With the newest published release vX.Y.Z
# it is X.(Y+1).<build number>: above that release and every patch of it, below the release after it, and
# strictly newer per run (the upgrade test requires it). Without a release it is 0.0.<build number>. MSI
# versions have a minor up to 255 and a build field up to 65535. Self-test: ci/develop-version-test.sh.
set -eu

fail() { echo "develop-version: $*" >&2; exit 1; }
[ "$#" -ge 2 ] && [ "$#" -le 3 ] || fail "usage: $0 <workspace version> <build number> [<newest release tag>]"
cargo_version=$1 build=$2 tag=${3:-}

if [ "$cargo_version" != 0.0.0 ] || [ -z "$build" ]; then
    echo "$cargo_version"
    exit 0
fi
case "$build" in
*[!0-9]*) fail "BUILD_NUMBER '$build' is not a number" ;;
esac
[ "$build" -le 65535 ] || fail "BUILD_NUMBER $build does not fit the MSI build field (65535)"
if [ -z "$tag" ]; then
    echo "0.0.$build"
    exit 0
fi
release=${tag#v}
case "$release" in
"$tag" | *[!0-9.]* | *..* | .* | *. | *.*.*.*) fail "newest release tag '$tag' is not a release tag vX.Y.Z" ;;
*.*.*) ;;
*) fail "newest release tag '$tag' is not a release tag vX.Y.Z" ;;
esac
major=${release%%.*}
rest=${release#*.}
minor=${rest%%.*}
[ "$minor" -lt 255 ] || fail "release $tag leaves no minor to stamp above it"
echo "$major.$((minor + 1)).$build"
