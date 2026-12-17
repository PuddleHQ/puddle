// SPDX-License-Identifier: AGPL-3.0-or-later
//! The dev override can't reach a shipped build: no crate enables it, and a release build with it
//! doesn't compile.
#![expect(
    clippy::unwrap_used,
    reason = "the root helper runs outside #[test] but only in tests"
)]

use std::path::Path;

const FEATURE: &str = "dev-override";

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
}

#[test]
fn no_crate_enables_the_dev_override() {
    let crates = workspace_root().join("crates");
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut checked = 0;
    for entry in std::fs::read_dir(&crates).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        checked += 1;
        let text = std::fs::read_to_string(&manifest).unwrap();
        if manifest == own {
            let default = text.lines().find(|l| l.trim_start().starts_with("default"));
            assert!(
                default.is_none_or(|l| !l.contains(FEATURE)),
                "puddle-runtime's default features include {FEATURE}"
            );
        } else {
            assert!(
                !text.contains(FEATURE),
                "{} mentions {FEATURE}; only developers turn it on, by hand",
                manifest.display()
            );
        }
    }
    assert!(
        checked >= 2,
        "found only {checked} manifests under {}",
        crates.display()
    );
    let root = std::fs::read_to_string(workspace_root().join("Cargo.toml")).unwrap();
    assert!(!root.contains(FEATURE));
}

#[test]
fn a_release_build_with_the_dev_override_does_not_compile() {
    // Only the guard file, not the crate: it has no dependencies, so this takes a second where a
    // `cargo check --release` of the crate compiled its whole dependency tree cold (over 120 s on a
    // Windows runner, T-3645).
    let guard = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/release_guard.rs");
    let out_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dev-override-release");
    std::fs::create_dir_all(&out_dir).unwrap();
    let rustc = |release: bool| {
        std::process::Command::new("rustc")
            .current_dir(workspace_root())
            .args(["--edition", "2024", "--crate-type", "lib", "--crate-name", "guard"])
            .args(["--emit", "metadata", "--cfg", "feature=\"dev-override\""])
            .args(["-C", if release { "debug-assertions=off" } else { "debug-assertions=on" }])
            .arg("--out-dir")
            .arg(&out_dir)
            .arg(&guard)
            // Coverage instrumentation flags from the outer run are not for this file.
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap()
    };
    let release = rustc(true);
    let stderr = String::from_utf8_lossy(&release.stderr);
    assert!(
        !release.status.success(),
        "release build with {FEATURE} compiled:\n{stderr}"
    );
    assert!(stderr.contains("development builds only"), "{stderr}");
    // The same file builds in a debug build, so the failure above is the guard and not a bad command.
    let debug = rustc(false);
    assert!(
        debug.status.success(),
        "debug build with {FEATURE} failed:\n{}",
        String::from_utf8_lossy(&debug.stderr)
    );
}
