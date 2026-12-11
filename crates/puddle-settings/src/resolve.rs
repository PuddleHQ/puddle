// SPDX-License-Identifier: AGPL-3.0-or-later
//! Effective values: a workspace's override over the global value over Puddle's built-in default.

use puddle_types::{CpuCount, LocalCategory, MemoryMib};
use serde::Serialize;

use crate::{
    AccentColour, ClipboardRead, EffectiveEditor, GlobalSettings, LocalToggles, ReconnectionGrace,
    WorkspaceSettings,
};

/// Which level a value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The workspace's own override.
    Workspace,
    /// The user's global setting.
    Global,
    /// Puddle's built-in default.
    Default,
}

/// A value and where it came from, so the UI can show "inherited from global".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Resolved<T> {
    /// The value in effect.
    pub value: T,
    /// The level that set it.
    pub source: Source,
}

/// The values one workspace runs with. Every field is set.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Effective {
    /// Guest memory.
    pub memory: Resolved<MemoryMib>,
    /// Guest vCPUs.
    pub cpus: Resolved<CpuCount>,
    /// Local-destination toggles.
    pub local_toggles: EffectiveToggles,
    /// Whether wildcard allows reach local addresses.
    pub wildcards_reach_local: Resolved<bool>,
    /// Browser VS Code's reconnection grace.
    pub reconnection_grace: Resolved<ReconnectionGrace>,
    /// Zoom hotkeys in workspace windows.
    pub zoom_hotkeys: Resolved<bool>,
    /// Programmatic clipboard reads in workspace windows.
    pub clipboard_read: Resolved<ClipboardRead>,
    /// Whether Puddle opens an SSH endpoint and an ssh config entry for the workspace.
    pub direct_ssh: Resolved<bool>,
    /// Whether logins made inside the workspace are captured (the real tokens stay on the host).
    pub capture_logins: Resolved<bool>,
    /// Whether a credential in a request that Puddle did not add raises a warning.
    pub warn_foreign_credentials: Resolved<bool>,
    /// The accent colour that marks the workspace in the window; `None` is no accent.
    pub accent: Resolved<Option<AccentColour>>,
    /// The editor's colour theme, font size, preinstalled extensions and key bindings.
    pub editor: EffectiveEditor,
}

/// The local-destination toggles in effect for one workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct EffectiveToggles {
    /// Host loopback.
    pub loopback: Resolved<bool>,
    /// Private networks.
    pub private: Resolved<bool>,
    /// Link-local addresses.
    pub link_local: Resolved<bool>,
    /// Cloud metadata endpoints.
    pub metadata: Resolved<bool>,
    /// Other special-purpose ranges.
    pub special: Resolved<bool>,
    /// The company network.
    pub company_network: Resolved<bool>,
}

impl EffectiveToggles {
    /// The toggle in effect for `category`.
    ///
    /// ```
    /// use puddle_settings::Effective;
    /// use puddle_types::LocalCategory;
    /// assert!(!Effective::DEFAULTS.local_toggles.get(LocalCategory::Metadata).value);
    /// ```
    #[must_use]
    pub fn get(&self, category: LocalCategory) -> Resolved<bool> {
        match category {
            LocalCategory::Loopback => self.loopback,
            LocalCategory::Private => self.private,
            LocalCategory::LinkLocal => self.link_local,
            LocalCategory::Metadata => self.metadata,
            LocalCategory::Special => self.special,
            LocalCategory::CompanyNetwork => self.company_network,
            // Fails closed: a category without a toggle here is off.
            _ => default(false),
        }
    }
}

impl Effective {
    /// Puddle's built-in defaults: 8 GiB, four vCPUs (see [`resolve_on_host`] for small computers), every local toggle off, wildcards don't reach
    /// local addresses, 300 s grace, zoom hotkeys on, clipboard reads
    /// allowed.
    pub const DEFAULTS: Self = Self {
        memory: default(MemoryMib::DEFAULT),
        cpus: default(CpuCount::DEFAULT),
        local_toggles: EffectiveToggles {
            loopback: default(false),
            private: default(false),
            link_local: default(false),
            metadata: default(false),
            special: default(false),
            company_network: default(false),
        },
        wildcards_reach_local: default(false),
        reconnection_grace: default(ReconnectionGrace::DEFAULT),
        zoom_hotkeys: default(true),
        clipboard_read: default(ClipboardRead::Ask),
        direct_ssh: default(false),
        capture_logins: default(true),
        warn_foreign_credentials: default(true),
        accent: default(None),
        editor: EffectiveEditor::DEFAULTS,
    };
}

pub(crate) const fn default<T>(value: T) -> Resolved<T> {
    Resolved {
        value,
        source: Source::Default,
    }
}

fn pick<T: Copy>(workspace: Option<T>, global: Option<T>, builtin: Resolved<T>) -> Resolved<T> {
    match (workspace, global) {
        (Some(value), _) => Resolved {
            value,
            source: Source::Workspace,
        },
        (None, Some(value)) => Resolved {
            value,
            source: Source::Global,
        },
        (None, None) => builtin,
    }
}

/// The logical cores of this computer (one when the system will not say).
#[must_use]
pub fn host_cpu_count() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

/// [`resolve`] for a computer with `host_cores` logical cores: the built-in CPU default is four
/// or half the cores (at least one), and the count, whichever level set it, never exceeds the
/// global maximum ([`crate::Limits::max_cpus_on`]).
///
/// ```
/// use puddle_settings::{GlobalSettings, Source, resolve_on_host};
/// let global = GlobalSettings::default();
/// let small = resolve_on_host(&global, None, 4);
/// assert_eq!((small.cpus.value.get(), small.cpus.source), (2, Source::Default));
/// assert_eq!(resolve_on_host(&global, None, 16).cpus.value.get(), 4);
/// ```
#[must_use]
pub fn resolve_on_host(
    global: &GlobalSettings,
    workspace: Option<&WorkspaceSettings>,
    host_cores: u32,
) -> Effective {
    let mut effective = resolve(global, workspace);
    let own = workspace.and_then(|w| w.overrides.cpus);
    let builtin = default(CpuCount::default_for_host(host_cores));
    let mut cpus = pick(own, global.workspace_defaults.cpus, builtin);
    cpus.value = cpus.value.min(global.limits.max_cpus_on(host_cores));
    effective.cpus = cpus;
    effective
}

/// The settings `workspace` runs with: its override if set, else the global value if set, else
/// Puddle's default ([`Effective::DEFAULTS`]). `None` resolves a workspace that has no settings
/// document (yet), i.e. the global values.
///
/// ```
/// use puddle_settings::{GlobalSettings, WorkspaceSettings, Source, resolve};
///
/// let mut global = GlobalSettings::default();
/// global.workspace_defaults.local_toggles.private = Some(true);
/// let mut workspace = WorkspaceSettings::default();
/// workspace.overrides.local_toggles.private = Some(false);
///
/// let e = resolve(&global, Some(&workspace));
/// assert!(!e.local_toggles.private.value);
/// assert_eq!(e.local_toggles.private.source, Source::Workspace);
/// assert_eq!(e.local_toggles.loopback.source, Source::Default);
/// ```
#[must_use]
pub fn resolve(global: &GlobalSettings, workspace: Option<&WorkspaceSettings>) -> Effective {
    let g = &global.workspace_defaults;
    let none = crate::WorkspaceLayer::default();
    let s = workspace.map_or(&none, |s| &s.overrides);
    let d = Effective::DEFAULTS;
    // Destructured so a new layer field doesn't compile until it is resolved here.
    let crate::WorkspaceLayer {
        memory,
        cpus,
        local_toggles,
        wildcards_reach_local,
        reconnection_grace,
        zoom_hotkeys,
        clipboard_read,
        direct_ssh,
        capture_logins,
        warn_foreign_credentials,
        accent,
        editor,
        extra: _,
    } = s;
    let LocalToggles {
        loopback,
        private,
        link_local,
        metadata,
        special,
        company_network,
        extra: _,
    } = local_toggles;
    Effective {
        memory: pick(*memory, g.memory, d.memory),
        cpus: pick(*cpus, g.cpus, d.cpus),
        local_toggles: EffectiveToggles {
            loopback: pick(
                *loopback,
                g.local_toggles.loopback,
                d.local_toggles.loopback,
            ),
            private: pick(*private, g.local_toggles.private, d.local_toggles.private),
            link_local: pick(
                *link_local,
                g.local_toggles.link_local,
                d.local_toggles.link_local,
            ),
            metadata: pick(
                *metadata,
                g.local_toggles.metadata,
                d.local_toggles.metadata,
            ),
            special: pick(*special, g.local_toggles.special, d.local_toggles.special),
            company_network: pick(
                *company_network,
                g.local_toggles.company_network,
                d.local_toggles.company_network,
            ),
        },
        wildcards_reach_local: pick(
            *wildcards_reach_local,
            g.wildcards_reach_local,
            d.wildcards_reach_local,
        ),
        reconnection_grace: pick(
            *reconnection_grace,
            g.reconnection_grace,
            d.reconnection_grace,
        ),
        zoom_hotkeys: pick(*zoom_hotkeys, g.zoom_hotkeys, d.zoom_hotkeys),
        clipboard_read: pick(*clipboard_read, g.clipboard_read, d.clipboard_read),
        direct_ssh: pick(*direct_ssh, g.direct_ssh, d.direct_ssh),
        capture_logins: pick(*capture_logins, g.capture_logins, d.capture_logins),
        warn_foreign_credentials: pick(
            *warn_foreign_credentials,
            g.warn_foreign_credentials,
            d.warn_foreign_credentials,
        ),
        accent: pick(accent.map(Some), g.accent.map(Some), d.accent),
        editor: EffectiveEditor::resolve(&g.editor, editor),
    }
}

#[cfg(test)]
mod tests;
