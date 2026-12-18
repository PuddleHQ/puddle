// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

/// A zstd tar at `path` holding `files` (name, content, mode) and their folders, the way
/// `cargo xtask code-server` packs one; its [`Archive`] facts.
pub(crate) fn pack(path: &Path, files: &[(&str, &str, u32)]) -> Archive {
    let encoder =
        zstd::stream::write::Encoder::new(std::fs::File::create(path).unwrap(), 3).unwrap();
    let mut b = tar::Builder::new(encoder);
    let mut folders = std::collections::BTreeSet::new();
    for (name, _, _) in files {
        let mut parent = Path::new(name).parent();
        while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
            folders.insert(p.to_path_buf());
            parent = p.parent();
        }
    }
    for folder in &folders {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Directory);
        h.set_mode(0o755);
        h.set_size(0);
        h.set_cksum();
        b.append_data(&mut h, folder, io::empty()).unwrap();
    }
    for (name, content, mode) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(content.len() as u64);
        h.set_mode(*mode);
        h.set_cksum();
        b.append_data(&mut h, name, content.as_bytes()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap();
    let bytes = std::fs::read(path).unwrap();
    Archive {
        file: path.file_name().unwrap().to_string_lossy().into_owned(),
        sha256: puddle_types::hex_lower(&Sha256::digest(&bytes)),
        files: files.len(),
        bytes: files.iter().map(|(_, c, _)| c.len() as u64).sum(),
    }
}

const FILES: [(&str, &str, u32); 3] = [
    ("bin/code-server", "#!/bin/sh\n", 0o755),
    ("lib/vscode/out/server-main.js", "main", 0o644),
    ("package.json", "{}", 0o644),
];

/// Every regular file below `dir`, `/`-separated and sorted.
fn listing(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                pending.push(p);
            } else {
                let rel = p
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(rel);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn unpacks_exactly_the_files_of_the_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("code-server.tar.zst");
    let archive = pack(&path, &FILES);
    let to = tmp.path().join("out");
    unpack(&path, &archive, &to).unwrap();
    assert_eq!(
        listing(&to),
        [
            "bin/code-server",
            "lib/vscode/out/server-main.js",
            "package.json"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(to.join("bin/code-server")).unwrap(),
        "#!/bin/sh\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &str| std::fs::metadata(to.join(p)).unwrap().permissions().mode() & 0o111;
        assert_ne!(mode("bin/code-server"), 0);
        assert_eq!(mode("package.json"), 0);
    }
}

#[test]
fn a_damaged_archive_is_named_as_damaged() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.tar.zst");
    let archive = pack(&path, &FILES);
    let bytes = std::fs::read(&path).unwrap();

    // Cut short: the stream ends early.
    let cut = tmp.path().join("cut.tar.zst");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    let err = unpack(&cut, &archive, &tmp.path().join("cut"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("is damaged"), "{err}");

    // Whole, but not the archive code-server.json lists.
    let mut listed = archive.clone();
    listed.sha256 = "0".repeat(64);
    let err = unpack(&path, &listed, &tmp.path().join("sha"))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("is damaged") && err.contains(&archive.sha256),
        "{err}"
    );

    let mut listed = archive.clone();
    listed.files = 4;
    let err = unpack(&path, &listed, &tmp.path().join("count"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("3 files, code-server.json lists 4"), "{err}");

    // Not zstd at all.
    let junk = tmp.path().join("junk.tar.zst");
    std::fs::write(&junk, "not an archive").unwrap();
    let err = unpack(&junk, &archive, &tmp.path().join("junk"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("is damaged"), "{err}");
}

#[test]
fn a_link_in_the_archive_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.tar.zst");
    let encoder =
        zstd::stream::write::Encoder::new(std::fs::File::create(&path).unwrap(), 3).unwrap();
    let mut b = tar::Builder::new(encoder);
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    h.set_cksum();
    b.append_link(&mut h, "lib/escape", "/etc/passwd").unwrap();
    b.into_inner().unwrap().finish().unwrap();
    let archive = Archive {
        file: "a.tar.zst".into(),
        sha256: String::new(),
        files: 0,
        bytes: 0,
    };
    let err = unpack(&path, &archive, &tmp.path().join("out"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("lib/escape is a Symlink entry"), "{err}");
}

#[test]
fn an_entry_outside_the_folder_is_refused_and_nothing_is_written_there() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.tar.zst");
    let encoder =
        zstd::stream::write::Encoder::new(std::fs::File::create(&path).unwrap(), 3).unwrap();
    let mut b = tar::Builder::new(encoder);
    let mut h = tar::Header::new_gnu();
    h.as_old_mut().name[..8].copy_from_slice(b"../evil\0");
    h.set_size(1);
    h.set_mode(0o644);
    h.set_cksum();
    b.append(&h, &b"x"[..]).unwrap();
    b.into_inner().unwrap().finish().unwrap();
    let archive = Archive {
        file: "a.tar.zst".into(),
        sha256: String::new(),
        files: 1,
        bytes: 1,
    };
    let err = unpack(&path, &archive, &tmp.path().join("out"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("../evil is outside the folder"), "{err}");
    assert!(!tmp.path().join("evil").exists());
}

#[test]
fn room_is_the_unpacked_size_plus_the_headroom() {
    let archive = Archive {
        file: "a".into(),
        sha256: String::new(),
        files: 1,
        bytes: 718_000_000,
    };
    check_room(Path::new("share"), &archive, 718_000_000 + HEADROOM).unwrap();
    let err = check_room(Path::new("share"), &archive, 718_000_000).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::StorageFull);
    assert_eq!(
        err.to_string(),
        "not enough free disk space to prepare the editor: it needs 987 MB, 718 MB are free on the drive of share"
    );
}

#[test]
fn the_archive_entry_of_code_server_json_is_read_and_checked() {
    let plain = serde_json::json!({"version": "4.1.0"});
    assert_eq!(Archive::of(&plain).unwrap(), None);
    let packed = serde_json::json!({"version": "4.1.0", "archive": {
        "file": "code-server.tar.zst", "sha256": "ab", "files": 2, "bytes": 9}});
    assert_eq!(
        Archive::of(&packed).unwrap(),
        Some(Archive {
            file: "code-server.tar.zst".into(),
            sha256: "ab".into(),
            files: 2,
            bytes: 9
        })
    );
    for file in ["../x.tar.zst", "a/b.tar.zst", "", "/abs"] {
        let bad =
            serde_json::json!({"archive": {"file": file, "sha256": "", "files": 0, "bytes": 0}});
        let err = Archive::of(&bad).unwrap_err().to_string();
        assert!(err.contains("not a file name"), "{file}: {err}");
    }
    let err = Archive::of(&serde_json::json!({"archive": {"file": "a"}}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("code-server.json: archive"), "{err}");
}

/// What `listing` finds below `dir`, each file with its content.
fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    listing(dir)
        .into_iter()
        .map(|name| {
            let data = std::fs::read(dir.join(&name)).unwrap();
            (name, data)
        })
        .collect()
}

#[test]
fn every_writer_count_unpacks_the_same_files() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("many.tar.zst");
    // Many small files in nested folders, so several writers create folders and files at once;
    // one file is larger than the queued limit and is written by the reading thread.
    let big = "b".repeat(usize::try_from(QUEUED_FILE_MAX).unwrap() + 1);
    let names: Vec<(String, String)> = (0..300)
        .map(|i| {
            (
                format!("d{}/e{}/f{i}.js", i % 7, i % 3),
                format!("content {i}"),
            )
        })
        .chain([("lib/big.bin".to_owned(), big)])
        .collect();
    let files: Vec<(&str, &str, u32)> = names
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str(), 0o644))
        .collect();
    let archive = pack(&path, &files);
    assert_eq!(archive.files, 301);

    let mut expected = names
        .iter()
        .map(|(n, c)| (n.clone(), c.clone().into_bytes()))
        .collect::<Vec<_>>();
    expected.sort();
    for threads in [1, 2, 8] {
        let to = tmp.path().join(format!("out{threads}"));
        unpack_with(&path, &archive, &to, threads).unwrap();
        assert_eq!(contents(&to), expected, "{threads} writer threads");
    }
}

#[test]
fn a_file_that_cannot_be_written_fails_the_unpack_with_its_own_error() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("clash.tar.zst");
    // `a` is a file, so `a/b` has no folder to go into.
    let archive = pack(&path, &[("a", "x", 0o644), ("a/b", "y", 0o644)]);
    for threads in [1, 4] {
        let to = tmp.path().join(format!("out{threads}"));
        let err = unpack_with(&path, &archive, &to, threads).unwrap_err();
        assert!(
            !err.to_string().contains("is damaged"),
            "{threads} writer threads: {err}"
        );
    }
}
