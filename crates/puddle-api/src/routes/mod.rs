// SPDX-License-Identifier: AGPL-3.0-or-later
//! The routes. Each handler carries its `#[utoipa::path]`, and [`api_router`] registers routes
//! and spec together (`utoipa-axum`), so the published spec can't drift from what is served.

use std::sync::Arc;

use puddle_netpolicy::CompanySignals;
use puddle_secrets::SecretStore;
use puddle_store::{
    Actor, Clock, NewWorkspaceOp, Store, UserId, WorkspaceOpKind, WorkspaceOpOutcome,
};
use tokio::sync::watch;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::admin::AdminService;
use crate::authz::Authorizer;
use crate::events::EventHub;
use crate::settings::SettingsRepo;
use crate::signin::SignIn;
use puddle_services::backup::BackupService;
use puddle_services::block_check::BlockCheck;
use puddle_services::credential_store::CredentialStoreService;
use puddle_services::credentials::CredentialService;
use puddle_services::dev_cert::DevCertService;
use puddle_services::doctor::DoctorService;
use puddle_services::learned::LearnedService;
use puddle_services::network_health::NetworkHealthService;
use puddle_services::ports::PortsService;
use puddle_services::proxy_sign_in::ProxySignInService;
use puddle_services::repos::RepoService;
use puddle_services::restore::RestoreService;
use puddle_services::terminals::{Registry, TerminalService};
use puddle_services::uploads::UploadService;
use puddle_services::workspaces::WorkspaceService;

mod admin;
mod app_icon;
mod audit;
pub(crate) mod auth;
mod backup;
mod credential_store;
mod credentials;
mod doctor;
mod environment;
mod events;
mod first_run;
mod identities;
mod interception;
mod logins;
mod logs;
mod meta;
mod network_health;
mod orphan_volumes;
pub(crate) use orphan_volumes::RestoresInFlight;
mod crash_notice;
mod pending;
mod ports;
mod presence;
mod problems;
mod proxy_sign_in;
mod repos;
mod repositories;
mod repository_hosts;
mod request_rules;
mod restore;
mod rule_sets;
mod rules;
pub(crate) mod settings;
mod settings_audit;
mod shell_init;
mod ssh_agent;
mod start_folder;
mod terminals;
mod tools;
mod ui_errors;
pub(crate) mod uploads;
mod workspaces;

/// Writes a `workspace_op` record of `user` for a change a request made (all of them reach Puddle
/// through the API, so the actor is `api`). The change has happened, so a record that cannot be written
/// is logged and dropped rather than turned into an error the user would read as "not done".
pub(crate) fn record_op(
    store: &Store,
    user: UserId,
    op: WorkspaceOpKind,
    workspace: Option<&puddle_types::WorkspaceId>,
    detail: Option<String>,
) {
    let new = NewWorkspaceOp {
        op,
        workspace: workspace.cloned(),
        user: Some(user),
        outcome: WorkspaceOpOutcome::Succeeded,
        actor: Actor::Api,
        detail,
    };
    store.note_workspace_op(&new);
}

/// Every user's workspaces, for a server job. Without the install's reach across every user
/// (`all`) the answer is "unavailable", never a partial list.
pub(crate) async fn every_user_workspaces(
    workspaces: &dyn WorkspaceService,
    all: Option<&puddle_store::AllUsers>,
) -> Result<
    Vec<puddle_services::workspaces::WorkspaceRecord>,
    puddle_services::workspaces::WorkspaceError,
> {
    let all = all.ok_or_else(|| {
        puddle_services::workspaces::WorkspaceError::Unavailable(
            "the server has no reach across every user".into(),
        )
    })?;
    workspaces.list_every_user(all).await
}

/// What the handlers share.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) store: Arc<Store>,
    /// Who may do what; every route asks it before its handler runs.
    pub(crate) authorizer: Arc<dyn Authorizer>,
    pub(crate) settings: Arc<dyn SettingsRepo>,
    pub(crate) events: Arc<EventHub>,
    /// How many event streams each user holds open.
    pub(crate) streams: Arc<crate::events::StreamBudget>,
    /// What each user's clients last reported, for picking who a new request is told to.
    pub(crate) presence: Arc<crate::presence::Presence>,
    pub(crate) problems: Arc<puddle_types::Problems>,
    /// The errors the app's pages reported, and each user's rate.
    pub(crate) ui_errors: Arc<crate::ui_errors::UiErrors>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) workspaces: Arc<dyn WorkspaceService>,
    /// The restores of unclaimed disks running now.
    pub(crate) restores: RestoresInFlight,
    /// The install's reach across every user, for the jobs that list every user's workspaces.
    pub(crate) all_users: Option<Arc<puddle_store::AllUsers>>,
    pub(crate) network_health: Arc<dyn NetworkHealthService>,
    pub(crate) credentials: Arc<dyn CredentialService>,
    /// Where the values of environment secrets are kept.
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) repos: Arc<dyn RepoService>,
    pub(crate) doctor: Arc<dyn DoctorService>,
    /// Makes the backup Settings downloads.
    pub(crate) backup: Arc<dyn BackupService>,
    /// Reads and checks the backup file a restore starts from.
    pub(crate) restore: Arc<dyn RestoreService>,
    /// Where the development certificate stands (the first-run flow's certificates step).
    pub(crate) dev_cert: Arc<dyn DevCertService>,
    /// The credential store check the first-run banner retries.
    pub(crate) credential_store: Arc<dyn CredentialStoreService>,
    pub(crate) ports: Arc<dyn PortsService>,
    /// Puts a file into a running workspace.
    pub(crate) uploads: Arc<dyn UploadService>,
    pub(crate) learned: Arc<dyn LearnedService>,
    /// What the workspace proxy refuses before the rules, for the rule check.
    pub(crate) block_check: Arc<dyn BlockCheck>,
    pub(crate) terminal_service: Arc<dyn TerminalService>,
    /// The tickets handed out and the terminals open.
    pub(crate) terminals: Arc<Registry>,
    pub(crate) proxy_sign_ins: Arc<dyn ProxySignInService>,
    /// What the host reads of the company network, for the `blocked_by` of a pending request.
    pub(crate) company_signals: Arc<dyn CompanySignals>,
    /// Browser sign-in; `None` when the host gave the API no accounts to sign in to.
    pub(crate) sign_in: Option<Arc<SignIn>>,
    /// The owner's admin screen; `None` unless several users are on and sign-in is.
    pub(crate) admin: Option<Arc<AdminService>>,
    /// The build of the app this server serves (`GET /api/health`), `None` when it serves none.
    pub(crate) ui_build_id: Option<String>,
    /// The data folder, for the crash files; `None` when the host gave the API none.
    pub(crate) data_folder: Option<std::path::PathBuf>,
    /// Becomes `true` when the server shuts down; ends SSE streams.
    pub(crate) shutdown: watch::Receiver<bool>,
    /// The terminal sockets that took a connection over. Axum would run them on a detached task
    /// that outlives the server, so they run here and `RunningApi::shutdown` waits for them.
    pub(crate) sockets: Sockets,
}

/// Tasks that outlive their connection (an upgraded socket) and still hold what the API holds.
#[derive(Clone, Default)]
pub(crate) struct Sockets(Arc<std::sync::Mutex<tokio::task::JoinSet<()>>>);

impl Sockets {
    /// Runs `work` until it ends or the set is drained or dropped.
    pub(crate) fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut set = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Reap the ended ones so the set does not grow with every terminal ever opened.
        while set.try_join_next().is_some() {}
        set.spawn(work);
    }

    /// Waits until every task spawned so far has ended.
    pub(crate) async fn drain(&self) {
        let mut set = std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        while set.join_next().await.is_some() {}
    }

    /// Ends every task now.
    pub(crate) fn abort_all(&self) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .abort_all();
    }
}

/// Every documented route.
pub(crate) fn api_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(meta::health))
        .routes(routes!(problems::list_problems))
        .routes(routes!(events::events))
        .merge(client_router())
        .routes(routes!(network_health::network_health))
        .merge(proxy_sign_in_router())
        .routes(routes!(pending::list_pending))
        .routes(routes!(pending::inbox))
        .routes(routes!(pending::get_pending))
        .routes(routes!(pending::pending_requests))
        .routes(routes!(pending::approve))
        .routes(routes!(pending::deny))
        .merge(rules_router())
        .merge(auth_router())
        .merge(admin_router())
        .routes(routes!(audit::audit))
        .routes(routes!(audit::get_retention, audit::put_retention))
        .routes(routes!(settings::get_global, settings::put_global))
        .routes(routes!(
            settings::get_workspace_settings,
            settings::put_workspace_settings
        ))
        .routes(routes!(
            app_icon::list_app_icons,
            app_icon::delete_custom_icon
        ))
        .merge(app_icon_upload_router())
        .routes(routes!(settings::get_consents))
        .routes(routes!(settings::put_consent))
        .routes(routes!(first_run::get_first_run, first_run::put_first_run))
        .routes(routes!(
            workspaces::list_workspaces,
            workspaces::create_workspace
        ))
        .routes(routes!(workspaces::lookup_workspace))
        .routes(routes!(workspaces::default_image))
        .merge(workspaces::image_download_routes())
        .routes(routes!(
            workspaces::get_workspace,
            workspaces::rename_workspace
        ))
        .routes(routes!(start_folder::put_start_folder))
        .routes(routes!(workspaces::put_session_user))
        .routes(routes!(workspaces::start_workspace))
        .routes(routes!(workspaces::stop_workspace))
        .routes(routes!(workspaces::reclaim_workspace))
        .routes(routes!(workspaces::workspace_usage))
        .routes(routes!(workspaces::reset_root_disk))
        .routes(routes!(workspaces::grow_root_disk))
        .routes(routes!(workspaces::attach_workspace))
        .routes(routes!(repository_hosts::repository_hosts))
        .routes(routes!(repositories::list_checkouts))
        .routes(routes!(repositories::add_repository))
        .routes(routes!(repositories::clone_again))
        .routes(routes!(repositories::remove_repository))
        .merge(tools_router())
        .routes(routes!(
            identities::list_identities,
            identities::create_identity
        ))
        .routes(routes!(identities::reorder_identities))
        .routes(routes!(
            identities::get_git_defaults,
            identities::set_git_defaults
        ))
        .routes(routes!(
            identities::get_identity,
            identities::update_identity,
            identities::delete_identity
        ))
        .routes(routes!(identities::set_default_identity))
        .routes(routes!(credentials::found_accounts))
        .routes(routes!(credentials::check_credential))
        .routes(routes!(credentials::store_token))
        .routes(routes!(credentials::forget_token))
        .routes(routes!(credentials::sign_in))
        .merge(environment_router())
        .routes(routes!(ports::list_ports))
        .routes(routes!(ports::forward_port, ports::release_port))
        .merge(terminals_router())
        .routes(routes!(repos::credential_profile))
        .routes(routes!(repos::list_repos))
        .routes(routes!(repos::refresh_repos))
        .routes(routes!(identities::get_workspace_git))
        .routes(routes!(
            identities::set_workspace_identities,
            identities::attach_identity
        ))
        .routes(routes!(identities::detach_identity))
        .routes(routes!(identities::set_git_switches))
        .routes(routes!(identities::add_git_repo))
        .routes(routes!(
            identities::set_git_repo,
            identities::remove_git_repo
        ))
}

/// What the app's pages report of themselves: their presence and the errors they hit.
#[inline(never)]
/// The company proxy's stored sign-ins and the answers to signing in to an announced one.
fn proxy_sign_in_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(
            proxy_sign_in::list_proxy_sign_ins,
            proxy_sign_in::put_proxy_sign_in
        ))
        .routes(routes!(proxy_sign_in::delete_proxy_sign_in))
        .routes(routes!(proxy_sign_in::list_proxy_sign_in_questions))
        .routes(routes!(
            proxy_sign_in::answer_proxy_sign_in,
            proxy_sign_in::forget_proxy_sign_in
        ))
}

fn client_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(presence::report))
        .routes(routes!(crash_notice::get_crash_notice))
        .routes(routes!(crash_notice::dismiss_crash_notice))
        .routes(routes!(
            ui_errors::list_ui_errors,
            ui_errors::report_ui_error
        ))
}

/// Browser sign-in, devices and the sign-in methods, in a router of their own like the rules.
#[inline(never)]
fn auth_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(auth::status))
        .routes(routes!(auth::setup))
        .routes(routes!(auth::password_sign_in))
        .routes(routes!(auth::invite))
        .routes(routes!(auth::refresh))
        .routes(routes!(auth::sign_out))
        .routes(routes!(auth::change_password))
        .routes(routes!(auth::list_devices))
        .routes(routes!(auth::revoke_device))
        .routes(routes!(auth::get_methods, auth::put_methods))
}

/// The owner's admin screen, in a router of its own like the rules.
#[inline(never)]
fn admin_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(admin::list_users, admin::create_user))
        .routes(routes!(admin::admin_stats))
        .routes(routes!(admin::reissue_invite))
        .routes(routes!(admin::delete_user))
        .routes(routes!(admin::admin_audit))
}

/// A workspace's managed tools, in a router of their own like the rules.
#[inline(never)]
fn tools_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(tools::list_tools))
        .routes(routes!(tools::tool_registry))
        .routes(routes!(tools::install_tools))
        .routes(routes!(tools::tool_versions))
        .routes(routes!(tools::put_tool, tools::delete_tool))
}

/// The terminals, in a router of their own like the rules.
#[inline(never)]
fn terminals_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(terminals::create_terminal))
        .routes(routes!(terminals::terminal_socket))
}

/// The rules: allow and deny rules, rules on method and path, and rule sets. A router of their own
/// so the stack frame that builds the whole API stays small (the host starts on a 1 MiB stack).
#[inline(never)]
fn rules_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(rules::list_rules, rules::create_rule))
        .routes(routes!(rules::check_rule))
        .routes(routes!(rules::update_rule, rules::delete_rule))
        .routes(routes!(rules::undo_decision))
        .routes(routes!(rules::rule_covers))
        .routes(routes!(rules::absorb_rules))
        .routes(routes!(rules::set_rule_expiry))
        .routes(routes!(rules::set_rule_enabled))
        .routes(routes!(
            request_rules::list_request_rules,
            request_rules::create_request_rule
        ))
        .routes(routes!(request_rules::delete_request_rule))
        .routes(routes!(request_rules::set_request_rule_enabled))
        .routes(routes!(
            rule_sets::list_rule_sets,
            rule_sets::create_rule_set
        ))
        .routes(routes!(
            rule_sets::update_rule_set,
            rule_sets::delete_rule_set
        ))
        .routes(routes!(rule_sets::switch_rule_set))
        .routes(routes!(rule_sets::switch_builtin_entry))
        .routes(routes!(rule_sets::list_builtin_entries))
}

/// The upload of the user's own app icon: the one route whose body may be a few megabytes.
fn app_icon_upload_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(app_icon::put_custom_icon))
        .layer(axum::extract::DefaultBodyLimit::max(
            puddle_appicon::MAX_UPLOAD_BYTES,
        ))
}

/// The upload of a backup file to restore: a body of up to the unpacked limit, which the rest of
/// the API never takes. It has no total time limit (only an idle one, in the route), so a large
/// file over a slow link is not cut off at the slow routes' 150 s.
pub(crate) fn upload_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(restore::preview_restore))
        .layer(axum::extract::DefaultBodyLimit::max(
            restore::MAX_UPLOAD_BYTES,
        ))
}

/// The upload of a file into a workspace: a body of up to the largest file, which the rest of the
/// API never takes. It has no total time limit (only an idle one, in the route), so a large file is
/// not cut off at the routes' 30 s.
pub(crate) fn file_upload_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(uploads::upload_file))
        .layer(axum::extract::DefaultBodyLimit::disable())
}

/// What a workspace keeps beside its Git settings: its environment, its shell init and the logins
/// kept for it.
fn environment_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(environment::list_global_env))
        .routes(routes!(
            environment::put_global_env,
            environment::delete_global_env
        ))
        .routes(routes!(environment::list_workspace_env))
        .routes(routes!(
            environment::put_workspace_env,
            environment::delete_workspace_env
        ))
        .routes(routes!(
            shell_init::get_shell_init,
            shell_init::put_shell_init,
            shell_init::delete_shell_init
        ))
        .routes(routes!(
            interception::get_interception,
            interception::put_interception
        ))
        .routes(routes!(
            interception::get_interception_settings,
            interception::put_interception_settings
        ))
        .routes(routes!(
            interception::get_global_never_decrypt,
            interception::put_global_never_decrypt
        ))
        .routes(routes!(
            interception::list_learned,
            interception::clear_learned
        ))
        .routes(routes!(interception::forget_learned))
        .routes(routes!(interception::make_permanent))
        .routes(routes!(
            interception::get_learned_limits,
            interception::put_learned_limits
        ))
        .routes(routes!(ssh_agent::list_asks))
        .routes(routes!(ssh_agent::answer_ask))
        .routes(routes!(ssh_agent::get_ssh_agent))
        .routes(routes!(
            ssh_agent::put_ssh_agent_host,
            ssh_agent::delete_ssh_agent_host
        ))
        .routes(routes!(logins::list_logins))
        .routes(routes!(logins::forget_login))
        .routes(routes!(orphan_volumes::list_orphan_volumes))
        .routes(routes!(orphan_volumes::restore_orphan_volume))
        .routes(routes!(restore::apply_restore))
        .routes(routes!(
            restore::get_restore_result,
            restore::dismiss_restore_result
        ))
        .routes(routes!(restore::list_safety_copies))
        .routes(routes!(restore::delete_safety_copy))
}

/// The routes that may take far longer than the rest (the system check boots a test machine, the
/// delete check and the delete boot a maintenance sandbox, the certificate's trust waits for the
/// user, a backup copies a large database), so they get their own, longer time limit.
pub(crate) fn slow_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(doctor::doctor))
        .routes(routes!(workspaces::delete_check))
        .routes(routes!(workspaces::delete_workspace))
        .routes(routes!(backup::create_backup))
        .routes(routes!(logs::create_log_bundle))
        .routes(routes!(first_run::trust_dev_certificate))
        .routes(routes!(credential_store::retry_credential_store))
}

#[cfg(test)]
mod sockets_tests;
