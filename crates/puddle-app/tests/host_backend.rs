// SPDX-License-Identifier: AGPL-3.0-or-later
//! The shell over the Puddle host: the host prepared the way the program does it, started on a
//! fake sandbox runtime, the main window opened on it (Tauri's mock runtime), and the quit sequence.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] fns run only in tests; a panic is how a test fails"
)]

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};

use puddle_api::ConnectionInfo;
use puddle_certs::CorporateRoots;
use puddle_certs::devcert::GuestDevCert;
use puddle_compute::fake::FakeRuntime;
use puddle_host::{
    GuestCertSource, HostError, HostOptions, Platform, RuntimeFactory, RuntimeInputs,
    SHUTDOWN_STEPS,
};
use puddle_runtime::{RuntimeLayout, RuntimeVersion};
use puddle_secrets::MemoryStore;
use puddle_upstream::{Discovery, FakeOs, ProxyConfig};
use tauri::test::{MockRuntime, mock_builder};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use puddle_app::backend::{Backend, BackendError, Source};
use puddle_app::sandbox_window::SandboxWindows;
use puddle_app::window::MAIN_LABEL;
use puddle_app::{Options, ShellError, context, shell, with_plugins};

/// The machine as the host's synchronous phase sees it: records what it was asked, changes
/// nothing (the process environment stays as the test harness has it).
#[derive(Default)]
struct Machine {
    asked: Mutex<Vec<&'static str>>,
}

impl Machine {
    fn asked(&self) -> Vec<&'static str> {
        self.asked.lock().unwrap().clone()
    }
}

impl Platform for Machine {
    fn check_runtime(&self, _: &RuntimeLayout, _: &RuntimeVersion) -> Result<(), HostError> {
        self.asked.lock().unwrap().push("check_runtime");
        Ok(())
    }

    fn corporate_roots(&self) -> Result<CorporateRoots, HostError> {
        self.asked.lock().unwrap().push("corporate_roots");
        Ok(CorporateRoots::default())
    }
}

/// Opens the fake sandbox runtime in place of msb.
struct FakeFactory(FakeRuntime);

impl RuntimeFactory for FakeFactory {
    type Runtime = FakeRuntime;

    fn open(
        &self,
        _: RuntimeInputs<'_>,
    ) -> impl Future<Output = Result<FakeRuntime, HostError>> + Send {
        std::future::ready(Ok(self.0.clone()))
    }
}

/// No development certificate: the host neither looks in the machine's stores nor makes one.
struct NoDevCert;

impl GuestCertSource for NoDevCert {
    fn guest_cert(&self) -> Option<GuestDevCert> {
        None
    }
}

impl puddle_services::dev_cert::DevCertService for NoDevCert {
    fn status(&self) -> puddle_services::wire::DevCertificate {
        puddle_services::wire::DevCertificate::NotChecked
    }

    fn trust(&self) -> puddle_services::wire::DevCertTrustResult {
        puddle_services::wire::DevCertTrustResult {
            dev_certificate: puddle_services::wire::DevCertificate::NotChecked,
            detail: None,
            waiting: false,
        }
    }
}

/// What the host takes in a test: no system proxy settings, no credential store, no certificate
/// stores of this machine.
fn hermetic() -> HostOptions {
    let mut options = HostOptions::default();
    options.discovery = Some(Discovery::new(
        FakeOs::new(ProxyConfig::default()),
        puddle_upstream::Config::default(),
    ));
    options.secret_store = Some(Arc::new(MemoryStore::new()));
    options.dev_cert = Some(Arc::new(NoDevCert));
    // No name resolves on this machine's DNS and no real `az` runs: the system check and the
    // host's own connections never wait on the network.
    options.host_lookup = Some(puddle_upstream::HostLookup::new(|_, _| async {
        Err(std::io::Error::other("no names resolve in a hermetic host"))
    }));
    options.az_search_path = Some(std::ffi::OsString::new());
    options
}

/// The options of a run over its own data folder, with a stand-in guest agent (no machine boots).
fn options_in(dir: &Path) -> Options {
    let agent = dir.join("puddle-agent");
    std::fs::write(&agent, b"#!agent\n").unwrap();
    Options {
        data_dir: Some(dir.join("data")),
        agent: Some(agent),
        ..Options::default()
    }
}

fn start(options: &Options, machine: &Machine) -> Result<Backend, BackendError> {
    let source = Source::prepare(options, machine);
    tauri::async_runtime::block_on(source.start_with(
        options,
        &FakeFactory(FakeRuntime::new()),
        hermetic(),
    ))
}

fn app() -> tauri::App<MockRuntime> {
    with_plugins(mock_builder()).build(context()).unwrap()
}

/// One HTTP/1.1 GET with the token; returns the status code and the body.
fn get(url: &url::Url, token: &str, path: &str) -> (u16, String) {
    tauri::async_runtime::block_on(async {
        let host = format!("127.0.0.1:{}", url.port().unwrap());
        let mut stream = TcpStream::connect(&host).await.unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, body.to_owned())
    })
}

/// One HTTP/1.1 POST with the token; returns the status code and the body.
fn post(url: &url::Url, token: &str, path: &str, content_type: &str, body: &[u8]) -> (u16, String) {
    tauri::async_runtime::block_on(async {
        let host = format!("127.0.0.1:{}", url.port().unwrap());
        let mut stream = TcpStream::connect(&host).await.unwrap();
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.unwrap();
        let reply = String::from_utf8_lossy(&reply).into_owned();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (
            head.split(' ').nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    })
}

/// A backup archive of a data folder that a host started and stopped once.
fn backup_of_a_fresh_machine() -> Vec<u8> {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let backend = start(&options, &Machine::default()).unwrap();
    tauri::async_runtime::block_on(backend.shutdown()).unwrap();
    let mut archive =
        puddle_host::backup_archive(&puddle_host::HostPaths::new(dir.path().join("data"))).unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut archive.file, &mut bytes).unwrap();
    bytes
}

#[test]
fn a_confirmed_restore_restarts_the_app_and_a_started_host_alone_does_not() {
    let backup = backup_of_a_fresh_machine();
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let backend = start(&options, &Machine::default()).unwrap();
    let app = app();
    let (restarted, seen) = std::sync::mpsc::channel();
    shell::restart_on_restore(app.handle(), &backend, move |_| {
        restarted.send(()).unwrap();
    });
    let (url, token) = (backend.url().clone(), backend.token().to_owned());

    let (status, body) = post(
        &url,
        &token,
        "/api/restore/preview",
        "application/gzip",
        &backup,
    );
    assert_eq!(status, 200, "{body}");
    assert!(
        seen.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "choosing the file does not restart the app"
    );
    let staging: serde_json::Value = serde_json::from_str(&body).unwrap();
    let confirm = serde_json::json!({"staging_id": staging["staging_id"], "mode": "add"});
    let (status, body) = post(
        &url,
        &token,
        "/api/restore/apply",
        "application/json",
        confirm.to_string().as_bytes(),
    );
    assert_eq!(status, 200, "{body}");
    seen.recv_timeout(std::time::Duration::from_secs(10))
        .expect("the confirmed restore restarts the app");
    tauri::async_runtime::block_on(backend.shutdown()).unwrap();
}

#[test]
fn the_window_opens_on_the_hosts_api_with_its_token_and_the_system_check_answers() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let machine = Machine::default();
    let backend = start(&options, &machine).unwrap();
    assert_eq!(machine.asked(), ["check_runtime", "corporate_roots"]);
    let app = app();
    shell::open(app.handle(), &options, backend).unwrap();

    let backend = app.state::<Backend>();
    assert_eq!(
        backend.open_terminals(),
        0,
        "no terminal is open in a fresh host"
    );
    let window = app.get_webview_window(MAIN_LABEL).unwrap();
    assert_eq!(&window.url().unwrap(), backend.url());
    assert_eq!(backend.url().host_str(), Some("127.0.0.1"));
    // The host writes the connection file in the data folder on every start, desktop app included.
    let file = ConnectionInfo::read(&dir.path().join("data").join("api.json")).unwrap();
    assert_eq!(file.token.expose(), backend.token());

    // The fixture has no system check (503); the host runs `puddle doctor`'s checks.
    let (status, body) = get(backend.url(), backend.token(), "/api/doctor?boot=false");
    assert_eq!(status, 200, "{body}");
    let report: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(
        report["checks"].as_array().is_some_and(|c| !c.is_empty()),
        "{body}"
    );
    let (status, body) = get(backend.url(), backend.token(), "/api/workspaces");
    assert_eq!((status, body.as_str()), (200, r#"{"workspaces":[]}"#));
    shell::stop(app.handle());
}

#[test]
fn a_started_shell_has_the_windows_the_launcher_opens_into() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let app = app();
    assert!(app.try_state::<SandboxWindows>().is_none());
    let source = Source::prepare(&options, &Machine::default());
    shell::start_with(
        app.handle(),
        &options,
        source,
        &FakeFactory(FakeRuntime::new()),
    )
    .unwrap();
    // The host's own launcher is the shell's: its windows exist and none is open.
    let windows = app.state::<SandboxWindows>();
    assert_eq!(windows.open_count(&"demo".parse().unwrap()), 0);
    shell::stop(app.handle());
}

#[test]
fn quitting_stops_the_host_in_order_and_frees_its_data_folder() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let app = app();
    shell::open(
        app.handle(),
        &options,
        start(&options, &Machine::default()).unwrap(),
    )
    .unwrap();
    // The mock window system never reports a destroyed window back, so the editor window's end
    // shows only in a real one; here it is the quit's first step.
    let editor = WebviewUrl::External("http://127.0.0.1:1/".parse().unwrap());
    WebviewWindowBuilder::new(app.handle(), "vs-demo", editor)
        .build()
        .unwrap();
    let port = app.state::<Backend>().url().port().unwrap();
    let token = app.state::<Backend>().token().to_owned();
    // The probe below only proves a stop when it can see a running host.
    assert_eq!(
        puddle_test_kit::http_status(([127, 0, 0, 1], port).into(), "/api/workspaces", &token),
        Some(200),
        "the running host answers its own token"
    );

    let stopped = shell::stop(app.handle()).unwrap();
    assert_eq!(stopped.steps, SHUTDOWN_STEPS);
    assert_eq!(stopped.operations_ended, 0);
    // Not "nothing accepts on the port": the port is the system's pick, and another test's socket
    // can take it the moment the host lets go (seen on a Windows runner). The host no longer
    // answers its own token.
    assert_ne!(
        puddle_test_kit::http_status(([127, 0, 0, 1], port).into(), "/api/workspaces", &token),
        Some(200)
    );
    // A second exit event finds nothing left to stop.
    assert_eq!(shell::stop(app.handle()), None);
    // The host let go of the data folder: the next start gets it.
    start(&options, &Machine::default()).unwrap();
}

#[test]
fn the_backend_asks_a_workspace_s_guest_to_end_its_extension_hosts_while_the_host_runs() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let backend = start(&options, &Machine::default()).unwrap();
    let ends = backend.extension_hosts();
    let demo = puddle_types::WorkspaceId::new("demo").unwrap();

    // No workspace of that name runs: the host says so, in words.
    let reason = tauri::async_runtime::block_on(ends(demo.clone())).unwrap_err();
    assert_eq!(reason.to_string(), "the workspace is not running");

    // After the shutdown the host is gone and the handle, which does not keep it alive, says so.
    tauri::async_runtime::block_on(backend.shutdown()).unwrap();
    let reason = tauri::async_runtime::block_on(ends(demo)).unwrap_err();
    assert_eq!(reason.to_string(), "the host has stopped");
    drop(backend);
    // The handle kept nothing: the data folder is free for the next start.
    start(&options, &Machine::default()).unwrap();
}

#[test]
fn the_backend_names_no_workspace_the_host_does_not_have_and_none_once_the_host_has_stopped() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let backend = start(&options, &Machine::default()).unwrap();
    let label = backend.label();
    let demo = puddle_types::WorkspaceId::new("demo").unwrap();

    assert_eq!(tauri::async_runtime::block_on(label(demo.clone())), None);

    tauri::async_runtime::block_on(backend.shutdown()).unwrap();
    assert_eq!(tauri::async_runtime::block_on(label(demo)), None);
}

#[test]
fn the_tray_lists_the_hosts_workspaces_and_refuses_an_entry_for_one_it_does_not_have() {
    use puddle_app::tray_workspaces::{Act, ActError};

    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let backend = start(&options, &Machine::default()).unwrap();
    let tray = backend.tray_workspaces().expect("a host has workspaces");
    let demo = puddle_types::WorkspaceId::new("demo").unwrap();

    assert_eq!(tauri::async_runtime::block_on(tray.list()), []);
    let refused = tauri::async_runtime::block_on(tray.act(Act::Start, demo.clone())).unwrap_err();
    assert!(
        matches!(refused, ActError::NoSuchWorkspace),
        "no such workspace: {refused}"
    );

    // After the shutdown the menu's handle does not keep the host: it lists nothing and says the
    // app is closing.
    tauri::async_runtime::block_on(backend.shutdown()).unwrap();
    drop(backend);
    assert_eq!(tauri::async_runtime::block_on(tray.list()), []);
    let closing = tauri::async_runtime::block_on(tray.act(Act::Stop, demo)).unwrap_err();
    assert!(matches!(closing, ActError::Closing), "closing: {closing}");
}

/// The host's start-up and quit run on the program's main thread (the setup hook and the exit
/// hook), whose stack `build.rs` links at 8 MiB on Windows. Here they run on a thread with half of
/// that, so the program keeps at least twice what the work needs. A debug build on Windows needs
/// about 1.04 MB (the API router's schema builders hold the largest frames), so Windows'
/// default 1 MiB does not fit; the Windows smoke test checks the program's real main thread.
#[test]
fn the_host_starts_and_stops_on_half_the_programs_main_thread_stack() {
    let main_stack: usize = env!("PUDDLE_MAIN_STACK_BYTES").parse().unwrap();
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let app = app();
    let handle = app.handle().clone();
    let source = Source::prepare(&options, &Machine::default());
    let stopped = std::thread::Builder::new()
        .stack_size(main_stack / 2)
        .spawn(move || {
            shell::start(&handle, &options, source).unwrap();
            shell::stop(&handle)
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(stopped.unwrap().steps, SHUTDOWN_STEPS);
}

#[test]
fn a_second_shell_on_the_same_data_folder_says_why_and_opens_no_window() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let first = start(&options, &Machine::default()).unwrap();

    let app = app();
    let machine = Machine::default();
    let err =
        shell::start(app.handle(), &options, Source::prepare(&options, &machine)).unwrap_err();
    assert!(
        matches!(
            err,
            ShellError::Backend(BackendError::Host(HostError::DataFolder(_)))
        ),
        "{err}"
    );
    assert_eq!(machine.asked(), Vec::<&str>::new());
    assert!(app.get_webview_window(MAIN_LABEL).is_none());
    tauri::async_runtime::block_on(first.shutdown());
}

/// The bytes of every file in `dir` named `puddle.db*` (the database and any journal beside it),
/// by name.
fn database_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("puddle.db"))
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn an_old_app_on_data_a_newer_puddle_saved_says_so_and_leaves_the_database_as_it_was() {
    let dir = puddle_test_kit::private_tempdir();
    let options = options_in(dir.path());
    let data = dir.path().join("data");
    // A database the way a clean quit leaves it, then marked as a newer Puddle's: SQLite keeps
    // `user_version` in the header, 4 bytes big-endian at offset 60.
    tauri::async_runtime::block_on(start(&options, &Machine::default()).unwrap().shutdown());
    let newer = puddle_store::SCHEMA_VERSION + 1;
    let path = data.join("puddle.db");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[60..64].copy_from_slice(&newer.to_be_bytes());
    std::fs::write(&path, bytes).unwrap();
    let before = database_files(&data);

    let app = app();
    let err = shell::start(
        app.handle(),
        &options,
        Source::prepare(&options, &Machine::default()),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ShellError::Backend(BackendError::Host(HostError::Store(
                puddle_store::StoreError::SchemaTooNew { found, .. }
            ))) if found == newer
        ),
        "{err}"
    );
    // What the user is shown (a message box in a release build, which has no console).
    let shown = puddle_app::report_startup_failure(&options, &err);
    assert!(shown.contains("saved by a newer Puddle"), "{shown}");
    assert!(shown.contains(&newer.to_string()), "{shown}");
    assert!(app.get_webview_window(MAIN_LABEL).is_none());
    // Not one byte of the database, nor a journal beside it, changed.
    assert!(before == database_files(&data), "the database changed");
}

#[cfg(feature = "fixture")]
#[test]
fn the_fixture_never_asks_the_machine() {
    let machine = Machine::default();
    let options = Options {
        fixture: true,
        ..Options::default()
    };
    assert!(matches!(
        Source::prepare(&options, &machine),
        Source::Fixture
    ));
    assert_eq!(machine.asked(), Vec::<&str>::new());
}

#[cfg(not(feature = "fixture"))]
#[test]
fn a_build_without_the_fixture_refuses_to_show_it() {
    let options = Options {
        fixture: true,
        ..Options::default()
    };
    let err = tauri::async_runtime::block_on(Source::Fixture.start(&options)).unwrap_err();
    assert!(matches!(err, BackendError::NoFixture), "{err}");
}
