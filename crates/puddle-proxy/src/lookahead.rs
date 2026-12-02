// SPDX-License-Identifier: AGPL-3.0-or-later
//! A guest read side that can be polled while nobody consumes it.
//!
//! A yamux stream only learns that the peer opened its window again by being read, so a response
//! writer that is stuck on a full window needs the guest's read side polled even while the guest
//! is only waiting for the answer. Whatever the guest sends meanwhile (its next pipelined request)
//! must still be there afterwards, in order, so it is moved into a bounded buffer instead of being
//! dropped or left unread.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncBufRead, AsyncRead, BufReader, ReadBuf};

/// The most bytes read ahead. Past it the guest is back-pressured, as with an idle reader.
const AHEAD_CAP: usize = 64 * 1024;
const CHUNK: usize = 8 * 1024;

/// A buffered reader that can also read ahead of its consumer.
///
/// Order of the bytes: the inner buffer, then `held`, then the stream.
pub(crate) struct Lookahead<R> {
    inner: BufReader<R>,
    held: Vec<u8>,
    pos: usize,
    /// The stream ended or failed while reading ahead; the next real read reports it.
    ended: bool,
}

impl<R: AsyncRead> Lookahead<R> {
    pub(crate) fn new(read: R) -> Self {
        Self {
            inner: BufReader::new(read),
            held: Vec::new(),
            pos: 0,
            ended: false,
        }
    }
}

/// A guest read side that [`keep_reading`](crate::terminate::h1::keep_reading) can poll.
pub(crate) trait ReadAhead: AsyncBufRead + Unpin {
    /// Moves whatever the stream has ready into the held buffer and reports that it polled.
    /// `Pending` also when the buffer is full: nothing is read then.
    fn poll_ahead(&mut self, cx: &mut Context<'_>) -> Poll<()>;
}

impl<R: AsyncRead + Unpin> ReadAhead for Lookahead<R> {
    fn poll_ahead(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.ended || self.held.len() - self.pos >= AHEAD_CAP {
            return Poll::Pending;
        }
        let mut chunk = [0_u8; CHUNK];
        let mut buf = ReadBuf::new(&mut chunk);
        // Bypasses the inner buffer: its bytes are older than anything read here.
        let read = ready!(Pin::new(self.inner.get_mut()).poll_read(cx, &mut buf));
        self.ended = read.is_err() || buf.filled().is_empty();
        self.held.extend_from_slice(buf.filled());
        Poll::Ready(())
    }
}

impl<R: AsyncRead + Unpin> AsyncBufRead for Lookahead<R> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        if !this.inner.buffer().is_empty() || this.pos >= this.held.len() {
            return Pin::new(&mut this.inner).poll_fill_buf(cx);
        }
        Poll::Ready(Ok(&this.held[this.pos..]))
    }

    fn consume(self: Pin<&mut Self>, amt: usize) {
        let this = self.get_mut();
        if !this.inner.buffer().is_empty() {
            Pin::new(&mut this.inner).consume(amt);
            return;
        }
        this.pos = (this.pos + amt).min(this.held.len());
        if this.pos == this.held.len() {
            this.held.clear();
            this.pos = 0;
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Lookahead<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let filled = ready!(self.as_mut().poll_fill_buf(cx))?;
        let n = filled.len().min(out.remaining());
        out.put_slice(&filled[..n]);
        self.consume(n);
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn ahead<R: AsyncRead + Unpin>(reader: &mut Lookahead<R>) {
        poll_fn(|cx| reader.poll_ahead(cx)).await;
    }

    #[tokio::test]
    async fn bytes_read_ahead_come_out_in_order_behind_the_buffered_ones() {
        let (mut guest, host) = tokio::io::duplex(1024);
        let mut reader = Lookahead::new(host);
        guest.write_all(b"first ").await.unwrap();
        // Buffered by a real read, not consumed.
        let buffered = tokio::io::AsyncBufReadExt::fill_buf(&mut reader)
            .await
            .unwrap()
            .to_vec();
        assert_eq!(buffered, b"first ");
        guest.write_all(b"second ").await.unwrap();
        ahead(&mut reader).await;
        guest.write_all(b"third").await.unwrap();
        ahead(&mut reader).await;
        drop(guest);
        let mut all = Vec::new();
        reader.read_to_end(&mut all).await.unwrap();
        assert_eq!(all, b"first second third");
    }

    #[tokio::test]
    async fn reading_ahead_keeps_the_stream_polled_after_the_first_bytes() {
        let (mut guest, host) = tokio::io::duplex(1024);
        let mut reader = Lookahead::new(host);
        for _ in 0..3 {
            guest.write_all(b"x").await.unwrap();
            // Each round has to see the new byte: a single poll would have stopped after round 1.
            tokio::time::timeout(std::time::Duration::from_secs(5), ahead(&mut reader))
                .await
                .unwrap();
        }
        assert_eq!(reader.held, b"xxx");
    }

    #[tokio::test]
    async fn reading_ahead_goes_quiet_once_the_guest_closed() {
        let (guest, host) = tokio::io::duplex(1024);
        let mut reader = Lookahead::new(host);
        drop(guest);
        ahead(&mut reader).await;
        let again = tokio::time::timeout(std::time::Duration::from_millis(100), ahead(&mut reader));
        assert!(again.await.is_err(), "a closed guest must not spin the poll");
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
    }

    #[tokio::test]
    async fn reading_ahead_stops_at_the_cap() {
        let (mut guest, host) = tokio::io::duplex(4 * AHEAD_CAP);
        let mut reader = Lookahead::new(host);
        guest.write_all(&vec![7_u8; 2 * AHEAD_CAP]).await.unwrap();
        loop {
            let polled = tokio::time::timeout(
                std::time::Duration::from_millis(100),
                ahead(&mut reader),
            )
            .await;
            if polled.is_err() {
                break;
            }
        }
        assert!(reader.held.len() >= AHEAD_CAP && reader.held.len() < AHEAD_CAP + CHUNK);
    }
}
