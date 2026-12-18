// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /api/workspaces/{id}/usage`: the runtime's sample of a running workspace.

use super::*;

const MIB: u64 = 1024 * 1024;

#[tokio::test(flavor = "multi_thread")]
async fn a_running_workspace_reports_the_runtimes_sample_and_a_stopped_one_only_its_cpus() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    let sandbox = WorkspaceId::new("acme").unwrap().sandbox_name();

    rig.runtime.set_usage(
        &sandbox,
        puddle_compute::SandboxUsage {
            cpu_percent: 150.0,
            memory: Some(puddle_compute::InUse {
                used_bytes: 1200 * MIB,
                total_bytes: 4096 * MIB,
            }),
            root_disk: Some(puddle_compute::InUse {
                used_bytes: 3 * 1024 * MIB,
                total_bytes: 8 * 1024 * MIB,
            }),
        },
    );
    let up = api.get("/api/workspaces/acme/usage").await;
    assert_eq!(up.status, 200, "{}", up.body);
    let up = up.json();
    assert_eq!(up["running"], true, "{up}");
    assert_eq!(up["cpu_percent"], 150.0, "{up}");
    assert_eq!(up["memory"]["used_mib"], 1200, "{up}");
    assert_eq!(up["memory"]["total_mib"], 4096, "{up}");
    assert_eq!(up["root_disk"]["used_mib"], 3072, "{up}");
    assert_eq!(up["root_disk"]["total_mib"], 8192, "{up}");
    let cpus = up["cpus"].clone();
    assert!(cpus.as_u64().is_some_and(|n| n > 0), "{up}");

    // A runtime with no sample leaves every figure out and the page says so.
    rig.runtime.inject(
        Op::Usage,
        Fault::once(puddle_compute::ComputeError::Runtime {
            op: "read the usage of",
            message: "the guest has not reported yet".into(),
        }),
    );
    let none = api.get("/api/workspaces/acme/usage").await;
    assert_eq!(none.status, 200, "{}", none.body);
    let none = none.json();
    assert_eq!(none["running"], true, "{none}");
    assert!(none["cpu_percent"].is_null(), "{none}");
    assert!(none["memory"].is_null(), "{none}");
    assert!(none["root_disk"].is_null(), "{none}");

    api.post("/api/workspaces/acme/stop", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    let down = api.get("/api/workspaces/acme/usage").await.json();
    assert_eq!(down["running"], false, "{down}");
    assert_eq!(down["cpus"], cpus, "{down}");
    assert!(down["memory"].is_null(), "{down}");

    let ghost = api.get("/api/workspaces/nothing/usage").await;
    assert_eq!(ghost.status, 404, "{}", ghost.body);
    host.shutdown().await;
}
