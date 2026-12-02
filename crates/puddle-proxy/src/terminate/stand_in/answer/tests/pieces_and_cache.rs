// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

fn piece_strategy() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        Just(REAL_GH.as_bytes().to_vec()),
        Just(REAL_ODD.as_bytes().to_vec()),
        Just(GH.as_bytes().to_vec()),
        Just(STANDARD.encode(REAL_GH).into_bytes()),
        Just(b"a%2Fb%20c%2Bd%22e%5Cf%3Cg%3E%26%C3%A9%3Dk".to_vec()),
        (1..REAL_GH.len()).prop_map(|n| REAL_GH.as_bytes()[..n].to_vec()),
        (1..REAL_GH.len()).prop_map(|n| REAL_GH.as_bytes()[n..].to_vec()),
        proptest::collection::vec(proptest::char::range(' ', '~'), 0..12)
            .prop_map(|chars| chars.into_iter().collect::<String>().into_bytes()),
    ]
}

proptest! {
    #[test]
    fn a_body_split_anywhere_comes_out_as_it_does_whole(
        pieces in proptest::collection::vec(piece_strategy(), 0..12),
        cuts in proptest::collection::vec(any::<prop::sample::Index>(), 0..6),
    ) {
        let scrubber = scrubber();
        let body: Vec<u8> = pieces.concat();
        // A body that ends inside a real value is cut off, however it is split.
        let run = |parts: &[&[u8]]| stream(&scrubber, parts).map_err(|withheld| withheld.0);
        let one = run(&[&body]);
        // Every single split offset.
        for at in 0..=body.len() {
            let (a, b) = body.split_at(at);
            prop_assert_eq!(&run(&[a, b]), &one);
        }
        // Several random cuts.
        let mut offsets: Vec<usize> = cuts.iter().map(|i| i.index(body.len() + 1)).collect();
        offsets.sort_unstable();
        let mut parts = Vec::new();
        let mut from = 0;
        for at in offsets {
            parts.push(&body[from..at]);
            from = at;
        }
        parts.push(&body[from..]);
        prop_assert_eq!(&run(&parts), &one);
        // Nothing real is left.
        if let Ok(one) = &one {
            let out = String::from_utf8_lossy(one);
            prop_assert!(!out.contains(REAL_GH));
            prop_assert!(!out.contains(REAL_ODD));
            prop_assert!(!out.contains(&STANDARD.encode(REAL_GH)));
        }
    }

    #[test]
    fn random_bytes_never_panic_and_change_nothing_without_a_real_value(
        body in proptest::collection::vec(any::<u8>(), 0..400),
        at in any::<prop::sample::Index>(),
    ) {
        let scrubber = scrubber();
        let at = at.index(body.len() + 1);
        let (a, b) = body.split_at(at);
        if let Ok(out) = stream(&scrubber, &[a, b]) {
            prop_assert_eq!(out, body);
        }
    }
}

#[test]
fn a_scrubber_shows_names_never_values_and_the_cache_stays_bounded() {
    let registry = StandIns::new();
    registry
        .insert(entry(
            StandInOrigin::Secret,
            "GH_TOKEN",
            GH,
            REAL_GH,
            &["*.example.com"],
        ))
        .unwrap();
    let shown = format!(
        "{:?}",
        registry.answer_scrubber(&host("a.example.com")).unwrap()
    );
    assert!(
        shown.contains("stand-in:secret:GH_TOKEN") && !shown.contains(REAL_GH),
        "{shown}"
    );
    // More hosts than the cache keeps: it starts over and still answers right.
    for n in 0..=MAX_CACHED_SCRUBBERS {
        let to = host(&format!("h{n}.example.com"));
        assert!(registry.answer_scrubber(&to).is_some());
    }
    // The headers of an answer whose body is not read (a WebSocket upgrade).
    let mut headers = HeaderMap::new();
    headers.insert("x-echo", REAL_GH.parse().unwrap());
    let notes = ScrubNotes::default();
    registry.scrub_answer_headers(&mut headers, &host("a.example.com"), &notes);
    assert_eq!(headers["x-echo"], GH);
    assert_eq!(notes.ids(), ["stand-in:secret:GH_TOKEN"]);
}

#[test]
fn json_escapes_control_characters_as_an_encoder_writes_them() {
    assert_eq!(
        text(&json("a\n\r\tb\u{1}", Json::default())),
        "a\\n\\r\\tb\\u0001"
    );
}

#[tokio::test]
async fn an_empty_deflate_body_is_empty_and_a_cut_one_is_an_error() {
    let (_, body) = answer(Some("deflate"), Vec::new(), false).await.unwrap();
    assert_eq!(body.unwrap(), b"");
    let (_, body) = answer(Some("deflate"), vec![0x78], false).await.unwrap();
    assert!(body.unwrap_err().contains("could not be decoded"));
}

#[test]
fn a_held_answer_that_does_not_arrive_whole_is_a_bad_gateway() {
    let refusal = answer_failed_refusal(&host("api.github.com"));
    assert_eq!(refusal.status, "502 Bad Gateway");
    assert_eq!(refusal.message, "api.github.com did not finish its answer");
}

/// A scrubber for one host from `(name, stand-in, real)` rows, all secrets.
fn scrubber_of(rows: &[(&str, &str, &str)]) -> Arc<Scrubber> {
    let registry = StandIns::new();
    for (name, stand_in, real) in rows {
        registry
            .insert(entry(
                StandInOrigin::Secret,
                name,
                stand_in,
                real,
                &["api.github.com"],
            ))
            .unwrap();
    }
    registry.answer_scrubber(&host("api.github.com")).unwrap()
}

#[test]
fn a_scrubber_made_once_is_kept_while_the_cache_has_room() {
    let registry = registry();
    let first = registry.answer_scrubber(&host("api.github.com")).unwrap();
    let _other = registry.answer_scrubber(&host("odd.example.com")).unwrap();
    let again = registry.answer_scrubber(&host("api.github.com")).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
}

#[test]
fn the_first_stand_in_keeps_a_form_two_values_share() {
    let form = || Zeroizing::new(b"shared".to_vec());
    let mut patterns = Vec::new();
    add(&mut patterns, form(), Some(b"one".to_vec()), 0);
    add(&mut patterns, form(), Some(b"two".to_vec()), 1);
    assert_eq!((patterns.len(), patterns[0].id), (1, 0));
    assert_eq!(patterns[0].put.as_deref(), Some(&b"one"[..]));

    let mut cut = Vec::new();
    add(&mut cut, form(), None, 0);
    add(&mut cut, form(), None, 1);
    assert_eq!(cut[0].id, 0);
    // A replaceable form wins over the same bytes that cannot be replaced.
    add(&mut cut, form(), Some(b"two".to_vec()), 1);
    assert_eq!((cut[0].id, cut[0].put.as_deref()), (1, Some(&b"two"[..])));
}

#[test]
fn json_styles_that_escape_one_thing_are_matched() {
    // Python's default: only what is outside ASCII is written as \uXXXX.
    let accent = scrubber_of(&[("A", GH, "na\u{ef}ve/token-1234567")]);
    assert_eq!(
        text(&whole(&accent, b"x na\\u00efve/token-1234567 y")),
        format!("x {GH} y")
    );
    // Go's default: <, > and & as \uXXXX, but not "/". A "/" tells each style from the one that escapes everything.
    let angle = scrubber_of(&[("A", GH, "a<b>&c/token-1234567")]);
    assert_eq!(
        text(&whole(
            &angle,
            b"x a\\u003cb\\u003e\\u0026c/token-1234567 y"
        )),
        format!("x {GH} y")
    );
}

#[test]
fn base64_cores_need_twelve_bytes_and_sit_at_every_alignment() {
    assert_eq!(base64_cores("12345678901").len(), 0);
    assert_eq!(base64_cores("123456789012").len(), 6);
    let real = "puddle-real-value-1234";
    let cores = base64_cores(real);
    for (which, engine) in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD].into_iter().enumerate() {
        for lead in 0..3_usize {
            // Bytes around the value that are not zero, as in a real document.
            let mut input = vec![0xff_u8; lead];
            input.extend_from_slice(real.as_bytes());
            input.extend_from_slice(&[0xff, 0xff]);
            let encoded = engine.encode(&input).into_bytes();
            let core = &cores[which * 3 + lead];
            // Exactly the characters the value alone decides.
            assert_eq!(
                core.len(),
                8 * (lead + real.len()) / 6 - (8 * lead).div_ceil(6)
            );
            assert!(
                encoded.windows(core.len()).any(|at| at == &core[..]),
                "the core at lead {lead} is not inside the encoding"
            );
        }
    }
}

#[tokio::test]
async fn a_body_is_held_whole_up_to_the_cap_and_refused_over_it() {
    let mut exact = AnswerBody::Buffered(Some(Bytes::from(vec![b'x'; 65_536])));
    let held = hold(&mut exact, Duration::from_secs(5)).await.unwrap();
    assert_eq!(held.len(), 65_536);
    let mut over = AnswerBody::Buffered(Some(Bytes::from(vec![b'x'; 65_537])));
    assert!(hold(&mut over, Duration::from_secs(5)).await.is_err());
}

#[test]
fn a_form_that_is_complete_at_the_end_of_a_piece_is_replaced_at_once() {
    let one = scrubber_of(&[("A", GH, "abc")]);
    let notes = ScrubNotes::default();
    let mut out = Vec::new();
    let used = one.run(b"xxabc", false, &mut out, &notes).unwrap();
    assert_eq!((text(&out), used), (format!("xx{GH}"), 5));
}

#[test]
fn what_follows_a_replaced_form_is_not_held_for_a_form_that_began_inside_it() {
    // "bcd" is the start of "bcde" and sits inside "abc"+"d": after "abc" is replaced,
    // the "d" cannot start a form, so it goes out now.
    let two = scrubber_of(&[("A", GH, "abc"), ("B", ODD, "bcde")]);
    let notes = ScrubNotes::default();
    let mut out = Vec::new();
    let used = two.run(b"abcd", false, &mut out, &notes).unwrap();
    assert_eq!((text(&out), used), (format!("{GH}d"), 4));
}

#[test]
fn nothing_replaced_in_a_whole_input_is_none() {
    let notes = ScrubNotes::default();
    assert!(
        scrubber()
            .scrub_whole(b"nothing here", &notes)
            .unwrap()
            .is_none()
    );
    let changed = scrubber()
        .scrub_whole(REAL_GH.as_bytes(), &notes)
        .unwrap()
        .unwrap();
    assert_eq!(text(&changed), GH);
}

#[tokio::test]
async fn a_raw_deflate_answer_is_not_mistaken_for_zlib_by_half_a_header() {
    // Stored blocks written by hand. First: the low nibble of byte 0 is 8 (a zlib method) but
    // the header check fails. Second: the check passes (0x0117 % 31 == 0) but the nibble is 1.
    let mut nibble = vec![0x08, 0x05, 0x00, 0xfa, 0xff];
    nibble.extend_from_slice(b"hello");
    nibble.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
    let mut check = vec![0x01, 0x17, 0x00, 0xe8, 0xff];
    check.extend_from_slice(b"abcdefghijklmnopqrstuvw");
    for (body, plain) in [(nibble, &b"hello"[..]), (check, b"abcdefghijklmnopqrstuvw")] {
        let (_, got) = answer(Some("deflate"), body, false).await.unwrap();
        assert_eq!(got.unwrap(), plain);
    }
}
