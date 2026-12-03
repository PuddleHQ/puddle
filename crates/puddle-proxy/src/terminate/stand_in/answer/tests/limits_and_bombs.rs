// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[tokio::test]
async fn an_answer_that_has_no_body_by_its_status_is_passed_on_as_it_is() {
    for status in [100, 204, 304] {
        let (_, body) = answered(&registry(), status, None, REAL_GH.as_bytes().to_vec())
            .await
            .into_parts();
        let got = body.collect().await.unwrap().to_bytes();
        assert_eq!(&got[..], REAL_GH.as_bytes(), "status {status}");
    }
}

/// A body that holds a real value inside longer base64, which cannot be replaced: the answer is
/// cut off and goes the streaming way.
fn withheld_body() -> Vec<u8> {
    let mut input = vec![0xff_u8];
    input.extend_from_slice(REAL_LOGIN.as_bytes());
    input.push(0xff);
    STANDARD_NO_PAD.encode(&input).into_bytes()
}

fn same_length_registry() -> StandIns {
    let registry = StandIns::new();
    registry
        .insert(entry(
            StandInOrigin::CapturedLogin,
            "github-access",
            LOGIN,
            REAL_LOGIN,
            &["api.github.com"],
        ))
        .unwrap();
    registry
}

#[tokio::test]
async fn an_answer_that_streams_keeps_a_length_only_when_it_stays_the_same() {
    for (registry, kept) in [(same_length_registry(), true), (registry(), false)] {
        let body = if kept {
            withheld_body()
        } else {
            {
                let mut input = vec![0xff_u8];
                input.extend_from_slice(REAL_GH.as_bytes());
                input.push(0xff);
                STANDARD_NO_PAD.encode(&input).into_bytes()
            }
        };
        let (parts, _) = answered(&registry, 200, None, body).await.into_parts();
        assert_eq!(parts.headers.contains_key("content-length"), kept);
    }
    // A decoded answer never keeps the length of the encoded one.
    let (parts, _) = answered(&same_length_registry(), 200, Some("gzip"), gzip(b"{}"))
        .await
        .into_parts();
    assert!(!parts.headers.contains_key("content-length"));
    assert!(!parts.headers.contains_key("content-encoding"));
}

#[tokio::test]
async fn a_scrubbed_body_says_what_it_knows_of_its_end_and_size() {
    use http_body_util::BodyExt as _;
    // Not decoded and the same length: the size of what is inside.
    let cut = withheld_body();
    let length = cut.len() as u64;
    let (_, body) = answered(&same_length_registry(), 200, None, cut)
        .await
        .into_parts();
    assert_eq!(body.size_hint().exact(), Some(length));
    // Decoded: nothing is known of the size, even when the lengths are the same.
    let (_, mut body) = answered(
        &same_length_registry(),
        200,
        Some("gzip"),
        gzip(b"{\"a\":1}"),
    )
    .await
    .into_parts();
    assert_eq!(body.size_hint().upper(), None);
    assert!(!body.is_end_stream());
    let mut data = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.unwrap();
        if let Some(bytes) = frame.data_ref() {
            assert!(!bytes.is_empty(), "no empty frame between the pieces");
            data += 1;
        }
    }
    assert_eq!(data, 1);
    assert!(body.is_end_stream());
}

/// `size` zero bytes, compressed in each coding Puddle reads that the tests can produce.
fn bombs(size: usize) -> Vec<(&'static str, Vec<u8>)> {
    let zeros = vec![0_u8; size];
    vec![
        ("gzip", gzip(&zeros)),
        ("deflate", zlib(&zeros)),
        ("deflate", raw_deflate(&zeros)),
        ("br", brotli_pack(&zeros)),
        ("zstd", zstd::stream::encode_all(&zeros[..], 3).unwrap()),
    ]
}

#[test]
fn a_frame_that_inflates_past_the_limit_stops_decoding_there() {
    const LIMIT: usize = 1024 * 1024;
    for (encoding, packed) in bombs(48 * LIMIT) {
        assert!(packed.len() < LIMIT, "{encoding}: {}", packed.len());
        let mut decoder = Decoder::for_codings(encoding).unwrap().unwrap();
        let mut out = Zeroizing::new(Vec::new());
        let pushed = decoder.push(&packed, &mut out, LIMIT).unwrap();
        assert_eq!(pushed, Pushed::Full, "{encoding}");
        // The decoder's own write size is all it may run over by.
        assert!(
            (LIMIT..=LIMIT + 256 * 1024).contains(&out.len()),
            "{encoding}: {}",
            out.len()
        );
        // It is spent: nothing more comes out, and the end gives no more either.
        assert_eq!(
            decoder.push(&packed, &mut out, LIMIT).unwrap(),
            Pushed::Full
        );
    }
}

#[test]
fn no_room_left_stops_before_a_piece_that_would_add_nothing() {
    // A gzip header decodes to no bytes, so only the room check can say `Full` for it.
    let packed = gzip(b"payload");
    let mut decoder = Decoder::for_codings("gzip").unwrap().unwrap();
    let mut out = Zeroizing::new(Vec::new());
    assert_eq!(
        decoder.push(&packed[..10], &mut out, 0).unwrap(),
        Pushed::Full
    );
    assert!(out.is_empty());
}

#[test]
fn a_frame_under_the_limit_decodes_whole_in_every_coding() {
    let plain = format!("{{\"echo\":\"Bearer {REAL_GH} done\"}}");
    let zstd = zstd::stream::encode_all(plain.as_bytes(), 3).unwrap();
    for (encoding, packed) in [
        ("gzip", gzip(plain.as_bytes())),
        ("deflate", zlib(plain.as_bytes())),
        ("deflate", raw_deflate(plain.as_bytes())),
        ("br", BROTLI.to_vec()),
        ("zstd", zstd),
    ] {
        let mut decoder = Decoder::for_codings(encoding).unwrap().unwrap();
        let mut out = Zeroizing::new(Vec::new());
        assert_eq!(
            decoder.push(&packed, &mut out, 1 << 20).unwrap(),
            Pushed::All
        );
        decoder.finish(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out.to_vec()).unwrap(),
            plain,
            "{encoding}"
        );
    }
}

/// The sizes of the data frames of the scrubbed answer, or the error that ended it.
async fn scrubbed_frames(encoding: &str, body: Vec<u8>) -> Result<Vec<usize>, String> {
    let response = answered(&registry(), 200, Some(encoding), body).await;
    let mut body = response.into_body();
    let mut sizes = Vec::new();
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => {
                if let Ok(data) = frame.into_data() {
                    sizes.push(data.len());
                }
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok(sizes)
}

#[tokio::test]
async fn a_frame_that_inflates_a_lot_reaches_the_guest_in_bounded_pieces() {
    // A step of `DECODE_STEP` input bytes inflates to about 4 MiB at most (deflate gives at best
    // 1032 to 1), so this is several steps. Scrubbing runs at a few MB/s in a debug build: a bigger
    // body took the test over its 120 s limit on one loaded CPU (nightly stress, 2026-12-03).
    const SIZE: usize = 5 * 1024 * 1024;
    let zeros = vec![0_u8; SIZE];
    // Only the codings that inflate lazily are packed: packing brotli and zstd as well was wasted
    // work, and their steps are covered below.
    for (encoding, packed) in [
        ("gzip", gzip(&zeros)),
        ("deflate", zlib(&zeros)),
        ("deflate", raw_deflate(&zeros)),
    ] {
        let sizes = scrubbed_frames(encoding, packed).await.unwrap();
        assert_eq!(
            sizes.iter().sum::<usize>(),
            SIZE,
            "{encoding}: nothing is lost"
        );
        let largest = sizes.iter().max().copied().unwrap_or_default();
        assert!(
            largest <= MAX_DECODED_STEP,
            "{encoding}: a frame of {largest} bytes"
        );
        // One step of input inflates to 1032 times its size at most (deflate's best ratio), far
        // under `MAX_DECODED_STEP`: a frame past that means a step took more than `DECODE_STEP`.
        assert!(
            largest <= DECODE_STEP * 1032,
            "{encoding}: a frame of {largest} bytes"
        );
        assert!(sizes.len() > 1, "{encoding}: {} frames", sizes.len());
    }
}

#[tokio::test]
async fn a_step_that_inflates_past_the_step_limit_ends_the_answer_with_an_error() {
    let zstd = zstd::stream::encode_all(&vec![0_u8; 3 * MAX_DECODED_STEP][..], 3).unwrap();
    assert!(
        zstd.len() <= DECODE_STEP,
        "one step of the input: {}",
        zstd.len()
    );
    let err = scrubbed_frames("zstd", zstd).await.unwrap_err();
    assert!(err.contains("inflates too far"), "{err}");
}

#[tokio::test]
async fn a_brotli_step_that_inflates_past_the_step_limit_ends_the_answer_with_an_error() {
    let packed = brotli_pack(&vec![0_u8; 3 * MAX_DECODED_STEP]);
    assert!(
        packed.len() <= DECODE_STEP,
        "one step of the input: {}",
        packed.len()
    );
    let err = scrubbed_frames("br", packed).await.unwrap_err();
    assert!(err.contains("inflates too far"), "{err}");
}

#[test]
fn the_limit_counts_what_this_call_adds_not_what_the_caller_already_holds() {
    const LIMIT: usize = 1024 * 1024;
    for (encoding, packed) in bombs(8 * LIMIT) {
        let mut decoder = Decoder::for_codings(encoding).unwrap().unwrap();
        let mut out = Zeroizing::new(vec![1_u8; 4 * LIMIT]);
        assert_eq!(
            decoder.push(&packed, &mut out, LIMIT).unwrap(),
            Pushed::Full,
            "{encoding}"
        );
        let added = out.len() - 4 * LIMIT;
        assert!(
            (LIMIT..=LIMIT + 256 * 1024).contains(&added),
            "{encoding}: {added}"
        );
    }
}

#[test]
fn a_body_that_stops_short_fails_at_its_end_in_the_codings_that_can_tell() {
    let plain = vec![b'x'; 50_000];
    for (encoding, whole) in [
        ("gzip", gzip(&plain)),
        ("deflate", zlib(&plain)),
        ("deflate", raw_deflate(&plain)),
    ] {
        let mut decoder = Decoder::for_codings(encoding).unwrap().unwrap();
        let mut out = Zeroizing::new(Vec::new());
        let cut = whole.len() - 4;
        decoder.push(&whole[..cut], &mut out, 1 << 20).unwrap();
        assert!(decoder.finish(&mut out).is_err(), "{encoding} cut short");
        let mut decoder = Decoder::for_codings(encoding).unwrap().unwrap();
        let mut out = Zeroizing::new(Vec::new());
        decoder.push(&whole, &mut out, 1 << 20).unwrap();
        decoder.finish(&mut out).unwrap();
        assert_eq!(*out, plain, "{encoding}");
    }
}

#[tokio::test]
async fn a_plain_body_is_passed_on_in_the_frames_it_came_in() {
    let body = ScrubBody {
        inner: AnswerBody::Buffered(Some(Bytes::from(vec![b'a'; 100_000]))),
        scrubber: scrubber(),
        queued: Bytes::new(),
        decoder: None,
        held: Zeroizing::new(Vec::new()),
        notes: Arc::new(ScrubNotes::default()),
        trailers: None,
        ended: false,
    };
    let mut body = body;
    let mut sizes = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame.unwrap().into_data() {
            sizes.push(data.len());
        }
    }
    // The scrubber keeps the last byte back until the end; nothing else splits the body.
    assert_eq!(sizes, [99_999, 1]);
}

#[test]
fn a_body_that_ends_inside_a_real_value_is_cut_off_not_flushed() {
    let scrubber = scrubber();
    // Half of the value at the very end of the body: the guest must not get that half.
    let half = &REAL_GH.as_bytes()[..REAL_GH.len() - 6];
    let mut body = b"echo: ".to_vec();
    body.extend_from_slice(half);
    assert!(stream(&scrubber, &[&body]).is_err(), "one piece");
    assert!(
        stream(&scrubber, &[b"echo: ", &half[..8], &half[8..]]).is_err(),
        "pieces"
    );
    let notes = ScrubNotes::default();
    assert!(scrubber.scrub_whole(&body, &notes).is_err(), "whole");
    assert!(notes.withheld());
}

#[test]
fn a_short_tail_that_starts_a_value_is_ordinary_text_at_the_end_of_a_body() {
    let scrubber = scrubber();
    // "ghp_" is public, and a body that ends in "g" is common.
    for tail in ["g", "ghp_", "ghp_r"] {
        let body = format!("a thing{tail}");
        assert_eq!(text(&whole(&scrubber, body.as_bytes())), body, "{tail}");
    }
}
