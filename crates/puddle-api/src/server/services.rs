// SPDX-License-Identifier: AGPL-3.0-or-later
//! The services the API serves from, and the builders that swap one for a test double.

use std::sync::Arc;

use puddle_netpolicy::{CompanySignals, NoSignals, PuddleEndpoints};
use puddle_secrets::SecretStore;
use puddle_store::{AccountSecrets, Clock, Store};
use puddle_types::Problems;

use crate::events::EventHub;
use crate::front::{NameResolver, SystemResolver};
use crate::settings::SettingsRepo;
use puddle_services::backup::{BackupService, NoBackup};
use puddle_services::block_check::{BlockCheck, NoBlockCheck};
use puddle_services::credential_store::{CredentialStoreService, NoCredentialStore};
use puddle_services::credentials::{CredentialService, NoCredentials, NoSecretStore};
use puddle_services::dev_cert::{DevCertService, NoDevCert};
use puddle_services::doctor::{DoctorService, NoDoctor};
use puddle_services::learned::{LearnedService, NoLearned};
use puddle_services::network_health::{NetworkHealthService, NoNetworkHealth};
use puddle_services::ports::{NoPorts, PortsService};
use puddle_services::proxy_sign_in::{NoProxySignIns, ProxySignInService};
use puddle_services::repos::{NoRepos, RepoService};
use puddle_services::restore::{NoRestore, RestoreService};
use puddle_services::terminals::{NoTerminals, TerminalService};
use puddle_services::uploads::{NoUploads, UploadService};
use puddle_services::workspaces::{NoWorkspaces, WorkspaceService};

/// What the API serves from.
#[derive(Clone)]
#[non_exhaustive]
pub struct Services {
    /// Rules, pending requests and the audit log.
    pub store: Arc<Store>,
    /// Settings documents.
    pub settings: Arc<dyn SettingsRepo>,
    /// The event hub SSE subscribers read from; give the same hub to whatever emits events,
    /// including the store (`Store::with_events`), which emits the pending, rule and audit
    /// events.
    pub events: Arc<EventHub>,
    /// The background problems `GET /api/problems` lists. [`Services::new`] starts with a list
    /// of its own that announces changes on `events`; give the one the host raises into with
    /// [`Services::with_problems`].
    pub problems: Arc<Problems>,
    /// The clock consents are stamped with.
    pub clock: Arc<dyn Clock>,
    /// The workspaces resource. [`Services::new`] starts with [`NoWorkspaces`], which answers
    /// 503; set the real one with [`Services::with_workspaces`].
    pub workspaces: Arc<dyn WorkspaceService>,
    /// The network-health report. [`Services::new`] starts with [`NoNetworkHealth`], which
    /// answers 503; set the real one with [`Services::with_network_health`].
    pub network_health: Arc<dyn NetworkHealthService>,
    /// What the identities screens ask the host: accounts found, credential checks, pasted
    /// tokens, sign-ins. [`Services::new`] starts with [`NoCredentials`], which answers 503; set
    /// the real one with [`Services::with_credentials`].
    pub credentials: Arc<dyn CredentialService>,
    /// Where the values of environment secrets are kept, the operating system's credential store
    /// on a real host. [`Services::new`] starts with one that is never available, so a secret is
    /// refused (503) instead of kept somewhere it would be lost; set the real one with
    /// [`Services::with_secret_store`].
    pub secrets: Arc<dyn SecretStore>,
    /// The repositories the identities' credentials reach, and who a credential's account is.
    /// [`Services::new`] starts with [`NoRepos`], which answers 503; set the real one with
    /// [`Services::with_repos`].
    pub repos: Arc<dyn RepoService>,
    /// The backup download in Settings. [`Services::new`] starts with [`NoBackup`], which answers
    /// 503; set the real one with [`Services::with_backup`].
    pub backup: Arc<dyn BackupService>,
    /// The restore preview in Settings. [`Services::new`] starts with [`NoRestore`], which answers
    /// 503; set the real one with [`Services::with_restore`].
    pub restore: Arc<dyn RestoreService>,
    /// The system check. [`Services::new`] starts with [`NoDoctor`], which answers 503; set the
    /// real one with [`Services::with_doctor`].
    pub doctor: Arc<dyn DoctorService>,
    /// The credential store check behind the first-run banner's Retry. [`Services::new`] starts
    /// with [`NoCredentialStore`], which answers 503; set the real one with
    /// [`Services::with_credential_store`].
    pub credential_store: Arc<dyn CredentialStoreService>,
    /// Where the development certificate stands. [`Services::new`] starts with [`NoDevCert`],
    /// which says "not checked"; set the real one with [`Services::with_dev_cert`].
    pub dev_cert: Arc<dyn DevCertService>,
    /// A workspace's ports and forwards. [`Services::new`] starts with [`NoPorts`], which answers
    /// 503; set the real one with [`Services::with_ports`].
    pub ports: Arc<dyn PortsService>,
    /// Files put into a workspace. [`Services::new`] starts with [`NoUploads`], which answers 503;
    /// set the real one with [`Services::with_uploads`].
    pub uploads: Arc<dyn UploadService>,
    /// The hosts a workspace's tools refused Puddle's certificate for. [`Services::new`] starts
    /// with [`NoLearned`] (an empty list); set the real one with [`Services::with_learned`].
    pub learned: Arc<dyn LearnedService>,
    /// Terminals: a shell in a running workspace. Starts with [`NoTerminals`]; set the real one with
    /// [`Services::with_terminals`].
    pub terminals: Arc<dyn TerminalService>,
    /// The sign-ins for company proxies that ask for a user name and password.
    /// [`Services::new`] starts with [`NoProxySignIns`] (nothing stored, a change answers 503);
    /// set the real one with [`Services::with_proxy_sign_ins`].
    pub proxy_sign_ins: Arc<dyn ProxySignInService>,
    /// What the host reads of the company network; [`NoSignals`] until the host sets it with
    /// [`Services::with_company_signals`], so no pending request is marked `company_network`.
    pub company_signals: Arc<dyn CompanySignals>,
    /// The registry of Puddle's own listeners that the workspace proxy's guard consults. The API
    /// registers its address here when it binds, so a workspace can't reach it even with the
    /// loopback toggle on. [`Services::new`] starts with an empty registry of its own; give the
    /// one the proxy uses with [`Services::with_endpoints`].
    pub endpoints: PuddleEndpoints,
    /// What the workspace proxy refuses before it asks the rules, for the Rules page's check.
    /// [`Services::new`] starts with [`NoBlockCheck`] (nothing is blocked); set the proxy's with
    /// [`Services::with_block_check`].
    pub block_check: Arc<dyn BlockCheck>,
    /// The sign-in secrets browsers sign in against (`Store::take_account_secrets`). Without
    /// them, remote serving has no sign-in: the routes answer 503 and no browser is let in.
    pub account_secrets: Option<Arc<AccountSecrets>>,
    /// How the front's names are resolved, to block the addresses they point at.
    /// [`Services::new`] starts with the system's resolver; set another with
    /// [`Services::with_front_resolver`].
    pub front_resolver: Arc<dyn NameResolver>,
    /// The install's reach across every user, for the server's own jobs that list every user's
    /// workspaces (the admin screen, the system-managed plan, the restore preview). `None` until
    /// [`Services::with_all_users`]; those jobs then answer 503.
    pub all_users: Option<Arc<puddle_store::AllUsers>>,
}

impl Services {
    /// Services over these parts.
    #[must_use]
    pub fn new(
        store: Arc<Store>,
        settings: Arc<dyn SettingsRepo>,
        events: Arc<EventHub>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            store,
            settings,
            problems: Arc::new(Problems::new(events.clone())),
            events,
            clock,
            workspaces: Arc::new(NoWorkspaces),
            network_health: Arc::new(NoNetworkHealth),
            credentials: Arc::new(NoCredentials),
            secrets: Arc::new(NoSecretStore),
            repos: Arc::new(NoRepos),
            backup: Arc::new(NoBackup),
            restore: Arc::new(NoRestore),
            doctor: Arc::new(NoDoctor),
            credential_store: Arc::new(NoCredentialStore),
            dev_cert: Arc::new(NoDevCert),
            ports: Arc::new(NoPorts),
            uploads: Arc::new(NoUploads),
            learned: Arc::new(NoLearned),
            block_check: Arc::new(NoBlockCheck),
            terminals: Arc::new(NoTerminals),
            proxy_sign_ins: Arc::new(NoProxySignIns),
            company_signals: Arc::new(NoSignals),
            endpoints: PuddleEndpoints::new(),
            account_secrets: None,
            front_resolver: Arc::new(SystemResolver),
            all_users: None,
        }
    }

    /// These services with the install's reach across every user.
    #[must_use]
    pub fn with_all_users(mut self, all: Arc<puddle_store::AllUsers>) -> Self {
        self.all_users = Some(all);
        self
    }

    /// These services resolving the front's names with `resolver`.
    #[must_use]
    pub fn with_front_resolver(mut self, resolver: Arc<dyn NameResolver>) -> Self {
        self.front_resolver = resolver;
        self
    }

    /// These services with browser sign-in over `secrets`.
    #[must_use]
    pub fn with_account_secrets(mut self, secrets: AccountSecrets) -> Self {
        self.account_secrets = Some(Arc::new(secrets));
        self
    }

    /// These services listing the problems raised into `problems`.
    #[must_use]
    pub fn with_problems(mut self, problems: Arc<Problems>) -> Self {
        self.problems = problems;
        self
    }

    /// These services with this network-health report.
    #[must_use]
    pub fn with_network_health(mut self, network_health: Arc<dyn NetworkHealthService>) -> Self {
        self.network_health = network_health;
        self
    }

    /// These services with this credentials implementation.
    #[must_use]
    pub fn with_credentials(mut self, credentials: Arc<dyn CredentialService>) -> Self {
        self.credentials = credentials;
        self
    }

    /// These services keeping the values of environment secrets in `secrets`.
    #[must_use]
    pub fn with_secret_store(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = secrets;
        self
    }

    /// These services with this repository lists implementation.
    #[must_use]
    pub fn with_repos(mut self, repos: Arc<dyn RepoService>) -> Self {
        self.repos = repos;
        self
    }

    /// These services reporting the development certificate's state through `dev_cert`.
    #[must_use]
    pub fn with_dev_cert(mut self, dev_cert: Arc<dyn DevCertService>) -> Self {
        self.dev_cert = dev_cert;
        self
    }

    /// These services with this credential store check behind the first-run banner's Retry.
    #[must_use]
    pub fn with_credential_store(
        mut self,
        credential_store: Arc<dyn CredentialStoreService>,
    ) -> Self {
        self.credential_store = credential_store;
        self
    }

    /// These services with this backup maker.
    #[must_use]
    pub fn with_backup(mut self, backup: Arc<dyn BackupService>) -> Self {
        self.backup = backup;
        self
    }

    /// These services with this restore reader.
    #[must_use]
    pub fn with_restore(mut self, restore: Arc<dyn RestoreService>) -> Self {
        self.restore = restore;
        self
    }

    /// These services with this system check.
    #[must_use]
    pub fn with_doctor(mut self, doctor: Arc<dyn DoctorService>) -> Self {
        self.doctor = doctor;
        self
    }

    /// These services with this ports implementation.
    #[must_use]
    pub fn with_ports(mut self, ports: Arc<dyn PortsService>) -> Self {
        self.ports = ports;
        self
    }

    /// These services with this upload implementation.
    #[must_use]
    pub fn with_uploads(mut self, uploads: Arc<dyn UploadService>) -> Self {
        self.uploads = uploads;
        self
    }

    /// These services with this learned-hosts implementation.
    #[must_use]
    pub fn with_learned(mut self, learned: Arc<dyn LearnedService>) -> Self {
        self.learned = learned;
        self
    }

    /// These services asking `check` what the proxy refuses before the rules.
    #[must_use]
    pub fn with_block_check(mut self, check: Arc<dyn BlockCheck>) -> Self {
        self.block_check = check;
        self
    }

    /// These services with the terminals service.
    #[must_use]
    pub fn with_terminals(mut self, terminals: Arc<dyn TerminalService>) -> Self {
        self.terminals = terminals;
        self
    }

    /// These services with this proxy sign-in implementation.
    #[must_use]
    pub fn with_proxy_sign_ins(mut self, proxy_sign_ins: Arc<dyn ProxySignInService>) -> Self {
        self.proxy_sign_ins = proxy_sign_ins;
        self
    }

    /// These services reading the company network through `signals`, the same the workspace
    /// proxy's guard reads, so a pending request is marked `company_network` when the guard would
    /// refuse it for that reason.
    #[must_use]
    pub fn with_company_signals(mut self, signals: Arc<dyn CompanySignals>) -> Self {
        self.company_signals = signals;
        self
    }

    /// These services registering the API in `endpoints`, the registry the workspace proxy's guard
    /// uses.
    #[must_use]
    pub fn with_endpoints(mut self, endpoints: PuddleEndpoints) -> Self {
        self.endpoints = endpoints;
        self
    }

    /// These services with this workspaces implementation.
    #[must_use]
    pub fn with_workspaces(mut self, workspaces: Arc<dyn WorkspaceService>) -> Self {
        self.workspaces = workspaces;
        self
    }
}
