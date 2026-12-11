// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reading an address typed into the Rules page's check.

use std::sync::Arc;

use puddle_services::{FakeBlockCheck, NoBlockCheck};
use puddle_store::{Limits, ManualClock, Store, UserId};
use puddle_types::{BlockReason, Decision, Host, LocalCategory, PendingOutcome, WorkspaceId};

use super::{blocked_by, decider, parse_target};

fn read(target: &str) -> (String, Option<u16>) {
    let (host, port) = parse_target(target).unwrap_or_else(|e| panic!("{target}: {e:?}"));
    (host.to_string(), port)
}

#[test]
fn a_url_gives_its_host_and_its_explicit_port_only() {
    for (target, host, port) in [
        ("example.com", "example.com", None),
        ("example.com:443", "example.com", Some(443)),
        (
            "https://api.example.com/v1/x?y=1#z",
            "api.example.com",
            None,
        ),
        ("http://example.com:8080/path", "example.com", Some(8080)),
        ("  EXAMPLE.com.  ", "example.com", None),
        (
            "https://user:pw@example.com:65535",
            "example.com",
            Some(65535),
        ),
        ("example.com?x=1", "example.com", None),
        ("example.com#top", "example.com", None),
        ("ssh://git@github.com:22", "github.com", Some(22)),
        ("10.1.2.3:80", "10.1.2.3", Some(80)),
        ("[::1]:8080", "::1", Some(8080)),
        ("https://[2001:db8::1]/x", "2001:db8::1", None),
        ("2001:db8::1", "2001:db8::1", None),
    ] {
        assert_eq!(read(target), (host.to_owned(), port), "{target}");
    }
}

#[test]
fn an_address_with_no_readable_host_or_port_is_refused() {
    for target in [
        "",
        "   ",
        "https://",
        "https:///path",
        "example.com:",
        "example.com:0",
        "example.com:65536",
        "example.com:http",
        "[::1",
        "[::1]x",
        "not a host",
        "*.example.com",
        "exa_mple.com",
    ] {
        let refused = parse_target(target).expect_err(target);
        assert_eq!(refused.status().as_u16(), 422, "{target}");
    }
}

#[test]
fn a_decision_no_rule_made_has_no_deciding_rule_to_name() {
    let store = Store::open_in_memory(Arc::new(ManualClock::new(1)), Limits::default()).unwrap();
    let waiting = Decision::Pending(PendingOutcome::Unlisted);
    assert!(decider(&store, UserId::OWNER, waiting).is_none());
    let blocked = Decision::Blocked {
        reason: BlockReason::SshUnsupported,
    };
    assert!(decider(&store, UserId::OWNER, blocked).is_none());
}

#[test]
fn a_block_is_told_with_its_code_and_the_words_of_the_refusal() {
    let fake = FakeBlockCheck::default().with("10.0.0.1", BlockReason::PuddleEndpoint);
    let workspace = WorkspaceId::new("box").unwrap();
    let ip = Host::parse_normalised("10.0.0.1").unwrap();
    let block = blocked_by(&fake, &workspace, &ip, None).unwrap();
    assert_eq!(block.reason, "puddle_endpoint");
    assert!(
        block
            .message
            .starts_with("10.0.0.1 is one of Puddle's own endpoints")
    );
    let named = FakeBlockCheck::default().with(
        "localhost",
        BlockReason::LocalToggle(LocalCategory::Loopback),
    );
    let local = Host::parse_normalised("localhost").unwrap();
    let block = blocked_by(&named, &workspace, &local, Some(80)).unwrap();
    assert_eq!(block.reason, "toggle:loopback");
    assert!(
        block.message.contains("for workspace box"),
        "{}",
        block.message
    );
    assert_eq!(blocked_by(&fake, &workspace, &local, None), None);
    assert_eq!(blocked_by(&NoBlockCheck, &workspace, &ip, Some(1)), None);
}

/// Records the port it is asked about.
struct PortSeen(std::sync::Mutex<Vec<u16>>);

impl puddle_services::BlockCheck for PortSeen {
    fn blocked(&self, _: &WorkspaceId, _: &Host, port: u16) -> Option<BlockReason> {
        self.0.lock().unwrap().push(port);
        None
    }
}

#[test]
fn the_port_asked_is_the_typed_one_or_443() {
    let seen = PortSeen(std::sync::Mutex::new(Vec::new()));
    let workspace = WorkspaceId::new("box").unwrap();
    let host = Host::parse_normalised("example.com").unwrap();
    assert_eq!(blocked_by(&seen, &workspace, &host, Some(4433)), None);
    assert_eq!(blocked_by(&seen, &workspace, &host, None), None);
    assert_eq!(*seen.0.lock().unwrap(), [4433, 443]);
}
