// SPDX-License-Identifier: AGPL-3.0-or-later
//! Forwards that open on their own when a guest port starts listening, and the notices that go with them.

use super::*;

#[tokio::test]
async fn a_port_that_starts_listening_is_forwarded_on_its_own_and_closes_with_the_listener() {
    let rig = rig_with("auto", opens_on_its_own).await;
    rig.started().await;
    // What listens at the first report was there already: it is listed, not forwarded.
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    assert!(!accepts(local(before)));
    // A port that starts later is forwarded to the same number on this computer.
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    let row = rig.row(port, |r| r.forwarded).await;
    assert_eq!(row.host_port, Some(port));
    assert!(!row.pinned);
    assert!(accepts(local(port)));
    // It closes with the listener.
    rig.guest_listens(&[before]);
    puddle_test_kit::eventually("the forward closes", Duration::from_secs(5), || {
        if accepts(local(port)) {
            Err("still open")
        } else {
            Ok(())
        }
    })
    .await;
}

/// `declined` matters only in the gap between a report and the spawned `auto_forward` it starts: a
/// release in that gap finds no forward to stop, and must still keep the port from opening.
#[tokio::test]
async fn a_forward_released_before_it_opened_is_not_opened() {
    let rig = rig_with("declined-race", opens_on_its_own).await;
    rig.started().await;
    // The first report is only the baseline: a port is fresh once the workspace has reported.
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    let port = puddle_test_kit::quiet_port();
    // The runtime runs one thread: `auto_forward` is spawned by the report but cannot start before
    // the next await, and `release` finds the lock free and does not yield.
    GuestWatcher::ports(&rig.ports, &rig.workspace, vec![before, port]);
    assert!(rig.ports.release(&rig.workspace, port).await.is_err());
    // `row` yields until the listening row shows, by which time `auto_forward` has run.
    rig.row(port, |r| r.listening).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!accepts(local(port)));
    assert!(
        !rig.ports
            .view(&rig.workspace)
            .unwrap()
            .ports
            .iter()
            .any(|r| r.forwarded)
    );
}

#[tokio::test]
async fn a_forward_the_user_stopped_is_not_opened_again_while_the_port_keeps_listening() {
    let rig = rig_with("declined", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    rig.row(port, |r| r.forwarded).await;
    rig.ports.release(&rig.workspace, port).await.unwrap();
    // Another report with the port still listening changes nothing.
    let later = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port, later]);
    rig.row(later, |r| r.listening).await;
    // An absence window: nothing signals a forward that must not open, so wait past a few polls (20 ms).
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!accepts(local(port)));
}

#[tokio::test]
async fn a_port_that_began_to_listen_during_boot_is_forwarded_when_the_boot_settles() {
    let rig = rig_with("boot-listener", opens_on_its_own).await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    rig.row(port, |r| r.listening).await;
    rig.started().await;
    rig.row(port, |r| r.forwarded).await;
    assert!(accepts(local(port)));
    assert!(!accepts(local(before)));
}

fn opens_on_its_own(ports: Ports) -> Ports {
    ports.with_auto_forward(Arc::new(AutoForward::Open))
}

/// The events that say a port began to listen, as guest port and the port of this computer it was
/// forwarded to, if any.
fn listening_notices(events: &[Event]) -> Vec<(u16, Option<u16>)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::WorkspacePortListening {
                guest_port,
                host_port,
                ..
            } => Some((*guest_port, *host_port)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_automatic_forward_tells_the_user_which_port_it_opened() {
    let rig = rig_with("auto-notice", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    rig.row(port, |r| r.forwarded).await;
    assert_eq!(listening_notices(&rig.events()), [(port, Some(port))]);
}

#[tokio::test]
async fn with_the_setting_off_a_new_port_gets_a_notice_and_no_forward() {
    let rig = rig_with("offer", |p| {
        p.with_auto_forward(Arc::new(AutoForward::Offer))
    })
    .await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    rig.row(port, |r| r.listening).await;
    let seen = Mutex::new(Vec::new());
    puddle_test_kit::eventually("the notice", Duration::from_secs(5), || {
        let mut seen = seen.lock().unwrap();
        seen.extend(listening_notices(&rig.events()));
        if *seen == [(port, None)] {
            Ok(())
        } else {
            Err(format!("{seen:?}"))
        }
    })
    .await;
    assert!(!accepts(local(port)));
    let view = rig.ports.view(&rig.workspace).unwrap();
    assert!(!view.ports.iter().any(|r| r.forwarded));
}

#[tokio::test]
async fn when_automatic_forwards_are_never_allowed_a_new_port_is_only_listed() {
    let rig = rig_with("never", |p| {
        p.with_auto_forward(Arc::new(AutoForward::Never))
    })
    .await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, port]);
    rig.row(port, |r| r.listening).await;
    // An absence window: nothing signals a forward or a notice that must not come.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!accepts(local(port)));
    assert_eq!(listening_notices(&rig.events()), []);
}

#[tokio::test]
async fn a_port_below_the_floor_is_listed_and_neither_forwarded_nor_announced() {
    let rig = rig_with("floor", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    let low = AUTO_FORWARD_FLOOR - 1;
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, low, port]);
    rig.row(port, |r| r.forwarded).await;
    let row = rig.row(low, |r| r.listening).await;
    assert!(!row.forwarded);
    assert_eq!(listening_notices(&rig.events()), [(port, Some(port))]);
}

#[tokio::test]
async fn automatic_forwards_stop_at_the_cap_and_the_rest_get_a_notice_without_a_forward() {
    let rig = rig_with("cap", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    let mut all = vec![before];
    for _ in 0..=AUTO_FORWARD_CAP {
        all.push(puddle_test_kit::quiet_port());
    }
    rig.guest_listens(&all);
    let seen = Mutex::new(Vec::new());
    puddle_test_kit::eventually("a notice per port", Duration::from_secs(10), || {
        let mut seen = seen.lock().unwrap();
        seen.extend(listening_notices(&rig.events()));
        if seen.len() == AUTO_FORWARD_CAP + 1 {
            Ok(())
        } else {
            Err(seen.len())
        }
    })
    .await;
    let seen = seen.into_inner().unwrap();
    assert_eq!(
        seen.iter().filter(|(_, host)| host.is_some()).count(),
        AUTO_FORWARD_CAP
    );
    assert_eq!(seen.iter().filter(|(_, host)| host.is_none()).count(), 1);
    let view = rig.ports.view(&rig.workspace).unwrap();
    assert_eq!(
        view.ports.iter().filter(|r| r.forwarded).count(),
        AUTO_FORWARD_CAP
    );
}

#[tokio::test]
async fn a_new_port_whose_number_is_taken_on_this_computer_is_left_alone_without_a_word() {
    let rig = rig_with("auto-taken", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    // Another program holds the number the forward would take.
    let taken = puddle_test_kit::quiet_port();
    let _program = TcpListener::bind(local(taken)).await.unwrap();
    rig.guest_listens(&[before, taken]);
    // A port after it, opened in the same order, shows the first one's turn has passed.
    let next = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, taken, next]);
    rig.row(next, |r| r.forwarded).await;
    let row = rig.row(taken, |r| r.listening).await;
    assert!(!row.forwarded);
    assert_eq!(listening_notices(&rig.events()), [(next, Some(next))]);
}

#[tokio::test]
async fn a_port_the_kernel_picked_is_listed_and_neither_forwarded_nor_announced() {
    let rig = rig_with("ephemeral", opens_on_its_own).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    // What a test server bound to port 0 gets: the first number of the guest's ephemeral range.
    let picked = AUTO_FORWARD_CEILING;
    let port = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, picked, port]);
    rig.row(port, |r| r.forwarded).await;
    let row = rig.row(picked, |r| r.listening).await;
    assert!(!row.forwarded);
    assert_eq!(listening_notices(&rig.events()), [(port, Some(port))]);
}

#[tokio::test]
async fn a_port_that_stops_before_it_settles_is_neither_forwarded_nor_announced() {
    let settle = Duration::from_millis(1500);
    let rig = rig_with("settle", |p| opens_on_its_own(p).with_settle(settle)).await;
    rig.started().await;
    let before = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before]);
    rig.row(before, |r| r.listening).await;
    rig.events();
    // A server that a test starts and stops again within the settle time.
    let brief = puddle_test_kit::quiet_port();
    rig.guest_listens(&[before, brief]);
    rig.row(brief, |r| r.listening).await;
    rig.guest_listens(&[before]);
    puddle_test_kit::eventually("the brief port is gone", Duration::from_secs(5), || {
        let view = rig.ports.view(&rig.workspace).map_err(|e| e.to_string())?;
        if view.ports.iter().any(|r| r.guest_port == brief) {
            Err("still listed".to_owned())
        } else {
            Ok(())
        }
    })
    .await;
    // A server that keeps listening is forwarded once it has, and only then.
    let kept = puddle_test_kit::quiet_port();
    let reported = std::time::Instant::now();
    rig.guest_listens(&[before, kept]);
    rig.row(kept, |r| r.listening).await;
    assert!(!accepts(local(kept)));
    rig.row(kept, |r| r.forwarded).await;
    assert!(reported.elapsed() >= settle);
    assert!(!accepts(local(brief)));
    assert_eq!(listening_notices(&rig.events()), [(kept, Some(kept))]);
}
