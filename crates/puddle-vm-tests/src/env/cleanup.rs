// SPDX-License-Identifier: AGPL-3.0-or-later
//! The removal of a run's sandboxes: it lists, stops and removes real msb sandboxes, so only the
//! `vm-linux` and `vm-windows` lanes run it. The folder-level helpers it calls are unit-tested in
//! `super`.

use std::path::Path;
use std::sync::Arc;

use microsandbox::Context;
use microsandbox::sandbox::SandboxListBuilder;

use super::{MSB_LOGS_DIR, STOP_TIMEOUT, Settings, keep_logs};
use crate::error::HarnessError;

/// Stops and removes every sandbox of the run that `settings` names, copying each one's msb logs
/// to the kept-logs folder first. The names removed; the first error once every sandbox was tried.
pub(super) async fn remove_owned(
    context: &Arc<dyn Context>,
    settings: &Settings,
    sandboxes_dir: &Path,
) -> Result<Vec<String>, HarnessError> {
    let page = context
        .sandbox_ops()
        .list(Arc::clone(context), SandboxListBuilder::default())
        .await?;
    let mut removed = Vec::new();
    let mut first_error = None;
    for handle in page.sandboxes {
        let name = handle.name().to_owned();
        if !settings.prefix.owns(&name) {
            continue;
        }
        if let Ok(sandbox) = handle.connect().await
            && sandbox.stop_with_timeout(STOP_TIMEOUT).await.is_err()
            && let Err(e) = sandbox.kill().await
        {
            first_error.get_or_insert_with(|| HarnessError::from(e));
        }
        keep_logs(
            &sandboxes_dir.join(&name).join(MSB_LOGS_DIR),
            &settings.kept_logs().join(&name).join(MSB_LOGS_DIR),
        );
        match context.sandboxes().remove(&name).await {
            Ok(()) => removed.push(name),
            Err(e) => {
                first_error.get_or_insert_with(|| HarnessError::from(e));
            }
        }
    }
    first_error.map_or(Ok(removed), Err)
}
