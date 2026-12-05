// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

impl Guest {
    /// Listens on a loopback port and relays each connection byte for byte over a new stream into
    /// the route, as the agent relays the guest's proxy port: the program on the other end speaks
    /// to the proxy itself (`CONNECT`, or plain HTTP).
    #[cfg(unix)]
    pub(crate) async fn proxy_port(&self) -> (u16, JoinHandle<()>) {
        let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let link = Arc::clone(&self.link);
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let Some(mut stream) = link.open_stream().await else {
                    return;
                };
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                });
            }
        });
        (port, task)
    }

    /// Listens on a loopback port; each connection becomes `CONNECT authority` on the route and
    /// is then relayed byte for byte, as if the program had opened the tunnel itself.
    pub(crate) async fn bridge(&self, authority: &'static str) -> (u16, JoinHandle<()>) {
        let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let link = Arc::clone(&self.link);
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let Some(mut stream) = link.open_stream().await else {
                    return;
                };
                tokio::spawn(async move {
                    let head = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n");
                    if stream.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let mut seen = Vec::new();
                    let mut byte = [0_u8; 1];
                    while !seen.ends_with(b"\r\n\r\n") {
                        if stream.read_exact(&mut byte).await.is_err() {
                            return;
                        }
                        seen.push(byte[0]);
                    }
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                });
            }
        });
        (port, task)
    }
}

/// Reads one response from `stream`.
pub(crate) async fn read_response<R: AsyncBufReadExt + Unpin>(
    stream: &mut R,
    method: &str,
) -> Option<Response> {
    let mut line = String::new();
    if stream.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let status = line.split(' ').nth(1)?.parse().ok()?;
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if stream.read_line(&mut h).await.ok()? == 0 {
            return None;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (n, v) = h.split_once(':')?;
        headers.push((n.to_owned(), v.trim().to_owned()));
    }
    let find = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let mut body = Vec::new();
    let bodyless = method == "HEAD" || status == 204 || status == 304 || status / 100 == 1;
    if bodyless {
    } else if let Some(length) = find("content-length") {
        body.resize(length.parse().ok()?, 0);
        stream.read_exact(&mut body).await.ok()?;
    } else if find("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            stream.read_line(&mut size).await.ok()?;
            let size = usize::from_str_radix(size.trim(), 16).ok()?;
            if size == 0 {
                let mut end = String::new();
                stream.read_line(&mut end).await.ok()?;
                break;
            }
            let at = body.len();
            body.resize(at + size, 0);
            stream.read_exact(body.get_mut(at..)?).await.ok()?;
            let mut crlf = [0_u8; 2];
            stream.read_exact(&mut crlf).await.ok()?;
        }
    } else {
        let _ = stream.read_to_end(&mut body).await;
    }
    Some(Response {
        status,
        headers,
        body,
    })
}

// ---------------------------------------------------------------------------------------------
// A client that trusts any certificate, as a tool run with `curl -k` does.
