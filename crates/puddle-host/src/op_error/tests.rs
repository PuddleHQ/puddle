// SPDX-License-Identifier: AGPL-3.0-or-later
use super::MissingPart;

#[test]
fn the_missing_part_is_named_from_the_parts_the_entry_has() {
    assert_eq!(MissingPart::of(false, true), MissingPart::Ssh);
    assert_eq!(MissingPart::of(true, false), MissingPart::Guest);
    assert_eq!(MissingPart::of(false, false), MissingPart::Both);
}
