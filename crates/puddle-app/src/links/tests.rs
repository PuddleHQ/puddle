// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;

use puddle_types::{CollectingSink, Event};

use super::*;

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn problems() -> (Arc<CollectingSink>, Problems) {
    let sink = Arc::new(CollectingSink::default());
    (sink.clone(), Problems::new(sink))
}

#[test]
fn a_failed_open_names_the_host_and_the_reason_but_not_the_query() {
    let p = open_failed(&url("https://example.org/a?token=s3cret"), "no browser");
    assert_eq!(p.key, PROBLEM_KEY);
    assert!(p.title.contains("example.org"), "{}", p.title);
    assert_eq!(
        p.detail,
        "no browser. Check that a default web browser is set."
    );
    assert!(!format!("{p:?}").contains("s3cret"));
}

#[test]
fn a_refused_link_names_the_scheme_only() {
    let p = refused(&url("file:///etc/passwd"));
    assert!(p.title.contains("file:"), "{}", p.title);
    assert_eq!(p.detail, "Only http and https links open from this window.");
    assert!(!format!("{p:?}").contains("passwd"));
    let p = refused(&url("mailto:a@example.org"));
    assert!(!format!("{p:?}").contains("example.org"));
}

#[test]
fn a_burst_of_browser_launches_is_cut_to_the_budget_and_the_window_slides() {
    use std::time::{Duration, Instant};
    let throttle = Throttle::new(3, Duration::from_secs(60));
    let t0 = Instant::now();
    let at = |s| t0 + Duration::from_secs(s);
    assert!([0, 1, 2].iter().all(|&s| throttle.allow(at(s))));
    // A hostile page's loop gets nothing more, however often it asks.
    assert!((3..30).all(|s| !throttle.allow(at(s))));
    // A refused ask does not push the window out: when the first launch is a minute old, one is free.
    assert!(throttle.allow(at(60)));
    assert!(!throttle.allow(at(60)));
}

#[test]
fn a_held_back_launch_is_one_notice_that_names_no_address() {
    let p = launches_held_back();
    assert_eq!(p.key, HELD_BACK_KEY);
    assert_eq!(
        p.title,
        "A workspace window opened too many links in your browser"
    );
    assert_eq!(
        p.detail,
        "Puddle held back all but the first few. Close the window if you did not click them."
    );
}

#[test]
fn held_back_launches_are_listed_as_that_one_notice() {
    let (_, problems) = problems();
    report_held_back(&problems);
    report_held_back(&problems);
    assert_eq!(problems.list(), [launches_held_back()]);
}

#[test]
fn an_address_without_a_host_is_named_by_its_scheme() {
    let p = open_failed(&url("http://[::1]:80/"), "x");
    assert!(p.title.contains("[::1]"), "{}", p.title);
    assert_eq!(where_to(&url("data:text/plain,hi")), "data:");
}

fn workspace(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

#[test]
fn a_failed_window_names_the_workspace_and_the_reason_not_a_link() {
    let p = window_failed(
        &workspace("demo"),
        "Shop API",
        "the webview refused the label",
    );
    assert_eq!(p.key, "app:window:demo");
    assert_eq!(p.workspace, Some(workspace("demo")));
    assert_eq!(p.title, "Could not open another editor window for Shop API");
    assert!(!p.title.contains("link"), "{}", p.title);
    assert_eq!(
        p.detail,
        "the webview refused the label. Try New Window again."
    );
}

#[test]
fn a_failed_window_is_listed_once_per_workspace_and_a_new_window_withdraws_it() {
    let (_, problems) = problems();
    report_window_failed(&problems, &workspace("demo"), "demo", "first");
    report_window_failed(&problems, &workspace("demo"), "demo", "second");
    report_window_failed(&problems, &workspace("other"), "other", "x");
    let listed = problems.list();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|p| p.detail.starts_with("second.")));
    window_opened(&problems, &workspace("demo"));
    assert_eq!(problems.list().len(), 1);
    // The link problem is a different one and stays.
    report_refused(&problems, &url("javascript:alert(1)"));
    window_opened(&problems, &workspace("other"));
    assert_eq!(problems.list().len(), 1);
    assert_eq!(problems.list()[0].key, PROBLEM_KEY);
}

#[test]
fn a_refused_link_is_listed_and_a_repeat_is_announced_again() {
    let (sink, problems) = problems();
    report_refused(&problems, &url("javascript:alert(1)"));
    assert_eq!(problems.list(), [refused(&url("javascript:alert(1)"))]);
    let _ = sink.take();
    report_refused(&problems, &url("javascript:alert(1)"));
    assert_eq!(problems.list().len(), 1);
    assert_eq!(
        sink.take(),
        [Event::ProblemsChanged {}, Event::ProblemsChanged {}]
    );
}

#[test]
fn a_failed_open_is_listed_and_the_next_success_withdraws_it() {
    let (_, problems) = problems();
    let link = url("https://example.org/");
    open_and_report(&problems, &link, |u| {
        assert_eq!(u, "https://example.org/");
        Err("no browser")
    });
    let listed = problems.list();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].detail.starts_with("no browser."));
    open_and_report::<&str>(&problems, &link, |_| Ok(()));
    assert_eq!(problems.list(), []);
}

#[test]
fn a_success_with_nothing_standing_says_nothing() {
    let (sink, problems) = problems();
    open_and_report::<&str>(&problems, &url("https://example.org/"), |_| Ok(()));
    assert_eq!(sink.take(), []);
}
