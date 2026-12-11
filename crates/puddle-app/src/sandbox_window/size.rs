// SPDX-License-Identifier: AGPL-3.0-or-later
//! The size every editor window opens at: one shared size and maximized state, the one the last
//! resized or closed editor window had. The place is not kept (it would follow a workspace that
//! may be gone, and the OS chooses it).

use std::path::{Path, PathBuf};

/// The size of an editor window that has never been resized, in logical pixels.
pub const DEFAULT_SIZE: (f64, f64) = (1400.0, 900.0);
/// The smallest size a saved size is read back as, so a stray tiny window is not kept.
pub const MIN_SIZE: (f64, f64) = (400.0, 300.0);
/// The name of the file the size is kept in, beside the workspaces' webview data folders.
const FILE_NAME: &str = "editor-window.json";

/// The size and maximized state of an editor window, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorSize {
    /// The window's inner width.
    pub width: f64,
    /// The window's inner height.
    pub height: f64,
    /// Whether the window was maximized. `width` and `height` are then the size it had before.
    pub maximized: bool,
}

impl Default for EditorSize {
    fn default() -> Self {
        Self {
            width: DEFAULT_SIZE.0,
            height: DEFAULT_SIZE.1,
            maximized: false,
        }
    }
}

/// The file that keeps the size, given one workspace's webview data folder.
#[must_use]
pub fn file_for(data_folder: &Path) -> PathBuf {
    data_folder.parent().unwrap_or(data_folder).join(FILE_NAME)
}

impl EditorSize {
    /// Reads a saved size; `None` when the text is not one (a damaged file, a size that is not a
    /// positive number, an unknown shape).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let dimension = |key: &str| {
            value
                .get(key)?
                .as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
        };
        Some(Self {
            width: dimension("width")?,
            height: dimension("height")?,
            maximized: value.get("maximized")?.as_bool()?,
        })
    }

    /// The text [`Self::parse`] reads back.
    #[must_use]
    pub fn render(&self) -> String {
        serde_json::json!({
            "width": self.width,
            "height": self.height,
            "maximized": self.maximized,
        })
        .to_string()
    }

    /// The size to open a window at on a monitor with `work_area` (logical pixels, `None` when
    /// the system names none): never smaller than [`MIN_SIZE`], never larger than the monitor.
    #[must_use]
    pub fn fitted(self, work_area: Option<(f64, f64)>) -> Self {
        let Some((screen_width, screen_height)) = work_area else {
            return Self {
                width: self.width.max(MIN_SIZE.0),
                height: self.height.max(MIN_SIZE.1),
                ..self
            };
        };
        Self {
            width: self.width.max(MIN_SIZE.0).min(screen_width),
            height: self.height.max(MIN_SIZE.1).min(screen_height),
            ..self
        }
    }

    /// What a window's resize says about the size to keep: `physical` pixels at `scale`. A
    /// minimized window (the system reports no size or a stub) changes nothing, and a maximized
    /// one keeps the size it had before and only sets the flag.
    #[must_use]
    pub fn after_resize(
        self,
        physical: (u32, u32),
        scale: f64,
        maximized: bool,
        minimized: bool,
    ) -> Self {
        if minimized || physical.0 == 0 || physical.1 == 0 || scale.is_nan() || scale <= 0.0 {
            return self;
        }
        if maximized {
            return Self {
                maximized: true,
                ..self
            };
        }
        Self {
            width: (f64::from(physical.0) / scale).round(),
            height: (f64::from(physical.1) / scale).round(),
            maximized: false,
        }
    }
}

/// The saved size, or the default when there is none or it cannot be read.
#[must_use]
pub fn load(file: &Path) -> EditorSize {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| EditorSize::parse(&text))
        .unwrap_or_default()
}

/// Keeps `size` in `file`. The write goes to a sibling first, so a crash leaves the old size.
///
/// # Errors
///
/// When the folder or file cannot be written.
pub fn save(file: &Path, size: &EditorSize) -> std::io::Result<()> {
    let staging = file.with_extension("json.part");
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&staging, size.render())?;
    std::fs::rename(&staging, file)
}

#[cfg(test)]
mod tests;
