// SPDX-License-Identifier: AGPL-3.0-or-later
use proptest::prelude::*;

use super::*;

#[test]
fn a_taken_name_gets_its_number_before_the_extension() {
    assert_eq!(unique_name("a.txt", 0), "a.txt");
    assert_eq!(unique_name("a.txt", 1), "a (1).txt");
    assert_eq!(unique_name("a.tar.gz", 2), "a.tar (2).gz");
    assert_eq!(unique_name("Makefile", 3), "Makefile (3)");
    assert_eq!(unique_name(".env", 1), ".env (1)");
}

#[test]
fn names_that_are_not_one_path_part_are_refused() {
    for bad in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a\0b",
        "a\nb",
        "trailing.",
        "trailing ",
        "\u{202e}txt",
    ] {
        assert!(check_name(bad).is_err(), "{bad:?} was accepted");
    }
    assert!(check_name(&"x".repeat(256)).is_err());
    for good in [
        "a.txt",
        ".env",
        "my file (1).png",
        "ünï.txt",
        &"x".repeat(255),
    ] {
        assert_eq!(check_name(good), Ok(()), "{good:?}");
    }
}

#[test]
fn folders_are_cleaned_and_dot_parts_refused() {
    assert_eq!(
        clean_folder("/workspace//uploads/"),
        Ok("/workspace/uploads".into())
    );
    for bad in [
        "workspace",
        "",
        "/",
        "//",
        "/a/../b",
        "/a/./b",
        "/a\\b",
        "/a\0",
        &format!("/{}", "x".repeat(1100)),
    ] {
        assert!(clean_folder(bad).is_err(), "{bad:?} was accepted");
    }
}

#[test]
fn a_request_is_checked_as_a_whole_and_round_trips() {
    let request = UploadRequest::new("/workspace//uploads", "a.txt", 5);
    assert_eq!(
        UploadRequest::from_line(&request.to_line()),
        Ok(request.clone())
    );
    assert_eq!(
        request.checked(),
        Ok(UploadRequest::new("/workspace/uploads", "a.txt", 5))
    );
    assert!(UploadRequest::new("/w", "a/b", 1).checked().is_err());
    assert!(
        UploadRequest::new("/w", "a", MAX_FILE_BYTES + 1)
            .checked()
            .is_err()
    );
    assert!(
        UploadRequest::from_line(br#"{"folder":"/w","name":"a","size":1,"mode":"0777"}"#).is_err()
    );
}

#[test]
fn replies_round_trip_and_a_refusal_is_cleaned() {
    for reply in [
        UploadReply::Ready,
        UploadReply::Stored {
            path: "/w/a (1).txt".into(),
        },
        UploadReply::refused("disk full"),
    ] {
        assert_eq!(UploadReply::from_line(&reply.to_line()), Ok(reply));
    }
    assert_eq!(
        UploadReply::refused("bad\u{1b}[2J\u{202e}"),
        UploadReply::Refused {
            reason: "bad[2J".into()
        }
    );
}

proptest! {
    #[test]
    fn a_checked_folder_is_absolute_and_has_no_dot_part(folder in "\\PC{0,40}") {
        if let Ok(clean) = clean_folder(&folder) {
            prop_assert!(clean.starts_with('/'));
            prop_assert!(clean.split('/').skip(1).all(|p| !p.is_empty() && p != "." && p != ".."));
            prop_assert_eq!(clean_folder(&clean), Ok(clean));
        }
    }

    #[test]
    fn a_checked_name_is_never_a_path(name in "\\PC{0,40}") {
        if check_name(&name).is_ok() {
            prop_assert!(!name.contains('/') && name != ".." && name != ".");
        }
    }
}
