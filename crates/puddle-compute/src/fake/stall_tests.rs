// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::Arc;
use std::time::Duration;

use super::pty;
use super::tests::AnyHost;

#[tokio::test]
async fn the_terminal_stand_in_stops_reading_after_stall() {
    let (near, far) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(pty::serve(far));
    let mut client = russh::client::connect_stream(Arc::default(), near, AnyHost)
        .await
        .unwrap();
    let key = russh::keys::PrivateKey::from(
        russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[1; 32]),
    );
    let auth = client
        .authenticate_publickey(
            "agent",
            russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None),
        )
        .await
        .unwrap();
    assert!(auth.success());
    let mut channel = client.channel_open_session().await.unwrap();
    channel
        .request_pty(false, "xterm", 80, 24, 0, 0, &[])
        .await
        .unwrap();
    channel.request_shell(false).await.unwrap();
    // The prompt says the shell runs; the stall line then holds its input handler for good.
    let mut seen = String::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !seen.ends_with("$ ") {
            match channel.wait().await {
                Some(russh::ChannelMsg::Data { data }) => {
                    seen.push_str(&String::from_utf8_lossy(&data));
                }
                Some(_) => {}
                None => panic!("the channel ended before the prompt"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no prompt, only {seen:?}"));
    channel.data(&b"stall\r"[..]).await.unwrap();
    channel.data(&b"exit 3\r"[..]).await.unwrap();
    // A shell that read the line would answer with its exit status and close the channel.
    let answer = tokio::time::timeout(Duration::from_millis(300), channel.wait()).await;
    assert!(answer.is_err(), "a stalled shell answered: {answer:?}");
    server.abort();
}
