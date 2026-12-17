// SPDX-License-Identifier: AGPL-3.0-or-later
//! The parts of the VM harness that run on any machine: the fake internet, the settings the host
//! is configured with, and the helpers that read the API, the audit page and the event stream. They sit
//! here, not under `vm_support`, because nextest's default profile skips every test whose path starts a
//! segment with `vm_` (the VM tests).
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use puddle_e2e::lab::{NameProxy, WebHost, WebOptions};
use puddle_host::Platform as _;
use puddle_runtime::{RuntimeLayout, RuntimeVersion};
use puddle_types::DomainName;
use puddle_upstream::Mode;
use puddle_vm_tests::{RuntimePair, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::support::{Api, Events, hermetic_options};
use crate::vm_support::{
    GITHUB_REPOS, HarnessPlatform, all_ended, assert_whole, cache_root, cache_root_in,
    code_server_archived_release, code_server_release, code_server_release_in, connections,
    container_fetch, field, github_internet, harness_config, platform_trusting, reached_by_host,
    run_cases, run_cases_with, split_word, ssh_bridge, through_company_proxy,
    through_company_proxy_port, web_internet, web_internet_with_github, with_fake_names,
};

fn lookup(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |var| {
        pairs
            .iter()
            .find(|(name, _)| *name == var)
            .map(|(_, value)| (*value).to_owned())
    }
}

/// Answers every connection with `body` as `200` JSON, once per connection, until dropped.
async fn serve_json(body: &'static str) -> (url::Url, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move {
        loop {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut seen = [0_u8; 4096];
            let _ = conn.read(&mut seen).await.unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            conn.write_all(head.as_bytes()).await.unwrap();
            conn.write_all(body.as_bytes()).await.unwrap();
        }
    });
    (url, task)
}

#[test]
fn the_harness_platform_accepts_any_runtime_and_reports_the_roots_it_holds() {
    let platform = HarnessPlatform::default();
    // absolute on every platform ("/runtime" has no drive on Windows)
    let layout = RuntimeLayout::new(
        std::path::absolute("/runtime").unwrap(),
        std::path::absolute("/home").unwrap(),
    )
    .unwrap();
    platform
        .check_runtime(&layout, &RuntimeVersion::built_for())
        .unwrap();
    assert_eq!(platform.corporate_roots().unwrap().certificates().len(), 0);
}

#[test]
fn a_real_name_is_a_fake_site_and_an_invalid_name_needs_no_resolver() {
    let options = with_fake_names(hermetic_options(), ["registry.invalid", "UPPER.Invalid"]);
    assert!(
        options.resolver.is_none(),
        "{{.invalid}} names are never looked up"
    );
    let options = with_fake_names(hermetic_options(), ["registry.invalid", "github.com"]);
    assert!(options.resolver.is_some());
}

#[tokio::test]
async fn the_resolver_of_fake_names_refuses_them_and_asks_the_system_for_the_rest() {
    let options = with_fake_names(hermetic_options(), ["github.com"]);
    let resolver = options.resolver.unwrap();
    let fake = DomainName::parse_normalised("github.com").unwrap();
    let err = resolver.resolve(&fake, 443).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert!(err.to_string().contains("only the company proxy"), "{err}");
    let other = DomainName::parse_normalised("localhost").unwrap();
    if let Err(err) = resolver.resolve(&other, 80).await {
        assert!(
            !err.to_string().contains("only the company proxy"),
            "a name that is not fake goes to the system resolver: {err}"
        );
    }
}

#[tokio::test]
async fn the_host_reaches_the_internet_through_the_company_proxy() {
    let proxy = NameProxy::start(&[]).await;
    let options = through_company_proxy(hermetic_options(), &proxy);
    assert!(options.discovery.is_some());
    let options = through_company_proxy_port(hermetic_options(), 3128);
    assert!(options.discovery.is_some());
}

#[tokio::test]
async fn a_platform_reports_each_distinct_root_it_is_given_once() {
    let web = WebHost::start(&["site.invalid"], WebOptions::default()).await;
    let platform = platform_trusting([web.root(), web.root()]);
    assert_eq!(platform.roots.certificates().len(), 1);
}

#[tokio::test]
async fn a_fake_website_is_reached_by_name_through_the_proxy_and_counted_by_host() {
    let net = web_internet(&["site.invalid"], WebOptions::default(), hermetic_options()).await;
    assert!(net.git.is_none());
    assert!(net.options.discovery.is_some());
    assert_eq!(net.platform.roots.certificates().len(), 1);
    assert_eq!(reached_by_host(&net.web, "site.invalid"), 0);
    let mut conn = TcpStream::connect(net.web.plain_addr()).await.unwrap();
    conn.write_all(b"GET / HTTP/1.1\r\nHost: site.invalid\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    conn.read_to_end(&mut answer).await.unwrap();
    assert_eq!(reached_by_host(&net.web, "site.invalid"), 1);
    assert_eq!(reached_by_host(&net.web, "other.invalid"), 0);
}

#[tokio::test]
async fn a_fake_github_is_added_behind_the_same_proxy_with_its_own_root() {
    let net =
        web_internet_with_github(&["site.invalid"], WebOptions::default(), hermetic_options())
            .await;
    assert!(net.git.is_some());
    assert!(net.options.resolver.is_some(), "github.com is a fake name");
    assert_eq!(net.platform.roots.certificates().len(), 2);
}

#[tokio::test]
async fn a_fake_github_alone_serves_the_repositories_the_tests_clone() {
    let net = github_internet(hermetic_options()).await;
    assert!(net.options.resolver.is_some());
    assert_eq!(net.platform.roots.certificates().len(), 1);
    assert!(net.proxy.port() > 0);
    assert_eq!(GITHUB_REPOS.len(), 2);
    let _ = &net.git;
}

#[test]
fn the_host_configuration_names_the_runtime_home_and_the_log_level() {
    let settings = Settings::from_lookup(lookup(&[
        ("PUDDLE_VM_RUNTIME_DIR", "/runtime"),
        ("PUDDLE_VM_PREFIX", "run1"),
        ("PUDDLE_VM_MSB_LOG_LEVEL", "DEBUG"),
    ]))
    .unwrap();
    // absolute on every platform ("/runtime" has no drive on Windows); with no PUDDLE_VM_ROOT the
    // msb home is under the temp folder, which is absolute too
    let pair = RuntimePair {
        msb: std::path::absolute("/runtime/bin/msb").unwrap(),
        libkrunfw: std::path::absolute("/runtime/lib/libkrunfw.so").unwrap(),
    };
    let config = harness_config(&settings, &pair, Path::new("/data"), "/agent".into());
    assert_eq!(config.runtime_log_level.as_deref(), Some("debug"));
    assert_eq!(config.upstream.discovery.mode, Mode::Direct);
}

#[test]
fn the_tool_cache_is_the_variable_then_the_home_folder_then_nothing() {
    let var = |pairs: Vec<(&'static str, &'static str)>| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        }
    };
    assert_eq!(
        cache_root_in(var(vec![
            ("PUDDLE_VM_TOOLS_CACHE", "/cache"),
            ("HOME", "/home/x")
        ])),
        Some(PathBuf::from("/cache"))
    );
    // flake-ok: both strings are the home variable's value and the path joined from it; neither is opened
    let home = cache_root_in(var(vec![("HOME", "/home/x")]));
    // flake-ok: the expected join of the value above, compared and never opened
    assert_eq!(home, Some(PathBuf::from("/home/x/.cache/puddle-vm-tools")));
    assert_eq!(cache_root_in(var(vec![])), None);
    let _ = cache_root();
}

#[cfg(unix)]
#[test]
fn the_image_cache_is_linked_to_the_shared_one_once_and_only_when_one_is_named() {
    use crate::vm_support::share_image_cache;

    let home = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    share_image_cache(home.path(), None);
    assert!(std::fs::symlink_metadata(home.path().join("cache")).is_err());
    let target = shared.path().join("images");
    share_image_cache(home.path(), Some(target.clone()));
    assert_eq!(
        std::fs::read_link(home.path().join("cache")).unwrap(),
        target
    );
    assert!(target.is_dir(), "the shared folder is made");
    let other = shared.path().join("other");
    share_image_cache(home.path(), Some(other.clone()));
    assert_eq!(
        std::fs::read_link(home.path().join("cache")).unwrap(),
        target,
        "a cache the run already has is left alone"
    );
    assert!(!other.exists());
}

#[test]
fn a_secret_is_split_so_the_script_text_never_holds_it_whole() {
    assert_eq!(split_word("abcd"), "\"ab\"\"cd\"");
    assert_eq!(split_word("abc"), "\"a\"\"bc\"");
    assert_eq!(split_word(""), "\"\"\"\"");
}

#[test]
fn a_whole_output_passes_and_a_cut_one_fails_by_name() {
    assert_whole(&puddle_compute::ExecOutput::new(0, "out", "err"), "script");
    for (stdout_truncated, stderr_truncated) in [(true, false), (false, true)] {
        let mut out = puddle_compute::ExecOutput::new(0, "out", "err");
        out.stdout_truncated = stdout_truncated;
        out.stderr_truncated = stderr_truncated;
        let caught = std::panic::catch_unwind(|| assert_whole(&out, "the script")).unwrap_err();
        let text = caught.downcast_ref::<String>().unwrap();
        assert!(text.contains("cut at the exec output cap"), "{text}");
        assert!(text.contains("the script"), "{text}");
    }
}

#[test]
fn a_field_is_the_word_after_its_key_on_the_first_line_that_has_it() {
    let text = "exit=0 ms=12\nms=99 exit=1";
    assert_eq!(field(text, "exit="), "0");
    assert_eq!(field(text, "ms="), "12");
}

#[test]
#[should_panic(expected = "no gone= in: exit=0")]
fn a_missing_field_fails_naming_the_text() {
    field("exit=0", "gone=");
}

#[test]
fn the_container_fetch_script_names_the_network_url_and_what_it_prints() {
    let script = container_fetch("dsudo", "bridge-x", "http://site.invalid/");
    assert!(script.contains("dsudo run --rm --pull=never --network bridge-x probe:local"));
    assert!(script.contains("wget -T 10 -q -O - http://site.invalid/"));
    assert!(script.contains("exit=$? ms="));
}

#[test]
fn the_helper_modes_of_a_vm_test_program() {
    assert_eq!(
        format!("{:?}", ssh_bridge(&[])),
        format!("{:?}", std::process::ExitCode::from(2))
    );
    assert_eq!(
        format!("{:?}", ssh_bridge(&["/no/such/endpoint"])),
        format!("{:?}", std::process::ExitCode::FAILURE)
    );
    assert_eq!(
        format!("{:?}", ssh_bridge(&["--closed", "not-running"])),
        format!("{:?}", std::process::ExitCode::FAILURE)
    );
    assert_eq!(
        format!("{:?}", ssh_bridge(&["--closed", "nonsense"])),
        format!("{:?}", std::process::ExitCode::from(2))
    );
}

#[test]
fn a_code_server_release_is_the_folder_the_variable_names() {
    assert_eq!(
        code_server_release_in(Some(OsString::from("/opt/code-server"))),
        PathBuf::from("/opt/code-server")
    );
    let _ = std::panic::catch_unwind(code_server_release);
}

#[test]
#[should_panic(expected = "PUDDLE_CODE_SERVER_DIR")]
fn a_missing_code_server_release_fails_the_test_that_asked() {
    code_server_release_in(None);
}

#[test]
fn an_archived_release_names_an_archive_that_unpacks_to_the_release_folder() {
    use sha2::Digest as _;
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("release");
    std::fs::create_dir_all(folder.join("bin")).unwrap();
    std::fs::write(folder.join("bin/code-server"), "#!/bin/sh\n").unwrap();
    std::fs::write(folder.join("package.json"), "{}").unwrap();
    std::fs::write(folder.join("code-server.json"), r#"{"version": "4.1.0"}"#).unwrap();
    let out = tmp.path().join("out");
    std::fs::create_dir(&out).unwrap();
    assert_eq!(code_server_archived_release(&folder, &out), out);
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("code-server.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], "4.1.0");
    let archive = out.join("code-server.tar.zst");
    assert_eq!(manifest["archive"]["file"], "code-server.tar.zst");
    assert_eq!(manifest["archive"]["files"], 2);
    assert_eq!(manifest["archive"]["bytes"], 12);
    assert_eq!(
        manifest["archive"]["sha256"],
        puddle_types::hex_lower(&sha2::Sha256::digest(std::fs::read(&archive).unwrap()))
    );
    let mut names: Vec<String> = tar::Archive::new(
        zstd::stream::read::Decoder::new(std::fs::File::open(&archive).unwrap()).unwrap(),
    )
    .entries()
    .unwrap()
    .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
    .collect();
    names.sort();
    assert_eq!(names, ["bin", "bin/code-server", "package.json"]);
}

static RAN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

fn alpha() {
    RAN.lock().unwrap().push("alpha");
}

fn beta() {
    RAN.lock().unwrap().push("beta");
}

fn run(args: &[&str]) -> (String, Vec<&'static str>) {
    RAN.lock().unwrap().clear();
    let code = run_cases_with(
        &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>(),
        &[
            ("alpha_case", alpha),
            ("beta_case", beta),
            ("alpha_two", alpha),
        ],
    );
    (format!("{code:?}"), RAN.lock().unwrap().clone())
}

#[test]
fn a_plain_vm_test_program_lists_selects_and_bridges() {
    let ok = format!("{:?}", std::process::ExitCode::SUCCESS);
    // One test at a time: the cases share one record.
    assert_eq!(run(&[]), (ok.clone(), vec!["alpha", "beta", "alpha"]));
    assert_eq!(run(&["--list"]), (ok.clone(), vec![]));
    assert_eq!(run(&["--list", "--ignored"]), (ok.clone(), vec![]));
    assert_eq!(run(&["beta"]), (ok.clone(), vec!["beta"]));
    assert_eq!(run(&["alpha"]), (ok.clone(), vec!["alpha", "alpha"]));
    assert_eq!(run(&["--exact", "alpha"]), (ok.clone(), vec![]));
    assert_eq!(run(&["--exact", "alpha_two"]), (ok.clone(), vec!["alpha"]));
    assert_eq!(run(&["--nocapture", "beta_case"]), (ok, vec!["beta"]));
    assert_eq!(
        run(&["ssh-bridge"]).0,
        format!("{:?}", std::process::ExitCode::from(2))
    );
    let _ = run_cases(&[]);
}

#[tokio::test]
async fn the_connection_records_of_a_host_are_the_audit_entries_that_name_it() {
    let (url, _server) = serve_json(
        r#"{"entries":[
            {"record":{"host":"a.invalid","port":443}},
            {"record":{"host":"b.invalid","port":443}},
            {"record":{"port":80}},
            {"line":"no record"},
            {"record":{"host":"a.invalid","port":80}}
        ]}"#,
    )
    .await;
    let api = Api::new(&url, "t");
    let records = connections(&api, "w", "a.invalid").await;
    let ports: Vec<u64> = records
        .iter()
        .map(|r| r["port"].as_u64().unwrap())
        .collect();
    assert_eq!(ports, [443, 80]);
}

#[tokio::test]
#[should_panic(expected = "an entries list")]
async fn an_audit_page_without_entries_fails_the_test() {
    let (url, _server) = serve_json("{}").await;
    connections(&Api::new(&url, "t"), "w", "a.invalid").await;
}

/// An event stream whose server writes `records`, one `workspace_progress` event each.
async fn progress_stream(records: &[(&str, &str)]) -> Events {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut text = String::new();
    for (workspace, step) in records {
        let _ = write!(
            text,
            "data: {{\"type\":\"workspace_progress\",\"workspace\":\"{workspace}\",\"step\":\"{step}\"}}\n\n"
        );
    }
    tokio::spawn(async move {
        let (mut conn, _) = listener.accept().await.unwrap();
        conn.write_all(text.as_bytes()).await.unwrap();
        // Hold the connection: the reader decides when it is done.
        std::future::pending::<()>().await;
    });
    Events::over(TcpStream::connect(addr).await.unwrap())
}

#[tokio::test]
async fn all_ended_returns_the_last_step_of_every_workspace_once() {
    let mut events = progress_stream(&[
        ("one", "pull"),
        ("two", "done"),
        ("one", "failed"),
        ("two", "failed"),
    ])
    .await;
    let names = vec!["one".to_owned(), "two".to_owned()];
    let done = all_ended(&mut events, &names, Duration::from_secs(5)).await;
    assert_eq!(
        done,
        [
            ("two".to_owned(), "done".to_owned()),
            ("one".to_owned(), "failed".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_hermetic_host_resolves_no_name_so_the_connect_leaves_it_to_the_proxy() {
    let options = hermetic_options();
    let chain = puddle_upstream::Chain::with_lookup(
        puddle_upstream::Discovery::new(
            puddle_upstream::FakeOs::new(puddle_upstream::ProxyConfig::default()),
            puddle_upstream::Config::default(),
        ),
        Arc::new(puddle_upstream::NoAuth),
        puddle_upstream::ChainConfig::default(),
        options.host_lookup.unwrap(),
    );
    let destination =
        puddle_upstream::Destination::new(puddle_upstream::Scheme::Http, "x.invalid", 80);
    let result =
        puddle_upstream::host::connect(&chain, &destination, puddle_upstream::Form::Tunnel).await;
    assert!(
        result.is_err(),
        "no address, no proxy: nothing to connect to"
    );
}
