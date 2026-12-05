// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn a_message_too_long_for_a_line_is_dropped_and_a_normal_one_is_kept() {
    let long = AgentMessage::entrypoint_exited(1, "x".repeat(10_000));
    assert_eq!(line_of(&long), None);
    let short = AgentMessage::capture_ready();
    assert_eq!(line_of(&short), Some(short.to_line().unwrap()));
}

#[test]
fn a_new_hello_gets_the_latest_state_again_and_an_ended_capture_outage_is_not_resent() {
    let mut state = State::default();
    assert_eq!(state.resend().count(), 0);
    let outage = AgentMessage::capture_unavailable("no rules".to_owned());
    state.note(&outage);
    assert_eq!(state.resend().collect::<Vec<_>>(), vec![outage.clone()]);
    state.note(&AgentMessage::capture_ready());
    assert_eq!(state.resend().count(), 0);
    // An event is not state.
    state.note(&AgentMessage::oom_kill(Some(1), Some("a".to_owned())));
    assert_eq!(state.resend().count(), 0);
}

#[cfg(unix)]
struct ChanSink(mpsc::UnboundedSender<puddle_types::Event>);

#[cfg(unix)]
impl puddle_types::EventSink for ChanSink {
    fn emit(&self, event: puddle_types::Event) {
        let _ = self.0.send(event);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_report_that_cannot_be_a_line_is_dropped_and_the_next_one_reaches_the_host() {
    use puddle_agent_proto::host::{HostConfig, SessionId, serve_session};
    use puddle_agent_proto::testing::AllowAll;
    use puddle_test_kit::{next_event_within, no_event_for};

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let (events_tx, mut events) = mpsc::unbounded_channel();
    let workspace = puddle_types::WorkspaceId::new("agent").unwrap();
    let host = tokio::spawn({
        let workspace = workspace.clone();
        async move {
            let (conn, _) = listener.accept().await.unwrap();
            let _ = serve_session(
                conn,
                workspace,
                SessionId::next(),
                Arc::new(ChanSink(events_tx)),
                Arc::new(AllowAll),
                HostConfig::default(),
            )
            .await;
        }
    });
    let upstream = Arc::new(Upstream::new(&crate::config::Config {
        target: crate::config::Target::Unix(socket),
        ..crate::config::Config::default()
    }));
    let (reports, rx) = mpsc::channel(4);
    let control = tokio::spawn(run(upstream, rx));

    reports
        .send(AgentMessage::entrypoint_exited(1, "x".repeat(10_000)))
        .await
        .unwrap();
    no_event_for(
        "an event for a message that was dropped",
        Duration::from_millis(200),
        &mut events,
    )
    .await;
    reports
        .send(AgentMessage::oom_kill(Some(7), Some("node".to_owned())))
        .await
        .unwrap();
    assert_eq!(
        next_event_within("the oom event", Duration::from_secs(5), &mut events).await,
        puddle_types::Event::oom_kill(workspace, 7, "node")
    );

    // The control stream ends with its reports.
    drop(reports);
    tokio::time::timeout(Duration::from_secs(5), control)
        .await
        .expect("run returns once its reports close")
        .unwrap();
    host.abort();
}
