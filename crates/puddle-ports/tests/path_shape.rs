// SPDX-License-Identifier: AGPL-3.0-or-later
//! A guest path is absolute on Linux; the same check on a Windows host says otherwise.

#[test]
fn a_unix_path_is_absolute() {
    assert!(std::path::Path::new("/srv/workspace").is_absolute());
}
