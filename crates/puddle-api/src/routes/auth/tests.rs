// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn only_a_refusal_of_the_session_drops_the_cookie() {
    assert!(drops_cookie(StatusCode::UNAUTHORIZED));
    assert!(drops_cookie(StatusCode::FORBIDDEN));
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        assert!(!drops_cookie(status), "{status}");
    }
}

#[test]
fn the_refresh_cookie_lasts_as_long_as_the_device_is_kept_thirty_days() {
    let cookie = session_cookie("the-refresh-token");
    let text = cookie.to_str().unwrap();
    assert!(text.contains("the-refresh-token; Path=/; "), "{text}");
    assert!(text.contains("; Max-Age=2592000; "), "{text}");
}
