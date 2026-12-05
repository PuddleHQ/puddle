// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn encoded_answers_are_decoded_scrubbed_and_sent_plain() {
    let plain = format!("{{\"echo\":\"Bearer {REAL_GH} done\"}}");
    let expected = format!("{{\"echo\":\"Bearer {GH} done\"}}");
    let zstd = zstd::stream::encode_all(plain.as_bytes(), 3).unwrap();
    for (encoding, body) in [
        ("gzip", gzip(plain.as_bytes())),
        ("x-gzip", gzip(plain.as_bytes())),
        ("deflate", zlib(plain.as_bytes())),
        ("deflate", raw_deflate(plain.as_bytes())),
        ("br", BROTLI.to_vec()),
        ("zstd", zstd),
        ("identity", plain.clone().into_bytes()),
    ] {
        let (headers, body) = answer(Some(encoding), body, false).await.unwrap();
        assert_eq!(text(&body.unwrap()), expected, "{encoding}");
        if encoding == "identity" {
            // A body in hand is scrubbed whole and keeps an exact length.
            assert_eq!(headers["content-length"], expected.len().to_string());
        } else {
            assert!(headers.get("content-encoding").is_none(), "{encoding}");
            assert!(headers.get("content-length").is_none(), "{encoding}");
        }
    }
    // Two gzip members in a row are one body.
    let mut two = gzip(b"first ");
    two.extend(gzip(REAL_GH.as_bytes()));
    let (_, body) = answer(Some("gzip"), two, false).await.unwrap();
    assert_eq!(text(&body.unwrap()), format!("first {GH}"));
}

#[tokio::test]
async fn every_content_encoding_line_counts_not_only_the_first() {
    let plain = format!("{{\"echo\":\"Bearer {REAL_GH} done\"}}");
    let expected = format!("{{\"echo\":\"Bearer {GH} done\"}}");
    for lines in [
        ["identity", "gzip"],
        ["", "gzip"],
        ["gzip", "identity"],
        ["gzip", ""],
    ] {
        let (headers, body) = answer_lines(&lines, gzip(plain.as_bytes()), false)
            .await
            .unwrap();
        assert_eq!(text(&body.unwrap()), expected, "{lines:?}");
        assert!(headers.get("content-encoding").is_none(), "{lines:?}");
    }
    // Two codings on two lines are two codings in a row, refused as they are on one line.
    for lines in [["gzip", "br"], ["gzip", "gzip"], ["identity", "compress"]] {
        let refused = answer_lines(&lines, gzip(plain.as_bytes()), false).await;
        assert_eq!(refused.err(), Some(NotScrubbed::Encoding), "{lines:?}");
    }
}

/// The answer an HTTP/1.1 client reads from a server that writes `head` and then `body` in one
/// chunk, as `Transfer-Encoding` must end in `chunked`.
async fn chunked_answer_from_the_wire(head: &str, body: &[u8]) -> Response<AnswerBody> {
    use hyper_util::rt::TokioIo;
    use tokio::io::AsyncWriteExt as _;
    let (client_end, mut server_end) = tokio::io::duplex(1 << 20);
    let mut wire = format!("HTTP/1.1 200 OK\r\n{head}\r\n{:x}\r\n", body.len()).into_bytes();
    wire.extend_from_slice(body);
    wire.extend_from_slice(b"\r\n0\r\n\r\n");
    tokio::spawn(async move {
        // The client must have sent its request before an answer comes.
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tokio::io::AsyncReadExt::read_exact(&mut server_end, &mut byte)
                .await
                .unwrap();
            request.push(byte[0]);
        }
        server_end.write_all(&wire).await.unwrap();
        // Held open until the client is done reading.
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut server_end, &mut request).await;
    });
    let (mut sender, connection) = hyper::client::conn::http1::handshake::<
        _,
        http_body_util::Empty<Bytes>,
    >(TokioIo::new(client_end))
    .await
    .unwrap();
    tokio::spawn(connection);
    let response = sender
        .send_request(
            ::http::Request::get("/")
                .body(http_body_util::Empty::new())
                .unwrap(),
        )
        .await
        .unwrap();
    response.map(AnswerBody::Streaming)
}

#[tokio::test]
async fn a_transfer_coding_the_client_library_leaves_in_place_is_decoded_too() {
    let plain = format!("{{\"echo\":\"Bearer {REAL_GH} done\"}}");
    let expected = format!("{{\"echo\":\"Bearer {GH} done\"}}");
    let packed = gzip(plain.as_bytes());
    for head in [
        "transfer-encoding: gzip, chunked\r\n",
        "transfer-encoding: gzip\r\ntransfer-encoding: chunked\r\n",
    ] {
        let response = chunked_answer_from_the_wire(head, &packed).await;
        let notes = Arc::new(ScrubNotes::default());
        let scrubbed = scrub_answer(
            &registry(),
            response,
            &host("api.github.com"),
            false,
            &notes,
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let (parts, body) = scrubbed.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        assert_eq!(text(&body), expected, "{head:?}");
        assert!(parts.headers.get("transfer-encoding").is_none(), "{head:?}");
    }
    // A transfer coding on top of a content coding is two codings in a row.
    let response = chunked_answer_from_the_wire(
        "content-encoding: gzip\r\ntransfer-encoding: gzip, chunked\r\n",
        &gzip(&packed),
    )
    .await;
    let notes = Arc::new(ScrubNotes::default());
    let refused = scrub_answer(
        &registry(),
        response,
        &host("api.github.com"),
        false,
        &notes,
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(refused.err(), Some(NotScrubbed::Encoding));
}

#[tokio::test]
async fn an_answer_in_an_encoding_puddle_does_not_read_is_refused() {
    for encoding in ["compress", "gzip, br", "dcz", "\u{7f}"] {
        let Ok(value) = HeaderValue::from_str(encoding) else {
            continue;
        };
        let response = Response::builder()
            .header("content-encoding", value)
            .body(AnswerBody::Buffered(Some(Bytes::from_static(b"x"))))
            .unwrap();
        let notes = Arc::new(ScrubNotes::default());
        let refused = scrub_answer(
            &registry(),
            response,
            &host("api.github.com"),
            false,
            &notes,
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(refused.err(), Some(NotScrubbed::Encoding), "{encoding}");
    }
    // An answer without a body has nothing to decode.
    let (headers, _) = answer(Some("compress"), Vec::new(), true).await.unwrap();
    assert_eq!(headers["content-encoding"], "compress");
    // A broken encoding ends the body with an error, never with what could not be read.
    let (_, body) = answer(Some("gzip"), b"not gzip at all".to_vec(), false)
        .await
        .unwrap();
    assert!(body.unwrap_err().contains("could not be decoded"));
}

#[tokio::test]
async fn a_body_in_hand_keeps_an_exact_length_and_one_that_must_be_cut_off_fails() {
    let (headers, body) = answer(None, b"nothing secret".to_vec(), false)
        .await
        .unwrap();
    assert_eq!(body.unwrap(), b"nothing secret");
    assert_eq!(
        headers["content-length"], "14",
        "a body in hand keeps an exact length"
    );
    let blob = STANDARD.encode(format!("x{REAL_GH}tail")).into_bytes();
    let (_, body) = answer(None, blob, false).await.unwrap();
    assert!(body.unwrap_err().contains("cannot replace"));
}

#[test]
fn accept_encoding_is_limited_to_what_puddle_decodes() {
    let limited = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_ENCODING, value.parse().unwrap());
        limit_accept_encoding(&mut headers);
        headers
            .get(header::ACCEPT_ENCODING)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    assert_eq!(
        limited("gzip, deflate, br, zstd").as_deref(),
        Some("gzip, deflate, br, zstd")
    );
    assert_eq!(
        limited("dcb, br;q=1.0, compress, *;q=0.1").as_deref(),
        Some("br;q=1.0")
    );
    assert_eq!(limited("compress, *"), None);
    let mut none = HeaderMap::new();
    limit_accept_encoding(&mut none);
    assert!(none.is_empty());
}
