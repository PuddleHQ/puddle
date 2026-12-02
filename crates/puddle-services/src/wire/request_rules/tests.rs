// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_store::{Actor, Precedence, UserId};
use puddle_types::{HostPattern, Methods, PathPattern};

use super::{RequestRule, WorkspaceId, overlap, overridden_warning};

#[test]
fn patterns_overlap_when_they_name_a_host_in_common() {
    assert!(overlap("api.example.com", "api.example.com"));
    assert!(!overlap("api.example.com", "web.example.com"));
    assert!(overlap("*.example.com", "api.example.com"));
    assert!(overlap("api.example.com", "*.example.com"));
    assert!(
        !overlap("*.example.com", "example.com"),
        "a wildcard is below"
    );
    assert!(!overlap("example.com", "*.example.com"));
    assert!(!overlap("*.example.com", "badexample.com"));
    assert!(overlap("*.example.com", "*.example.com"));
    assert!(overlap("*.example.com", "*.api.example.com"));
    assert!(overlap("*.api.example.com", "*.example.com"));
    assert!(!overlap("*.example.com", "*.example.org"));
}

fn rule(workspace: Option<&str>, host: &str) -> puddle_store::RequestRule {
    puddle_store::RequestRule {
        id: puddle_types::RequestRuleId::from_stored(9),
        user: UserId::OWNER,
        workspace: workspace.map(|w| WorkspaceId::new(w).unwrap()),
        host: HostPattern::parse_normalised(host).unwrap(),
        methods: Methods::parse(["get", "post"]).unwrap(),
        path: PathPattern::parse("/a/*").unwrap(),
        created_at: 1_234,
        created_by: Actor::Ui,
        enabled: true,
        precedence: Precedence::DEFAULT,
    }
}

fn never(workspace: Option<&str>, host: &str) -> (Option<String>, HostPattern) {
    (
        workspace.map(str::to_owned),
        HostPattern::parse_normalised(host).unwrap(),
    )
}

fn warning(host: &str, names: &str) -> String {
    format!(
        "{host} is decrypted for this rule although the never-decrypt list names it: {names}. A tool there that does not trust Puddle's certificate will fail on it."
    )
}

#[test]
fn a_rule_that_decrypts_a_never_decrypt_name_it_applies_under_says_so() {
    // A rule for one workspace is warned about the global names and its own workspace's.
    assert_eq!(
        overridden_warning(
            &rule(Some("w1"), "example.com"),
            &[never(None, "example.com")]
        ),
        Some(warning("example.com", "example.com (every workspace)"))
    );
    assert_eq!(
        overridden_warning(
            &rule(Some("w1"), "example.com"),
            &[never(Some("w1"), "example.com")]
        ),
        Some(warning("example.com", "example.com (workspace w1)"))
    );
    // A global rule is warned about every workspace's names.
    assert_eq!(
        overridden_warning(
            &rule(None, "example.com"),
            &[never(Some("w2"), "example.com")]
        ),
        Some(warning("example.com", "example.com (workspace w2)"))
    );
    assert_eq!(
        overridden_warning(
            &rule(None, "*.example.com"),
            &[
                never(None, "api.example.com"),
                never(Some("w2"), "web.example.com")
            ]
        ),
        Some(warning(
            "*.example.com",
            "api.example.com (every workspace), web.example.com (workspace w2)"
        ))
    );
}

#[test]
fn a_rule_is_not_warned_about_names_it_does_not_meet() {
    // Another workspace's name does not apply to a workspace rule.
    assert_eq!(
        overridden_warning(
            &rule(Some("w1"), "example.com"),
            &[never(Some("w2"), "example.com")]
        ),
        None
    );
    // A name of another host is no overlap.
    assert_eq!(
        overridden_warning(
            &rule(Some("w1"), "example.com"),
            &[never(None, "other.org")]
        ),
        None
    );
    assert_eq!(
        overridden_warning(
            &rule(None, "example.com"),
            &[never(Some("w1"), "other.org")]
        ),
        None
    );
    assert_eq!(overridden_warning(&rule(None, "example.com"), &[]), None);
}

#[test]
fn the_wire_rule_carries_its_fields_and_the_warning() {
    let wire = RequestRule::new(
        rule(Some("w1"), "example.com"),
        &[never(None, "example.com")],
    )
    .unwrap();
    assert_eq!(wire.id, 9);
    assert_eq!(wire.workspace, Some(WorkspaceId::new("w1").unwrap()));
    assert_eq!(wire.host, "example.com");
    assert_eq!(wire.methods, ["GET", "POST"]);
    assert_eq!(wire.path, "/a/*");
    assert_eq!(wire.created_at, 1_234);
    assert_eq!(wire.created_by, crate::wire::rules::Actor::Ui);
    assert!(wire.enabled);
    assert!(wire.warning.is_some());
    assert_eq!(
        RequestRule::new(rule(None, "example.com"), &[])
            .unwrap()
            .warning,
        None
    );
}
