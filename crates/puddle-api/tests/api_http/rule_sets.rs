// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rule sets and System managed through the API, against a real store.

use serde_json::{Value, json};

use puddle_types::{Decision, EgressRequest, Host, SuffixAllows, WorkspaceId};

use puddle_api::SettingsRepo as _;

use puddle_test_kit::capture_logs;

use crate::common::{Api, start};

/// What the rules decide for a request of the owner's workspace `workspace`.
fn decide(api: &Api, workspace: &str, host: &str) -> Decision {
    api.own(workspace);
    api.store
        .decide(
            &EgressRequest::new(
                WorkspaceId::new(workspace).unwrap(),
                Host::parse_normalised(host).unwrap(),
                443,
            ),
            SuffixAllows::Count,
        )
        .unwrap()
}

fn system_hosts(list: &Value) -> Vec<(String, String)> {
    list["system_managed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["pattern"].as_str().unwrap().to_owned(),
                h["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn system_managed_follows_the_editor_server_choice() {
    let (log, _guard) = capture_logs();
    let api = start().await;
    let said = "System managed hosts decided waiting requests";
    assert!(!log.text().contains(said), "nothing waited: {}", log.text());
    // A fresh setup runs code-server: Open VSX, with its reason in words.
    let list = api.get("/api/rule-sets").await.json();
    let hosts = system_hosts(&list);
    assert!(hosts.contains(&("open-vsx.org".into(), "code_server".into())));
    assert!(hosts.iter().all(|(_, reason)| reason == "code_server"));
    let first = &list["system_managed"][0];
    assert_eq!(first["workspace"], Value::Null);
    assert!(
        first["reason_text"]
            .as_str()
            .unwrap()
            .contains("code-server")
    );
    assert!(decide(&api, "box", "open-vsx.org").is_allow());
    assert!(!decide(&api, "box", "marketplace.visualstudio.com").is_allow());

    // Microsoft's server, after consent: Microsoft's hosts instead of Open VSX.
    let waiting = api.request("box", "marketplace.visualstudio.com");
    let granted =
        json!({"decision": "granted", "terms_version": puddle_settings::MICROSOFT_TERMS_VERSION});
    api.send("PUT", "/api/consents/vscode_server", Some(&granted))
        .await;
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"vscode_server": {"server": "microsoft"}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let hosts = system_hosts(&api.get("/api/rule-sets").await.json());
    assert!(hosts.contains(&("*.gallerycdn.vsassets.io".into(), "microsoft_server".into())));
    assert!(!hosts.iter().any(|(p, _)| p == "open-vsx.org"));
    assert!(decide(&api, "box", "update.code.visualstudio.com").is_allow());
    // The waiting request was closed by the new host.
    let row = api.get(&format!("/api/pending/{waiting}")).await.json();
    assert_eq!(row["state"], "allowed");
    assert_eq!(row["decided_by"], "system");
    assert_eq!(row["rule_set"], "system");
    assert!(log.text().contains(said), "{}", log.text());
    assert!(log.text().contains("count=1"), "{}", log.text());

    // Withdrawing the consent withdraws Microsoft's hosts; the editor is code-server again.
    let declined =
        json!({"decision": "declined", "terms_version": puddle_settings::MICROSOFT_TERMS_VERSION});
    api.send("PUT", "/api/consents/vscode_server", Some(&declined))
        .await;
    let hosts = system_hosts(&api.get("/api/rule-sets").await.json());
    assert!(!hosts.iter().any(|(_, reason)| reason == "microsoft_server"));
    assert!(hosts.contains(&("open-vsx.org".into(), "code_server".into())));
    let audit = api
        .get("/api/audit?type=system_managed_changed")
        .await
        .json();
    assert_eq!(audit["entries"].as_array().unwrap().len(), 3);
    api.running.shutdown().await;
}

#[tokio::test]
async fn one_entry_of_a_built_in_set_switches_off_and_on() {
    let api = start().await;
    api.send(
        "PUT",
        "/api/rule-sets/builtin:github/switch",
        Some(&json!({"enabled": true})),
    )
    .await;
    let off = api
        .send(
            "PUT",
            "/api/rule-sets/builtin:github/entry-switch",
            Some(&json!({"pattern": "codeload.github.com", "enabled": false})),
        )
        .await;
    assert_eq!(off.status, 200, "{}", off.body);
    let entries = off.json()["set"]["entries"].clone();
    let state = |pattern: &str| {
        entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["pattern"] == pattern)
            .unwrap()["enabled"]
            .clone()
    };
    assert_eq!(state("codeload.github.com"), false);
    assert_eq!(state("api.github.com"), true);
    assert!(decide(&api, "box", "api.github.com").is_allow());
    assert!(!decide(&api, "box", "codeload.github.com").is_allow());
    let on = api
        .send(
            "PUT",
            "/api/rule-sets/builtin:github/entry-switch",
            Some(&json!({"pattern": "codeload.github.com", "enabled": true})),
        )
        .await;
    assert_eq!(on.status, 200, "{}", on.body);
    assert!(decide(&api, "box", "codeload.github.com").is_allow());
    for (path, body, status) in [
        (
            "/api/rule-sets/system/entry-switch",
            json!({"pattern": "github.com", "enabled": false}),
            422,
        ),
        (
            "/api/rule-sets/builtin:nope/entry-switch",
            json!({"pattern": "github.com", "enabled": false}),
            404,
        ),
        (
            "/api/rule-sets/user:99/entry-switch",
            json!({"pattern": "github.com", "enabled": false}),
            404,
        ),
        (
            "/api/rule-sets/builtin:github/entry-switch",
            json!({"pattern": "not-in-the-set.example", "enabled": false}),
            404,
        ),
        (
            "/api/rule-sets/builtin:github/entry-switch",
            json!({"pattern": "github.com"}),
            422,
        ),
    ] {
        let reply = api.send("PUT", path, Some(&body)).await;
        assert_eq!(reply.status, status, "{path}: {}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn the_entries_of_a_built_in_set_are_paged_and_searched() {
    let api = start().await;
    let list = api.get("/api/rule-sets").await.json();
    let github = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin:github")
        .unwrap()
        .clone();
    let count = github["entry_count"].as_u64().unwrap();
    assert_eq!(github["entries"].as_array().unwrap().len() as u64, count);
    let page = api.get("/api/rule-sets/builtin:github/entries").await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(page.json()["total"], count);
    let one = api
        .get("/api/rule-sets/builtin:github/entries?q=CODELOAD&limit=1&offset=0")
        .await
        .json();
    assert_eq!(one["total"], 1);
    assert_eq!(one["entries"][0]["pattern"], "codeload.github.com");
    let past = api
        .get("/api/rule-sets/builtin:github/entries?q=github&offset=1000")
        .await
        .json();
    assert_eq!(past["entries"].as_array().unwrap().len(), 0);
    assert!(past["total"].as_u64().unwrap() >= 1);
    for (path, status) in [
        ("/api/rule-sets/builtin:nope/entries", 404),
        ("/api/rule-sets/user:1/entries", 404),
        ("/api/rule-sets/builtin:github/entries?limit=x", 400),
    ] {
        let reply = api.get(path).await;
        assert_eq!(reply.status, status, "{path}: {}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn built_in_sets_switch_per_workspace_and_stay_read_only() {
    let api = start().await;
    let list = api.get("/api/rule-sets").await.json();
    let github = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin:github")
        .unwrap()
        .clone();
    assert_eq!(github["kind"], "built_in");
    assert_eq!(github["default_on"], false);
    assert_eq!(github["global"], Value::Null);
    assert_eq!(github["entries"][0]["effect"], "allow");
    assert_eq!(github["entries"][0]["rule_id"], Value::Null);

    let waiting = api.request("box", "api.github.com");
    let reply = api
        .send(
            "PUT",
            "/api/rule-sets/builtin:github/switch",
            Some(&json!({"workspace": "box", "enabled": true})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let switched = reply.json();
    assert_eq!(switched["closed"], json!([waiting]));
    assert_eq!(
        switched["set"]["overrides"],
        json!([{"workspace": "box", "enabled": true}])
    );
    assert!(decide(&api, "box", "github.com").is_allow());
    assert!(!decide(&api, "other", "github.com").is_allow());

    for (method, path, body, status) in [
        (
            "PUT",
            "/api/rule-sets/builtin:github",
            Some(json!({"name": "x"})),
            422,
        ),
        ("DELETE", "/api/rule-sets/builtin:github", None, 422),
        (
            "PUT",
            "/api/rule-sets/system/switch",
            Some(json!({"enabled": false})),
            422,
        ),
        (
            "PUT",
            "/api/rule-sets/builtin:nope/switch",
            Some(json!({"enabled": true})),
            404,
        ),
        (
            "PUT",
            "/api/rule-sets/user:99/switch",
            Some(json!({"enabled": true})),
            404,
        ),
        ("DELETE", "/api/rule-sets/user:99", None, 404),
        (
            "PUT",
            "/api/rule-sets/builtin:github/switch",
            Some(json!({"enabled": true, "x": 1})),
            422,
        ),
    ] {
        let reply = api.send(method, path, body.as_ref()).await;
        assert_eq!(reply.status, status, "{method} {path}: {}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn your_own_sets_take_rules_and_inbox_approvals() {
    let api = start().await;
    let reply = api
        .send(
            "POST",
            "/api/rule-sets",
            Some(&json!({"name": "Client X", "description": "their Azure tenant"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let set = reply.json();
    assert_eq!(set["kind"], "user");
    assert_eq!(set["default_on"], true);
    let id = set["id"].as_str().unwrap().to_owned();
    let number: i64 = id.strip_prefix("user:").unwrap().parse().unwrap();
    assert_eq!(
        api.send("POST", "/api/rule-sets", Some(&json!({"name": "client x"})))
            .await
            .status,
        422
    );

    // An entry added as a rule with the set's scope.
    let reply = api
        .send(
            "POST",
            "/api/rules",
            Some(&json!({"scope": {"type": "set", "set": number}, "pattern": "*.azure.com", "effect": "allow"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(reply.json()["scope"], json!({"type": "set", "set": number}));
    assert!(matches!(
        decide(&api, "box", "portal.azure.com"),
        Decision::SetAllow { .. }
    ));

    // Approve into the set from the inbox.
    let waiting = api.request("box", "login.microsoftonline.com");
    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{waiting}/approve"),
            Some(&json!({"rule_set": number})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.json()["rule"]["scope"]["type"], "set");
    // Not with scope global, and not into a set that is off for the workspace.
    let other = api.request("off", "graph.microsoft.com");
    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{other}/approve"),
            Some(&json!({"rule_set": number, "scope": "global"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    api.send(
        "PUT",
        &format!("/api/rule-sets/{id}/switch"),
        Some(&json!({"workspace": "off", "enabled": false})),
    )
    .await;
    let reply = api
        .send(
            "POST",
            &format!("/api/pending/{other}/approve"),
            Some(&json!({"rule_set": number})),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert!(reply.body.contains("switch it on"), "{}", reply.body);

    // Renamed, listed with its entries, deleted with them.
    let reply = api
        .send(
            "PUT",
            &format!("/api/rule-sets/{id}"),
            Some(&json!({"name": "Client Y"})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let set = reply.json();
    assert_eq!(set["name"], "Client Y");
    assert_eq!(set["entries"].as_array().unwrap().len(), 2);
    let reply = api
        .send("DELETE", &format!("/api/rule-sets/{id}"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let rules = api.get("/api/rules").await.json();
    assert_eq!(rules["rules"], json!([]));
    let kinds: Vec<String> = api.get("/api/audit").await.json()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["record"]["type"].as_str().unwrap().to_owned())
        .collect();
    for kind in [
        "rule_set_created",
        "rule_set_updated",
        "rule_set_switched",
        "rule_set_deleted",
    ] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} in {kinds:?}");
    }
    api.running.shutdown().await;
}

/// Every `JetBrains` Gateway host of the catalogue (rules spec R-41).
const JETBRAINS_HOSTS: [&str; 7] = [
    "download.jetbrains.com",
    "download-cdn.jetbrains.com",
    "download-cf.jetbrains.com",
    "cache-redirector.jetbrains.com",
    "data.services.jetbrains.com",
    "plugins.jetbrains.com",
    "downloads.marketplace.jetbrains.com",
];

#[tokio::test]
async fn the_jetbrains_hosts_are_allowed_with_direct_ssh_on_and_for_no_other_workspace() {
    let api = start().await;
    for name in ["ssh", "other"] {
        let reply = api
            .send(
                "POST",
                "/api/workspaces",
                Some(&json!({"name": name, "repositories": [{"url": "https://github.com/acme/api.git"}]})),
            )
            .await;
        assert_eq!(reply.status, 202, "{}", reply.body);
    }
    for host in JETBRAINS_HOSTS {
        assert!(!decide(&api, "ssh", host).is_allow(), "{host} before");
    }
    let reply = api
        .send(
            "PUT",
            "/api/settings/workspaces/ssh",
            Some(&json!({"overrides": {"direct_ssh": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    for host in JETBRAINS_HOSTS {
        assert!(decide(&api, "ssh", host).is_allow(), "{host} on");
        assert!(!decide(&api, "other", host).is_allow(), "{host} other");
    }
    let list = api.get("/api/rule-sets").await.json();
    let reasons: Vec<&Value> = list["system_managed"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["reason"] == "direct_ssh_jetbrains")
        .collect();
    assert!(!reasons.is_empty(), "listed with its reason");
    assert!(
        reasons.iter().all(|h| h["workspace"] == "ssh"),
        "{reasons:?}"
    );
    api.send(
        "PUT",
        "/api/settings/workspaces/ssh",
        Some(&json!({"overrides": {"direct_ssh": false}})),
    )
    .await;
    for host in JETBRAINS_HOSTS {
        assert!(!decide(&api, "ssh", host).is_allow(), "{host} off again");
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn direct_ssh_gives_microsofts_hosts_to_that_workspace_only() {
    let api = start().await;
    for name in ["ssh", "other"] {
        let reply = api
            .send(
                "POST",
                "/api/workspaces",
                Some(&json!({"name": name, "repositories": [{"url": "https://github.com/acme/api.git"}]})),
            )
            .await;
        assert_eq!(reply.status, 202, "{}", reply.body);
    }
    assert!(!decide(&api, "ssh", "marketplace.visualstudio.com").is_allow());
    assert!(!decide(&api, "ssh", "cursor.blob.core.windows.net").is_allow());
    let reply = api
        .send(
            "PUT",
            "/api/settings/workspaces/ssh",
            Some(&json!({"overrides": {"direct_ssh": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(decide(&api, "ssh", "marketplace.visualstudio.com").is_allow());
    assert!(!decide(&api, "other", "marketplace.visualstudio.com").is_allow());
    // Cursor's hosts come with direct SSH too, for that workspace only.
    for host in [
        "cursor.blob.core.windows.net",
        "marketplace.cursorapi.com",
        "marketplace.cursor-cdn.com",
        "download-cdn.jetbrains.com",
        "downloads.marketplace.jetbrains.com",
        "release-assets.githubusercontent.com",
    ] {
        assert!(decide(&api, "ssh", host).is_allow(), "{host}");
        assert!(!decide(&api, "other", host).is_allow(), "{host}");
    }
    let list = api.get("/api/rule-sets").await.json();
    for reason in [
        "direct_ssh",
        "direct_ssh_cursor",
        "direct_ssh_jetbrains",
        "direct_ssh_zed",
    ] {
        assert!(
            list["system_managed"]
                .as_array()
                .unwrap()
                .iter()
                .any(|h| { h["reason"] == reason && h["workspace"] == "ssh" }),
            "{reason}"
        );
    }
    // The global default on: a workspace made afterwards gets them too.
    api.send(
        "PUT",
        "/api/settings",
        Some(&json!({"workspace_defaults": {"direct_ssh": true}})),
    )
    .await;
    assert!(decide(&api, "other", "marketplace.visualstudio.com").is_allow());
    // Off again for one: gone there.
    api.send(
        "PUT",
        "/api/settings/workspaces/ssh",
        Some(&json!({"overrides": {"direct_ssh": false}})),
    )
    .await;
    assert!(!decide(&api, "ssh", "marketplace.visualstudio.com").is_allow());
    assert!(!decide(&api, "ssh", "cursor.blob.core.windows.net").is_allow());
    api.running.shutdown().await;
}

#[tokio::test]
async fn unreadable_settings_leave_system_managed_as_it_was() {
    let api = start().await;
    assert!(decide(&api, "box", "open-vsx.org").is_allow());
    // A document from a newer Puddle can't be read: the derivation stops, nothing is dropped.
    api.settings
        .save_global(json!({"schema_version": 99}))
        .unwrap();
    let reply = api
        .send(
            "POST",
            "/api/workspaces",
            Some(&json!({"name": "late", "repositories": [{"url": "https://github.com/acme/api.git"}]})),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert!(decide(&api, "box", "open-vsx.org").is_allow());
    api.running.shutdown().await;
}

#[tokio::test]
async fn every_set_has_a_colour_and_your_own_can_be_chosen_and_changed() {
    let api = start().await;
    // Built-in sets come with their own colours, all different, in the typed form.
    let list = api.get("/api/rule-sets").await.json();
    let colours: Vec<String> = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            assert_eq!(s["fill"]["kind"], "solid", "{s}");
            s["fill"]["color"].as_str().unwrap().to_owned()
        })
        .collect();
    assert!(colours.iter().all(|c| c.len() == 7 && c.starts_with('#')));
    let mut distinct = colours.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), colours.len());

    // Left out: the set has the default of its number. Chosen: the choice, in lower case.
    let plain = api
        .send("POST", "/api/rule-sets", Some(&json!({"name": "Plain"})))
        .await;
    assert_eq!(plain.status, 201, "{}", plain.body);
    assert_eq!(plain.json()["fill"]["kind"], "solid");
    let chosen = api
        .send(
            "POST",
            "/api/rule-sets",
            Some(&json!({"name": "Chosen", "fill": {"kind": "solid", "color": "#0A6A85"}})),
        )
        .await;
    assert_eq!(chosen.status, 201, "{}", chosen.body);
    assert_eq!(
        chosen.json()["fill"],
        json!({"kind": "solid", "color": "#0a6a85"})
    );
    let id = chosen.json()["id"].as_str().unwrap().to_owned();

    // A rename that names no colour keeps it; a new one replaces it and the list shows it.
    let kept = api
        .send(
            "PUT",
            &format!("/api/rule-sets/{id}"),
            Some(&json!({"name": "Chosen too"})),
        )
        .await;
    assert_eq!(kept.status, 200, "{}", kept.body);
    assert_eq!(kept.json()["fill"]["color"], "#0a6a85");
    let changed = api
        .send(
            "PUT",
            &format!("/api/rule-sets/{id}"),
            Some(&json!({"name": "Chosen too", "fill": {"kind": "solid", "color": "#c04f7a"}})),
        )
        .await;
    assert_eq!(changed.json()["fill"]["color"], "#c04f7a");
    let list = api.get("/api/rule-sets").await.json();
    let shown = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id.as_str())
        .unwrap();
    assert_eq!(shown["fill"]["color"], "#c04f7a");

    // Anything that is not a solid #rrggbb is refused.
    for bad in [
        json!({"kind": "solid", "color": "teal"}),
        json!({"kind": "solid", "color": "#12345"}),
        json!({"kind": "linear", "color": "#123456"}),
        json!("#123456"),
    ] {
        let refused = api
            .send(
                "POST",
                "/api/rule-sets",
                Some(&json!({"name": "Bad", "fill": bad})),
            )
            .await;
        assert_eq!(refused.status, 422, "{bad}: {}", refused.body);
    }
    api.running.shutdown().await;
}

#[cfg(feature = "mise")] // the layer is dormant in the shipped build
#[tokio::test]
async fn mise_hosts_follow_the_two_switches() {
    let api = start().await;
    for name in ["tools", "plain"] {
        let reply = api
            .send(
                "POST",
                "/api/workspaces",
                Some(&json!({"name": name, "repositories": [{"url": "https://github.com/acme/api.git"}]})),
            )
            .await;
        assert_eq!(reply.status, 202, "{}", reply.body);
    }
    // On by default: both workspaces may reach mise's two hosts, and nothing a tool reaches.
    for name in ["tools", "plain"] {
        assert!(decide(&api, name, "mise.jdx.dev").is_allow(), "{name}");
        assert!(
            decide(&api, name, "mise-versions.jdx.dev").is_allow(),
            "{name}"
        );
        assert!(!decide(&api, name, "nodejs.org").is_allow(), "{name}");
    }
    let list = api.get("/api/rule-sets").await.json();
    assert!(
        list["system_managed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["reason"] == "mise" && h["workspace"] == "tools")
    );
    // The workspace's own switch drops it for that workspace only.
    let reply = api
        .send(
            "PUT",
            "/api/settings/workspaces/plain",
            Some(&json!({"tools": {"mise": false}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!decide(&api, "plain", "mise.jdx.dev").is_allow());
    assert!(decide(&api, "tools", "mise.jdx.dev").is_allow());
    // The global switch drops it everywhere.
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"tools": {"mise": false}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(!decide(&api, "tools", "mise.jdx.dev").is_allow());
    assert!(!decide(&api, "tools", "mise-versions.jdx.dev").is_allow());
    api.running.shutdown().await;
}

#[cfg(feature = "mise")] // the layer is dormant in the shipped build
#[tokio::test]
async fn the_mise_tools_set_is_hidden_while_the_global_tools_switch_is_off() {
    let api = start().await;
    let ids = |list: &Value| -> Vec<String> {
        list["sets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let switch = "/api/rule-sets/builtin:mise-tools/switch";
    // On by default (the layer is on): listed, ships off, switches on.
    let list = api.get("/api/rule-sets").await.json();
    let set = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin:mise-tools")
        .unwrap()
        .clone();
    assert_eq!(set["default_on"], false);
    assert_eq!(set["global"], Value::Null);
    let reply = api
        .send("PUT", switch, Some(&json!({"enabled": true})))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(decide(&api, "box", "nodejs.org").is_allow());

    // Off: gone from the list, decides nothing, 409 on its switch.
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"tools": {"mise": false}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let list = api.get("/api/rule-sets").await.json();
    assert!(!ids(&list).contains(&"builtin:mise-tools".to_owned()));
    assert!(!decide(&api, "box", "nodejs.org").is_allow());
    let reply = api
        .send("PUT", switch, Some(&json!({"enabled": false})))
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);

    // On again: back as the user left it (switched on).
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"tools": {"mise": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let list = api.get("/api/rule-sets").await.json();
    let set = list["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin:mise-tools")
        .unwrap()
        .clone();
    assert_eq!(set["global"], true);
    assert!(decide(&api, "box", "nodejs.org").is_allow());
    api.running.shutdown().await;
}

/// The dormancy check: while the build leaves the mise layer out (the v0.1 build, no `mise`
/// cargo feature), nothing of it shows in the rule list or the settings, and no stored switch turns
/// it on. With the layer built in, the same test says it is offered.
#[tokio::test]
async fn nothing_of_the_mise_layer_shows_in_a_build_without_it() {
    let api = start().await;
    let layer = puddle_settings::Tools::AVAILABLE;
    let settings = api.get("/api/settings").await.json();
    assert_eq!(settings["mise_available"], layer);
    // A stored "on" must not wake a dormant layer.
    let reply = api
        .send(
            "PUT",
            "/api/settings",
            Some(&json!({"tools": {"mise": true}})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let list = api.get("/api/rule-sets").await.json();
    let sets = list["sets"].as_array().unwrap();
    assert_eq!(
        sets.iter().any(|s| s["id"] == "builtin:mise-tools"),
        layer,
        "the built-in mise rule set is listed exactly when the layer is built in"
    );
    if !layer {
        let text = list.to_string().to_lowercase();
        assert!(!text.contains("mise"), "the rule list names mise: {text}");
        assert!(!decide(&api, "box", "nodejs.org").is_allow());
        assert!(!decide(&api, "box", "mise.jdx.dev").is_allow());
        let reply = api
            .send(
                "PUT",
                "/api/rule-sets/builtin:mise-tools/switch",
                Some(&json!({"enabled": true})),
            )
            .await;
        assert_eq!(reply.status, 409, "{}", reply.body);
    }
    api.running.shutdown().await;
}

#[tokio::test]
async fn a_group_holds_a_default_precedence_for_the_rules_added_to_it() {
    let api = start().await;
    let made = api
        .send(
            "POST",
            "/api/rule-sets",
            Some(&json!({"name": "Work", "default_precedence": 8})),
        )
        .await;
    assert_eq!(made.status, 201, "{}", made.body);
    assert_eq!(made.json()["default_precedence"], 8);
    let id = made.json()["id"].as_str().unwrap().to_owned();
    let plain = api
        .send("POST", "/api/rule-sets", Some(&json!({"name": "Plain"})))
        .await;
    assert_eq!(plain.json()["default_precedence"], Value::Null);
    // A rule made in the group takes it; a named precedence wins.
    let set_id: i64 = id.trim_start_matches("user:").parse().unwrap();
    let scope = json!({"type": "set", "set": set_id});
    for (pattern, precedence, want) in [("a.example.com", None, 8), ("b.example.com", Some(3), 3)] {
        let mut body = json!({"scope": scope, "pattern": pattern, "effect": "allow"});
        if let Some(precedence) = precedence {
            body["precedence"] = json!(precedence);
        }
        let rule = api.send("POST", "/api/rules", Some(&body)).await;
        assert_eq!(rule.json()["precedence"], want, "{}", rule.body);
    }
    let entries = api.get("/api/rule-sets").await.json();
    let work = entries["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id.as_str())
        .unwrap();
    let ranks: Vec<_> = work["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["precedence"].clone())
        .collect();
    assert_eq!(ranks, vec![json!(8), json!(3)]);
    // An update changes the default for later rules only.
    let updated = api
        .send(
            "PUT",
            &format!("/api/rule-sets/{id}"),
            Some(&json!({"name": "Work", "default_precedence": 2})),
        )
        .await;
    assert_eq!(updated.json()["default_precedence"], 2);
    assert_eq!(updated.json()["entries"][0]["precedence"], 8);
    // Left out keeps what it has; built-in entries show 0.
    let kept = api
        .send(
            "PUT",
            &format!("/api/rule-sets/{id}"),
            Some(&json!({"name": "Work"})),
        )
        .await;
    assert_eq!(kept.json()["default_precedence"], 2);
    let github = api.get("/api/rule-sets").await.json();
    let built_in = github["sets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "builtin:github")
        .unwrap();
    assert!(
        built_in["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["precedence"] == 0)
    );
    for bad in [0, 10] {
        let refused = api
            .send(
                "POST",
                "/api/rule-sets",
                Some(&json!({"name": "Bad", "default_precedence": bad})),
            )
            .await;
        assert_eq!(refused.status, 422, "{}", refused.body);
        let refused = api
            .send(
                "PUT",
                &format!("/api/rule-sets/{id}"),
                Some(&json!({"name": "Work", "default_precedence": bad})),
            )
            .await;
        assert_eq!(refused.status, 422, "{}", refused.body);
    }
    api.running.shutdown().await;
}
