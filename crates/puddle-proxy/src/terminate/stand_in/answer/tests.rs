// SPDX-License-Identifier: AGPL-3.0-or-later

use http_body_util::BodyExt as _;
use proptest::prelude::*;

use super::forms::{Json, json};
use super::*;
use crate::terminate::inject::SecretValue;
use crate::terminate::set::TerminationSet;
use crate::terminate::stand_in::{Placement, StandIn, StandInOrigin};

const GH: &str = "puddle-secret-GH_TOKEN-00112233445566778899aabbccddeeff";
const REAL_GH: &str = "ghp_realRealReal1111";
/// A real value with characters every encoding changes.
const ODD: &str = "puddle-secret-ODD-ffeeddccbbaa99887766554433221100";
const REAL_ODD: &str = "a/b c+d\"e\\f<g>&é=k";
/// A captured login: the stand-in has the token's length and alphabet.
const LOGIN: &str = "gho_StandInStandInStandInStandIn1234";
const REAL_LOGIN: &str = "gho_RealTokenRealTokenRealTokenR5678";

fn host(name: &str) -> Host {
    Host::parse_normalised(name).unwrap()
}

fn entry(origin: StandInOrigin, name: &str, text: &str, real: &str, hosts: &[&str]) -> StandIn {
    StandIn::new(
        origin,
        name,
        text,
        SecretValue::new(real),
        TerminationSet::parse(hosts.iter().copied()).unwrap(),
    )
    .unwrap()
}

fn registry() -> StandIns {
    let registry = StandIns::new();
    for (name, text, real, hosts) in [
        ("GH_TOKEN", GH, REAL_GH, &["api.github.com"][..]),
        (
            "ODD",
            ODD,
            REAL_ODD,
            &["api.github.com", "odd.example.com"][..],
        ),
    ] {
        registry
            .insert(entry(StandInOrigin::Secret, name, text, real, hosts))
            .unwrap();
    }
    registry
}

fn scrubber() -> Arc<Scrubber> {
    registry().answer_scrubber(&host("api.github.com")).unwrap()
}

/// What the guest gets of `pieces`, fed one at a time as a body's frames are.
fn stream(scrubber: &Scrubber, pieces: &[&[u8]]) -> Result<Vec<u8>, Withheld> {
    let notes = ScrubNotes::default();
    let mut held = Vec::new();
    let mut out = Vec::new();
    for piece in pieces {
        held.extend_from_slice(piece);
        let used = scrubber.run(&held, false, &mut out, &notes)?;
        held.drain(..used);
    }
    let used = scrubber.run(&held, true, &mut out, &notes)?;
    assert_eq!(used, held.len(), "the end flushes everything");
    Ok(out)
}

fn whole(scrubber: &Scrubber, input: &[u8]) -> Vec<u8> {
    stream(scrubber, &[input]).unwrap()
}

/// `text` as two hex digits per byte, in upper or lower case.
fn hex(text: &str, upper: bool) -> String {
    text.bytes()
        .map(|b| {
            if upper {
                format!("{b:02X}")
            } else {
                format!("{b:02x}")
            }
        })
        .collect::<Vec<_>>()
        .concat()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn brotli_pack(data: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    {
        let mut encoder = brotli::CompressorWriter::new(&mut packed, 4096, 5, 22);
        encoder.write_all(data).unwrap();
    }
    packed
}

fn raw_deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// `{"echo":"Bearer ghp_realRealReal1111 done"}` compressed with Brotli (Python's `brotli`).
const BROTLI: [u8; 47] = [
    27, 42, 0, 248, 69, 221, 150, 234, 89, 104, 171, 143, 134, 104, 40, 114, 100, 248, 32, 40, 175,
    98, 74, 162, 74, 69, 5, 128, 40, 255, 65, 51, 15, 28, 77, 81, 42, 91, 121, 71, 41, 118, 23, 73,
    90, 225, 3,
];

async fn answer(
    encoding: Option<&str>,
    body: Vec<u8>,
    no_body: bool,
) -> Result<(HeaderMap, Result<Vec<u8>, String>), NotScrubbed> {
    answer_lines(encoding.as_slice(), body, no_body).await
}

/// An answer with one `Content-Encoding` header line per entry of `encodings`.
async fn answer_lines(
    encodings: &[&str],
    body: Vec<u8>,
    no_body: bool,
) -> Result<(HeaderMap, Result<Vec<u8>, String>), NotScrubbed> {
    let mut builder = Response::builder().header("content-length", body.len());
    for encoding in encodings {
        builder = builder.header("content-encoding", *encoding);
    }
    let response = builder
        .body(AnswerBody::Buffered(Some(Bytes::from(body))))
        .unwrap();
    let notes = Arc::new(ScrubNotes::default());
    let scrubbed = scrub_answer(
        &registry(),
        response,
        &host("api.github.com"),
        no_body,
        &notes,
        Duration::from_secs(5),
    )
    .await?;
    let (parts, body) = scrubbed.into_parts();
    let collected = body
        .collect()
        .await
        .map(|all| all.to_bytes().to_vec())
        .map_err(|err| err.to_string());
    Ok((parts.headers, collected))
}

/// An answer with `status` from `registry`'s host, the body buffered.
async fn answered(
    registry: &StandIns,
    status: u16,
    encoding: Option<&str>,
    body: Vec<u8>,
) -> Response<AnswerBody> {
    let mut builder = Response::builder()
        .status(status)
        .header("content-length", body.len());
    if let Some(encoding) = encoding {
        builder = builder.header("content-encoding", encoding);
    }
    let response = builder
        .body(AnswerBody::Buffered(Some(Bytes::from(body))))
        .unwrap();
    scrub_answer(
        registry,
        response,
        &host("api.github.com"),
        false,
        &Arc::new(ScrubNotes::default()),
        Duration::from_secs(5),
    )
    .await
    .unwrap_or_else(|_| panic!("not scrubbed"))
}

mod codings;
mod forms_and_registry;
mod limits_and_bombs;
mod pieces_and_cache;
mod refresh_and_ranges;
