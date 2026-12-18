// SPDX-License-Identifier: AGPL-3.0-or-later
//! The API's wire types: every request and response body, as published in the `OpenAPI` spec
//! (ADR 0002 conventions, ADR 0004 additions).
//!
//! - `snake_case` fields; unit enums as `snake_case` strings; tagged enums use `type` (or
//!   `state` for consents), never untagged.
//! - Responses always carry every field; a missing value is `null`, never an absent key.
//! - Requests (`*Request`) refuse unknown fields; optional request fields may be left out.
//! - Timestamps are epoch milliseconds; row ids are integers; names are strings.
//! - No `#[serde(flatten)]`: storage documents (which keep unknown fields that way) are mapped
//!   to these types field by field.
//!
//! Domain types (`puddle-store`, `puddle-settings`) are mapped here rather than exposed, so a
//! storage change can't silently change the contract.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

mod admin;
mod app_icon;
mod audit;
mod audit_record;
mod auth;
mod consent;
mod crash_notice;
mod credentials;
mod default_image;
mod doctor;
mod environment;
mod first_run;
mod identities;
mod interception;
mod logins;
mod network_health;
mod orphans;
mod ports;
mod presence;
mod proxy_sign_in;
mod repos;
mod repositories;
mod repository_hosts;
mod request_rules;
mod restore;
mod rule_check;
mod rule_covers;
mod rule_sets;
mod rules;
mod settings_view;
mod shell_init;
mod ssh_agent;
mod start_folder;
mod tools;
mod ui_errors;
mod usage;
mod workspaces;

pub use admin::{
    AdminActionKind, AdminAuditLine, AdminAuditList, AdminStats, AdminUser, AdminUserList,
    AdminUserState, CreateUserRequest, InviteIssued,
};
pub use app_icon::{AppIconChoice, AppIcons, BuiltInIcon, CustomIcon};
pub use audit::{
    AuditEntry, AuditOutcome, AuditPage, AuditPending, AuditRequestRule, AuditRequestRuleScope,
    AuditRetentionRequest, AuditRule, AuditRuleScope, AuditRuleSet, AuditSize, AuditType,
    ConnectionDecision, ConnectionOrigin, ConnectionOutcome, ConnectionProtocol, GitOperation,
    PendingExpiryReason, RuleDeleteReason, RuleSwitchKind, WorkspaceOpKind, WorkspaceOpOutcome,
};
pub use audit_record::{AuditAbsorbedRule, AuditRecord};
pub use auth::{
    AuthStatus, ChangePasswordRequest, DeviceList, DeviceView, InviteRequest,
    PasswordSignInRequest, SessionGrant, SetupRequest, SignInMethodKind, SignInMethodRequest,
    SignInMethodView, SignInMethods, UserRole, UserView,
};
pub use consent::{Consent, ConsentDecision, ConsentKind, ConsentRequest, Consents};
pub use crash_notice::{CrashNotice, CrashNoticeKind, CrashNoticeState, DismissCrashNotice};
pub use credentials::source_problem;
pub use credentials::{
    CheckRequest, CheckResult, FoundAccount, FoundAccounts, FoundProblem, FoundVia, SignInRequest,
    SignInStarted, StoreTokenRequest, StoredToken,
};
pub use default_image::DefaultImage;
pub use doctor::{DoctorCheck, DoctorReport, DoctorStatus};
pub use environment::{
    EnvKind, EnvList, EnvScope, EnvSetRequest, EnvVariable, SecretPlace, SecretText, WorkspaceEnv,
};
pub use first_run::{
    CredentialStoreRetry, DevCertTrustResult, DevCertificate, FirstRun, FirstRunRequest,
    FirstRunStep,
};
pub use identities::{
    AttachIdentityRequest, CheckedBy, CredentialCoverage, CredentialSource, GitDefaultsView,
    GitRepoRequest, GitRepoToggles, GitRepoView, GitSwitchesRequest, IdentityAuthor,
    IdentityCredential, IdentityCredentialView, IdentityDeleted, IdentityList,
    IdentityOrderRequest, IdentityRequest, IdentitySigning, IdentityView, LastCheck,
    NewWorkspaceIdentity, NewWorkspaceIdentityBasis, PushBlock, SwitchSource, TokenLeft,
    WorkspaceGitView, WorkspaceIdentitiesRequest, WorkspaceSwitchesRequest,
};
pub use interception::{
    GlobalNeverDecrypt, InterceptionRequest, InterceptionSettingsRequest, InterceptionSettingsView,
    InterceptionView, LearnedHost, LearnedHosts, LearnedLimits, MakePermanentRequest,
    PermanentScope, WorkspaceMode,
};
pub use logins::{KeptLoginList, KeptLoginView};
pub use network_health::{
    CompanyNetworkReport, DeadProxy, NetworkHealth, PacState, ProxyDetected, ProxyMode,
    ProxyProblem, ProxyProblemKind, ProxyReport, PullProxyReport, RootKind, RootsReport,
    RouteDecision, RouteSource, SignInAttempt, SignInReport, SignInResult, SkippedRoot, SyncedRoot,
};
pub use orphans::{OrphanVolumeList, OrphanVolumeView, RestoreOrphanRequest};
pub use ports::{PortEntry, PortForwardRequest, WorkspacePorts};
pub use presence::{ClientKind, PresenceReport};
pub use proxy_sign_in::{
    ProxySignInAnswerRequest, ProxySignInAnswerView, ProxySignInList, ProxySignInQuestions,
    ProxySignInRequest, StoredSignIn,
};
pub use repos::{
    AccountProfile, AccountProfileRequest, RepoListState, RepoListing, RepoNote, RepoNoteCode,
    RepoProblem, RepoProblemCode, RepoRefreshRequest, RepoRole, RepoSource, RepoSources, RepoView,
    RepoVisibility,
};
pub use repositories::{AddRepositoryRequest, Checkout, CheckoutManage, Checkouts, RemoteNote};
pub use repository_hosts::{
    AllowedHost, RepositoryHost, RepositoryHostState, RepositoryHosts, RepositoryHostsRequest,
};
pub use request_rules::{NewRequestRuleRequest, RequestRule, RequestRuleList};
pub use restore::{
    RestoreApplied, RestoreApplyRequest, RestoreDisk, RestoreIdentityToken, RestoreMode,
    RestorePart, RestorePartName, RestorePreview, RestoreResult, RestoreResultView, RestoreSecret,
    RestoreWorkspace, SafetyCopy, SafetyCopyList,
};
pub use rule_check::{RuleBlock, RuleCheck, RuleCheckRequest, RuleDecider, RuleVerdict};
pub use rule_covers::{AbsorbOutcome, AbsorbRequest, CoverOutcome, CoveredRule, RuleCovers};
pub use rule_sets::{
    NewRuleSetRequest, RuleSetEntry, RuleSetEntryPage, RuleSetEntrySwitchRequest, RuleSetKind,
    RuleSetList, RuleSetOverride, RuleSetSwitchRequest, RuleSetSwitched, RuleSetUpdateRequest,
    RuleSetView, SystemManagedHost, SystemReason,
};
pub use rules::checked_precedence;
pub use rules::{
    Actor, DecisionOutcome, DecisionRequest, Effect, Inbox, InboxGroup, NewRuleRequest,
    PatternKind, PendingList, PendingRequest, PendingRequestGroup, PendingRequestList,
    PendingState, Rule, RuleEnabledRequest, RuleExpiryRequest, RuleList, RuleScope, ScopeChoice,
    UndoOutcome, UpdateRuleRequest,
};
pub use settings_view::{
    AccentColour, ClipboardRead, CloseBehaviour, DensityChoice, EditorSettings, EffectiveEditor,
    EffectiveLimits, EffectiveSettings, EffectiveToggles, GlobalSettingsRequest,
    GlobalSettingsView, GlobalTools, Limits, LocalToggles, LogLevelChoice, PaletteChoice,
    ResolvedAccent, ResolvedBool, ResolvedClipboardRead, ResolvedNumber, ResolvedOptionalNumber,
    ResolvedText, ResolvedTextList, ServerChoice, SettingSource, SettingsLayer, ThemeChoice,
    UiPrefs, VsCodeServer, WorkspaceSettingsRequest, WorkspaceSettingsView, WorkspaceSortChoice,
    WorkspaceTools,
};
pub use shell_init::{ShellInitRequest, ShellInitSaved, ShellInitView};
pub use ssh_agent::{
    SshAgentAnswerKind, SshAgentAnswerRequest, SshAgentAskList, SshAgentAskView,
    SshAgentHostRequest, SshAgentHostView, SshAgentView,
};
pub use start_folder::{StartFolderRequest, StartFolderSet};
pub use tools::{
    RegistryTool, ToolChangeRequest, ToolEntry, ToolRegistry, ToolVersions, ToolsFile, ToolsListing,
};
pub use ui_errors::{UiError, UiErrorKind, UiErrorList, UiErrorReport};
pub use usage::{UsageFigure, WorkspaceUsage};

pub use workspaces::{
    AttachMode, AttachRequest, AttachResponse, DeleteCheck, DeleteWorkspaceRequest, FindingList,
    GrowRootDiskRequest, NewRepositoryRequest, NewWorkspaceRequest, RenameWorkspaceRequest,
    RepoFindings, SessionUserRequest, Workspace, WorkspaceAction, WorkspaceList,
    WorkspaceLookupConflict, WorkspaceMatch, WorkspaceOperation, WorkspaceRepository,
};

// ---------------------------------------------------------------------------------------------
// Service

/// The API's identity, for a client to check it reached Puddle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Health {
    /// Puddle's version.
    pub version: String,
    /// The commit this build was made from (9 characters), or `dev` for a build that was not stamped.
    pub commit: String,
    /// The API contract's version (`API_VERSION` in `puddle-api`).
    pub api_version: String,
    /// The build of the app this server serves, read from the build's own `_app/version.json`: a
    /// page that carries another build is stale and reloads. `null` when the server serves no
    /// app (a development server behind the Vite proxy).
    #[schema(required = true)]
    pub ui_build_id: Option<String>,
}

/// The background problems that stand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProblemList {
    /// Ordered by key.
    pub problems: Vec<puddle_types::Problem>,
}

#[cfg(test)]
mod tests;
