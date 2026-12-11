// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::{PendingId, RuleId};

use crate::terminals::{EndReason, TerminalEnd};

use super::*;

#[test]
fn ports_refusals_map_to_the_status_a_client_can_act_on() {
    for (err, status) in [
        (
            PortsServiceError::Unavailable("x".into()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            PortsServiceError::NotRunning("x".into()),
            StatusCode::CONFLICT,
        ),
        (PortsServiceError::Taken("x".into()), StatusCode::CONFLICT),
        (
            PortsServiceError::Invalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            PortsServiceError::NotForwarded("x".into()),
            StatusCode::NOT_FOUND,
        ),
        (
            PortsServiceError::Failed("the pinned forwards could not be saved".into()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ] {
        assert_eq!(ApiError::from(err.clone()).status(), status, "{err}");
    }
}

#[test]
fn store_errors_map_to_client_statuses() {
    let cases = [
        (
            StoreError::UnknownPending(PendingId::from_stored(1)),
            StatusCode::NOT_FOUND,
        ),
        (
            StoreError::UnknownRule(RuleId::from_stored(1)),
            StatusCode::NOT_FOUND,
        ),
        (StoreError::UnknownRequestRule(1), StatusCode::NOT_FOUND),
        (
            StoreError::RequestRuleInvalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            StoreError::UnknownRuleSet("user:1".into()),
            StatusCode::NOT_FOUND,
        ),
        (
            StoreError::RuleSetOff {
                set: "user:1".into(),
                workspace: "a".into(),
            },
            StatusCode::CONFLICT,
        ),
        (
            StoreError::RuleSetHidden("builtin:x".into()),
            StatusCode::CONFLICT,
        ),
        (StoreError::NotSwitchable, StatusCode::UNPROCESSABLE_ENTITY),
        (
            StoreError::RuleSetName("taken".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            StoreError::PendingNotOpen {
                id: PendingId::from_stored(1),
                state: puddle_store::PendingState::Allowed,
            },
            StatusCode::CONFLICT,
        ),
        (
            StoreError::ExpiryNotInFuture,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (StoreError::SystemActor, StatusCode::INTERNAL_SERVER_ERROR),
        (
            StoreError::UnknownIdentity(puddle_store::IdentityId(1)),
            StatusCode::NOT_FOUND,
        ),
        (StoreError::UnknownRepo(1), StatusCode::NOT_FOUND),
        (
            StoreError::UnknownEnv {
                scope: "the global environment".into(),
                name: "A".into(),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            StoreError::EnvInvalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            StoreError::ShellInitInvalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            StoreError::IdentityInvalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            StoreError::IdentityLabelTaken("x".into()),
            StatusCode::CONFLICT,
        ),
        (
            StoreError::IdentityAttached { label: "x".into() },
            StatusCode::CONFLICT,
        ),
        (StoreError::RepoListed("x".into()), StatusCode::CONFLICT),
    ];
    for (err, status) in cases {
        assert_eq!(ApiError::from(err).status(), status);
    }
}

#[test]
fn settings_errors_map_newer_schema_to_a_conflict() {
    let newer = ApiError::from(SettingsError::NewerSchema {
        kind: "global",
        found: 9,
        supported: 1,
    });
    assert_eq!(newer.status(), StatusCode::CONFLICT);
    assert_eq!(newer.code(), ErrorCode::NewerSettings);
    let other = ApiError::from(SettingsError::NotAnObject { kind: "global" });
    assert_eq!(other.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let damaged =
        ApiError::settings_unreadable("the global settings", &"global settings must be an object");
    assert_eq!(damaged.status(), StatusCode::CONFLICT);
    assert_eq!(damaged.code(), ErrorCode::SettingsUnreadable);
}

#[test]
fn workspace_errors_map_to_client_statuses() {
    let cases = [
        (
            WorkspaceError::NotFound("x".into()),
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
        ),
        (
            WorkspaceError::Conflict("x".into()),
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
        ),
        (
            WorkspaceError::Invalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::Invalid,
        ),
        (
            WorkspaceError::Unavailable("x".into()),
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Unavailable,
        ),
        (
            WorkspaceError::Internal("disk path /secret".into()),
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
        ),
    ];
    for (err, status, code) in cases {
        let api = ApiError::from(err);
        assert_eq!(api.status(), status);
        assert_eq!(api.code(), code);
        assert!(!api.body.message.contains("secret"));
    }
}

#[test]
fn doctor_errors_map_to_statuses_and_keep_internals_out_of_the_message() {
    let missing = ApiError::from(DoctorError::Unavailable("not in this build".into()));
    assert_eq!(missing.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(missing.code(), ErrorCode::Unavailable);
    let crashed = ApiError::from(DoctorError::Crashed("panic at /secret/path".into()));
    assert_eq!(crashed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(crashed.code(), ErrorCode::Internal);
    assert!(!crashed.body.message.contains("secret"));
}

#[tokio::test]
async fn a_panicking_blocking_task_is_a_500() {
    let err = blocking::<(), _>(|| std::panic::resume_unwind(Box::new("boom")))
        .await
        .unwrap_err();
    assert_eq!(err.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let ok = blocking(|| Ok(7)).await.unwrap();
    assert_eq!(ok, 7);
}

#[test]
fn a_refusal_is_a_422_with_the_reason_and_a_missing_staging_is_a_404() {
    let refused = ApiError::from(RestoreServiceError::Refused("not a gzip archive".into()));
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let gone = ApiError::from(RestoreServiceError::NotStaged("gone".into()));
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let down = ApiError::from(RestoreServiceError::Failed("disk full".into()));
    assert_eq!(down.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn a_service_that_is_unavailable_or_ended_answers_with_the_status_a_client_can_act_on() {
    let unavailable = ApiError::from(TerminalError::Unavailable("later".into()));
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    let ended = ApiError::from(TerminalError::Ended(TerminalEnd::of(EndReason::BootFailed)));
    assert_eq!(ended.status(), StatusCode::CONFLICT);
}

#[test]
fn the_body_displays_its_message_and_the_reason_is_the_detail_when_there_is_one() {
    let refused = ApiError::bad_request("the name is empty");
    assert_eq!(refused.body.to_string(), "the name is empty");
    assert_eq!(refused.reason(), "the name is empty");
    let internal = ApiError::internal(&"disk on fire");
    assert_eq!(internal.reason(), "disk on fire");
    assert_eq!(internal.message(), "internal error; see Puddle's log");
}

#[tokio::test]
async fn the_response_has_the_status_the_body_and_the_headers_of_the_refusal() {
    use axum::body::to_bytes;

    let response = ApiError::too_many("slow down", 30).into_response();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()[header::RETRY_AFTER], "30");
    assert!(!response.headers().contains_key(header::WWW_AUTHENTICATE));
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["error"], "rate_limited");
    assert_eq!(json["message"], "slow down");

    let plain = ApiError::not_found("no such thing").into_response();
    assert_eq!(plain.status(), StatusCode::NOT_FOUND);
    assert!(!plain.headers().contains_key(header::RETRY_AFTER));

    let unauthorized = ApiError::new(
        StatusCode::UNAUTHORIZED,
        ErrorCode::Unauthorized,
        "no token",
    )
    .into_response();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        unauthorized.headers()[header::WWW_AUTHENTICATE],
        "Bearer realm=\"puddle\""
    );
}

#[test]
fn two_identities_that_collide_are_a_409_with_their_own_code() {
    use puddle_secrets::{AccountName, HostName, SourceSpec};
    use puddle_store::{
        Author, Coverage, CredentialBinding, IdentityDraft, Limits, ManualClock, Owner, Store,
        UserId,
    };

    let store =
        Store::open_in_memory(std::sync::Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let ws = puddle_types::WorkspaceId::new("shop").unwrap();
    puddle_store::testing::own(&store, &ws);
    let made = |label: &str| {
        let host = HostName::new("github.com").unwrap();
        let source = SourceSpec::Gh {
            host: host.clone(),
            account: AccountName::new("me").unwrap(),
        };
        let covers = Coverage::new([Owner::new("acme").unwrap()].into(), false).unwrap();
        store
            .create_identity(
                UserId::OWNER,
                IdentityDraft {
                    label: label.into(),
                    author: Author::new("Me", "me@example.com").unwrap(),
                    credentials: vec![CredentialBinding::new(&host, source, covers).unwrap()],
                },
            )
            .unwrap()
            .id
    };
    store.attach_identity(&ws, made("First"), None).unwrap();
    let collision = store.attach_identity(&ws, made("Twin"), None).unwrap_err();
    let message = collision.to_string();
    let err = ApiError::from(collision);
    assert_eq!(err.status(), StatusCode::CONFLICT);
    assert_eq!(err.code(), ErrorCode::IdentityCollision);
    assert_eq!(err.message(), message);
}

async fn rejection(content_type: Option<&str>, body: axum::body::Body) -> JsonRejection {
    use axum::extract::FromRequest as _;

    let mut request = axum::http::Request::builder().method("POST").uri("/");
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let request = request.body(body).unwrap();
    Json::<serde_json::Value>::from_request(request, &())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_body_that_is_not_json_too_large_or_malformed_gets_its_own_status() {
    use axum::body::Body;
    use http_body_util::Limited;

    let err = ApiError::from(rejection(None, Body::from("{}")).await);
    assert_eq!(err.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(err.code(), ErrorCode::UnsupportedMediaType);
    assert_eq!(err.message(), "the body must be application/json");

    let too_large = Body::new(Limited::new(Body::from(r#"{"a": 1, "b": 2}"#), 4));
    let err = ApiError::from(rejection(Some("application/json"), too_large).await);
    assert_eq!(err.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(err.code(), ErrorCode::PayloadTooLarge);
    assert_eq!(err.message(), "the body is too large");

    let err = ApiError::from(rejection(Some("application/json"), Body::from("{not json")).await);
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);

    let broken = Body::from_stream(futures_util::stream::iter([Err::<Vec<u8>, _>(
        std::io::Error::other("connection reset"),
    )]));
    let err = ApiError::from(rejection(Some("application/json"), broken).await);
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert_eq!(err.code(), ErrorCode::BadRequest);
}

#[test]
fn upload_refusals_map_to_the_status_a_client_can_act_on() {
    for (err, status) in [
        (
            UploadServiceError::Unavailable("x".into()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            UploadServiceError::Failed("x".into()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            UploadServiceError::NotRunning("x".into()),
            StatusCode::CONFLICT,
        ),
        (
            UploadServiceError::Invalid("x".into()),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            UploadServiceError::TooLarge("x".into()),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        assert_eq!(ApiError::from(err).status(), status);
    }
}
