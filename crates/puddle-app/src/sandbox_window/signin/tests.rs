// SPDX-License-Identifier: AGPL-3.0-or-later
use std::sync::{Arc, Mutex};

use http::Response;
use http_body_util::BodyExt;
use hyper::service::service_fn;
use puddle_types::fixture;
use tokio::net::TcpListener;

use super::*;

/// What the fake editor saw of the login.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Seen {
    host: String,
    path: String,
    method: String,
    body: String,
}

/// A stand-in for the editor behind the front: accepts one password and sets a cookie for it.
async fn editor(accepts: String) -> (SocketAddr, Arc<Mutex<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let sink = seen.clone();
    // One login per test, so one connection.
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let service = service_fn(move |request: Request<hyper::body::Incoming>| {
            let (sink, accepts) = (sink.clone(), accepts.clone());
            async move {
                let (parts, body) = request.into_parts();
                let body = body.collect().await.unwrap().to_bytes();
                let body = String::from_utf8(body.to_vec()).unwrap();
                *sink.lock().unwrap() = Seen {
                    host: parts.headers[HOST].to_str().unwrap().to_owned(),
                    path: parts.uri.path().to_owned(),
                    method: parts.method.to_string(),
                    body: body.clone(),
                };
                let wanted = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("password", &accepts)
                    .finish();
                let mut answer = Response::builder();
                if body == wanted {
                    answer = answer
                        .status(302)
                        .header(SET_COOKIE, "other=1; Path=/")
                        .header(SET_COOKIE, "code-server-session=abc123; Path=/; HttpOnly");
                } else {
                    answer = answer.status(200);
                }
                Ok::<_, std::convert::Infallible>(
                    answer.body(Full::new(Bytes::from_static(b"page"))).unwrap(),
                )
            }
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
            .await;
    });
    (addr, seen)
}

fn workspace() -> WorkspaceId {
    WorkspaceId::new("demo").unwrap()
}

#[tokio::test]
async fn the_login_is_posted_to_the_front_under_the_workspace_s_host_name() {
    let secret = fixture::password("login");
    let (addr, seen) = editor(secret.clone()).await;
    let cookie = sign_in(addr, &workspace(), &secret).await.unwrap();
    assert_eq!(
        (cookie.name(), cookie.value()),
        ("code-server-session", "abc123")
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        Seen {
            host: format!("demo.localhost:{}", addr.port()),
            path: "/login".into(),
            method: "POST".into(),
            body: format!("password={secret}"),
        }
    );
}

#[tokio::test]
async fn a_password_with_special_characters_stays_one_form_value() {
    let special = fixture::password("a&b=c d");
    let (addr, seen) = editor(special.clone()).await;
    sign_in(addr, &workspace(), &special).await.unwrap();
    let encoded = format!("password={}-{}", "a%26b%3Dc+d", fixture::suffix());
    assert_eq!(seen.lock().unwrap().body, encoded);
}

#[tokio::test]
async fn a_login_the_editor_does_not_accept_gives_no_session() {
    let (addr, _) = editor(fixture::password("right")).await;
    let err = sign_in(addr, &workspace(), &fixture::password("wrong"))
        .await
        .unwrap_err();
    assert!(matches!(err, SignInError::NoSession(200)), "{err}");
}

#[tokio::test]
async fn a_front_that_is_not_there_is_an_error() {
    let free = puddle_test_kit::ReservedPort::new();
    let addr = SocketAddr::from(([127, 0, 0, 1], free.port()));
    let err = sign_in(addr, &workspace(), &fixture::password("unused"))
        .await
        .unwrap_err();
    assert!(matches!(err, SignInError::Connect(_)), "{err}");
}

#[test]
fn the_cookie_s_debug_form_hides_its_value() {
    let cookie = SessionCookie::new(SESSION_COOKIE, "abc123");
    let shown = format!("{cookie:?}");
    assert!(
        shown.contains("code-server-session") && !shown.contains("abc123"),
        "{shown}"
    );
}

#[tokio::test]
async fn an_answer_whose_body_never_ends_is_not_read() {
    use tokio::io::AsyncWriteExt;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let head = "HTTP/1.1 302 Found\r\nset-cookie: code-server-session=abc123; Path=/\r\n\
                    transfer-encoding: chunked\r\n\r\n";
        if stream.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        // A request body is never read here; the answer streams until the client hangs up.
        while stream.write_all(b"400\r\n").await.is_ok()
            && stream.write_all(&[b'x'; 0x400]).await.is_ok()
            && stream.write_all(b"\r\n").await.is_ok()
        {
            tokio::task::yield_now().await;
        }
    });
    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        sign_in(addr, &workspace(), &fixture::password("unused")),
    )
    .await
    .expect("the sign-in does not wait for the end of the body");
    assert_eq!(answer.unwrap().value(), "abc123");
}

/// A front whose editor is not up for the first `starting` logins: it answers those 502, as the
/// front does while the editor server does not accept connections, then sets the session.
async fn starting_editor(starting: usize) -> (SocketAddr, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let logins = Arc::new(Mutex::new(0));
    let count = logins.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let count = count.clone();
            let service = service_fn(move |_request: Request<hyper::body::Incoming>| {
                let count = count.clone();
                async move {
                    let n = {
                        let mut n = count.lock().unwrap();
                        *n += 1;
                        *n
                    };
                    let answer = if n <= starting {
                        Response::builder().status(502)
                    } else {
                        Response::builder()
                            .status(302)
                            .header(SET_COOKIE, "code-server-session=abc123; Path=/; HttpOnly")
                    };
                    Ok::<_, std::convert::Infallible>(
                        answer.body(Full::new(Bytes::from_static(b"page"))).unwrap(),
                    )
                }
            });
            tokio::spawn(
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service),
            );
        }
    });
    (addr, logins)
}

#[tokio::test]
async fn a_login_while_the_editor_is_starting_is_tried_again_until_it_is_up() {
    let (addr, logins) = starting_editor(2).await;
    let cookie = sign_in(addr, &workspace(), &fixture::password("login"))
        .await
        .unwrap();
    assert_eq!(cookie.value(), "abc123");
    assert_eq!(*logins.lock().unwrap(), 3);
}

#[tokio::test]
async fn an_editor_that_never_comes_up_gives_no_session_after_the_wait() {
    let (addr, logins) = starting_editor(usize::MAX).await;
    let err = sign_in_within(
        addr,
        &workspace(),
        &fixture::password("login"),
        Duration::from_secs(2),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, SignInError::NoSession(502)), "{err}");
    let tries = *logins.lock().unwrap();
    assert!((2..=5).contains(&tries), "{tries} logins in 2 s");
}
