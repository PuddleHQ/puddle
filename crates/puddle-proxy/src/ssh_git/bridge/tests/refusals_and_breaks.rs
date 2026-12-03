// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn a_refusal_puddle_gave_reaches_the_guest_in_its_own_words() {
    let mut host = Host2::answering([Reply::Status(
        StatusCode::FORBIDDEN,
        "\npuddle: Blocked this push: bound.test/acme/web is not in this workspace's allowed repositories for push\n",
    )]);
    let (out, result) = session(&mut host, &command(GitService::Receive, None), b"").await;
    assert_eq!(out, "");
    assert_eq!(
        result.unwrap_err().message,
        "Blocked this push: bound.test/acme/web is not in this workspace's allowed repositories for push"
    );
}

#[tokio::test]
async fn a_refusal_from_the_host_names_its_status_and_the_repository() {
    let mut host = Host2::answering([Reply::Status(StatusCode::NOT_FOUND, "Repository not found")]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"").await;
    assert_eq!(
        result.unwrap_err().message,
        "the Git host answered 404 Not Found for bound.test/acme/web.git"
    );
    // A refusal on a later request, the same way.
    let mut host = Host2::answering([
        Reply::Ok(b"000eversion 2\n0000"),
        Reply::Status(StatusCode::UNAUTHORIZED, ""),
    ]);
    let (_, result) = session(
        &mut host,
        &command(GitService::Upload, Some("version=2")),
        b"0014command=ls-refs\n0000",
    )
    .await;
    assert_eq!(
        result.unwrap_err().message,
        "the Git host answered 401 Unauthorized for bound.test/acme/web.git"
    );
}

#[tokio::test]
async fn a_refusal_body_up_to_the_limit_is_read_for_puddles_words_and_a_longer_one_is_not() {
    static EXACT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static OVER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let exact = EXACT.get_or_init(|| format!("puddle: no\n{}", " ".repeat(REFUSAL_BYTES - 11)));
    let over = OVER.get_or_init(|| format!("{exact} "));
    assert_eq!(exact.len(), REFUSAL_BYTES);
    let mut host = Host2::answering([Reply::Status(StatusCode::FORBIDDEN, exact)]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"").await;
    assert_eq!(result.unwrap_err().message, "no");
    let mut host = Host2::answering([Reply::Status(StatusCode::FORBIDDEN, over)]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"").await;
    assert_eq!(
        result.unwrap_err().message,
        "the Git host answered 403 Forbidden for bound.test/acme/web.git"
    );
}

#[tokio::test]
async fn only_the_start_of_a_long_refusal_is_read() {
    struct Endless(Option<UpBody>);
    impl SmartHttp for Endless {
        fn send(
            &mut self,
            _: http::Request<UpBody>,
        ) -> BoxFuture<'_, Result<http::Response<UpBody>, GitSshFailure>> {
            let body = self.0.take().unwrap();
            Box::pin(async move {
                Ok(http::Response::builder()
                    .status(StatusCode::BAD_GATEWAY)
                    .body(body)
                    .unwrap())
            })
        }
    }

    // A refusal body that never ends: the bridge stops after its limit instead of reading on.
    let endless = futures_util::stream::repeat_with(|| {
        Ok::<_, BoxError>(http_body::Frame::data(Bytes::from_static(&[b'x'; 1024])))
    });
    let mut host = Endless(Some(StreamBody::new(endless).boxed_unsync()));
    let (mut guest, mut ours) = tokio::io::duplex(1 << 16);
    guest.shutdown().await.unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        carry(&mut host, &command(GitService::Upload, None), &mut ours),
    )
    .await
    .expect("the bridge read an endless refusal to its end");
    assert_eq!(
        result.unwrap_err().message,
        "the Git host answered 502 Bad Gateway for bound.test/acme/web.git"
    );
}

#[tokio::test]
async fn an_answer_that_breaks_off_or_a_host_that_cannot_be_reached_is_a_failure() {
    let mut host = Host2::answering([Reply::Broken(b"000eversion 2\n")]);
    let (out, result) = session(
        &mut host,
        &command(GitService::Upload, Some("version=2")),
        b"",
    )
    .await;
    assert_eq!(
        out, "000eversion 2\n",
        "what came before the break is passed on"
    );
    assert!(
        result
            .unwrap_err()
            .message
            .starts_with("the answer from the Git host broke off: connection reset"),
    );
    let mut host = Host2::answering([Reply::Fail("bound.test cannot be reached")]);
    let (_, result) = session(&mut host, &command(GitService::Upload, None), b"").await;
    assert_eq!(result.unwrap_err().message, "bound.test cannot be reached");
}

#[tokio::test]
async fn an_advertisement_too_short_to_hold_the_service_line_is_passed_on_as_it_is() {
    let mut host = Host2::answering([Reply::Ok(b"00")]);
    let (out, result) = session(&mut host, &command(GitService::Upload, None), b"").await;
    result.unwrap();
    assert_eq!(out, "00");
}

#[tokio::test]
async fn a_guest_that_is_gone_ends_the_command() {
    let mut host = Host2::answering([Reply::Ok(ADVERT_V0)]);
    let (guest, mut ours) = tokio::io::duplex(16);
    drop(guest);
    let failure = carry(&mut host, &command(GitService::Upload, None), &mut ours)
        .await
        .unwrap_err();
    assert!(
        failure
            .message
            .starts_with("the guest's side of the channel closed"),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_pack_that_breaks_off_is_not_sent_as_a_complete_body() {
    /// A guest stream whose read fails once the commands are read.
    struct Failing {
        input: io::Cursor<Vec<u8>>,
    }
    impl AsyncRead for Failing {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let pos = usize::try_from(self.input.position()).unwrap();
            let rest = self.input.get_ref().len() - pos;
            if rest == 0 {
                return Poll::Ready(Err(io::Error::other("cut")));
            }
            let n = rest.min(buf.remaining());
            let start = pos;
            buf.put_slice(&self.input.get_ref()[start..start + n]);
            self.input.set_position(u64::try_from(start + n).unwrap());
            Poll::Ready(Ok(()))
        }
    }
    impl AsyncWrite for Failing {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    /// Answers the advertisement, then reads the push body and says how it ended.
    struct Reading(usize);
    impl SmartHttp for Reading {
        fn send(
            &mut self,
            request: http::Request<UpBody>,
        ) -> BoxFuture<'_, Result<http::Response<UpBody>, GitSshFailure>> {
            self.0 += 1;
            let first = self.0 == 1;
            Box::pin(async move {
                if first {
                    return Ok(http::Response::new(bytes_body(Bytes::from_static(
                        ADVERT_PUSH,
                    ))));
                }
                let ended = match request.into_body().collect().await {
                    Ok(_) => "complete",
                    Err(_) => "cut off",
                };
                Err(GitSshFailure::new(ended))
            })
        }
    }
    let commands = format!("{}0000", pkt(&format!("{OLD} {NEW} refs/heads/main\n")));
    let mut io = Failing {
        input: io::Cursor::new(commands.into_bytes()),
    };
    let failure = carry(
        &mut Reading(0),
        &command(GitService::Receive, None),
        &mut io,
    )
    .await
    .unwrap_err();
    assert_eq!(failure.message, "cut off");
}

#[tokio::test]
async fn a_request_the_bridge_cannot_build_is_a_failure_and_never_sent() {
    let mut host = Host2::default();
    let mut bad = command(GitService::Upload, None);
    bad.path = "/acme/we b.git".to_owned();
    let (_, result) = session(&mut host, &bad, b"").await;
    assert!(
        result
            .unwrap_err()
            .message
            .starts_with("the request for /acme/we b.git/info/refs"),
    );
    assert!(host.seen.is_empty());
}

#[test]
fn version_2_is_spoken_only_when_the_client_names_it() {
    assert!(speaks_v2(&command(GitService::Upload, Some("version=2"))));
    assert!(speaks_v2(&command(
        GitService::Upload,
        Some("version=1:version=2")
    )));
    assert!(!speaks_v2(&command(GitService::Upload, Some("version=1"))));
    assert!(!speaks_v2(&command(GitService::Upload, None)));
}

#[tokio::test]
async fn trailers_in_an_answer_are_not_bytes_for_the_guest() {
    struct Trailing;
    impl SmartHttp for Trailing {
        fn send(
            &mut self,
            _: http::Request<UpBody>,
        ) -> BoxFuture<'_, Result<http::Response<UpBody>, GitSshFailure>> {
            let frames: Vec<Result<http_body::Frame<Bytes>, BoxError>> = vec![
                Ok(http_body::Frame::data(Bytes::from_static(
                    b"000eversion 2\n",
                ))),
                Ok(http_body::Frame::trailers(http::HeaderMap::new())),
                Ok(http_body::Frame::data(Bytes::from_static(b"0000"))),
            ];
            let body = StreamBody::new(futures_util::stream::iter(frames)).boxed_unsync();
            Box::pin(async move { Ok(http::Response::new(body)) })
        }
    }
    let (mut guest, mut ours) = tokio::io::duplex(1 << 16);
    guest.shutdown().await.unwrap();
    carry(
        &mut Trailing,
        &command(GitService::Upload, Some("version=2")),
        &mut ours,
    )
    .await
    .unwrap();
    drop(ours);
    let mut out = Vec::new();
    guest.read_to_end(&mut out).await.unwrap();
    assert_eq!(out, b"000eversion 2\n0000");
}
