// SPDX-License-Identifier: AGPL-3.0-or-later
#[test]
fn the_fake_finds_a_checkout_by_its_head_and_its_origin_by_a_url_line() {
    let tmp = tempfile::tempdir().unwrap();
    let shop = tmp.path().join("Shop");
    std::fs::create_dir_all(shop.join(".git")).unwrap();
    std::fs::write(shop.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let service = FakeWorkspaces::new(
        Arc::new(puddle_types::NullSink),
        Arc::new(ManualClock::new(0)),
    );
    let found = service
        .local_checkout(&format!("{}/", shop.display()))
        .unwrap();
    assert_eq!(found.folder_name, "Shop");
    assert_eq!(found.git_dir, shop.join(".git"));
    assert_eq!(found.origin, Err(OriginRefusal::NoOrigin));
    std::fs::write(
        shop.join(".git").join("config"),
        "[remote \"origin\"]\n\turl = https://github.com/acme/shop.git\n",
    )
    .unwrap();
    let by_git = service
        .local_checkout(&shop.join(".git").display().to_string())
        .unwrap();
    assert_eq!(
        by_git.origin.as_deref(),
        Ok("https://github.com/acme/shop.git")
    );
    let err = service
        .local_checkout(&tmp.path().display().to_string())
        .unwrap_err()
        .to_string();
    assert!(err.contains("has no .git"), "{err}");
}
use crate::owned::OwnedWorkspace;
use puddle_store::ManualClock;
use puddle_store::UserId;
use puddle_types::CollectingSink;

use super::*;
use crate::workspaces::{NewRepository, NoGitSetup, RepoUrl, Repository};

fn id(s: &str) -> WorkspaceId {
    WorkspaceId::new(s).unwrap()
}

fn fake() -> (FakeWorkspaces, Arc<CollectingSink>) {
    let sink = Arc::new(CollectingSink::default());
    let fake = FakeWorkspaces::new(sink.clone(), Arc::new(ManualClock::new(7)));
    (fake, sink)
}

fn new_ws(name: &str) -> NewWorkspace {
    NewWorkspace::new(
        UserId::OWNER,
        DisplayName::parse(name).unwrap(),
        vec![NewRepository {
            repository: Repository::at_default_directory(
                EntryId::from_random([1; 5]),
                RepoUrl::parse("https://example.com/a/b").unwrap(),
            ),
            identity: None,
            pull: true,
            push: true,
            push_block: None,
            local: None,
        }],
    )
}

fn seeded(fake: &FakeWorkspaces, name: &str, status: WorkspaceStatus) {
    let mut record = WorkspaceRecord::new(
        id(name),
        UserId::OWNER,
        DisplayName::parse(name).unwrap(),
        Vec::new(),
    );
    record.status = status;
    fake.seed(record, Unsaved::default());
}

fn steps(sink: &CollectingSink) -> Vec<WorkspaceStep> {
    sink.events()
        .into_iter()
        .filter_map(|e| match e {
            Event::WorkspaceProgress { step, .. } => Some(step),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_rename_changes_only_the_label_and_works_on_a_running_workspace() {
    let (fake, sink) = fake();
    seeded(&fake, "w", WorkspaceStatus::Running);
    let shown = DisplayName::parse("Web shop").unwrap();
    let renamed = fake
        .rename(
            &OwnedWorkspace::for_test(UserId::OWNER, &id("w")),
            shown.clone(),
        )
        .await
        .unwrap();
    assert_eq!(renamed.label(), "Web shop");
    assert_eq!(
        (renamed.id.as_str(), renamed.name.as_str()),
        ("w", "Web shop")
    );
    assert_eq!(renamed.status, WorkspaceStatus::Running);
    assert_eq!(
        fake.get(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
            .await
            .unwrap()
            .name,
        shown
    );
    assert!(
        sink.events().is_empty(),
        "a rename restarts and announces nothing"
    );
}

#[tokio::test]
async fn a_rename_clash_is_refused_and_a_create_cannot_take_a_label_in_use() {
    let (fake, _) = fake();
    seeded(&fake, "a", WorkspaceStatus::Stopped);
    seeded(&fake, "b", WorkspaceStatus::Stopped);
    fake.rename(
        &OwnedWorkspace::for_test(UserId::OWNER, &id("a")),
        DisplayName::parse("Shop").unwrap(),
    )
    .await
    .unwrap();
    let clash = fake
        .rename(
            &OwnedWorkspace::for_test(UserId::OWNER, &id("b")),
            DisplayName::parse("shop").unwrap(),
        )
        .await;
    assert!(matches!(clash, Err(WorkspaceError::Conflict(_))));
    assert_eq!(
        fake.get(&OwnedWorkspace::for_test(UserId::OWNER, &id("b")))
            .await
            .unwrap()
            .name
            .as_str(),
        "b"
    );
    // `a` now answers to "Shop", so a new workspace named "shop" is not free.
    let taken = fake.create(new_ws("shop"), &NoGitSetup).await;
    assert!(matches!(taken, Err(WorkspaceError::Conflict(_))));
    assert!(matches!(
        fake.rename(
            &OwnedWorkspace::for_test(UserId::OWNER, &id("nope")),
            DisplayName::parse("x").unwrap()
        )
        .await,
        Err(WorkspaceError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_create_ends_running_as_the_lifecycle_table_says() {
    let (fake, _) = fake();
    let made = fake.create(new_ws("web"), &NoGitSetup).await.unwrap();
    assert_eq!(made.status, WorkspaceStatus::Created);
    assert_eq!(made.busy, Some(Operation::Creating));
    fake.idle().await;
    let done = fake
        .get(&OwnedWorkspace::for_test(UserId::OWNER, &made.id))
        .await
        .unwrap();
    assert_eq!(done.status, WorkspaceStatus::Running);
    assert_eq!(done.busy, None);
}

#[tokio::test]
async fn a_restored_disk_takes_a_numbered_name_when_its_name_is_in_use() {
    let (fake, _) = fake();
    seeded(&fake, "other", WorkspaceStatus::Stopped);
    fake.rename(
        &OwnedWorkspace::for_test(UserId::OWNER, &id("other")),
        DisplayName::parse("Disk").unwrap(),
    )
    .await
    .unwrap();
    let url = RepoUrl::parse("https://example.com/a/b").unwrap();
    fake.add_orphan_volume(&id("disk"), None);
    let restored = fake
        .restore_orphan(&id("disk"), UserId::OWNER, Some(url.clone()), &NoGitSetup)
        .await
        .unwrap();
    assert_eq!(restored.id, id("disk"));
    assert_eq!(restored.name.as_str(), "disk (2)");
    // A disk that holds a checkout is named after its folder, as the host names it.
    fake.add_orphan_volume(
        &id("disk-2"),
        Some(RepoUrl::parse("https://example.com/acme/shop.git").unwrap()),
    );
    let named = fake
        .restore_orphan(&id("disk-2"), UserId::OWNER, None, &NoGitSetup)
        .await
        .unwrap();
    assert_eq!(named.name.as_str(), "shop");
    // A listed id is still never replaced.
    fake.add_orphan_volume(&id("other"), None);
    let clash = fake
        .restore_orphan(&id("other"), UserId::OWNER, Some(url), &NoGitSetup)
        .await;
    assert!(
        matches!(&clash, Err(WorkspaceError::Conflict(m)) if m.contains("nothing was replaced")),
        "{clash:?}"
    );
}

#[tokio::test]
async fn a_failed_stop_leaves_the_workspace_running() {
    let (fake, sink) = fake();
    seeded(&fake, "w", WorkspaceStatus::Running);
    fake.fail_next(Operation::Stopping, "the VM would not stop");
    fake.stop(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    fake.idle().await;
    assert_eq!(
        fake.get(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
            .await
            .unwrap()
            .status,
        WorkspaceStatus::Running
    );
    assert_eq!(steps(&sink).last(), Some(&WorkspaceStep::Failed));
}

#[tokio::test]
async fn failed_reclaim_and_delete_change_nothing() {
    let (fake, sink) = fake();
    seeded(&fake, "w", WorkspaceStatus::Stopped);
    fake.fail_next(Operation::Reclaiming, "trim failed");
    fake.reclaim(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    fake.idle().await;
    fake.fail_next(Operation::Deleting, "volume busy");
    fake.delete(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")), None)
        .await
        .unwrap();
    fake.idle().await;
    let record = fake
        .get(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    assert_eq!(record.busy, None);
    assert_eq!(record.status, WorkspaceStatus::Stopped);
    let failed = steps(&sink)
        .iter()
        .filter(|s| **s == WorkspaceStep::Failed)
        .count();
    assert_eq!(failed, 2);
}

#[tokio::test]
async fn a_reclaim_gives_back_half_the_used_disk() {
    let (fake, _) = fake();
    let mut record = WorkspaceRecord::new(
        id("w"),
        UserId::OWNER,
        DisplayName::parse("w").unwrap(),
        Vec::new(),
    );
    record.status = WorkspaceStatus::Stopped;
    record.disk_used_mib = Some(100);
    fake.seed(record, Unsaved::default());
    fake.reclaim(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    fake.idle().await;
    assert_eq!(
        fake.get(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
            .await
            .unwrap()
            .disk_used_mib,
        Some(50)
    );
}

#[tokio::test]
async fn a_service_with_nothing_to_read_leaves_the_figures_as_they_are() {
    let (fake, _) = fake();
    let mut record = WorkspaceRecord::new(
        id("w"),
        UserId::OWNER,
        DisplayName::parse("w").unwrap(),
        Vec::new(),
    );
    record.disk_used_mib = Some(100);
    fake.seed(record, Unsaved::default());
    fake.refresh_disk_use(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await;
    let got = fake
        .get(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    assert_eq!(got.disk_used_mib, Some(100));
}

#[tokio::test]
async fn reclaim_waits_out_a_boot_or_shutdown() {
    let (fake, _) = fake();
    seeded(&fake, "a", WorkspaceStatus::Starting);
    seeded(&fake, "b", WorkspaceStatus::Draining);
    seeded(&fake, "c", WorkspaceStatus::Running);
    for name in ["a", "b"] {
        assert!(matches!(
            fake.reclaim(&OwnedWorkspace::for_test(UserId::OWNER, &id(name)))
                .await,
            Err(WorkspaceError::Conflict(_))
        ));
    }
    assert!(
        fake.reclaim(&OwnedWorkspace::for_test(UserId::OWNER, &id("c")))
            .await
            .is_ok()
    );
    fake.idle().await;
}

#[tokio::test]
async fn names_that_make_the_same_id_get_numbers_until_the_draws_run_out() {
    let (fake, _) = fake();
    // Seventeen different names, one label: "w" and a mark.
    let names: Vec<String> = "!#$%&*+,.:;<=>?@^"
        .chars()
        .map(|m| format!("w{m}"))
        .collect();
    for (n, name) in names[..16].iter().enumerate() {
        let made = fake.create(new_ws(name), &NoGitSetup).await.unwrap();
        let want = if n == 0 {
            "w".to_owned()
        } else {
            format!("w-{}", n + 1)
        };
        assert_eq!(made.id.as_str(), want);
    }
    let err = fake
        .create(new_ws(&names[16]), &NoGitSetup)
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::Unavailable(_)), "{err}");
    assert!(
        err.to_string().contains("no free workspace id was found"),
        "{err}"
    );
}

#[tokio::test]
async fn a_name_of_the_longest_length_still_makes_a_workspace() {
    let (fake, _) = fake();
    let long = "n".repeat(DisplayName::MAX_CHARS);
    let made = fake.create(new_ws(&long), &NoGitSetup).await.unwrap();
    assert_eq!(made.name.as_str(), long);
    assert!(made.id.as_str().len() <= WorkspaceId::MAX_LEN);
}

#[tokio::test]
async fn operations_on_unknown_workspaces_are_not_found() {
    let (fake, _) = fake();
    let ghost = id("ghost");
    assert!(matches!(
        fake.get(&OwnedWorkspace::for_test(UserId::OWNER, &ghost))
            .await,
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        fake.start(&OwnedWorkspace::for_test(UserId::OWNER, &ghost))
            .await,
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(matches!(
        fake.delete(&OwnedWorkspace::for_test(UserId::OWNER, &ghost), None)
            .await,
        Err(WorkspaceError::NotFound(_))
    ));
    assert!(!fake.set_unsaved(&ghost, Unsaved::default()));
    assert_eq!(fake.list(UserId::OWNER).await.unwrap(), []);
}

#[tokio::test]
async fn steps_pause_for_the_configured_delay() {
    tokio::time::pause();
    let sink = Arc::new(CollectingSink::default());
    let fake = FakeWorkspaces::with_options(
        sink.clone(),
        Arc::new(ManualClock::new(0)),
        Arc::new(FakeLauncher::new()),
        Duration::from_millis(300),
    );
    fake.create(new_ws("slow"), &NoGitSetup).await.unwrap();
    tokio::task::yield_now().await;
    assert!(
        steps(&sink).is_empty(),
        "nothing before the first pause ends"
    );
    fake.idle().await;
    // The volume, the pull and its four reports (three downloading, one unpacking), the clone.
    assert_eq!(steps(&sink).len(), 8);
    assert!(format!("{fake:?}").contains("workspaces"));
}

#[tokio::test]
async fn the_fingerprint_follows_every_part_of_the_report() {
    let (fake, _) = fake();
    seeded(&fake, "w", WorkspaceStatus::Stopped);
    let base = fake
        .delete_check(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
        .await
        .unwrap();
    let mut seen = vec![base.fingerprint.clone()];
    let variants = [
        Unsaved {
            repos: vec![RepoFindings {
                dir: "r".into(),
                ..RepoFindings::default()
            }],
            ..Unsaved::default()
        },
        Unsaved {
            other: Listing {
                items: vec![],
                more: 1,
            },
            ..Unsaved::default()
        },
        Unsaved {
            errors: vec!["r: unreadable".into()],
            ..Unsaved::default()
        },
        Unsaved {
            repos: vec![RepoFindings {
                dir: "r".into(),
                stashes: Listing {
                    items: vec!["s".into()],
                    more: 0,
                },
                ..RepoFindings::default()
            }],
            ..Unsaved::default()
        },
    ];
    for unsaved in variants {
        assert!(fake.set_unsaved(&id("w"), unsaved));
        seen.push(
            fake.delete_check(&OwnedWorkspace::for_test(UserId::OWNER, &id("w")))
                .await
                .unwrap()
                .fingerprint,
        );
    }
    let unique: std::collections::BTreeSet<_> = seen.iter().collect();
    assert_eq!(unique.len(), seen.len(), "{seen:?}");
}

#[tokio::test]
async fn the_launcher_records_what_it_opened() {
    let launcher = FakeLauncher::new();
    let record = WorkspaceRecord::new(
        id("w"),
        UserId::OWNER,
        DisplayName::parse("w").unwrap(),
        Vec::new(),
    );
    let target = DesktopTarget {
        ssh_host: "puddle-w".into(),
        path: "/workspace".into(),
    };
    launcher.open_desktop(&record, &target).await.unwrap();
    launcher.fail_next("nope");
    assert_eq!(
        launcher
            .open_desktop(&record, &target)
            .await
            .unwrap_err()
            .to_string(),
        "nope"
    );
    launcher.open_desktop(&record, &target).await.unwrap();
    assert_eq!(launcher.opened(), [id("w"), id("w")]);
}

#[tokio::test]
async fn the_launcher_records_the_browser_windows_it_opened_and_can_fail_one() {
    let launcher = FakeLauncher::new();
    let record = WorkspaceRecord::new(
        id("w"),
        UserId::OWNER,
        DisplayName::parse("w").unwrap(),
        Vec::new(),
    );
    let target = BrowserTarget {
        origin: "http://w.localhost:18080".into(),
        front: SocketAddr::from(([127, 0, 0, 1], 18080)),
        settings: puddle_settings::resolve(
            &puddle_settings::GlobalSettings::default(),
            None::<&puddle_settings::WorkspaceSettings>,
        ),
        login: None,
        open: None,
    };
    launcher.fail_next("no window");
    assert_eq!(
        launcher
            .open_browser(&record, &target)
            .await
            .unwrap_err()
            .to_string(),
        "no window"
    );
    launcher.open_browser(&record, &target).await.unwrap();
    assert_eq!(launcher.browsers_opened(), [id("w")]);
    assert_eq!(launcher.opened(), []);
}

#[tokio::test]
async fn an_attach_names_the_origin_and_the_ssh_alias_by_the_id() {
    #[derive(Default)]
    struct Seen(Mutex<Vec<String>>);
    impl Launcher for Seen {
        fn open_desktop<'a>(
            &'a self,
            _workspace: &'a WorkspaceRecord,
            target: &'a DesktopTarget,
        ) -> BoxFuture<'a, Result<(), LaunchError>> {
            Box::pin(async move {
                self.0.lock().unwrap().push(target.ssh_host.clone());
                Ok(())
            })
        }
        fn open_browser<'a>(
            &'a self,
            _workspace: &'a WorkspaceRecord,
            target: &'a BrowserTarget,
        ) -> BoxFuture<'a, Result<(), LaunchError>> {
            Box::pin(async move {
                self.0.lock().unwrap().push(target.origin.clone());
                Ok(())
            })
        }
    }
    let seen = Arc::new(Seen::default());
    let fake = FakeWorkspaces::with_options(
        Arc::new(CollectingSink::default()),
        Arc::new(ManualClock::new(7)),
        seen.clone(),
        Duration::ZERO,
    );
    let mut record = WorkspaceRecord::new(
        id("k7m2x9qa"),
        UserId::OWNER,
        DisplayName::parse("shop").unwrap(),
        Vec::new(),
    );
    record.status = WorkspaceStatus::Running;
    fake.seed(record, Unsaved::default());
    fake.attach(
        &OwnedWorkspace::for_test(UserId::OWNER, &id("k7m2x9qa")),
        AttachMode::Browser,
    )
    .await
    .unwrap();
    fake.attach(
        &OwnedWorkspace::for_test(UserId::OWNER, &id("k7m2x9qa")),
        AttachMode::Desktop,
    )
    .await
    .unwrap();
    let seen = seen.0.lock().unwrap().clone();
    assert!(
        seen[0].starts_with("http://k7m2x9qa.localhost:"),
        "{seen:?}"
    );
    assert_eq!(seen[1], "puddle-k7m2x9qa");
}

#[tokio::test]
async fn a_list_holds_only_the_asking_users_workspaces() {
    let (fake, _) = fake();
    let other = UserId::from_stored(2);
    seeded(&fake, "mine", WorkspaceStatus::Stopped);
    fake.seed(
        WorkspaceRecord::new(
            id("theirs"),
            other,
            DisplayName::parse("theirs").unwrap(),
            Vec::new(),
        ),
        Unsaved::default(),
    );
    let ids = |records: Vec<WorkspaceRecord>| records.into_iter().map(|r| r.id).collect::<Vec<_>>();
    assert_eq!(ids(fake.list(UserId::OWNER).await.unwrap()), [id("mine")]);
    assert_eq!(ids(fake.list(other).await.unwrap()), [id("theirs")]);
    let every = fake
        .list_every_user(&puddle_store::testing::all_users())
        .await
        .unwrap();
    assert_eq!(ids(every), [id("mine"), id("theirs")]);
}

fn paced_fake(delay_ms: u64) -> (FakeWorkspaces, Arc<CollectingSink>) {
    let sink = Arc::new(CollectingSink::default());
    let fake = FakeWorkspaces::with_options(
        sink.clone(),
        Arc::new(ManualClock::new(0)),
        Arc::new(FakeLauncher::new()),
        Duration::from_millis(delay_ms),
    );
    (fake, sink)
}

fn download_events(sink: &CollectingSink) -> Vec<ImageDownload> {
    sink.events()
        .into_iter()
        .filter_map(|e| match e {
            Event::ImageDownloadChanged { download } => Some(download),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_started_download_counts_up_and_ends_ready_and_a_new_start_changes_nothing() {
    let (fake, sink) = paced_fake(100);
    assert_eq!(
        fake.image_download(),
        ImageDownload::plain(ImageDownloadState::Idle)
    );

    let first = fake.start_image_download();
    assert_eq!(first.state, ImageDownloadState::Downloading);
    assert_eq!(first.bytes_done, Some(0));
    assert_eq!(first.bytes_total, Some(FAKE_PULL_BYTES));
    // A start while it runs gives the same answer and emits nothing more.
    assert_eq!(fake.start_image_download(), first);
    assert_eq!(download_events(&sink).len(), 1);

    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        fake.image_download().bytes_done,
        Some(FAKE_PULL_DOWNLOAD[0])
    );

    tokio::time::sleep(Duration::from_millis(500)).await;
    let ready = ImageDownload::plain(ImageDownloadState::Ready);
    assert_eq!(fake.image_download(), ready);
    let reported = download_events(&sink);
    // The start, the three counts, then ready.
    assert_eq!(reported.len(), 5);
    assert_eq!(reported.last(), Some(&ready));

    assert_eq!(fake.start_image_download(), ready);
    assert_eq!(download_events(&sink).len(), 5);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_download_goes_idle_and_its_run_ends_without_saying_ready() {
    let (fake, sink) = paced_fake(100);
    let idle = ImageDownload::plain(ImageDownloadState::Idle);
    // Nothing runs: a cancel changes nothing and says nothing.
    assert_eq!(fake.cancel_image_download(), idle);
    assert_eq!(download_events(&sink), []);

    fake.start_image_download();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(fake.cancel_image_download(), idle);
    assert_eq!(download_events(&sink).last(), Some(&idle));
    let said = download_events(&sink).len();

    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(fake.image_download(), idle);
    assert_eq!(download_events(&sink).len(), said, "the old run went quiet");

    // A new start after the cancel runs on its own.
    assert_eq!(
        fake.start_image_download().state,
        ImageDownloadState::Downloading
    );
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(
        fake.image_download(),
        ImageDownload::plain(ImageDownloadState::Ready)
    );
}
