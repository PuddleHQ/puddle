// SPDX-License-Identifier: AGPL-3.0-or-later
//! `cargo xtask code-server`: the bundled browser editor server, a pinned code-server release
//! packed into one archive that the host unpacks into the folder it mounts read-only into every
//! guest.
//!
//! The release is the upstream `linux-amd64` tarball (it carries its own `node`). It is fetched
//! from GitHub, checked against the SHA-256 in `ci/code-server.sha256` and unpacked into a
//! staging folder. The changes listed in `ci/code-server-patch.txt` are applied to it (the same
//! list `ci/patch-code-server.sh` applies for the VM tests), the patched folder is packed into
//! one archive, and the output is moved into place only when every check passed:
//!
//! ```text
//! <out>/code-server.tar.zst   the patched folder: bin/code-server, lib/node, out/, node_modules/,
//!                             LICENSE, ThirdPartyNotices.txt, PUDDLE-NOTICE.txt ...
//! <out>/code-server.json      version, asset, SHA-256, counts, patch, and the archive's
//!                             SHA-256, file count and unpacked size
//! ```
//!
//! One archive instead of about 5900 files keeps the Windows installer fast: Windows Installer
//! and the virus scanner pay per file, at every install and update.
//!
//! The tarball's only symbolic links are the command shims in `node_modules/.bin`, which nothing
//! at run time uses; they are left out so the folder unpacks the same on Windows, where a link
//! needs a privilege. Any other link, a path that leaves the folder, or two names that differ only
//! in case (they would overwrite each other on Windows) fails the build.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tar::EntryType;

use crate::checksums::sha256_file;

/// The archive's file name in the output folder; the host looks for the same name.
pub const ARCHIVE: &str = "code-server.tar.zst";

/// The zstd level: 10 packs the folder to about 198 MB in about 40 s on one core; 3 gives 225 MB,
/// 19 takes minutes. Unpacking is about as fast at every level.
const ARCHIVE_LEVEL: i32 = 10;
use crate::error::{Result, XtaskError};

/// The pin list, relative to the workspace root.
pub const PIN_FILE: &str = "ci/code-server.sha256";

/// Puddle's changes to the release, relative to the workspace root.
pub const PATCH_FILE: &str = "ci/code-server-patch.txt";

/// The repository the releases come from.
pub const REPOSITORY: &str = "coder/code-server";

/// The links a release is allowed to hold, and the only ones skipped: command shims.
const SHIM_DIR: &str = "node_modules/.bin/";

/// Files the unpacked folder must hold for the agent to start it.
const REQUIRED: [&str; 4] = ["bin/code-server", "lib/node", "package.json", "LICENSE"];

/// The notice files copied to a licences folder.
const NOTICE_FILES: [&str; 2] = ["LICENSE", "ThirdPartyNotices.txt"];

/// One line of the pin list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// The code-server version, `4.141.0`.
    pub version: String,
    /// The release asset's name.
    pub asset: String,
    /// The asset's SHA-256, lowercase hex.
    pub sha256: String,
}

/// Parses the pin list: `<version> <asset> <sha256>` per line, `#` lines and blanks ignored.
///
/// # Errors
///
/// [`XtaskError::Parse`] for a malformed line, a version listed twice, or an empty list.
pub fn parse_pins(text: &str) -> Result<Vec<Pin>> {
    let mut pins: Vec<Pin> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |why: &str| XtaskError::parse(PIN_FILE, format!("line {}: {why}", n + 1));
        let mut fields = line.split_whitespace();
        let (Some(version), Some(asset), Some(sha), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(bad("expected `<version> <asset> <sha256>`"));
        };
        let plain = version
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if !plain {
            return Err(bad("the version is not a dotted number"));
        }
        if asset.contains(['/', '\\']) {
            return Err(bad("the asset is a file name, not a path"));
        }
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad("not a SHA-256"));
        }
        if pins.iter().any(|p| p.version == version) {
            return Err(bad("version listed twice"));
        }
        pins.push(Pin {
            version: version.to_owned(),
            asset: asset.to_owned(),
            sha256: sha.to_ascii_lowercase(),
        });
    }
    if pins.is_empty() {
        return Err(XtaskError::parse(PIN_FILE, "no version is pinned"));
    }
    Ok(pins)
}

/// One change of the patch list: `find` must occur exactly once in `file`, and becomes `replace`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The file, relative to the release folder.
    pub file: String,
    /// The text to find.
    pub find: String,
    /// What it becomes.
    pub replace: String,
}

/// The parsed patch list and the SHA-256 of its text (recorded in `code-server.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// The changes, in list order.
    pub changes: Vec<Change>,
    /// The list's SHA-256, lowercase hex.
    pub sha256: String,
}

/// Parses the patch list: `file`, `find` and `replace` lines in that order per change, `#` lines
/// and blank lines ignored (the format `ci/patch-code-server.sh` reads).
///
/// # Errors
///
/// [`XtaskError::Parse`] for a line out of order, an unknown line or an empty list.
pub fn parse_patch(text: &str) -> Result<Patch> {
    let mut changes = Vec::new();
    let (mut file, mut find): (Option<&str>, Option<&str>) = (None, None);
    for (n, line) in text.lines().enumerate() {
        let bad = |why: &str| XtaskError::parse(PATCH_FILE, format!("line {}: {why}", n + 1));
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(f) = line.strip_prefix("file ") {
            if file.is_some() {
                return Err(bad("a file line before the last change's find and replace"));
            }
            file = Some(f);
        } else if let Some(f) = line.strip_prefix("find ") {
            if file.is_none() || find.is_some() {
                return Err(bad("a find line with no file line before it"));
            }
            find = Some(f);
        } else if let Some(r) = line.strip_prefix("replace ") {
            let (Some(f), Some(t)) = (file.take(), find.take()) else {
                return Err(bad("a replace line with no file and find lines before it"));
            };
            changes.push(Change {
                file: f.to_owned(),
                find: t.to_owned(),
                replace: r.to_owned(),
            });
        } else {
            return Err(bad("not a file, find, replace or comment line"));
        }
    }
    if file.is_some() {
        return Err(XtaskError::parse(
            PATCH_FILE,
            "the list ends inside a change",
        ));
    }
    if changes.is_empty() {
        return Err(XtaskError::parse(PATCH_FILE, "the list holds no change"));
    }
    Ok(Patch {
        changes,
        sha256: puddle_types::hex_lower(&Sha256::digest(text.as_bytes())),
    })
}

/// Applies `change` to `text`.
///
/// # Errors
///
/// [`XtaskError::Parse`] naming the count when the text to find does not occur exactly once.
pub fn apply_change(text: &str, change: &Change) -> Result<String> {
    match text.matches(change.find.as_str()).count() {
        1 => Ok(text.replacen(change.find.as_str(), &change.replace, 1)),
        count => Err(XtaskError::parse(
            change.file.as_str(),
            format!(
                "the text to find occurs {count} times, expected once (a new code-server \
                 release? check {PATCH_FILE}): {}",
                change.find
            ),
        )),
    }
}

fn apply_patch(dir: &Path, list: &Patch) -> Result<()> {
    for change in &list.changes {
        let path = dir.join(&change.file);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| XtaskError::io(format!("reading {}", path.display()), e))?;
        let patched = apply_change(&text, change)?;
        std::fs::write(&path, patched)
            .map_err(|e| XtaskError::io(format!("writing {}", path.display()), e))?;
    }
    Ok(())
}

/// The pin for `version`, or the first one when none is asked for.
///
/// # Errors
///
/// [`XtaskError::Parse`] when `version` is not in the list.
pub fn select<'a>(pins: &'a [Pin], version: Option<&str>) -> Result<&'a Pin> {
    let found = match version {
        Some(v) => pins.iter().find(|p| p.version == v),
        None => pins.first(),
    };
    found.ok_or_else(|| {
        XtaskError::parse(
            PIN_FILE,
            format!(
                "code-server {} is not pinned (pinned: {})",
                version.unwrap_or("(none)"),
                pins.iter()
                    .map(|p| p.version.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    })
}

/// Where the release tarball comes from.
pub trait CodeServerSource {
    /// Puts release asset `asset` of code-server `version` into `dir` and returns its path.
    ///
    /// # Errors
    ///
    /// When the asset can't be fetched.
    fn fetch(&self, version: &str, asset: &str, dir: &Path) -> Result<PathBuf>;
}

/// A plain HTTPS download from [`REPOSITORY`].
#[derive(Debug, Clone)]
pub struct GitHubReleases(pub crate::github::GitHub);

impl CodeServerSource for GitHubReleases {
    fn fetch(&self, version: &str, asset: &str, dir: &Path) -> Result<PathBuf> {
        self.0
            .release_asset(REPOSITORY, &format!("v{version}"), asset, dir)
    }
}

/// A folder holding the asset, for tests and offline runs (`--from`).
#[derive(Debug, Clone)]
pub struct DirReleases(pub PathBuf);

impl CodeServerSource for DirReleases {
    fn fetch(&self, _version: &str, asset: &str, dir: &Path) -> Result<PathBuf> {
        let from = self.0.join(asset);
        let to = dir.join(asset);
        std::fs::copy(&from, &to)
            .map_err(|e| XtaskError::io(format!("copying {}", from.display()), e))?;
        Ok(to)
    }
}

/// What `code-server.json` records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    /// The code-server version.
    pub version: String,
    /// The release asset.
    pub asset: String,
    /// The asset's SHA-256.
    pub sha256: String,
    /// Regular files unpacked.
    pub files: usize,
    /// Command shims left out (see the module docs).
    pub skipped_links: usize,
    /// The SHA-256 of the patch list applied ([`PATCH_FILE`]).
    pub patch: String,
    /// The archive the folder is packed in.
    pub archive: Archive,
}

/// What the host needs to know of the archive before and after unpacking it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Archive {
    /// Its file name beside `code-server.json` ([`ARCHIVE`]).
    pub file: String,
    /// Its SHA-256, lowercase hex: the host unpacks again only when this changes.
    pub sha256: String,
    /// Regular files it holds.
    pub files: usize,
    /// Their total size in bytes, for the host's free space check.
    pub bytes: u64,
}

/// What unpacking found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unpacked {
    /// Regular files written.
    pub files: usize,
    /// Command shims skipped.
    pub skipped_links: usize,
}

fn mkdir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)
        .map_err(|e| XtaskError::io(format!("creating {}", path.display()), e))
}

/// The entry's path below the release's top folder, `/`-separated; `None` for the top folder
/// itself.
fn relative(path: &Path) -> Result<Option<String>> {
    let bad = |why: &str| {
        XtaskError::parse(
            "the code-server tarball",
            format!("{why}: {}", path.display()),
        )
    };
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => parts.push(
                p.to_str()
                    .ok_or_else(|| bad("a name that is not UTF-8"))?
                    .to_owned(),
            ),
            Component::CurDir => {}
            _ => return Err(bad("a path that leaves the folder")),
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    parts.remove(0); // `code-server-<version>-linux-amd64/`
    Ok((!parts.is_empty()).then(|| parts.join("/")))
}

/// Unpacks the release tarball at `tarball` into `dest` (created), without its top folder.
///
/// # Errors
///
/// [`XtaskError::Io`] for the file system; [`XtaskError::Parse`] for a path that leaves `dest`,
/// two names that differ only in case, or a link other than a command shim.
pub fn unpack(tarball: &Path, dest: &Path) -> Result<Unpacked> {
    let file = std::fs::File::open(tarball)
        .map_err(|e| XtaskError::io(format!("opening {}", tarball.display()), e))?;
    let what = || format!("reading {}", tarball.display());
    let mut archive = tar::Archive::new(GzDecoder::new(file));
    mkdir(dest)?;
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut out = Unpacked {
        files: 0,
        skipped_links: 0,
    };
    for entry in archive.entries().map_err(|e| XtaskError::io(what(), e))? {
        let mut entry = entry.map_err(|e| XtaskError::io(what(), e))?;
        let path = entry.path().map_err(|e| XtaskError::io(what(), e))?;
        let Some(name) = relative(&path)? else {
            continue;
        };
        if let Some(other) = seen.insert(name.to_lowercase(), name.clone())
            && other != name
        {
            return Err(XtaskError::parse(
                "the code-server tarball",
                format!("{name} and {other} differ only in case"),
            ));
        }
        let target = dest.join(&name);
        match entry.header().entry_type() {
            EntryType::Directory => mkdir(&target)?,
            EntryType::Regular | EntryType::Continuous => {
                if let Some(parent) = target.parent() {
                    mkdir(parent)?;
                }
                let mut file = std::fs::File::create(&target)
                    .map_err(|e| XtaskError::io(format!("creating {}", target.display()), e))?;
                std::io::copy(&mut entry, &mut file)
                    .map_err(|e| XtaskError::io(format!("writing {}", target.display()), e))?;
                #[cfg(unix)]
                if let Ok(mode) = entry.header().mode() {
                    use std::os::unix::fs::PermissionsExt;
                    // Owner read/write always (a read-only file would block the next unpack);
                    // the execute bits as published.
                    let mode = (mode & 0o755) | 0o644;
                    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))
                        .map_err(|e| {
                            XtaskError::io(format!("setting the mode of {}", target.display()), e)
                        })?;
                }
                out.files += 1;
            }
            EntryType::Symlink | EntryType::Link if name.starts_with(SHIM_DIR) => {
                out.skipped_links += 1;
            }
            other => {
                return Err(XtaskError::parse(
                    "the code-server tarball",
                    format!("{name} is a {other:?} entry, which the bundle does not carry"),
                ));
            }
        }
    }
    Ok(out)
}

/// The version in the unpacked folder's `package.json`.
fn package_version(dir: &Path) -> Result<String> {
    let path = dir.join("package.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| XtaskError::io(format!("reading {}", path.display()), e))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| XtaskError::parse("package.json", e))?;
    json.get("version")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| XtaskError::parse("package.json", "no version"))
}

/// What `PUDDLE-NOTICE.txt` says.
fn notice(pin: &Pin, patch: &Patch) -> String {
    let files: Vec<&str> = patch.changes.iter().map(|c| c.file.as_str()).collect();
    format!(
        "code-server {version}\n\
         \n\
         This folder is the code-server {version} release asset {asset}\n\
         (SHA-256 {sha}) from https://github.com/{REPOSITORY}/releases/tag/v{version},\n\
         copyright Coder Technologies, MIT licence (LICENSE). The third-party components it\n\
         contains, node included, are listed with their licences in ThirdPartyNotices.txt.\n\
         Puddle mounts it read-only into each workspace and starts it there. Puddle changed\n\
         it: the command shims of node_modules/.bin are left out, and {count} change(s) from\n\
         {PATCH_FILE} in the Puddle repository (SHA-256 {patch}) are applied to\n\
         {files}.\n",
        version = pin.version,
        asset = pin.asset,
        sha = pin.sha256,
        count = patch.changes.len(),
        patch = patch.sha256,
        files = files.join(", "),
    )
}

/// Builds the bundle for `pin` at `out`, which must not exist or be empty. With `licences`, the
/// licence and the notices are also copied to `<licences>/code-server/`.
///
/// # Errors
///
/// Any failed check (checksum, version, missing file, a path or link the tarball must not hold)
/// or fetch; `out` is left untouched.
pub fn assemble(
    source: &dyn CodeServerSource,
    pin: &Pin,
    patch: &Patch,
    out: &Path,
    licences: Option<&Path>,
) -> Result<Manifest> {
    if out.exists()
        && std::fs::read_dir(out)
            .map_err(|e| XtaskError::io(format!("reading {}", out.display()), e))?
            .next()
            .is_some()
    {
        return Err(XtaskError::OutputExists(out.to_path_buf()));
    }
    let mut name = out.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    let staging = out.with_file_name(name);
    if staging.exists() {
        std::fs::remove_dir_all(&staging)
            .map_err(|e| XtaskError::io(format!("removing {}", staging.display()), e))?;
    }
    let built = build(source, pin, patch, &staging, licences);
    match built {
        Ok(manifest) => {
            if out.exists() {
                std::fs::remove_dir(out)
                    .map_err(|e| XtaskError::io(format!("removing empty {}", out.display()), e))?;
            }
            std::fs::rename(&staging, out).map_err(|e| {
                XtaskError::io(format!("moving {} into place", staging.display()), e)
            })?;
            Ok(manifest)
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging); // best effort; the build error is what matters
            Err(e)
        }
    }
}

fn copy_notices(bundle: &Path, to: &Path) -> Result<()> {
    mkdir(to)?;
    for file in NOTICE_FILES {
        let (from, dest) = (bundle.join(file), to.join(file));
        std::fs::copy(&from, &dest)
            .map_err(|e| XtaskError::io(format!("copying {}", from.display()), e))?;
    }
    Ok(())
}

/// Packs `dir` into a zstd tar at `to`: names sorted, times, owners and modes made uniform
/// (executable or not), so the same folder gives the same archive.
fn pack(dir: &Path, to: &Path) -> Result<Archive> {
    let file = std::fs::File::create(to)
        .map_err(|e| XtaskError::io(format!("creating {}", to.display()), e))?;
    let what = |e| XtaskError::io(format!("writing {}", to.display()), e);
    let encoder = zstd::stream::write::Encoder::new(file, ARCHIVE_LEVEL).map_err(what)?;
    let mut builder = tar::Builder::new(encoder);
    builder.mode(tar::HeaderMode::Deterministic);
    let mut out = Archive {
        file: ARCHIVE.to_owned(),
        sha256: String::new(),
        files: 0,
        bytes: 0,
    };
    let mut pending = vec![(dir.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&folder)
            .map_err(|e| XtaskError::io(format!("reading {}", folder.display()), e))?
            .collect::<std::io::Result<_>>()
            .map_err(|e| XtaskError::io(format!("reading {}", folder.display()), e))?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        // Folders are pushed in reverse so they come out in name order.
        let mut folders = Vec::new();
        for entry in entries {
            let name = format!(
                "{prefix}{}",
                entry.file_name().to_str().ok_or_else(|| XtaskError::parse(
                    "the code-server folder",
                    format!("a name that is not UTF-8 in {}", folder.display())
                ))?
            );
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|e| XtaskError::io(format!("reading {}", path.display()), e))?;
            if kind.is_dir() {
                builder.append_dir(&name, &path).map_err(what)?;
                folders.push((path, format!("{name}/")));
            } else {
                out.bytes += entry
                    .metadata()
                    .map_err(|e| XtaskError::io(format!("reading {}", path.display()), e))?
                    .len();
                out.files += 1;
                builder.append_path_with_name(&path, &name).map_err(what)?;
            }
        }
        pending.extend(folders.into_iter().rev());
    }
    builder
        .into_inner()
        .and_then(zstd::stream::write::Encoder::finish)
        .and_then(|f| f.sync_all())
        .map_err(what)?;
    out.sha256 = sha256_file(to)?;
    Ok(out)
}

fn build(
    source: &dyn CodeServerSource,
    pin: &Pin,
    list: &Patch,
    staging: &Path,
    licences: Option<&Path>,
) -> Result<Manifest> {
    let downloads = staging.join(".download");
    mkdir(&downloads)?;
    let tree = staging.join("tree");
    let tarball = source.fetch(&pin.version, &pin.asset, &downloads)?;
    let actual = sha256_file(&tarball)?;
    if actual != pin.sha256 {
        return Err(XtaskError::Checksum {
            file: pin.asset.clone(),
            list: PIN_FILE.to_owned(),
            expected: pin.sha256.clone(),
            actual,
        });
    }
    let unpacked = unpack(&tarball, &tree)?;
    std::fs::remove_dir_all(&downloads)
        .map_err(|e| XtaskError::io(format!("removing {}", downloads.display()), e))?;
    for required in REQUIRED.into_iter().chain(NOTICE_FILES) {
        if !tree.join(required).is_file() {
            return Err(XtaskError::parse(
                pin.asset.as_str(),
                format!("the release has no {required}"),
            ));
        }
    }
    let found = package_version(&tree)?;
    if found != pin.version {
        return Err(XtaskError::Version {
            expected: pin.version.clone(),
            found,
        });
    }
    // Patched before packing: the archive holds the folder as the guests run it.
    apply_patch(&tree, list)?;
    let write = |path: PathBuf, content: String| {
        std::fs::write(&path, content)
            .map_err(|e| XtaskError::io(format!("writing {}", path.display()), e))
    };
    write(tree.join("PUDDLE-NOTICE.txt"), notice(pin, list))?;
    let archive = pack(&tree, &staging.join(ARCHIVE))?;
    if let Some(dir) = licences {
        copy_notices(&tree, &dir.join("code-server"))?;
    }
    std::fs::remove_dir_all(&tree)
        .map_err(|e| XtaskError::io(format!("removing {}", tree.display()), e))?;
    let manifest = Manifest {
        version: pin.version.clone(),
        asset: pin.asset.clone(),
        sha256: pin.sha256.clone(),
        files: unpacked.files,
        skipped_links: unpacked.skipped_links,
        patch: list.sha256.clone(),
        archive,
    };
    let json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| XtaskError::parse("code-server.json", e))?;
    write(staging.join("code-server.json"), format!("{json}\n"))?;
    Ok(manifest)
}

#[cfg(test)]
mod tests;
