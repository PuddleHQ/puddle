// SPDX-License-Identifier: AGPL-3.0-or-later
//! The pin list reader the build script shares (`puddle-runtime/build/digests.rs`), as `release-pins`
//! includes it: the build's refusals (`Lines::Required`) and the targets it skips.
use crate::digests::{Expected, Lines, expected};

const HASH: &str = "1111111111111111111111111111111111111111111111111111111111111111";

#[test]
fn a_target_the_pin_list_does_not_cover_expects_nothing() {
    assert_eq!(
        expected("", "1.2.3-puddle.4", "macos", "aarch64", Lines::Required).unwrap(),
        Expected::default()
    );
}

#[test]
fn a_missing_line_is_an_error_only_when_it_is_required() {
    let required = expected("", "1.2.3-puddle.4", "windows", "x86_64", Lines::Required);
    let err = required.unwrap_err();
    assert!(
        err.contains("msb-windows-x86_64.exe") && err.contains("v1.2.3-puddle.4"),
        "{err}"
    );
    let optional = expected("", "1.2.3-puddle.4", "windows", "x86_64", Lines::Optional).unwrap();
    assert_eq!(optional, Expected::default());
}

#[test]
fn a_linux_tag_without_a_firmware_version_is_refused_when_required() {
    let pins = format!(
        "v1.2.3-puddle.4 msb-linux-x86_64 {HASH}\nv1.2.3-puddle.4 libkrunfw-linux-x86_64.so {HASH}\n"
    );
    let err = expected(&pins, "1.2.3-puddle.4", "linux", "x86_64", Lines::Required).unwrap_err();
    assert!(err.contains("libkrunfw-linux-version"), "{err}");
    let got = expected(&pins, "1.2.3-puddle.4", "linux", "x86_64", Lines::Optional).unwrap();
    assert_eq!(got.firmware_version, None);
}

#[test]
fn a_firmware_version_that_is_not_a_dotted_number_is_refused() {
    let pins = format!(
        "v1.2.3-puddle.4 msb-linux-x86_64 {HASH}\nv1.2.3-puddle.4 libkrunfw-linux-x86_64.so {HASH}\n\
         v1.2.3-puddle.4 libkrunfw-linux-version 5..1\n"
    );
    let err = expected(&pins, "1.2.3-puddle.4", "linux", "x86_64", Lines::Optional).unwrap_err();
    assert!(err.contains("not a dotted number"), "{err}");
}
