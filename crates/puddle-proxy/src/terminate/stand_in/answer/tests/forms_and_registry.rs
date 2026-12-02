// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[test]
fn every_form_of_a_real_value_comes_back_as_the_stand_in_in_the_same_form() {
    let scrubber = scrubber();
    let cases: Vec<(String, String)> = vec![
        (REAL_GH.to_owned(), GH.to_owned()),
        (REAL_ODD.to_owned(), ODD.to_owned()),
        // A whole URL component, either hex case, and a form's `+`.
        (
            "a%2Fb%20c%2Bd%22e%5Cf%3Cg%3E%26%C3%A9%3Dk".to_owned(),
            ODD.to_owned(),
        ),
        (
            "a%2fb%20c%2bd%22e%5cf%3cg%3e%26%c3%a9%3dk".to_owned(),
            ODD.to_owned(),
        ),
        (
            "a%2Fb+c%2Bd%22e%5Cf%3Cg%3E%26%C3%A9%3Dk".to_owned(),
            ODD.to_owned(),
        ),
        // JSON: plain, `\/`, ASCII-only, HTML-safe.
        (r#"a/b c+d\"e\\f<g>&é=k"#.to_owned(), ODD.to_owned()),
        (r#"a\/b c+d\"e\\f<g>&é=k"#.to_owned(), ODD.to_owned()),
        (r#"a/b c+d\"e\\f<g>&é=k"#.to_owned(), ODD.to_owned()),
        (r#"a/b c+d\"e\\f<g>&é=k"#.to_owned(), ODD.to_owned()),
        // base64 in both alphabets, with and without padding.
        (STANDARD.encode(REAL_ODD), STANDARD.encode(ODD)),
        (
            URL_SAFE_NO_PAD.encode(REAL_ODD),
            URL_SAFE_NO_PAD.encode(ODD),
        ),
        (STANDARD.encode(REAL_GH), STANDARD.encode(GH)),
    ];
    for (form, expected) in cases {
        let body = format!("<p>echo: {form} end</p>");
        assert_eq!(
            text(&whole(&scrubber, body.as_bytes())),
            format!("<p>echo: {expected} end</p>"),
            "{form}"
        );
    }
}

#[test]
fn the_value_inside_longer_base64_cuts_the_answer_off_before_it() {
    let scrubber = scrubber();
    let cores = base64_cores(REAL_GH);
    for lead in ["", "x", "xy", "x-access-token:"] {
        let blob = STANDARD.encode(format!("{lead}{REAL_GH}:tail"));
        if lead.len() % 3 == 0 {
            // At the first alignment the value's own base64 is in the text: it is replaced (the
            // text no longer decodes to what it was, but holds no real value).
            let out = whole(&scrubber, blob.as_bytes());
            assert!(
                !cores
                    .iter()
                    .any(|core| out.windows(core.len()).any(|w| w == &core[..]))
            );
            continue;
        }
        let body = format!("{{\"authorization\":\"Basic {blob}\"}}");
        let notes = ScrubNotes::default();
        let mut out = Vec::new();
        let cut = scrubber.run(body.as_bytes(), true, &mut out, &notes);
        assert!(cut.is_err(), "{lead:?}");
        assert!(notes.withheld());
        assert!(
            body.as_bytes().starts_with(&out),
            "only what came before it"
        );
        assert!(!text(&out).contains(&blob[blob.len() / 2..]));
    }
    // A real value too short for its core to be told from other base64 is not looked for there.
    let registry = StandIns::new();
    registry
        .insert(entry(
            StandInOrigin::Secret,
            "PIN",
            "puddle-secret-PIN-00000000000000000000000000000001",
            "4711abc",
            &["api.github.com"],
        ))
        .unwrap();
    let short = registry.answer_scrubber(&host("api.github.com")).unwrap();
    let blob = STANDARD.encode("xy4711abcdef");
    assert_eq!(whole(&short, blob.as_bytes()), blob.as_bytes());
}

#[test]
fn only_a_tail_that_could_become_a_form_waits_for_the_next_piece() {
    let scrubber = scrubber();
    let notes = ScrubNotes::default();
    let mut out = Vec::new();
    // An event of a stream goes out whole.
    let event = b"data: {\"delta\":\"hello\"}\n\n";
    assert_eq!(
        scrubber.run(event, false, &mut out, &notes).unwrap(),
        event.len()
    );
    assert_eq!(out, event);
    // The start of a real value waits; the rest does not.
    out.clear();
    let piece = b"data: ghp_real";
    let used = scrubber.run(piece, false, &mut out, &notes).unwrap();
    assert_eq!(&piece[..used], b"data: ");
    // So does a value split across pieces: it is found whole.
    assert_eq!(
        text(&stream(&scrubber, &[b"token=ghp_re", b"alReal", b"Real1111;"]).unwrap()),
        format!("token={GH};")
    );
}

#[test]
fn only_the_stand_ins_for_the_host_are_looked_for() {
    let registry = registry();
    assert!(registry.answer_scrubber(&host("example.com")).is_none());
    assert!(!registry.scrubs_answers_from(&host("example.com")));
    assert!(registry.scrubs_answers_from(&host("odd.example.com")));
    let odd = registry.answer_scrubber(&host("odd.example.com")).unwrap();
    let body = format!("{REAL_GH} {REAL_ODD}");
    assert_eq!(
        text(&whole(&odd, body.as_bytes())),
        format!("{REAL_GH} {ODD}")
    );
    // A query or path secret is put back too: it is placed elsewhere, but the host saw it.
    let placed = StandIns::new();
    placed
        .insert(
            entry(
                StandInOrigin::Secret,
                "BOT",
                GH,
                REAL_GH,
                &["api.github.com"],
            )
            .placed(Placement::Path),
        )
        .unwrap();
    let scrubber = placed.answer_scrubber(&host("api.github.com")).unwrap();
    assert_eq!(text(&whole(&scrubber, REAL_GH.as_bytes())), GH);
}

#[test]
fn a_change_to_the_registry_applies_to_the_next_answer() {
    let registry = registry();
    let to = host("api.github.com");
    let first = registry.answer_scrubber(&to).unwrap();
    assert!(
        Arc::ptr_eq(&first, &registry.answer_scrubber(&to).unwrap()),
        "made once"
    );
    let refreshed = "ghp_refreshedRefreshed22";
    registry.set_real(GH, SecretValue::new(refreshed)).unwrap();
    let now = registry.answer_scrubber(&to).unwrap();
    assert_eq!(text(&whole(&now, refreshed.as_bytes())), GH);
    assert!(registry.remove(GH));
    let now = registry.answer_scrubber(&to).unwrap();
    assert_eq!(text(&whole(&now, refreshed.as_bytes())), refreshed);
    assert!(registry.remove(ODD));
    assert!(registry.answer_scrubber(&to).is_none());
}

#[test]
fn a_stand_in_with_the_tokens_shape_keeps_the_bodys_length() {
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
    let login = registry.answer_scrubber(&host("api.github.com")).unwrap();
    assert!(login.same_length);
    assert!(!scrubber().same_length, "a generic stand-in is longer");
    let body = format!("{{\"token\":\"{REAL_LOGIN}\"}}");
    let out = whole(&login, body.as_bytes());
    assert_eq!(out.len(), body.len());
    assert_eq!(text(&out), format!("{{\"token\":\"{LOGIN}\"}}"));
}

#[test]
fn answer_headers_get_the_stand_in_back_also_in_cookies_redirects_and_basic() {
    let scrubber = scrubber();
    let notes = ScrubNotes::default();
    let mut headers = HeaderMap::new();
    headers.append(
        "set-cookie",
        format!("t={REAL_GH}; Path=/; Secure").parse().unwrap(),
    );
    headers.append(
        "location",
        format!("https://api.github.com/cb?token={REAL_GH}")
            .parse()
            .unwrap(),
    );
    headers.append(
        "x-echo",
        format!("Basic {}", STANDARD.encode(format!("git:{REAL_GH}")))
            .parse()
            .unwrap(),
    );
    headers.append(
        "x-blob",
        STANDARD.encode(format!("x{REAL_GH}tail")).parse().unwrap(),
    );
    headers.append("x-plain", "nothing".parse().unwrap());
    scrubber.scrub_headers(&mut headers, &notes);
    assert_eq!(headers["set-cookie"], format!("t={GH}; Path=/; Secure"));
    assert_eq!(
        headers["location"],
        format!("https://api.github.com/cb?token={GH}")
    );
    assert_eq!(
        headers["x-echo"],
        format!("Basic {}", STANDARD.encode(format!("git:{GH}")))
    );
    assert_eq!(
        headers["x-blob"], "",
        "cannot be replaced, so it is emptied"
    );
    assert_eq!(headers["x-plain"], "nothing");
    assert_eq!(notes.ids(), ["stand-in:secret:GH_TOKEN"]);
    assert!(notes.withheld());
}
