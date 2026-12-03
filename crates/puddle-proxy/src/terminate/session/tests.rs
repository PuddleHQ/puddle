// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

fn unswapped(ids: &[String]) -> Swapped {
    Swapped {
        unswapped: ids.to_vec(),
        ..Swapped::default()
    }
}

#[test]
fn the_record_lists_each_unswapped_stand_in_once_and_stops_at_the_cap() {
    let host = Host::parse_normalised("bound.test").unwrap();
    let mut outcome = Outcome::default();
    let ids: Vec<String> = (0..MAX_UNSWAPPED_STAND_INS + 5)
        .map(|n| format!("stand-in:secret:S{n}"))
        .collect();
    outcome.record_stand_ins(&host, &unswapped(&ids[..3]));
    outcome.record_stand_ins(&host, &unswapped(&ids[1..4]));
    assert_eq!(outcome.unswapped_stand_ins, ids[..4]);
    outcome.record_stand_ins(&host, &unswapped(&ids));
    assert_eq!(outcome.unswapped_stand_ins, ids[..MAX_UNSWAPPED_STAND_INS]);
}

#[test]
fn the_record_lists_each_scrubbed_stand_in_once_and_stops_at_the_cap() {
    let ids: Vec<String> = (0..MAX_UNSWAPPED_STAND_INS + 5)
        .map(|n| format!("stand-in:secret:S{n}"))
        .collect();
    let notes = |ids: &[String]| {
        let notes = ScrubNotes::default();
        for id in ids {
            notes.note(id);
        }
        notes
    };
    let mut outcome = Outcome::default();
    outcome.record_scrubbed(&notes(&ids[..3]));
    outcome.record_scrubbed(&notes(&ids[1..4]));
    assert_eq!(outcome.scrubbed_stand_ins, ids[..4]);
    outcome.record_scrubbed(&notes(&ids));
    assert_eq!(outcome.scrubbed_stand_ins, ids[..MAX_UNSWAPPED_STAND_INS]);
    assert!(outcome.refused.is_none());
}

mod stream_failures {
    //! A guest stream that fails at one exact point, scripted with
    //! [`tokio_test::io::Builder`]: the connection ends, and nothing more is written to it.
    use std::io;
    use std::sync::OnceLock;

    use puddle_ca::CaBuilder;
    use puddle_test_kit::capture_logs;
    use puddle_types::{Host, LimitCode, NullSink, WorkspaceId};
    use tokio_test::io::Builder;

    use super::super::h1::{H1Wire, Stop};
    use super::super::*;
    use crate::opened::ESTABLISHED;
    use crate::proxy::Proxy;
    use crate::request_target::Target;
    use crate::terminate::{NoInjection, Termination, TerminationSet};
    use crate::testing::{AnyAddress, StaticPolicy};
    use crate::upstream::Admitted;
    use puddle_upstream::TlsClient;

    fn reset() -> io::Error {
        io::Error::from(io::ErrorKind::ConnectionReset)
    }

    fn context(mode: Mode) -> Arc<Context> {
        let workspace = WorkspaceId::new("box").unwrap();
        let ca = Arc::new(CaBuilder::new("test").build().unwrap());
        let termination = Termination::new(
            TerminationSet::parse(["bound.test"]).unwrap(),
            ca,
            Arc::new(NoInjection),
        );
        let proxy = Proxy::new(Arc::new(StaticPolicy::new()), Arc::new(NullSink))
            .with_address_check(Arc::new(AnyAddress));
        Arc::new(Context {
            proxy: Arc::new(proxy),
            termination: Arc::new(termination),
            mode,
            tls: TlsClient::new([]).unwrap(),
            workspace,
            target: Target {
                host: Host::parse_normalised("bound.test").unwrap(),
                port: 443,
            },
            admitted: Admitted::checked(Vec::new(), true),
            connections: Arc::new(tokio::sync::Semaphore::new(8)),
            streams: Arc::new(tokio::sync::Semaphore::new(8)),
        })
    }

    #[test]
    fn a_snapshot_shows_what_was_noted_and_leaves_it_in_place() {
        let shared = SharedOutcome::default();
        shared.with(|o| o.connect = Some(ConnectionOutcome::Connected));
        let seen = shared.snapshot();
        assert_eq!(seen.connect, Some(ConnectionOutcome::Connected));
        assert_eq!(shared.snapshot().connect, seen.connect, "still there");
    }

    #[test]
    fn taking_the_outcome_leaves_the_default_behind() {
        let shared = SharedOutcome::default();
        shared.with(|o| o.sni_mismatch = true);
        assert!(shared.take().sni_mismatch);
        assert!(!shared.take().sni_mismatch);
    }

    #[test]
    fn a_clone_of_the_handle_writes_to_the_same_outcome() {
        let shared = SharedOutcome::default();
        let other = shared.clone();
        other.with(|o| o.ssh = true);
        assert!(shared.snapshot().ssh);
    }

    #[test]
    fn the_attached_scrub_notes_and_limit_are_in_every_read_as_they_stand() {
        let shared = SharedOutcome::default();
        let notes = Arc::new(ScrubNotes::default());
        let limit: Arc<OnceLock<LimitCode>> = Arc::default();
        shared.attach_notes(
            Arc::clone(&notes),
            Arc::new(AnswerReport::of(&context(Mode::Bound))),
        );
        shared.attach_limit(Arc::clone(&limit));
        assert_eq!(shared.snapshot().scrubbed_stand_ins, Vec::<String>::new());
        assert_eq!(shared.snapshot().ended, None);

        notes.note("stand-in:secret:S1");
        limit.set(LimitCode::StreamIdle).unwrap();
        let seen = shared.snapshot();
        assert_eq!(seen.scrubbed_stand_ins, ["stand-in:secret:S1"]);
        assert_eq!(seen.ended, Some(LimitCode::StreamIdle));
        let taken = shared.take();
        assert_eq!(taken.scrubbed_stand_ins, ["stand-in:secret:S1"]);
        assert_eq!(taken.ended, Some(LimitCode::StreamIdle));
    }

    #[test]
    fn a_limit_the_connection_noted_itself_survives_an_attached_limit_that_is_unset() {
        let shared = SharedOutcome::default();
        shared.attach_limit(Arc::default());
        shared.with(|o| o.ended = Some(LimitCode::StreamIdle));
        assert_eq!(shared.snapshot().ended, Some(LimitCode::StreamIdle));
    }

    #[tokio::test]
    async fn a_guest_that_resets_before_its_hello_is_logged_and_nothing_is_passed_through() {
        let (logs, _guard) = capture_logs();
        let stream = Builder::new()
            .write(ESTABLISHED)
            .read_error(reset())
            .build();
        let opened = Opened {
            stream,
            early: Vec::new(),
            answered: false,
        };
        let outcome = SharedOutcome::default();
        run(context(Mode::Everything), opened, &outcome).await;
        let outcome = outcome.take();
        assert!(
            logs.text()
                .contains("guest connection failed before a TLS hello"),
            "{}",
            logs.text()
        );
        assert_eq!(outcome.connect, None);
        assert!(!outcome.sni_mismatch && !outcome.certificate_refused);
    }

    #[tokio::test(start_paused = true)]
    async fn a_guest_that_sends_no_hello_on_a_bound_host_is_dropped_at_its_budget_and_logged() {
        let (logs, _guard) = capture_logs();
        let (stream, _guest_end) = tokio::io::duplex(1 << 16);
        let opened = Opened {
            stream,
            early: Vec::new(),
            answered: false,
        };
        let cx = context(Mode::Bound);
        let budget = cx.proxy.config.guest_handshake_timeout;
        let started = tokio::time::Instant::now();
        let outcome = SharedOutcome::default();
        tokio::time::timeout(budget * 2, run(cx, opened, &outcome))
            .await
            .expect("the guest was held past its budget");
        let outcome = outcome.take();
        assert_eq!(started.elapsed(), budget);
        assert!(
            logs.text().contains("guest TLS hello timed out"),
            "{}",
            logs.text()
        );
        assert_eq!(outcome.connect, None);
        assert!(!outcome.sni_mismatch && !outcome.certificate_refused);
    }

    #[tokio::test]
    async fn a_guest_that_resets_at_the_100_continue_ends_the_body_read_and_is_logged() {
        let (logs, _guard) = capture_logs();
        let cx = context(Mode::Bound);
        let parsed = Parsed {
            method: "POST".into(),
            target: "/".into(),
            http11: true,
            body: http::Body::Length(5),
            expect_continue: true,
            close: false,
            upgrade: false,
        };
        let mut reader = Lookahead::new(Builder::new().build());
        let mut writer = Builder::new().write_error(reset()).build();
        let mut wire = H1Wire {
            cx: &cx,
            reader: &mut reader,
            writer: &mut writer,
            parsed: &parsed,
        };
        let read = wire.read_body(1024).await;
        assert!(matches!(read, Err(Stop::Abort)));
        assert!(
            logs.text().contains("guest went away before its body"),
            "{}",
            logs.text()
        );
    }
}
