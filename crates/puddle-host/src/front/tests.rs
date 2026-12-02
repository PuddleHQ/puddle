// SPDX-License-Identifier: AGPL-3.0-or-later
use puddle_agent_proto::editor::MicrosoftOptions;

use super::*;

#[test]
fn only_the_workspaces_started_on_microsoft_s_server_are_listed_and_a_stop_removes_one() {
    let flavours = Flavours::default();
    let name = |s: &str| WorkspaceId::new(s).unwrap();
    let microsoft = EditorServer::microsoft(
        "/data",
        "/mnt",
        300,
        MicrosoftOptions {
            telemetry: false,
            auto_update: true,
        },
    );
    flavours.running(&name("ms"), Some(&microsoft));
    flavours.running(&name("cs"), Some(&EditorServer::new("/data", "/mnt", 300)));
    flavours.running(&name("none"), None);
    assert_eq!(flavours.on_microsoft(), [name("ms")]);
    flavours.stopped(&name("ms"));
    assert_eq!(flavours.on_microsoft().len(), 0);
}

#[test]
fn the_moved_address_problem_names_the_new_port_and_promises_no_way_back() {
    let problem = moved_problem(4321);
    assert_eq!(problem.key, MOVED_KEY);
    assert!(problem.detail.contains("port 4321"), "{}", problem.detail);
    assert!(
        problem.detail.contains("keeps that port"),
        "{}",
        problem.detail
    );
    assert!(!problem.detail.contains("restart"), "{}", problem.detail);
}
