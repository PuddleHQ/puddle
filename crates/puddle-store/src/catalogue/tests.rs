// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::HashSet;

use super::*;

fn every_list() -> Vec<(&'static str, &'static [CatalogueEntry])> {
    let mut lists: Vec<_> = BUILT_IN_SETS.iter().map(|s| (s.slug, s.entries)).collect();
    lists.extend(SystemReason::ALL.map(|r| (r.as_str(), r.hosts())));
    lists.push(("editor hosts", EDITOR_HOSTS));
    lists
}

#[test]
fn r36_every_catalogue_pattern_passes_r04_and_none_repeats() {
    for (list, entries) in every_list() {
        assert!(!entries.is_empty(), "{list} is empty");
        let mut seen = HashSet::new();
        for entry in entries {
            let pattern = Pattern::parse(entry.pattern)
                .unwrap_or_else(|e| panic!("{list}: {}: {e}", entry.pattern));
            assert!(
                seen.insert(pattern.to_string()),
                "{list}: {} twice",
                entry.pattern
            );
            assert_ne!(entry.note, "");
        }
        assert_eq!(patterns(entries).len(), entries.len());
    }
}

#[test]
fn a_bad_catalogue_entry_is_skipped_not_fatal() {
    static BAD: [CatalogueEntry; 2] = [
        CatalogueEntry {
            pattern: "*.com",
            note: "a public suffix",
        },
        CatalogueEntry {
            pattern: "ok.example",
            note: "fine",
        },
    ];
    let kept: Vec<String> = patterns(&BAD).iter().map(ToString::to_string).collect();
    assert_eq!(kept, ["ok.example"]);
}

#[test]
fn r01_built_in_sets_ship_off_with_unique_slugs() {
    let mut slugs = HashSet::new();
    for set in BUILT_IN_SETS {
        assert!(!set.default_on, "{} ships on", set.slug);
        assert!(slugs.insert(set.slug));
        assert!(
            set.slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{}",
            set.slug
        );
        assert!(!set.name.is_empty() && !set.description.is_empty());
        assert_eq!(built_in(set.slug), Some(set));
    }
    assert_eq!(built_in("nope"), None);
}

#[test]
fn r41_system_reasons_round_trip_and_explain_themselves() {
    for reason in SystemReason::ALL {
        assert_eq!(SystemReason::parse(reason.as_str()), Some(reason));
        assert_eq!(reason.to_string(), reason.as_str());
        assert!(reason.describe().ends_with('.'));
    }
    assert_eq!(SystemReason::parse("vscode"), None);
    // The editor reasons of earlier versions are gone: a stored one is dropped (R-41).
    for gone in [
        "microsoft_server",
        "code_server",
        "direct_ssh",
        "direct_ssh_cursor",
        "direct_ssh_jetbrains",
        "direct_ssh_zed",
    ] {
        assert_eq!(SystemReason::parse(gone), None, "{gone}");
    }
    // mise's two hosts, and nothing a tool itself reaches (those are the user's to allow).
    let has = |r: SystemReason, host: &str| r.hosts().iter().any(|e| e.pattern == host);
    assert!(has(SystemReason::Mise, "mise.jdx.dev"));
    assert!(has(SystemReason::Mise, "mise-versions.jdx.dev"));
    assert!(!has(SystemReason::Mise, "github.com"));
    assert!(!has(SystemReason::Mise, "nodejs.org"));
}

#[test]
fn r41_no_editor_or_ssh_client_host_is_system_managed() {
    for (reason, entry) in SystemReason::ALL
        .into_iter()
        .flat_map(|r| r.hosts().iter().map(move |e| (r, e)))
    {
        assert!(
            !EDITOR_HOSTS.iter().any(|e| e.pattern == entry.pattern),
            "{reason} allows the editor host {}",
            entry.pattern
        );
    }
}

fn purpose_of(host: &str) -> Option<&'static str> {
    host_purpose(&puddle_types::Host::parse_normalised(host).unwrap())
}

#[test]
fn a_waiting_editor_host_names_its_purpose() {
    assert_eq!(
        purpose_of("update.code.visualstudio.com"),
        Some("VS Code server download")
    );
    assert_eq!(
        purpose_of("vscode.download.prss.microsoft.com"),
        Some("VS Code server download")
    );
    assert_eq!(
        purpose_of("ms-python.gallerycdn.vsassets.io"),
        Some("VS Code extension files (Visual Studio Marketplace)")
    );
    assert_eq!(
        purpose_of("open-vsx.org"),
        Some("Editor extensions (Open VSX, the browser editor's registry)")
    );
    assert_eq!(
        purpose_of("cursor.blob.core.windows.net"),
        Some("Cursor server download")
    );
    assert_eq!(
        purpose_of("download.jetbrains.com"),
        Some("JetBrains IDE backend download")
    );
    // A host every tool reaches names no editor, and an unknown host names nothing.
    assert_eq!(purpose_of("github.com"), None);
    assert_eq!(purpose_of("gallerycdn.vsassets.io"), None);
    assert_eq!(purpose_of("example.com"), None);
    assert_eq!(purpose_of("10.0.0.1"), None);
}

/// The provenance rule (R-36): a deny set's description names where its list came from, the
/// list's licence and the date. Returns what is missing.
fn provenance_gaps(set: &BuiltInSet) -> Vec<&'static str> {
    let text = set.description;
    let dated = text.as_bytes().windows(10).any(|w| {
        w.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
    });
    let mut gaps = Vec::new();
    if !text.contains("https://") {
        gaps.push("source");
    }
    if !text.contains("licence") {
        gaps.push("licence");
    }
    if !dated {
        gaps.push("date");
    }
    gaps
}

const TRACKER_FIXTURE: BuiltInSet = BuiltInSet {
    slug: "fixture-trackers",
    name: "Fixture trackers",
    description: "Hosts from https://lists.example/trackers (MIT licence), taken 2026-11-04.",
    default_on: false,
    effect: Effect::Deny,
    fill: Fill::solid(Rgb::new(0, 0, 0)),
    entries: &[
        entry!("tracker.example", "tracker"),
        entry!("*.ads.example", "ads"),
    ],
};

/// The deny sets among `sets` that lack provenance, with what each lacks.
fn deny_sets_missing_provenance(sets: &[BuiltInSet]) -> Vec<(&'static str, Vec<&'static str>)> {
    sets.iter()
        .filter(|set| set.effect == Effect::Deny)
        .map(|set| (set.slug, provenance_gaps(set)))
        .filter(|(_, gaps)| !gaps.is_empty())
        .collect()
}

fn no_gaps() -> Vec<(&'static str, Vec<&'static str>)> {
    Vec::new()
}

#[test]
fn r36_every_deny_set_names_its_source_licence_and_date() {
    assert_eq!(deny_sets_missing_provenance(BUILT_IN_SETS), no_gaps());
    assert_eq!(deny_sets_missing_provenance(&[TRACKER_FIXTURE]), no_gaps());
    assert_eq!(provenance_gaps(&TRACKER_FIXTURE), Vec::<&str>::new());
    let bare = BuiltInSet {
        description: "Tracker hosts.",
        ..TRACKER_FIXTURE
    };
    assert_eq!(
        deny_sets_missing_provenance(&[bare]),
        [("fixture-trackers", vec!["source", "licence", "date"])]
    );
}

#[test]
fn every_built_in_set_has_its_own_colour() {
    let mut seen = HashSet::new();
    for set in BUILT_IN_SETS {
        assert!(seen.insert(set.fill), "{} repeats a colour", set.slug);
    }
}

#[test]
fn r36_a_built_in_sets_entries_all_carry_its_effect() {
    for effect in [Effect::Allow, Effect::Deny] {
        let set = BuiltInSet {
            effect,
            ..TRACKER_FIXTURE
        };
        let entries = set_entries(&[set]);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.effect == effect));
        assert!(
            entries
                .iter()
                .all(|e| e.set == RuleSetId::BuiltIn("fixture-trackers"))
        );
    }
}

/// Hosts that only collect usage data. A System managed reason allows what the editor needs to
/// run, never its telemetry (the user's choice to allow an editor is not a choice to be tracked).
const TELEMETRY_DENY_LIST: &[&str] = &[
    "*.events.data.microsoft.com",
    "dc.services.visualstudio.com",
    "vortex.data.microsoft.com",
    "*.applicationinsights.azure.com",
];

fn telemetry_hosts_matched(entries: &[(&'static str, &'static [CatalogueEntry])]) -> Vec<String> {
    let base = |text: &str| text.strip_prefix("*.").unwrap_or(text).to_owned();
    let reaches = |pattern: &str, host: &str| {
        Pattern::parse(pattern)
            .unwrap()
            .matches(&puddle_types::Host::parse_normalised(host).unwrap())
    };
    let mut hits = Vec::new();
    for (list, items) in entries {
        for entry in *items {
            for denied in TELEMETRY_DENY_LIST {
                // Either side covers a host the other names (a name below a wildcard counts).
                let (a, d) = (base(entry.pattern), base(denied));
                if reaches(denied, &a)
                    || reaches(denied, &format!("x.{a}"))
                    || reaches(entry.pattern, &d)
                    || reaches(entry.pattern, &format!("x.{d}"))
                {
                    hits.push(format!("{list}: {}", entry.pattern));
                    break;
                }
            }
        }
    }
    hits
}

#[test]
fn no_system_managed_or_editor_host_matches_a_telemetry_deny_list() {
    let mut system: Vec<_> = SystemReason::ALL
        .map(|r| (r.as_str(), r.hosts()))
        .into_iter()
        .collect();
    system.push(("editor hosts", EDITOR_HOSTS));
    assert_eq!(telemetry_hosts_matched(&system), Vec::<String>::new());
}

#[test]
fn the_telemetry_check_catches_a_telemetry_host_in_a_list() {
    const BAD: &[CatalogueEntry] = &[
        entry!("update.code.visualstudio.com", "fine"),
        entry!("vortex.data.microsoft.com", "telemetry"),
        entry!("*.applicationinsights.azure.com", "telemetry"),
        entry!("eu.events.data.microsoft.com", "telemetry"),
    ];
    assert_eq!(
        telemetry_hosts_matched(&[("bad", BAD)]),
        vec![
            "bad: vortex.data.microsoft.com".to_owned(),
            "bad: *.applicationinsights.azure.com".to_owned(),
            "bad: eu.events.data.microsoft.com".to_owned(),
        ]
    );
}

#[test]
fn the_package_registries_set_holds_the_hosts_of_the_big_ecosystems() {
    let set = built_in("package-registries").unwrap();
    let hosts: Vec<_> = set.entries.iter().map(|e| e.pattern).collect();
    for needed in [
        "pypi.org",
        "files.pythonhosted.org",
        "crates.io",
        "static.crates.io",
        "index.crates.io",
        "registry.npmjs.org",
        "repo.maven.apache.org",
    ] {
        assert!(hosts.contains(&needed), "{needed} missing from {hosts:?}");
    }
    assert_eq!(set.effect, Effect::Allow);
    assert!(!set.default_on);
}

/// A host two built-in sets both allow is on purpose: a per-use set must work on its own, so it
/// repeats the registry or the download host its tool reaches. Each such host is listed here with
/// the sets that share it; a new overlap fails until it is listed.
const SHARED_HOSTS: &[(&str, &[&str])] = &[
    ("github.com", &["github", "mise-tools", "python-toolchains"]),
    (
        "release-assets.githubusercontent.com",
        &["github", "mise-tools", "python-toolchains"],
    ),
    (
        "registry.npmjs.org",
        &["package-registries", "browser-testing", "node-toolchains"],
    ),
    (
        "registry.yarnpkg.com",
        &["package-registries", "node-toolchains"],
    ),
    ("nodejs.org", &["mise-tools", "node-toolchains"]),
    ("pypi.org", &["package-registries", "python-toolchains"]),
    (
        "files.pythonhosted.org",
        &["package-registries", "python-toolchains"],
    ),
    ("crates.io", &["package-registries", "rust-toolchain"]),
    ("index.crates.io", &["package-registries", "rust-toolchain"]),
    (
        "static.crates.io",
        &["package-registries", "rust-toolchain"],
    ),
    ("api.nuget.org", &["package-registries", "dotnet-sdk"]),
];

#[test]
fn a_host_in_two_built_in_sets_is_listed_as_shared() {
    let mut owners = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    for set in BUILT_IN_SETS {
        for entry in set.entries {
            owners.entry(entry.pattern).or_default().push(set.slug);
        }
    }
    owners.retain(|_, sets| sets.len() > 1);
    let listed: std::collections::BTreeMap<&str, Vec<&str>> = SHARED_HOSTS
        .iter()
        .map(|(host, sets)| (*host, sets.to_vec()))
        .collect();
    assert_eq!(owners, listed);
}

#[test]
fn the_per_use_sets_ship_off_allow_only_and_say_why_for_every_host() {
    let per_use = [
        "rust-toolchain",
        "browser-testing",
        "containers",
        "dotnet-sdk",
        "node-toolchains",
        "python-toolchains",
    ];
    for slug in per_use {
        let set = built_in(slug).unwrap_or_else(|| panic!("{slug} missing"));
        assert!(!set.default_on, "{slug}");
        assert_eq!(set.effect, Effect::Allow, "{slug}");
        for entry in set.entries {
            assert!(
                entry.note.len() > 3,
                "{slug}: {} has no reason",
                entry.pattern
            );
        }
    }
    let hosts = |slug: &str| -> Vec<&str> {
        built_in(slug)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.pattern)
            .collect()
    };
    // A first cargo build, `npx playwright install` and `docker pull` each need these.
    assert!(hosts("rust-toolchain").contains(&"static.rust-lang.org"));
    assert!(hosts("rust-toolchain").contains(&"static.crates.io"));
    assert!(hosts("browser-testing").contains(&"cdn.playwright.dev"));
    assert!(hosts("containers").contains(&"registry-1.docker.io"));
    assert!(hosts("containers").contains(&"ghcr.io"));
}
