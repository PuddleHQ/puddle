// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings on the wire (puddle-settings).

use puddle_settings as settings;
use puddle_types::{CpuCount, MemoryMib, WorkspaceId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ApiError;

use super::AppIconChoice;

// ---------------------------------------------------------------------------------------------
// Settings (puddle-settings)

/// The settings every workspace has. On a global document they are the defaults for every
/// workspace; on a workspace they override those. `null` means "not set here": the next level (the
/// global value, then Puddle's default) applies.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsLayer {
    /// Guest memory in MiB (256 to 1 048 576); applies at the next start.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true, minimum = 256, maximum = 1_048_576)]
    pub memory: Option<u32>,
    /// Guest vCPUs (at least 1, at most the global maximum, which is the host's logical CPUs
    /// unless set); applies at the next start.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true, minimum = 1, maximum = 255)]
    pub cpus: Option<u8>,
    /// Which local destination categories may be approved (all off by default).
    #[schema(required = true)]
    pub local_toggles: LocalToggles,
    /// Whether a suffix rule may reach local addresses.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub wildcards_reach_local: Option<bool>,
    /// Seconds a browser VS Code session survives a disconnect (30 to 86 400).
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true, minimum = 30, maximum = 86_400)]
    pub reconnection_grace: Option<u32>,
    /// Whether the browser window's zoom hotkeys work.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub zoom_hotkeys: Option<bool>,
    /// What a programmatic clipboard read does.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub clipboard_read: Option<ClipboardRead>,
    /// Whether Puddle opens an SSH way into the workspace for the user's own tools (desktop
    /// VS Code, a terminal `ssh`). Off by default; while off there is no SSH endpoint and no ssh
    /// config entry. Turning it on marks the workspace trusted.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub direct_ssh: Option<bool>,
    /// Whether a login made inside the workspace (Claude Code, `gh`, Copilot CLI) is captured:
    /// Puddle keeps the real token on the host and the workspace holds a stand-in that works
    /// only through Puddle. On by default; applies at the workspace's next start.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub capture_logins: Option<bool>,
    /// Whether Puddle warns when a request carries a credential it did not add (a token the
    /// workspace holds itself). The request goes out either way; this only switches the notice
    /// and the flag in the activity log. On by default.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub warn_foreign_credentials: Option<bool>,
    /// The accent colour that marks the workspace in Puddle's window. `null` is none.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub accent: Option<AccentColour>,
    /// The editor's colour theme, font size, preinstalled extensions and key bindings. Required;
    /// all-`null` means nothing is set at this level.
    #[schema(required = true)]
    pub editor: EditorSettings,
}

/// The editor defaults at one level: a workspace's values win over the global ones field by
/// field. `null` inherits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EditorSettings {
    /// The colour theme's name as the editor lists it (at most 100 characters). Unset follows
    /// the system colour scheme.
    #[serde(default)]
    #[schema(required = true, max_length = 100)]
    pub colour_theme: Option<String>,
    /// The font size in pixels (8 to 40). Unset keeps the editor's own.
    #[serde(default)]
    #[schema(required = true, minimum = 8, maximum = 40)]
    pub font_size: Option<u8>,
    /// Extensions to preinstall, as `publisher.name` ids (at most 50). A level that sets the
    /// list replaces the next level's list; an empty list means none.
    #[serde(default)]
    #[schema(required = true, max_items = 50)]
    pub extensions: Option<Vec<String>>,
    /// Key bindings to merge into the editor: the text of a JSON array of `{key, command}`
    /// objects (at most 64 KiB).
    #[serde(default)]
    #[schema(required = true, max_length = 65_536)]
    pub keybindings: Option<String>,
    /// The user's own editor settings, merged into new workspaces: the text of a JSON object of
    /// setting keys to values (at most 64 KiB). Keys Puddle owns (`workbench.colorTheme`,
    /// `window.autoDetectColorScheme`, `editor.fontSize`) are refused.
    #[serde(default)]
    #[schema(required = true, max_length = 65_536)]
    pub settings: Option<String>,
}

impl From<&settings::EditorLayer> for EditorSettings {
    fn from(layer: &settings::EditorLayer) -> Self {
        Self {
            colour_theme: layer.colour_theme.clone().map(Into::into),
            font_size: layer.font_size.map(Into::into),
            extensions: layer
                .extensions
                .as_ref()
                .map(|ids| ids.iter().cloned().map(Into::into).collect()),
            keybindings: layer.keybindings.clone().map(Into::into),
            settings: layer.settings.clone().map(Into::into),
        }
    }
}

impl EditorSettings {
    /// Writes these values into `layer`, leaving its unknown fields alone.
    fn apply_to(self, layer: &mut settings::EditorLayer) -> Result<(), ApiError> {
        let invalid = |err: puddle_types::ValidationError| ApiError::invalid(err);
        let Self {
            colour_theme,
            font_size,
            extensions,
            keybindings,
            settings,
        } = self;
        layer.colour_theme = colour_theme
            .as_deref()
            .map(settings::ColourTheme::new)
            .transpose()
            .map_err(invalid)?;
        layer.font_size = font_size
            .map(settings::EditorFontSize::new)
            .transpose()
            .map_err(invalid)?;
        layer.extensions = extensions
            .map(|ids| {
                if ids.len() > settings::MAX_EXTENSIONS {
                    return Err(puddle_types::ValidationError::new(
                        "extensions",
                        &format!("{} ids", ids.len()),
                        format_args!("at most {} extensions", settings::MAX_EXTENSIONS),
                    ));
                }
                let mut parsed = ids
                    .iter()
                    .map(|id| settings::ExtensionId::new(id))
                    .collect::<Result<Vec<_>, _>>()?;
                parsed.sort();
                parsed.dedup();
                Ok(parsed)
            })
            .transpose()
            .map_err(invalid)?;
        layer.keybindings = keybindings
            .as_deref()
            .map(settings::Keybindings::new)
            .transpose()
            .map_err(invalid)?;
        layer.settings = settings
            .as_deref()
            .map(settings::CustomEditorSettings::new)
            .transpose()
            .map_err(invalid)?;
        Ok(())
    }
}

impl From<&settings::WorkspaceLayer> for SettingsLayer {
    fn from(layer: &settings::WorkspaceLayer) -> Self {
        Self {
            memory: layer.memory.map(MemoryMib::get),
            cpus: layer.cpus.map(CpuCount::get),
            local_toggles: (&layer.local_toggles).into(),
            wildcards_reach_local: layer.wildcards_reach_local,
            reconnection_grace: layer
                .reconnection_grace
                .map(settings::ReconnectionGrace::secs),
            zoom_hotkeys: layer.zoom_hotkeys,
            clipboard_read: layer.clipboard_read.map(Into::into),
            direct_ssh: layer.direct_ssh,
            capture_logins: layer.capture_logins,
            warn_foreign_credentials: layer.warn_foreign_credentials,
            accent: layer.accent.map(Into::into),
            editor: (&layer.editor).into(),
        }
    }
}

impl SettingsLayer {
    /// Writes these values into `layer`, leaving its unknown fields alone.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn apply_to(self, layer: &mut settings::WorkspaceLayer) -> Result<(), ApiError> {
        let invalid = |err: puddle_types::ValidationError| ApiError::invalid(err);
        let Self {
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
        } = self;
        layer.memory = memory.map(MemoryMib::new).transpose().map_err(invalid)?;
        layer.cpus = cpus
            .map(|c| CpuCount::new(u32::from(c)))
            .transpose()
            .map_err(invalid)?;
        local_toggles.apply_to(&mut layer.local_toggles);
        layer.wildcards_reach_local = wildcards_reach_local;
        layer.reconnection_grace = reconnection_grace
            .map(settings::ReconnectionGrace::new)
            .transpose()
            .map_err(invalid)?;
        layer.zoom_hotkeys = zoom_hotkeys;
        layer.clipboard_read = clipboard_read.map(Into::into);
        layer.direct_ssh = direct_ssh;
        layer.capture_logins = capture_logins;
        layer.warn_foreign_credentials = warn_foreign_credentials;
        layer.accent = accent.map(Into::into);
        editor.apply_to(&mut layer.editor)?;
        Ok(())
    }
}

/// Local destination categories a workspace may approve. `null` inherits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalToggles {
    /// The host's loopback addresses.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub loopback: Option<bool>,
    /// Private networks (RFC 1918, ULA).
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub private: Option<bool>,
    /// Link-local addresses.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub link_local: Option<bool>,
    /// Cloud metadata endpoints.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub metadata: Option<bool>,
    /// Other special-purpose ranges.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub special: Option<bool>,
    /// The company network. Off by default; on only makes those destinations approvable.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub company_network: Option<bool>,
}

impl From<&settings::LocalToggles> for LocalToggles {
    fn from(t: &settings::LocalToggles) -> Self {
        Self {
            loopback: t.loopback,
            private: t.private,
            link_local: t.link_local,
            metadata: t.metadata,
            special: t.special,
            company_network: t.company_network,
        }
    }
}

impl LocalToggles {
    pub(super) fn apply_to(self, toggles: &mut settings::LocalToggles) {
        let Self {
            loopback,
            private,
            link_local,
            metadata,
            special,
            company_network,
        } = self;
        toggles.loopback = loopback;
        toggles.private = private;
        toggles.link_local = link_local;
        toggles.metadata = metadata;
        toggles.special = special;
        toggles.company_network = company_network;
    }
}

/// What a programmatic clipboard read in the browser window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardRead {
    /// Ask each time.
    Ask,
    /// Always allow.
    Allow,
    /// Always refuse.
    Deny,
}

impl From<settings::ClipboardRead> for ClipboardRead {
    fn from(c: settings::ClipboardRead) -> Self {
        match c {
            settings::ClipboardRead::Ask => Self::Ask,
            settings::ClipboardRead::Allow => Self::Allow,
            settings::ClipboardRead::Deny => Self::Deny,
        }
    }
}

impl From<ClipboardRead> for settings::ClipboardRead {
    fn from(c: ClipboardRead) -> Self {
        match c {
            ClipboardRead::Ask => Self::Ask,
            ClipboardRead::Allow => Self::Allow,
            ClipboardRead::Deny => Self::Deny,
        }
    }
}

/// The accent colour that marks a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccentColour {
    /// Red.
    Red,
    /// Orange.
    Orange,
    /// Yellow.
    Yellow,
    /// Green.
    Green,
    /// Teal.
    Teal,
    /// Blue.
    Blue,
    /// Purple.
    Purple,
    /// Pink.
    Pink,
}

impl From<settings::AccentColour> for AccentColour {
    fn from(c: settings::AccentColour) -> Self {
        match c {
            settings::AccentColour::Red => Self::Red,
            settings::AccentColour::Orange => Self::Orange,
            settings::AccentColour::Yellow => Self::Yellow,
            settings::AccentColour::Green => Self::Green,
            settings::AccentColour::Teal => Self::Teal,
            settings::AccentColour::Blue => Self::Blue,
            settings::AccentColour::Purple => Self::Purple,
            settings::AccentColour::Pink => Self::Pink,
        }
    }
}

impl From<AccentColour> for settings::AccentColour {
    fn from(c: AccentColour) -> Self {
        match c {
            AccentColour::Red => Self::Red,
            AccentColour::Orange => Self::Orange,
            AccentColour::Yellow => Self::Yellow,
            AccentColour::Green => Self::Green,
            AccentColour::Teal => Self::Teal,
            AccentColour::Blue => Self::Blue,
            AccentColour::Purple => Self::Purple,
            AccentColour::Pink => Self::Pink,
        }
    }
}

/// Options for the VS Code server in the guest. `null` means Puddle's default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VsCodeServer {
    /// Which server browser VS Code runs (default `code_server`). `microsoft` is refused
    /// until the user agreed to Microsoft's terms (`PUT /api/consents/vscode_server`).
    #[serde(default)]
    #[schema(required = true)]
    pub server: Option<ServerChoice>,
    /// Whether the server may send Microsoft telemetry (default off).
    #[serde(default)]
    #[schema(required = true)]
    pub telemetry: Option<bool>,
    /// Whether Puddle updates the server (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub auto_update: Option<bool>,
}

/// The global tool switches. Global only: no workspace value can override them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GlobalTools {
    /// Whether Puddle manages tools with mise in workspaces (default on). Off removes the whole
    /// managed layer for every workspace and keeps every stored value.
    #[serde(default)]
    #[schema(required = true)]
    pub mise: Option<bool>,
}

/// One workspace's tool switches. `null` means Puddle's default (on). While the global switch
/// (`GlobalTools::mise`) is off, they are kept but have no effect.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceTools {
    /// Manage this workspace's tools with mise (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub mise: Option<bool>,
    /// Let mise run the repository's own code in this workspace, that is trust its `mise.toml`
    /// (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub repo_code: Option<bool>,
}

impl From<&settings::WorkspaceTools> for WorkspaceTools {
    fn from(t: &settings::WorkspaceTools) -> Self {
        Self {
            mise: t.mise,
            repo_code: t.repo_code,
        }
    }
}

/// One workspace's port switches. `null` means Puddle's default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePortSwitches {
    /// Forward each port that starts listening in the workspace to the same number on the
    /// computer Puddle runs on, on its own (default on; never below port 1024, at most 32 at
    /// once). Off raises a notice with a Forward button instead. With remote serving on, Puddle
    /// forwards nothing on its own whatever this says.
    #[serde(default)]
    #[schema(required = true)]
    pub auto_forward: Option<bool>,
}

impl From<&settings::WorkspacePorts> for WorkspacePortSwitches {
    fn from(p: &settings::WorkspacePorts) -> Self {
        Self {
            auto_forward: p.auto_forward,
        }
    }
}

/// Which VS Code server browser VS Code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerChoice {
    /// The bundled code-server.
    CodeServer,
    /// Microsoft's VS Code server, downloaded after the user's consent.
    Microsoft,
}

impl From<settings::ServerChoice> for ServerChoice {
    fn from(c: settings::ServerChoice) -> Self {
        match c {
            settings::ServerChoice::CodeServer => Self::CodeServer,
            settings::ServerChoice::Microsoft => Self::Microsoft,
        }
    }
}

impl From<ServerChoice> for settings::ServerChoice {
    fn from(c: ServerChoice) -> Self {
        match c {
            ServerChoice::CodeServer => Self::CodeServer,
            ServerChoice::Microsoft => Self::Microsoft,
        }
    }
}

/// The colour theme of Puddle's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// Follow the operating system.
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

impl From<settings::ThemeChoice> for ThemeChoice {
    fn from(c: settings::ThemeChoice) -> Self {
        match c {
            settings::ThemeChoice::System => Self::System,
            settings::ThemeChoice::Light => Self::Light,
            settings::ThemeChoice::Dark => Self::Dark,
        }
    }
}

impl From<ThemeChoice> for settings::ThemeChoice {
    fn from(c: ThemeChoice) -> Self {
        match c {
            ThemeChoice::System => Self::System,
            ThemeChoice::Light => Self::Light,
            ThemeChoice::Dark => Self::Dark,
        }
    }
}

/// How much Puddle writes to its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogLevelChoice {
    /// Only what went wrong.
    Error,
    /// Problems that were worked around, and errors.
    Warn,
    /// One line for each thing Puddle did or decided.
    Info,
    /// Detail for each request and each step, without secrets.
    Debug,
    /// Every step and frame, without secrets; very long.
    Trace,
}

impl From<settings::LogLevelChoice> for LogLevelChoice {
    fn from(c: settings::LogLevelChoice) -> Self {
        match c {
            settings::LogLevelChoice::Error => Self::Error,
            settings::LogLevelChoice::Warn => Self::Warn,
            settings::LogLevelChoice::Info => Self::Info,
            settings::LogLevelChoice::Debug => Self::Debug,
            settings::LogLevelChoice::Trace => Self::Trace,
        }
    }
}

impl From<LogLevelChoice> for settings::LogLevelChoice {
    fn from(c: LogLevelChoice) -> Self {
        match c {
            LogLevelChoice::Error => Self::Error,
            LogLevelChoice::Warn => Self::Warn,
            LogLevelChoice::Info => Self::Info,
            LogLevelChoice::Debug => Self::Debug,
            LogLevelChoice::Trace => Self::Trace,
        }
    }
}

/// How much room the window leaves around its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DensityChoice {
    /// The roomier layout.
    Comfortable,
    /// Tighter spacing, so more fits on screen.
    Compact,
}

impl From<settings::DensityChoice> for DensityChoice {
    fn from(c: settings::DensityChoice) -> Self {
        match c {
            settings::DensityChoice::Comfortable => Self::Comfortable,
            settings::DensityChoice::Compact => Self::Compact,
        }
    }
}

impl From<DensityChoice> for settings::DensityChoice {
    fn from(c: DensityChoice) -> Self {
        match c {
            DensityChoice::Comfortable => Self::Comfortable,
            DensityChoice::Compact => Self::Compact,
        }
    }
}

/// The order of the workspace list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceSortChoice {
    /// By name.
    Name,
    /// Running workspaces first, then by name.
    Status,
    /// Newest created first.
    Created,
}

impl From<settings::WorkspaceSortChoice> for WorkspaceSortChoice {
    fn from(c: settings::WorkspaceSortChoice) -> Self {
        match c {
            settings::WorkspaceSortChoice::Name => Self::Name,
            settings::WorkspaceSortChoice::Status => Self::Status,
            settings::WorkspaceSortChoice::Created => Self::Created,
        }
    }
}

impl From<WorkspaceSortChoice> for settings::WorkspaceSortChoice {
    fn from(c: WorkspaceSortChoice) -> Self {
        match c {
            WorkspaceSortChoice::Name => Self::Name,
            WorkspaceSortChoice::Status => Self::Status,
            WorkspaceSortChoice::Created => Self::Created,
        }
    }
}

/// Which colour palette the window uses over the light or dark base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaletteChoice {
    /// Calm water blues with duck yellow for what needs the user (the default).
    Pond,
    /// Violet blues.
    Dusk,
    /// Soft greens.
    Meadow,
    /// Warm reds and ambers.
    Ember,
    /// Neutral greys with a blue accent.
    Graphite,
    /// The user's own colours, Pond's where one is not set.
    Custom,
}

impl From<settings::PaletteChoice> for PaletteChoice {
    fn from(c: settings::PaletteChoice) -> Self {
        match c {
            settings::PaletteChoice::Pond => Self::Pond,
            settings::PaletteChoice::Dusk => Self::Dusk,
            settings::PaletteChoice::Meadow => Self::Meadow,
            settings::PaletteChoice::Ember => Self::Ember,
            settings::PaletteChoice::Graphite => Self::Graphite,
            settings::PaletteChoice::Custom => Self::Custom,
        }
    }
}

impl From<PaletteChoice> for settings::PaletteChoice {
    fn from(c: PaletteChoice) -> Self {
        match c {
            PaletteChoice::Pond => Self::Pond,
            PaletteChoice::Dusk => Self::Dusk,
            PaletteChoice::Meadow => Self::Meadow,
            PaletteChoice::Ember => Self::Ember,
            PaletteChoice::Graphite => Self::Graphite,
            PaletteChoice::Custom => Self::Custom,
        }
    }
}

/// What the close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CloseBehaviour {
    /// Keep running in the tray.
    Tray,
    /// Quit Puddle.
    Quit,
}

impl From<settings::CloseBehaviour> for CloseBehaviour {
    fn from(c: settings::CloseBehaviour) -> Self {
        match c {
            settings::CloseBehaviour::Tray => Self::Tray,
            settings::CloseBehaviour::Quit => Self::Quit,
        }
    }
}

impl From<CloseBehaviour> for settings::CloseBehaviour {
    fn from(c: CloseBehaviour) -> Self {
        match c {
            CloseBehaviour::Tray => Self::Tray,
            CloseBehaviour::Quit => Self::Quit,
        }
    }
}

/// Preferences for Puddle's own window. `null` means Puddle's default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UiPrefs {
    /// Light, dark or follow the system (default `system`).
    #[serde(default)]
    #[schema(required = true)]
    pub theme: Option<ThemeChoice>,
    /// Comfortable or compact spacing for the whole app (default `comfortable`). A request may
    /// leave it out, like every field here: out or `null` means the default.
    #[serde(default)]
    #[schema(required = true)]
    pub density: Option<DensityChoice>,
    /// The colour palette over the light or dark base (default `pond`).
    #[serde(default)]
    #[schema(required = true)]
    pub palette: Option<PaletteChoice>,
    /// The `custom` palette's accent colour, `#rrggbb`; `null` keeps Pond's.
    #[serde(default)]
    #[schema(required = true, pattern = "^#[0-9a-fA-F]{6}$")]
    pub custom_accent: Option<String>,
    /// The `custom` palette's page background, `#rrggbb`; `null` keeps Pond's.
    #[serde(default)]
    #[schema(required = true, pattern = "^#[0-9a-fA-F]{6}$")]
    pub custom_background: Option<String>,
    /// The `custom` palette's cards and panels, `#rrggbb`; `null` keeps Pond's.
    #[serde(default)]
    #[schema(required = true, pattern = "^#[0-9a-fA-F]{6}$")]
    pub custom_surface: Option<String>,
    /// The `custom` palette's text, `#rrggbb`; `null` keeps Pond's.
    #[serde(default)]
    #[schema(required = true, pattern = "^#[0-9a-fA-F]{6}$")]
    pub custom_text: Option<String>,
    /// A system notification for a new request (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notifications: Option<bool>,
    /// The system sound with a notification (default off).
    #[serde(default)]
    #[schema(required = true)]
    pub sound: Option<bool>,
    /// What the close button does (default `tray`).
    #[serde(default)]
    #[schema(required = true)]
    pub close_behaviour: Option<CloseBehaviour>,
    /// Minimizing hides the window to the tray instead of the taskbar (default off).
    #[serde(default)]
    #[schema(required = true)]
    pub minimize_to_tray: Option<bool>,
    /// The icon of the window, the tray and the taskbar (default `duck`). `custom` needs an
    /// uploaded image.
    #[serde(default)]
    #[schema(required = true)]
    pub app_icon: Option<AppIconChoice>,
    /// Notify only while Puddle's window is not focused (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_only_unfocused: Option<bool>,
    /// The waiting count on the tray, taskbar and window title (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub badge: Option<bool>,
    /// Notify when a workspace is killed for running out of memory (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_oom: Option<bool>,
    /// Notify when a workspace's root disk or volume reaches `disk_warning_percent` (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_disk_full: Option<bool>,
    /// How full a workspace's root disk or volume gets, in percent, before Puddle warns on the
    /// workspace and, with `notify_disk_full`, notifies; 50 to 100 (default 95).
    #[serde(default)]
    #[schema(required = true, minimum = 50, maximum = 100)]
    pub disk_warning_percent: Option<u8>,
    /// Notify when a workspace stops or crashes without being asked to (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_unexpected_stop: Option<bool>,
    /// Ask before a decision creates a rule for every workspace (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub confirm_global_rules: Option<bool>,
    /// The inbox's single-key shortcuts A, D, J and K (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub inbox_shortcuts: Option<bool>,
    /// Start Puddle when the user signs in to the computer (default off).
    #[serde(default)]
    #[schema(required = true)]
    pub start_at_login: Option<bool>,
    /// Notify when the free space on the drive that holds Puddle's data falls under the warning or
    /// the failure line (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_low_disk_space: Option<bool>,
    /// Notify when a create or start that took over 20 s finishes, ready or failed (default on).
    #[serde(default)]
    #[schema(required = true)]
    pub notify_workspace_ready: Option<bool>,
    /// Raise a notice when a port starts listening in a workspace (default on). It never hides the
    /// port from the workspace's Ports tab.
    #[serde(default)]
    #[schema(required = true)]
    pub notify_port_listening: Option<bool>,
    /// The free space, in GiB (1024 x 1024 x 1024 bytes), under which `puddle doctor` warns and the
    /// app says so; 1 to 10000, default 20.
    #[serde(default)]
    #[schema(required = true, minimum = 1, maximum = 10000)]
    pub disk_warn_free_gb: Option<u32>,
    /// The free space, in GiB, under which `puddle doctor` fails; 1 to 10000, default 5, never above
    /// the warning line.
    #[serde(default)]
    #[schema(required = true, minimum = 1, maximum = 10000)]
    pub disk_fail_free_gb: Option<u32>,
    /// The SSH agent `puddle doctor` asks for the key list: a named pipe on Windows (default
    /// `\\.\pipe\openssh-ssh-agent`), a socket path elsewhere (default the `SSH_AUTH_SOCK` of
    /// Puddle's session). Null or blank is unset; at most 1024 characters, no control characters.
    #[serde(default)]
    #[schema(required = true, max_length = 1024)]
    pub ssh_agent_pipe: Option<String>,
    /// How much Puddle writes to its log (default `info`); takes effect at once. `PUDDLE_LOG` in
    /// the environment wins over it.
    #[serde(default)]
    #[schema(required = true)]
    pub log_level: Option<LogLevelChoice>,
    /// The version of Puddle whose "what's new" banner this window last showed (or was first
    /// opened on), such as `0.2.1`; `null` on a fresh install. Blank is unset; at most 64
    /// characters, no control characters.
    #[serde(default)]
    #[schema(required = true, max_length = 64)]
    pub last_seen_version: Option<String>,
    /// The order of the workspace list: `name` (default), `status` (running first) or `created`
    /// (newest first); `null` is the default.
    #[serde(default)]
    #[schema(required = true)]
    pub workspace_sort: Option<WorkspaceSortChoice>,
    /// Start the workspaces that were running when Puddle last quit cleanly, one after the
    /// other, at the next start (default off). A start after a crash restores nothing.
    #[serde(default)]
    #[schema(required = true)]
    pub restore_running: Option<bool>,
}

impl From<&settings::UiPrefs> for UiPrefs {
    fn from(u: &settings::UiPrefs) -> Self {
        Self {
            theme: u.theme.map(Into::into),
            density: u.density.map(Into::into),
            palette: u.palette.map(Into::into),
            custom_accent: colour_text(u.custom_accent.as_ref()),
            custom_background: colour_text(u.custom_background.as_ref()),
            custom_surface: colour_text(u.custom_surface.as_ref()),
            custom_text: colour_text(u.custom_text.as_ref()),
            notifications: u.notifications,
            sound: u.sound,
            close_behaviour: u.close_behaviour.map(Into::into),
            minimize_to_tray: u.minimize_to_tray,
            app_icon: u.app_icon.map(Into::into),
            notify_only_unfocused: u.notify_only_unfocused,
            badge: u.badge,
            notify_oom: u.notify_oom,
            notify_disk_full: u.notify_disk_full,
            disk_warning_percent: u
                .disk_warning_percent
                .map(settings::DiskWarningPercent::get),
            notify_unexpected_stop: u.notify_unexpected_stop,
            confirm_global_rules: u.confirm_global_rules,
            inbox_shortcuts: u.inbox_shortcuts,
            start_at_login: u.start_at_login,
            notify_low_disk_space: u.notify_low_disk_space,
            notify_workspace_ready: u.notify_workspace_ready,
            notify_port_listening: u.notify_port_listening,
            disk_warn_free_gb: u.disk_warn_free_gb.map(Into::into),
            disk_fail_free_gb: u.disk_fail_free_gb.map(Into::into),
            ssh_agent_pipe: u.ssh_agent_pipe.clone(),
            log_level: u.log_level.map(Into::into),
            last_seen_version: u.last_seen_version.clone(),
            workspace_sort: u.workspace_sort.map(Into::into),
            restore_running: u.restore_running,
        }
    }
}

pub(super) fn colour_text(colour: Option<&settings::HexColour>) -> Option<String> {
    colour.map(|c| c.as_str().to_owned())
}

fn free_gb(gb: Option<u32>) -> Result<Option<settings::FreeGb>, ApiError> {
    gb.map(settings::FreeGb::new)
        .transpose()
        .map_err(ApiError::invalid)
}

/// The longest pipe or socket path the settings take.
const SSH_AGENT_PIPE_MAX: usize = 1024;

/// The agent pipe or socket as stored: trimmed, a blank one unset.
fn agent_pipe_text(text: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(text) = text else { return Ok(None) };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > SSH_AGENT_PIPE_MAX {
        return Err(ApiError::invalid(format!(
            "ssh_agent_pipe is longer than {SSH_AGENT_PIPE_MAX} characters"
        )));
    }
    if text.chars().any(char::is_control) {
        return Err(ApiError::invalid(
            "ssh_agent_pipe holds a control character",
        ));
    }
    Ok(Some(text.to_owned()))
}

/// The longest version text the settings take.
const LAST_SEEN_VERSION_MAX: usize = 64;

/// The last seen version as stored: trimmed, a blank one unset.
fn version_text(text: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(text) = text else { return Ok(None) };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > LAST_SEEN_VERSION_MAX {
        return Err(ApiError::invalid(format!(
            "last_seen_version is longer than {LAST_SEEN_VERSION_MAX} characters"
        )));
    }
    if text.chars().any(char::is_control) {
        return Err(ApiError::invalid(
            "last_seen_version holds a control character",
        ));
    }
    Ok(Some(text.to_owned()))
}

fn parse_colour(text: Option<String>) -> Result<Option<settings::HexColour>, ApiError> {
    text.map(|t| settings::HexColour::new(&t))
        .transpose()
        .map_err(ApiError::invalid)
}

impl UiPrefs {
    pub(super) fn apply_to(self, prefs: &mut settings::UiPrefs) -> Result<(), ApiError> {
        let Self {
            theme,
            density,
            palette,
            custom_accent,
            custom_background,
            custom_surface,
            custom_text,
            notifications,
            sound,
            close_behaviour,
            minimize_to_tray,
            app_icon,
            notify_only_unfocused,
            badge,
            notify_oom,
            notify_disk_full,
            disk_warning_percent,
            notify_unexpected_stop,
            confirm_global_rules,
            inbox_shortcuts,
            start_at_login,
            notify_low_disk_space,
            notify_workspace_ready,
            notify_port_listening,
            disk_warn_free_gb,
            disk_fail_free_gb,
            ssh_agent_pipe,
            log_level,
            last_seen_version,
            workspace_sort,
            restore_running,
        } = self;
        prefs.theme = theme.map(Into::into);
        prefs.density = density.map(Into::into);
        prefs.palette = palette.map(Into::into);
        prefs.custom_accent = parse_colour(custom_accent)?;
        prefs.custom_background = parse_colour(custom_background)?;
        prefs.custom_surface = parse_colour(custom_surface)?;
        prefs.custom_text = parse_colour(custom_text)?;
        prefs.notifications = notifications;
        prefs.sound = sound;
        prefs.close_behaviour = close_behaviour.map(Into::into);
        prefs.minimize_to_tray = minimize_to_tray;
        prefs.app_icon = app_icon.map(Into::into);
        prefs.notify_only_unfocused = notify_only_unfocused;
        prefs.badge = badge;
        prefs.notify_oom = notify_oom;
        prefs.notify_disk_full = notify_disk_full;
        prefs.disk_warning_percent = disk_warning_percent
            .map(settings::DiskWarningPercent::new)
            .transpose()
            .map_err(ApiError::invalid)?;
        prefs.notify_unexpected_stop = notify_unexpected_stop;
        prefs.confirm_global_rules = confirm_global_rules;
        prefs.inbox_shortcuts = inbox_shortcuts;
        prefs.start_at_login = start_at_login;
        prefs.notify_low_disk_space = notify_low_disk_space;
        prefs.notify_workspace_ready = notify_workspace_ready;
        prefs.notify_port_listening = notify_port_listening;
        prefs.disk_warn_free_gb = free_gb(disk_warn_free_gb)?;
        prefs.disk_fail_free_gb = free_gb(disk_fail_free_gb)?;
        prefs.ssh_agent_pipe = agent_pipe_text(ssh_agent_pipe)?;
        prefs.log_level = log_level.map(Into::into);
        prefs.last_seen_version = version_text(last_seen_version)?;
        prefs.workspace_sort = workspace_sort.map(Into::into);
        prefs.restore_running = restore_running;
        // The failure line above the warning line would make the warning unreachable.
        settings::DiskSpaceLimits::new(
            prefs
                .disk_warn_free_gb
                .unwrap_or(settings::FreeGb::DEFAULT_WARN),
            prefs
                .disk_fail_free_gb
                .unwrap_or(settings::FreeGb::DEFAULT_FAIL),
        )
        .map_err(ApiError::invalid)?;
        Ok(())
    }
}

/// Which level an effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettingSource {
    /// The workspace's override.
    Workspace,
    /// The global setting.
    Global,
    /// Puddle's built-in default.
    Default,
}

impl From<settings::Source> for SettingSource {
    fn from(source: settings::Source) -> Self {
        match source {
            settings::Source::Workspace => Self::Workspace,
            settings::Source::Global => Self::Global,
            settings::Source::Default => Self::Default,
        }
    }
}

/// An effective on/off value and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedBool {
    /// The value.
    pub value: bool,
    /// Where it came from.
    pub source: SettingSource,
}

/// An effective number (MiB or seconds, see the field) and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedNumber {
    /// The value.
    pub value: u32,
    /// Where it came from.
    pub source: SettingSource,
}

/// The effective accent colour and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedAccent {
    /// The colour, `null` for none.
    #[schema(required = true)]
    pub value: Option<AccentColour>,
    /// Where it came from.
    pub source: SettingSource,
}

/// The effective clipboard-read setting and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedClipboardRead {
    /// The value.
    pub value: ClipboardRead,
    /// Where it came from.
    pub source: SettingSource,
}

fn rb(r: settings::Resolved<bool>) -> ResolvedBool {
    ResolvedBool {
        value: r.value,
        source: r.source.into(),
    }
}

/// The effective local toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EffectiveToggles {
    /// Loopback.
    pub loopback: ResolvedBool,
    /// Private networks.
    pub private: ResolvedBool,
    /// Link-local.
    pub link_local: ResolvedBool,
    /// Cloud metadata.
    pub metadata: ResolvedBool,
    /// Other special-purpose ranges.
    pub special: ResolvedBool,
    /// The company network.
    pub company_network: ResolvedBool,
}

/// The values a workspace gets: its override, else the global value, else Puddle's default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EffectiveSettings {
    /// Guest memory in MiB.
    pub memory: ResolvedNumber,
    /// Guest vCPUs.
    pub cpus: ResolvedNumber,
    /// Local destination toggles.
    pub local_toggles: EffectiveToggles,
    /// Whether suffix rules reach local addresses.
    pub wildcards_reach_local: ResolvedBool,
    /// Reconnection grace in seconds.
    pub reconnection_grace: ResolvedNumber,
    /// Zoom hotkeys.
    pub zoom_hotkeys: ResolvedBool,
    /// Clipboard reads.
    pub clipboard_read: ResolvedClipboardRead,
    /// Whether direct SSH is on.
    pub direct_ssh: ResolvedBool,
    /// Whether logins made inside the workspace are captured.
    pub capture_logins: ResolvedBool,
    /// Whether a credential Puddle did not add raises a warning.
    pub warn_foreign_credentials: ResolvedBool,
    /// The accent colour that marks the workspace.
    pub accent: ResolvedAccent,
    /// What the editor starts with.
    pub editor: EffectiveEditor,
}

/// The editor defaults a workspace gets, each with where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EffectiveEditor {
    /// The colour theme; `null` follows the system colour scheme.
    pub colour_theme: ResolvedText,
    /// The font size in pixels; `null` keeps the editor's own.
    pub font_size: ResolvedOptionalNumber,
    /// The extensions to preinstall.
    pub extensions: ResolvedTextList,
    /// The key bindings text; `null` adds none.
    pub keybindings: ResolvedText,
    /// The custom editor settings text; `null` adds none.
    pub settings: ResolvedText,
}

/// An optional effective text and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedText {
    /// The value, `null` when nothing sets it.
    #[schema(required = true)]
    pub value: Option<String>,
    /// Where it came from.
    pub source: SettingSource,
}

/// An optional effective number and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedOptionalNumber {
    /// The value, `null` when nothing sets it.
    #[schema(required = true)]
    pub value: Option<u32>,
    /// Where it came from.
    pub source: SettingSource,
}

/// An effective list of texts and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResolvedTextList {
    /// The values.
    pub value: Vec<String>,
    /// Where it came from.
    pub source: SettingSource,
}

impl From<settings::EffectiveEditor> for EffectiveEditor {
    fn from(e: settings::EffectiveEditor) -> Self {
        let settings::EffectiveEditor {
            colour_theme,
            font_size,
            extensions,
            keybindings,
            settings,
        } = e;
        Self {
            colour_theme: ResolvedText {
                value: colour_theme.value.map(Into::into),
                source: colour_theme.source.into(),
            },
            font_size: ResolvedOptionalNumber {
                value: font_size.value.map(|s| u32::from(s.get())),
                source: font_size.source.into(),
            },
            extensions: ResolvedTextList {
                value: extensions.value.into_iter().map(Into::into).collect(),
                source: extensions.source.into(),
            },
            keybindings: ResolvedText {
                value: keybindings.value.map(Into::into),
                source: keybindings.source.into(),
            },
            settings: ResolvedText {
                value: settings.value.map(Into::into),
                source: settings.source.into(),
            },
        }
    }
}

impl From<settings::Effective> for EffectiveSettings {
    fn from(e: settings::Effective) -> Self {
        let settings::Effective {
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
        } = e;
        let settings::EffectiveToggles {
            loopback,
            private,
            link_local,
            metadata,
            special,
            company_network,
        } = local_toggles;
        Self {
            memory: ResolvedNumber {
                value: memory.value.get(),
                source: memory.source.into(),
            },
            cpus: ResolvedNumber {
                value: u32::from(cpus.value.get()),
                source: cpus.source.into(),
            },
            local_toggles: EffectiveToggles {
                loopback: rb(loopback),
                private: rb(private),
                link_local: rb(link_local),
                metadata: rb(metadata),
                special: rb(special),
                company_network: rb(company_network),
            },
            wildcards_reach_local: rb(wildcards_reach_local),
            reconnection_grace: ResolvedNumber {
                value: reconnection_grace.value.secs(),
                source: reconnection_grace.source.into(),
            },
            zoom_hotkeys: rb(zoom_hotkeys),
            clipboard_read: ResolvedClipboardRead {
                value: clipboard_read.value.into(),
                source: clipboard_read.source.into(),
            },
            direct_ssh: rb(direct_ssh),
            capture_logins: rb(capture_logins),
            warn_foreign_credentials: rb(warn_foreign_credentials),
            accent: ResolvedAccent {
                value: accent.value.map(Into::into),
                source: accent.source.into(),
            },
            editor: editor.into(),
        }
    }
}

/// The global settings, and what a workspace without overrides gets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GlobalSettingsView {
    /// Defaults for every workspace.
    pub workspace_defaults: SettingsLayer,
    /// VS Code server options.
    pub vscode_server: VsCodeServer,
    /// Preferences for Puddle's window.
    pub ui: UiPrefs,
    /// The tool switches (global only).
    pub tools: GlobalTools,
    /// Whether this build has the managed mise layer at all. When false (the v0.1 build)
    /// the window shows no mise setting and the layer is off whatever `tools.mise` holds.
    pub mise_available: bool,
    /// The limits the user set (global only).
    pub limits: Limits,
    /// What the limits come to on this computer.
    pub effective_limits: EffectiveLimits,
    /// The effective values for a workspace with no overrides.
    pub effective: EffectiveSettings,
    /// Fields in the stored document this Puddle doesn't know (written by a newer one); they
    /// are kept.
    pub unknown_fields: Vec<String>,
    /// Names the values above that a save replaces. Send it back as `revision` in the save: if
    /// another client changed them in between, the save is refused (409 `settings_changed`).
    pub revision: String,
}

/// New global settings. Replaces every value listed here; unknown stored fields are kept.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GlobalSettingsRequest {
    /// Defaults for every workspace. Required, so an empty body never clears them.
    pub workspace_defaults: SettingsLayer,
    /// VS Code server options.
    pub vscode_server: VsCodeServer,
    /// Preferences for Puddle's window.
    pub ui: UiPrefs,
    /// The tool switches.
    pub tools: GlobalTools,
    /// The limits; omitted or `null` falls back to the computer's cores.
    pub limits: Limits,
    /// The `revision` of the settings this save was made from. Required: when it no longer
    /// matches, nothing is written and the answer is 409 `settings_changed`.
    pub revision: String,
}

/// Upper bounds on what a workspace may be given (global only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// The most vCPUs a workspace may have. `null` is the computer's logical cores.
    #[serde(default)]
    #[schema(required = true)]
    pub max_cpus: Option<u8>,
}

/// The limits as they apply on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EffectiveLimits {
    /// The most vCPUs a workspace may have: the set limit, else the logical cores.
    pub max_cpus: u32,
    /// The computer's logical cores.
    pub host_cpus: u32,
    /// The vCPUs a new workspace gets unless it or the global default says otherwise: four, or
    /// half the cores on a small computer.
    pub default_cpus: u32,
}

impl EffectiveLimits {
    /// Builds the wire form from its source values.
    #[must_use]
    pub fn new(global: &settings::GlobalSettings, host_cores: u32) -> Self {
        Self {
            max_cpus: u32::from(global.limits.max_cpus_on(host_cores).get()),
            host_cpus: host_cores,
            default_cpus: u32::from(CpuCount::default_for_host(host_cores).get()),
        }
    }
}

impl GlobalSettingsRequest {
    /// Applies the request to the stored layer.
    ///
    /// # Errors
    /// An invalid-request [`ApiError`] (422) when a value is not valid.
    pub fn apply_to(self, global: &mut settings::GlobalSettings) -> Result<(), ApiError> {
        let Self {
            workspace_defaults,
            vscode_server:
                VsCodeServer {
                    server,
                    telemetry,
                    auto_update,
                },
            ui,
            tools: GlobalTools { mise },
            limits: Limits { max_cpus },
            revision: _,
        } = self;
        global.tools.mise = mise;
        global.limits.max_cpus = max_cpus
            .map(|c| CpuCount::new(u32::from(c)))
            .transpose()
            .map_err(ApiError::invalid)?;
        workspace_defaults.apply_to(&mut global.workspace_defaults)?;
        global.vscode_server.server = server.map(Into::into);
        global.vscode_server.telemetry = telemetry;
        global.vscode_server.auto_update = auto_update;
        ui.apply_to(&mut global.ui)
    }
}

/// Names the sections of the global settings a save replaces, so a save made from a stale read is
/// caught. Consents have their own route and are not part of it.
fn revision_of(global: &settings::GlobalSettings) -> String {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};
    let covered = (
        SettingsLayer::from(&global.workspace_defaults),
        VsCodeServer {
            server: global.vscode_server.server.map(Into::into),
            telemetry: global.vscode_server.telemetry,
            auto_update: global.vscode_server.auto_update,
        },
        UiPrefs::from(&global.ui),
        GlobalTools {
            mise: global.tools.mise,
        },
        Limits {
            max_cpus: global.limits.max_cpus.map(CpuCount::get),
        },
    );
    // Plain fields in a fixed order: the same settings always give the same bytes.
    let bytes = serde_json::to_vec(&covered).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

impl GlobalSettingsRequest {
    /// Whether the save was made from the settings now stored.
    #[must_use]
    pub fn matches(&self, global: &settings::GlobalSettings) -> bool {
        self.revision == revision_of(global)
    }
}

impl GlobalSettingsView {
    /// Builds the wire form from its source values.
    pub fn new(loaded: &settings::Loaded<settings::GlobalSettings>) -> Self {
        let global = &loaded.settings;
        let host_cores = settings::host_cpu_count();
        Self {
            revision: revision_of(global),
            workspace_defaults: (&global.workspace_defaults).into(),
            vscode_server: VsCodeServer {
                server: global.vscode_server.server.map(Into::into),
                telemetry: global.vscode_server.telemetry,
                auto_update: global.vscode_server.auto_update,
            },
            ui: (&global.ui).into(),
            tools: GlobalTools {
                mise: global.tools.mise,
            },
            mise_available: settings::Tools::AVAILABLE,
            limits: Limits {
                max_cpus: global.limits.max_cpus.map(CpuCount::get),
            },
            effective_limits: EffectiveLimits::new(global, host_cores),
            effective: settings::resolve_on_host(global, None, host_cores).into(),
            unknown_fields: loaded.unknown_fields.clone(),
        }
    }
}

/// One workspace's overrides and effective values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceSettingsView {
    /// The workspace.
    pub workspace: WorkspaceId,
    /// Its overrides; `null` inherits.
    pub overrides: SettingsLayer,
    /// Its own tool switches; `null` is the default.
    pub tools: WorkspaceTools,
    /// Its own port switches; `null` is the default.
    pub ports: WorkspacePortSwitches,
    /// What it gets.
    pub effective: EffectiveSettings,
    /// Unknown fields in its stored document (kept).
    pub unknown_fields: Vec<String>,
    /// Names the values above that a save replaces. Send it back as `revision` in the save: if
    /// another client changed them in between, the save is refused (409 `settings_changed`).
    pub revision: String,
}

/// New overrides for one workspace. Replaces every value listed; `null` inherits.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSettingsRequest {
    /// The overrides. Required, so an empty body never clears them.
    pub overrides: SettingsLayer,
    /// Its tool switches.
    #[serde(default)]
    pub tools: WorkspaceTools,
    /// Its port switches.
    #[serde(default)]
    pub ports: WorkspacePortSwitches,
    /// The `revision` of the settings this save was made from. When it no longer matches, nothing
    /// is written and the answer is 409 `settings_changed`. Omit it to replace whatever is stored.
    #[serde(default)]
    pub revision: Option<String>,
}

/// Names the values of a workspace's settings that a save replaces, so a save made from a stale
/// read is caught.
fn workspace_revision_of(workspace: &settings::WorkspaceSettings) -> String {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};
    let covered = (
        SettingsLayer::from(&workspace.overrides),
        WorkspaceTools::from(&workspace.tools),
        WorkspacePortSwitches::from(&workspace.ports),
    );
    let bytes = serde_json::to_vec(&covered).unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

impl WorkspaceSettingsRequest {
    /// Whether the save was made from the settings now stored; a save without a revision always
    /// was.
    #[must_use]
    pub fn matches(&self, workspace: &settings::WorkspaceSettings) -> bool {
        self.revision
            .as_deref()
            .is_none_or(|revision| revision == workspace_revision_of(workspace))
    }
}

impl WorkspaceSettingsView {
    /// Builds the wire form from its source values.
    #[must_use]
    pub fn new(
        workspace: WorkspaceId,
        global: &settings::GlobalSettings,
        loaded: &settings::Loaded<settings::WorkspaceSettings>,
    ) -> Self {
        Self {
            workspace,
            revision: workspace_revision_of(&loaded.settings),
            overrides: SettingsLayer::from(&loaded.settings.overrides),
            tools: (&loaded.settings.tools).into(),
            ports: (&loaded.settings.ports).into(),
            effective: settings::resolve_on_host(
                global,
                Some(&loaded.settings),
                settings::host_cpu_count(),
            )
            .into(),
            unknown_fields: loaded.unknown_fields.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
