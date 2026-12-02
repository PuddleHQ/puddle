#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Tests ci/install-toolchain.sh against a fake `rustup`: the pinned toolchain becomes the default, every other
# installed toolchain is uninstalled, and the pinned one stays.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
# shellcheck disable=SC1091 # the helper sits in scripts/
. "$here/../scripts/test-fail.sh"

mkdir "$tmp/bin"
cat >"$tmp/bin/rustup" <<'FAKE'
#!/usr/bin/env bash
echo "rustup $*" >>"$FAKE_LOG"
case "$1 $2" in
"show active-toolchain") echo "1.99.0-x86_64-unknown-linux-gnu (overridden by '/repo/rust-toolchain.toml')" ;;
"toolchain list") printf 'stable-x86_64-unknown-linux-gnu\n1.99.0-x86_64-unknown-linux-gnu\nnightly-x86_64-unknown-linux-gnu\n' ;;
esac
FAKE
printf '#!/usr/bin/env bash\necho "rustc 1.99.0"\n' >"$tmp/bin/rustc"
chmod +x "$tmp/bin/rustup" "$tmp/bin/rustc"

FAKE_LOG="$tmp/log" PATH="$tmp/bin:$PATH" "$here/install-toolchain.sh" >"$tmp/out"

grep -qx "rustup default 1.99.0-x86_64-unknown-linux-gnu" "$tmp/log" || fail "the pinned toolchain was not made the default"
grep -qx "rustup toolchain uninstall stable-x86_64-unknown-linux-gnu" "$tmp/log" || fail "stable was not uninstalled"
grep -qx "rustup toolchain uninstall nightly-x86_64-unknown-linux-gnu" "$tmp/log" || fail "nightly was not uninstalled"
! grep -q "uninstall 1.99.0" "$tmp/log" || fail "the pinned toolchain was uninstalled"
grep -qx "rustc 1.99.0" "$tmp/out" || fail "the version line is missing"
echo "install-toolchain-test: ok"
