// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git identities and a workspace's Git settings on the wire. A
//! credential names a source; no request or response carries a secret value.

use std::collections::BTreeSet;

use puddle_secrets::{
    AccountName, HostName, OrgName, SourceSpec, StoredId, TenantId, TokenScope, UrlPath,
};
use puddle_store as store;
use puddle_types::WorkspaceId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ApiError;

fn bad(what: &str) -> ApiError {
    ApiError::invalid(format!("not a valid {what}"))
}

/// Where the host reads a credential's value. A closed list; there is no command-line source, and
/// a field the list does not know (a `command`, say) is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialSource {
    /// The token of a named, signed-in GitHub CLI account.
    Gh {
        /// The GitHub host.
        host: String,
        /// The account.
        account: String,
    },
    /// Git Credential Manager (or the configured credential helper) asked for one URL.
    GitCredential {
        /// The host.
        host: String,
        /// The URL path that selects the credential (`org`, `org/project`).
        path: String,
        /// A GitHub account name, when the host has several.
        #[serde(default)]
        #[schema(required = true)]
        username: Option<String>,
    },
    /// A token the user pasted, kept in the OS credential store under Puddle's own name.
    Stored {
        /// The entry's id.
        id: String,
        /// The host the token is for.
        host: String,
        /// The organisation, for tokens that belong to one (Azure DevOps).
        #[serde(default)]
        #[schema(required = true)]
        org: Option<String>,
    },
    /// The Microsoft Entra token of the account signed in to the Azure CLI (`az`), for Azure
    /// DevOps. The user signs in to `az` in a terminal; Puddle only reads a token.
    AzCli {
        /// The tenant to ask `az` for: a directory id or a domain such as `contoso.onmicrosoft.com`.
        tenant: String,
        /// The Azure DevOps organisation the token is meant for.
        #[serde(default)]
        #[schema(required = true)]
        org: Option<String>,
    },
}

impl CredentialSource {
    /// Builds the wire form from the store.
    pub fn from_store(spec: &SourceSpec) -> Self {
        match spec {
            SourceSpec::Gh { host, account } => Self::Gh {
                host: host.to_string(),
                account: account.to_string(),
            },
            SourceSpec::GitCredential {
                host,
                path,
                username,
            } => Self::GitCredential {
                host: host.to_string(),
                path: path.to_string(),
                username: username.as_ref().map(ToString::to_string),
            },
            SourceSpec::Stored { id, scope } => Self::Stored {
                id: id.to_string(),
                host: scope.host.to_string(),
                org: scope.org.as_ref().map(ToString::to_string),
            },
            SourceSpec::AzCli { tenant, org } => Self::AzCli {
                tenant: tenant.to_string(),
                org: org.as_ref().map(ToString::to_string),
            },
        }
    }

    /// The source as `puddle-secrets` has it, or why it is refused. For tools that seed a store
    /// from a description (the UI fixture).
    ///
    /// # Errors
    /// The refusal in words: a host, account, path, id or organisation that is not valid.
    pub fn into_spec(self) -> Result<SourceSpec, crate::ApiErrorBody> {
        self.into_store().map_err(ApiError::into_body)
    }

    /// Checks the request and converts it to its store.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_store(self) -> Result<SourceSpec, ApiError> {
        let host = |h: &str| HostName::new(h).map_err(|_| bad("host"));
        let account = |a: &str| AccountName::new(a).map_err(|_| bad("account name"));
        Ok(match self {
            Self::Gh {
                host: h,
                account: a,
            } => SourceSpec::Gh {
                host: host(&h)?,
                account: account(&a)?,
            },
            Self::GitCredential {
                host: h,
                path,
                username,
            } => SourceSpec::GitCredential {
                host: host(&h)?,
                path: UrlPath::new(path).map_err(|_| bad("URL path"))?,
                username: username.as_deref().map(account).transpose()?,
            },
            Self::Stored { id, host: h, org } => SourceSpec::Stored {
                id: StoredId::new(id).map_err(|_| bad("stored credential id"))?,
                scope: TokenScope {
                    host: host(&h)?,
                    org: org
                        .map(OrgName::new)
                        .transpose()
                        .map_err(|_| bad("organisation"))?,
                },
            },
            Self::AzCli { tenant, org } => SourceSpec::AzCli {
                tenant: TenantId::new(tenant).map_err(|_| bad("Azure tenant"))?,
                org: org
                    .map(OrgName::new)
                    .transpose()
                    .map_err(|_| bad("organisation"))?,
            },
        })
    }
}

/// What a credential covers on its host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialCoverage {
    /// Named owners and organisations (case does not matter; stored lower-case).
    pub owners: Vec<String>,
    /// Every other owner on the host. At least one of the two must be set.
    pub rest_of_host: bool,
}

/// One credential of an identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentityCredential {
    /// The Git host (`github.com`, `dev.azure.com`).
    pub host: String,
    /// Where its value comes from.
    pub source: CredentialSource,
    /// What it covers.
    pub covers: CredentialCoverage,
}

/// What the last read of a credential came to, wherever the read came from. Never the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LastCheck {
    /// True when the source gave a value.
    pub readable: bool,
    /// Why not, in words; `null` when it is readable.
    #[schema(required = true)]
    pub problem: Option<String>,
    /// True when the way out is for the user to sign in.
    pub needs_sign_in: bool,
    /// The exact step the user takes to fix it, when there is one; `null` otherwise.
    #[schema(required = true)]
    pub fix_step: Option<String>,
    /// Epoch ms the read finished.
    pub checked_at: u64,
    /// What asked for it.
    pub by: CheckedBy,
}

/// What asked for a read of a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckedBy {
    /// A workspace's request needed the credential.
    Injection,
    /// Puddle listed the Git host's repositories.
    RepositoryList,
    /// You pressed Test.
    Test,
}

impl LastCheck {
    /// Builds the wire form from the read.
    pub fn from_read(source: &SourceSpec, read: &puddle_secrets::LastRead) -> Self {
        let result = read
            .problem
            .as_ref()
            .map_or_else(super::CheckResult::readable, |err| {
                super::CheckResult::from_error(source, err)
            });
        Self {
            readable: result.readable,
            problem: result.problem,
            needs_sign_in: result.needs_sign_in,
            fix_step: result.fix_step,
            checked_at: read
                .at
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            by: match read.by {
                puddle_secrets::ReadUse::Injection => CheckedBy::Injection,
                puddle_secrets::ReadUse::RepositoryList => CheckedBy::RepositoryList,
                // `ReadUse` grows with each new kind of reader; an unnamed one is the user's.
                _ => CheckedBy::Test,
            },
        }
    }
}

/// A credential of an identity as the host shows it: the reference and what the last read of it
/// came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityCredentialView {
    /// The Git host (`github.com`, `dev.azure.com`).
    pub host: String,
    /// Where its value comes from.
    pub source: CredentialSource,
    /// What it covers.
    pub covers: CredentialCoverage,
    /// The last read of its source since Puddle started; `null` before any.
    #[schema(required = true)]
    pub last_check: Option<LastCheck>,
}

impl IdentityCredentialView {
    fn from_store(
        binding: &store::CredentialBinding,
        credentials: &dyn crate::CredentialService,
    ) -> Self {
        let plain = IdentityCredential::from_store(binding);
        Self {
            host: plain.host,
            source: plain.source,
            covers: plain.covers,
            last_check: credentials
                .last_read(&binding.source)
                .as_ref()
                .map(|read| LastCheck::from_read(&binding.source, read)),
        }
    }
}

impl IdentityCredential {
    fn from_store(binding: &store::CredentialBinding) -> Self {
        Self {
            host: binding.host.to_string(),
            source: CredentialSource::from_store(&binding.source),
            covers: CredentialCoverage {
                owners: binding
                    .covers
                    .owners
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                rest_of_host: binding.covers.rest_of_host,
            },
        }
    }

    fn into_store(self) -> Result<store::CredentialBinding, ApiError> {
        let host = HostName::new(self.host).map_err(|_| bad("host"))?;
        let owners = self
            .covers
            .owners
            .iter()
            .map(|o| store::Owner::new(o))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let covers = store::Coverage::new(owners, self.covers.rest_of_host)?;
        Ok(store::CredentialBinding::new(
            &host,
            self.source.into_store()?,
            covers,
        )?)
    }
}

/// The name and email git writes into a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentityAuthor {
    /// `user.name`.
    pub name: String,
    /// `user.email`.
    pub email: String,
}

/// How an identity signs commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdentitySigning {
    /// Not signed (the only choice for now).
    None,
}

/// An identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityView {
    /// Its number.
    pub id: i64,
    /// The name you see.
    pub label: String,
    /// The commit author.
    pub author: IdentityAuthor,
    /// Its credentials, as references, with the last read of each.
    pub credentials: Vec<IdentityCredentialView>,
    /// How it signs.
    pub signing: IdentitySigning,
    /// Whether it is the default: what a new workspace gets when no identity covers its URL.
    pub is_default: bool,
    /// The workspaces it is on.
    pub workspaces: Vec<WorkspaceId>,
    /// Epoch ms it was made.
    pub created_at: u64,
    /// Epoch ms it last changed.
    pub changed_at: u64,
}

impl IdentityView {
    /// Builds the wire form from the store.
    pub fn from_store(
        identity: store::Identity,
        workspaces: Vec<WorkspaceId>,
        credentials: &dyn crate::CredentialService,
    ) -> Self {
        Self {
            id: identity.id.0,
            label: identity.label,
            author: IdentityAuthor {
                name: identity.author.name().to_owned(),
                email: identity.author.email().to_owned(),
            },
            credentials: identity
                .credentials
                .iter()
                .map(|binding| IdentityCredentialView::from_store(binding, credentials))
                .collect(),
            signing: IdentitySigning::None,
            is_default: identity.is_default,
            workspaces,
            created_at: identity.created_at,
            changed_at: identity.changed_at,
        }
    }
}

/// Every identity, in your order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityList {
    /// The identities.
    pub identities: Vec<IdentityView>,
}

/// Makes or replaces an identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentityRequest {
    /// The name you see; unique whatever the case.
    pub label: String,
    /// The commit author.
    pub author: IdentityAuthor,
    /// Its credentials. No two of one identity may cover the same place.
    pub credentials: Vec<IdentityCredential>,
}

impl IdentityRequest {
    /// The store's draft of this request, or why it is refused. For tools that seed a store from
    /// a description (the UI fixture).
    ///
    /// # Errors
    /// The refusal in words.
    pub fn into_store_draft(self) -> Result<store::IdentityDraft, crate::ApiErrorBody> {
        self.into_draft().map_err(ApiError::into_body)
    }

    /// Checks the request and converts it to its draft.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn into_draft(self) -> Result<store::IdentityDraft, ApiError> {
        Ok(store::IdentityDraft {
            label: self.label,
            author: store::Author::new(&self.author.name, &self.author.email)?,
            credentials: self
                .credentials
                .into_iter()
                .map(IdentityCredential::into_store)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// The order of the identities: every id once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IdentityOrderRequest {
    /// The ids, first to last.
    pub ids: Vec<i64>,
}

/// What deleting an identity changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityDeleted {
    /// The workspaces it was taken off.
    pub detached_from: Vec<WorkspaceId>,
    /// The pasted tokens it read that no other identity reads and that the credential store would
    /// not give up (it is locked or unreachable). They stay there until the sweep at the next
    /// start; empty when every token went.
    pub tokens_left: Vec<TokenLeft>,
}

/// A pasted token that is still in the credential store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TokenLeft {
    /// The entry's id.
    pub id: String,
    /// The host the token is for.
    pub host: String,
    /// The organisation, for tokens that belong to one (Azure DevOps).
    #[schema(required = true)]
    pub org: Option<String>,
}

impl TokenLeft {
    /// Builds the wire form from its source values.
    pub fn new(id: &StoredId, scope: &TokenScope) -> Self {
        Self {
            id: id.to_string(),
            host: scope.host.to_string(),
            org: scope.org.as_ref().map(ToString::to_string),
        }
    }
}

/// Why a push to a repository cannot succeed, as its listing said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PushBlock {
    /// Archived on its Git host, so read-only.
    Archived,
    /// The listing account can only read it.
    Read,
}

impl From<PushBlock> for store::PushBlock {
    fn from(block: PushBlock) -> Self {
        match block {
            PushBlock::Archived => Self::Archived,
            PushBlock::Read => Self::Read,
        }
    }
}

impl From<store::PushBlock> for PushBlock {
    fn from(block: store::PushBlock) -> Self {
        match block {
            store::PushBlock::Archived => Self::Archived,
            _ => Self::Read,
        }
    }
}

/// One row of a workspace's repository table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GitRepoView {
    /// The row's number.
    pub id: i64,
    /// The host, lower-case.
    pub host: String,
    /// The user or organisation, lower-case.
    pub owner: String,
    /// `repo`, or `project/repo` on Azure DevOps; lower-case, no `.git`.
    pub repo: String,
    /// A fetch from it may go out.
    pub pull: bool,
    /// A push to it may go out.
    pub push: bool,
    /// Why a push to it cannot succeed, from the listing it was added from; `null` when none
    /// was known.
    #[schema(required = true)]
    pub push_block: Option<PushBlock>,
    /// Epoch ms it was added.
    pub created_at: u64,
}

impl GitRepoView {
    /// Builds the wire form from the store.
    #[must_use]
    pub fn from_store(entry: &store::RepoEntry) -> Self {
        Self {
            id: entry.id,
            host: entry.repo.host().to_string(),
            owner: entry.repo.owner().to_string(),
            repo: entry.repo.repo().to_owned(),
            pull: entry.pull,
            push: entry.push,
            push_block: entry.push_block.map(PushBlock::from),
            created_at: entry.created_at,
        }
    }
}

/// A workspace's Git settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceGitView {
    /// The workspace.
    pub workspace: WorkspaceId,
    /// Its identities in order (the order breaks author ties; coverage picks the credential).
    pub identities: Vec<IdentityView>,
    /// The repository table.
    pub repos: Vec<GitRepoView>,
    /// Refuse a push to a repository not listed with Push on (default on).
    pub only_push_listed: bool,
    /// Refuse a fetch from a repository not listed with Pull on (default off).
    pub only_pull_listed: bool,
    /// Whose value `only_push_listed` is.
    pub push_from: SwitchSource,
    /// Whose value `only_pull_listed` is.
    pub pull_from: SwitchSource,
}

/// Whose value a workspace's switch holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SwitchSource {
    /// The workspace set it.
    Own,
    /// The workspace never set one, or sent it back: the default for new workspaces holds.
    Default,
}

impl From<store::SwitchSource> for SwitchSource {
    fn from(source: store::SwitchSource) -> Self {
        match source {
            store::SwitchSource::Own => Self::Own,
            store::SwitchSource::Default => Self::Default,
        }
    }
}

/// The identities a workspace has, replacing its list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceIdentitiesRequest {
    /// The ids in order.
    pub ids: Vec<i64>,
}

/// Adds one identity to a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachIdentityRequest {
    /// The identity.
    pub identity: i64,
    /// Where in the order; omitted means last.
    #[serde(default)]
    #[schema(required = false)]
    pub position: Option<u32>,
}

/// Sets either switch; a switch left out stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GitSwitchesRequest {
    /// "Only push to allowed repositories".
    #[serde(default)]
    #[schema(required = false)]
    pub only_push_listed: Option<bool>,
    /// "Only pull from allowed repositories".
    #[serde(default)]
    #[schema(required = false)]
    pub only_pull_listed: Option<bool>,
}

/// Changes a workspace's two switches; a switch left out stays as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSwitchesRequest {
    /// "Only push to allowed repositories": the workspace's own value.
    #[serde(default)]
    #[schema(required = false)]
    pub only_push_listed: Option<bool>,
    /// "Only pull from allowed repositories": the workspace's own value.
    #[serde(default)]
    #[schema(required = false)]
    pub only_pull_listed: Option<bool>,
    /// Drop the workspace's own push value, so it follows the default again. Not with
    /// `only_push_listed`.
    #[serde(default)]
    #[schema(required = false)]
    pub use_default_push: bool,
    /// Drop the workspace's own pull value, so it follows the default again. Not with
    /// `only_pull_listed`.
    #[serde(default)]
    #[schema(required = false)]
    pub use_default_pull: bool,
}

impl WorkspaceSwitchesRequest {
    /// What each switch should become; 422 when a switch is both set and dropped.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn changes(&self) -> Result<(store::SwitchChange, store::SwitchChange), ApiError> {
        let one = |name: &str, set: Option<bool>, drop: bool| match (set, drop) {
            (Some(_), true) => Err(ApiError::invalid(format!(
                "the {name} switch is both set and sent back to the default"
            ))),
            (Some(on), false) => Ok(store::SwitchChange::Set(on)),
            (None, true) => Ok(store::SwitchChange::FollowDefault),
            (None, false) => Ok(store::SwitchChange::Keep),
        };
        Ok((
            one("push", self.only_push_listed, self.use_default_push)?,
            one("pull", self.only_pull_listed, self.use_default_pull)?,
        ))
    }
}

/// Adds a repository to the table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GitRepoRequest {
    /// The host (`github.com`).
    pub host: String,
    /// The user or organisation.
    pub owner: String,
    /// `repo`, or `project/repo` on Azure DevOps; `.git` is dropped.
    pub repo: String,
    /// A fetch from it may go out.
    pub pull: bool,
    /// A push to it may go out.
    pub push: bool,
    /// Why a push to it cannot succeed, when the listing it was picked from said so (archived,
    /// or an account that can only read it); left out or `null` is none known.
    #[serde(default)]
    pub push_block: Option<PushBlock>,
}

impl GitRepoRequest {
    /// The repository reference this request names.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn repo_ref(&self) -> Result<store::RepoRef, ApiError> {
        Ok(store::RepoRef::new(&self.host, &self.owner, &self.repo)?)
    }

    /// The toggles this request sets.
    #[must_use]
    pub fn toggles(&self) -> store::RepoToggles {
        store::RepoToggles {
            pull: self.pull,
            push: self.push,
        }
    }
}

/// A repository row's toggles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GitRepoToggles {
    /// A fetch from it may go out.
    pub pull: bool,
    /// A push to it may go out.
    pub push: bool,
}

impl GitRepoToggles {
    /// The toggles this request sets.
    #[must_use]
    pub fn toggles(&self) -> store::RepoToggles {
        store::RepoToggles {
            pull: self.pull,
            push: self.push,
        }
    }
}

/// The default of the two switches, for every workspace that has not set its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GitDefaultsView {
    /// Refuse a push to a repository not listed with Push on (built in: on).
    pub only_push_listed: bool,
    /// Refuse a fetch from a repository not listed with Pull on (built in: off).
    pub only_pull_listed: bool,
}

impl From<store::GitDefaults> for GitDefaultsView {
    fn from(d: store::GitDefaults) -> Self {
        Self {
            only_push_listed: d.only_push_listed,
            only_pull_listed: d.only_pull_listed,
        }
    }
}

/// Why a new workspace's repository got the identity it got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NewWorkspaceIdentityBasis {
    /// The request picked it for the repository (`identity_id`).
    Chosen,
    /// An identity covers the repository.
    Covers,
    /// None does: it got the default identity, which has no credential for the repository.
    Default,
    /// None does and there is no default identity, or Puddle could not set one up (the warning
    /// says which).
    None,
}

/// What the Git settings of one repository of a new workspace started with. Only the answer to
/// creating a workspace carries it; the Git tab shows the same thing afterwards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewWorkspaceIdentity {
    /// The label of the identity it got; `null` for none.
    #[schema(required = true)]
    pub identity: Option<String>,
    /// Why.
    pub basis: NewWorkspaceIdentityBasis,
    /// What to tell you when no identity covers the repository (which one it got and what that
    /// means); `null` when one does.
    #[schema(required = true)]
    pub warning: Option<String>,
}

impl NewWorkspaceIdentity {
    /// Builds the wire form from the store.
    #[must_use]
    pub fn from_store(start: &store::GitStart, repo: &store::RepoRef) -> Self {
        let place = format!("{}/{}", repo.host(), repo.owner());
        let (basis, warning) = match (start.basis, &start.identity) {
            (store::StartBasis::Default, Some((_, label))) => (
                NewWorkspaceIdentityBasis::Default,
                Some(format!(
                    "No identity covers {place}, so this workspace got your default identity, {label}. \
                     {label} has no credential for {place}: commits use its author, but requests to \
                     {place} go out without a credential until an identity covers it (add one on the workspace's Git tab)."
                )),
            ),
            (store::StartBasis::Covers, _) => (NewWorkspaceIdentityBasis::Covers, None),
            (store::StartBasis::Chosen, _) => (NewWorkspaceIdentityBasis::Chosen, None),
            _ => (
                NewWorkspaceIdentityBasis::None,
                Some(format!(
                    "No identity covers {place} and you have no default identity, so this workspace \
                     has no commit author and no credential. Add an identity on the workspace's Git tab."
                )),
            ),
        };
        Self {
            identity: start.identity.as_ref().map(|(_, label)| label.clone()),
            basis,
            warning,
        }
    }

    /// A repository whose Git settings Puddle did not set up, and `why`.
    #[must_use]
    pub fn not_set_up(why: String) -> Self {
        Self {
            identity: None,
            basis: NewWorkspaceIdentityBasis::None,
            warning: Some(why),
        }
    }
}

#[cfg(test)]
mod tests;
