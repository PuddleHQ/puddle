// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workspaces resource over real HTTP, against `FakeWorkspaces`.

use puddle_api::SettingsRepo;
use puddle_services::workspaces::DisplayName;
use puddle_services::{
    fake_workspaces::Unsaved, workspaces::Listing, workspaces::Operation, workspaces::RepoFindings,
    workspaces::RepoUrl, workspaces::Repository, workspaces::WorkspaceRecord,
};
use puddle_store::UserId;
use puddle_types::{EntryId, WorkspaceId, WorkspaceStatus};
use serde_json::{Value, json};

use crate::common::{Api, Reply, START_MS, start, start_with, start_without_workspaces};
use crate::events::Stream;

mod attach;
mod lifecycle;
mod rename;
mod service_and_settings;

const REPO: &str = "https://github.com/acme/api.git";

/// The list of repositories without its generated entry ids, after checking that each has a
/// well-formed one and that no two are alike.
fn without_entries(list: &Value) -> Value {
    let mut list = list.clone();
    let entries: Vec<EntryId> = list
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|r| {
            r.as_object_mut().unwrap().remove("branch");
            let entry = r.as_object_mut().unwrap().remove("entry").unwrap();
            EntryId::new(entry.as_str().unwrap()).unwrap()
        })
        .collect();
    let distinct: std::collections::BTreeSet<_> = entries.iter().collect();
    assert_eq!(
        distinct.len(),
        entries.len(),
        "each entry has an id of its own"
    );
    list
}

async fn create(api: &Api, name: &str) -> Value {
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": name, "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    reply.json()
}

async fn post(api: &Api, path: &str) -> Reply {
    api.send("POST", path, Some(&json!({}))).await
}

/// Creates `name` and waits until it exists and is idle: a create ends running, so this
/// stops it again and the workspace is down.
async fn created(api: &Api, name: &str) {
    let id = create(api, name).await["id"].as_str().unwrap().to_owned();
    api.workspaces.idle().await;
    assert_eq!(
        post(api, &format!("/api/workspaces/{id}/stop"))
            .await
            .status,
        202
    );
    api.workspaces.idle().await;
}

/// Creates and starts `name`.
async fn running(api: &Api, name: &str) {
    created(api, name).await;
    assert_eq!(
        post(api, &format!("/api/workspaces/{name}/start"))
            .await
            .status,
        202
    );
    api.workspaces.idle().await;
}

fn seed(api: &Api, name: &str, status: WorkspaceStatus, unsaved: Unsaved) {
    let mut record = WorkspaceRecord::new(
        WorkspaceId::new(name).unwrap(),
        UserId::OWNER,
        DisplayName::parse(name).unwrap(),
        vec![Repository::at_default_directory(
            EntryId::from_random([7; 5]),
            RepoUrl::parse(REPO).unwrap(),
        )],
    );
    record.status = status;
    api.own(record.id.as_str());
    api.workspaces.seed(record, unsaved);
}

fn dirty() -> Unsaved {
    Unsaved {
        repos: vec![RepoFindings {
            dir: "api".into(),
            uncommitted: Listing {
                items: vec![" M src/main.rs".into(), "?? notes.txt".into()],
                more: 3,
            },
            unpushed: Listing {
                items: vec!["abc1234 wip".into()],
                more: 0,
            },
            stashes: Listing::default(),
        }],
        other: Listing {
            items: vec!["scratch".into()],
            more: 0,
        },
        errors: vec![],
    }
}

#[tokio::test]
async fn an_empty_install_lists_nothing() {
    let api = start().await;
    let reply = api.get("/api/workspaces").await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json(), json!({"workspaces": []}));
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_reports_the_image_download_counts_and_no_other_step_does() {
    let api = start().await;
    let mut stream = Stream::open(&api, "?workspace=web").await;
    create(&api, "web").await;
    api.workspaces.idle().await;
    stream.read_until(|b| b.contains("\"step\":\"done\"")).await;
    let counts: Vec<_> = stream
        .data()
        .iter()
        .filter(|e| e["type"] == "workspace_progress" && !e["bytes_done"].is_null())
        .map(|e| {
            (
                e["step"].clone(),
                e["bytes_done"].clone(),
                e["bytes_total"].clone(),
            )
        })
        .collect();
    let total = json!(400 * 1024 * 1024_u64);
    assert_eq!(
        counts,
        [
            (
                json!("pulling_image"),
                json!(100 * 1024 * 1024_u64),
                total.clone()
            ),
            (
                json!("pulling_image"),
                json!(240 * 1024 * 1024_u64),
                total.clone()
            ),
            (json!("pulling_image"), total.clone(), total),
            (json!("unpacking_image"), json!(0), Value::Null),
        ]
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_is_accepted_busy_and_finishes_with_progress_events() {
    let api = start().await;
    let mut stream = Stream::open(&api, "?workspace=web").await;
    let ws = create(&api, "web").await;
    assert_eq!(
        ws,
        json!({
            "id": "web",
            "name": "web",
            "repositories": [{
                "entry": ws["repositories"][0]["entry"],
                "url": REPO,
                "directory": "api",
                "branch": null
            }],
            "start_folder": null,
            "session_user": "agent",
            "image": puddle_services::workspaces::DEFAULT_IMAGE,
            "memory_mib": 8192,
            // A new workspace has no accent colour.
            "accent": null,
            "status": "created",
            "busy": "creating",
            // Nothing is admitted while the create runs.
            "actions": [],
            "created_at": START_MS,
            "disk_size_mib": puddle_services::workspaces::DEFAULT_DISK_MIB,
            "disk_used_mib": 0,
            "disk_warnings": [],
            "root_disk_size_mib": 4096,
            "root_disk_used_mib": 0,
            "root_disk_read_at": null,
            "direct_ssh": false,
            "settings_error": null,
            "first_connect_notice_due": false,
            // No identity exists in this store, so the answer to creating says so.
            "identities": [{
                "identity": null,
                "basis": "none",
                "warning": ws["identities"][0]["warning"]
            }],
            // Nothing allowed github.com yet, so the create did, with the first rule of the store.
            "allowed_hosts": [{"host": "github.com", "rule_id": 1}]
        })
    );
    assert!(ws["identities"][0]["warning"].is_string());
    api.workspaces.idle().await;
    stream.read_until(|b| b.contains("\"step\":\"done\"")).await;
    let steps: Vec<String> = stream
        .data()
        .iter()
        .filter(|e| e["type"] == "workspace_progress")
        .map(|e| e["step"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        steps,
        [
            "preparing_volume",
            "pulling_image",
            "pulling_image",
            "pulling_image",
            "pulling_image",
            "unpacking_image",
            "cloning",
            "done"
        ]
    );
    let cloning: Vec<_> = stream
        .data()
        .iter()
        .filter(|e| e["type"] == "workspace_progress")
        .map(|e| {
            (
                e["step"].clone(),
                e["detail"].clone(),
                e["repository"].clone(),
            )
        })
        .filter(|(_, detail, _)| *detail == REPO)
        .collect();
    assert_eq!(cloning, [(json!("cloning"), json!(REPO), json!("api"))]);
    let detail = api.get("/api/workspaces/web").await.json();
    assert_eq!(
        detail["identities"],
        json!([]),
        "only creating answers with them"
    );
    assert_eq!(detail["busy"], Value::Null);
    assert_eq!(detail["status"], "running");
    assert_eq!(
        api.get("/api/workspaces").await.json()["workspaces"][0],
        detail
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_takes_a_cpu_count_up_to_the_global_maximum() {
    let api = start().await;
    let put = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"limits": {"max_cpus": 6}})),
        )
        .await;
    assert_eq!(put.status, 200, "{}", put.body);
    let body = |cpus: u32| json!({"name": "c", "repositories": [{"url": REPO}], "cpus": cpus});
    let reply = api.send("POST", "/api/workspaces", Some(&body(7))).await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(
        reply.body.contains("cpus: 7 is more than"),
        "{}",
        reply.body
    );
    let reply = api.send("POST", "/api/workspaces", Some(&body(6))).await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    api.workspaces.idle().await;
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_takes_an_image_and_memory() {
    let api = start().await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({
                "name": "big", "repositories": [{"url": REPO}],
                "image": "ghcr.io/acme/dev:1", "memory_mib": 16384
            })),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(reply.json()["image"], "ghcr.io/acme/dev:1");
    assert_eq!(reply.json()["memory_mib"], 16384);
    api.workspaces.idle().await;
    api.running.shutdown().await;
}

async fn make_identity(api: &Api, label: &str, owners: &[&str]) -> i64 {
    let reply = api
        .send(
            "POST",
            "/api/identities",
            Some(&json!({
                "label": label,
                "author": {"name": label, "email": format!("{}@example.org", label.to_lowercase())},
                "credentials": [{
                    "host": "github.com",
                    "source": {"kind": "gh", "host": "github.com", "account": "me"},
                    "covers": {"owners": owners, "rest_of_host": false}
                }]
            })),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    reply.json()["id"].as_i64().unwrap()
}

#[tokio::test]
async fn create_with_no_repositories_is_an_ordinary_workspace() {
    let api = start().await;
    let reply = api
        .send("POST", "/api/workspaces", Some(&json!({"name": "empty"})))
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let ws = reply.json();
    assert_eq!(
        (&ws["repositories"], &ws["identities"], &ws["start_folder"]),
        (&json!([]), &json!([]), &Value::Null)
    );
    api.workspaces.idle().await;
    let git = api.get("/api/workspaces/empty/git").await.json();
    assert_eq!(
        (&git["identities"], &git["repos"]),
        (&json!([]), &json!([]))
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_takes_an_ssh_address_of_a_git_host_as_its_https_address() {
    let api = start().await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "ssh", "repositories": [
                {"url": "git@github.com:Acme/Web.git"},
                {"url": "ssh://git@ssh.dev.azure.com:443/v3/contoso/Platform/Api"},
            ]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let urls: Vec<String> = reply.json()["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["url"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        urls,
        [
            "https://github.com/Acme/Web.git",
            "https://dev.azure.com/contoso/Platform/_git/Api"
        ]
    );
    api.workspaces.idle().await;
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_with_three_repositories_sets_each_up_and_answers_their_identities_in_order() {
    let api = start().await;
    let work = make_identity(&api, "Work", &["acme"]).await;
    let mine = make_identity(&api, "Mine", &["me"]).await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({
                "name": "trio",
                "start_folder": "web/src",
                "repositories": [
                    {"url": "https://github.com/acme/web.git"},
                    {"url": "https://github.com/me/notes", "directory": "my-notes", "identity_id": work, "push": false},
                    {"url": "https://github.com/me/blog"}
                ]
            })),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let ws = reply.json();
    let list = without_entries(&ws["repositories"]);
    assert_eq!(
        list,
        json!([
            {"url": "https://github.com/acme/web.git", "directory": "web"},
            {"url": "https://github.com/me/notes", "directory": "my-notes"},
            {"url": "https://github.com/me/blog", "directory": "blog"}
        ])
    );
    assert_eq!(ws["start_folder"], "web/src");
    let identities: Vec<_> = ws["identities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["identity"].clone(),
                i["basis"].clone(),
                i["warning"].clone(),
            )
        })
        .collect();
    assert_eq!(
        identities,
        [
            (json!("Work"), json!("covers"), Value::Null),
            (json!("Work"), json!("chosen"), Value::Null),
            (json!("Mine"), json!("covers"), Value::Null),
        ]
    );
    api.workspaces.idle().await;
    let git = api.get("/api/workspaces/trio/git").await.json();
    let attached: Vec<_> = git["identities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_i64().unwrap())
        .collect();
    assert_eq!(attached, [work, mine]);
    let rows: Vec<_> = git["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["owner"].clone(),
                r["repo"].clone(),
                r["pull"].clone(),
                r["push"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (json!("acme"), json!("web"), json!(true), json!(true)),
            (json!("me"), json!("notes"), json!(true), json!(false)),
            (json!("me"), json!("blog"), json!(true), json!(true)),
        ]
    );
    assert_eq!(
        api.get("/api/workspaces/trio").await.json()["repositories"],
        ws["repositories"]
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_with_two_identities_that_cover_the_same_place_is_a_409_and_makes_nothing() {
    let api = start().await;
    let a = make_identity(&api, "A", &["acme"]).await;
    let b = make_identity(&api, "B", &["acme"]).await;
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({
                "name": "clash",
                "repositories": [
                    {"url": "https://github.com/acme/one", "identity_id": a},
                    {"url": "https://github.com/acme/two", "identity_id": b}
                ]
            })),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(reply.error(), "identity_collision");
    let message = reply.json()["message"].as_str().unwrap().to_owned();
    assert!(message.contains("A and B"), "{message}");
    assert_eq!(api.get("/api/workspaces/clash").await.status, 404);
    // Nothing of the refused create is left: the same name made again has only its own settings.
    let again = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "clash", "repositories": [{"url": "https://github.com/acme/one", "identity_id": b}]})),
        )
        .await;
    assert_eq!(again.status, 202, "{}", again.body);
    api.workspaces.idle().await;
    let git = api.get("/api/workspaces/clash/git").await.json();
    assert_eq!(git["identities"].as_array().unwrap().len(), 1, "{git}");
    assert_eq!(git["identities"][0]["id"], b);
    assert_eq!(git["repos"].as_array().unwrap().len(), 1, "{git}");
    api.running.shutdown().await;
}

/// Create bodies the API refuses with 422, each with a part of the message it gives.
fn refused_bodies() -> [(Value, &'static str); 21] {
    let long = "w".repeat(61);
    [
        (
            json!({"name": "a", "repositories": [{"url": "git@git.example.com:acme/api.git"}]}),
            "reads SSH addresses of GitHub",
        ),
        (
            json!({"name": "a", "repositories": [{"url": "ssh://git@git.example.com/acme/api.git"}]}),
            "reads SSH addresses of GitHub",
        ),
        (
            json!({"name": "a", "repositories": [{"url": "http://github.com/a/b"}]}),
            "https://",
        ),
        (
            json!({"name": "a", "repositories": [{"url": "/srv/repo"}]}),
            "https://",
        ),
        (
            json!({"name": "a", "repositories": [{"url": "https://me:pw@github.com/a/b"}]}),
            "user name and password",
        ),
        (
            json!({"name": "a", "repositories": [{"url": "https://github.com/a b"}]}),
            "spaces",
        ),
        (
            json!({"name": "", "repositories": [{"url": REPO}]}),
            "must not be empty",
        ),
        (
            json!({"name": "  ", "repositories": [{"url": REPO}]}),
            "must not be empty",
        ),
        (
            json!({"name": long, "repositories": [{"url": REPO}]}),
            "longer than 60",
        ),
        (
            json!({"name": "two\nlines", "repositories": [{"url": REPO}]}),
            "line breaks",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}], "memory_mib": 10}),
            "memory",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}], "cpus": 0}),
            "cpu count",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}], "image": "no spaces allowed"}),
            "image",
        ),
        (
            json!({"name": "a", "repo_url": REPO}),
            "repo_url was replaced by repositories, a list of {url}",
        ),
        (
            json!({"name": "a", "repo_url": null, "repositories": []}),
            "repo_url was replaced",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "https://gitlab.com/b/api"}]}),
            "repositories 1 (https://github.com/acme/api.git) and 2 (https://gitlab.com/b/api) both go into api; give one of them another directory, such as api-2",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "https://github.com/ACME/api", "directory": "two"}]}),
            "are the same repository, github.com/acme/api",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO, "identity_id": 77}]}),
            "repository 1 (https://github.com/acme/api.git): there is no identity 77",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}], "start_folder": "../etc"}),
            "start folder",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO, "branch": "main"}]}),
            "branch",
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}], "extra": 1}),
            "extra",
        ),
    ]
}

#[tokio::test]
async fn create_refuses_what_cannot_work_and_says_why() {
    let api = start().await;
    let cases = refused_bodies();
    for (body, wants) in cases {
        let reply = api.send("POST", "/api/workspaces", Some(&body)).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
        assert_eq!(reply.error(), "invalid");
        let message = reply.json()["message"].as_str().unwrap().to_owned();
        assert!(message.contains(wants), "{body}: {message}");
        assert!(
            !message.contains("pw@"),
            "credentials are never echoed: {message}"
        );
    }
    let many: Vec<Value> = (0..101)
        .map(|n| json!({"url": format!("https://github.com/acme/r{n}")}))
        .collect();
    let too_many = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "a", "repositories": many})),
        )
        .await;
    assert_eq!(too_many.status, 422);
    assert!(
        too_many.json()["message"]
            .as_str()
            .unwrap()
            .contains("at most 100 repositories"),
        "{}",
        too_many.body
    );
    let array = api.send("POST", "/api/workspaces", Some(&json!([]))).await;
    assert_eq!(array.status, 422);
    assert_eq!(
        api.get("/api/workspaces").await.json(),
        json!({"workspaces": []})
    );
    api.running.shutdown().await;
}

/// What a refused create says about where the refusal belongs: the `field` and the `row`.
#[tokio::test]
async fn create_refusals_name_the_input_and_the_entry_they_are_about() {
    let api = start().await;
    let long = "w".repeat(61);
    let many: Vec<Value> = (0..101)
        .map(|n| json!({"url": format!("https://github.com/acme/r{n}")}))
        .collect();
    let cases = [
        (
            json!({"name": "", "repositories": [{"url": REPO}]}),
            Some("name"),
            None,
        ),
        (json!({"name": long}), Some("name"), None),
        (
            json!({"name": "a", "memory_mib": 10}),
            Some("memory_mib"),
            None,
        ),
        (
            json!({"name": "a", "image": "no spaces allowed"}),
            Some("image"),
            None,
        ),
        (
            json!({"name": "a", "start_folder": "../etc"}),
            Some("start_folder"),
            None,
        ),
        (
            json!({"name": "a", "repo_url": REPO}),
            Some("repo_url"),
            None,
        ),
        (
            json!({"name": "a", "repositories": many}),
            Some("repo_url"),
            None,
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "http://github.com/a/b"}]}),
            Some("url"),
            Some(2),
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "https://gitlab.com/b/c", "directory": "lost+found"}]}),
            Some("directory"),
            Some(2),
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "https://gitlab.com/b/api"}]}),
            Some("directory"),
            Some(2),
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO}, {"url": "https://github.com/ACME/api", "directory": "two"}]}),
            Some("url"),
            Some(2),
        ),
        (
            json!({"name": "a", "repositories": [{"url": REPO, "identity_id": 77}]}),
            Some("url"),
            Some(1),
        ),
        (
            json!({"name": "a", "repositories": [{"local_path": "/no/such/checkout"}]}),
            Some("local_path"),
            Some(1),
        ),
        // A body the JSON reader refuses is about no one input.
        (json!({"name": "a", "extra": 1}), None, None),
    ];
    for (body, field, row) in cases {
        let reply = api.send("POST", "/api/workspaces", Some(&body)).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        let sent = reply.json();
        assert_eq!(sent.get("field").and_then(Value::as_str), field, "{sent}");
        assert_eq!(sent.get("row").and_then(Value::as_u64), row, "{sent}");
    }
    let missing = api.get("/api/workspaces/nope").await.json();
    assert!(
        missing["field"].is_null() && missing["row"].is_null(),
        "{missing}"
    );
    api.running.shutdown().await;
}

#[tokio::test]
async fn create_refuses_a_taken_name_and_a_failed_create_leaves_nothing() {
    let api = start().await;
    created(&api, "web").await;
    let again = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "web", "repositories": [{"url": REPO}]})),
        )
        .await;
    assert_eq!(again.status, 409);
    assert_eq!(again.error(), "conflict");

    let mut stream = Stream::open(&api, "?workspace=bad").await;
    api.workspaces
        .fail_next(Operation::Creating, "clone failed: repository not found");
    create(&api, "bad").await;
    api.workspaces.idle().await;
    stream
        .read_until(|b| b.contains("\"step\":\"failed\""))
        .await;
    assert!(stream.buf.contains("repository not found"));
    assert_eq!(api.get("/api/workspaces/bad").await.status, 404);
    api.running.shutdown().await;
}

/// A folder that looks like a checkout of `origin`: `.git/HEAD` and a `url = ` line in its config.
fn checkout_folder(origin: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let git = folder.path().join(".git");
    std::fs::create_dir(&git).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        git.join("config"),
        format!("[remote \"origin\"]\n\turl = {origin}\n"),
    )
    .unwrap();
    folder
}

#[tokio::test]
async fn a_folder_is_looked_at_only_when_the_list_is_small_enough_to_create() {
    let api = start().await;
    let folder = checkout_folder("https://github.com/acme/mine.git");
    let local = folder.path().display().to_string();
    let body = |count: usize| {
        let mut repositories: Vec<Value> = (1..count)
            .map(|n| json!({"url": format!("https://github.com/acme/r{n}.git")}))
            .collect();
        repositories.push(json!({"local_path": local}));
        json!({"name": "many", "repositories": repositories})
    };

    let at_limit = api.send("POST", "/api/workspaces", Some(&body(100))).await;
    assert_eq!(at_limit.status, 202, "{}", at_limit.body);
    assert_eq!(
        api.workspaces.local_looks(),
        1,
        "a full list is still looked at"
    );
    api.workspaces.idle().await;

    let over = api.send("POST", "/api/workspaces", Some(&body(101))).await;
    assert_eq!(over.status, 422, "{}", over.body);
    assert_eq!(
        api.workspaces.local_looks(),
        1,
        "a list that is refused anyway costs no disk reads"
    );
    api.running.shutdown().await;
}
