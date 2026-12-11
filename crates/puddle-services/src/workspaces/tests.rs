// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use puddle_store::{IdentityId, UserId};

use super::repositories::{draw_entry_id, free_directory};
use super::*;
use crate::checkouts::AddRepository;
use crate::owned::OwnedWorkspace;
use puddle_types::{
    ImageDownload, ImageDownloadState, OriginRefusal, ToolName, ToolVersion, ToolsFileHash,
};

struct SecretLogin(String);

impl EditorLogin for SecretLogin {
    fn password(&self) -> BoxFuture<'_, Result<String, LaunchError>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

struct NoWindow;

impl Launcher for NoWindow {
    fn open_desktop<'a>(
        &'a self,
        _: &'a WorkspaceRecord,
        _: &'a DesktopTarget,
    ) -> BoxFuture<'a, Result<(), LaunchError>> {
        Box::pin(async { Ok(()) })
    }
}

fn sized(root: Option<(u64, u64)>, volume: Option<u64>) -> WorkspaceRecord {
    let mut record = WorkspaceRecord::new(
        WorkspaceId::new("demo").unwrap(),
        UserId::OWNER,
        DisplayName::parse("demo").unwrap(),
        vec![],
    );
    record.root_disk_used_mib = root.map(|(used, _)| used);
    record.root_disk_size_mib = root.map(|(_, size)| size);
    record.disk_size_mib = 1000;
    record.disk_used_mib = volume;
    record
}

#[test]
fn a_root_disk_reset_names_itself_on_the_wire() {
    assert_eq!(
        Operation::ResettingRootDisk.to_string(),
        "resetting_root_disk"
    );
    assert_eq!(Operation::GrowingRootDisk.to_string(), "growing_root_disk");
}

#[test]
fn disk_percent_rounds_down_caps_at_full_and_needs_both_figures() {
    let t = |root, volume| {
        let r = sized(root, volume);
        (
            r.disk_percent(DiskKind::Root),
            r.disk_percent(DiskKind::Volume),
        )
    };
    assert_eq!(t(Some((949, 1000)), Some(999)), (Some(94), Some(99)));
    assert_eq!(t(Some((5000, 1000)), Some(0)), (Some(100), Some(0)));
    assert_eq!(t(None, None), (None, None));
    let mut zero = sized(Some((1, 0)), None);
    assert_eq!(zero.disk_percent(DiskKind::Root), None);
    zero.root_disk_size_mib = Some(1000);
    zero.root_disk_used_mib = None;
    assert_eq!(zero.disk_percent(DiskKind::Root), None);
}

#[test]
fn a_disk_warns_exactly_at_the_threshold_and_an_unknown_one_never() {
    use puddle_settings::DiskWarningPercent;
    let at = |n| DiskWarningPercent::new(n).unwrap();
    let both = sized(Some((950, 1000)), Some(950));
    assert_eq!(
        both.disk_warnings(at(95)),
        [DiskKind::Root, DiskKind::Volume]
    );
    assert_eq!(both.disk_warnings(at(96)), []);
    let root_only = sized(Some((950, 1000)), Some(100));
    assert_eq!(root_only.disk_warnings(at(95)), [DiskKind::Root]);
    let volume_only = sized(Some((100, 1000)), Some(960));
    assert_eq!(volume_only.disk_warnings(at(95)), [DiskKind::Volume]);
    assert_eq!(sized(None, None).disk_warnings(at(50)), []);
    // 100 % warns only on a full disk.
    assert_eq!(
        sized(Some((999, 1000)), Some(1000)).disk_warnings(at(100)),
        [DiskKind::Volume]
    );
}

#[test]
fn a_launcher_with_no_window_has_nothing_to_close_and_nothing_to_forget() {
    let name = DisplayName::parse("demo").unwrap();
    let record = WorkspaceRecord::new(
        WorkspaceId::new("demo").unwrap(),
        UserId::OWNER,
        name,
        vec![],
    );
    let desktop = DesktopTarget {
        ssh_host: "puddle-demo".into(),
        path: "/".into(),
    };
    futures_util::FutureExt::now_or_never(NoWindow.open_desktop(&record, &desktop))
        .unwrap()
        .unwrap();
    futures_util::FutureExt::now_or_never(
        NoWindow.close_browser(&WorkspaceId::new("demo").unwrap()),
    )
    .unwrap();
    futures_util::FutureExt::now_or_never(
        NoWindow.forget_browser(&WorkspaceId::new("demo").unwrap()),
    )
    .unwrap()
    .unwrap();
    // A shell with no window keeps no browser data under any id.
    assert!(!NoWindow.has_browser_data(&WorkspaceId::new("demo").unwrap()));
}

#[test]
fn a_browser_target_shows_where_the_editor_is_and_never_the_way_to_its_password() {
    let secret = "debug-form-secret-value".to_owned();
    let target = BrowserTarget {
        origin: "http://demo.localhost:4100".into(),
        front: "127.0.0.1:4100".parse().unwrap(),
        settings: puddle_settings::resolve(
            &puddle_settings::GlobalSettings::default(),
            None::<&puddle_settings::WorkspaceSettings>,
        ),
        login: Some(EditorSignIn::Form(Arc::new(SecretLogin(secret.clone())))),
        open: None,
    };
    let login = target.login.as_ref().unwrap().reader();
    assert_eq!(
        futures_util::FutureExt::now_or_never(login.password())
            .unwrap()
            .unwrap(),
        secret
    );
    let shown = format!("{target:?}");
    assert!(shown.contains("http://demo.localhost:4100"), "{shown}");
    assert!(shown.contains("127.0.0.1:4100"), "{shown}");
    assert!(!shown.contains(&secret), "{shown}");
    assert!(!shown.contains("SecretLogin"), "{shown}");
}

#[test]
fn https_urls_pass() {
    for ok in [
        "https://github.com/acme/api",
        "https://github.com/acme/api.git",
        "HTTPS://GitHub.com/acme/api",
        "https://dev.azure.com/org/proj/_git/repo",
        "https://git.example.com:8443/a/b",
        "https://[::1]:8443/a/b",
        "https://[::1]/a/b",
        "  https://github.com/acme/api  ",
    ] {
        assert_eq!(RepoUrl::parse(ok).unwrap().as_str(), ok.trim());
    }
}

#[test]
fn an_ssh_address_of_a_git_host_puddle_ends_ssh_for_is_kept_as_its_https_address() {
    for (ssh, https) in [
        (
            "git@github.com:acme/api.git",
            "https://github.com/acme/api.git",
        ),
        (
            "ssh://git@github.com/acme/api.git",
            "https://github.com/acme/api.git",
        ),
        ("SSH://github.com/acme/api", "https://github.com/acme/api"),
        ("github.com:acme/api", "https://github.com/acme/api"),
        (
            "  git@gitlab.com:g/s/p.git ",
            "https://gitlab.com/g/s/p.git",
        ),
        (
            "git@ssh.dev.azure.com:v3/org/proj/repo",
            "https://dev.azure.com/org/proj/_git/repo",
        ),
    ] {
        assert_eq!(RepoUrl::parse(ssh).unwrap().as_str(), https, "{ssh}");
    }
}

#[test]
fn an_ssh_address_of_any_other_host_says_to_use_the_https_url() {
    for ssh in [
        "ssh://git@git.example.com/acme/api.git",
        "user@host:path",
        "git@github.com.example.org:acme/api.git",
    ] {
        let err = RepoUrl::parse(ssh).unwrap_err().to_string();
        assert!(
            err.contains("reads SSH addresses of GitHub"),
            "{ssh}: {err}"
        );
        assert!(err.contains("use the repository's HTTPS URL"), "{err}");
    }
    let err = RepoUrl::parse("git@github.com:").unwrap_err().to_string();
    assert!(err.contains("not an SSH address Puddle can read"), "{err}");
}

#[test]
fn other_urls_say_what_to_change() {
    let cases = [
        ("http://github.com/a/b", "https://"),
        ("git://github.com/a/b", "https://"),
        ("/home/me/repo", "https://"),
        ("C:\\repos\\api", "https://"),
        ("file:///repo", "https://"),
        ("", "https://"),
        ("https://", "no host"),
        ("https:///path", "no host"),
        ("https://:443/x", "no host"),
        (
            "https://user:secret@github.com/a/b",
            "user name and password",
        ),
        ("https://token@example.com/a/b", "user name and password"),
        ("https://@github.com/a/b", "user name and password"),
        ("https://me:@github.com/a/b", "user name and password"),
        ("https://a@b@github.com/a/b", "user name and password"),
        (
            "https://org@dev.azure.com@evil.test/a",
            "user name and password",
        ),
        ("https://org@notgithub.com/a/b", "user name and password"),
        ("https://github.com/a b", "spaces"),
        ("https://github.com/a\nb", "control"),
        (
            "https://me:abc#123@host.test/org/repo",
            "user name and password",
        ),
        (
            "https://me:abc?x@host.test/org/repo",
            "user name and password",
        ),
        ("https://host.test/org/repo?ref=main", "?query or #fragment"),
        ("https://host.test/org/repo#readme", "?query or #fragment"),
        ("https://host.test?x=1", "?query or #fragment"),
        ("https://host.test#x", "?query or #fragment"),
        ("https://host.test:abc/org/repo", "port"),
        ("https://host.test:/org/repo", "port"),
        ("https://host.test:80a/org/repo", "port"),
        ("https://host.test:99999/org/repo", "port"),
    ];
    for (url, wants) in cases {
        let err = RepoUrl::parse(url).unwrap_err().to_string();
        assert!(err.contains(wants), "{url:?}: {err}");
        assert!(!err.contains("secret"), "{err}");
    }
    let long = format!("https://github.com/{}", "a".repeat(MAX_REPO_URL_LEN));
    assert!(
        RepoUrl::parse(&long)
            .unwrap_err()
            .to_string()
            .contains("longer than")
    );
}

#[test]
fn a_bare_user_name_of_a_known_host_is_dropped() {
    let cases = [
        (
            "https://org@dev.azure.com/org/proj/_git/repo",
            "https://dev.azure.com/org/proj/_git/repo",
        ),
        (
            "  HTTPS://Org@Dev.Azure.com/org/proj/_git/repo  ",
            "https://Dev.Azure.com/org/proj/_git/repo",
        ),
        (
            "https://org@org.visualstudio.com/proj/_git/repo",
            "https://org.visualstudio.com/proj/_git/repo",
        ),
        (
            "https://me@github.com:443/a/b.git",
            "https://github.com:443/a/b.git",
        ),
        ("https://me@gitlab.com/a/b", "https://gitlab.com/a/b"),
        ("https://me@bitbucket.org/a/b", "https://bitbucket.org/a/b"),
        ("https://me@github.com/a/b@c", "https://github.com/a/b@c"),
    ];
    for (url, wants) in cases {
        assert_eq!(RepoUrl::parse(url).unwrap().as_str(), wants, "{url:?}");
    }
}

#[test]
fn a_check_is_clean_only_without_findings_or_errors() {
    let id = WorkspaceId::new("w").unwrap();
    let mut check = DeleteCheck {
        workspace: id,
        repos: vec![RepoFindings::default()],
        other: Listing::default(),
        errors: vec![],
        removes_sandbox: None,
        volume_missing: false,
        fingerprint: String::new(),
    };
    assert!(check.is_clean());
    check.repos[0].stashes.more = 1;
    assert!(!check.is_clean());
    check.repos[0].stashes.more = 0;
    check.other.items.push("notes.txt".into());
    assert!(!check.is_clean());
    check.other = Listing::default();
    check.errors.push("repo: unreadable".into());
    assert!(!check.is_clean());
}

#[test]
fn a_missing_volume_changes_the_fingerprint() {
    let id = WorkspaceId::new("w").unwrap();
    let plain = DeleteCheck::new(id, vec![], Listing::default(), vec![], None);
    let gone = plain.clone().with_volume_missing();
    assert!(gone.volume_missing && gone.is_clean());
    assert_ne!(plain.fingerprint, gone.fingerprint);
}

#[tokio::test]
async fn the_empty_service_says_it_is_unavailable() {
    let svc = NoWorkspaces;
    let id = WorkspaceId::new("w").unwrap();
    let mine = OwnedWorkspace::for_test(UserId::OWNER, &id);
    let name = DisplayName::parse("w").unwrap();
    let dir = CheckoutDir::new("a").unwrap();
    let entry = EntryId::from_random([1; 5]);
    let tool = ToolName::new("node").unwrap();
    let url = RepoUrl::parse("https://example.com/a").unwrap();
    let repos = vec![NewRepository {
        repository: Repository::at_default_directory(EntryId::from_random([1; 5]), url),
        identity: None,
        pull: true,
        push: true,
        push_block: None,
        local: None,
    }];
    let all = [
        svc.list(UserId::OWNER).await.map(|_| ()),
        svc.get(&mine).await.map(|_| ()),
        svc.create(NewWorkspace::new(UserId::OWNER, name, repos), &NoGitSetup)
            .await
            .map(|_| ()),
        svc.start(&mine).await.map(|_| ()),
        svc.stop(&mine).await.map(|_| ()),
        svc.reclaim(&mine).await.map(|_| ()),
        svc.reset_root_disk(&mine).await.map(|_| ()),
        svc.delete_check(&mine).await.map(|_| ()),
        svc.delete(&mine, None).await.map(|_| ()),
        svc.rename(&mine, DisplayName::parse("x").unwrap())
            .await
            .map(|_| ()),
        svc.set_session_user(&mine, SessionUser::Root)
            .await
            .map(|_| ()),
        svc.attach(&mine, AttachMode::Browser).await.map(|_| ()),
        svc.checkouts(&mine).await.map(|_| ()),
        svc.add_repository(
            &mine,
            AddRepository::Existing {
                directory: dir.clone(),
                seen: RepoUrl::parse("https://github.com/o/r").unwrap(),
                identity: None,
                pull: true,
                push: true,
            },
            &NoGitSetup,
        )
        .await
        .map(|_| ()),
        svc.clone_again(&mine, &entry, &NoGitSetup)
            .await
            .map(|_| ()),
        svc.remove_repository(&mine, &entry).await.map(|_| ()),
        svc.tools(&mine).await.map(|_| ()),
        svc.set_tool(
            &mine,
            &tool,
            &ToolVersion::new("22").unwrap(),
            &ToolsFileHash::absent(),
        )
        .await
        .map(|_| ()),
        svc.remove_tool(&mine, &tool, &ToolsFileHash::absent())
            .await
            .map(|_| ()),
        svc.tool_registry(&mine).await.map(|_| ()),
        svc.tool_versions(&mine, &tool).await.map(|_| ()),
        svc.install_tools(&mine).await,
    ];
    for result in all {
        assert!(matches!(result, Err(WorkspaceError::Unavailable(_))));
    }
}

#[tokio::test]
async fn a_service_that_keeps_no_workspace_disks_lists_none_and_restores_none() {
    let id = WorkspaceId::new("w").unwrap();
    assert_eq!(NoWorkspaces.orphan_volumes().await.unwrap(), Vec::new());
    let restored = NoWorkspaces
        .restore_orphan(&id, UserId::OWNER, None, &NoGitSetup)
        .await;
    assert!(
        matches!(restored, Err(WorkspaceError::Unavailable(ref why)) if why.contains("no workspace disks")),
        "{restored:?}"
    );
    // The default for a settings change is to do nothing, and to finish.
    NoWorkspaces.settings_changed().await;
}

#[tokio::test]
async fn the_empty_service_refuses_a_start_folder_change() {
    let id = WorkspaceId::new("w").unwrap();
    let changed = NoWorkspaces
        .set_start_folder(&OwnedWorkspace::for_test(UserId::OWNER, &id), None)
        .await;
    assert!(
        matches!(changed, Err(WorkspaceError::Unavailable(_))),
        "{changed:?}"
    );
}

#[tokio::test]
async fn a_service_with_no_credential_store_keeps_no_logins_to_list_or_forget() {
    let id = WorkspaceId::new("w").unwrap();
    let listed = NoWorkspaces
        .kept_logins(&OwnedWorkspace::for_test(UserId::OWNER, &id))
        .await;
    assert!(
        matches!(listed, Err(WorkspaceError::Unavailable(ref why)) if why.contains("no logins")),
        "{listed:?}"
    );
    let forgotten = NoWorkspaces
        .forget_login(&OwnedWorkspace::for_test(UserId::OWNER, &id), "claude")
        .await;
    assert!(
        matches!(forgotten, Err(WorkspaceError::Unavailable(ref why)) if why.contains("no logins")),
        "{forgotten:?}"
    );
}

#[tokio::test]
async fn a_service_with_no_guest_does_not_check_shell_init() {
    let id = WorkspaceId::new("w").unwrap();
    let check = NoWorkspaces
        .check_shell_init(&OwnedWorkspace::for_test(UserId::OWNER, &id), "echo hi\n")
        .await;
    assert!(
        matches!(check, Ok(ShellInitCheck::NotRun(ref why)) if why.contains("no workspace")),
        "{check:?}"
    );
}

#[test]
fn display_names_are_trimmed_and_bounded() {
    assert_eq!(
        DisplayName::parse("  Web shop ").unwrap().as_str(),
        "Web shop"
    );
    assert_eq!(
        DisplayName::parse("Café 日本").unwrap().as_str(),
        "Café 日本"
    );
    assert!(DisplayName::parse("a".repeat(60).as_str()).is_ok());
    for (bad, wants) in [
        ("", "empty"),
        ("   ", "empty"),
        (&"a".repeat(61), "longer than 60"),
        ("two\nlines", "line breaks"),
        ("tab\there", "control"),
    ] {
        let err = DisplayName::parse(bad).unwrap_err().to_string();
        assert!(err.contains(wants), "{bad:?}: {err}");
    }
    // Sixty multi-byte characters are within the limit: it counts characters, not bytes.
    assert!(DisplayName::parse(&"é".repeat(60)).is_ok());
}

#[test]
fn a_label_is_taken_ignoring_case_and_the_workspace_itself() {
    let mk = |id: &str, shown: &str| {
        WorkspaceRecord::new(
            WorkspaceId::new(id).unwrap(),
            UserId::OWNER,
            DisplayName::parse(shown).unwrap(),
            Vec::new(),
        )
    };
    let all = [mk("alpha", "alpha"), mk("beta", "Web Shop")];
    assert_eq!(all[1].label(), "Web Shop");
    let beta = WorkspaceId::new("beta").unwrap();
    assert_eq!(
        label_taken(&all, UserId::OWNER, "web shop", None)
            .unwrap()
            .id,
        beta
    );
    assert_eq!(
        label_taken(&all, UserId::OWNER, "ALPHA", None)
            .unwrap()
            .name
            .as_str(),
        "alpha"
    );
    assert!(label_taken(&all, UserId::OWNER, "web shop", Some(&beta)).is_none());
    // The id is no name: nothing goes by "beta".
    assert!(label_taken(&all, UserId::OWNER, "beta", None).is_none());
}

#[test]
fn a_label_is_taken_only_among_the_same_owners_workspaces() {
    let ann = UserId::from_stored(2);
    let mk = |id: &str, owner: UserId| {
        WorkspaceRecord::new(
            WorkspaceId::new(id).unwrap(),
            owner,
            DisplayName::parse("shop").unwrap(),
            Vec::new(),
        )
    };
    let (mine, anns) = (mk("one", UserId::OWNER), mk("two", ann));
    let all = [&mine, &anns];
    assert_eq!(
        label_taken(all, UserId::OWNER, "shop", None).unwrap().id,
        mine.id
    );
    assert_eq!(label_taken(all, ann, "SHOP", None).unwrap().id, anns.id);
    assert!(label_taken(all, UserId::from_stored(3), "shop", None).is_none());
    // Renaming Ann's workspace to the name the owner's also has is no clash.
    let other = mk("three", ann);
    let other = WorkspaceRecord {
        name: DisplayName::parse("other").unwrap(),
        ..other
    };
    assert!(
        check_rename(
            [&mine, &other],
            &other.id,
            &DisplayName::parse("shop").unwrap()
        )
        .is_ok()
    );
    assert!(
        check_rename(
            [&anns, &other],
            &other.id,
            &DisplayName::parse("shop").unwrap()
        )
        .is_err()
    );
}

#[test]
fn an_id_for_a_name_is_a_label_the_same_every_time() {
    let id = |s: &str| {
        id_for_name(&DisplayName::parse(s).unwrap())
            .unwrap()
            .to_string()
    };
    assert_eq!(id("Shop API \u{fc}"), "shop-api");
    assert_eq!(id("  --My  Project__2--"), "my-project-2");
    assert_eq!(id("acme"), "acme");
    let long = id(&"ab ".repeat(20));
    assert!(
        long.len() <= WorkspaceId::MAX_LEN && !long.ends_with('-'),
        "{long}"
    );
    for odd in ["\u{65e5}\u{672c}", "!!!", "tauri", "ipc"] {
        let one = id(odd);
        assert!(
            one.starts_with("workspace-") && one.len() == 18,
            "{odd}: {one}"
        );
        assert_eq!(one, id(odd));
    }
    assert_ne!(id("\u{65e5}\u{672c}"), id("\u{4e2d}\u{6587}"));
}

#[test]
fn the_name_source_numbers_its_later_draws_and_cuts_the_label_for_the_number() {
    let new = |name: &str| {
        NewWorkspace::new(UserId::OWNER, DisplayName::parse(name).unwrap(), Vec::new())
    };
    let taken = |ids: &'static [&'static str]| move |id: &WorkspaceId| ids.contains(&id.as_str());
    assert_eq!(
        new("Shop").id(&NameIds, taken(&[])).unwrap().as_str(),
        "shop"
    );
    assert_eq!(
        new("Shop").id(&NameIds, taken(&["shop"])).unwrap().as_str(),
        "shop-2"
    );
    assert_eq!(
        new("shop!")
            .id(&NameIds, taken(&["shop", "shop-2"]))
            .unwrap()
            .as_str(),
        "shop-3"
    );
    // The number fits under the longest id: the label is cut, never the number.
    let long = "a".repeat(DisplayName::MAX_CHARS);
    let full = WorkspaceId::new(&long).unwrap();
    let second = new(&long).id(&NameIds, |id| *id == full).unwrap();
    assert_eq!(second.as_str().len(), WorkspaceId::MAX_LEN);
    assert!(second.as_str().ends_with("-2"), "{second}");
}

/// A source that gives the same id every time, or nothing at all, and counts its draws.
struct Stuck {
    id: Option<WorkspaceId>,
    draws: std::sync::atomic::AtomicU32,
}

impl IdSource for Stuck {
    fn draw(&self, _name: &DisplayName, attempt: u32) -> Result<WorkspaceId, IdDrawError> {
        assert_eq!(
            attempt,
            self.draws.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        );
        self.id
            .clone()
            .ok_or(IdDrawError::Random(getrandom::Error::UNSUPPORTED))
    }
}

#[test]
fn an_entry_id_is_drawn_again_while_taken_and_given_up_on_after_sixteen_draws() {
    let calls = std::cell::Cell::new(0_u8);
    let counting = |bytes: &mut [u8; 5]| {
        calls.set(calls.get() + 1);
        *bytes = [calls.get(); 5];
        Ok::<(), getrandom::Error>(())
    };
    let first = EntryId::from_random([1; 5]);
    let id = draw_entry_id(counting, |e| *e == first).unwrap();
    assert_eq!((calls.get(), id), (2, EntryId::from_random([2; 5])));

    let draws = std::cell::Cell::new(0_u32);
    let err = draw_entry_id(
        |_| {
            draws.set(draws.get() + 1);
            Ok::<(), getrandom::Error>(())
        },
        |_| true,
    )
    .unwrap_err()
    .to_string();
    assert_eq!(draws.get(), MAX_ID_DRAWS);
    assert!(err.contains("no free repository entry id"), "{err}");

    let empty = draw_entry_id(|_| Err("no randomness"), |_| false)
        .unwrap_err()
        .to_string();
    assert!(empty.contains("random source may be broken"), "{empty}");
    assert!(new_entry_id(|_| false).is_ok());
}

#[test]
fn a_stuck_source_is_given_up_on_after_sixteen_draws() {
    let new = NewWorkspace::new(
        UserId::OWNER,
        DisplayName::parse("acme").unwrap(),
        Vec::new(),
    );
    let stuck = WorkspaceId::new("a0000000").unwrap();
    for id in [Some(stuck.clone()), None] {
        let source = Stuck {
            id,
            draws: std::sync::atomic::AtomicU32::new(0),
        };
        let err = new.id(&source, |id| *id == stuck).unwrap_err();
        assert_eq!(source.draws.into_inner(), MAX_ID_DRAWS);
        assert_eq!(MAX_ID_DRAWS, 16);
        assert_eq!(
            err.to_string(),
            "no free workspace id was found; the system's random source may be broken"
        );
    }
    // A free id on the last draw is still taken up.
    let source = Stuck {
        id: Some(stuck.clone()),
        draws: std::sync::atomic::AtomicU32::new(0),
    };
    let seen = std::sync::atomic::AtomicU32::new(0);
    let last = new
        .id(&source, |_| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 < MAX_ID_DRAWS
        })
        .unwrap();
    assert_eq!(last, stuck);
}

#[test]
fn the_random_source_draws_generated_ids_whatever_the_name() {
    let new = NewWorkspace::new(
        UserId::OWNER,
        DisplayName::parse("acme").unwrap(),
        Vec::new(),
    );
    let first = new.id(&RandomIds, |_| false).unwrap();
    assert_eq!(first.as_str().len(), WorkspaceId::GENERATED_LEN);
    assert_ne!(first.as_str(), "acme");
    // A taken id is drawn again, not numbered: the first draw is refused, the second taken up.
    let asked = std::sync::atomic::AtomicU32::new(0);
    let second = new
        .id(&RandomIds, |_| {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
        })
        .unwrap();
    assert_eq!(asked.into_inner(), 2);
    // Two random draws are not compared: `asked` shows the second came from a new draw.
    assert_eq!(second.as_str().len(), WorkspaceId::GENERATED_LEN);
}

#[test]
fn a_lookup_finds_an_id_or_a_name_ignoring_case_and_counts_a_workspace_once() {
    let mk = |id: &str, name: &str| {
        WorkspaceRecord::new(
            WorkspaceId::new(id).unwrap(),
            UserId::OWNER,
            DisplayName::parse(name).unwrap(),
            Vec::new(),
        )
    };
    let all = [
        mk("shop", "Shop"),
        mk("k7m2x9qa", "Web Shop \u{fc}"),
        mk("web", "x"),
    ];
    let ids =
        |q: &str| -> Vec<String> { lookup(&all, q).iter().map(|r| r.id.to_string()).collect() };
    assert_eq!(ids("k7m2x9qa"), ["k7m2x9qa"]);
    assert_eq!(ids("  WEB shop \u{dc} "), ["k7m2x9qa"]);
    assert_eq!(
        ids("shop"),
        ["shop"],
        "an id that is also the name is one match"
    );
    assert_eq!(ids("nothing"), Vec::<String>::new());
    // One workspace's id is another's name: two matches.
    assert_eq!(ids("web"), ["web"]);
    let all = [mk("shop", "Shop"), mk("k7m2x9qa", "shop")];
    let found: Vec<_> = lookup(&all, "shop")
        .iter()
        .map(|r| r.id.to_string())
        .collect();
    assert_eq!(found, ["shop", "k7m2x9qa"]);
}

#[test]
fn a_rename_is_refused_while_creating_or_deleting_and_on_a_clash() {
    let mk = |id: &str| {
        WorkspaceRecord::new(
            WorkspaceId::new(id).unwrap(),
            UserId::OWNER,
            DisplayName::parse(id).unwrap(),
            Vec::new(),
        )
    };
    let (mut a, b) = (mk("alpha"), mk("beta"));
    let name = |s: &str| DisplayName::parse(s).unwrap();
    let ida = a.id.clone();
    let check = |a: &WorkspaceRecord, to: &DisplayName| check_rename([a, &b], &ida, to);
    assert!(check(&a, &name("Web")).is_ok());
    assert!(
        check(&a, &name("alpha")).is_ok(),
        "its own name is not a clash"
    );
    assert!(matches!(
        check(&a, &name("BETA")),
        Err(WorkspaceError::Conflict(m)) if m.contains("already called beta")
    ));
    a.busy = Some(Operation::Creating);
    assert!(
        matches!(check(&a, &name("Web")), Err(WorkspaceError::Conflict(m)) if m.contains("creating"))
    );
    a.busy = Some(Operation::Deleting);
    assert!(matches!(
        check(&a, &name("Web")),
        Err(WorkspaceError::Conflict(_))
    ));
    for busy in [
        Operation::Starting,
        Operation::Stopping,
        Operation::Reclaiming,
        Operation::ResettingRootDisk,
    ] {
        a.busy = Some(busy);
        assert!(check(&a, &name("Web")).is_ok(), "{busy}");
    }
    let missing = WorkspaceId::new("nope").unwrap();
    assert!(matches!(
        check_rename([&a, &b], &missing, &name("x")),
        Err(WorkspaceError::NotFound(_))
    ));

    // The start folder and the session user change on a settled workspace only.
    a.busy = Some(Operation::Creating);
    assert!(matches!(
        check_session_user_change([&a, &b], &ida),
        Err(WorkspaceError::Conflict(m)) if m == "alpha is creating; change the user it runs as when that is done"
    ));
    assert!(matches!(
        check_start_folder_change([&a, &b], &ida),
        Err(WorkspaceError::Conflict(m)) if m.ends_with("change its start folder when that is done")
    ));
    a.busy = Some(Operation::Starting);
    assert!(check_session_user_change([&a, &b], &ida).is_ok());
    assert!(matches!(
        check_session_user_change([&a, &b], &missing),
        Err(WorkspaceError::NotFound(_))
    ));
}

fn draft(url: &str) -> RepositoryDraft {
    RepositoryDraft {
        url: url.to_owned(),
        ..RepositoryDraft::default()
    }
}

#[test]
fn a_checkout_on_this_computer_takes_its_origin_and_folder_name_unless_given() {
    let source = |folder: &str, origin: Result<&str, OriginRefusal>| LocalSource {
        // flake-ok: only compared as a value, never opened as a path
        git_dir: PathBuf::from(format!("/home/u/{folder}/.git")),
        folder_name: folder.into(),
        origin: origin.map(str::to_owned),
    };
    let local = |path: &str, url: &str| RepositoryDraft {
        url: url.to_owned(),
        local: Some(path.to_owned()),
        ..RepositoryDraft::default()
    };
    let mut locals = BTreeMap::new();
    locals.insert(
        "/home/u/Shop".to_owned(),
        Ok(source("Shop", Ok("https://github.com/acme/shop.git"))),
    );
    locals.insert(
        "/home/u/none".to_owned(),
        Ok(source("none", Err(OriginRefusal::NoOrigin))),
    );
    locals.insert(
        "/home/u/plain".to_owned(),
        Err(LocalCheckoutError::NotCheckout {
            // flake-ok: a map key and a message, never read from disk
            folder: PathBuf::from("/home/u/plain"),
        }),
    );
    let checked = check_repositories_with(
        &[
            local("/home/u/Shop", ""),
            local("/home/u/none", "https://example.org/acme/x.git"),
        ],
        |_| false,
        &locals,
    )
    .unwrap();
    assert_eq!(
        checked[0].repository.url.as_str(),
        "https://github.com/acme/shop.git"
    );
    assert_eq!(checked[0].repository.directory.as_str(), "Shop");
    // flake-ok: only compared as a value, never opened as a path
    assert_eq!(checked[0].local, Some(PathBuf::from("/home/u/Shop/.git")));
    // A given address stands in for a missing origin.
    assert_eq!(
        checked[1].repository.url.as_str(),
        "https://example.org/acme/x.git"
    );
    assert!(checked.iter().all(|r| r.pull && r.push));
    let refused = |d: RepositoryDraft| {
        check_repositories_with(&[d], |_| false, &locals)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        refused(local("/home/u/none", "")),
        "repository 1 (the checkout /home/u/none): it has no origin remote"
    );
    assert_eq!(
        refused(local("/home/u/plain", "")),
        "repository 1 (the checkout /home/u/plain): /home/u/plain is not a git checkout: it has no .git"
    );
    assert_eq!(
        refused(local("/home/u/unseen", "")),
        "repository 1 (the checkout /home/u/unseen): it was not looked at"
    );
    // The address still passes the create's checks.
    assert!(refused(local("/home/u/Shop", "http://example.org/x")).contains("https://"));
    // Without a draft that names one, the plain check needs no service.
    assert_eq!(
        check_repositories(&[draft("https://github.com/a/b")], |_| false).unwrap()[0].local,
        None
    );
}

#[test]
fn the_default_service_has_no_checkouts_on_this_computer() {
    let err = NoWorkspaces
        .local_checkout("/home/u/shop")
        .unwrap_err()
        .to_string();
    assert!(err.contains("not available"), "{err}");
}

#[test]
fn a_repository_list_takes_defaults_and_keeps_its_order() {
    let checked = check_repositories(
        &[
            draft("https://github.com/acme/api.git"),
            RepositoryDraft {
                directory: Some("site".into()),
                identity: Some(IdentityId(4)),
                pull: Some(false),
                ..draft("https://github.com/acme/web")
            },
        ],
        |id| id == IdentityId(4),
    )
    .unwrap();
    let shape: Vec<_> = checked
        .iter()
        .map(|r| {
            (
                r.repository.url.as_str(),
                r.repository.directory.as_str(),
                r.identity,
                r.pull,
                r.push,
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("https://github.com/acme/api.git", "api", None, true, true),
            (
                "https://github.com/acme/web",
                "site",
                Some(IdentityId(4)),
                false,
                true
            ),
        ]
    );
    assert_eq!(check_repositories(&[], |_| false).unwrap(), []);
}

#[test]
fn a_repository_list_is_refused_naming_the_entry() {
    let refused = |drafts: &[RepositoryDraft]| {
        check_repositories(drafts, |_| false)
            .unwrap_err()
            .to_string()
    };
    let clash = refused(&[
        draft("https://github.com/acme/api"),
        draft("https://github.com/acme/web"),
        draft("https://gitlab.com/other/api.git"),
    ]);
    assert_eq!(
        clash,
        "repositories 1 (https://github.com/acme/api) and 3 (https://gitlab.com/other/api.git) \
             both go into api; give one of them another directory, such as api-2"
    );
    let taken = refused(&[
        draft("https://github.com/acme/api"),
        RepositoryDraft {
            directory: Some("api-2".into()),
            ..draft("https://github.com/acme/web")
        },
        draft("https://gitlab.com/other/api.git"),
    ]);
    assert!(taken.ends_with("such as api-3"), "{taken}");
    let twice = refused(&[
        draft("https://github.com/Acme/API.git"),
        RepositoryDraft {
            directory: Some("again".into()),
            ..draft("https://github.com/acme/api/")
        },
    ]);
    assert_eq!(
        twice,
        "repositories 1 (https://github.com/Acme/API.git) and 2 (https://github.com/acme/api/) \
             are the same repository, github.com/acme/api; list it once"
    );
    let ghost = refused(&[
        draft("https://github.com/acme/api"),
        RepositoryDraft {
            identity: Some(IdentityId(9)),
            ..draft("https://github.com/acme/web")
        },
    ]);
    assert_eq!(
        ghost,
        "repository 2 (https://github.com/acme/web): there is no identity 9"
    );
    let ssh = refused(&[draft("git@git.example.com:acme/api.git")]);
    assert!(
        ssh.starts_with(
            "repository 1 (git@git.example.com:acme/api.git): Puddle reads SSH addresses"
        ),
        "{ssh}"
    );
    let bad_dir = refused(&[RepositoryDraft {
        directory: Some("../up".into()),
        ..draft("https://github.com/acme/api")
    }]);
    assert!(bad_dir.contains("must not start with"), "{bad_dir}");
    let many: Vec<_> = (0..=MAX_REPOSITORIES)
        .map(|n| draft(&format!("https://github.com/acme/r{n}")))
        .collect();
    assert_eq!(
        refused(&many),
        "a workspace holds at most 100 repositories; this list has 101"
    );
    assert!(check_repositories(&many[..MAX_REPOSITORIES], |_| false).is_ok());
}

#[test]
fn a_refused_address_is_named_without_its_credentials() {
    let err = check_repositories(&[draft("  https://me:tok@github.com/a/b  ")], |_| false)
        .unwrap_err()
        .to_string();
    assert!(
        err.starts_with("repository 1 (https://***@github.com/a/b): remove the user name"),
        "{err}"
    );
    assert!(!err.contains("tok"), "{err}");
    // Without a scheme the credential is masked too, whatever the address looks like.
    for typed in [
        "x-access-token:SECRETVALUE@github.com/org/repo",
        "SECRETVALUE@github.com/org/repo",
        "me:SECRETVALUE@git.example.com:org/repo.git",
    ] {
        let err = check_repositories(&[draft(typed)], |_| false)
            .unwrap_err()
            .to_string();
        assert!(!err.contains("SECRETVALUE"), "{typed}: {err}");
        assert!(err.contains("(***@"), "{typed}: {err}");
    }
    // A `#` or `?` inside the password does not end the authority.
    assert_eq!(
        shown("https://me:abc#123@host.test/org/repo"),
        "https://***@host.test/org/repo"
    );
    assert_eq!(
        shown("https://me:abc?x@host.test/org/repo"),
        "https://***@host.test/org/repo"
    );
    let long = format!("https://github.com/{}", "a".repeat(3000));
    let err = check_repositories(&[draft(&long)], |_| false)
        .unwrap_err()
        .to_string();
    assert!(err.len() < 400, "{}", err.len());
}

#[test]
fn a_long_directory_still_gets_a_free_name_that_fits() {
    let long = "a".repeat(CheckoutDir::MAX_LEN);
    let refused = check_repositories(
        &[
            RepositoryDraft {
                directory: Some(long.clone()),
                ..draft("https://github.com/acme/one")
            },
            RepositoryDraft {
                directory: Some(long),
                ..draft("https://github.com/acme/two")
            },
        ],
        |_| false,
    )
    .unwrap_err()
    .to_string();
    let suggested = refused.rsplit(' ').next().unwrap();
    assert_eq!(suggested, format!("{}-2", "a".repeat(98)));
}

#[test]
fn a_start_folder_is_a_plain_path_under_the_volume() {
    for ok in ["api", "api/src", "web site/app", "a.b/c_d"] {
        assert_eq!(StartFolder::parse(ok).unwrap().as_str(), ok);
    }
    assert!(StartFolder::parse(&"a".repeat(255)).is_ok());
    for (bad, why) in [
        ("", "empty"),
        ("/api", "leading /"),
        ("api/", "empty, . or .."),
        ("a//b", "empty, . or .."),
        ("./api", "empty, . or .."),
        ("api/../..", "empty, . or .."),
        ("..", "empty, . or .."),
        ("a\\b", "control characters"),
        ("a\nb", "control characters"),
        (".puddle", "inside .puddle"),
        (".puddle/editor", "inside .puddle"),
        ("lost+found/x", "inside lost+found"),
        (&"a".repeat(256), "255 bytes"),
    ] {
        let err = StartFolder::parse(bad).unwrap_err().to_string();
        assert!(err.contains(why), "{bad:?}: {err}");
    }
    assert_eq!(
        StartFolder::of_checkout(&CheckoutDir::new("src").unwrap()).as_str(),
        "src"
    );
}

#[test]
fn operations_have_wire_names() {
    assert_eq!(Operation::Reclaiming.to_string(), "reclaiming");
    assert_eq!(Operation::Deleting.to_string(), "deleting");
}

#[test]
fn an_error_made_from_a_cause_says_the_causes_message() {
    assert_eq!(
        WorkspaceError::conflict("it is running"),
        WorkspaceError::Conflict("it is running".to_owned())
    );
    assert_eq!(WorkspaceError::invalid("bad name").to_string(), "bad name");
    assert_eq!(
        WorkspaceError::unavailable("no runtime").to_string(),
        "no runtime"
    );
    assert_eq!(
        WorkspaceError::internal("disk gone"),
        WorkspaceError::Internal("disk gone".to_owned())
    );
}

#[test]
fn a_free_label_keeps_the_base_until_it_is_taken_then_numbers_it() {
    let mk = |id: &str, shown: &str, owner: UserId| {
        WorkspaceRecord::new(
            WorkspaceId::new(id).unwrap(),
            owner,
            DisplayName::parse(shown).unwrap(),
            Vec::new(),
        )
    };
    let none: [WorkspaceRecord; 0] = [];
    assert_eq!(free_label(&none, UserId::OWNER, "api").as_str(), "api");
    let one = [mk("a", "api", UserId::OWNER)];
    assert_eq!(free_label(&one, UserId::OWNER, "API").as_str(), "API (2)");
    let two = [
        mk("a", "api", UserId::OWNER),
        mk("b", "api (2)", UserId::OWNER),
    ];
    assert_eq!(free_label(&two, UserId::OWNER, "api").as_str(), "api (3)");
    // Another owner's label is no clash.
    let theirs = [mk("a", "api", UserId::from_stored(2))];
    assert_eq!(free_label(&theirs, UserId::OWNER, "api").as_str(), "api");
}

#[test]
fn a_free_label_is_cut_to_make_room_for_its_number() {
    let long = "n".repeat(DisplayName::MAX_CHARS);
    let taken = [WorkspaceRecord::new(
        WorkspaceId::new("a").unwrap(),
        UserId::OWNER,
        DisplayName::parse(&long).unwrap(),
        Vec::new(),
    )];
    let free = free_label(&taken, UserId::OWNER, &long);
    assert_eq!(free.as_str().chars().count(), DisplayName::MAX_CHARS);
    assert_eq!(
        free.as_str(),
        format!("{} (2)", "n".repeat(DisplayName::MAX_CHARS - 4))
    );
    // A stem that ends in a space loses it before the number.
    let spaced = format!("{} x", "n".repeat(DisplayName::MAX_CHARS - 6));
    let taken = [WorkspaceRecord::new(
        WorkspaceId::new("a").unwrap(),
        UserId::OWNER,
        DisplayName::parse(&spaced).unwrap(),
        Vec::new(),
    )];
    let free = free_label(&taken, UserId::OWNER, &spaced);
    assert_eq!(
        free.as_str(),
        format!("{} x (2)", "n".repeat(DisplayName::MAX_CHARS - 6))
    );
}

#[test]
fn a_free_directory_is_numbered_from_two_and_skips_only_the_taken_numbers() {
    let entries = |dirs: &[&str]| -> Vec<NewRepository> {
        let drafts: Vec<RepositoryDraft> = dirs
            .iter()
            .enumerate()
            .map(|(n, dir)| RepositoryDraft {
                directory: Some((*dir).to_owned()),
                ..draft(&format!("https://github.com/acme/r{n}"))
            })
            .collect();
        check_repositories(&drafts, |_| false).unwrap()
    };
    let api = CheckoutDir::new("api").unwrap();
    assert_eq!(free_directory(&api, &[]).as_str(), "api-2");
    assert_eq!(free_directory(&api, &entries(&["web"])).as_str(), "api-2");
    assert_eq!(free_directory(&api, &entries(&["api-2"])).as_str(), "api-3");
    assert_eq!(
        free_directory(&api, &entries(&["api-2", "api-3", "web"])).as_str(),
        "api-4"
    );
}

#[test]
fn a_free_directory_cuts_the_stem_so_the_number_still_fits() {
    let max = CheckoutDir::MAX_LEN;
    let long = CheckoutDir::new(&"a".repeat(max)).unwrap();
    let cut = free_directory(&long, &[]);
    assert_eq!(cut.as_str(), format!("{}-2", "a".repeat(max - 2)));
    assert_eq!(cut.as_str().len(), max);
}

#[test]
fn an_address_may_be_as_long_as_the_limit_and_no_longer() {
    let at_limit = format!(
        "https://github.com/{}",
        "a".repeat(MAX_REPO_URL_LEN - "https://github.com/".len())
    );
    assert_eq!(at_limit.len(), MAX_REPO_URL_LEN);
    assert_eq!(RepoUrl::parse(&at_limit).unwrap().as_str(), at_limit);
    assert!(RepoUrl::parse(&format!("{at_limit}a")).is_err());
}

#[test]
fn a_quoted_address_is_cut_only_past_two_hundred_characters() {
    let url = |n: usize| {
        format!(
            "https://github.com/{}",
            "a".repeat(n - "https://github.com/".len())
        )
    };
    assert_eq!(shown(&url(200)), url(200));
    assert_eq!(shown(&url(201)), format!("{}…", url(200)));
}

#[test]
fn a_refused_list_says_which_entry_and_input_it_is_about() {
    use crate::ErrorField;
    let place =
        |drafts: &[RepositoryDraft]| check_repositories(drafts, |_| false).unwrap_err().place();
    assert_eq!(
        place(&[
            draft("https://github.com/acme/api"),
            draft("ssh://nonsense")
        ]),
        Some((2, ErrorField::Url))
    );
    assert_eq!(
        place(&[
            draft("https://github.com/acme/api"),
            draft("https://gitlab.com/other/api.git")
        ]),
        Some((2, ErrorField::Directory))
    );
    let many: Vec<_> = (0..=MAX_REPOSITORIES)
        .map(|n| draft(&format!("https://github.com/acme/r{n}")))
        .collect();
    assert_eq!(place(&many), None);
}

#[test]
fn the_default_sizes_and_the_phrases_a_service_offers_are_as_documented() {
    assert_eq!(DEFAULT_DISK_MIB, 32_768);
    assert_eq!(DEFAULT_ROOT_DISK_MIB, 4_096);
    assert_eq!(NoWorkspaces.default_image_description(), None);
    assert_eq!(
        StartFolder::parse("src/app").unwrap().to_string(),
        "src/app"
    );
}

#[test]
fn the_editor_links_percent_encode_the_path_and_keep_its_safe_characters() {
    let target = DesktopTarget {
        ssh_host: "puddle-shop".into(),
        // flake-ok: only turned into a link and compared as a value, never opened as a path
        path: "/home/me/my project/a-b_c.d~e/ü".into(),
    };
    assert_eq!(
        target.remote_uri(),
        "vscode-remote://ssh-remote+puddle-shop/home/me/my%20project/a-b_c.d~e/%C3%BC"
    );
    assert_eq!(
        target.open_uri(),
        "vscode://vscode-remote/ssh-remote+puddle-shop/home/me/my%20project/a-b_c.d~e/%C3%BC"
    );
}

#[test]
fn a_build_without_workspaces_knows_no_branches() {
    let workspace = OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new("web").unwrap());
    assert_eq!(NoWorkspaces.known_branches(&workspace), BTreeMap::new());
}

#[tokio::test]
async fn the_default_service_has_no_image_download_and_no_usage() {
    let idle = ImageDownload::plain(ImageDownloadState::Idle);
    assert_eq!(NoWorkspaces.image_download(), idle);
    // Starting or cancelling one changes nothing where nothing can download.
    assert_eq!(NoWorkspaces.start_image_download(), idle);
    assert_eq!(NoWorkspaces.cancel_image_download(), idle);
    let owned = OwnedWorkspace::for_test(UserId::OWNER, &WorkspaceId::new("demo").unwrap());
    let err = NoWorkspaces.usage(&owned).await.unwrap_err().to_string();
    assert!(err.contains("not available"), "{err}");
}
