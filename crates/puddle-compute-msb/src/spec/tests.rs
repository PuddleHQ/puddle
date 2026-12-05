// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::BTreeSet;

use microsandbox::Sandbox;

use super::*;

/// The `SandboxBuilder` methods [`builder`] calls, read from this file's source.
fn methods_called_by_builder() -> BTreeSet<String> {
    let source = include_str!("../spec.rs");
    let start = source.find("pub fn builder(").unwrap();
    let body = &source[start..];
    let end = body.find("\n}\n").unwrap();
    let body = &body[..end];
    let mut called = BTreeSet::new();
    for (i, _) in body.match_indices('.') {
        let rest = &body[i + 1..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && rest[name.len()..].starts_with('(') {
            called.insert(name);
        }
    }
    // Calls on Puddle's own types, on the nested mount/volume builders, and the context's
    // sandbox collection the builder comes from.
    for ours in [
        "sandboxes",
        "builder",
        "get",
        "as_str",
        "iter",
        "as_mib",
        "bind",
        "readonly",
        "named",
        "named_with",
        "ensure_exists",
        "disk",
        "size",
        "owned_with",
    ] {
        called.remove(ours);
    }
    called
}

fn listed(setting: fn(&SdkSetting) -> bool) -> BTreeSet<String> {
    SDK_OPTIONS
        .iter()
        .filter(|o| setting(&o.setting))
        .filter_map(|o| o.option.strip_prefix("SandboxBuilder::"))
        .flat_map(|names| names.split(" / ").map(str::to_owned))
        .collect()
}

#[test]
fn the_option_list_matches_what_the_builder_sets() {
    let called = methods_called_by_builder();
    let set = listed(|s| matches!(s, SdkSetting::Set(_)));
    assert_eq!(
        called, set,
        "SDK_OPTIONS `Set` entries differ from builder()"
    );
    let defaulted = listed(|s| matches!(s, SdkSetting::Default(_)));
    assert!(
        set.is_disjoint(&defaulted),
        "an option is both set and default"
    );
}

#[test]
fn max_memory_is_only_ever_pinned_to_the_memory_size() {
    // Creation never sets it (the SDK then makes it equal to memory); the only call is in
    // set_memory, with the same value as memory.
    let spec_source = include_str!("../spec.rs");
    let builder_fn = &spec_source[spec_source.find("pub fn builder(").unwrap()..];
    assert!(!builder_fn[..builder_fn.find("\n}\n").unwrap()].contains("max_memory"));
    let call = format!(".{}(", "max_memory");
    for (file, source) in [
        ("lib.rs", include_str!("../lib.rs")),
        ("config.rs", include_str!("../config.rs")),
        ("error.rs", include_str!("../error.rs")),
        ("image.rs", include_str!("../image.rs")),
        ("sandbox.rs", include_str!("../sandbox.rs")),
        ("volume.rs", include_str!("../volume.rs")),
    ] {
        assert!(!source.contains(&call), "{file} sets max-memory");
    }
    let runtime = include_str!("../runtime.rs");
    assert_eq!(runtime.matches(&call).count(), 1);
    assert!(runtime.contains(&format!(".memory(mib){call}mib)")));
}

#[test]
fn max_cpus_is_only_ever_pinned_to_the_cpu_count() {
    let spec_source = include_str!("../spec.rs");
    let builder_fn = &spec_source[spec_source.find("pub fn builder(").unwrap()..];
    assert!(!builder_fn[..builder_fn.find("\n}\n").unwrap()].contains("max_cpus"));
    let call = format!(".{}(", "max_cpus");
    for (file, source) in [
        ("lib.rs", include_str!("../lib.rs")),
        ("config.rs", include_str!("../config.rs")),
        ("error.rs", include_str!("../error.rs")),
        ("image.rs", include_str!("../image.rs")),
        ("sandbox.rs", include_str!("../sandbox.rs")),
        ("volume.rs", include_str!("../volume.rs")),
    ] {
        assert!(!source.contains(&call), "{file} sets max-cpus");
    }
    let runtime = include_str!("../runtime.rs");
    assert_eq!(runtime.matches(&call).count(), 1);
    assert!(runtime.contains(&format!(".cpus(count){call}count)")));
}

fn spec() -> SandboxSpec {
    SandboxSpec::new(
        puddle_types::SandboxName::new("rootdisk").unwrap(),
        puddle_types::ImageRef::new("alpine").unwrap(),
    )
}

#[tokio::test]
async fn a_spec_with_a_root_disk_makes_a_config_with_that_managed_size() {
    let config = Box::pin(
        builder(
            Sandbox::local().context(),
            &spec().with_root_disk(puddle_compute::DiskSize::gib(16)),
        )
        .build(),
    )
    .await
    .unwrap();
    assert_eq!(
        config.spec.image.oci_managed_root_disk_size_mib(),
        Some(16_384)
    );
}

#[tokio::test]
async fn a_spec_without_one_leaves_the_runtimes_default() {
    let config = Box::pin(builder(Sandbox::local().context(), &spec()).build())
        .await
        .unwrap();
    assert_eq!(config.spec.image.oci_managed_root_disk_size_mib(), None);
}

#[test]
fn every_option_says_why() {
    let mut seen = BTreeSet::new();
    for o in SDK_OPTIONS {
        assert!(!o.why.is_empty(), "{}", o.option);
        assert!(seen.insert(o.option), "{} listed twice", o.option);
        match o.setting {
            SdkSetting::Set(v) | SdkSetting::Default(v) => assert_ne!(v, ""),
        }
    }
}

#[test]
fn the_option_tables_record_what_is_set_and_what_is_left() {
    // the entries are built at compile time elsewhere; this runs the two constructors
    let set = set("SandboxBuilder::x", "on", "because");
    assert_eq!(set.setting, SdkSetting::Set("on"));
    let default = default("SandboxBuilder::y", "off", "msb's own");
    assert_eq!(default.setting, SdkSetting::Default("off"));
    assert_eq!((set.option, set.why), ("SandboxBuilder::x", "because"));
    assert_eq!(
        (default.option, default.why),
        ("SandboxBuilder::y", "msb's own")
    );
}

#[tokio::test]
async fn every_part_of_a_spec_reaches_the_config_msb_would_create() {
    use microsandbox::sandbox::{OwnedVolumeStorage, VolumeMount as SdkMount};
    use puddle_compute::{DiskSize, FileMount, OwnedDisk, VolumeMount, VsockRoute};
    use puddle_types::{CpuCount, GuestEnv, GuestPath, VolumeName};

    // msb accepts only a Unix socket path on Unix and only a named pipe on Windows
    #[cfg(unix)]
    const ROUTE: &str = "/run/puddle/a.sock";
    #[cfg(windows)]
    const ROUTE: &str = r"\\.\pipe\puddle-a";

    let guest = |p: &str| GuestPath::new(p).unwrap();
    let volume = |n: &str| VolumeName::new(n).unwrap();
    let mut env = GuestEnv::new();
    env.set("A", "1").unwrap();
    let spec = spec()
        .with_cpus(CpuCount::new(2).unwrap())
        .with_env(&env)
        .with_route(VsockRoute::new(5000, ROUTE))
        .with_file_mount(FileMount::read_only("/share/boot", guest("/boot")))
        .with_volume(VolumeMount::named(volume("plain"), guest("/plain")))
        .with_volume(
            VolumeMount::named(volume("sized"), guest("/sized")).ensure_size(DiskSize::mib(256)),
        )
        .with_owned_disk(OwnedDisk {
            guest: guest("/var/lib/docker"),
            size: DiskSize::mib(512),
        });
    let config = Box::pin(builder(Sandbox::local().context(), &spec).build())
        .await
        .unwrap();

    assert_eq!(config.spec.resources.cpus, 2);
    assert_eq!(
        config
            .spec
            .env
            .iter()
            .map(|v| (v.key.as_str(), v.value.as_str()))
            .collect::<Vec<_>>(),
        [("A", "1")]
    );
    let route = &config.spec.vsock.routes[0];
    assert_eq!(
        (route.port, route.host_socket.to_str()),
        (5000, Some(ROUTE))
    );
    let mounts = &config.spec.mounts;
    assert_eq!(mounts.len(), 4);
    assert!(
        matches!(&mounts[0], SdkMount::Bind { guest, options, .. } if guest == "/boot" && options.readonly)
    );
    assert!(matches!(&mounts[1], SdkMount::Named { name, create: None, .. } if name == "plain"));
    assert!(matches!(&mounts[2], SdkMount::Named { name, create: Some(_), .. } if name == "sized"));
    assert!(matches!(
        &mounts[3],
        SdkMount::Owned { guest, storage: OwnedVolumeStorage::Disk { .. }, .. } if guest == "/var/lib/docker"
    ));
}
