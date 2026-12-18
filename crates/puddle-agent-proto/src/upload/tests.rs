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

#[test]
fn a_refusal_names_what_is_wrong() {
    let why = |name: &str| check_name(name).unwrap_err().0;
    assert_eq!(why(""), "the file has no name");
    assert_eq!(why("."), "a file cannot be named . or ..");
    assert_eq!(why(".."), "a file cannot be named . or ..");
    assert_eq!(
        why(&"x".repeat(256)),
        "the file's name is longer than 255 bytes"
    );
    assert_eq!(why("a/b"), "a file's name is one part: it has no / or \\");
    assert_eq!(why("a\nb"), "the file's name has a control character");
    assert_eq!(why("a."), "the file's name ends in a space or a dot");
    assert_eq!(why("a "), "the file's name ends in a space or a dot");
}

#[test]
fn a_name_of_255_bytes_is_accepted_and_one_more_refused() {
    assert_eq!(check_name(&"x".repeat(MAX_NAME_BYTES)), Ok(()));
    assert!(check_name(&"x".repeat(MAX_NAME_BYTES + 1)).is_err());
    let bytes = "é".repeat(127);
    assert_eq!(bytes.len(), 254);
    assert_eq!(check_name(&bytes), Ok(()));
    assert!(check_name(&format!("{bytes}é")).is_err());
}

#[test]
fn a_folder_of_1024_bytes_is_accepted_and_one_more_refused() {
    let part = "x".repeat(MAX_NAME_BYTES);
    let exact = format!("/{part}/{part}/{part}/{part}");
    assert_eq!(exact.len(), MAX_FOLDER_BYTES);
    assert_eq!(clean_folder(&exact), Ok(exact.clone()));
    let over = format!("{exact}/");
    assert_eq!(over.len(), MAX_FOLDER_BYTES + 1);
    assert_eq!(
        clean_folder(&over).unwrap_err().0,
        "the folder's path is longer than 1024 bytes"
    );
}

#[test]
fn a_folder_part_of_255_bytes_is_accepted_and_one_more_refused() {
    let ok = format!("/{}", "x".repeat(MAX_NAME_BYTES));
    assert_eq!(clean_folder(&ok), Ok(ok.clone()));
    let over = format!("/{}", "x".repeat(MAX_NAME_BYTES + 1));
    assert_eq!(
        clean_folder(&over).unwrap_err().0,
        "a part of the folder's path is longer than 255 bytes"
    );
}

#[test]
fn a_folder_refusal_names_what_is_wrong() {
    let why = |folder: &str| clean_folder(folder).unwrap_err().0;
    assert_eq!(why("a"), "the folder is a full path that starts with /");
    assert_eq!(
        why("/a\\b"),
        "the folder's path has a control character or a \\"
    );
    assert_eq!(why("/a/../b"), "the folder's path has a . or .. part");
    assert_eq!(why("/a/./b"), "the folder's path has a . or .. part");
    assert_eq!(why("//"), "the folder is not the root of the disk");
}

#[test]
fn a_file_of_exactly_the_limit_is_accepted_and_one_byte_more_refused() {
    let at = UploadRequest::new("/w", "a", MAX_FILE_BYTES);
    let checked = at.checked();
    assert_eq!(checked, Ok(at));
    let over = UploadRequest::new("/w", "a", MAX_FILE_BYTES + 1);
    assert_eq!(
        over.checked().unwrap_err().0,
        "the file is larger than 4 GiB"
    );
}

#[tokio::test]
async fn a_refusal_after_a_failed_write_is_the_agents_reason_and_nothing_else_is() {
    let err = io::Error::other("broken pipe");
    let reply = |r: &UploadReply| r.to_line();
    let mut refused = &reply(&UploadReply::refused("disk full"))[..];
    let got = refusal_after(&mut refused, &err).await;
    assert!(
        matches!(got, UploadError::Refused(ref why) if why == "disk full"),
        "{got:?}"
    );
    let mut ready = &reply(&UploadReply::Ready)[..];
    let got = refusal_after(&mut ready, &err).await;
    assert!(
        matches!(got, UploadError::Io(ref why) if why == "broken pipe"),
        "{got:?}"
    );
    let mut empty = &b""[..];
    let got = refusal_after(&mut empty, &err).await;
    assert!(
        matches!(got, UploadError::Io(ref why) if why == "broken pipe"),
        "{got:?}"
    );
}

#[test]
fn a_failed_open_reads_as_the_upload_error_of_the_same_kind() {
    use std::time::Duration;

    use crate::forward::OpenError;

    let got = UploadError::from(OpenError::Disconnected);
    assert!(matches!(got, UploadError::Disconnected), "{got:?}");
    let got = UploadError::from(OpenError::Timeout(Duration::from_secs(3)));
    assert!(
        matches!(got, UploadError::Timeout(after) if after == Duration::from_secs(3)),
        "{got:?}"
    );
    let got = UploadError::from(OpenError::Refused("no such folder".into()));
    assert!(
        matches!(got, UploadError::Refused(ref why) if why == "no such folder"),
        "{got:?}"
    );
    let got = UploadError::from(OpenError::Io("reset".into()));
    assert!(
        matches!(got, UploadError::Io(ref why) if why == "reset"),
        "{got:?}"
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
