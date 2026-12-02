// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

#[test]
fn a_refreshed_value_is_still_scrubbed_for_a_request_that_carried_the_old_one() {
    let registry = registry();
    let to = host("api.github.com");
    let refreshed = "ghp_refreshedRefreshed22";
    registry.set_real(GH, SecretValue::new(refreshed)).unwrap();
    let after = registry.answer_scrubber(&to).unwrap();
    assert_eq!(
        text(&whole(&after, REAL_GH.as_bytes())),
        GH,
        "the old value"
    );
    assert_eq!(
        text(&whole(&after, refreshed.as_bytes())),
        GH,
        "the new one"
    );
    // The memory of old values is bounded, and the newest are kept.
    for n in 0..20 {
        let next = format!("ghp_round{n:02}Round{n:02}Round");
        registry.set_real(GH, SecretValue::new(next)).unwrap();
    }
    let later = registry.answer_scrubber(&to).unwrap();
    assert_eq!(text(&whole(&later, b"ghp_round18Round18Round")), GH);
    assert_eq!(
        text(&whole(&later, refreshed.as_bytes())),
        refreshed,
        "forgotten"
    );
}

#[test]
fn a_range_request_toward_a_scrubbed_host_is_asked_for_whole() {
    let mut headers = HeaderMap::new();
    headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-9"));
    headers.insert(header::IF_RANGE, HeaderValue::from_static("\"tag\""));
    headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    withhold_ranges(&mut headers);
    assert!(headers.get(header::RANGE).is_none());
    assert!(headers.get(header::IF_RANGE).is_none());
    assert!(headers.get(header::ACCEPT).is_some());
}

#[test]
fn a_body_that_ends_in_exactly_the_shortest_cut_form_is_cut_off() {
    let scrubber = scrubber();
    let start = &REAL_GH.as_bytes()[..MIN_CUT_FORM];
    let mut body = b"echo: ".to_vec();
    body.extend_from_slice(start);
    assert!(stream(&scrubber, &[&body]).is_err(), "{MIN_CUT_FORM} bytes");
    let one_less = &REAL_GH.as_bytes()[..MIN_CUT_FORM - 1];
    let mut body = b"echo: ".to_vec();
    body.extend_from_slice(one_less);
    assert_eq!(text(&whole(&scrubber, &body)), text(&body), "one byte less");
}

#[test]
fn a_refreshed_value_keeps_exactly_the_last_eight_old_ones_scrubbed() {
    let registry = registry();
    let to = host("api.github.com");
    let old = |n: usize| format!("ghp_old{n:02}Old{n:02}Old{n:02}");
    for n in 0..9 {
        registry.set_real(GH, SecretValue::new(old(n))).unwrap();
    }
    // Nine refreshes: the value before the first is forgotten, the next eight are kept (and
    // the ninth is the current one).
    let scrubber = registry.answer_scrubber(&to).unwrap();
    assert_eq!(
        text(&whole(&scrubber, REAL_GH.as_bytes())),
        REAL_GH,
        "forgotten"
    );
    for n in 0..9 {
        assert_eq!(text(&whole(&scrubber, old(n).as_bytes())), GH, "{n}");
    }
}
