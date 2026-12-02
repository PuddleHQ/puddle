// SPDX-License-Identifier: AGPL-3.0-or-later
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
    assert!(
        again.await.is_err(),
        "a closed guest must not spin the poll"
    );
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
        let polled =
            tokio::time::timeout(std::time::Duration::from_millis(100), ahead(&mut reader)).await;
        if polled.is_err() {
            break;
        }
    }
    assert!(reader.held.len() >= AHEAD_CAP && reader.held.len() < AHEAD_CAP + CHUNK);
}
