// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Read;

fn head(path: &Path, limit: u64) -> String {
    let mut text = String::new();
    let f = std::fs::File::open(path).unwrap();
    f.take(limit).read_to_string(&mut text).unwrap();
    text
}

const TOP: &str = "code-server-9.9.9-linux-amd64";

/// A tarball with `files` (path below the top folder, content, mode) and `links`.
fn tarball(dir: &Path, files: &[(&str, &str, u32)], links: &[&str]) -> PathBuf {
    let path = dir.join("code-server-9.9.9-linux-amd64.tar.gz");
    let gz = GzEncoder::new(std::fs::File::create(&path).unwrap(), Compression::fast());
    let mut b = tar::Builder::new(gz);
    for (name, content, mode) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(content.len() as u64);
        h.set_mode(*mode);
        h.set_cksum();
        b.append_data(&mut h, format!("{TOP}/{name}"), content.as_bytes())
            .unwrap();
    }
    for link in links {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(EntryType::Symlink);
        h.set_size(0);
        h.set_cksum();
        b.append_link(&mut h, format!("{TOP}/{link}"), "../x/y.js")
            .unwrap();
    }
    b.into_inner().unwrap().finish().unwrap();
    path
}

fn release(version: &str) -> Vec<(&'static str, String, u32)> {
    vec![
        ("bin/code-server", "#!/bin/sh\n".into(), 0o755),
        ("lib/node", "node".into(), 0o755),
        (
            "package.json",
            format!("{{\"version\":\"{version}\"}}"),
            0o644,
        ),
        ("LICENSE", "MIT".into(), 0o644),
        ("ThirdPartyNotices.txt", "notices".into(), 0o644),
        (SERVER, "a;dispose(){stop()}\n".into(), 0o644),
    ]
}

const SERVER: &str = "lib/vscode/out/server-main.js";

/// A patch list with one change to the fixture's server file.
fn patch() -> Patch {
    parse_patch(&format!(
        "# test\nfile {SERVER}\nfind dispose(){{stop()\nreplace dispose(){{q.clear();stop()\n"
    ))
    .unwrap()
}

fn make(dir: &Path, version: &str, links: &[&str]) -> (DirReleases, Pin) {
    let files = release(version);
    let refs: Vec<(&str, &str, u32)> = files.iter().map(|(n, c, m)| (*n, c.as_str(), *m)).collect();
    let path = tarball(dir, &refs, links);
    let sha = sha256_file(&path).unwrap();
    (
        DirReleases(dir.to_path_buf()),
        Pin {
            version: "9.9.9".into(),
            asset: path.file_name().unwrap().to_string_lossy().into_owned(),
            sha256: sha,
        },
    )
}

#[test]
fn the_pin_list_in_the_repository_parses() {
    let text = std::fs::read_to_string(crate::workspace_root().join(PIN_FILE)).unwrap();
    let pins = parse_pins(&text).unwrap();
    let first = select(&pins, None).unwrap();
    assert!(first.asset.contains(&first.version) && first.asset.ends_with("linux-amd64.tar.gz"));
    assert_eq!(select(&pins, Some(&first.version)).unwrap(), first);
}

#[test]
fn pin_lines_are_checked() {
    let sha = "a".repeat(64);
    for (text, needle) in [
        ("", "no version is pinned"),
        ("# only a comment\n", "no version is pinned"),
        ("4.1.0 asset", "expected"),
        ("4.1.0 asset sum", "not a SHA-256"),
        (&format!("4.x asset {sha}"), "not a dotted number"),
        (&format!("4.1.0 a/b {sha}"), "not a path"),
        (&format!("4.1.0 a {sha} extra"), "expected"),
        (&format!("4.1.0 a {sha}\n4.1.0 b {sha}"), "listed twice"),
    ] {
        let err = parse_pins(text).unwrap_err().to_string();
        assert!(err.contains(needle), "{text:?}: {err}");
    }
    let pins = parse_pins(&format!(
        "# c\n4.2.0 a {sha}\n4.1.0 b {}\n",
        sha.to_uppercase()
    ))
    .unwrap();
    assert_eq!(select(&pins, None).unwrap().version, "4.2.0");
    assert_eq!(select(&pins, Some("4.1.0")).unwrap().sha256, sha);
    let err = select(&pins, Some("3.0.0")).unwrap_err().to_string();
    assert!(
        err.contains("not pinned") && err.contains("4.2.0, 4.1.0"),
        "{err}"
    );
}

/// The archive in `out`, unpacked into `to` as plain tar entries; their names, sorted.
fn unpack_archive(out: &Path, to: &Path) -> Vec<String> {
    let file = std::fs::File::open(out.join(ARCHIVE)).unwrap();
    let mut archive = tar::Archive::new(zstd::stream::read::Decoder::new(file).unwrap());
    std::fs::create_dir_all(to).unwrap();
    let mut names = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        names.push(entry.path().unwrap().to_string_lossy().into_owned());
        entry.unpack_in(to).unwrap();
    }
    names
}

#[test]
fn builds_one_archive_of_the_patched_folder_with_its_notices_and_leaves_command_shims_out() {
    let dir = tempfile::tempdir().unwrap();
    let (source, pin) = make(dir.path(), "9.9.9", &["node_modules/.bin/semver"]);
    let out = dir.path().join("bundle");
    let licences = dir.path().join("licenses");
    let manifest = assemble(&source, &pin, &patch(), &out, Some(&licences)).unwrap();
    assert_eq!(manifest.files, 6);
    assert_eq!(manifest.patch, patch().sha256);
    assert_eq!(manifest.skipped_links, 1);
    let mut listed: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    listed.sort();
    assert_eq!(listed, ["code-server.json", ARCHIVE]);
    assert!(!dir.path().join("bundle.partial").exists());
    let tree = dir.path().join("unpacked");
    let names = unpack_archive(&out, &tree);
    let files = [
        "LICENSE",
        "PUDDLE-NOTICE.txt",
        "ThirdPartyNotices.txt",
        "bin/code-server",
        "lib/node",
        "lib/vscode/out/server-main.js",
        "package.json",
    ];
    let mut regular: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| tree.join(n).is_file())
        .collect();
    regular.sort_unstable();
    assert_eq!(regular, files);
    assert_eq!(
        manifest.archive,
        Archive {
            file: ARCHIVE.to_owned(),
            sha256: sha256_file(&out.join(ARCHIVE)).unwrap(),
            files: files.len(),
            bytes: files
                .iter()
                .map(|f| std::fs::metadata(tree.join(f)).unwrap().len())
                .sum(),
        }
    );
    // Patched before it was packed.
    assert_eq!(
        std::fs::read_to_string(tree.join(SERVER)).unwrap(),
        "a;dispose(){q.clear();stop()}\n"
    );
    let note = std::fs::read_to_string(tree.join("PUDDLE-NOTICE.txt")).unwrap();
    assert!(
        note.contains(&pin.sha256)
            && note.contains("MIT licence")
            && note.contains(&patch().sha256)
            && note.contains(SERVER),
        "{note}"
    );
    let json = std::fs::read_to_string(out.join("code-server.json")).unwrap();
    assert!(json.contains("\"version\": \"9.9.9\"") && json.contains(&pin.sha256));
    assert!(json.contains(&manifest.archive.sha256), "{json}");
    assert!(
        json.contains(&format!("\"patch\": \"{}\"", patch().sha256)),
        "{json}"
    );
    assert_eq!(head(&licences.join("code-server/LICENSE"), 10), "MIT");
    assert_eq!(
        head(&licences.join("code-server/ThirdPartyNotices.txt"), 20),
        "notices"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &str| {
            std::fs::metadata(tree.join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("lib/node"), 0o755);
        assert_eq!(mode("LICENSE"), 0o644);
    }
}

#[test]
fn the_same_release_packs_to_the_same_archive() {
    let dir = tempfile::tempdir().unwrap();
    let (source, pin) = make(dir.path(), "9.9.9", &[]);
    let first = assemble(&source, &pin, &patch(), &dir.path().join("a"), None).unwrap();
    let second = assemble(&source, &pin, &patch(), &dir.path().join("b"), None).unwrap();
    assert_eq!(first.archive.sha256, second.archive.sha256);
}

#[test]
fn a_changed_download_is_refused_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (source, mut pin) = make(dir.path(), "9.9.9", &[]);
    pin.sha256 = "0".repeat(64);
    let out = dir.path().join("bundle");
    let err = assemble(&source, &pin, &patch(), &out, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("checksum mismatch") && err.contains(PIN_FILE),
        "{err}"
    );
    assert!(!out.exists() && !dir.path().join("bundle.partial").exists());
}

#[test]
fn a_release_of_another_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (source, pin) = make(dir.path(), "9.9.8", &[]);
    let err = assemble(&source, &pin, &patch(), &dir.path().join("b"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("9.9.8") && err.contains("9.9.9"), "{err}");
}

#[test]
fn a_missing_file_a_full_output_and_a_stray_link_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = tarball(
        dir.path(),
        &[("package.json", "{\"version\":\"9.9.9\"}", 0o644)],
        &[],
    );
    let pin = Pin {
        version: "9.9.9".into(),
        asset: path.file_name().unwrap().to_string_lossy().into_owned(),
        sha256: sha256_file(&path).unwrap(),
    };
    let source = DirReleases(dir.path().to_path_buf());
    let err = assemble(&source, &pin, &patch(), &dir.path().join("b"), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("has no bin/code-server"), "{err}");

    let full = dir.path().join("full");
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("x"), "x").unwrap();
    assert!(matches!(
        assemble(&source, &pin, &patch(), &full, None),
        Err(XtaskError::OutputExists(_))
    ));

    let stray = tarball(dir.path(), &[], &["lib/evil-link"]);
    let err = unpack(&stray, &dir.path().join("u"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("lib/evil-link") && err.contains("Symlink"),
        "{err}"
    );
}

#[test]
fn names_that_differ_only_in_case_fail_the_unpack() {
    let dir = tempfile::tempdir().unwrap();
    let path = tarball(
        dir.path(),
        &[("a/Readme", "1", 0o644), ("a/README", "2", 0o644)],
        &[],
    );
    let err = unpack(&path, &dir.path().join("u"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("differ only in case"), "{err}");
    // The same name twice (a later entry replaces an earlier one) is not a collision.
    let path = tarball(dir.path(), &[("a/x", "1", 0o644), ("a/x", "2", 0o644)], &[]);
    assert_eq!(unpack(&path, &dir.path().join("v")).unwrap().files, 2);
}

#[test]
fn a_path_that_leaves_the_folder_is_refused() {
    assert!(relative(Path::new("top/../../x")).is_err());
    assert!(relative(Path::new("/etc/passwd")).is_err());
    assert_eq!(relative(Path::new("top")).unwrap(), None);
    assert_eq!(
        relative(Path::new("top/a/b")).unwrap().as_deref(),
        Some("a/b")
    );
}

#[test]
fn the_patch_list_in_the_repository_parses() {
    let text = std::fs::read_to_string(crate::workspace_root().join(PATCH_FILE)).unwrap();
    let patch = parse_patch(&text).unwrap();
    assert_ne!(patch.changes.len(), 0);
    assert_eq!(
        patch.sha256,
        puddle_types::hex_lower(&Sha256::digest(text.as_bytes()))
    );
    for change in &patch.changes {
        let fixture = format!("a;{};b", change.find);
        assert_eq!(
            apply_change(&fixture, change).unwrap(),
            format!("a;{};b", change.replace)
        );
    }
}

#[test]
fn patch_lines_are_checked() {
    for (text, needle) in [
        ("", "no change"),
        ("# only a comment\n\n", "no change"),
        ("find x\nreplace y\n", "line 1: a find line with no file"),
        (
            "file a\nreplace y\n",
            "line 2: a replace line with no file and find",
        ),
        ("file a\nfind x\nfind z\n", "line 3: a find line"),
        ("file a\nfile b\n", "line 2: a file line before"),
        ("file a\nfind x\n", "ends inside a change"),
        (
            "file a\nsubstitute x\n",
            "line 2: not a file, find, replace",
        ),
        (" file a\n", "line 1: not a file"),
    ] {
        let err = parse_patch(text).unwrap_err().to_string();
        assert!(err.contains(needle), "{text:?}: {err}");
    }
    let two = parse_patch("file a\nfind x\nreplace y\n\n# c\nfile b\nfind z\nreplace \n").unwrap();
    assert_eq!(
        two.changes,
        vec![
            Change {
                file: "a".into(),
                find: "x".into(),
                replace: "y".into()
            },
            Change {
                file: "b".into(),
                find: "z".into(),
                replace: String::new()
            },
        ]
    );
    assert_ne!(
        two.sha256,
        parse_patch("file a\nfind x\nreplace y\n").unwrap().sha256
    );
}

#[test]
fn a_change_applies_only_to_a_text_found_exactly_once() {
    let change = &patch().changes[0];
    assert_eq!(
        apply_change("x\ndispose(){stop()}\ny", change).unwrap(),
        "x\ndispose(){q.clear();stop()}\ny"
    );
    for (text, count) in [
        ("dispose(){halt()}", 0),
        ("dispose(){stop()}\ndispose(){stop()}", 2),
        ("dispose(){stop()dispose(){stop()dispose(){stop()", 3),
        // A patched file no longer holds the text: patching twice is refused.
        ("dispose(){q.clear();stop()}", 0),
    ] {
        let err = apply_change(text, change).unwrap_err().to_string();
        assert!(
            err.contains(&format!("occurs {count} times, expected once"))
                && err.contains(SERVER)
                && err.contains(PATCH_FILE),
            "{text}: {err}"
        );
    }
}

#[test]
fn a_release_the_patch_does_not_fit_is_refused_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (source, pin) = make(dir.path(), "9.9.9", &[]);
    let out = dir.path().join("bundle");
    let other = parse_patch(&format!(
        "file {SERVER}\nfind dispose(){{halt()\nreplace x\n"
    ))
    .unwrap();
    let err = assemble(&source, &pin, &other, &out, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("occurs 0 times"), "{err}");
    let missing = parse_patch("file lib/none.js\nfind a\nreplace b\n").unwrap();
    let err = assemble(&source, &pin, &missing, &out, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("lib/none.js"), "{err}");
    assert!(!out.exists() && !dir.path().join("bundle.partial").exists());
}
