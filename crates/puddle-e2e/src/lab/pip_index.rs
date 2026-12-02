// SPDX-License-Identifier: AGPL-3.0-or-later
//! A fake Python package index for [`WebHost`](super::WebHost): the "simple" page of one project
//! and the one wheel it links to, so a test can have `pip download` fetch a package without a
//! public index being up. Test code only.

use std::sync::Arc;

use super::{Responder, WebAnswer};

/// The version the fake wheel carries.
const VERSION: &str = "1.0.0";

/// The wheel's file name.
pub(super) fn wheel_name(project: &str) -> String {
    format!("{}-{VERSION}-py3-none-any.whl", project.replace('-', "_"))
}

/// The CRC-32 of `data` (the zip format's checksum).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// A zip archive holding `files` stored uncompressed (a wheel is one).
pub(super) fn zip_stored(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let offset = u32::try_from(out.len()).unwrap();
        let (crc, size, name_len) = (
            crc32(data),
            u32::try_from(data.len()).unwrap(),
            u16::try_from(name.len()).unwrap(),
        );
        let header = |out: &mut Vec<u8>, signature: u32, central: bool| {
            out.extend(signature.to_le_bytes());
            if central {
                out.extend(20u16.to_le_bytes()); // made by
            }
            out.extend(20u16.to_le_bytes()); // needed to extract
            out.extend(0u16.to_le_bytes()); // flags
            out.extend(0u16.to_le_bytes()); // stored
            out.extend(0u16.to_le_bytes()); // time
            out.extend(0x21u16.to_le_bytes()); // date: 1980-01-01
            out.extend(crc.to_le_bytes());
            out.extend(size.to_le_bytes()); // compressed
            out.extend(size.to_le_bytes()); // uncompressed
            out.extend(name_len.to_le_bytes());
            out.extend(0u16.to_le_bytes()); // extra
        };
        header(&mut out, 0x0403_4b50, false);
        out.extend(name.as_bytes());
        out.extend(data);
        header(&mut directory, 0x0201_4b50, true);
        directory.extend(0u16.to_le_bytes()); // comment
        directory.extend(0u16.to_le_bytes()); // disk
        directory.extend(0u16.to_le_bytes()); // internal attributes
        directory.extend(0u32.to_le_bytes()); // external attributes
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let (start, size) = (
        u32::try_from(out.len()).unwrap(),
        u32::try_from(directory.len()).unwrap(),
    );
    let count = u16::try_from(files.len()).unwrap();
    out.extend(directory);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]); // disk numbers
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment
    out
}

/// The wheel of `project`: a package of that name with one module, and the metadata `pip` reads.
pub(super) fn wheel(project: &str) -> Vec<u8> {
    wheel_with_data(project, 0)
}

/// [`wheel`] with a data file of `data_bytes` bytes of a counter pattern (none when 0), for a
/// download that takes more than one round trip.
fn wheel_with_data(project: &str, data_bytes: usize) -> Vec<u8> {
    let module = project.replace('-', "_");
    let dist_info = format!("{module}-{VERSION}.dist-info");
    let mut files = vec![
        (
            format!("{module}/__init__.py"),
            b"MARKER = 'fake index'\n".to_vec(),
        ),
        (
            format!("{dist_info}/METADATA"),
            format!("Metadata-Version: 2.1\nName: {project}\nVersion: {VERSION}\n").into_bytes(),
        ),
        (
            format!("{dist_info}/WHEEL"),
            b"Wheel-Version: 1.0\nGenerator: lab\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
                .to_vec(),
        ),
    ];
    if data_bytes > 0 {
        #[expect(clippy::cast_possible_truncation, reason = "a repeating byte pattern")]
        let data = (0..data_bytes)
            .map(|i| (i.wrapping_mul(31) >> 3) as u8)
            .collect();
        files.push((format!("{module}/data.bin"), data));
    }
    // `pip install` reads the list of files to record the install; entries need no hashes.
    let record: String = files
        .iter()
        .map(|(name, _)| format!("{name},,\n"))
        .chain([format!("{dist_info}/RECORD,,\n")])
        .collect();
    files.push((format!("{dist_info}/RECORD"), record.into_bytes()));
    zip_stored(&files)
}

/// The answers of a package index for one `project`: `/simple/<project>/` lists the wheel and
/// `/files/<wheel>` serves it. Every other request gets the website's default answer, and a site
/// that is not `host` is left alone.
#[must_use]
pub fn pip_index(host: &'static str, project: &'static str) -> Responder {
    pip_index_with_data(host, project, 0)
}

/// [`pip_index`] whose wheel also carries `data_bytes` bytes of data (see [`wheel_with_data`]).
#[must_use]
pub fn pip_index_with_data(
    host: &'static str,
    project: &'static str,
    data_bytes: usize,
) -> Responder {
    let wheel_name = wheel_name(project);
    let wheel = wheel_with_data(project, data_bytes);
    Arc::new(move |seen| {
        let on_host = seen
            .headers_named("host")
            .first()
            .is_some_and(|h| h.split(':').next() == Some(host));
        if !on_host {
            return None;
        }
        let path = seen.target.split('?').next().unwrap_or_default();
        if path == format!("/simple/{project}/") {
            Some(WebAnswer {
                status: 200,
                content_type: "text/html",
                body: format!(
                    "<!DOCTYPE html><html><body><a href=\"/files/{wheel_name}\">{wheel_name}</a></body></html>\n"
                )
                .into_bytes(),
            })
        } else if path == format!("/files/{wheel_name}") {
            Some(WebAnswer {
                status: 200,
                content_type: "application/octet-stream",
                body: wheel.clone(),
            })
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests;
