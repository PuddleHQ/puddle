// SPDX-License-Identifier: AGPL-3.0-or-later
// The agent runs only in the Linux guest, and its requests carry guest paths (a folder starts with
// `/`): a Windows temp folder is not one, so these tests have nothing to say there.
#![cfg(unix)]
use puddle_agent_proto::forward::read_line_exact;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

use super::*;

/// Runs [`serve`] against a duplex stream: the host's end is returned, with the serving task.
fn start() -> (DuplexStream, tokio::task::JoinHandle<()>) {
    let (host, agent) = tokio::io::duplex(1 << 20);
    (host, tokio::spawn(serve(agent)))
}

/// Sends `request` and `bytes` and returns the last reply.
async fn upload(folder: &Path, name: &str, size: u64, bytes: &[u8]) -> UploadReply {
    let (mut host, serving) = start();
    let request = UploadRequest::new(folder.to_str().unwrap(), name, size);
    host.write_all(&request.to_line()).await.unwrap();
    let first =
        UploadReply::from_line(&read_line_exact(&mut host, MAX_LINE).await.unwrap()).unwrap();
    if first != UploadReply::Ready {
        serving.await.unwrap();
        return first;
    }
    host.write_all(bytes).await.unwrap();
    let last =
        UploadReply::from_line(&read_line_exact(&mut host, MAX_LINE).await.unwrap()).unwrap();
    serving.await.unwrap();
    last
}

#[tokio::test]
async fn a_file_lands_in_a_new_folder_with_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("up/loads");
    let reply = upload(&folder, "a.txt", 5, b"hello").await;
    let path = folder.join("a.txt");
    assert_eq!(
        reply,
        UploadReply::Stored {
            path: path.to_string_lossy().into_owned()
        }
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    let left: Vec<_> = std::fs::read_dir(&folder).unwrap().collect();
    assert_eq!(left.len(), 1, "a hidden file was left behind");
}

#[tokio::test]
async fn a_taken_name_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), b"mine").unwrap();
    std::fs::write(dir.path().join("a (1).txt"), b"mine too").unwrap();
    let reply = upload(dir.path(), "a.txt", 3, b"new").await;
    let path = dir.path().join("a (2).txt");
    assert_eq!(
        reply,
        UploadReply::Stored {
            path: path.to_string_lossy().into_owned()
        }
    );
    assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"mine");
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[tokio::test]
async fn a_name_that_is_a_path_is_refused_before_any_byte_is_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let reply = upload(dir.path(), "../x", 1, b"x").await;
    assert!(matches!(reply, UploadReply::Refused { .. }), "{reply:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_stream_that_ends_early_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut host, serving) = start();
    let request = UploadRequest::new(dir.path().to_str().unwrap(), "a.txt", 10);
    host.write_all(&request.to_line()).await.unwrap();
    read_line_exact(&mut host, MAX_LINE).await.unwrap();
    host.write_all(b"half").await.unwrap();
    host.shutdown().await.unwrap();
    let mut rest = Vec::new();
    host.read_to_end(&mut rest).await.unwrap();
    serving.await.unwrap();
    assert!(
        String::from_utf8_lossy(&rest).contains("refused"),
        "{rest:?}"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_request_that_is_not_json_is_refused() {
    let (mut host, serving) = start();
    host.write_all(b"hello\n").await.unwrap();
    let reply =
        UploadReply::from_line(&read_line_exact(&mut host, MAX_LINE).await.unwrap()).unwrap();
    serving.await.unwrap();
    assert!(matches!(reply, UploadReply::Refused { .. }));
}

#[tokio::test]
async fn a_folder_under_a_file_is_refused_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f"), b"").unwrap();
    let reply = upload(&dir.path().join("f/sub"), "a", 1, b"x").await;
    assert!(matches!(reply, UploadReply::Refused { .. }), "{reply:?}");
}

#[tokio::test]
async fn a_stream_that_closes_before_sending_a_request_gets_no_reply_and_stores_nothing() {
    let (mut host, serving) = start();
    host.shutdown().await.unwrap();
    let mut answer = Vec::new();
    host.read_to_end(&mut answer).await.unwrap();
    serving.await.unwrap();
    assert_eq!(answer, b"");
}

#[tokio::test]
async fn a_folder_that_is_a_dangling_link_is_refused_as_unwritable() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("gone");
    std::os::unix::fs::symlink(dir.path().join("nowhere"), &folder).unwrap();
    let reply = upload(&folder, "a", 1, b"x").await;
    assert!(
        matches!(&reply, UploadReply::Refused { reason } if reason.contains("cannot be written")),
        "{reply:?}"
    );
}

#[tokio::test]
async fn a_folder_under_a_dangling_link_is_refused_as_not_made() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("gone");
    std::os::unix::fs::symlink(dir.path().join("nowhere"), &link).unwrap();
    let reply = upload(&link.join("sub"), "a", 1, b"x").await;
    assert!(
        matches!(&reply, UploadReply::Refused { reason } if reason.contains("could not be made")),
        "{reply:?}"
    );
}

#[tokio::test]
async fn a_taken_longest_name_is_refused_because_a_numbered_one_is_too_long() {
    let dir = tempfile::tempdir().unwrap();
    let name = "a".repeat(255);
    std::fs::write(dir.path().join(&name), b"mine").unwrap();
    let reply = upload(dir.path(), &name, 1, b"x").await;
    assert!(
        matches!(&reply, UploadReply::Refused { reason } if reason.contains("could not be put in place")),
        "{reply:?}"
    );
    assert_eq!(std::fs::read(dir.path().join(&name)).unwrap(), b"mine");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn a_name_taken_with_every_number_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..=MAX_CLASHES {
        std::fs::write(dir.path().join(unique_name("a", n)), b"").unwrap();
    }
    let reply = upload(dir.path(), "a", 1, b"x").await;
    assert_eq!(
        reply,
        UploadReply::refused("the folder holds too many files with this name")
    );
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        usize::try_from(MAX_CLASHES).unwrap() + 1,
        "nothing was added"
    );
}
