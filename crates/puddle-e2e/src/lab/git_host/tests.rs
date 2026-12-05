// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[test]
fn options_name_every_certificate_name_and_the_validity() {
    let options = GitHostOptions::new("a.test", Versions::Http1)
        .also_for("b.test")
        .valid_between(2008, 2012);
    assert_eq!(options.certificate_names, ["a.test", "b.test"]);
    assert_eq!(options.valid, (2008, 2012));
    let options = options.certificate_for("c.test");
    assert_eq!(options.certificate_names, ["c.test"]);
}

#[test]
fn a_plain_request_is_held_by_its_authority_and_then_by_its_name() {
    assert_eq!(plain_authority("http://a.test/x?y"), "a.test:80");
    assert_eq!(plain_authority("http://a.test:8080?y"), "a.test:8080");
    assert_eq!(plain_authority("a.test:443"), "a.test:443");
    let (one, two): (SocketAddr, SocketAddr) = (
        "127.0.0.1:1".parse().unwrap(),
        "127.0.0.1:2".parse().unwrap(),
    );
    let names = vec![("a.test".to_owned(), one), ("a.test:80".to_owned(), two)];
    assert_eq!(held(&names, "a.test:80"), Some(two));
    assert_eq!(held(&names, "a.test:443"), Some(one));
    assert_eq!(held(&names, "b.test:80"), None);
}

#[test]
fn a_forwarded_head_loses_the_headers_meant_for_the_proxy() {
    let head = b"GET http://a.test/ HTTP/1.1\r\nHost: a.test\r\nProxy-Authorization: Negotiate abc\r\nproxy-connection: keep-alive\r\nAccept: */*\r\n\r\n";
    assert_eq!(
        String::from_utf8(without_proxy_headers(head)).unwrap(),
        "GET http://a.test/ HTTP/1.1\r\nHost: a.test\r\nAccept: */*\r\n\r\n"
    );
}

#[test]
fn a_path_is_read_as_owner_repository_and_the_rest() {
    assert_eq!(
        split_repo("/acme/web.git/info/refs"),
        Some(("acme/web".to_owned(), "/info/refs"))
    );
    // A `.git` inside a name is not the end of the repository segment.
    assert_eq!(
        split_repo("/acme/.github.git/info/refs"),
        Some(("acme/.github".to_owned(), "/info/refs"))
    );
    assert_eq!(
        split_repo("/acme/my.github.io.git/info/refs"),
        Some(("acme/my.github.io".to_owned(), "/info/refs"))
    );
    assert_eq!(
        split_repo("/acme/foo.gitignore.git/info/refs"),
        Some(("acme/foo.gitignore".to_owned(), "/info/refs"))
    );
    for no in [
        "acme/web.git",
        "/acme",
        "/acme/web",
        "/acme/.git/x",
        "//web.git/x",
        "/a/b/c.git/x",
    ] {
        assert_eq!(split_repo(no), None, "{no}");
    }
}

#[test]
fn the_git_backend_reads_its_own_home_and_not_the_developers_global_config() {
    let command = http_backend_command(Path::new("/scratch/repos"));
    let env = |key: &str| {
        command
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.map(PathBuf::from))
    };
    assert_eq!(env("HOME"), Some("/scratch/home".into()));
    assert_eq!(
        env("GIT_CONFIG_GLOBAL"),
        Some("/scratch/home/gitconfig".into())
    );
}

#[test]
fn a_cgi_document_becomes_a_response() {
    let ok = cgi_response(b"Status: 404 Not Found\r\nContent-Type: text/plain\r\n\r\nnope");
    assert_eq!(ok.status().as_u16(), 404);
    assert_eq!(ok.headers().get("content-type").unwrap(), "text/plain");
    // A bare-newline document and a status that is no number.
    let odd = cgi_response(b"Status: abc\nX-A: 1\n\nbody");
    assert_eq!(odd.status().as_u16(), 200);
    assert_eq!(odd.headers().get("x-a").unwrap(), "1");
    assert_eq!(cgi_response(b"no separator").status().as_u16(), 500);
}

#[test]
fn an_lfs_operation_is_read_from_the_body_and_defaults_to_none() {
    assert_eq!(lfs_operation(br#"{"operation":"upload"}"#), "upload");
    assert_eq!(lfs_operation(b"not json"), "");
}

#[test]
fn names_under_test_and_invalid_are_known_not_to_resolve_and_others_are_not() {
    for reserved in [
        "a.test:80",
        "A.Test.:443",
        "x.corp.test:80",
        "nothing.invalid:1",
    ] {
        assert!(is_reserved_name(reserved), "{reserved}");
    }
    for ordinary in [
        "a.example:80",
        "contest:80",
        "latest.com:443",
        "127.0.0.1:80",
        "[::1]:80",
        "test:80",
    ] {
        assert!(!is_reserved_name(ordinary), "{ordinary}");
    }
}

#[tokio::test]
async fn a_tunnel_to_a_reserved_name_the_proxy_does_not_hold_is_refused_at_once() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let proxy = NameProxy::start(&[]).await;
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port()))
        .await
        .unwrap();
    client
        .write_all(b"CONNECT nobody-holds-this.test:80 HTTP/1.1\r\nHost: nobody-holds-this.test:80\r\n\r\n")
        .await
        .unwrap();
    let mut answer = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        client.read_to_string(&mut answer),
    )
    .await
    .expect("the answer waited for a name lookup")
    .unwrap();
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
}

/// Opens a tunnel through `proxy` to `name` and returns the proxy's first answer line.
async fn first_answer(proxy: &NameProxy, name: &str) -> (TcpStream, String) {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
    let mut client = TcpStream::connect(("127.0.0.1", proxy.port()))
        .await
        .unwrap();
    client
        .write_all(format!("CONNECT {name} HTTP/1.1\r\nHost: {name}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut reader = tokio::io::BufReader::new(&mut client);
    let mut line = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.read_line(&mut line),
    )
    .await
    .expect("the proxy answered")
    .unwrap();
    (client, line)
}

#[tokio::test]
async fn an_outage_cuts_open_tunnels_refuses_new_ones_and_ends_on_restore() {
    use tokio::io::AsyncReadExt as _;
    let echo = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let held: SocketAddr = echo.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = echo.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let proxy = NameProxy::start(&[("held.test:80", held)]).await;
    let (mut open, line) = first_answer(&proxy, "held.test:80").await;
    assert!(line.starts_with("HTTP/1.1 200"), "{line}");

    proxy.set_outage(true);
    let (_, refused) = first_answer(&proxy, "held.test:80").await;
    assert!(refused.starts_with("HTTP/1.1 502"), "{refused}");
    let mut rest = Vec::new();
    let ended = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        open.read_to_end(&mut rest),
    )
    .await;
    assert!(ended.is_ok(), "the open tunnel was not cut");

    proxy.set_outage(false);
    let (_, again) = first_answer(&proxy, "held.test:80").await;
    assert!(again.starts_with("HTTP/1.1 200"), "{again}");
}

#[tokio::test]
async fn routing_a_name_again_replaces_the_target() {
    let (one, two) = (
        SocketAddr::from(([127, 0, 0, 1], 1)),
        SocketAddr::from(([127, 0, 0, 1], 2)),
    );
    let proxy = NameProxy::start(&[]).await;
    proxy.route("a.test:443", one);
    proxy.route("a.test:443", two);
    assert_eq!(held(&lock(&proxy.names), "a.test:443"), Some(two));
}
