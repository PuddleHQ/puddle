// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_store::UserId;
use puddle_types::WorkspaceId;

use super::*;

fn body(bytes: &[u8]) -> UploadStream {
    futures_util::stream::iter([Ok(bytes.to_vec())]).boxed()
}

#[tokio::test]
async fn no_uploads_says_it_is_not_built() {
    let ws = OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new("w").unwrap());
    let err = NoUploads
        .upload(&ws, "/a".into(), "b".into(), 1, body(b"x"))
        .await
        .unwrap_err();
    assert!(matches!(err, UploadServiceError::Unavailable(_)));
}

#[tokio::test]
async fn the_fake_numbers_a_taken_name() {
    let ws = OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new("w").unwrap());
    let fake = FakeUploads::new();
    let one = fake
        .upload(&ws, DEFAULT_FOLDER.into(), "a.txt".into(), 1, body(b"1"))
        .await
        .unwrap();
    let two = fake
        .upload(&ws, DEFAULT_FOLDER.into(), "a.txt".into(), 1, body(b"2"))
        .await
        .unwrap();
    assert_eq!(one.path, "/workspace/uploads/a.txt");
    assert_eq!(two.path, "/workspace/uploads/a (1).txt");
}

fn ws(name: &str) -> OwnedWorkspace {
    OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new(name).unwrap())
}

#[tokio::test]
async fn the_fake_keeps_what_it_stored_and_refuses_a_stopped_workspace() {
    let fake = FakeUploads::new();
    let one = ws("one");
    let two = ws("two");
    fake.stop(two.id());
    let stored = fake
        .upload(&one, "/f".into(), "a".into(), 2, body(b"hi"))
        .await
        .unwrap();
    assert_eq!(stored.path, "/f/a");
    assert_eq!(
        fake.files(),
        vec![(one.id().clone(), "/f/a".into(), b"hi".to_vec())]
    );
    let err = fake
        .upload(&two, "/f".into(), "a".into(), 2, body(b"hi"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        UploadServiceError::NotRunning("the workspace is not running".into())
    );
    assert_eq!(fake.files().len(), 1);
}

#[tokio::test]
async fn the_fake_refuses_each_bad_name_or_folder_alone() {
    let fake = FakeUploads::new();
    let w = ws("w");
    for (folder, name) in [
        ("/f", ""),
        ("/f", "a/b"),
        ("f", "a"),
        ("f", ""),
        ("f", "a/b"),
    ] {
        let err = fake
            .upload(&w, folder.into(), name.into(), 1, body(b"x"))
            .await
            .unwrap_err();
        assert!(
            matches!(err, UploadServiceError::Invalid(_)),
            "{folder:?} {name:?}"
        );
    }
    assert!(fake.files().is_empty());
}

#[tokio::test]
async fn the_fake_numbers_a_taken_name_like_the_agent_does() {
    let fake = FakeUploads::new();
    let w = ws("w");
    let mut paths = Vec::new();
    for name in [
        "a.txt", "a.txt", "a.txt", "Makefile", "Makefile", ".env", ".env",
    ] {
        let one = fake
            .upload(&w, "/f/".into(), name.into(), 1, body(b"x"))
            .await
            .unwrap();
        paths.push(one.path);
    }
    assert_eq!(
        paths,
        [
            "/f/a.txt",
            "/f/a (1).txt",
            "/f/a (2).txt",
            "/f/Makefile",
            "/f/Makefile (1)",
            "/f/.env",
            "/f/.env (1)"
        ]
    );
}

#[tokio::test]
async fn the_fake_refuses_a_body_that_is_not_the_announced_size() {
    let fake = FakeUploads::new();
    let w = ws("w");
    for size in [1, 3] {
        let err = fake
            .upload(&w, "/f".into(), "a".into(), size, body(b"ab"))
            .await
            .unwrap_err();
        assert!(matches!(err, UploadServiceError::Invalid(_)));
    }
}
