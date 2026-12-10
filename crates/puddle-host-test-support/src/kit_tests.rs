// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use puddle_e2e::lab::{WebAnswer, WebOptions};

use crate::vm_support::kit::{Flavour, KIT_HOST, PackageKit, cache_key, save};

#[test]
fn the_cache_key_is_fixed_and_tells_the_parts_apart() {
    assert_eq!(
        cache_key(&["1", "img", "nft", "script"]),
        0x5669_5061_04ff_b5b5
    );
    assert_ne!(cache_key(&["ab", "c"]), cache_key(&["a", "bc"]));
}

#[test]
fn the_guest_scripts_name_the_package_manager_of_the_image() {
    let apt = Flavour::Apt.build("nft curl");
    assert!(
        apt.contains("apt-get install -y -qq --download-only --no-install-recommends nft curl")
    );
    assert!(apt.contains("tar -cf - . | base64 -w0"));
    let apk = Flavour::Apk.build("nft");
    assert!(apk.contains("apk --no-cache fetch -R -o /root/kit nft"));
    // A fetch that reads no index exits 0 with no file; the build says so instead of an empty kit.
    assert!(apk.contains("ls /root/kit/*.apk") && apk.contains("fetched no package"));
    assert!(Flavour::Apt.install().contains("apt-get install"));
    assert!(Flavour::Apt.install().contains("--no-download"));
    assert!(
        Flavour::Apk
            .install()
            .contains("apk add --allow-untrusted --no-network")
    );
}

fn kit_in(root: Option<std::path::PathBuf>) -> PackageKit {
    PackageKit::open_in(root, Flavour::Apt, "image:1", "nft", "deb.example")
}

#[test]
fn a_kit_with_no_cache_folder_is_cold_and_has_no_file() {
    let kit = kit_in(None);
    assert!(kit.file.is_none());
    assert!(kit.bytes.lock().unwrap().is_none());
}

#[test]
fn a_kit_reads_its_cached_files_and_ignores_an_empty_one() {
    let root = tempfile::tempdir().unwrap();
    let cold = kit_in(Some(root.path().to_owned()));
    let file = cold.file.clone().unwrap();
    assert!(file.starts_with(root.path().join("capture-kits")));
    assert!(cold.bytes.lock().unwrap().is_none(), "no file yet");
    save(&file, b"tar bytes");
    let warm = kit_in(Some(root.path().to_owned()));
    assert_eq!(
        warm.bytes.lock().unwrap().as_deref().unwrap().as_slice(),
        b"tar bytes"
    );
    // Another image keys another file.
    let other = PackageKit::open_in(
        Some(root.path().to_owned()),
        Flavour::Apt,
        "image:2",
        "nft",
        "deb.example",
    );
    assert_ne!(other.file, cold.file);
    assert!(other.bytes.lock().unwrap().is_none());
    save(&file, b"");
    assert!(
        kit_in(Some(root.path().to_owned()))
            .bytes
            .lock()
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_kit_opens_from_the_default_cache_folder() {
    let kit = PackageKit::open(Flavour::Apk, "docker:dind", "nft", "dl-cdn.example");
    assert_eq!(kit.packages, "nft");
    assert_eq!(kit.mirror, "dl-cdn.example");
}

#[test]
fn saving_a_kit_leaves_no_partial_file_and_survives_an_unwritable_place() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("deep/er/kit.tar");
    save(&file, b"one");
    assert_eq!(std::fs::read(&file).unwrap(), b"one");
    save(&file, b"two");
    assert_eq!(std::fs::read(&file).unwrap(), b"two");
    let parts: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(parts, [std::ffi::OsString::from("kit.tar")]);
    // A file as the parent folder: the folder cannot be made and nothing is written.
    let blocker = root.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    save(&blocker.join("kit.tar"), b"three");
    // A directory where the file goes: the rename fails and the part is removed.
    let taken = root.path().join("taken");
    std::fs::create_dir_all(taken.join("kit.tar")).unwrap();
    save(&taken.join("kit.tar"), b"four");
    assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 1);
    // A path with no parent.
    save(std::path::Path::new("/"), b"five");
}

fn seen(host: &str, target: &str) -> puddle_e2e::lab::Seen {
    puddle_e2e::lab::Seen {
        method: "GET".to_owned(),
        target: target.to_owned(),
        headers: vec![("host".to_owned(), host.to_owned())],
        version: "HTTP/1.1",
        status: 0,
        body: Vec::new(),
    }
}

#[test]
fn the_fake_website_serves_the_kit_and_leaves_every_other_request_to_the_site_before_it() {
    let kit = kit_in(None);
    let base = WebOptions {
        responder: Some(Arc::new(|seen| {
            (seen.target == "/other").then(|| WebAnswer {
                status: 201,
                content_type: "text/plain",
                body: b"base".to_vec(),
            })
        })),
        ..WebOptions::default()
    };
    let options = kit.options(base);
    let ask = options.responder.unwrap();
    assert!(
        ask(&seen(KIT_HOST, "/kit.tar")).is_none(),
        "a cold kit has no tar to serve"
    );
    *kit.bytes.lock().unwrap() = Some(Arc::new(b"the tar".to_vec()));
    let answer = ask(&seen("kit.invalid:80", "/kit.tar?x=1")).unwrap();
    assert_eq!(
        (answer.status, answer.content_type),
        (200, "application/x-tar")
    );
    assert_eq!(answer.body, b"the tar");
    assert!(
        ask(&seen("elsewhere.invalid", "/kit.tar")).is_none(),
        "another site's /kit.tar"
    );
    assert_eq!(
        ask(&seen("elsewhere.invalid", "/other")).unwrap().body,
        b"base"
    );
    let plain_site = kit_in(None)
        .options(WebOptions::default())
        .responder
        .unwrap();
    assert!(plain_site(&seen("elsewhere.invalid", "/")).is_none());
}
