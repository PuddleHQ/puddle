// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use puddle_services::checkouts::{Found, FoundList};

use super::repositories::{CachedListing, branches_in};

fn found(directory: &str, branch: Option<&str>) -> Found {
    Found {
        directory: directory.to_owned(),
        remote_url: None,
        remote_note: None,
        branch: branch.map(str::to_owned),
        head: None,
        dirty: false,
        unreadable: None,
    }
}

fn kept(checkouts: Vec<Found>) -> CachedListing {
    Arc::new(tokio::sync::Mutex::new(Some((
        1,
        2,
        FoundList { checkouts, more: 0 },
    ))))
}

#[test]
fn the_last_listing_gives_the_branch_of_each_checkout_that_has_one() {
    let cache = kept(vec![
        found("api", Some("main")),
        found("detached", None),
        found("web", Some("feature")),
    ]);
    assert_eq!(
        branches_in(&cache).into_iter().collect::<Vec<_>>(),
        [
            ("api".to_owned(), "main".to_owned()),
            ("web".to_owned(), "feature".to_owned()),
        ]
    );
}

#[test]
fn a_workspace_never_listed_has_no_branches() {
    let cache: CachedListing = Arc::default();
    assert!(branches_in(&cache).is_empty());
}

#[test]
fn a_listing_that_is_running_counts_as_none_yet() {
    let cache = kept(vec![found("api", Some("main"))]);
    let running = cache.try_lock().unwrap();
    assert!(branches_in(&cache).is_empty(), "the lock is held");
    drop(running);
    assert_eq!(branches_in(&cache).len(), 1, "the lock is free again");
}
