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
        if minimized || physical.0 == 0 || physical.1 == 0 || !(scale > 0.0) {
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
mod tests {
    use super::*;

    fn size(width: f64, height: f64, maximized: bool) -> EditorSize {
        EditorSize {
            width,
            height,
            maximized,
        }
    }

    #[test]
    fn a_window_never_resized_opens_at_1400_by_900_not_maximized() {
        assert_eq!(EditorSize::default(), size(1400.0, 900.0, false));
        assert_eq!(DEFAULT_SIZE, (1400.0, 900.0));
    }

    #[test]
    fn the_size_file_sits_beside_the_workspaces_data_folders() {
        assert_eq!(
            file_for(Path::new("/data/webview/demo")),
            PathBuf::from("/data/webview/editor-window.json")
        );
        assert_eq!(
            file_for(Path::new("/")),
            PathBuf::from("/editor-window.json")
        );
    }

    #[test]
    fn a_saved_size_reads_back_exactly() {
        let saved = size(1024.0, 768.0, true);
        assert_eq!(EditorSize::parse(&saved.render()), Some(saved));
        assert_eq!(
            EditorSize::parse(r#"{"width":800,"height":600,"maximized":false}"#),
            Some(size(800.0, 600.0, false))
        );
    }

    #[test]
    fn text_that_is_not_a_size_reads_as_none() {
        for text in [
            "",
            "{",
            "[]",
            r#"{"width":800,"height":600}"#,
            r#"{"width":800,"maximized":false}"#,
            r#"{"height":600,"maximized":false}"#,
            r#"{"width":0,"height":600,"maximized":false}"#,
            r#"{"width":800,"height":-1,"maximized":false}"#,
            r#"{"width":"800","height":600,"maximized":false}"#,
            r#"{"width":800,"height":600,"maximized":"yes"}"#,
        ] {
            assert_eq!(EditorSize::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_size_larger_than_the_monitor_opens_at_the_monitor_size() {
        let fitted = size(3000.0, 2000.0, false).fitted(Some((1920.0, 1040.0)));
        assert_eq!(fitted, size(1920.0, 1040.0, false));
    }

    #[test]
    fn each_side_is_fitted_on_its_own_and_the_flag_is_kept() {
        assert_eq!(
            size(3000.0, 700.0, true).fitted(Some((1920.0, 1040.0))),
            size(1920.0, 700.0, true)
        );
        assert_eq!(
            size(1000.0, 2000.0, false).fitted(Some((1920.0, 1040.0))),
            size(1000.0, 1040.0, false)
        );
    }

    #[test]
    fn a_size_that_fits_the_monitor_is_not_changed() {
        let kept = size(1100.0, 650.0, false);
        assert_eq!(kept.fitted(Some((1920.0, 1040.0))), kept);
        assert_eq!(kept.fitted(None), kept);
    }

    #[test]
    fn a_tiny_size_opens_at_the_smallest_size_and_a_tiny_monitor_wins() {
        assert_eq!(
            size(10.0, 20.0, false).fitted(None),
            size(400.0, 300.0, false)
        );
        assert_eq!(
            size(10.0, 20.0, false).fitted(Some((1920.0, 1040.0))),
            size(400.0, 300.0, false)
        );
        assert_eq!(
            size(900.0, 900.0, false).fitted(Some((320.0, 240.0))),
            size(320.0, 240.0, false)
        );
    }

    #[test]
    fn a_resize_keeps_the_logical_size() {
        let start = size(1400.0, 900.0, false);
        assert_eq!(
            start.after_resize((2000, 1500), 2.0, false, false),
            size(1000.0, 750.0, false)
        );
        assert_eq!(
            start.after_resize((1001, 701), 1.0, false, false),
            size(1001.0, 701.0, false)
        );
    }

    #[test]
    fn maximizing_keeps_the_size_from_before_and_sets_the_flag() {
        let before = size(1000.0, 750.0, false);
        assert_eq!(
            before.after_resize((1920, 1040), 1.0, true, false),
            size(1000.0, 750.0, true)
        );
    }

    #[test]
    fn restoring_after_maximized_takes_the_new_size_and_clears_the_flag() {
        let maximized = size(1000.0, 750.0, true);
        assert_eq!(
            maximized.after_resize((1200, 800), 1.0, false, false),
            size(1200.0, 800.0, false)
        );
    }

    #[test]
    fn a_minimized_window_or_a_stub_size_changes_nothing() {
        let kept = size(1000.0, 750.0, true);
        assert_eq!(kept.after_resize((160, 28), 1.0, false, true), kept);
        assert_eq!(kept.after_resize((0, 600), 1.0, false, false), kept);
        assert_eq!(kept.after_resize((800, 0), 1.0, false, false), kept);
        assert_eq!(kept.after_resize((800, 600), 0.0, false, false), kept);
        assert_eq!(kept.after_resize((800, 600), -1.0, false, false), kept);
    }

    #[test]
    fn a_size_saved_is_the_one_loaded() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("nested").join(FILE_NAME);
        let saved = size(1111.0, 777.0, true);
        save(&file, &saved).unwrap();
        assert_eq!(load(&file), saved);
        assert!(!file.with_extension("json.part").exists());
        let newer = size(900.0, 600.0, false);
        save(&file, &newer).unwrap();
        assert_eq!(load(&file), newer);
    }

    #[test]
    fn no_file_or_a_damaged_one_loads_the_default() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE_NAME);
        assert_eq!(load(&file), EditorSize::default());
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(load(&file), EditorSize::default());
    }

    #[test]
    fn a_size_that_cannot_be_written_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let blocker = folder.path().join("blocker");
        std::fs::write(&blocker, "").unwrap();
        assert!(save(&blocker.join(FILE_NAME), &EditorSize::default()).is_err());
    }
}
