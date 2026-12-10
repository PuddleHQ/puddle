// SPDX-License-Identifier: AGPL-3.0-or-later
//! Rule patterns: an exact host, or a `.example.com` suffix (R-2 to R-4).

use std::fmt;

use puddle_types::{DomainName, Host, PatternKind, ValidationError};

/// Why a pattern was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    /// The host part is not a normalised name or IP literal.
    #[error("pattern host is invalid: {0}")]
    Host(#[from] ValidationError),
    /// A suffix pattern was given for an IP literal.
    #[error("a suffix pattern needs a name, not an ip literal")]
    SuffixOfIp,
    /// The suffix is a public suffix, or shorter (R-4).
    #[error(
        "`*.{0}` is a public suffix (it covers a whole registry such as .com or .co.uk); give a longer name such as *.example.{0}"
    )]
    PublicSuffix(String),
    /// The suffix is a provider's shared suffix (private section of the list), such as
    /// `blob.core.windows.net`: anyone can register a name under it, so a rule needs one
    /// workspace and the user's confirmation (R-4).
    #[error(
        "`*.{0}` covers every account of its provider, including other people's; allow your own account such as `*.myaccount.{0}`, or confirm it for this workspace only"
    )]
    ProviderSuffix(String),
    /// The suffix is registrable but has public suffixes below it, such as `*.amazonaws.com`
    /// (`s3.amazonaws.com` is one), so it covers names anyone can register (R-4).
    #[error(
        "suffix .{0} covers names anyone can register under it; use an exact host name, or a longer suffix below it that only your own names sit under"
    )]
    BroadSuffix(String),
    /// The suffix is not a suffix of the pending row's host (R-15).
    #[error("suffix .{suffix} does not cover host {host}")]
    NotASuffixOf {
        /// The offered suffix, without the leading dot.
        suffix: String,
        /// The row's host.
        host: String,
    },
}

/// A suffix pattern: matches names strictly below `base`, never `base` itself (R-3).
///
/// Stored and displayed as `.base`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SuffixPattern(DomainName);

impl SuffixPattern {
    /// Builds the suffix `.base`, refusing public suffixes, a provider's shared suffix and bases
    /// with public suffixes below them (R-4).
    ///
    /// # Errors
    /// [`PatternError::PublicSuffix`] when `base` is a registry suffix such as `.com`;
    /// [`PatternError::ProviderSuffix`] when it is a provider's shared suffix;
    /// [`PatternError::BroadSuffix`] when public suffixes lie below it.
    pub fn new(base: DomainName) -> Result<Self, PatternError> {
        Self::checked(base, false)
    }

    /// As [`Self::new`], but accepts a provider's shared suffix from the private section of the
    /// list (`blob.core.windows.net`). Only a rule for one workspace, after the user confirmed
    /// it, may use this (R-4).
    ///
    /// # Errors
    /// As [`Self::new`], except that [`PatternError::ProviderSuffix`] is never returned.
    pub fn new_provider(base: DomainName) -> Result<Self, PatternError> {
        Self::checked(base, true)
    }

    fn checked(base: DomainName, allow_provider: bool) -> Result<Self, PatternError> {
        let bytes = base.as_str().as_bytes();
        if psl::domain(bytes).is_none() {
            let private = psl::suffix(bytes).and_then(|s| s.typ()) == Some(psl::Type::Private);
            return match (private, allow_provider) {
                (true, true) if puddle_types::is_parent_of_public_suffix(base.as_str()) => {
                    Err(PatternError::BroadSuffix(base.as_str().to_owned()))
                }
                (true, true) => Ok(Self(base)),
                (true, false) => Err(PatternError::ProviderSuffix(base.as_str().to_owned())),
                (false, _) => Err(PatternError::PublicSuffix(base.as_str().to_owned())),
            };
        }
        if puddle_types::covers_public_suffix(base.as_str()) {
            return Err(PatternError::BroadSuffix(base.as_str().to_owned()));
        }
        Ok(Self(base))
    }

    /// Whether this suffix is a provider's shared suffix (private section of the list), which a
    /// rule may hold only for one workspace.
    #[must_use]
    pub fn is_provider(&self) -> bool {
        psl::domain(self.0.as_str().as_bytes()).is_none()
    }

    /// A suffix read back from the database, trusted without the public-suffix check so that a
    /// list update can't make stored rules unreadable.
    pub(crate) fn from_stored(base: DomainName) -> Self {
        Self(base)
    }

    /// The name below which this suffix matches, without the leading dot.
    #[must_use]
    pub fn base(&self) -> &DomainName {
        &self.0
    }
}

impl fmt::Display for SuffixPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, ".{}", self.0)
    }
}

/// What a rule matches.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Pattern {
    /// The identical normalised host or IP literal, on any port (R-2).
    Exact(Host),
    /// Every name below a suffix (R-3).
    Suffix(SuffixPattern),
}

impl Pattern {
    /// Parses user input: `host`, `.example.com` or `*.example.com` (stored as `.example.com`).
    /// A provider's shared suffix such as `*.blob.core.windows.net` is refused; see
    /// [`Pattern::parse_provider`].
    ///
    /// ```
    /// use puddle_store::Pattern;
    /// assert_eq!(Pattern::parse("*.example.com").unwrap().to_string(), ".example.com");
    /// assert_eq!(Pattern::parse("api.example.com").unwrap().to_string(), "api.example.com");
    /// assert!(Pattern::parse(".co.uk").is_err());
    /// assert!(Pattern::parse("*.blob.core.windows.net").is_err());
    /// assert!(Pattern::parse_provider("*.blob.core.windows.net").is_ok());
    /// ```
    ///
    /// # Errors
    /// A [`PatternError`] for an invalid host or a too-broad suffix.
    pub fn parse(input: &str) -> Result<Self, PatternError> {
        Self::parse_with(input, SuffixPattern::new)
    }

    /// As [`Pattern::parse`], but also accepts a provider's shared suffix. For a rule in one
    /// workspace the user confirmed; never for a secret's host list, a built-in group or a rule
    /// set.
    ///
    /// # Errors
    /// A [`PatternError`] for an invalid host or a suffix that is a registry suffix or above one.
    pub fn parse_provider(input: &str) -> Result<Self, PatternError> {
        Self::parse_with(input, SuffixPattern::new_provider)
    }

    /// Whether this is a suffix on a provider's shared suffix.
    #[must_use]
    pub fn is_provider(&self) -> bool {
        matches!(self, Self::Suffix(suffix) if suffix.is_provider())
    }

    /// Refuses a provider's shared suffix for a scope wider than one workspace (R-4).
    ///
    /// # Errors
    /// [`PatternError::ProviderSuffix`] for a provider suffix in a global rule or a rule set.
    pub fn require_workspace_for_provider(&self, one_workspace: bool) -> Result<(), PatternError> {
        match self {
            Self::Suffix(suffix) if suffix.is_provider() && !one_workspace => {
                Err(PatternError::ProviderSuffix(suffix.base().to_string()))
            }
            _ => Ok(()),
        }
    }

    fn parse_with(
        input: &str,
        suffix: fn(DomainName) -> Result<SuffixPattern, PatternError>,
    ) -> Result<Self, PatternError> {
        let base = input.strip_prefix("*.").or_else(|| input.strip_prefix('.'));
        match base {
            Some(base) => match Host::parse_normalised(base)? {
                Host::Name(name) => suffix(name).map(Self::Suffix),
                Host::Ip(_) => Err(PatternError::SuffixOfIp),
            },
            None => Ok(Self::Exact(Host::parse_normalised(input)?)),
        }
    }

    /// A suffix pattern covering `host`, for approving a pending row with a wider pattern
    /// (R-15). `suffix` is input as for [`Pattern::parse`] and must cover `host` strictly.
    ///
    /// # Errors
    /// [`PatternError::NotASuffixOf`] when it doesn't, plus the errors of [`Pattern::parse`].
    pub fn suffix_covering(host: &Host, suffix: &str) -> Result<Self, PatternError> {
        let Host::Name(name) = host else {
            return Err(PatternError::SuffixOfIp);
        };
        let bare = suffix
            .strip_prefix("*.")
            .or_else(|| suffix.strip_prefix('.'))
            .unwrap_or(suffix);
        let pattern = Self::parse(&format!(".{bare}"))?;
        if pattern.matches(host) {
            Ok(pattern)
        } else {
            Err(PatternError::NotASuffixOf {
                suffix: bare.to_owned(),
                host: name.to_string(),
            })
        }
    }

    /// Whether this pattern matches `host`.
    #[must_use]
    pub fn matches(&self, host: &Host) -> bool {
        match (self, host) {
            (Self::Exact(want), host) => want.folded() == host.folded(),
            (Self::Suffix(suffix), Host::Name(name)) => {
                let base = suffix.base().as_str();
                name.as_str()
                    .strip_suffix(base)
                    .is_some_and(|head| head.ends_with('.'))
            }
            (Self::Suffix(_), Host::Ip(_)) => false,
        }
    }

    /// Exact or suffix.
    #[must_use]
    pub fn kind(&self) -> PatternKind {
        match self {
            Self::Exact(_) => PatternKind::Exact,
            Self::Suffix(_) => PatternKind::Suffix,
        }
    }

    /// The precedence key of R-6 step 1: exact beats any suffix, a longer suffix (more labels)
    /// beats a shorter one.
    #[must_use]
    pub(crate) fn specificity(&self) -> (u8, usize) {
        match self {
            Self::Exact(_) => (1, 0),
            Self::Suffix(suffix) => (0, suffix.base().labels().count()),
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(host) => host.fmt(f),
            Self::Suffix(suffix) => suffix.fmt(f),
        }
    }
}

/// The registrable domain of `host` for grouping the inbox (R-18): `example.co.uk` for
/// `a.b.example.co.uk`; the host itself for IP literals and public suffixes.
#[must_use]
pub fn registrable_domain(host: &Host) -> String {
    match host {
        Host::Name(name) => {
            psl::domain_str(name.as_str()).map_or_else(|| name.to_string(), str::to_owned)
        }
        Host::Ip(ip) => ip.to_string(),
    }
}

/// Whether the suffix rule `*.<registrable domain>` for `host` would be accepted (R-4), which is the
/// one suffix the inbox offers. `false` for an IP literal, and for a domain that covers names anyone
/// can register (`amazonaws.com`, which has public suffixes below it). The registrable domain is never
/// a provider's shared suffix (accounts sit below those), so no confirmation applies here.
#[must_use]
pub fn suffix_offer_accepted(host: &Host) -> bool {
    matches!(host, Host::Name(_))
        && Pattern::parse(&format!(".{}", registrable_domain(host))).is_ok()
}

#[cfg(test)]
mod tests;
