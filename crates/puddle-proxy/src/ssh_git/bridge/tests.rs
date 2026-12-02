// SPDX-License-Identifier: AGPL-3.0-or-later
//! The bridge against a recording smart-HTTP host: which requests a session turns into, with
//! which bodies and headers, and what the guest reads back.

use std::collections::VecDeque;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::StreamBody;
use puddle_types::Host;

use std::pin::Pin;
use std::task::{Context, Poll};

use super::*;

/// A request as the host got it.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// What the host answers next.
enum Reply {
    Ok(&'static [u8]),
    Status(StatusCode, &'static str),
    /// A `200` whose body breaks off after these bytes.
    Broken(&'static [u8]),
    Fail(&'static str),
}

#[derive(Default)]
struct Host2 {
    seen: Vec<Seen>,
    replies: VecDeque<Reply>,
}

impl Host2 {
    fn answering(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            seen: Vec::new(),
            replies: replies.into_iter().collect(),
        }
    }

    fn bodies(&self) -> Vec<String> {
        self.seen
            .iter()
            .map(|s| String::from_utf8_lossy(&s.body).into_owned())
            .collect()
    }

    fn targets(&self) -> Vec<String> {
        self.seen
            .iter()
            .map(|s| format!("{} {}", s.method, s.target))
            .collect()
    }
}

impl SmartHttp for Host2 {
    fn send(
        &mut self,
        request: http::Request<UpBody>,
    ) -> BoxFuture<'_, Result<http::Response<UpBody>, GitSshFailure>> {
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let body = body.collect().await.unwrap().to_bytes().to_vec();
            self.seen.push(Seen {
                method: parts.method.to_string(),
                target: parts.uri.to_string(),
                headers: parts
                    .headers
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.to_str().unwrap().to_owned()))
                    .collect(),
                body,
            });
            let reply = self.replies.pop_front().expect("a reply for every request");
            let (status, body): (StatusCode, UpBody) = match reply {
                Reply::Ok(bytes) => (StatusCode::OK, bytes_body(Bytes::from_static(bytes))),
                Reply::Status(status, text) => {
                    (status, bytes_body(Bytes::from_static(text.as_bytes())))
                }
                Reply::Broken(bytes) => {
                    let frames: Vec<Result<http_body::Frame<Bytes>, BoxError>> = vec![
                        Ok(http_body::Frame::data(Bytes::from_static(bytes))),
                        Err("connection reset".into()),
                    ];
                    (
                        StatusCode::OK,
                        StreamBody::new(futures_util::stream::iter(frames)).boxed_unsync(),
                    )
                }
                Reply::Fail(message) => return Err(GitSshFailure::new(message)),
            };
            Ok(http::Response::builder().status(status).body(body).unwrap())
        })
    }
}

fn command(service: GitService, protocol: Option<&str>) -> GitSshCommand {
    GitSshCommand {
        host: Host::parse_normalised("bound.test").unwrap(),
        service,
        path: "/acme/web.git".to_owned(),
        git_protocol: protocol.map(str::to_owned),
        binding_id: None,
    }
}

const ADVERT_V0: &[u8] =
    b"001e# service=git-upload-pack\n0000003f1111111111111111111111111111111111111111 refs/heads/main\n0000";
const ADVERT_V0_SSH: &str = "003f1111111111111111111111111111111111111111 refs/heads/main\n0000";

/// Runs the bridge with `input` from the guest (then the end of input) and returns what the guest
/// read and the result.
async fn session(
    host: &mut Host2,
    command: &GitSshCommand,
    input: &[u8],
) -> (String, Result<(), GitSshFailure>) {
    let (mut guest, mut ours) = tokio::io::duplex(input.len().max(1 << 20));
    guest.write_all(input).await.unwrap();
    guest.shutdown().await.unwrap();
    let result = carry(host, command, &mut ours).await;
    drop(ours);
    let mut out = Vec::new();
    guest.read_to_end(&mut out).await.unwrap();
    (String::from_utf8_lossy(&out).into_owned(), result)
}


const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";
const ZERO: &str = "0000000000000000000000000000000000000000";

fn pkt(text: &str) -> String {
    format!("{:04x}{text}", text.len() + 4)
}

const ADVERT_PUSH: &[u8] = b"001f# service=git-receive-pack\n0000003f1111111111111111111111111111111111111111 refs/heads/main\n0000";

mod v2_and_v0;
mod push;
mod refusals_and_breaks;
mod limits;
