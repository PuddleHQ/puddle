// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sending an HTTP/1.1 request while the guest's body is pumped into it.

use super::{Abort, AsyncBufReadExt, Bytes, ProxyConfig, SendRequest, UpBody, http, io, pin, pump};

/// Polls the guest's read side for as long as it is dropped. A yamux stream only learns that
/// the peer opened its window again by being read, so a writer that is stuck on a full window
/// while nobody reads (the guest is waiting for the response) never wakes: a download of more
/// than one window would stall. Anything the guest does send stays buffered for the next request.
pub(crate) async fn keep_reading<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::convert::Infallible {
    // An empty read is the guest closing its side: the response may still go out.
    let _ = reader.fill_buf().await;
    std::future::pending().await
}

/// Sends `request` while pumping the guest's body into it. `None` as the first answer: the
/// upstream did not answer in time. The second is the pump's result, if it finished.
pub(crate) async fn send_and_pump<R>(
    sender: &mut SendRequest<UpBody>,
    reader: &mut R,
    request: ::http::Request<UpBody>,
    (body, tx, abort): (http::Body, tokio::sync::mpsc::Sender<Bytes>, Abort),
    config: &ProxyConfig,
) -> (
    Option<Result<::http::Response<hyper::body::Incoming>, hyper::Error>>,
    Option<io::Result<()>>,
)
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    let has_body = !matches!(body, http::Body::None | http::Body::Length(0));
    let sending = sender.send_request(request);
    let mut sending = pin!(sending);
    let pump_fut = async move {
        if has_body {
            pump(reader, body, tx, config.body_idle_timeout).await
        } else {
            drop(tx);
            Ok(())
        }
    };
    let mut pump_fut = pin!(pump_fut);
    let mut pumped: Option<io::Result<()>> = None;
    // The upstream's clock for the response head starts once the whole request is sent.
    let mut deadline =
        (!has_body).then(|| Box::pin(tokio::time::sleep(config.upstream_head_timeout)));
    let sent = loop {
        tokio::select! {
            result = &mut pump_fut, if pumped.is_none() => {
                if result.is_err() {
                    // Never let the upstream mistake a cut-off body for a complete one.
                    abort.abort();
                } else {
                    deadline = Some(Box::pin(tokio::time::sleep(config.upstream_head_timeout)));
                }
                pumped = Some(result);
            }
            result = &mut sending => break Some(result),
            () = async {
                match deadline.as_mut() {
                    Some(sleep) => sleep.await,
                    None => std::future::pending().await,
                }
            } => break None,
        }
    };
    if !matches!(pumped, Some(Ok(()))) {
        // The response came before the body was in, or the body failed: cut the upload off so
        // the upstream sees a failed request, before the sender goes away.
        abort.abort();
    }
    (sent, pumped)
}

pub(crate) fn short(err: &hyper::Error) -> String {
    use std::error::Error as _;
    err.source()
        .map_or_else(|| err.to_string(), ToString::to_string)
}
