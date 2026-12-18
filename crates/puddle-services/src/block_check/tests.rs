// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_types::LocalCategory;

use super::*;

fn ask(check: &dyn BlockCheck, host: &str) -> Option<BlockReason> {
    let host = Host::parse_normalised(host).unwrap();
    check.blocked(&WorkspaceId::new("box").unwrap(), &host, 443)
}

#[test]
fn no_check_blocks_nothing() {
    assert_eq!(ask(&NoBlockCheck, "localhost"), None);
}

#[test]
fn the_fake_blocks_only_the_hosts_it_was_given() {
    let fake = FakeBlockCheck::default().with(
        "localhost",
        BlockReason::LocalToggle(LocalCategory::Loopback),
    );
    assert_eq!(
        ask(&fake, "localhost"),
        Some(BlockReason::LocalToggle(LocalCategory::Loopback))
    );
    assert_eq!(ask(&fake, "example.com"), None);
}

async fn ask_resolved(check: &dyn BlockCheck, host: &str) -> Option<BlockReason> {
    let host = Host::parse_normalised(host).unwrap();
    let workspace = WorkspaceId::new("box").unwrap();
    check.blocked_when_resolved(&workspace, &host, 443).await
}

#[tokio::test]
async fn the_fake_blocks_a_name_only_once_resolved() {
    let fake = FakeBlockCheck::default().resolving_to(
        "internal.example",
        BlockReason::LocalToggle(LocalCategory::Loopback),
    );
    assert_eq!(
        ask_resolved(&fake, "internal.example").await,
        Some(BlockReason::LocalToggle(LocalCategory::Loopback))
    );
    assert_eq!(ask(&fake, "internal.example"), None);
    assert_eq!(ask_resolved(&fake, "example.com").await, None);
    assert_eq!(ask_resolved(&NoBlockCheck, "internal.example").await, None);
}
