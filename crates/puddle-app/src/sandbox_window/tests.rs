// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Mutex;

use puddle_types::fixture;

use super::*;
use size::EditorSize;

fn workspace(name: &str) -> WorkspaceId {
    WorkspaceId::new(name).unwrap()
}

fn policy() -> OriginPolicy {
    OriginPolicy::new(&Url::parse("http://demo.localhost:4800/").unwrap(), None)
}

#[test]
fn the_hooks_show_in_debug_output_without_their_closures() {
    let Fixture { windows, .. } = fixture();
    assert!(format!("{windows:?}").contains("Hooks"));
}

#[test]
fn a_workspace_window_has_a_label_the_main_window_never_has() {
    assert_eq!(label(&workspace("demo")), "vs-demo");
    assert!(is_sandbox_label("vs-demo"));
    assert!(is_sandbox_label("vs-demo:3"));
    assert!(!is_sandbox_label(crate::window::MAIN_LABEL));
    assert!(remembers_place(crate::window::MAIN_LABEL));
    assert!(!remembers_place("vs-demo"));
}

#[test]
fn a_further_window_has_a_label_no_workspace_can_have() {
    // `vs-demo-1` is the first window of the workspace `demo-1`; the further windows of `demo`
    // use a colon, which a workspace name cannot hold.
    let demo = workspace("demo");
    assert_eq!(popup_label(&demo, 1), "vs-demo:1");
    assert!(belongs_to("vs-demo", &demo));
    assert!(belongs_to("vs-demo:1", &demo));
    assert!(!belongs_to("vs-demo-1", &demo));
    assert!(!belongs_to("vs-demo2", &demo));
    assert!(!belongs_to("main", &demo));
    assert!(WorkspaceId::new("demo:1").is_err());
}

#[test]
fn each_workspace_has_a_data_folder_of_its_own_that_goes_with_it() {
    let root = tempfile::tempdir().unwrap();
    let (a, b) = (workspace("alpha"), workspace("beta"));
    assert_ne!(data_folder(root.path(), &a), data_folder(root.path(), &b));
    std::fs::create_dir_all(data_folder(root.path(), &a).join("EBWebView")).unwrap();
    std::fs::create_dir_all(data_folder(root.path(), &b)).unwrap();
    // The windows on forwarded ports keep their data beside the editor's, and go with it.
    let apps = forward_data_folder(&data_folder(root.path(), &a));
    std::fs::create_dir_all(apps.join("EBWebView")).unwrap();
    let others = forward_data_folder(&data_folder(root.path(), &b));
    std::fs::create_dir_all(&others).unwrap();
    delete_data_folder(root.path(), &a).unwrap();
    assert!(!data_folder(root.path(), &a).exists());
    assert!(!apps.exists());
    assert!(data_folder(root.path(), &b).exists());
    assert!(others.exists());
    // Already gone is fine.
    delete_data_folder(root.path(), &a).unwrap();
}

#[test]
fn a_data_folder_that_cannot_be_removed_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let w = workspace("alpha");
    // A file where the folder should be: `remove_dir_all` says it is not a directory.
    std::fs::write(data_folder(root.path(), &w), b"x").unwrap();
    assert!(delete_data_folder(root.path(), &w).is_err());
}

#[test]
fn the_editor_s_own_pages_become_windows_and_nothing_else_does() {
    let p = policy();
    let class = |u: &str| classify_new_window(&p, &Url::parse(u).unwrap());
    // VS Code's "New Window".
    assert_eq!(
        class("http://demo.localhost:4800/?folder=/work"),
        NewWindow::Create
    );
    // The guest's port proxy: Puddle's own forward, never the webview's pop-up.
    let forward = |u: &str| NewWindow::Forward(Url::parse(u).unwrap());
    assert_eq!(
        class("http://demo.localhost:4800/proxy/5173/"),
        forward("http://5173.demo.localhost:4800/")
    );
    assert_eq!(
        class("http://demo.localhost:4800/absproxy/5173/x"),
        forward("http://5173.demo.localhost:4800/absproxy/5173/x")
    );
    // A link that names no port stays what it was: the default browser.
    assert_eq!(
        class("http://demo.localhost:4800/proxy/web/"),
        NewWindow::External
    );
    // Another origin, even another workspace's.
    assert_eq!(
        class("https://github.com/login/device"),
        NewWindow::External
    );
    assert_eq!(class("http://other.localhost:4800/"), NewWindow::External);
    assert_eq!(class("http://demo.localhost:4801/"), NewWindow::External);
    // Things that are not an address to open.
    for refused in [
        "about:blank",
        "blob:http://demo.localhost:4800/1f2e",
        "http://tauri.localhost/index.html",
        "file:///c:/windows/win.ini",
        "javascript:alert(1)",
        "mailto:a@example.org",
    ] {
        assert_eq!(class(refused), NewWindow::Refuse, "{refused}");
    }
}

#[test]
fn an_app_window_on_a_forwarded_port_does_not_decide_when_the_editor_is_done() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, ended } = fixture();
    let t = mock_target("demo", data.path());
    // The editor's window and an app's window; the app's is counted apart.
    windows.open(&app, &t).unwrap();
    windows.new_window(
        app.handle(),
        &t,
        &Url::parse("http://demo.localhost:4800/proxy/5173/").unwrap(),
        None,
    );
    assert_eq!(app.webview_windows().len(), 2);
    assert_eq!(windows.open_count(&t.workspace), 1);
    assert_eq!(windows.forward_open_count(&t.workspace), 1);
    // The editor's window ends: the cleanup runs although the app's window is still open.
    windows.on_event(t.workspace.clone())(&WindowEvent::Destroyed);
    assert_eq!(*ended.lock().unwrap(), ["demo"]);
    // A window the app itself opens on its own origin is an app window too.
    let forwarded = forward_target(&t, &Url::parse("http://5173.demo.localhost:4800/").unwrap());
    assert!(is_forward(&forwarded));
    assert!(!is_forward(&t));
}

#[test]
fn a_window_on_a_forwarded_port_is_the_guests_own_app_with_nothing_of_the_editors() {
    let editor = Target {
        cookie: Some(SessionCookie::new("code-server-session", "abc")),
        settings: WindowSettings {
            zoom_hotkeys: false,
            clipboard_read: ClipboardRead::Allow,
        },
        ..target("demo", Path::new("/data"), None)
    };
    let address = Url::parse("http://5173.demo.localhost:4800/a/b?c=1#d").unwrap();
    let forwarded = forward_target(&editor, &address);
    assert_eq!(
        forwarded.origin.as_str(),
        "http://5173.demo.localhost:4800/"
    );
    assert_eq!(forwarded.workspace, editor.workspace);
    assert!(
        forwarded.cookie.is_none(),
        "the editor's sign-in stays with the editor"
    );
    // A page of the guest's does not read the clipboard unasked, whatever the editor may.
    assert_eq!(forwarded.settings.clipboard_read, ClipboardRead::Ask);
    assert!(!forwarded.settings.zoom_hotkeys);
    for (set, expected) in [
        (ClipboardRead::Ask, ClipboardRead::Ask),
        (ClipboardRead::Deny, ClipboardRead::Deny),
    ] {
        let mut again = editor.clone();
        again.settings.clipboard_read = set;
        assert_eq!(
            forward_target(&again, &address).settings.clipboard_read,
            expected
        );
    }
    assert_ne!(forwarded.data_folder, editor.data_folder);
    assert_eq!(forwarded.data_folder.file_name().unwrap(), "demo.forward");
    assert_eq!(forwarded.data_folder.parent(), editor.data_folder.parent());
    assert_eq!(forwarded.debug_port, None);
    let probed = Target {
        debug_port: Some(9334),
        ..editor
    };
    assert_eq!(
        forward_target(&probed, &address).debug_port,
        Some(9335),
        "the app's browser process gets a DevTools port of its own"
    );
}

#[test]
fn a_forward_address_keeps_the_rest_of_the_link_and_only_a_real_port_gets_one() {
    let url = |u: &str| Url::parse(u).unwrap();
    let rewrite = |u: &str| forward_url(&url(u)).map(String::from);
    assert_eq!(
        rewrite("http://demo.localhost:4800/proxy/5173/a%20b/c?x=1&y=%2F#frag").as_deref(),
        Some("http://5173.demo.localhost:4800/a%20b/c?x=1&y=%2F#frag")
    );
    // No slash after the port: the app's root.
    assert_eq!(
        rewrite("http://demo.localhost:4800/proxy/80").as_deref(),
        Some("http://80.demo.localhost:4800/")
    );
    assert_eq!(
        rewrite("http://demo.localhost:4800/absproxy/65535").as_deref(),
        Some("http://65535.demo.localhost:4800/absproxy/65535")
    );
    for bad in [
        "/proxy/",
        "/proxy/0/",
        "/proxy/00080/",
        "/proxy/65536/",
        "/proxy/-1/",
        "/proxy/+80/",
        "/proxy/80a/",
        "/proxy/%38%30/",
        "/absproxy/",
        "/other/80/",
        "/",
    ] {
        assert_eq!(
            rewrite(&format!("http://demo.localhost:4800{bad}")),
            None,
            "{bad}"
        );
    }
}

#[test]
fn on_a_forwarded_app_s_origin_proxy_paths_are_the_app_s_own() {
    let policy = OriginPolicy::new(
        &Url::parse("http://5173.demo.localhost:4800/").unwrap(),
        None,
    );
    let class = |u: &str| classify(&policy, &Url::parse(u).unwrap(), false);
    assert_eq!(
        class("http://5173.demo.localhost:4800/proxy/80/"),
        NewWindow::Create
    );
    // The editor's origin is another origin from here, and so is another port's.
    assert_eq!(
        class("http://demo.localhost:4800/proxy/80/"),
        NewWindow::External
    );
    assert_eq!(class("http://80.demo.localhost:4800/"), NewWindow::External);
}

#[test]
fn a_script_s_clipboard_read_follows_the_setting_and_only_local_fonts_are_always_allowed() {
    let with = |clipboard_read| WindowSettings {
        zoom_hotkeys: true,
        clipboard_read,
    };
    let clip = PermissionKind::ClipboardRead;
    assert_eq!(
        permission_response(&with(ClipboardRead::Allow), &clip),
        PermissionResponse::Allow
    );
    assert_eq!(
        permission_response(&with(ClipboardRead::Deny), &clip),
        PermissionResponse::Deny
    );
    // Ask: the webview's own prompt, which keeps the answer per data folder.
    assert_eq!(
        permission_response(&with(ClipboardRead::Ask), &clip),
        PermissionResponse::Default
    );
    for setting in [
        ClipboardRead::Allow,
        ClipboardRead::Deny,
        ClipboardRead::Ask,
    ] {
        assert_eq!(
            permission_response(&with(setting), &PermissionKind::LocalFonts),
            PermissionResponse::Allow,
            "local fonts with {setting:?}"
        );
        for other in [PermissionKind::Geolocation, PermissionKind::Notifications] {
            assert_eq!(
                permission_response(&with(setting), &other),
                PermissionResponse::Default,
                "{other:?} with {setting:?}"
            );
        }
    }
}

#[test]
fn the_settings_come_from_the_workspace_s_effective_values() {
    let mut global = puddle_settings::GlobalSettings::default();
    global.workspace_defaults.zoom_hotkeys = Some(false);
    global.workspace_defaults.clipboard_read = Some(ClipboardRead::Deny);
    let effective = puddle_settings::resolve(&global, None);
    assert_eq!(
        WindowSettings::from(&effective),
        WindowSettings {
            zoom_hotkeys: false,
            clipboard_read: ClipboardRead::Deny
        }
    );
    let defaults = puddle_settings::resolve(&puddle_settings::GlobalSettings::default(), None);
    assert_eq!(
        WindowSettings::from(&defaults),
        WindowSettings {
            zoom_hotkeys: true,
            clipboard_read: ClipboardRead::Ask
        }
    );
}

type Sink = Arc<dyn Fn(&Url) + Send + Sync>;

fn recorder() -> (Sink, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    (
        Arc::new(move |u: &Url| sink.lock().unwrap().push(u.to_string())),
        seen,
    )
}

/// A `new_window` hook that writes `<workspace>:ok` or `<workspace>:err:<reason>`.
fn window_recorder() -> (NewWindowReport, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    (
        Arc::new(move |w: &WorkspaceId, end: Result<(), &str>| {
            sink.lock().unwrap().push(match end {
                Ok(()) => format!("{w}:ok"),
                Err(reason) => format!("{w}:err:{reason}"),
            });
        }),
        seen,
    )
}

struct Fixture {
    windows: SandboxWindows,
    ended: Arc<Mutex<Vec<String>>>,
}

fn fixture() -> Fixture {
    let (open_external, _) = recorder();
    let (refused, _) = recorder();
    let ended = Arc::new(Mutex::new(Vec::new()));
    let sink = ended.clone();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        new_window: Arc::new(|_, _| {}),
        last_closed: Arc::new(move |w| sink.lock().unwrap().push(w.to_string())),
        download: Arc::new(|_| {}),
    });
    Fixture { windows, ended }
}

#[test]
fn the_cleanup_hook_runs_when_the_last_window_of_a_workspace_is_gone() {
    let Fixture { windows, ended } = fixture();
    let (a, b) = (workspace("alpha"), workspace("beta"));
    windows.opened(&a);
    windows.opened(&a);
    windows.opened(&b);
    assert_eq!((windows.open_count(&a), windows.open_count(&b)), (2, 1));
    windows.closed(&a);
    assert!(ended.lock().unwrap().is_empty(), "alpha still has a window");
    windows.closed(&a);
    assert_eq!(*ended.lock().unwrap(), ["alpha"]);
    assert_eq!(windows.open_count(&a), 0);
    // A window that was never counted does not end anything.
    windows.closed(&a);
    assert_eq!(*ended.lock().unwrap(), ["alpha"]);
    windows.closed(&b);
    assert_eq!(*ended.lock().unwrap(), ["alpha", "beta"]);
}

#[test]
fn once_the_quit_has_begun_a_last_window_ends_without_the_hook_and_the_open_ones_are_named() {
    let Fixture { windows, ended } = fixture();
    let (a, b) = (workspace("beta"), workspace("alpha"));
    windows.opened(&a);
    windows.opened(&b);
    windows.opened(&b);
    assert_eq!(windows.begin_quit(), [b.clone(), a.clone()]);
    windows.closed(&a);
    windows.closed(&b);
    windows.closed(&b);
    assert!(ended.lock().unwrap().is_empty(), "the quit asks itself");
    assert_eq!((windows.open_count(&a), windows.open_count(&b)), (0, 0));
    assert_eq!(windows.begin_quit(), []);
}

#[test]
fn a_window_is_titled_with_the_display_name_not_the_id() {
    let named = Target {
        display_name: "Shop API ü".to_owned(),
        ..target("a1b2c3", Path::new("/data"), None)
    };
    assert_eq!(window_title(&named.display_name), "Shop API ü - Puddle");
    assert_eq!(named.workspace.as_str(), "a1b2c3");
}

fn target(name: &str, data: &Path, cookie: Option<SessionCookie>) -> Target {
    Target {
        workspace: workspace(name),
        display_name: name.to_owned(),
        origin: Url::parse(&format!("http://{name}.localhost:4800/")).unwrap(),
        data_folder: data.join(name),
        settings: WindowSettings {
            zoom_hotkeys: true,
            clipboard_read: ClipboardRead::Ask,
        },
        cookie,
        debug_port: None,
    }
}

#[test]
fn the_start_address_is_the_editor_s_root_with_the_place_as_its_only_query() {
    let origin = Url::parse("http://demo.localhost:4800/").unwrap();
    let folder = OpenTarget {
        path: "/workspace/api".into(),
    };
    assert_eq!(
        start_url(&origin, &folder).as_str(),
        "http://demo.localhost:4800/?folder=%2Fworkspace%2Fapi"
    );
    // A path made to smuggle in a second key, a path or a fragment stays one encoded value.
    let hostile = OpenTarget {
        path: "/x&folder=/etc#frag?y=/../../a b".into(),
    };
    let url = start_url(&origin, &hostile);
    assert_eq!(url.path(), "/");
    assert_eq!(url.fragment(), None);
    let pairs: Vec<_> = url.query_pairs().collect();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].0, "folder");
    assert_eq!(pairs[0].1, "/x&folder=/etc#frag?y=/../../a b");
    // The window's own policy keeps it where it is, and the origin is the one policy.
    let policy = OriginPolicy::new(&origin, None);
    for open in [&folder, &hostile] {
        assert_eq!(policy.classify(&start_url(&origin, open)), Navigation::Stay);
    }
}

#[test]
fn a_window_opens_on_the_editor_s_origin_with_its_data_folder_and_is_counted() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let t = target("demo", data.path(), None);
    let window = windows.open(&app, &t).unwrap();
    assert_eq!(window.label(), "vs-demo");
    assert_eq!(window.url().unwrap(), t.origin);
    assert!(t.data_folder.is_dir());
    assert_eq!(windows.open_count(&t.workspace), 1);
    // Open again: the same window, no second one, no second count.
    let again = windows.open(&app, &t).unwrap();
    assert_eq!(again.label(), window.label());
    assert_eq!(app.webview_windows().len(), 1);
    assert_eq!(windows.open_count(&t.workspace), 1);
}

#[test]
fn with_a_session_the_window_goes_to_the_editor_after_the_cookie_is_set() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let cookie = SessionCookie::new("code-server-session", "abc");
    let t = target("demo", data.path(), Some(cookie.clone()));
    let window = windows.open(&app, &t).unwrap();
    assert_eq!(window.url().unwrap(), t.origin);
    let set = session_cookie(&t, &cookie);
    assert_eq!(
        (
            set.name(),
            set.value(),
            set.domain(),
            set.path(),
            set.http_only()
        ),
        (
            "code-server-session",
            "abc",
            Some("demo.localhost"),
            Some("/"),
            Some(true)
        )
    );
    // The credential is never part of the address.
    assert!(!window.url().unwrap().as_str().contains("abc"));
}

#[test]
fn microsoft_s_connection_token_is_a_cookie_the_workbench_s_script_can_read() {
    let data = tempfile::tempdir().unwrap();
    let token = SessionCookie::connection_token("tok");
    let set = session_cookie(&target("demo", data.path(), Some(token.clone())), &token);
    assert_eq!(
        (set.name(), set.value(), set.domain(), set.http_only()),
        ("vscode-tkn", "tok", Some("demo.localhost"), Some(false))
    );
    assert!(!format!("{token:?}").contains("tok\""), "{token:?}");
}

#[test]
fn closing_reaches_every_window_of_the_workspace_and_no_other() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let (a, b) = (
        target("alpha", data.path(), None),
        target("beta", data.path(), None),
    );
    windows.open(&app, &a).unwrap();
    windows.open(&app, &b).unwrap();
    let mut labels: Vec<_> = SandboxWindows::windows_of(&app, &a.workspace)
        .iter()
        .map(|w| w.label().to_owned())
        .collect();
    labels.sort();
    assert_eq!(labels, ["vs-alpha"]);
    assert_eq!(
        SandboxWindows::windows_of(&app, &workspace("nothing-open")).len(),
        0
    );
    // The mock window system never acts on a close request, so only that it is asked shows here.
    assert_eq!(windows.close(&app, &a.workspace), 1);
    assert_eq!(windows.close(&app, &workspace("nothing-open")), 0);
}

fn mock_target(name: &str, data: &Path) -> Arc<Target> {
    Arc::new(target(name, data, None))
}

#[test]
fn a_new_window_request_creates_a_guarded_window_or_goes_to_the_browser_or_is_dropped() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let (open_external, opened) = recorder();
    let (refused, refusals) = recorder();
    let (new_window, ends) = window_recorder();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        new_window,
        last_closed: Arc::new(|_| {}),
        download: Arc::new(|_| {}),
    });
    let t = mock_target("demo", data.path());
    let ask = |url: &str| windows.new_window(app.handle(), &t, &Url::parse(url).unwrap(), None);
    // VS Code's "New Window": a window of its own label, counted with the first.
    assert!(matches!(
        ask("http://demo.localhost:4800/?folder=/work"),
        NewWindowResponse::Create { .. }
    ));
    assert!(app.get_webview_window("vs-demo:0").is_some());
    assert!(matches!(
        ask("http://demo.localhost:4800/"),
        NewWindowResponse::Create { .. }
    ));
    assert!(app.get_webview_window("vs-demo:1").is_some());
    assert_eq!(windows.open_count(&t.workspace), 2);
    // Anything else never becomes a window, and never `Allow`.
    assert!(matches!(
        ask("https://example.org/a"),
        NewWindowResponse::Deny
    ));
    assert!(matches!(
        ask("mailto:a@example.org"),
        NewWindowResponse::Deny
    ));
    assert_eq!(*opened.lock().unwrap(), ["https://example.org/a"]);
    assert_eq!(*refusals.lock().unwrap(), ["mailto:a@example.org"]);
    // Only a built window is reported, and as a success.
    assert_eq!(*ends.lock().unwrap(), ["demo:ok", "demo:ok"]);
    assert_eq!(app.webview_windows().len(), 2);
}

#[test]
fn a_page_cannot_open_more_windows_of_its_workspace_than_the_cap() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let (open_external, _) = recorder();
    let (refused, _) = recorder();
    let (new_window, ends) = window_recorder();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        new_window,
        last_closed: Arc::new(|_| {}),
        download: Arc::new(|_| {}),
    });
    let t = mock_target("demo", data.path());
    let ask = |url: &str| windows.new_window(app.handle(), &t, &Url::parse(url).unwrap(), None);
    for _ in 0..MAX_WINDOWS_PER_WORKSPACE {
        assert!(matches!(
            ask("http://demo.localhost:4800/"),
            NewWindowResponse::Create { .. }
        ));
    }
    // The next one, of either kind, is refused and the user is told.
    assert!(matches!(
        ask("http://demo.localhost:4800/"),
        NewWindowResponse::Deny
    ));
    assert!(matches!(
        ask("http://demo.localhost:4800/proxy/3000/"),
        NewWindowResponse::Deny
    ));
    assert_eq!(windows.open_count(&t.workspace), MAX_WINDOWS_PER_WORKSPACE);
    assert_eq!(app.webview_windows().len(), MAX_WINDOWS_PER_WORKSPACE);
    let ends = ends.lock().unwrap();
    assert_eq!(ends.len(), MAX_WINDOWS_PER_WORKSPACE + 2);
    assert!(ends.last().unwrap().starts_with("demo:err:"), "{ends:?}");
}

#[test]
fn a_proxy_link_opens_a_guarded_window_on_the_forwarded_port_s_own_origin() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let (open_external, opened) = recorder();
    let (refused, refusals) = recorder();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        last_closed: Arc::new(|_| {}),
        download: Arc::new(|_| {}),
        new_window: Arc::new(|_, _| {}),
    });
    let t = mock_target("demo", data.path());
    let ask = |url: &str| windows.new_window(app.handle(), &t, &Url::parse(url).unwrap(), None);
    // The editor's `/proxy/<port>/` link: a window of ours on `<port>.<workspace>.localhost`,
    // with the path after the port; the default browser hears nothing.
    assert!(matches!(
        ask("http://demo.localhost:4800/proxy/5173/app/?a=1#top"),
        NewWindowResponse::Deny
    ));
    let window = app
        .get_webview_window("vs-demo:0")
        .expect("a window opened");
    assert_eq!(
        window.url().unwrap().as_str(),
        "http://5173.demo.localhost:4800/app/?a=1#top"
    );
    // Not an editor window: it does not hold up the editor's cleanup (see the next test).
    assert_eq!(windows.open_count(&t.workspace), 0);
    // Its data is not the editor's: the page there is the guest's own app.
    assert!(data.path().join("demo.forward").is_dir());
    assert!(!t.data_folder.exists());
    // `/absproxy/` keeps its path: the app is told to serve under it.
    ask("http://demo.localhost:4800/absproxy/3000/x");
    assert_eq!(
        app.get_webview_window("vs-demo:1")
            .unwrap()
            .url()
            .unwrap()
            .as_str(),
        "http://3000.demo.localhost:4800/absproxy/3000/x"
    );
    // Not a port: the old answer, the default browser.
    for bad in [
        "proxy/0/",
        "proxy/65536/",
        "proxy/abc/",
        "proxy/",
        "proxy/05173/",
    ] {
        ask(&format!("http://demo.localhost:4800/{bad}"));
    }
    assert_eq!(opened.lock().unwrap().len(), 5);
    assert!(refusals.lock().unwrap().is_empty());
    assert_eq!(app.webview_windows().len(), 2);
}

#[test]
fn a_new_window_that_cannot_be_built_says_so_and_is_not_counted() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let (open_external, _) = recorder();
    let (refused, refusals) = recorder();
    let (new_window, ends) = window_recorder();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        new_window,
        last_closed: Arc::new(|_| {}),
        download: Arc::new(|_| {}),
    });
    let t = mock_target("demo", data.path());
    // The label it would take is already in use.
    windows
        .build(
            app.handle(),
            &t,
            "vs-demo:0",
            WebviewUrl::External(t.origin.clone()),
            None,
        )
        .unwrap();
    assert_eq!(windows.open_count(&t.workspace), 1);
    let url = Url::parse("http://demo.localhost:4800/").unwrap();
    let answer = windows.new_window(app.handle(), &t, &url, None);
    assert!(matches!(answer, NewWindowResponse::Deny));
    // Not a refused link: the window's own failure, with the build error's words.
    assert!(refusals.lock().unwrap().is_empty());
    let ends = ends.lock().unwrap();
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert!(ends[0].starts_with("demo:err:"), "{ends:?}");
    assert!(ends[0].len() > "demo:err:".len(), "no reason: {ends:?}");
    assert_eq!(windows.open_count(&t.workspace), 1);
}

#[test]
fn an_app_window_that_cannot_be_built_says_so_and_opens_nothing_in_the_browser() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let (open_external, opened) = recorder();
    let (refused, refusals) = recorder();
    let windows = SandboxWindows::new(Hooks {
        open_external,
        refused,
        last_closed: Arc::new(|_| {}),
        download: Arc::new(|_| {}),
        new_window: Arc::new(|_, _| {}),
    });
    let t = mock_target("demo", data.path());
    // The label the window would take is already in use.
    windows
        .build(
            app.handle(),
            &t,
            "vs-demo:0",
            WebviewUrl::External(t.origin.clone()),
            None,
        )
        .unwrap();
    let link = Url::parse("http://demo.localhost:4800/proxy/5173/").unwrap();
    assert!(matches!(
        windows.new_window(app.handle(), &t, &link, None),
        NewWindowResponse::Deny
    ));
    assert_eq!(*refusals.lock().unwrap(), [link.to_string()]);
    assert!(opened.lock().unwrap().is_empty());
    assert_eq!(app.webview_windows().len(), 1);
}

#[test]
fn a_window_s_end_is_counted_and_nothing_else_is() {
    let Fixture { windows, ended } = fixture();
    let w = workspace("demo");
    windows.opened(&w);
    let on_event = windows.on_event(w.clone());
    on_event(&WindowEvent::Focused(true));
    assert_eq!(windows.open_count(&w), 1);
    on_event(&WindowEvent::Destroyed);
    assert_eq!(windows.open_count(&w), 0);
    assert_eq!(*ended.lock().unwrap(), ["demo"]);
}

#[test]
fn a_window_asks_the_settings_for_its_permissions() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let t = target("demo", data.path(), None);
    let window = windows.open(&app, &t).unwrap();
    let allow = permission_handler::<tauri::test::MockRuntime>(WindowSettings {
        zoom_hotkeys: true,
        clipboard_read: ClipboardRead::Allow,
    });
    assert_eq!(
        allow(window.as_ref().clone(), PermissionKind::ClipboardRead),
        PermissionResponse::Allow
    );
    assert_eq!(
        allow(window.as_ref().clone(), PermissionKind::Geolocation),
        PermissionResponse::Default
    );
}

#[test]
fn a_window_that_cannot_be_built_is_not_left_counted() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let t = mock_target("demo", data.path());
    let start = || WebviewUrl::External(t.origin.clone());
    windows
        .build(app.handle(), &t, "vs-demo", start(), None)
        .unwrap();
    assert!(
        windows
            .build(app.handle(), &t, "vs-demo", start(), None)
            .is_err()
    );
    assert_eq!(windows.open_count(&t.workspace), 1);
}

#[test]
fn a_data_folder_that_cannot_be_made_stops_the_open() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let mut t = target("demo", data.path(), None);
    // A file where the folder should be.
    std::fs::write(&t.data_folder, b"x").unwrap();
    t.data_folder = t.data_folder.join("inside");
    assert!(windows.open(&app, &t).is_err());
    assert_eq!(app.webview_windows().len(), 0);
    assert_eq!(windows.open_count(&t.workspace), 0);
}

/// A one-answer-per-connection editor that counts the logins it got.
async fn counting_editor() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            seen.fetch_add(1, Ordering::SeqCst);
            let mut buffer = vec![0; 4096];
            let _ = stream.read(&mut buffer).await;
            stream
                    .write_all(
                        b"HTTP/1.1 302 Found\r\nSet-Cookie: code-server-session=abc; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
        }
    });
    (addr, count)
}

#[tokio::test]
async fn a_session_is_reused_for_the_same_password_and_renewed_for_another() {
    let Fixture { windows, .. } = fixture();
    let (addr, logins) = counting_editor().await;
    let demo = workspace("demo");
    let (one, two) = (fixture::password("one"), fixture::password("two"));
    let first = windows.session(addr, &demo, &one).await.unwrap();
    let second = windows.session(addr, &demo, &one).await.unwrap();
    assert_eq!(first, second);
    assert_eq!(logins.load(Ordering::SeqCst), 1);
    windows.session(addr, &demo, &two).await.unwrap();
    assert_eq!(logins.load(Ordering::SeqCst), 2);
    windows.forget(&demo);
    windows.session(addr, &demo, &two).await.unwrap();
    assert_eq!(logins.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_session_that_cannot_be_had_is_an_error_and_is_not_kept() {
    let Fixture { windows, .. } = fixture();
    let free = puddle_test_kit::ReservedPort::new();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], free.port()));
    assert!(
        windows
            .session(addr, &workspace("demo"), &fixture::password("unused"))
            .await
            .is_err()
    );
}

#[test]
fn the_editor_window_builder_leaves_file_drops_to_the_page() {
    // The mock runtime keeps no webview attributes a test could read back, so this reads the
    // builder chain itself: with Tauri's drop handler on, a file dragged from the host's file
    // manager never reaches the editor's own upload-by-drop (Windows).
    let source = include_str!("../sandbox_window.rs");
    let from = source.find("fn build<R: Runtime>(").expect("build exists");
    let body = &source[from..];
    let chain = &body[..body.find("builder.build()").expect("build ends")];
    assert!(chain.contains(".disable_drag_drop_handler()"));
}

fn kept_size(data: &Path) -> EditorSize {
    size::load(&size::file_for(&data.join("demo")))
}

#[test]
fn an_editor_window_opens_at_the_size_kept_fitted_to_the_monitor() {
    let data = tempfile::tempdir().unwrap();
    let file = size::file_for(&data.path().join("demo"));
    size::save(
        &file,
        &EditorSize {
            width: 3000.0,
            height: 700.0,
            maximized: true,
        },
    )
    .unwrap();
    let Fixture { windows, .. } = fixture();
    assert_eq!(
        windows.size_to_open(&file, Some((1920.0, 1040.0))),
        EditorSize {
            width: 1920.0,
            height: 700.0,
            maximized: true
        }
    );
    // Read once: the file changing underneath changes nothing until the next run.
    size::save(&file, &EditorSize::default()).unwrap();
    assert_eq!(windows.size_to_open(&file, None).width, 3000.0);
}

#[test]
fn with_no_size_kept_an_editor_window_opens_at_1400_by_900() {
    let data = tempfile::tempdir().unwrap();
    let file = size::file_for(&data.path().join("demo"));
    let Fixture { windows, .. } = fixture();
    assert_eq!(windows.size_to_open(&file, None), EditorSize::default());
}

#[test]
fn a_resize_is_written_when_the_window_ends_and_not_before() {
    let data = tempfile::tempdir().unwrap();
    let file = size::file_for(&data.path().join("demo"));
    let Fixture { windows, .. } = fixture();
    windows.note_resize(&file, (1000, 700), 1.0, false, false);
    assert!(!file.exists());
    windows.keep_size(&file);
    assert_eq!(
        size::load(&file),
        EditorSize {
            width: 1000.0,
            height: 700.0,
            maximized: false
        }
    );
    // Written once: a second window's end with nothing new does not write again.
    std::fs::remove_file(&file).unwrap();
    windows.keep_size(&file);
    assert!(!file.exists());
}

#[test]
fn a_resize_to_the_size_already_kept_writes_nothing() {
    let data = tempfile::tempdir().unwrap();
    let file = size::file_for(&data.path().join("demo"));
    let Fixture { windows, .. } = fixture();
    windows.note_resize(&file, (1400, 900), 1.0, false, false);
    windows.keep_size(&file);
    assert!(!file.exists());
}

#[test]
fn the_last_resize_wins_and_a_maximize_keeps_the_size_from_before() {
    let data = tempfile::tempdir().unwrap();
    let file = size::file_for(&data.path().join("demo"));
    let Fixture { windows, .. } = fixture();
    windows.note_resize(&file, (1000, 700), 1.0, false, false);
    windows.note_resize(&file, (1200, 800), 1.0, false, false);
    windows.note_resize(&file, (1920, 1040), 1.0, true, false);
    windows.note_resize(&file, (160, 28), 1.0, false, true);
    windows.keep_size(&file);
    assert_eq!(
        size::load(&file),
        EditorSize {
            width: 1200.0,
            height: 800.0,
            maximized: true
        }
    );
}

#[test]
fn a_size_that_cannot_be_written_is_tried_again_at_the_next_end() {
    let data = tempfile::tempdir().unwrap();
    let blocker = data.path().join("blocker");
    std::fs::write(&blocker, "").unwrap();
    let file = blocker.join("editor-window.json");
    let Fixture { windows, .. } = fixture();
    windows.note_resize(&file, (1000, 700), 1.0, false, false);
    windows.keep_size(&file);
    std::fs::remove_file(&blocker).unwrap();
    windows.keep_size(&file);
    assert_eq!(size::load(&file).width, 1000.0);
}

#[test]
fn the_window_s_events_keep_its_size_for_the_next_editor_window() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let t = target("demo", data.path(), None);
    windows.open(&app, &t).unwrap();
    let file = size::file_for(&t.data_folder);
    let on_event = windows.size_event(app.handle().clone(), "vs-demo".to_owned(), file);
    on_event(&WindowEvent::Focused(true));
    on_event(&WindowEvent::Resized(tauri::PhysicalSize::new(1111, 666)));
    assert_eq!(kept_size(data.path()), EditorSize::default());
    on_event(&WindowEvent::Destroyed);
    assert_eq!(
        kept_size(data.path()),
        EditorSize {
            width: 1111.0,
            height: 666.0,
            maximized: false
        }
    );
}

#[test]
fn a_resize_of_a_window_that_is_gone_keeps_nothing() {
    let app = tauri::test::mock_app();
    let data = tempfile::tempdir().unwrap();
    let Fixture { windows, .. } = fixture();
    let file = size::file_for(&data.path().join("demo"));
    let on_event = windows.size_event(app.handle().clone(), "vs-demo".to_owned(), file);
    on_event(&WindowEvent::Resized(tauri::PhysicalSize::new(1111, 666)));
    on_event(&WindowEvent::Destroyed);
    assert_eq!(kept_size(data.path()), EditorSize::default());
}
