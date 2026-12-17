#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# First check of a job whose tests run cargo over the whole dependency graph with an empty cargo home
# (the windows nextest partitions): `cargo metadata --locked --offline` needs every crate source on disk
# and downloads nothing. When one is absent the job says so at once, instead of one late
# `failed to load source for dependency ...` per partition (the red of 2026-12-17: the `ci/cargo-fetch.sh`
# step had been dropped from the job).
set -eu

if out=$(cargo metadata --locked --offline --format-version 1 2>&1 >/dev/null); then
    exit 0
fi
printf '%s\n' "$out" >&2
echo "::error title=crate sources missing::crate sources missing: cargo fetch step was dropped (ci/cargo-fetch.sh must run before this step)" >&2
exit 1
