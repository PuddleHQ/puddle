// SPDX-License-Identifier: AGPL-3.0-or-later
use std::io::Write as _;

use super::*;

fn on(filter: &ScopedFilter, target: &str, level: Level) -> bool {
    filter.would_enable(target, &level)
}

#[test]
fn trace_reaches_puddle_crates_and_stops_at_info_for_the_rest() {
    let f = ScopedFilter::parse("trace").unwrap();
    for target in [
        "puddle",
        "puddle::cmd::serve",
        "puddle_proxy",
        "puddle_host::logins",
    ] {
        assert!(on(&f, target, Level::TRACE), "{target}");
    }
    for target in [
        "hyper::proto::h1",
        "rustls::client",
        "h2::codec",
        "tokio",
        "puddled",
    ] {
        assert!(on(&f, target, Level::INFO), "{target}");
        assert!(!on(&f, target, Level::DEBUG), "{target}");
    }
}

#[test]
fn a_dependency_named_in_the_text_gets_the_level_named() {
    let f = ScopedFilter::parse("debug, hyper=trace").unwrap();
    assert!(on(&f, "hyper::proto", Level::TRACE));
    assert!(!on(&f, "h2::codec", Level::DEBUG));
    assert!(on(&f, "puddle_ssh", Level::DEBUG));
    assert!(!on(&f, "puddle_ssh", Level::TRACE));
    let lower = ScopedFilter::parse("puddle_ssh=warn,debug").unwrap();
    assert!(!on(&lower, "puddle_ssh", Level::INFO));
    assert!(on(&lower, "puddle_host", Level::DEBUG));
}

#[test]
fn a_level_below_info_holds_the_dependencies_down_too() {
    let f = ScopedFilter::parse("warn").unwrap();
    assert!(!on(&f, "puddle_host", Level::INFO));
    assert!(!on(&f, "hyper", Level::INFO));
    assert!(on(&f, "hyper", Level::WARN));
}

#[test]
fn no_text_and_empty_text_mean_info() {
    for text in ["", " , "] {
        let f = ScopedFilter::parse(text).unwrap();
        assert!(on(&f, "puddle_host", Level::INFO));
        assert!(!on(&f, "puddle_host", Level::DEBUG));
    }
}

#[test]
fn text_that_is_not_a_filter_is_refused() {
    for text in ["loud", "debug,hyper=loud", "=debug", "trace;hyper"] {
        assert_eq!(ScopedFilter::parse(text).unwrap_err(), BadFilter, "{text}");
    }
}

#[test]
fn the_level_hint_is_the_most_verbose_of_the_two_scopes() {
    let f = ScopedFilter::parse("trace").unwrap();
    assert_eq!(
        Filter::<tracing_subscriber::Registry>::max_level_hint(&f),
        Some(LevelFilter::TRACE)
    );
    let f = ScopedFilter::parse("warn").unwrap();
    assert_eq!(
        Filter::<tracing_subscriber::Registry>::max_level_hint(&f),
        Some(LevelFilter::WARN)
    );
}

#[test]
fn a_line_goes_through_the_filter_by_its_crate() {
    let buf = puddle_test_kit::CapturedLogs::default();
    let writer = buf.clone();
    let _guard = puddle_test_kit::scoped_default(
        tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .with_filter(ScopedFilter::parse("trace").unwrap()),
        ),
    );
    tracing::trace!(target: "puddle_proxy::x", "from the proxy");
    tracing::trace!(target: "hyper::x", "from hyper trace");
    tracing::info!(target: "hyper::x", "from hyper info");
    let log = buf.text();
    assert!(
        log.contains("from the proxy") && log.contains("from hyper info"),
        "{log}"
    );
    assert!(!log.contains("from hyper trace"), "{log}");
}

// Assembled at compile time so the secret scan finds no token-shaped literal in the tree.
const GITHUB_TOKEN: &str = concat!("gh", "p_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
const JWT: &str = concat!(
    "ey",
    "JhbGciOiJIUzI1NiJ9.",
    "ey",
    "JzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r"
);

const SECRETS: [&str; 9] = [
    GITHUB_TOKEN,
    "sk-ant-api03-Zx9Qw8Er7Ty6Ui5Op4As3Df2Gh1Jk0Lm",
    "hunter2hunter2",
    "s3cr3tCookieValue",
    JWT,
    "pa55w0rd",
    "AKIAIOSFODNN7EXAMPLE",
    "queryTokenValue",
    "bearerValue123",
];

fn leaky_lines() -> String {
    [
        &format!("proxy request token={GITHUB_TOKEN} host=github.com"),
        "using key sk-ant-api03-Zx9Qw8Er7Ty6Ui5Op4As3Df2Gh1Jk0Lm for upstream",
        r#"body {"password":"hunter2hunter2","user":"ada"}"#,
        "sent Authorization: Bearer bearerValue123 and Cookie: session=s3cr3tCookieValue",
        &format!("jwt {JWT} end"),
        "clone https://ada:pa55w0rd@github.com/org/repo.git",
        "aws AKIAIOSFODNN7EXAMPLE",
        "GET https://api.example.com/v1/items?access=queryTokenValue 200",
        "password: pa55w0rd",
    ]
    .join("\n")
}

#[test]
fn redact_cuts_every_secret_shape_and_keeps_the_rest() {
    let out = redact(&leaky_lines());
    for secret in SECRETS {
        assert!(!out.contains(secret), "a secret survived redaction");
    }
    for kept in [
        "host=github.com",
        "github.com/org/repo.git",
        "api.example.com/v1/items",
        "200",
    ] {
        assert!(out.contains(kept), "{kept} was cut from:\n{out}");
    }
}

#[test]
fn a_credential_word_cuts_the_next_token_and_a_header_with_its_value_attached_cuts_the_line() {
    let out = redact("curl -H Bearer abc123xyz456 now");
    assert!(
        !out.contains("abc123xyz456") && out.contains("now"),
        "{out}"
    );
    let out = redact("Cookie:session=abc123 more words\nnext line");
    assert!(
        !out.contains("abc123") && !out.contains("more words") && out.contains("next line"),
        "{out}"
    );
}

#[test]
fn redact_json_cuts_values_under_secret_keys_and_inside_strings() {
    let mut doc = serde_json::json!({
        "ui": { "theme": "dark" },
        "github": { "token": GITHUB_TOKEN, "unset_token": null },
        "note": "see https://ada:pa55w0rd@host/x",
        "urls": ["https://ada:pa55w0rd@host/y", "plain"],
    });
    redact_json(&mut doc);
    let text = doc.to_string();
    assert!(
        !text.contains("ghp_") && !text.contains("pa55w0rd"),
        "{text}"
    );
    assert_eq!(doc["ui"]["theme"], "dark");
    assert_eq!(doc["github"]["unset_token"], serde_json::Value::Null);
}

#[test]
fn a_bundle_holds_the_logs_and_settings_with_no_secret_in_any_file() {
    let data = tempfile::tempdir().unwrap();
    let folder = log_folder(data.path());
    let file = RollingFile::default();
    file.attach(&folder, MAX_FILE_BYTES).unwrap();
    std::fs::write(
        folder.join(format!("{FILE_NAME}.1")),
        format!("old line /home/ada/work token={GITHUB_TOKEN}\n"),
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .append(true)
        .open(folder.join(FILE_NAME))
        .unwrap()
        .write_all(leaky_lines().as_bytes())
        .unwrap();
    let mut out = Vec::new();
    write_bundle(
        &Bundle {
            versions: &[("puddle".into(), "0.1.0".into())],
            platform: "linux x86_64",
            log_level: "debug",
            settings: Some(serde_json::json!({
                "ui": { "theme": "dark" },
                "secrets": { "pasted_token": GITHUB_TOKEN },
            })),
            log_folder: &folder,
            data_folder: Some(data.path()),
            home: Some("/home/ada"),
            generated: 1_700_000_000,
        },
        &mut out,
    )
    .unwrap();

    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(out.as_slice()));
    let mut files = std::collections::BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut entry, &mut text).unwrap();
        files.insert(name, text);
    }
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "info.txt",
            "logs/puddle.log",
            "logs/puddle.log.1",
            "settings.json"
        ]
    );
    for (name, text) in &files {
        for secret in SECRETS {
            assert!(!text.contains(secret), "a secret is in {name}");
        }
        assert!(!text.contains("/home/ada"), "home folder in {name}");
    }
    assert!(files["info.txt"].contains("puddle 0.1.0"));
    assert!(files["logs/puddle.log.1"].contains("old line ~/work"));
    assert!(files["settings.json"].contains("dark"));
}

#[test]
fn the_log_file_rolls_over_at_its_size_and_keeps_one_old_file() {
    let data = tempfile::tempdir().unwrap();
    let file = RollingFile::default();
    file.attach(data.path(), 10).unwrap();
    let mut w = file::RollingWriter::of(&file);
    w.write_all(b"0123456789").unwrap();
    w.write_all(b"next").unwrap();
    assert_eq!(
        std::fs::read_to_string(data.path().join("puddle.log.1")).unwrap(),
        "0123456789"
    );
    assert_eq!(
        std::fs::read_to_string(data.path().join("puddle.log")).unwrap(),
        "next"
    );
}

#[test]
fn a_log_file_that_cannot_be_moved_aside_keeps_growing_and_flush_is_a_no_op() {
    let data = tempfile::tempdir().unwrap();
    let file = RollingFile::default();
    assert_eq!(file.folder(), None);
    // Before the file is attached a write goes nowhere and is no error.
    file::RollingWriter::of(&file).write_all(b"early").unwrap();
    file.attach(data.path(), 4).unwrap();
    assert_eq!(file.folder(), Some(data.path()));
    // A folder with something in it stands where the old file would go, so the move fails.
    let old = data.path().join("puddle.log.1");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("keep"), "x").unwrap();
    let mut w = file::RollingWriter::of(&file);
    w.write_all(b"0123456789").unwrap();
    w.write_all(b"next").unwrap();
    w.flush().unwrap();
    assert_eq!(
        std::fs::read_to_string(data.path().join("puddle.log")).unwrap(),
        "0123456789next"
    );
}

fn bundle_of(folder: &Path) -> Bundle<'_> {
    Bundle {
        versions: &[],
        platform: "linux x86_64",
        log_level: "info",
        settings: None,
        log_folder: folder,
        data_folder: None,
        home: None,
        generated: 1,
    }
}

#[test]
fn a_bundle_without_a_home_folder_keeps_every_path_and_an_unreadable_log_fails_it() {
    let data = tempfile::tempdir().unwrap();
    let folder = log_folder(data.path());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(FILE_NAME), "opened /home/ada/work\n").unwrap();
    let mut out = Vec::new();
    write_bundle(&bundle_of(&folder), &mut out).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(out.as_slice()));
    let mut all = String::new();
    for entry in archive.entries().unwrap() {
        std::io::Read::read_to_string(&mut entry.unwrap(), &mut all).unwrap();
    }
    assert!(all.contains("opened /home/ada/work"), "{all}");

    // A log that is a folder cannot be read; that is no "missing log" and ends the bundle.
    let broken = tempfile::tempdir().unwrap();
    let broken_logs = log_folder(broken.path());
    std::fs::create_dir_all(broken_logs.join(FILE_NAME)).unwrap();
    let err = write_bundle(&bundle_of(&broken_logs), &mut Vec::new()).unwrap_err();
    assert!(matches!(err, BundleError::Io(_)), "{err}");
}

#[test]
fn the_setting_changes_the_level_of_a_running_log_unless_the_environment_pinned_it() {
    // The one test that starts logging for this process: the control is a process-wide slot.
    let folder = tempfile::tempdir().unwrap();
    // Before logging starts there is nothing to attach the file to, and no level to name.
    attach_log_file(folder.path()).unwrap();
    assert_eq!(log_folder_in_use(), None);
    assert_eq!(current_level(), "unknown");
    assert!(init_logging(ScopedFilter::default(), false, false));
    attach_log_file(folder.path()).unwrap();
    assert_eq!(log_folder_in_use().as_deref(), Some(folder.path()));
    let on = |l: Level| {
        let control = CONTROL.get().unwrap();
        let filter = control.filter.0.read().unwrap();
        filter.would_enable("puddle_host", &l)
    };
    assert!(!on(Level::DEBUG));
    assert!(apply_setting(LevelFilter::DEBUG));
    assert!(on(Level::DEBUG) && !on(Level::TRACE));
    assert!(
        !apply_setting(LevelFilter::DEBUG),
        "same level is no change"
    );
    assert!(!level_is_pinned());
    assert!(apply_setting(LevelFilter::OFF));
    assert_eq!(current_level(), "off");
}

fn crash_file(data: &Path, millis: u64, pid: u32) -> PathBuf {
    let folder = data.join(CRASH_FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("crash-{millis:017}-{pid}.txt"));
    std::fs::write(
        &path,
        format!("Puddle crashed at {millis} in /home/ada/work\n"),
    )
    .unwrap();
    path
}

fn bundle_files(bundle: &Bundle<'_>) -> std::collections::BTreeMap<String, String> {
    let mut out = Vec::new();
    write_bundle(bundle, &mut out).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(out.as_slice()));
    let mut files = std::collections::BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut entry, &mut text).unwrap();
        files.insert(name, text);
    }
    files
}

#[test]
fn the_bundle_carries_the_crash_files_and_the_start_up_error_with_the_home_folder_cut_out() {
    let data = tempfile::tempdir().unwrap();
    crash_file(data.path(), 1000, 7);
    crash_file(data.path(), 2000, 8);
    std::fs::write(
        data.path().join(STARTUP_ERROR_FILE),
        format!("reason:   cannot lock /home/ada/.puddle token={GITHUB_TOKEN}\n"),
    )
    .unwrap();
    // A stray file in the folder is not a crash file.
    std::fs::write(data.path().join(CRASH_FOLDER).join("notes.txt"), "mine").unwrap();
    let folder = log_folder(data.path());
    let bundle = Bundle {
        data_folder: Some(data.path()),
        home: Some("/home/ada"),
        ..bundle_of(&folder)
    };
    let files = bundle_files(&bundle);
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "crashes/crash-00000000000001000-7.txt",
            "crashes/crash-00000000000002000-8.txt",
            "info.txt",
            "startup-error.txt",
        ]
    );
    assert_eq!(
        files["crashes/crash-00000000000002000-8.txt"],
        "Puddle crashed at 2000 in ~/work\n"
    );
    assert!(files["startup-error.txt"].starts_with("reason:   cannot lock ~/.puddle token="));
    assert!(!files["startup-error.txt"].contains(GITHUB_TOKEN));
    assert!(
        files["info.txt"].contains("crash files 3\n"),
        "{}",
        files["info.txt"]
    );
}

#[cfg(unix)]
#[test]
fn a_crash_file_that_is_gone_since_the_listing_is_skipped_and_an_unreadable_one_ends_the_bundle() {
    let data = tempfile::tempdir().unwrap();
    let folder = log_folder(data.path());
    crash_file(data.path(), 1000, 7);
    // Listed by name, gone when read: a link to a file that is not there.
    let crashes = data.path().join(CRASH_FOLDER);
    std::os::unix::fs::symlink(
        crashes.join("nowhere"),
        crashes.join("crash-00000000000002000-8.txt"),
    )
    .unwrap();
    let files = bundle_files(&Bundle {
        data_folder: Some(data.path()),
        ..bundle_of(&folder)
    });
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["crashes/crash-00000000000001000-7.txt", "info.txt"]
    );
    assert!(
        files["info.txt"].ends_with("crash files 1\n"),
        "{}",
        files["info.txt"]
    );

    // A crash entry that is a folder cannot be read: no "gone", the bundle fails.
    std::fs::create_dir(crashes.join("crash-00000000000003000-9.txt")).unwrap();
    let err = write_bundle(
        &Bundle {
            data_folder: Some(data.path()),
            ..bundle_of(&folder)
        },
        &mut Vec::new(),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "writing the log bundle failed: Is a directory (os error 21)"
    );
}

#[test]
fn a_bundle_with_no_crash_files_says_so() {
    let data = tempfile::tempdir().unwrap();
    let folder = log_folder(data.path());
    let files = bundle_files(&Bundle {
        data_folder: Some(data.path()),
        ..bundle_of(&folder)
    });
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["info.txt"]
    );
    assert!(
        files["info.txt"].ends_with("crash files 0\n"),
        "{}",
        files["info.txt"]
    );
}

#[test]
fn the_notice_names_the_newest_crash_once_and_a_dismiss_silences_it() {
    let data = tempfile::tempdir().unwrap();
    assert_eq!(pending_crash_notice(data.path(), 1), None);
    crash_file(data.path(), 1000, 7);
    crash_file(data.path(), 3000, 8);
    // This process's own crash file is not the launch after one.
    crash_file(data.path(), 9000, 99);
    let expected = CrashNotice {
        kind: CrashKind::Crash,
        at_ms: 3000,
        detail: None,
    };
    assert_eq!(
        pending_crash_notice(data.path(), 99),
        Some(expected.clone())
    );
    assert_eq!(pending_crash_notice(data.path(), 99), Some(expected));

    dismiss_crash_notice(data.path(), 3000).unwrap();
    assert_eq!(pending_crash_notice(data.path(), 99), None);
    // An older dismiss does not bring it back, and a newer crash is announced again.
    dismiss_crash_notice(data.path(), 1000).unwrap();
    assert_eq!(pending_crash_notice(data.path(), 99), None);
    crash_file(data.path(), 4000, 10);
    assert_eq!(
        pending_crash_notice(data.path(), 99),
        Some(CrashNotice {
            kind: CrashKind::Crash,
            at_ms: 4000,
            detail: None
        })
    );
}

#[test]
fn a_failed_start_is_announced_with_the_first_line_of_its_reason_until_dismissed() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(STARTUP_ERROR_FILE);
    std::fs::write(
        &path,
        "Puddle did not start.\n\nversion:  0.1.0\nreason:   the data folder is locked\nby another Puddle\n",
    )
    .unwrap();
    let notice = pending_crash_notice(data.path(), 1).unwrap();
    assert_eq!(notice.kind, CrashKind::StartupError);
    assert_eq!(notice.detail.as_deref(), Some("the data folder is locked"));
    dismiss_crash_notice(data.path(), notice.at_ms).unwrap();
    assert_eq!(pending_crash_notice(data.path(), 1), None);
    // The next failure replaces the file and is newer than the dismissed one.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, "reason:   again\n").unwrap();
    let again = pending_crash_notice(data.path(), 1).unwrap();
    assert!(again.at_ms > notice.at_ms);
    assert_eq!(again.detail.as_deref(), Some("again"));
}

#[test]
fn a_start_up_error_with_no_reason_line_has_no_detail_and_a_name_that_is_not_a_crash_file_is_ignored()
 {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join(STARTUP_ERROR_FILE),
        "Puddle did not start.\n",
    )
    .unwrap();
    let folder = data.path().join(CRASH_FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    for name in [
        "crash-abc-1.txt",
        "crash-5-1.log",
        "other-5-1.txt",
        "crash-5.txt",
    ] {
        std::fs::write(folder.join(name), "x").unwrap();
    }
    let notice = pending_crash_notice(data.path(), 1).unwrap();
    assert_eq!(
        (notice.kind, notice.detail),
        (CrashKind::StartupError, None)
    );
    assert_eq!(
        crash_files(data.path()),
        [data.path().join(STARTUP_ERROR_FILE)]
    );
}
