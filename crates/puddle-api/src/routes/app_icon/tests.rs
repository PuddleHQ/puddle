// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_refused_image_is_the_clients_mistake_but_an_icon_that_cannot_be_written_is_ours() {
    let refused = refuse(&IconError::TooSmall(10, 10));
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let broken = refuse(&IconError::Encode("no room".to_owned()));
    assert_eq!(broken.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
