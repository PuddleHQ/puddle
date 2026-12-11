// SPDX-License-Identifier: AGPL-3.0-or-later
//! Windows Error Reporting: the per-user list of executables that get no crash dump.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::ErrorReporting::{
    WerAddExcludedApplication, WerRemoveExcludedApplication,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};

use crate::Outcome;

/// The executables of Puddle that hold credentials. WER matches on the file name.
const PUDDLE_EXECUTABLES: [&str; 2] = ["puddle.exe", "puddle-app.exe"];

/// Puddle's executables and this process's own (a renamed copy, a test binary).
pub(crate) fn platform(allow: bool) -> Outcome {
    let mut names: Vec<String> = PUDDLE_EXECUTABLES.iter().map(|&n| n.to_owned()).collect();
    let own = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    if let Some(own) = own.filter(|own| !names.iter().any(|n| n.eq_ignore_ascii_case(own))) {
        names.push(own);
    }
    exclude(&names, allow)
}

/// Adds every name to the current user's WER exclusion list, or removes it again when `allow`.
pub(crate) fn exclude(names: &[String], allow: bool) -> Outcome {
    exclude_with(names, allow, set_excluded)
}

/// [`exclude`] over any setter. Every name is tried even after one fails, so a refused name
/// never leaves the names after it unprotected; the failures are reported together.
fn exclude_with(
    names: &[String],
    allow: bool,
    mut set: impl FnMut(&str, bool) -> Result<(), u32>,
) -> Outcome {
    let failures: Vec<String> = names
        .iter()
        .filter_map(|name| {
            set(name, !allow)
                .err()
                .map(|code| format!("{name}: HRESULT {code:#010x}"))
        })
        .collect();
    if !failures.is_empty() {
        Outcome::Failed(failures.join("; "))
    } else if allow {
        Outcome::Allowed
    } else {
        Outcome::Protected
    }
}

/// One executable name, for the current user only (`bAllUsers` FALSE: no administrator needed).
#[expect(
    unsafe_code,
    reason = "the Windows Error Reporting calls are raw FFI; no safe wrapper exists"
)]
fn set_excluded(name: &str, excluded: bool) -> Result<(), u32> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call; the second
    // argument is FALSE, so the per-user list in HKCU changes, not the machine's. The API
    // documents a limit of `MAX_PATH` characters for a name; the names here are file names of
    // executables, which stay within it.
    let hr = unsafe {
        if excluded {
            WerAddExcludedApplication(wide.as_ptr(), 0)
        } else {
            WerRemoveExcludedApplication(wide.as_ptr(), 0)
        }
    };
    if hr >= 0 || (!excluded && !is_listed(&wide)) {
        Ok(())
    } else {
        // An HRESULT's bits, shown as hex.
        Err(u32::from_ne_bytes(hr.to_ne_bytes()))
    }
}

/// The per-user list WER keeps (the key `WerAddExcludedApplication` writes), as a NUL-terminated UTF-16 path.
const LIST_KEY: &str = r"Software\Microsoft\Windows\Windows Error Reporting\ExcludedApplications";

/// Whether the current user's WER exclusion list may hold `wide_name` (NUL-terminated UTF-16):
/// false only when the registry says the key or the value does not exist.
///
/// `WerRemoveExcludedApplication` does not return success for a name that is not listed: on a
/// windows-2025 runner it returned `HRESULT 0x8007006d` (`ERROR_BROKEN_PIPE`, an unrelated
/// code) for a never-listed name, a name already removed and a deleted list key alike, and
/// `0x800700bb` in another run of the same call. The code says nothing about the cause, so
/// a failed removal is judged by the list itself: a name that is not in it is what the
/// caller asked for.
#[expect(
    unsafe_code,
    reason = "the registry calls are raw FFI; no safe wrapper exists"
)]
fn is_listed(wide_name: &[u16]) -> bool {
    let key: Vec<u16> = LIST_KEY.encode_utf16().chain([0]).collect();
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: `key` is NUL-terminated UTF-16 that outlives the call, and `handle` is a valid
    // out-pointer; the handle is closed below once it was opened.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            0,
            KEY_READ,
            &raw mut handle,
        )
    };
    if opened != ERROR_SUCCESS {
        // Only a missing key proves the name is not listed; any other refusal proves nothing.
        return opened != ERROR_FILE_NOT_FOUND;
    }
    // SAFETY: `handle` is open, `wide_name` is NUL-terminated UTF-16, and the null data and
    // size pointers ask only whether the value exists.
    let status = unsafe {
        RegQueryValueExW(
            handle,
            wide_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: `handle` was opened above and is not used again.
    unsafe { RegCloseKey(handle) };
    status != ERROR_FILE_NOT_FOUND
}

#[cfg(test)]
mod tests;
