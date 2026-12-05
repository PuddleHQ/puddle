// SPDX-License-Identifier: AGPL-3.0-or-later
//! The async runtime of the host process, built the same way by `puddle serve` and the desktop app.

use std::io;

use tokio::runtime::{Builder, Runtime};

/// Most threads the runtime's blocking pool may start (tokio's default is 512).
///
/// Calls a guest can drive without limit (the proxy's decisions, DNS lookups, agent signing and
/// connection records) run on their own lanes and never enter this pool. What is left is the
/// host's own work (vault, backups, restore, the API's store calls), each capped by its caller.
/// A bound this size keeps a runaway caller from starting hundreds of threads and leaves the
/// API a pool that can still grow for its next call.
pub const MAX_BLOCKING_THREADS: usize = 64;

/// The multi-thread runtime of the host process, with its blocking pool bounded by
/// [`MAX_BLOCKING_THREADS`].
///
/// # Errors
///
/// When the operating system can't start the runtime's threads.
pub fn build_runtime() -> io::Result<Runtime> {
    Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(MAX_BLOCKING_THREADS)
        .build()
}

#[cfg(test)]
mod tests;
