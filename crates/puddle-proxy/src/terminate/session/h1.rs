// SPDX-License-Identifier: AGPL-3.0-or-later
//! The HTTP/1.1 request loop of a terminated connection.

use super::*;

/// Whether a connection goes on after a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flow {
    Continue,
    /// End the connection cleanly (a TLS close).
    Close,
    /// End it without a clean close: the response, if any, is incomplete.
    Abort,
}

pub(super) struct Conn<'a, R, W> {
    pub(super) cx: &'a Context,
    pub(super) reader: Lookahead<R>,
    pub(super) writer: W,
    pub(super) upstream: Option<H1Conn>,
    /// Why the real server could not be used at the handshake; answered by the first request.
    pub(super) deferred: Option<Refusal>,
    pub(super) outcome: SharedOutcome,
    /// What the scrub of the answers did; it is part of the outcome whenever that is read.
    pub(super) scrubbed: Arc<ScrubNotes>,
    /// The tokens the answers held that Puddle does not hold; they join the outcome too.
    pub(super) unknown_tokens: Arc<AnswerReport>,
    pub(super) first: bool,
    /// Whether the guest may still be sending the request being answered (its head is unread,
    /// or its body is not all read): a refusal then reads the rest out before the stream is let
    /// go.
    pub(super) guest_sending: bool,
}

impl<R, W> Conn<'_, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    pub(super) async fn serve(&mut self) {
        loop {
            match self.one_request().await {
                Flow::Continue => {}
                Flow::Close => {
                    if let Err(err) = self.writer.shutdown().await {
                        tracing::debug!(error = %err, "guest TLS close failed");
                    }
                    return;
                }
                Flow::Abort => return,
            }
        }
    }

    async fn refuse(&mut self, refusal: &Refusal) -> Flow {
        if let Some(code) = refusal.code {
            self.outcome.with(|o| {
                o.refused.get_or_insert(code);
            });
        }
        refuse(&mut self.writer, refusal).await;
        // A guest still writing (an upload refused before its body was read) is reset when the
        // stream is dropped, and the reset can overtake the refusal.
        if self.guest_sending {
            drain(&mut self.reader).await;
        }
        Flow::Abort
    }

    /// Waits for the next request's first byte. `false`: the guest closed or went quiet.
    async fn wait_for_request(&mut self) -> bool {
        let wait = if self.first {
            self.cx.proxy.config.head_timeout
        } else {
            self.cx.proxy.config.keepalive_timeout
        };
        matches!(
            tokio::time::timeout(wait, self.reader.fill_buf()).await,
            Ok(Ok(buf)) if !buf.is_empty()
        )
    }

    async fn one_request(&mut self) -> Flow {
        let config = self.cx.proxy.config;
        self.guest_sending = true;
        if !self.wait_for_request().await {
            return Flow::Close;
        }
        let head = match tokio::time::timeout(
            config.head_timeout,
            http::read_head(&mut self.reader),
        )
        .await
        {
            Err(_) => {
                // A guest too slow to send its head is not writing: nothing to read out.
                self.guest_sending = false;
                return self
                    .refuse(
                        &Refusal::new(
                            "408 Request Timeout",
                            format!(
                                "request head not received within {}s",
                                config.head_timeout.as_secs()
                            ),
                        )
                        .coded(ReasonCode::RequestTimeout),
                    )
                    .await;
            }
            Ok(Err(err)) => {
                tracing::debug!(error = %err, "guest stream failed inside the tunnel");
                return Flow::Abort;
            }
            Ok(Ok(Err(HeadError::Empty))) => return Flow::Close,
            Ok(Ok(Err(HeadError::TooLarge))) => {
                return self
                    .refuse(
                        &Refusal::new(
                            "431 Request Header Fields Too Large",
                            format!("request head over {} KiB", http::MAX_HEAD / 1024),
                        )
                        .coded(ReasonCode::HeadTooLarge),
                    )
                    .await;
            }
            Ok(Ok(Err(HeadError::Bad(why, _)))) => {
                return self.refuse(&request::bad(why)).await;
            }
            Ok(Ok(Ok(head))) => head,
        };
        self.first = false;
        let parsed = match request::parse(&head, &self.cx.target) {
            Ok(parsed) => parsed,
            Err(refusal) => {
                tracing::info!(host = %self.cx.target.host, status = %refusal.status, "terminated request refused: {}", refusal.message);
                return self.refuse(&refusal).await;
            }
        };
        self.guest_sending = !matches!(parsed.body, http::Body::None | http::Body::Length(0));
        let req = GuestRequest {
            method: &parsed.method,
            target: &parsed.target,
            lines: &head.headers,
            headers: GuestHeaders::Head(&head),
            extended_connect: false,
        };
        let mut audit = RequestAudit::default();
        let prepared = self.prepare(&parsed, &req, &mut audit).await;
        self.outcome.with(|o| o.absorb(self.cx, audit));
        match prepared {
            Ok(prepared) => self.exchange(&parsed, prepared).await,
            Err(Stop::Refuse(refusal)) => self.refuse(&refusal).await,
            Err(Stop::Abort) => Flow::Abort,
        }
    }

    /// The request side of the pipeline, with the upstream connection made between the rules
    /// and the injector.
    async fn prepare(
        &mut self,
        parsed: &Parsed,
        req: &GuestRequest<'_>,
        audit: &mut RequestAudit,
    ) -> Result<Prepared, Stop> {
        pipeline::admit(self.cx, req, audit)?;
        self.ensure_upstream().await?;
        let mut wire = H1Wire {
            cx: self.cx,
            reader: &mut self.reader,
            writer: &mut self.writer,
            parsed,
        };
        pipeline::prepare(self.cx, &mut wire, req, UpstreamVersion::H1, audit).await
    }

    /// Makes sure a verified upstream connection exists.
    async fn ensure_upstream(&mut self) -> Result<(), Refusal> {
        if let Some(refusal) = self.deferred.take() {
            return Err(refusal);
        }
        if let Some(up) = self.upstream.as_mut() {
            // `ready` waits until the connection has settled after the last response, so a
            // connection the server closed (or fed stray bytes) is seen as closed here.
            // A connection made before a network change is not reused: the next request takes
            // the new route. A connection that does not settle is as good as closed.
            if !up.route_moved()
                && matches!(
                    tokio::time::timeout(leg::READY_WAIT, up.sender.ready()).await,
                    Ok(Ok(()))
                )
            {
                return Ok(());
            }
        }
        self.upstream = None;
        self.upstream = Some(
            leg::connect(self.cx, &[ALPN_HTTP11])
                .await?
                .conn
                .into_h1()?,
        );
        Ok(())
    }

    /// Writes `response` to the guest while the guest's read side is polled (see [`keep_reading`]).
    async fn write_response(
        &mut self,
        response: ::http::Response<AnswerBody>,
        parsed: &Parsed,
        config: &ProxyConfig,
    ) -> io::Result<response::Written> {
        tokio::select! {
            written = response::write(
                &mut self.writer,
                response,
                &parsed.method,
                parsed.guest(),
                config.body_idle_timeout,
            ) => written,
            never = keep_reading(&mut self.reader) => match never {},
        }
    }

    /// The server agreed to the WebSocket upgrade: tells the guest, then pipes the two connections
    /// until either ends. Nothing else is sent on this connection afterwards.
    async fn splice_websocket(
        &mut self,
        response: &mut ::http::Response<hyper::body::Incoming>,
    ) -> Flow {
        let upgraded = hyper::upgrade::on(&mut *response);
        self.cx.termination.stand_ins().scrub_answer_headers(
            response.headers_mut(),
            &self.cx.target.host,
            &self.scrubbed,
        );
        let mut head =
            b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\nupgrade: websocket\r\n"
                .to_vec();
        for (name, value) in ws::answer_headers(response.headers(), true) {
            head.extend_from_slice(name.as_str().as_bytes());
            head.extend_from_slice(b": ");
            head.extend_from_slice(value.as_bytes());
            head.extend_from_slice(b"\r\n");
        }
        head.extend_from_slice(b"\r\n");
        let host = &self.cx.target.host;
        let idle = self.cx.proxy.config.websocket_idle_timeout;
        // The upgraded connection ends with the network route it was made over, as a spliced tunnel does.
        let mut watch = self.upstream.as_mut().and_then(|up| up.watch.take());
        let piped = async {
            self.writer
                .write_all(&head)
                .await
                .inspect_err(|err| tracing::debug!(error = %err, "guest went away before the WebSocket answer"))
                .ok()?;
            let upgraded = upgraded
                .await
                .inspect_err(|_| tracing::info!(host = %host, "the WebSocket upgrade did not complete"))
                .ok()?;
            // Bytes the guest sent right behind its handshake are still in the reader's buffer.
            let mut guest = tokio::io::join(&mut self.reader, &mut self.writer);
            let activity = Arc::new(Activity::new(idle, Arc::default()));
            let route_gone = async {
                match watch.as_mut() {
                    Some(watch) => watch.changed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                idled = ws::splice(&mut guest, upgraded, &activity, idle) => {
                    if idled {
                        self.outcome.with(|o| {
                            o.ended.get_or_insert(crate::terminate::streams::ended::WEBSOCKET_IDLE);
                        });
                    }
                }
                () = route_gone => tracing::info!(host = %host, "WebSocket ended: the route it was made over is gone"),
            }
            Some(())
        }
        .await;
        piped.map_or(Flow::Abort, |()| Flow::Close)
    }

    /// The upstream's answer to a request that was sent, or, when there is none, the refusal the
    /// guest gets (`Err`: it has been sent).
    async fn upstream_answer(
        &mut self,
        sent: Option<Result<::http::Response<hyper::body::Incoming>, hyper::Error>>,
        pumped: Option<io::Result<()>>,
    ) -> Result<::http::Response<hyper::body::Incoming>, Flow> {
        let refusal = match sent {
            Some(Ok(response)) => return Ok(response),
            Some(Err(err)) => {
                if let Some(Err(why)) = pumped {
                    // The guest's body stalled or broke: it is not sending.
                    self.guest_sending = false;
                    tracing::info!(host = %self.cx.target.host, error = %why, "request body failed");
                    Refusal::new("400 Bad Request", "the request body could not be read")
                } else {
                    tracing::info!(host = %self.cx.target.host, error = %err, "upstream request failed");
                    self.upstream = None;
                    Refusal::new(
                        "502 Bad Gateway",
                        format!(
                            "the request to {} failed: {}",
                            self.cx.target.host,
                            short(&err)
                        ),
                    )
                }
            }
            None => {
                self.upstream = None;
                Refusal::new(
                    "504 Gateway Timeout",
                    format!(
                        "{} did not answer within {}s",
                        self.cx.target.host,
                        self.cx.proxy.config.upstream_head_timeout.as_secs()
                    ),
                )
            }
        };
        Err(self.refuse(&refusal).await)
    }

    /// Sends the `prepared` request upstream and its response to the guest. A `401` from the
    /// server is replaced by the injector's answer when there is one.
    async fn exchange(&mut self, parsed: &Parsed, prepared: Prepared) -> Flow {
        let config = self.cx.proxy.config;
        let Prepared {
            headers,
            target,
            body: prefetched,
            mut exchange,
            unauthorized,
            ..
        } = prepared;
        let target = target
            .as_ref()
            .map_or(parsed.target.as_str(), |target| target.as_str());
        let Some(upstream) = self.upstream.as_mut() else {
            return Flow::Abort;
        };
        // A body the injector asked for is already read, framing and `Expect` included.
        let (framing, (channel, tx, abort)) = match prefetched {
            Some(body) => (http::Body::None, ChannelBody::prefetched(body)),
            None => (parsed.body, ChannelBody::new(parsed.body)),
        };
        let has_body = !matches!(framing, http::Body::None | http::Body::Length(0));
        let Some(request) = upstream_request(parsed, target, headers, channel) else {
            return self
                .refuse(&Refusal::new("400 Bad Request", "malformed request"))
                .await;
        };
        if parsed.expect_continue
            && has_body
            && let Err(err) = self
                .writer
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .await
        {
            tracing::debug!(error = %err, "guest went away before its body");
            return Flow::Abort;
        }
        let (sent, pumped) = send_and_pump(
            &mut upstream.sender,
            &mut self.reader,
            request,
            (framing, tx, abort),
            &config,
        )
        .await;
        let body_complete = matches!(pumped, Some(Ok(())));
        self.guest_sending &= !body_complete;
        let mut response = match self.upstream_answer(sent, pumped).await {
            Ok(response) => response,
            Err(flow) => return flow,
        };
        if let Some(refusal) =
            pipeline::replaced_401(self.cx, response.status(), unauthorized.as_ref())
        {
            // The server's answer is left unread, so the upstream connection is not used again.
            self.upstream = None;
            return self.refuse(&refusal).await;
        }
        if parsed.upgrade && response.status() == ::http::StatusCode::SWITCHING_PROTOCOLS {
            return self.splice_websocket(&mut response).await;
        }
        let head_only = parsed.method.eq_ignore_ascii_case("HEAD");
        let answered = pipeline::answer(
            self.cx,
            exchange.as_mut(),
            response,
            head_only,
            &self.scrubbed,
            &self.unknown_tokens,
        )
        .await;
        let written = match answered {
            Ok(response) => self.write_response(response, parsed, &config).await,
            Err(refusal) => {
                self.upstream = None;
                return self.refuse(&refusal).await;
            }
        };
        match written {
            Ok(response::Written::KeepOpen) if body_complete || !has_body => Flow::Continue,
            Ok(_) => {
                // The upload may be cut short: this upstream connection is never used again.
                self.upstream = None;
                Flow::Close
            }
            Err(err) => {
                tracing::info!(host = %self.cx.target.host, error = %err, "response aborted");
                self.upstream = None;
                Flow::Abort
            }
        }
    }
}

/// Why an HTTP/1.1 request stopped before it was sent.
#[derive(Debug)]
pub(crate) enum Stop {
    /// The guest gets this refusal.
    Refuse(Refusal),
    /// The guest went away: nothing more is written.
    Abort,
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refuse(refusal)
    }
}

/// The guest's HTTP/1.1 connection, as the pipeline reads a request body from it.
pub(super) struct H1Wire<'a, R, W> {
    pub(super) cx: &'a Context,
    pub(super) reader: &'a mut Lookahead<R>,
    pub(super) writer: &'a mut W,
    pub(super) parsed: &'a Parsed,
}

impl<R, W> Wire for H1Wire<'_, R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    type Stop = Stop;

    /// Reads the body with its framing, after a `100 Continue` when the guest waits for one.
    async fn read_body(&mut self, limit: usize) -> Result<Bytes, Stop> {
        let body = self.parsed.body;
        if matches!(body, http::Body::None | http::Body::Length(0)) {
            return Ok(Bytes::new());
        }
        if matches!(body, http::Body::Length(n) if n > limit as u64) {
            return Err(body_too_large(limit).into());
        }
        if self.parsed.expect_continue
            && let Err(err) = self
                .writer
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .await
        {
            tracing::debug!(error = %err, "guest went away before its body");
            return Err(Stop::Abort);
        }
        let idle = self.cx.proxy.config.body_idle_timeout;
        let mut decoder = BodyReader::new(body);
        let mut whole = Vec::new();
        loop {
            match tokio::time::timeout(idle, decoder.next(&mut *self.reader)).await {
                Ok(Ok(Some(piece))) => {
                    whole.extend_from_slice(&piece);
                    if whole.len() > limit {
                        return Err(body_too_large(limit).into());
                    }
                }
                Ok(Ok(None)) => return Ok(Bytes::from(whole)),
                Ok(Err(err)) => {
                    tracing::info!(host = %self.cx.target.host, error = %err, "request body failed");
                    return Err(request::bad("the request body could not be read").into());
                }
                Err(_) => {
                    return Err(Refusal::new(
                        "408 Request Timeout",
                        "the request body did not arrive",
                    )
                    .coded(ReasonCode::RequestTimeout)
                    .into());
                }
            }
        }
    }
}

/// The request to send to an HTTP/1.1 server: the checked `parsed` pieces, the rebuilt `headers`
/// and the guest's body as it is decoded. A WebSocket handshake keeps its `Upgrade` headers.
pub(super) fn upstream_request(
    parsed: &Parsed,
    target: &str,
    mut headers: ::http::HeaderMap,
    body: ChannelBody,
) -> Option<::http::Request<UpBody>> {
    if parsed.upgrade {
        headers.insert(
            ::http::header::CONNECTION,
            ::http::HeaderValue::from_static("upgrade"),
        );
        headers.insert(
            ::http::header::UPGRADE,
            ::http::HeaderValue::from_static("websocket"),
        );
    }
    let body: UpBody = body
        .map_err(|err| -> BoxError { Box::new(err) })
        .boxed_unsync();
    let mut builder = ::http::Request::builder()
        .method(parsed.method.as_str())
        .uri(target)
        .version(::http::Version::HTTP_11);
    if let Some(map) = builder.headers_mut() {
        *map = headers;
    }
    builder.body(body).ok()
}
