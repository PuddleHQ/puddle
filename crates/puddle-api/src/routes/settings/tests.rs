// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::settings::{SettingsLock, SettingsRepoError};
use futures_util::future::BoxFuture;
use puddle_services::error::ErrorCode;
use tokio::sync::OwnedMutexGuard;

use super::*;

/// A repo whose reads fail, like a file that cannot be read.
struct Unreadable;

impl SettingsRepo for Unreadable {
    /// Nothing changes these documents, so the cycles it would serialise do not exist.
    fn lock(&self) -> BoxFuture<'static, OwnedMutexGuard<()>> {
        SettingsLock::default().hold()
    }
    fn load_global(&self) -> Result<Option<Value>, SettingsRepoError> {
        Err(SettingsRepoError::new(
            "/data/global.json is not valid JSON",
        ))
    }
    fn save_global(&self, _: Value) -> Result<(), SettingsRepoError> {
        Ok(())
    }
    fn load_workspace(&self, _: &WorkspaceId) -> Result<Option<Value>, SettingsRepoError> {
        Err(SettingsRepoError::new("permission denied"))
    }
    fn save_workspace(&self, _: &WorkspaceId, _: Value) -> Result<(), SettingsRepoError> {
        Ok(())
    }
    fn delete_workspace(&self, _: &WorkspaceId) -> Result<(), SettingsRepoError> {
        Ok(())
    }
    fn load_app_icon(&self) -> Result<Option<Vec<u8>>, SettingsRepoError> {
        Ok(None)
    }
    fn save_app_icon(&self, _: &[u8]) -> Result<(), SettingsRepoError> {
        Ok(())
    }
    fn delete_app_icon(&self) -> Result<(), SettingsRepoError> {
        Ok(())
    }
}

#[test]
fn the_unreadable_repo_still_accepts_saves() {
    Unreadable.save_global(json!({})).unwrap();
    let name = WorkspaceId::new("box").unwrap();
    Unreadable.save_workspace(&name, json!({})).unwrap();
    assert_eq!(Unreadable.load_app_icon().unwrap(), None);
    Unreadable.save_app_icon(b"x").unwrap();
    Unreadable.delete_app_icon().unwrap();
    Unreadable.delete_workspace(&name).unwrap();
}

#[test]
fn a_repo_that_cannot_read_says_so_with_the_cause() {
    let err = load_global(&Unreadable).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingsUnreadable);
    let message = err.message();
    assert!(message.contains("the global settings"));
    assert!(message.contains("/data/global.json is not valid JSON"));
    // The bare cause is what other reports (the workspace record) wrap in their own words.
    let reason = err.reason();
    assert!(!reason.contains("Puddle cannot read"));

    let name = WorkspaceId::new("box").unwrap();
    let err = load_workspace(&Unreadable, &name).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SettingsUnreadable);
    let message = err.message();
    assert!(message.contains("workspace box"));
    assert!(message.contains("permission denied"));
}

fn warnings(logs: &puddle_test_kit::CapturedLines) -> Vec<String> {
    logs.lines()
        .into_iter()
        .filter(|l| l.starts_with("WARN"))
        .collect()
}

#[test]
fn fields_this_puddle_does_not_know_are_logged_once_and_a_clean_document_logs_nothing() {
    let repo = crate::settings::MemorySettings::default();
    let name = WorkspaceId::new("box").unwrap();

    let logs = puddle_test_kit::capture_lines();
    assert_eq!(
        load_global(&repo).unwrap().unknown_fields,
        Vec::<String>::new()
    );
    assert_eq!(
        load_workspace(&repo, &name).unwrap().unknown_fields,
        Vec::<String>::new()
    );
    assert_eq!(warnings(&logs), Vec::<String>::new());
    drop(logs);

    repo.save_global(json!({"schema_version": GLOBAL_SCHEMA_VERSION, "from_the_future": 1}))
        .unwrap();
    repo.save_workspace(
        &name,
        json!({"schema_version": WORKSPACE_SCHEMA_VERSION, "from_the_future": 1}),
    )
    .unwrap();
    let logs = puddle_test_kit::capture_lines();
    assert_eq!(
        load_global(&repo).unwrap().unknown_fields,
        ["from_the_future"]
    );
    let global = warnings(&logs);
    assert_eq!(global.len(), 1, "{global:?}");
    assert!(
        global[0].contains("global settings have fields this Puddle doesn't know")
            && global[0].contains("from_the_future"),
        "{global:?}"
    );
    assert_eq!(
        load_workspace(&repo, &name).unwrap().unknown_fields,
        ["from_the_future"]
    );
    let both = warnings(&logs);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(
        both[1].contains("workspace settings have fields this Puddle doesn't know")
            && both[1].contains("from_the_future"),
        "{both:?}"
    );
}

#[test]
fn the_log_level_of_the_running_program_follows_the_settings() {
    use puddle_log::{ScopedFilter, current_level, init_logging};
    use puddle_settings::LogLevelChoice;
    use tracing::level_filters::LevelFilter;

    // Not pinned by the environment, so the setting may change it.
    init_logging(ScopedFilter::at(LevelFilter::INFO), false, false);
    assert_eq!(current_level(), "info");
    for choice in [
        LogLevelChoice::Debug,
        LogLevelChoice::Trace,
        LogLevelChoice::Error,
        LogLevelChoice::Warn,
        LogLevelChoice::Info,
    ] {
        let mut settings = GlobalSettings::default();
        settings.ui.log_level = Some(choice);
        apply_log_level(&settings);
        assert_eq!(current_level(), choice.as_str());
    }
}
