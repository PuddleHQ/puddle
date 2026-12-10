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
