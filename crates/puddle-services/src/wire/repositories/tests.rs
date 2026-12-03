// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn every_note_has_its_wire_name() {
    for (note, wire) in [
        (
            domain::RemoteNote::CredentialsRemoved,
            "credentials_removed",
        ),
        (domain::RemoteNote::Ssh, "ssh"),
        (domain::RemoteNote::NotHttps, "not_https"),
        (domain::RemoteNote::NoRemote, "no_remote"),
    ] {
        assert_eq!(serde_json::to_value(RemoteNote::from(note)).unwrap(), wire);
    }
}

/// Adding a checkout that is already on the volume quotes its address in a refusal with the
/// user name and password masked, as a clone's refusal does.
#[test]
fn an_existing_checkout_refusal_never_echoes_a_credential() {
    let secret = format!("ghp_{}", "maskedinthemessage");
    let request = AddRepositoryRequest::Existing {
        directory: "api".to_owned(),
        url: format!("https://bob:{secret}@github.com/acme/api"),
        identity_id: None,
        pull: None,
        push: None,
    };
    let refused = request.into_add(|_| true).unwrap_err();
    let message = refused.message();
    assert!(
        !message.contains(&secret),
        "the refusal echoes the credential"
    );
    assert!(!message.contains("bob"), "the refusal echoes the user name");
    assert!(
        message.contains("https://***@github.com/acme/api"),
        "the refusal does not quote the masked address"
    );
}

#[test]
fn an_existing_checkout_may_name_only_an_identity_that_exists() {
    let request = || AddRepositoryRequest::Existing {
        directory: "api".to_owned(),
        url: "https://github.com/acme/api".to_owned(),
        identity_id: Some(3),
        pull: None,
        push: Some(false),
    };
    let added = request().into_add(|id| id == IdentityId(3)).unwrap();
    let domain::AddRepository::Existing {
        identity,
        pull,
        push,
        ..
    } = added
    else {
        panic!("not an existing checkout: {added:?}");
    };
    assert_eq!((identity, pull, push), (Some(IdentityId(3)), true, false));
    let refused = request().into_add(|_| false).unwrap_err();
    assert_eq!(refused.message(), "there is no identity 3");
}
