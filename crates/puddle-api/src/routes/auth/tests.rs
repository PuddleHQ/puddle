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
