// SPDX-License-Identifier: AGPL-3.0-or-later
//! A guest that sends a 10 MB request line and only then reads still gets the proxy's 431: the
//! proxy refuses after the first 64 KiB, and a stream it dropped while the guest was still
//! writing was reset, which could reach the guest before the refusal it had not read yet.

use puddle_proxy_test_support::hostile::{Guest, rig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ROUNDS: usize = 100;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_oversized_head_is_answered_even_when_the_guest_reads_only_after_sending_it() {
    let rig = rig().await;
    let line: Vec<u8> = [b"GET http://a.test/".to_vec(), vec![b'a'; 10 * 1024 * 1024]].concat();
    for round in 0..ROUNDS {
        let mut guest = Guest::connect(&rig.attacked).await;
        let stream = guest.control.open_stream().await.unwrap();
        let (mut read, mut write) = tokio::io::split(stream);
        for chunk in line.chunks(64 * 1024) {
            if write.write_all(chunk).await.is_err() {
                break;
            }
        }
        let _ = write.shutdown().await;
        let mut raw = Vec::new();
        let ended = read.read_to_end(&mut raw).await;
        let text = String::from_utf8_lossy(&raw);
        assert!(
            ended.is_ok() && text.starts_with("HTTP/1.1 431 "),
            "round {round}: read {ended:?}, got {text:?}"
        );
    }
}
