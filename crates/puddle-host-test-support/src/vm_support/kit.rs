// SPDX-License-Identifier: AGPL-3.0-or-later
//! Packages a test brings into a guest (`nft`, `pip`) without a live package mirror on a warm cache.
//!
//! A [`PackageKit`] is the set of package files (`.deb` or `.apk`, dependencies included) that
//! one install needs. The first run, with no kit in the host's cache, installs from the real
//! mirror in the guest, names that mirror in the failure message, and saves the files; every later
//! run serves them to the guest from the fake website (`kit.invalid`, behind the company proxy) and
//! installs with no mirror. A kit that does not install (the image moved under it) falls back to
//! the mirror, so a stale cache costs a download, never a red test.
//!
//! The cache folder is `PUDDLE_VM_TOOLS_CACHE` (CI restores it between runs) or
//! `~/.cache/puddle-vm-tools`, under `capture-kits/`; with neither, every run is cold.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use puddle_e2e::lab::{Responder, WebAnswer, WebOptions};

/// The fake website's name for kits; a workspace that installs from one allows it.
pub const KIT_HOST: &str = "kit.invalid";

/// Bumped when the way kits are built or installed changes, so old cache files are not reused.
const KIT_VERSION: u32 = 1;

/// The package manager of the guest image.
#[derive(Clone, Copy)]
pub enum Flavour {
    /// Debian's `apt` (the default workspace image).
    Apt,
    /// Alpine's `apk` (`docker:dind`).
    Apk,
}

impl Flavour {
    /// Guest script: downloads the package files of `packages` and everything they need and prints
    /// them as one base64 tar (nothing else goes to stdout).
    pub(crate) fn build(self, packages: &str) -> String {
        match self {
            Self::Apt => format!(
                "export DEBIAN_FRONTEND=noninteractive
                 rm -rf /root/kit && mkdir -p /root/kit
                 apt-get update -qq && apt-get install -y -qq --download-only --no-install-recommends {packages} >/root/kit-build.log 2>&1 \
                   || {{ echo 'kit build failed:'; tail -15 /root/kit-build.log; exit 1; }} >&2
                 cp /var/cache/apt/archives/*.deb /root/kit/ && cd /root/kit && tar -cf - . | base64 -w0"
            ),
            Self::Apk => format!(
                "rm -rf /root/kit && mkdir -p /root/kit
                 apk --no-cache fetch -R -o /root/kit {packages} >/root/kit-build.log 2>&1 \
                   || {{ echo 'kit build failed:'; tail -15 /root/kit-build.log; exit 1; }} >&2
                 ls /root/kit/*.apk >/dev/null 2>&1 \
                   || {{ echo 'kit build fetched no package:'; tail -15 /root/kit-build.log; exit 1; }} >&2
                 cd /root/kit && tar -cf - . | base64 -w0"
            ),
        }
    }

    /// Guest script: installs what `/root/kit` holds, with no network.
    pub(crate) fn install(self) -> &'static str {
        match self {
            Self::Apt => {
                "export DEBIAN_FRONTEND=noninteractive
                 apt-get install -y -qq --no-install-recommends --no-download /root/kit/*.deb >/root/kit-install.log 2>&1 || { tail -15 /root/kit-install.log; exit 1; }"
            }
            Self::Apk => {
                "apk add --allow-untrusted --no-network /root/kit/*.apk >/root/kit-install.log 2>&1 || { tail -15 /root/kit-install.log; exit 1; }"
            }
        }
    }
}

/// One install a test needs, from the cache or from the mirror.
pub struct PackageKit {
    flavour: Flavour,
    pub(crate) packages: &'static str,
    pub(crate) mirror: &'static str,
    pub(crate) file: Option<PathBuf>,
    /// The kit's tar: read from the cache at [`Self::open`], or filled by the cold run; what the
    /// fake website serves.
    pub(crate) bytes: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
}

impl PackageKit {
    /// The kit for `packages` on `image` (named only to key the cache); `mirror` names the live
    /// third party a cold run needs, for the failure message.
    pub fn open(
        flavour: Flavour,
        image: &str,
        packages: &'static str,
        mirror: &'static str,
    ) -> Self {
        Self::open_in(super::cache_root(), flavour, image, packages, mirror)
    }

    /// [`Self::open`] with the cache folder `root` (`None`: every run is cold).
    pub(crate) fn open_in(
        root: Option<PathBuf>,
        flavour: Flavour,
        image: &str,
        packages: &'static str,
        mirror: &'static str,
    ) -> Self {
        let key = cache_key(&[
            &KIT_VERSION.to_string(),
            image,
            packages,
            &flavour.build(packages),
        ]);
        let file = root.map(|root| {
            root.join("capture-kits")
                .join(format!("kit-{key:016x}.tar"))
        });
        let cached = file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .filter(|bytes| !bytes.is_empty())
            .map(Arc::new);
        Self {
            flavour,
            packages,
            mirror,
            file,
            bytes: Arc::new(Mutex::new(cached)),
        }
    }

    /// `base` with the fake website also serving this kit at `http://kit.invalid/kit.tar` (and
    /// whatever `base` already answers).
    pub fn options(&self, base: WebOptions) -> WebOptions {
        let slot = self.bytes.clone();
        let inner: Option<Responder> = base.responder.clone();
        let responder: Responder = Arc::new(move |seen| {
            let on_kit = seen
                .headers_named("host")
                .first()
                .is_some_and(|h| h.split(':').next() == Some(KIT_HOST));
            if on_kit && seen.target.split('?').next() == Some("/kit.tar") {
                let bytes = slot.lock().unwrap().clone()?;
                return Some(WebAnswer {
                    status: 200,
                    content_type: "application/x-tar",
                    body: bytes.to_vec(),
                });
            }
            inner.as_ref().and_then(|ask| ask(seen))
        });
        WebOptions {
            responder: Some(responder),
            ..base
        }
    }
}

/// FNV-1a over each part and its length. `DefaultHasher` may change between Rust releases and
/// would silently turn every warm cache cold; this one is fixed by its definition.
pub(crate) fn cache_key(parts: &[&str]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in (part.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(part.bytes())
        {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

mod guest;

/// Writes `bytes` to `file` by a rename, so a run that reads it never sees half a kit.
pub(crate) fn save(file: &std::path::Path, bytes: &[u8]) {
    let Some(dir) = file.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let part = file.with_extension(format!("part{}", std::process::id()));
    if std::fs::write(&part, bytes).is_ok() && std::fs::rename(&part, file).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}
