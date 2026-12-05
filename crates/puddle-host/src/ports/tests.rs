// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_ports::PortOwner;

use super::*;

#[test]
fn every_refusal_keeps_its_words_and_lands_in_the_service_error_that_names_its_kind() {
    let taken = PortsError::Taken {
        host_port: 80,
        owner: PortOwner::Program(None),
    };
    let cannot = PortsError::Cannot {
        host_port: 80,
        reason: "denied".into(),
    };
    for (err, expected) in [
        (PortsError::NotRunning, "NotRunning"),
        (PortsError::BadPort, "Invalid"),
        (taken, "Taken"),
        (cannot, "Taken"),
        (PortsError::NotForwarded { guest_port: 1 }, "NotForwarded"),
        (PortsError::Pins("locked".into()), "Failed"),
    ] {
        let mapped = refusal(&err);
        assert!(
            format!("{mapped:?}").starts_with(expected),
            "{err}: {mapped:?}"
        );
        assert_eq!(mapped.to_string(), err.to_string());
    }
}

fn auto_forward_of(repo: &Arc<dyn SettingsRepo>, remote: bool, id: &str) -> AutoForward {
    AutoForwardSettings::new(Arc::clone(repo), remote).mode(&WorkspaceId::new(id).unwrap())
}

#[test]
fn a_workspace_forwards_on_its_own_unless_its_setting_or_remote_serving_says_otherwise() {
    let memory = puddle_api::MemorySettings::default();
    memory
        .save_workspace(
            &WorkspaceId::new("quiet").unwrap(),
            serde_json::json!({"schema_version": 1, "ports": {"auto_forward": false}}),
        )
        .unwrap();
    let repo: Arc<dyn SettingsRepo> = Arc::new(memory);
    assert_eq!(auto_forward_of(&repo, false, "fresh"), AutoForward::Open);
    assert_eq!(auto_forward_of(&repo, false, "quiet"), AutoForward::Offer);
    // A server's loopback is shared by every user and every local account: nothing opens there.
    assert_eq!(auto_forward_of(&repo, true, "fresh"), AutoForward::Never);
    assert_eq!(auto_forward_of(&repo, true, "quiet"), AutoForward::Never);
}
