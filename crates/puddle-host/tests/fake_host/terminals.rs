// SPDX-License-Identifier: AGPL-3.0-or-later
//! Terminals and event readers.

use super::*;

#[tokio::test]
async fn event_reader_sees_an_event_queued_past_the_deadline() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (mut server, _) = listener.accept().await.unwrap();
    server
        .write_all(b"data: {\"type\":\"ping\"}\n\n")
        .await
        .unwrap();
    stream.readable().await.unwrap();
    let mut events = support::Events::over(stream);
    let found = events.until(|e| e["type"] == "ping", Duration::ZERO).await;
    assert_eq!(found["type"], "ping");
}

async fn terminal_output_until(
    link: &mut puddle_services::terminals::TerminalLink,
    text: &str,
) -> puddle_services::terminals::TerminalEnd {
    let mut seen = String::new();
    loop {
        let item = tokio::time::timeout(Duration::from_secs(10), link.output.recv())
            .await
            .unwrap();
        // A link that closes without an end fails the caller's assertion on the reason.
        let Some(item) = item else {
            return puddle_services::terminals::TerminalEnd::of(
                puddle_services::terminals::EndReason::Quitting,
            );
        };
        match item {
            puddle_services::terminals::TerminalOutput::Bytes(b) => {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.contains(text) {
                    return puddle_services::terminals::TerminalEnd::of(
                        puddle_services::terminals::EndReason::Exited,
                    );
                }
            }
            puddle_services::terminals::TerminalOutput::Ended(end) => return end,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_runs_as_the_session_user_and_a_stop_ends_it_with_the_stopped_reason() {
    let rig = Rig::named_ids();
    rig.runtime.serve_terminals();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    let user = api.get("/api/workspaces/acme").await.json()["session_user"]
        .as_str()
        .unwrap()
        .to_owned();
    let id = puddle_services::owned::OwnedWorkspace::for_test(
        puddle_store::UserId::OWNER,
        &WorkspaceId::new("acme").unwrap(),
    );
    let size = puddle_services::terminals::TerminalSize::new(80, 24).unwrap();

    let service = host.workspaces();
    puddle_services::terminals::TerminalService::check(service, &id)
        .await
        .unwrap();
    let mut link = puddle_services::terminals::TerminalService::open(service, &id, size)
        .await
        .unwrap();
    link.input
        .send(puddle_services::terminals::TerminalInput::Bytes(
            b"whoami\r".to_vec(),
        ))
        .await
        .unwrap();
    let reached = terminal_output_until(&mut link, &format!("{user}\r\n")).await;
    assert_eq!(
        reached.reason,
        puddle_services::terminals::EndReason::Exited,
        "{reached:?}"
    );
    assert_eq!(service.open_terminals(), 1, "the shell counts as open");

    let stop = api.post("/api/workspaces/acme/stop", "").await;
    assert_eq!(stop.status, 202, "{}", stop.body);
    let end = terminal_output_until(&mut link, "never printed").await;
    assert_eq!(
        end.reason,
        puddle_services::terminals::EndReason::Stopped,
        "{end:?}"
    );
    events.until(ended("acme"), Duration::from_secs(20)).await;
    eventually(
        "a stop leaves no terminal open",
        Duration::from_secs(10),
        || service.open_terminals() == 0,
    )
    .await;

    // A stopped workspace has no terminal to open.
    let refused = puddle_services::terminals::TerminalService::open(service, &id, size)
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            puddle_services::terminals::TerminalError::NotRunning(_)
        ),
        "{refused:?}"
    );
    assert!(matches!(
        puddle_services::terminals::TerminalService::check(service, &id).await,
        Err(puddle_services::terminals::TerminalError::NotRunning(_))
    ));
    host.shutdown().await;
}

/// Opens a terminal in `workspace`, asks the stand-in shell which sandbox serves it, and closes it.
async fn sandbox_a_terminal_reaches(
    service: &puddle_host::HostWorkspaces<FakeRuntime>,
    workspace: &str,
) -> String {
    let id = puddle_services::owned::OwnedWorkspace::for_test(
        puddle_store::UserId::OWNER,
        &WorkspaceId::new(workspace).unwrap(),
    );
    let size = puddle_services::terminals::TerminalSize::new(80, 24).unwrap();
    let mut link = puddle_services::terminals::TerminalService::open(service, &id, size)
        .await
        .unwrap();
    link.input
        .send(puddle_services::terminals::TerminalInput::Bytes(
            b"hostname\r".to_vec(),
        ))
        .await
        .unwrap();
    let mut seen = String::new();
    loop {
        let item = tokio::time::timeout(Duration::from_secs(10), link.output.recv())
            .await
            .unwrap();
        // A terminal that closes early returns what it said, so the caller's assertion fails on it.
        let Some(item) = item else {
            return format!("closed after {seen:?}");
        };
        if let puddle_services::terminals::TerminalOutput::Bytes(b) = item {
            seen.push_str(&String::from_utf8_lossy(&b));
            // The shell echoes the typed line, then answers with the name and a new prompt.
            if let Some((_, answer)) = seen.split_once("hostname\r\n")
                && let Some((name, _)) = answer.split_once("\r\n")
            {
                return name.to_owned();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_opened_for_one_of_two_running_workspaces_runs_in_that_workspaces_sandbox() {
    let rig = Rig::named_ids();
    rig.runtime.serve_terminals();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "alpha").await;
    create(&api, &mut events, "bravo").await;
    let service = host.workspaces();

    // Each name reaches its own sandbox, in either order and again, so a terminal that always
    // went to the first or the last workspace, or swapped the two, fails.
    let mut reached = Vec::new();
    for workspace in ["alpha", "bravo", "alpha", "bravo", "bravo", "alpha"] {
        reached.push((
            workspace,
            sandbox_a_terminal_reaches(service, workspace).await,
        ));
    }
    let sandbox_of = |workspace: &str| {
        let id = WorkspaceId::new(workspace).unwrap();
        rig.runtime
            .calls()
            .into_iter()
            .find_map(|c| {
                (c.op == Op::Create && c.target.as_deref().is_some_and(|t| t.contains(id.as_str())))
                    .then_some(c.target)
                    .flatten()
            })
            .expect("the workspace's sandbox was created")
    };
    let (alpha, bravo) = (sandbox_of("alpha"), sandbox_of("bravo"));
    assert_ne!(alpha, bravo);
    for (workspace, sandbox) in &reached {
        let want = if *workspace == "alpha" {
            &alpha
        } else {
            &bravo
        };
        assert_eq!(sandbox, want, "the terminal opened for {workspace}");
    }

    // The runtime saw the terminals' connections on the same two sandboxes and no other.
    let served: std::collections::BTreeSet<String> = rig
        .runtime
        .calls()
        .into_iter()
        .filter(|c| c.op == Op::ServeSsh)
        .filter_map(|c| c.target)
        .collect();
    assert_eq!(served, [alpha, bravo].into(), "{served:?}");
    host.shutdown().await;
}
