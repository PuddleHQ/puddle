// SPDX-License-Identifier: AGPL-3.0-or-later
use std::process::Command;

use super::{exclude, exclude_with, set_excluded};
use crate::Outcome;

const LIST: &str = r"HKCU\Software\Microsoft\Windows\Windows Error Reporting\ExcludedApplications";

/// Whether the exclusion list of the current user names `name`, read with `reg query`.
fn listed(name: &str) -> bool {
    Command::new("reg")
        .args(["query", LIST, "/v", name])
        .output()
        .expect("run reg.exe")
        .status
        .success()
}

#[test]
fn a_name_is_listed_by_hardening_and_gone_again_with_the_opt_out() {
    let name = format!("puddle-no-dump-test-{}.exe", std::process::id());
    assert!(!listed(&name), "the name starts unlisted");
    assert_eq!(
        exclude(std::slice::from_ref(&name), false),
        Outcome::Protected
    );
    let after_hardening = listed(&name);
    assert_eq!(exclude(std::slice::from_ref(&name), true), Outcome::Allowed);
    assert!(after_hardening, "WER lists the executable after hardening");
    assert!(!listed(&name), "the opt-out removes it");
}

#[test]
fn hardening_twice_is_the_same_as_once() {
    let name = format!("puddle-no-dump-twice-{}.exe", std::process::id());
    let names = [name.clone()];
    assert_eq!(exclude(&names, false), Outcome::Protected);
    assert_eq!(exclude(&names, false), Outcome::Protected);
    let listed_once = listed(&name);
    set_excluded(&name, false).expect("remove the test entry");
    assert!(listed_once);
}

#[test]
fn a_refused_name_does_not_stop_the_names_after_it() {
    let names: Vec<String> = ["a.exe", "b.exe", "c.exe"].map(str::to_owned).into();
    let mut tried = Vec::new();
    let outcome = exclude_with(&names, false, |name, excluded| {
        tried.push((name.to_owned(), excluded));
        if name == "a.exe" {
            Err(0x8007_0057)
        } else {
            Ok(())
        }
    });
    assert_eq!(
        tried,
        names.iter().map(|n| (n.clone(), true)).collect::<Vec<_>>()
    );
    assert_eq!(
        outcome,
        Outcome::Failed("a.exe: HRESULT 0x80070057".to_owned())
    );
}

#[test]
fn every_refusal_is_reported() {
    let names: Vec<String> = ["a.exe", "b.exe"].map(str::to_owned).into();
    let outcome = exclude_with(&names, true, |_, excluded| {
        assert!(!excluded, "the opt-out removes");
        Err(0x8000_4005)
    });
    assert_eq!(
        outcome,
        Outcome::Failed("a.exe: HRESULT 0x80004005; b.exe: HRESULT 0x80004005".to_owned())
    );
}

#[test]
fn removing_a_name_that_was_never_listed_succeeds() {
    let name = format!("puddle-no-dump-unlisted-{}.exe", std::process::id());
    assert!(!listed(&name), "the name starts unlisted");
    assert_eq!(exclude(std::slice::from_ref(&name), true), Outcome::Allowed);
    assert!(!listed(&name));
}

#[test]
fn probe_wer_return_values() {
    let name = format!("puddle-no-dump-probe-{}.exe", std::process::id());
    let del = Command::new("reg").args(["delete", LIST, "/f"]).output().unwrap();
    let key_gone = (del.status.code(), String::from_utf8_lossy(&del.stderr).into_owned());
    let r = [
        ("remove absent, key deleted", set_excluded(&name, false)),
        ("add", set_excluded(&name, true)),
        ("remove absent other name, key exists", set_excluded("puddle-no-dump-other.exe", false)),
        ("remove present", set_excluded(&name, false)),
        ("remove again, key exists but empty", set_excluded(&name, false)),
    ];
    panic!("PROBE {key_gone:?} {r:#x?}");
}
