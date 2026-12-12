// SPDX-License-Identifier: AGPL-3.0-or-later
use std::cell::RefCell;

use super::*;

const URL: &str = "https://example.org/a?b=c&d=e";

fn recording(
    seen: &RefCell<Vec<String>>,
    answer: Result<(), &'static str>,
) -> impl FnOnce(&str) -> Result<(), &'static str> {
    move |url| {
        seen.borrow_mut().push(url.to_owned());
        answer
    }
}

#[test]
fn a_helper_that_starts_opens_the_address_without_the_fallback() {
    let seen = RefCell::new(Vec::new());
    let started = open_with(
        Some(Command::new(if cfg!(windows) {
            "hostname"
        } else {
            "true"
        })),
        URL,
        recording(&seen, Ok(())),
    );
    assert_eq!(started, Ok(()));
    assert!(
        seen.borrow().is_empty(),
        "the fallback ran: {:?}",
        seen.borrow()
    );
}

#[test]
fn a_helper_that_cannot_start_hands_the_address_to_the_fallback() {
    let seen = RefCell::new(Vec::new());
    let missing = Command::new("puddle-no-such-browser-helper");
    assert_eq!(
        open_with(Some(missing), URL, recording(&seen, Ok(()))),
        Ok(())
    );
    assert_eq!(*seen.borrow(), [URL]);
}

#[test]
fn no_helper_hands_the_address_to_the_fallback_and_its_failure_comes_back() {
    let seen = RefCell::new(Vec::new());
    assert_eq!(
        open_with(None, URL, recording(&seen, Err("no browser"))),
        Err("no browser".to_owned())
    );
    assert_eq!(*seen.borrow(), [URL]);
}

#[cfg(not(windows))]
#[test]
fn a_system_without_a_job_opens_through_the_fallback() {
    let seen = RefCell::new(Vec::new());
    assert_eq!(open(URL, recording(&seen, Ok(()))), Ok(()));
    assert_eq!(*seen.borrow(), [URL]);
}

#[cfg(windows)]
#[test]
fn the_helper_is_the_shells_url_handler_given_the_address_whole() {
    let helper = handler(URL);
    assert_eq!(helper.get_program(), "rundll32");
    let args: Vec<_> = helper.get_args().collect();
    assert_eq!(args, ["url.dll,FileProtocolHandler", URL]);
}
