// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_host_with_no_windows_stores_has_no_corporate_roots() {
    let roots = SystemPlatform::new().corporate_roots().unwrap();
    assert!(roots.is_empty());
}

#[test]
fn an_overridden_or_unpinned_runtime_check_is_logged_as_a_warning() {
    let (logs, _guard) = puddle_test_kit::capture_logs_at(tracing::Level::TRACE);
    log_runtime_checks(
        &VersionStatus::Overridden {
            found: Some("0.0.1".into()),
        },
        &DigestStatus::Overridden {
            files: vec!["/runtime/msb".into()],
        },
    );
    let text = logs.text();
    assert!(
        text.contains("WARN") && text.contains("0.0.1") && text.contains("/runtime/msb"),
        "{text}"
    );
    let (logs, _guard) = puddle_test_kit::capture_logs_at(tracing::Level::TRACE);
    log_runtime_checks(&VersionStatus::Exact, &DigestStatus::Unpinned);
    let text = logs.text();
    assert!(
        text.contains("WARN") && text.contains("not checked"),
        "{text}"
    );
    let (logs, _guard) = puddle_test_kit::capture_logs_at(tracing::Level::TRACE);
    log_runtime_checks(&VersionStatus::Exact, &DigestStatus::Verified);
    assert_eq!(logs.text(), "", "a clean check logs nothing");
}

#[test]
fn a_plain_platform_accepts_no_runtime_version_override() {
    assert_eq!(SystemPlatform::new().dev_override(), DevOverride::none());
}
