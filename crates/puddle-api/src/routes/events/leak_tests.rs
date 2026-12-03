// SPDX-License-Identifier: AGPL-3.0-or-later
use super::{KEPT, planted_leak};

#[test]
fn every_connect_keeps_a_four_mebibyte_buffer_of_ones() {
    let before = KEPT.lock().unwrap().len();
    planted_leak();
    let kept = KEPT.lock().unwrap();
    assert_eq!(kept.len(), before + 1);
    let buffer = kept.last().unwrap();
    assert_eq!(buffer.len(), 4_194_304);
    assert!(buffer.iter().all(|b| *b == 1));
}
