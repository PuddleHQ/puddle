// SPDX-License-Identifier: AGPL-3.0-or-later
//! The one thing that keeps the dev override out of a shipped build. It lives in a file with no
//! dependencies so `tests/dev_override.rs` can compile it alone with `rustc`, in a second, instead of
//! a whole release build of the crate's dependency tree.

#[cfg(all(feature = "dev-override", not(debug_assertions)))]
compile_error!(
    "the `dev-override` feature is for development builds only; release builds must refuse a runtime of another version"
);
