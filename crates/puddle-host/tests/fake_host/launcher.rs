// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stand-ins the host is started with: UI assets, the window launcher and the secret stores.

use super::*;

#[derive(Debug)]
pub(super) struct TestUi;

impl UiAssets for TestUi {
    fn get(&self, path: &str) -> Option<UiFile> {
        (path.is_empty() || path == "index.html")
            .then(|| UiFile::new(&b"<html>Puddle test ui</html>"[..], "text/html"))
    }
}

#[derive(Debug, Default)]
pub(super) struct RecordingLauncher {
    /// Makes the next launch fail with this message (once).
    pub(super) fail_with: Mutex<Option<String>>,
    pub(super) opened: Mutex<Vec<String>>,
    pub(super) targets: Mutex<Vec<DesktopTarget>>,
    /// What each browser window was asked to open, in order.
    pub(super) browser: Mutex<Vec<BrowserTarget>>,
    /// The workspaces whose windows were asked to close, in order.
    pub(super) closed: Mutex<Vec<String>>,
    /// The workspaces whose browser data was asked to go, in order.
    pub(super) forgotten: Mutex<Vec<String>>,
    /// Makes every forget fail with this message.
    pub(super) forget_fails_with: Mutex<Option<String>>,
    /// The ids the shell says it keeps browser data under.
    pub(super) data_under: Mutex<Vec<String>>,
    /// A path to make unwritable when a window is asked to close: the first thing a delete does
    /// once its mark is saved.
    pub(super) unwritable_on_close: Mutex<Option<PathBuf>>,
}

impl Launcher for RecordingLauncher {
    fn open_desktop<'a>(
        &'a self,
        workspace: &'a WorkspaceRecord,
        target: &'a DesktopTarget,
    ) -> futures_util::future::BoxFuture<'a, Result<(), LaunchError>> {
        Box::pin(async move {
            let taken = self.fail_with.lock().unwrap().take();
            if let Some(message) = taken {
                return Err(LaunchError::new(message));
            }
            self.opened.lock().unwrap().push(workspace.name.to_string());
            self.targets.lock().unwrap().push(target.clone());
            Ok(())
        })
    }

    fn open_browser<'a>(
        &'a self,
        _workspace: &'a WorkspaceRecord,
        target: &'a BrowserTarget,
    ) -> futures_util::future::BoxFuture<'a, Result<(), LaunchError>> {
        Box::pin(async move {
            let taken = self.fail_with.lock().unwrap().take();
            if let Some(message) = taken {
                return Err(LaunchError::new(message));
            }
            self.browser.lock().unwrap().push(target.clone());
            Ok(())
        })
    }

    fn close_browser<'a>(
        &'a self,
        workspace: &'a WorkspaceId,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        Box::pin(async move {
            self.closed.lock().unwrap().push(workspace.to_string());
            let taken = self.unwritable_on_close.lock().unwrap().take();
            if let Some(path) = taken {
                make_unwritable(&path);
            }
        })
    }

    fn forget_browser<'a>(
        &'a self,
        workspace: &'a WorkspaceId,
    ) -> futures_util::future::BoxFuture<'a, Result<(), LaunchError>> {
        Box::pin(async move {
            self.forgotten.lock().unwrap().push(workspace.to_string());
            let forget_fails = self.forget_fails_with.lock().unwrap().clone();
            match forget_fails {
                Some(message) => Err(LaunchError::new(message)),
                None => Ok(()),
            }
        })
    }

    fn has_browser_data(&self, workspace: &WorkspaceId) -> bool {
        self.data_under
            .lock()
            .unwrap()
            .iter()
            .any(|id| id == workspace.as_str())
    }
}

/// A launcher with no window, as `puddle serve` has: it answers a desktop attach like the
/// recording one and leaves `open_browser` at the trait's default.
pub(super) struct DesktopOnly(pub(super) Arc<RecordingLauncher>);

impl Launcher for DesktopOnly {
    fn open_desktop<'a>(
        &'a self,
        workspace: &'a WorkspaceRecord,
        target: &'a DesktopTarget,
    ) -> futures_util::future::BoxFuture<'a, Result<(), LaunchError>> {
        self.0.open_desktop(workspace, target)
    }
}

/// The rig's memory store under a store that wraps it by value, such as the index.
pub(super) struct SharedSecrets(pub(super) Arc<MemoryStore>);

impl puddle_secrets::SecretStore for SharedSecrets {
    fn get(
        &self,
        id: &puddle_secrets::StoredId,
    ) -> Result<Option<puddle_secrets::Secret>, puddle_secrets::StoreError> {
        self.0.get(id)
    }
    fn set(
        &self,
        id: &puddle_secrets::StoredId,
        secret: &puddle_secrets::Secret,
    ) -> Result<(), puddle_secrets::StoreError> {
        self.0.set(id, secret)
    }
    fn delete(&self, id: &puddle_secrets::StoredId) -> Result<(), puddle_secrets::StoreError> {
        self.0.delete(id)
    }
    fn keep_local(&self, id: &puddle_secrets::StoredId) -> Result<(), puddle_secrets::StoreError> {
        self.0.keep_local(id)
    }
}

/// How many deletes of the saved logins of the `counted` workspace the rig's store saw, and the
/// workspace whose saved logins it holds back.
#[derive(Default)]
pub(super) struct HeldDeletes {
    pub(super) counted: Mutex<Option<WorkspaceId>>,
    pub(super) count: AtomicUsize,
    pub(super) held: Mutex<Option<WorkspaceId>>,
    /// Woken when the test changes `held`.
    pub(super) released: std::sync::Condvar,
}

impl HeldDeletes {
    /// Holds back the saved logins of `workspace`, or with `None` lets every held delete go on.
    pub(super) fn hold(&self, workspace: Option<WorkspaceId>) {
        *self.held.lock().unwrap() = workspace;
        self.released.notify_all();
    }
}

/// The rig's memory store, counting deletes and holding back the held workspace's saved logins
/// until the test lets them go.
pub(super) struct Counted(pub(super) Arc<MemoryStore>, pub(super) Arc<HeldDeletes>);

impl puddle_secrets::SecretStore for Counted {
    fn get(
        &self,
        id: &puddle_secrets::StoredId,
    ) -> Result<Option<puddle_secrets::Secret>, puddle_secrets::StoreError> {
        self.0.get(id)
    }
    fn set(
        &self,
        id: &puddle_secrets::StoredId,
        secret: &puddle_secrets::Secret,
    ) -> Result<(), puddle_secrets::StoreError> {
        self.0.set(id, secret)
    }
    fn delete(&self, id: &puddle_secrets::StoredId) -> Result<(), puddle_secrets::StoreError> {
        let of = |workspace: &Option<WorkspaceId>| {
            workspace
                .as_ref()
                .is_some_and(|w| puddle_logins::is_saved_login_of(id, w))
        };
        if of(&self.1.counted.lock().unwrap()) {
            self.1.count.fetch_add(1, Ordering::SeqCst);
        }
        // Blocks like a keyring that waits for the user, until the test lets it go.
        drop(
            self.1
                .released
                .wait_while(self.1.held.lock().unwrap(), |held| of(held))
                .unwrap(),
        );
        self.0.delete(id)
    }
    fn keep_local(&self, id: &puddle_secrets::StoredId) -> Result<(), puddle_secrets::StoreError> {
        self.0.keep_local(id)
    }
}
