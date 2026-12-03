// SPDX-License-Identifier: AGPL-3.0-or-later
use tokio::io::BufReader;

use super::*;

async fn decode(input: &[u8], body: Body) -> io::Result<Vec<u8>> {
    let mut r = BufReader::new(input);
    let mut decoder = BodyReader::new(body);
    let mut out = Vec::new();
    while let Some(piece) = decoder.next(&mut r).await? {
        out.extend_from_slice(&piece);
    }
    Ok(out)
}

#[tokio::test]
async fn length_and_chunked_bodies_decode_and_leave_the_next_request() {
    assert_eq!(
        decode(b"hello world", Body::Length(5)).await.unwrap(),
        b"hello"
    );
    assert_eq!(decode(b"", Body::None).await.unwrap(), b"");
    let chunked = b"3;ext=1\r\nabc\r\n2\r\nde\r\n0\r\nx-trailer: 1\r\n\r\nGET / HTTP/1.1\r\n";
    let mut r = BufReader::new(&chunked[..]);
    let mut decoder = BodyReader::new(Body::Chunked);
    let mut out = Vec::new();
    while let Some(piece) = decoder.next(&mut r).await.unwrap() {
        out.extend_from_slice(&piece);
    }
    assert_eq!(out, b"abcde");
    let mut rest = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut r, &mut rest)
        .await
        .unwrap();
    assert_eq!(rest, "GET / HTTP/1.1\r\n");
}

#[tokio::test]
async fn broken_framing_is_an_error() {
    for (input, body) in [
        (&b"abc"[..], Body::Length(5)),
        (b"zz\r\nabc\r\n0\r\n\r\n", Body::Chunked),
        (b"3\r\nabcXX0\r\n\r\n", Body::Chunked),
        (b"3\r\nab", Body::Chunked),
        (b"ffffffffffffffffff\r\n", Body::Chunked),
        (b"0\r\n", Body::Chunked),
    ] {
        assert!(decode(input, body).await.is_err(), "{input:?}");
    }
}

#[tokio::test]
async fn a_large_body_is_handed_on_in_pieces_of_64_kib() {
    let input = vec![7u8; 200 * 1024];
    let mut r = BufReader::with_capacity(256 * 1024, &input[..]);
    let mut decoder = BodyReader::new(Body::Length(input.len() as u64));
    let mut sizes = Vec::new();
    while let Some(piece) = decoder.next(&mut r).await.unwrap() {
        sizes.push(piece.len());
    }
    assert_eq!(sizes, [64 * 1024, 64 * 1024, 64 * 1024, 8 * 1024]);
}

/// Trailers of exactly 64 KiB (the blank line counted) are accepted, one byte more is not.
#[tokio::test]
async fn trailers_are_accepted_up_to_64_kib_and_no_further() {
    let trailers = |extra: usize| {
        let mut input = b"0\r\n".to_vec();
        for _ in 0..511 {
            input.extend_from_slice(b"x-a: ");
            input.extend(std::iter::repeat_n(b'a', 121));
            input.extend_from_slice(b"\r\n");
        }
        input.extend_from_slice(b"x-a: ");
        input.extend(std::iter::repeat_n(b'a', 119 + extra));
        input.extend_from_slice(b"\r\n\r\n");
        input
    };
    assert!(decode(&trailers(0), Body::Chunked).await.is_ok());
    assert!(decode(&trailers(1), Body::Chunked).await.is_err());
}

/// One trailer line may be 8 KiB with its line ending, no longer.
#[tokio::test]
async fn a_trailer_line_is_accepted_up_to_8_kib_and_no_further() {
    let trailer = |value_len: usize| {
        let mut input = b"0\r\nx-a: ".to_vec();
        input.extend(std::iter::repeat_n(b'a', value_len));
        input.extend_from_slice(b"\r\n\r\n");
        input
    };
    // "x-a: " is 5 bytes and the line ending 2, so 8185 value bytes make an 8192-byte line.
    assert!(decode(&trailer(8185), Body::Chunked).await.is_ok());
    assert!(decode(&trailer(8186), Body::Chunked).await.is_err());
}

#[tokio::test]
async fn a_chunk_may_end_in_a_bare_line_feed() {
    let input = b"3\nabc\n2\r\nde\n0\n\n";
    assert_eq!(decode(input, Body::Chunked).await.unwrap(), b"abcde");
}

#[tokio::test]
async fn a_channel_body_reports_the_end_of_the_stream_only_when_it_is_over() {
    let (empty, _tx, _abort) = ChannelBody::new(Body::None);
    assert!(empty.is_end_stream());

    let (mut open, tx, _abort) = ChannelBody::new(Body::Length(2));
    assert!(!open.is_end_stream());
    tx.send(Bytes::from_static(b"hi")).await.unwrap();
    drop(tx);
    let frame = std::future::poll_fn(|cx| Pin::new(&mut open).poll_frame(cx)).await;
    assert!(frame.unwrap().unwrap().is_data());
    assert!(!open.is_end_stream(), "the end has not been polled yet");
    assert!(
        std::future::poll_fn(|cx| Pin::new(&mut open).poll_frame(cx))
            .await
            .is_none()
    );
    assert!(open.is_end_stream());

    let (done, _tx, _abort) = ChannelBody::prefetched(Bytes::new());
    assert!(done.is_end_stream());
    let (pending, _tx, _abort) = ChannelBody::prefetched(Bytes::from_static(b"x"));
    assert!(!pending.is_end_stream());
}

#[tokio::test]
async fn endless_trailers_are_cut_off() {
    let mut input = b"0\r\n".to_vec();
    for _ in 0..10_000 {
        input.extend_from_slice(b"x-a: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n");
    }
    assert!(decode(&input, Body::Chunked).await.is_err());
}

/// A failed pump leaves the sender open, so the caller can mark the body cut off before the
/// channel closes: a closed channel with the flag still clear reads as a complete body.
#[tokio::test]
async fn a_failed_pump_leaves_the_channel_open_for_the_caller_to_abort_first() {
    let (_body, tx, _abort) = ChannelBody::new(Body::Length(10));
    let mut reader = BufReader::new(&b"abc"[..]);
    let result = pump(&mut reader, Body::Length(10), &tx, Duration::from_secs(1)).await;
    assert!(result.is_err());
    assert!(!tx.is_closed(), "the receiver is still there");
    let (mut body, tx, abort) = ChannelBody::new(Body::Length(10));
    drop(tx);
    abort.abort();
    let frame = std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
    assert!(
        matches!(frame, Some(Err(_))),
        "an aborted body ends in an error"
    );
}

#[tokio::test(start_paused = true)]
async fn an_upload_to_an_upstream_that_stops_reading_times_out() {
    // A channel of one that nobody drains: the second piece has nowhere to go.
    let (tx, _rx) = mpsc::channel::<Bytes>(1);
    let input = b"3\r\nabc\r\n3\r\ndef\r\n3\r\nghi\r\n0\r\n\r\n";
    let mut reader = BufReader::new(&input[..]);
    let err = pump(&mut reader, Body::Chunked, &tx, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
}
