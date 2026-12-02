// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn an_idle_connection_does_not_block_a_fetch_or_the_drop() {
    let server = PacServer::start("body");
    let _idle = TcpStream::connect((LOCAL, server.port)).unwrap();
    let mut client = TcpStream::connect((LOCAL, server.port)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert!(answer.ends_with("body"), "{answer}");
    drop(server); // returns at once: the accept loop is not waiting on the idle socket
}
