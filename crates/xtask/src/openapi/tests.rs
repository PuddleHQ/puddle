// SPDX-License-Identifier: AGPL-3.0-or-later
use std::cell::Cell;

use super::*;

struct Fake {
    node: bool,
    calls: Cell<u32>,
}

impl TypeGenerator for Fake {
    fn available(&self) -> bool {
        self.node
    }

    fn generate(&self, spec: &str) -> Result<String> {
        self.calls.set(self.calls.get() + 1);
        Ok(format!("export type Spec = {};\n", spec.len()))
    }
}

fn fake(node: bool) -> Fake {
    Fake {
        node,
        calls: Cell::new(0),
    }
}

fn types_in(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("ui/src/lib/api").join(TYPES_FILE)
}

#[test]
fn write_then_check_passes_and_drift_fails() {
    let dir = tempfile::tempdir().unwrap();
    let types_path = types_in(&dir);
    let g = fake(true);
    let r = openapi(dir.path(), "{}\n", false, Types::Required, &g, &types_path).unwrap();
    assert_eq!(r.line(), "openapi.json written; schema.d.ts written");
    let types = std::fs::read_to_string(&types_path).unwrap();
    assert!(types.starts_with("// SPDX-License-Identifier: AGPL-3.0-or-later\n"));
    let r = openapi(dir.path(), "{}\n", true, Types::Required, &g, &types_path).unwrap();
    assert_eq!(r.line(), "openapi.json is current; schema.d.ts is current");
    assert_eq!(g.calls.get(), 2);

    let err = openapi(dir.path(), "{ }\n", true, Types::Required, &g, &types_path).unwrap_err();
    assert!(
        matches!(err, XtaskError::Stale(ref p) if p.ends_with(SPEC_FILE)),
        "{err}"
    );
    assert!(err.to_string().contains("cargo xtask openapi"), "{err}");

    std::fs::write(&types_path, "edited by hand").unwrap();
    let err = openapi(dir.path(), "{}\n", true, Types::Required, &g, &types_path).unwrap_err();
    assert!(
        matches!(err, XtaskError::Stale(ref p) if p == &types_path),
        "{err}"
    );
}

/// The types have one committed copy, so two pull requests that add a route conflict in one
/// generated file and not in two.
#[test]
fn the_types_are_written_to_one_file_only() {
    let dir = tempfile::tempdir().unwrap();
    let types_path = types_in(&dir);
    openapi(
        dir.path(),
        "{}\n",
        false,
        Types::Required,
        &fake(true),
        &types_path,
    )
    .unwrap();
    assert!(types_path.is_file());
    assert!(!dir.path().join(TYPES_FILE).exists());
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["openapi.json", "ui"]);
}

#[test]
fn missing_node_skips_locally_and_fails_when_required() {
    let dir = tempfile::tempdir().unwrap();
    let types_path = types_in(&dir);
    std::fs::write(dir.path().join(SPEC_FILE), "{}\n").unwrap();
    let r = openapi(
        dir.path(),
        "{}\n",
        true,
        Types::IfNodePresent,
        &fake(false),
        &types_path,
    )
    .unwrap();
    assert!(r.types.starts_with("not checked"), "{}", r.line());
    let err = openapi(
        dir.path(),
        "{}\n",
        true,
        Types::Required,
        &fake(false),
        &types_path,
    )
    .unwrap_err();
    assert!(err.to_string().contains("Node is needed"), "{err}");
    // A stale spec is reported even without Node.
    let err = openapi(
        dir.path(),
        "[]\n",
        true,
        Types::IfNodePresent,
        &fake(false),
        &types_path,
    );
    assert!(matches!(err, Err(XtaskError::Stale(_))));
}

#[test]
fn generator_failures_surface() {
    let g = NodeGenerator {
        // flake-ok: a path that must not exist; on Windows it is rooted on the current drive and still does not exist
        dir: PathBuf::from("/nonexistent/puddle-openapi"),
        work: std::path::absolute("xtask-openapi-test").unwrap(),
    };
    // With or without Node here, a contract folder that does not exist fails the run.
    assert!(g.generate("{}").is_err());
}

#[cfg(unix)]
#[test]
fn the_generator_installs_the_pin_then_runs_the_cli_on_a_copy_of_the_spec() {
    let dir = tempfile::tempdir().unwrap();
    let (npm, node) = (dir.path().join("npm"), dir.path().join("node"));
    let log = dir.path().join("log");
    puddle_test_kit::write_executable(
        &npm,
        &format!("#!/bin/sh\necho \"npm $*\" >> '{}'\n", log.display()),
    );
    // `node <cli> <input> -o <output>`: the output is the input's length as a type.
    puddle_test_kit::write_executable(
        &node,
        &format!(
            "#!/bin/sh\necho \"node $*\" >> '{}'\nprintf 'export type N = %s;\\n' \"$(wc -c < \"$2\")\" > \"$4\"\n",
            log.display()
        ),
    );
    let g = NodeGenerator {
        dir: dir.path().join("contract"),
        work: dir.path().join("work/nested"),
    };
    let types = g
        .generate_with(npm.to_str().unwrap(), node.to_str().unwrap(), "{\"a\":1}")
        .unwrap();
    assert_eq!(types.trim(), "export type N = 7;");
    assert_eq!(
        std::fs::read_to_string(g.work.join(SPEC_FILE)).unwrap(),
        "{\"a\":1}"
    );
    let log = std::fs::read_to_string(log).unwrap();
    assert!(
        log.contains("npm ci --no-audit --no-fund --ignore-scripts --prefix"),
        "{log}"
    );
    assert!(
        log.contains("node_modules/openapi-typescript/bin/cli.js"),
        "{log}"
    );
    assert!(
        log.contains(&format!("-o {}", g.work.join(TYPES_FILE).display())),
        "{log}"
    );
}

#[cfg(unix)]
#[test]
fn a_generator_scratch_folder_that_cannot_be_made_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let npm = dir.path().join("npm");
    puddle_test_kit::write_executable(&npm, "#!/bin/sh\nexit 0\n");
    let blocker = dir.path().join("file");
    std::fs::write(&blocker, "").unwrap();
    let g = NodeGenerator {
        dir: dir.path().to_owned(),
        work: blocker.join("work"),
    };
    let err = g
        .generate_with(npm.to_str().unwrap(), "unused-node", "{}")
        .unwrap_err();
    assert!(err.to_string().contains("create"), "{err}");
}

#[test]
fn a_types_folder_that_cannot_be_made_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("file");
    std::fs::write(&blocker, "").unwrap();
    let err = openapi(
        dir.path(),
        "{}",
        false,
        Types::Required,
        &fake(true),
        &blocker.join("lib/schema.d.ts"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("create"), "{err}");
}

#[test]
fn the_real_generator_is_available_when_node_and_npm_both_answer() {
    let answers = |program: &str| {
        Command::new(program)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    };
    let g = NodeGenerator {
        dir: PathBuf::new(),
        work: PathBuf::new(),
    };
    assert_eq!(g.available(), answers("node") && answers(npm()));
}

#[test]
fn a_types_path_with_no_folder_goes_straight_to_the_write() {
    let dir = tempfile::tempdir().unwrap();
    // `Path::new("")` has no parent to create and cannot be written, so the run fails at the write.
    let err = openapi(
        dir.path(),
        "{}",
        false,
        Types::Required,
        &fake(true),
        Path::new(""),
    )
    .unwrap_err();
    assert!(err.to_string().contains("write"), "{err}");
}
