// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lab's image registry, asked directly: what it answers for a path it does not hold, and
//! that a client that connects and says nothing leaves it serving.
#![expect(
    clippy::unwrap_used,
    reason = "helpers outside #[test] functions fail the test by panicking"
)]

use std::sync::Arc;

use base64::Engine as _;
use puddle_e2e::pull_lab::registry::{Seen, registry};
use puddle_e2e::pull_lab::{REGISTRY, lab_pki};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[expect(
    deprecated,
    reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
)]
fn connector(root_pem: &str) -> tokio_rustls::TlsConnector {
    let body: String = root_pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(der)).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

#[tokio::test]
async fn a_path_the_registry_does_not_hold_is_a_404_and_a_silent_client_does_no_harm() {
    let (root, tls) = lab_pki();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Seen::default());
    tokio::spawn(registry(listener, Arc::new(tls), Arc::clone(&seen)));
    let connector = connector(&root);
    let name = || ServerName::try_from(REGISTRY.to_owned()).unwrap();

    // A TLS session that closes before it sends a request line.
    let mut silent = connector
        .connect(name(), TcpStream::connect(addr).await.unwrap())
        .await
        .unwrap();
    silent.shutdown().await.unwrap();
    drop(silent);

    let mut tls = connector
        .connect(name(), TcpStream::connect(addr).await.unwrap())
        .await
        .unwrap();
    tls.write_all(format!("GET /v2/nothing/here HTTP/1.1\r\nHost: {REGISTRY}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = Vec::new();
    // A close without close_notify after the data is an error; the data is what counts.
    let _ = tls.read_to_end(&mut answer).await;
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.starts_with("HTTP/1.1 404 Not Found"), "{answer}");
    assert_eq!(seen.requests(), ["GET /v2/nothing/here"]);

    // A HEAD gets the head and no body.
    let mut tls = connector
        .connect(name(), TcpStream::connect(addr).await.unwrap())
        .await
        .unwrap();
    tls.write_all(format!("HEAD /v2/ HTTP/1.1\r\nHost: {REGISTRY}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = Vec::new();
    let _ = tls.read_to_end(&mut answer).await;
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    assert!(answer.ends_with("\r\n\r\n"), "{answer}");
}
