// SPDX-License-Identifier: AGPL-3.0-or-later
//! The forms a value is looked for in: percent-encoded, JSON-escaped, base64 at each alignment.

use super::*;

/// One way to write a value down.
pub(super) type Encoding<'a> = &'a dyn Fn(&str) -> Zeroizing<Vec<u8>>;

/// Every form of `real` looked for, each with `stand_in` in the same form.
pub(super) fn forms(real: &str, stand_in: &str) -> Vec<(Zeroizing<Vec<u8>>, Vec<u8>)> {
    let encodings: [Encoding<'_>; 15] = [
        &|text| Zeroizing::new(text.as_bytes().to_vec()),
        &|text| percent(text, Hex::Upper, Space::Percent),
        &|text| percent(text, Hex::Lower, Space::Percent),
        &|text| percent(text, Hex::Upper, Space::Plus),
        &|text| encoded(text, keeps_in_path),
        &|text| encoded(text, keeps_in_query),
        &|text| json(text, Json::default()),
        &|text| {
            json(
                text,
                Json {
                    slash: true,
                    ..Json::default()
                },
            )
        },
        &|text| {
            json(
                text,
                Json {
                    ascii: true,
                    ..Json::default()
                },
            )
        },
        &|text| {
            json(
                text,
                Json {
                    html: true,
                    ..Json::default()
                },
            )
        },
        &|text| {
            json(
                text,
                Json {
                    slash: true,
                    ascii: true,
                    html: true,
                },
            )
        },
        &|text| Zeroizing::new(STANDARD.encode(text).into_bytes()),
        &|text| Zeroizing::new(STANDARD_NO_PAD.encode(text).into_bytes()),
        &|text| Zeroizing::new(URL_SAFE.encode(text).into_bytes()),
        &|text| Zeroizing::new(URL_SAFE_NO_PAD.encode(text).into_bytes()),
    ];
    let mut out: Vec<(Zeroizing<Vec<u8>>, Vec<u8>)> = Vec::new();
    for encode in encodings {
        let find = encode(real);
        if !out.iter().any(|(known, _)| *known == find) {
            out.push((find, encode(stand_in).to_vec()));
        }
    }
    out
}

/// The case of the hex digits in a percent escape.
#[derive(Clone, Copy)]
pub(super) enum Hex {
    Upper,
    Lower,
}

/// How a space is written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Space {
    /// `%20`.
    Percent,
    /// `+` (a form).
    Plus,
}

/// `text` percent-encoded as a whole URL component: every byte but the unreserved ones escaped,
/// in the case `case` of hex, a space as `+` for a form.
pub(super) fn percent(text: &str, case: Hex, space: Space) -> Zeroizing<Vec<u8>> {
    let hex: &[u8; 16] = match case {
        Hex::Lower => b"0123456789abcdef",
        Hex::Upper => b"0123456789ABCDEF",
    };
    let mut out = Zeroizing::new(Vec::with_capacity(text.len() * 3));
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte);
        } else if space == Space::Plus && byte == b' ' {
            out.push(b'+');
        } else {
            out.extend_from_slice(&[
                b'%',
                hex.get(usize::from(byte >> 4)).copied().unwrap_or(b'0'),
                hex.get(usize::from(byte & 0xf)).copied().unwrap_or(b'0'),
            ]);
        }
    }
    out
}

/// How a JSON encoder escapes a string beyond what it must.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Json {
    /// `/` as `\/` (PHP, some Java encoders).
    pub(super) slash: bool,
    /// Everything outside ASCII as `\uXXXX` (Python's default).
    pub(super) ascii: bool,
    /// `<`, `>` and `&` as `<`, `>` and `&` (Go's default).
    pub(super) html: bool,
}

/// `text` as it appears inside a JSON string written with `style`.
pub(super) fn json(text: &str, style: Json) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(String::with_capacity(text.len() + 8));
    let unit = |code: u16, out: &mut String| {
        use std::fmt::Write as _;
        // writing into a `String` cannot fail
        let _ = write!(out, "\\u{code:04x}");
    };
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if style.slash => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' if style.html => unit(ch as u16, &mut out),
            c if (c as u32) < 0x20 => unit(c as u16, &mut out),
            c if style.ascii && !c.is_ascii() => {
                let mut units = [0_u16; 2];
                for code in c.encode_utf16(&mut units) {
                    unit(*code, &mut out);
                }
            }
            c => out.push(c),
        }
    }
    Zeroizing::new(out.as_bytes().to_vec())
}

/// The base64 characters that only `real` decides when it sits inside longer base64 text, at
/// each of the three byte alignments and in both alphabets.
pub(super) fn base64_cores(real: &str) -> Vec<Zeroizing<Vec<u8>>> {
    let bytes = real.as_bytes();
    if bytes.len() < MIN_CORE_VALUE {
        return Vec::new();
    }
    let mut cores = Vec::new();
    for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
        for lead in 0..3_usize {
            let mut input = Zeroizing::new(vec![0_u8; lead]);
            input.extend_from_slice(bytes);
            input.extend_from_slice(&[0, 0]);
            let text = Zeroizing::new(engine.encode(&*input).into_bytes());
            // Character i holds bits 6i..6i+6; it is the value's own when they all are.
            let first = (8 * lead).div_ceil(6);
            let end = 8 * (lead + bytes.len()) / 6;
            if let Some(core) = text.get(first..end) {
                cores.push(Zeroizing::new(core.to_vec()));
            }
        }
    }
    cores
}
