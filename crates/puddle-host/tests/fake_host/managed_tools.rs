// SPDX-License-Identifier: AGPL-3.0-or-later
//! The managed tools layer (mise).

use super::*;

const MISE_SUDOERS: &str = "/etc/sudoers.d/puddle-mise";

/// The variables the latest start gave the sandbox, as (name, value).
fn last_boot_guest_env(rig: &Rig) -> GuestEnv {
    rig.guest.boot_envs.lock().unwrap().last().cloned().unwrap()
}

fn mise_names(env: &GuestEnv) -> Vec<String> {
    env.iter()
        .map(|(name, _)| name)
        .filter(|name| name.starts_with("MISE_"))
        .map(str::to_owned)
        .collect()
}

/// The global switch for managed tools, set before any workspace exists.
async fn global_mise(api: &Api, on: bool) {
    let reply = api
        .request(
            "PUT",
            "/api/settings",
            Some(&json!({"tools": {"mise": on}}).to_string()),
            true,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_with_managed_tools_on_sets_mise_the_shims_first_and_the_sudo_keep_list() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    global_mise(&api, true).await;
    create(&api, &mut events, "acme").await;
    let env = last_boot_guest_env(&rig);
    let dir = "/workspace/.puddle/mise";
    assert_eq!(
        env.get("MISE_DATA_DIR"),
        Some(format!("{dir}/data").as_str())
    );
    assert_eq!(
        env.get("MISE_CACHE_DIR"),
        Some(format!("{dir}/cache").as_str())
    );
    assert_eq!(
        env.get("MISE_STATE_DIR"),
        Some(format!("{dir}/state").as_str())
    );
    assert_eq!(env.get("MISE_CEILING_PATHS"), Some("/"));
    assert_eq!(
        env.get("MISE_TRUSTED_CONFIG_PATHS"),
        Some("/workspace"),
        "the repository's own code is trusted by default"
    );
    assert_eq!(env.get("MISE_DISABLE_UPDATE_WARNING"), Some("1"));
    assert_eq!(env.get("MISE_USE_VERSIONS_HOST_TRACK"), Some("0"));
    let path = env.get("PATH").unwrap();
    assert!(path.starts_with(&format!("{dir}/data/shims:")), "{path}");
    assert!(path.ends_with(&format!(":{dir}/bin")), "{path}");
    let files = rig.guest.plan_files(rig.guest.boots() - 1);
    let sudoers = pem_of(&files, MISE_SUDOERS);
    for name in mise_names(&env) {
        assert!(sudoers.contains(&name), "{name} in {sudoers}");
    }
    assert!(
        sudoers.contains(&format!("secure_path=\"{path}\"")),
        "{sudoers}"
    );
    // Login shells get the same PATH after Debian's /etc/profile reset it.
    assert!(
        pem_of(&files, "/etc/profile.d/00-puddle-path.sh").contains(path),
        "00-puddle-path.sh"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_trust_the_repository_code_path_is_not_set_and_an_existing_workspace_follows_at_its_next_start()
 {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    global_mise(&api, true).await;
    create(&api, &mut events, "acme").await;
    assert!(
        last_boot_guest_env(&rig)
            .get("MISE_TRUSTED_CONFIG_PATHS")
            .is_some()
    );
    let reply = api
        .request(
            "PUT",
            "/api/settings/workspaces/acme",
            Some(&json!({"tools": {"mise": true, "repo_code": false}}).to_string()),
            true,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    restart(&api, &mut events, "acme").await;
    let env = last_boot_guest_env(&rig);
    assert_eq!(env.get("MISE_TRUSTED_CONFIG_PATHS"), None);
    assert_eq!(env.get("MISE_CEILING_PATHS"), Some("/"));
    let files = rig.guest.plan_files(rig.guest.boots() - 1);
    assert!(!pem_of(&files, MISE_SUDOERS).contains("TRUSTED"));
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_managed_tools_off_no_mise_variable_file_or_path_change_reaches_the_guest() {
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    global_mise(&api, false).await;
    create(&api, &mut events, "acme").await;
    let env = last_boot_guest_env(&rig);
    assert_eq!(mise_names(&env), Vec::<String>::new());
    assert_eq!(env.get("PATH"), None, "the image's PATH stays as it is");
    let files = rig.guest.plan_files(rig.guest.boots() - 1);
    assert!(!files.contains_key(MISE_SUDOERS));
    // A workspace's own switch off does the same under a global switch that is on.
    global_mise(&api, true).await;
    let reply = api
        .request(
            "PUT",
            "/api/settings/workspaces/acme",
            Some(&json!({"tools": {"mise": false, "repo_code": true}}).to_string()),
            true,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    restart(&api, &mut events, "acme").await;
    assert_eq!(mise_names(&last_boot_guest_env(&rig)), Vec::<String>::new());
    // Switched on, the next start has it.
    let reply = api
        .request(
            "PUT",
            "/api/settings/workspaces/acme",
            Some(&json!({"tools": {"mise": true, "repo_code": true}}).to_string()),
            true,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    restart(&api, &mut events, "acme").await;
    assert!(last_boot_guest_env(&rig).get("MISE_DATA_DIR").is_some());
    host.shutdown().await;
}

/// Applies boot plan `n`'s merged files to the files under `root`, as the boot hook does through
/// `puddle-agent merge-file`: a file the plan merges gets Puddle's block, one it dropped loses it.
fn apply_plan_merges(rig: &Rig, n: usize, root: &std::path::Path, earlier: &[&str]) {
    use puddle_agent::merge_file::{Action, Request, run};
    let merges = rig.guest.plan_merges(n);
    let state_dir = root.join("state");
    let on_disk = |guest: &str| root.join(guest.trim_start_matches('/'));
    for guest in earlier.iter().copied().filter(|g| !merges.contains_key(*g)) {
        let request = Request {
            action: Action::Remove,
            state_dir: state_dir.clone(),
            key: guest.to_owned(),
            file: on_disk(guest),
        };
        run(&request, std::io::empty()).unwrap();
    }
    for (guest, spec) in &merges {
        let request = Request {
            action: Action::Apply { mode: 0o644 },
            state_dir: state_dir.clone(),
            key: guest.clone(),
            file: on_disk(guest),
        };
        run(&request, spec.as_slice()).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_managed_tools_off_for_a_workspace_that_ran_with_them_takes_mise_out_at_its_next_start()
 {
    const SYSTEM_RC: [&str; 2] = ["/etc/bash.bashrc", "/etc/zsh/zshenv"];
    let rig = Rig::named_ids();
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    global_mise(&api, true).await;
    create(&api, &mut events, "acme").await;
    let on_boot = rig.guest.boots() - 1;

    // The guest's own files: the image's two system rc files and what the user keeps in the home.
    let root = tempfile::tempdir().unwrap();
    let image_rc = "# the image's own line\n";
    let user_files = [
        (
            "home/agent/.bashrc",
            "alias ll='ls -l'\nexport MISE_MINE=1\n",
        ),
        (
            "home/agent/.config/mise/config.toml",
            "[tools]\nnode = \"20\"\n",
        ),
    ];
    for guest in SYSTEM_RC {
        let path = root.path().join(guest.trim_start_matches('/'));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, image_rc).unwrap();
    }
    for (path, text) in user_files {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let read = |guest: &str| {
        std::fs::read_to_string(root.path().join(guest.trim_start_matches('/'))).unwrap()
    };

    // On: the plan has the variables, the shims first, the sudo file and the activate line.
    assert!(!mise_names(&last_boot_guest_env(&rig)).is_empty());
    let on_files = rig.guest.plan_files(on_boot);
    assert!(on_files.contains_key(MISE_SUDOERS));
    apply_plan_merges(&rig, on_boot, root.path(), &[]);
    for guest in SYSTEM_RC {
        let text = read(guest);
        assert!(text.contains("export MISE_DATA_DIR="), "{guest}: {text}");
        assert!(text.contains("mise activate"), "{guest}: {text}");
    }

    // Off, then the next start of the same workspace.
    global_mise(&api, false).await;
    restart(&api, &mut events, "acme").await;
    let off_boot = rig.guest.boots() - 1;
    assert!(off_boot > on_boot);
    let env = last_boot_guest_env(&rig);
    assert_eq!(mise_names(&env), Vec::<String>::new(), "no MISE_ variable");
    assert_eq!(env.get("PATH"), None, "no shims: the image's PATH stays");
    let off_files = rig.guest.plan_files(off_boot);
    assert!(
        !off_files.contains_key(MISE_SUDOERS),
        "the hook deletes a file the plan no longer has"
    );
    for (path, bytes) in &off_files {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains("MISE_"), "{path}: {text}");
        assert!(!text.contains("shims"), "{path}: {text}");
    }
    apply_plan_merges(&rig, off_boot, root.path(), &SYSTEM_RC);
    for guest in SYSTEM_RC {
        let text = read(guest);
        assert!(
            text.starts_with(image_rc),
            "{guest} keeps the image's line: {text}"
        );
        assert!(
            text.contains("export HTTPS_PROXY="),
            "{guest} keeps the other env: {text}"
        );
        assert!(!text.contains("MISE_"), "{guest}: {text}");
        assert!(!text.contains("mise"), "{guest}: {text}");
    }

    // Nothing the plan writes or merges is the user's own shell startup or mise configuration.
    let touched: Vec<String> = off_files
        .keys()
        .chain(rig.guest.plan_merges(off_boot).keys())
        .cloned()
        .collect();
    for path in &touched {
        assert!(
            !path.ends_with("/.bashrc")
                && !path.ends_with("/.profile")
                && !path.ends_with("/.zshrc")
                && !path.contains("/mise/")
                && !path.contains("/mise."),
            "{path} is the user's"
        );
    }
    for (path, text) in user_files {
        assert_eq!(
            std::fs::read_to_string(root.path().join(path)).unwrap(),
            text
        );
    }
    host.shutdown().await;
}

const MISE_FAILURE: &str = "could not download mise: curl failed (exit status: 56): 403";

fn tools_problem(
    problems: &[(String, Option<String>, String, String)],
) -> Option<&(String, Option<String>, String, String)> {
    problems.iter().find(|p| p.0 == "tools:acme")
}

#[tokio::test(flavor = "multi_thread")]
async fn mise_is_fetched_in_the_background_after_the_start_and_a_good_fetch_raises_nothing() {
    let rig = Rig::named_ids();
    rig.mise_on.store(true, Ordering::SeqCst);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    eventually("the guest is asked for mise", APPLY, || {
        !mise_fetches(&rig).is_empty()
    })
    .await;
    let fetches = mise_fetches(&rig);
    assert_eq!(fetches.len(), 1, "{fetches:?}");
    assert_eq!(fetches[0].0, ["mise-fetch", "/workspace/.puddle/mise"]);
    assert_eq!(
        fetches[0].1.as_deref(),
        Some("agent"),
        "as the session user"
    );
    assert_eq!(tools_problem(&problems_of(&api).await), None);
    // Every start asks again: the agent finds the binary current and does nothing.
    api.post("/api/workspaces/acme/stop", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    api.post("/api/workspaces/acme/start", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    eventually("the second start asks too", APPLY, || {
        mise_fetches(&rig).len() == 2
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_mise_fetch_is_a_problem_with_the_blocking_rule_and_the_start_still_ends_done() {
    let rig = Rig::named_ids();
    rig.mise_on.store(true, Ordering::SeqCst);
    *rig.guest.mise_failure.lock().unwrap() = Some(MISE_FAILURE);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    puddle_store::testing::own(host.store(), &name("acme"));
    host.store()
        .as_user(puddle_store::UserId::OWNER)
        .add_rule(&puddle_store::NewRule {
            scope: puddle_store::Scope::Workspace(name("acme")),
            pattern: puddle_store::Pattern::parse("mise.jdx.dev").unwrap(),
            effect: puddle_store::Effect::Deny,
            expires_at: None,
            created_by: puddle_store::Actor::Cli,
        })
        .unwrap();
    create(&api, &mut events, "acme").await;
    assert_eq!(status_of(&api.get("/api/workspaces/acme").await), "running");
    eventually("the problem is raised", APPLY, || {
        // Polled on the host's own state: the API call below is async.
        host.problems().list().iter().any(|p| p.key == "tools:acme")
    })
    .await;
    let problems = problems_of(&api).await;
    let (_, workspace, title, detail) = tools_problem(&problems).unwrap();
    assert_eq!(workspace.as_deref(), Some("acme"));
    assert!(title.contains("mise"), "{title}");
    assert!(detail.contains(MISE_FAILURE), "{detail}");
    assert!(detail.contains("works without them"), "{detail}");
    assert!(
        detail.contains("deny mise.jdx.dev"),
        "names the rule: {detail}"
    );
    // The next start finds the download working and the problem ends.
    *rig.guest.mise_failure.lock().unwrap() = None;
    api.post("/api/workspaces/acme/stop", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    api.post("/api/workspaces/acme/start", "").await;
    events.until(ended("acme"), Duration::from_secs(20)).await;
    eventually("the problem ends", APPLY, || {
        !host.problems().list().iter().any(|p| p.key == "tools:acme")
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_mise_fetch_without_an_own_rule_names_no_rule() {
    let rig = Rig::named_ids();
    rig.mise_on.store(true, Ordering::SeqCst);
    *rig.guest.mise_failure.lock().unwrap() = Some(MISE_FAILURE);
    let host = rig.start().await;
    let api = api(&host);
    let mut events = api.events().await;
    create(&api, &mut events, "acme").await;
    eventually("the problem is raised", APPLY, || {
        host.problems().list().iter().any(|p| p.key == "tools:acme")
    })
    .await;
    let problems = problems_of(&api).await;
    let (_, _, _, detail) = tools_problem(&problems).unwrap();
    assert!(!detail.contains("A rule you made"), "{detail}");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_mise_off_nothing_is_fetched_and_an_old_problem_goes() {
    for switch in ["global", "workspace"] {
        let rig = Rig::named_ids();
        rig.mise_on.store(true, Ordering::SeqCst);
        *rig.guest.mise_failure.lock().unwrap() = Some(MISE_FAILURE);
        let host = rig.start().await;
        let api = api(&host);
        let mut events = api.events().await;
        create(&api, &mut events, "acme").await;
        eventually("the problem is raised", APPLY, || {
            host.problems().list().iter().any(|p| p.key == "tools:acme")
        })
        .await;
        let before = mise_fetches(&rig).len();
        let reply = if switch == "global" {
            api.put(
                "/api/settings",
                &json!({"tools": {"mise": false}}).to_string(),
            )
            .await
        } else {
            api.put(
                "/api/settings/workspaces/acme",
                &json!({"tools": {"mise": false}}).to_string(),
            )
            .await
        };
        assert_eq!(reply.status, 200, "{switch}: {}", reply.body);
        api.post("/api/workspaces/acme/stop", "").await;
        events.until(ended("acme"), Duration::from_secs(20)).await;
        api.post("/api/workspaces/acme/start", "").await;
        events.until(ended("acme"), Duration::from_secs(20)).await;
        eventually("the old problem ends", APPLY, || {
            !host.problems().list().iter().any(|p| p.key == "tools:acme")
        })
        .await;
        assert_eq!(mise_fetches(&rig).len(), before, "{switch}: no new fetch");
    }
}
