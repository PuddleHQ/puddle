// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn without_a_check_there_is_nothing_to_retry() {
    assert_eq!(NoCredentialStore.retry(), None);
}
