// SPDX-License-Identifier: AGPL-3.0-or-later
//! The two body adapters of an HTTP/2 exchange and the record of how far the request body got.

use super::*;

/// Whether the request body has been taken up and read to its end, and the waits for that.
#[derive(Debug, Default)]
pub(crate) struct Sent {
    begun: AtomicBool,
    done: AtomicBool,
    notify: Notify,
}

impl Sent {
    /// The upstream took the request up: its stream is open and it reads the body.
    pub(super) fn begin(&self) {
        self.begun.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub(super) fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
        self.begin();
    }

    pub(super) async fn started(&self) {
        loop {
            let notified = self.notify.notified();
            if self.begun.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }

    pub(super) fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    pub(super) async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_done() {
                return;
            }
            notified.await;
        }
    }
}

pub(super) fn timed_out(activity: &Activity) -> BoxError {
    activity.note_limit(ended::STREAM_IDLE);
    tracing::info!("an HTTP/2 stream moved no frame for too long and was reset");
    Box::new(io::Error::new(
        io::ErrorKind::TimedOut,
        "the stream was idle for too long",
    ))
}

/// The guest's request body on its way upstream.
///
/// A guest may end a stream with `RST_STREAM(NO_ERROR)` after fewer bytes than its
/// `Content-Length`; the HTTP/2 library reports that as a clean end. Forwarded as it is, the
/// upstream request would be framed as complete with a body shorter than it declared, which is how
/// a server that translates HTTP/2 to HTTP/1.1 behind us gets desynchronised. So the bytes are
/// counted and a body that ends short is an error, which resets the upstream stream.
pub(super) struct GuestBody<B> {
    inner: B,
    activity: Arc<Activity>,
    sent: Arc<Sent>,
    /// The `Content-Length` the guest declared, if any.
    expected: Option<u64>,
    received: u64,
    /// Headers the proxy sets itself: a guest may not send them in a trailer either.
    injected: Vec<HeaderName>,
}

impl<B: Body<Data = Bytes>> GuestBody<B> {
    pub(super) fn new(
        inner: B,
        activity: &Arc<Activity>,
        sent: &Arc<Sent>,
        injected: Vec<HeaderName>,
    ) -> Self {
        if inner.is_end_stream() {
            sent.finish();
        }
        activity.touch();
        Self {
            expected: inner.size_hint().exact(),
            received: 0,
            injected,
            inner,
            activity: Arc::clone(activity),
            sent: Arc::clone(sent),
        }
    }

    /// Whether the bytes seen are the `Content-Length` the guest declared (or none was declared).
    fn complete(&self) -> bool {
        self.expected
            .is_none_or(|expected| expected == self.received)
    }
}

/// Takes out of a trailer block what must not travel there (RFC 9110 §6.5.1: framing, routing and
/// authentication fields) and what the proxy injected into the head.
pub(super) fn scrub_trailers(trailers: &mut HeaderMap, injected: &[HeaderName]) {
    let names: Vec<HeaderName> = trailers
        .keys()
        .filter(|name| {
            request::is_proxy_owned(name)
                || matches!(
                    name.as_str(),
                    "authorization"
                        | "cookie"
                        | "content-encoding"
                        | "content-type"
                        | "content-range"
                )
                || injected.contains(name)
        })
        .cloned()
        .collect();
    for name in names {
        trailers.remove(&name);
    }
}

pub(super) fn body_ended_short() -> BoxError {
    Box::new(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "the request body ended before its Content-Length",
    ))
}

impl<B> Body for GuestBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::error::Error + Send + Sync + 'static,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        // The upstream polls the body once it has a stream for it.
        this.sent.begin();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(mut frame))) => {
                this.activity.touch();
                if let Some(data) = frame.data_ref() {
                    this.received = this
                        .received
                        .saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
                }
                if let Some(trailers) = frame.trailers_mut() {
                    scrub_trailers(trailers, &this.injected);
                }
                if this.inner.is_end_stream() && this.complete() {
                    this.sent.finish();
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(Box::new(err)))),
            Poll::Ready(None) => {
                if !this.complete() {
                    return Poll::Ready(Some(Err(body_ended_short())));
                }
                this.sent.finish();
                Poll::Ready(None)
            }
            Poll::Pending => {
                if this.activity.poll_expired(cx).is_ready() {
                    Poll::Ready(Some(Err(timed_out(&this.activity))))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// The upstream's response body on its way to the guest. It holds the HTTP/1.1 connection it
/// came over, which goes back to the pool once the body ended cleanly and the request was fully
/// sent.
pub(super) struct UpstreamBody<B> {
    inner: B,
    activity: Arc<Activity>,
    sent: Arc<Sent>,
    lease: Option<Lease>,
    _guard: StreamGuard,
}

impl<B: Body<Data = Bytes>> UpstreamBody<B> {
    pub(super) fn new(
        inner: B,
        sent: &Arc<Sent>,
        lease: Option<Lease>,
        guard: StreamGuard,
    ) -> Self {
        let activity = guard.activity();
        activity.touch();
        let mut body = Self {
            inner,
            activity,
            sent: Arc::clone(sent),
            lease,
            _guard: guard,
        };
        if body.inner.is_end_stream() {
            body.finished();
        }
        body
    }

    /// The response ended: the connection is reusable only if the request ended too.
    fn finished(&mut self) {
        release(self.lease.take(), &self.sent);
    }
}

/// Gives an HTTP/1.1 connection back to its pool when the request it carried was sent in full.
pub(super) fn release(lease: Option<Lease>, sent: &Sent) {
    if let Some(mut lease) = lease
        && sent.is_done()
    {
        lease.mark_reusable();
    }
}

impl<B> Body for UpstreamBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                this.activity.touch();
                if this.inner.is_end_stream() {
                    this.finished();
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(err))) => {
                this.lease = None;
                Poll::Ready(Some(Err(err.into())))
            }
            Poll::Ready(None) => {
                this.finished();
                Poll::Ready(None)
            }
            Poll::Pending => {
                if this.activity.poll_expired(cx).is_ready() {
                    this.lease = None;
                    Poll::Ready(Some(Err(timed_out(&this.activity))))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
