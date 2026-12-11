// SPDX-License-Identifier: AGPL-3.0-or-later
//! The bundled code-server as one archive (`cargo xtask code-server`): unpacked once into the
//! guest share at the first start after an install, or after an update that brings another one.
//!
//! The installer carries one archive instead of about 5900 files, because Windows Installer and
//! the virus scanner pay per file at every install and update. The archive's SHA-256 is in
//! `code-server.json`, whose text is the marker of a complete folder, so an unchanged archive is
//! never unpacked again and the archive is hashed only while it is unpacked.

use std::io::{self, Read};
use std::path::{Component, Path};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// What `code-server.json` says of the archive.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Archive {
    /// Its file name beside `code-server.json`.
    pub(super) file: String,
    /// Its SHA-256, lowercase hex.
    pub(super) sha256: String,
    /// Regular files it holds.
    pub(super) files: usize,
    /// Their total size in bytes.
    pub(super) bytes: u64,
}

impl Archive {
    /// The `archive` of a parsed `code-server.json`: `Ok(None)` for a release that is a plain
    /// folder (a development run's), an error for one that names an archive badly.
    pub(super) fn of(manifest: &serde_json::Value) -> io::Result<Option<Self>> {
        let Some(value) = manifest.get("archive") else {
            return Ok(None);
        };
        let archive: Self = serde_json::from_value(value.clone())
            .map_err(|e| io::Error::other(format!("code-server.json: archive: {e}")))?;
        let plain = !archive.file.is_empty()
            && Path::new(&archive.file).components().count() == 1
            && matches!(
                Path::new(&archive.file).components().next(),
                Some(Component::Normal(_))
            );
        if !plain {
            return Err(io::Error::other(format!(
                "code-server.json: archive {} is not a file name",
                archive.file
            )));
        }
        Ok(Some(archive))
    }
}

/// Room kept free on the drive beyond the unpacked size, so the unpack never fills it.
pub(super) const HEADROOM: u64 = 256 * 1024 * 1024;

/// Whether the drive holding `dir` has room for `archive` unpacked, given `free` bytes there.
pub(super) fn check_room(dir: &Path, archive: &Archive, free: u64) -> io::Result<()> {
    let needed = archive.bytes.saturating_add(HEADROOM);
    if free >= needed {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::StorageFull,
        format!(
            "not enough free disk space to prepare the editor: it needs {} MB, {} MB are free on the drive of {}",
            needed.div_ceil(1_000_000),
            free / 1_000_000,
            dir.display()
        ),
    ))
}

/// Reads through to `inner` and hashes every byte read.
struct Hashing<R> {
    inner: R,
    hasher: Sha256,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(buf.get(..n).unwrap_or_default());
        Ok(n)
    }
}

/// Unpacks `archive` (the file at `path`) into `to`, which must not exist. Only folders and
/// regular files below `to` are accepted; the file count and the SHA-256 must be the ones
/// `code-server.json` lists, else the archive is damaged and the error says so (the caller
/// removes `to`).
pub(super) fn unpack(path: &Path, archive: &Archive, to: &Path) -> io::Result<()> {
    let damaged = |why: String| {
        io::Error::other(format!(
            "the editor's archive {} is damaged: {why}",
            path.display()
        ))
    };
    std::fs::create_dir(to)?;
    let file = std::fs::File::open(path)?;
    let hashing = Hashing {
        inner: file,
        hasher: Sha256::new(),
    };
    let decoder = zstd::stream::read::Decoder::new(hashing).map_err(|e| damaged(e.to_string()))?;
    let mut tar = tar::Archive::new(decoder);
    let mut files = 0_usize;
    for entry in tar.entries().map_err(|e| damaged(e.to_string()))? {
        let mut entry = entry.map_err(|e| damaged(e.to_string()))?;
        let name = entry
            .path()
            .map_err(|e| damaged(e.to_string()))?
            .into_owned();
        if name.as_os_str().is_empty()
            || !name.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(damaged(format!("{} is outside the folder", name.display())));
        }
        let target = to.join(&name);
        match entry.header().entry_type() {
            tar::EntryType::Directory => std::fs::create_dir_all(&target)?,
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out = std::fs::File::create(&target)?;
                io::copy(&mut entry, &mut out)
                    .map_err(|e| damaged(format!("{}: {e}", name.display())))?;
                #[cfg(unix)]
                if entry.header().mode().is_ok_and(|m| m & 0o111 != 0) {
                    use std::os::unix::fs::PermissionsExt as _;
                    out.set_permissions(std::fs::Permissions::from_mode(0o755))?;
                }
                files += 1;
            }
            other => {
                return Err(damaged(format!("{} is a {other:?} entry", name.display())));
            }
        }
    }
    // The hash covers the whole file, including what follows the tar's end.
    let mut rest = tar.into_inner().finish();
    io::copy(&mut rest, &mut io::sink()).map_err(|e| damaged(e.to_string()))?;
    let sha256 = puddle_types::hex_lower(&rest.into_inner().hasher.finalize());
    if sha256 != archive.sha256 {
        return Err(damaged(format!(
            "SHA-256 {sha256}, code-server.json lists {}",
            archive.sha256
        )));
    }
    if files != archive.files {
        return Err(damaged(format!(
            "{files} files, code-server.json lists {}",
            archive.files
        )));
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
