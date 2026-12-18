// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GuestLink::upload` against a fake agent that follows the upload stream's lines.

use super::link::Reaching;
use super::*;
use std::io;

use crate::upload::{UploadError, UploadReply, UploadRequest};

/// Runs a fake agent that answers `ready`, reads `size` bytes and answers `last`. The bytes it
/// read go down the returned channel.
async fn upload_link(last: UploadReply) -> (GuestLink, mpsc::UnboundedReceiver<Vec<u8>>, Harness) {
    upload_link_answering(UploadReply::Ready, last).await
}

/// [`upload_link`] whose agent answers the request with `answer`; any answer but `ready` ends the
/// stream there, before a byte is read.
async fn upload_link_answering(
    answer: UploadReply,
    last: UploadReply,
) -> (GuestLink, mpsc::UnboundedReceiver<Vec<u8>>, Harness) {
    let reach = Arc::new(Reach::default());
    let mut h = start_handler(
        Arc::new(Reaching(Arc::clone(&reach))),
        HostConfig::default(),
    );
    let mut c = h.control_stream().await;
    send(&mut c, &AgentMessage::hello()).await;
    let link = eventually("the handler gets the link at hello", WAIT, || {
        reach.link.lock().unwrap().clone()
    })
    .await;
    let mut inbound = std::mem::replace(&mut h.inbound, mpsc::unbounded_channel().1);
    let (seen, bytes) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let _control = c;
        while let Some(mut stream) = inbound.recv().await {
            let (answer, last) = (answer.clone(), last.clone());
            let seen = seen.clone();
            tokio::spawn(async move {
                let preamble = read_line_exact(&mut stream, MAX_PREAMBLE).await.unwrap();
                assert_eq!(parse_preamble(&preamble), Ok((StreamKind::Upload, 1)));
                let first = read_line_exact(&mut stream, crate::upload::MAX_LINE)
                    .await
                    .unwrap();
                let request = UploadRequest::from_line(&first).unwrap();
                stream.write_all(&answer.to_line()).await.unwrap();
                if !matches!(answer, UploadReply::Ready) {
                    return;
                }
                let mut body = vec![0u8; usize::try_from(request.size).unwrap()];
                stream.read_exact(&mut body).await.unwrap();
                seen.send(body).unwrap();
                stream.write_all(&last.to_line()).await.unwrap();
                let mut rest = Vec::new();
                let _ = stream.read_to_end(&mut rest).await;
            });
        }
    });
    (link, bytes, h)
}

fn pieces(parts: &[&[u8]]) -> impl futures_util::Stream<Item = io::Result<Vec<u8>>> + Unpin {
    futures_util::stream::iter(
        parts
            .iter()
            .map(|p| Ok(p.to_vec()))
            .collect::<Vec<io::Result<Vec<u8>>>>(),
    )
}

#[tokio::test]
async fn upload_returns_the_path_the_agent_answered_and_sends_every_byte_in_order() {
    let stored = UploadReply::Stored {
        path: "/workspace/uploads/a (1).txt".into(),
    };
    let (link, mut bytes, _h) = upload_link(stored).await;
    let request = UploadRequest::new("/workspace/uploads", "a.txt", 4);
    let path = link.upload(&request, pieces(&[b"ab", b"cd"])).await;
    assert_eq!(path.unwrap(), "/workspace/uploads/a (1).txt");
    assert_eq!(bytes.recv().await.unwrap(), b"abcd");
}

#[tokio::test]
async fn upload_takes_one_piece_of_exactly_the_size() {
    let stored = UploadReply::Stored {
        path: "/w/a".into(),
    };
    let (link, mut bytes, _h) = upload_link(stored).await;
    let request = UploadRequest::new("/w", "a", 3);
    assert_eq!(
        link.upload(&request, pieces(&[b"xyz"])).await.unwrap(),
        "/w/a"
    );
    assert_eq!(bytes.recv().await.unwrap(), b"xyz");
}

#[tokio::test]
async fn upload_refuses_a_piece_that_passes_the_size_and_says_how_far() {
    let stored = UploadReply::Stored {
        path: "/w/a".into(),
    };
    let (link, _bytes, _h) = upload_link(stored).await;
    let request = UploadRequest::new("/w", "a", 3);
    let err = link
        .upload(&request, pieces(&[b"ab", b"cd"]))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            UploadError::SizeMismatch {
                announced: 3,
                got: 4
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn upload_refuses_a_body_shorter_than_announced_and_says_how_short() {
    let stored = UploadReply::Stored {
        path: "/w/a".into(),
    };
    let (link, _bytes, _h) = upload_link(stored).await;
    let request = UploadRequest::new("/w", "a", 5);
    let err = link
        .upload(&request, pieces(&[b"ab", b"c"]))
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            UploadError::SizeMismatch {
                announced: 5,
                got: 3
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn upload_reports_the_agents_refusal_after_the_bytes() {
    let (link, _bytes, _h) = upload_link(UploadReply::refused("disk full")).await;
    let request = UploadRequest::new("/w", "a", 1);
    let err = link.upload(&request, pieces(&[b"x"])).await.unwrap_err();
    assert!(
        matches!(&err, UploadError::Refused(why) if why == "disk full"),
        "{err:?}"
    );
}

#[tokio::test]
async fn upload_reports_a_second_ready_as_an_unreadable_answer() {
    let (link, _bytes, _h) = upload_link(UploadReply::Ready).await;
    let request = UploadRequest::new("/w", "a", 1);
    let err = link.upload(&request, pieces(&[b"x"])).await.unwrap_err();
    assert!(matches!(err, UploadError::Io(_)), "{err:?}");
}

#[tokio::test]
async fn upload_reports_a_refusal_of_the_request_before_any_byte_is_sent() {
    let (link, mut bytes, _h) =
        upload_link_answering(UploadReply::refused("no such folder"), UploadReply::Ready).await;
    let request = UploadRequest::new("/w", "a", 1);
    let err = link.upload(&request, pieces(&[b"x"])).await.unwrap_err();
    assert!(
        matches!(&err, UploadError::Refused(why) if why == "no such folder"),
        "{err:?}"
    );
    assert!(bytes.try_recv().is_err(), "the agent read no body");
}

#[tokio::test]
async fn upload_reports_a_file_stored_before_any_byte_was_sent_as_an_unreadable_answer() {
    let stored = UploadReply::Stored {
        path: "/w/a".into(),
    };
    let (link, _bytes, _h) = upload_link_answering(stored, UploadReply::Ready).await;
    let request = UploadRequest::new("/w", "a", 1);
    let err = link.upload(&request, pieces(&[b"x"])).await.unwrap_err();
    assert!(
        matches!(&err, UploadError::Io(why) if why == "the agent stored a file nobody sent"),
        "{err:?}"
    );
}
