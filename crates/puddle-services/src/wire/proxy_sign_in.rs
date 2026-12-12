// SPDX-License-Identifier: AGPL-3.0-or-later
//! Signing in to a company proxy that asks for a user name and password (Basic). The password is
//! written once and never comes back: no response carries it.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::environment::SecretText;

/// A stored proxy sign-in. Names only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredSignIn {
    /// `host:port` of the proxy, lower case.
    pub proxy: String,
    /// The user name the proxy is signed in to with.
    pub user: String,
}

/// The proxies Puddle holds a sign-in for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProxySignInList {
    /// Sorted by proxy.
    pub sign_ins: Vec<StoredSignIn>,
}

/// Stores or replaces the sign-in for one proxy.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxySignInRequest {
    /// The proxy as `host:port`, or `http://host:port`; a missing port is 80.
    pub proxy: String,
    /// The user name: not empty, at most 256 bytes, no colon or line break (Basic cannot carry
    /// them).
    pub user: String,
    /// The password: not empty, no line break. Written once to the operating system's credential
    /// store and never shown again.
    #[schema(value_type = String, format = Password, write_only)]
    pub password: SecretText,
}

/// One answer to "sign in to the proxy with your Windows account?".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxySignInAnswerView {
    /// The proxy host, lower case, without the port: the answer covers every port.
    pub host: String,
    /// Signing in is allowed; `false` means denied.
    pub allow: bool,
    /// When the user answered, in milliseconds since the epoch.
    pub at: u64,
}

/// The proxies the network announced that wait for the user's answer, and the answers kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProxySignInQuestions {
    /// Proxy hosts that asked for a sign-in and have no answer yet, sorted. Until one is answered,
    /// a connection through it is refused (`502`, `x-puddle-blocked-by: upstream-auth`).
    pub waiting: Vec<String>,
    /// The answers kept, sorted by host.
    pub answers: Vec<ProxySignInAnswerView>,
}

/// The user's answer for one proxy host.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxySignInAnswerRequest {
    /// Sign in to it with the user's own account (`true`) or never (`false`).
    pub allow: bool,
}
