// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// One request the fake upstream received.
#[derive(Debug, Clone)]
pub(crate) struct Recorded {
    pub(crate) conn: usize,
    pub(crate) method: String,
    pub(crate) target: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Recorded {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn headers_named(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// What the fake upstream sends back.
#[derive(Debug, Clone)]
pub(crate) struct Reply {
    pub(crate) bytes: Vec<u8>,
    /// Close the connection after this reply.
    pub(crate) close: bool,
    /// Send one byte at a time with this pause (a slowloris server).
    pub(crate) trickle: Option<Duration>,
    /// Wait this long before replying.
    pub(crate) delay: Option<Duration>,
    /// Wait for a permit from this semaphore before replying (it is used up), so a test decides
    /// when the reply goes out instead of a timer.
    pub(crate) gate: Option<Arc<tokio::sync::Semaphore>>,
}

impl Reply {
    pub(crate) fn raw(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
            close: false,
            trickle: None,
            delay: None,
            gate: None,
        }
    }

    pub(crate) fn ok(body: &str) -> Self {
        Self::raw(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    pub(crate) fn status(code: u16, extra: &str, body: &str) -> Self {
        Self::raw(format!(
            "HTTP/1.1 {code} X\r\n{extra}content-length: {}\r\n\r\n{body}",
            body.len()
        ))
    }

    pub(crate) fn closing(mut self) -> Self {
        self.close = true;
        self
    }

    pub(crate) fn trickling(mut self, pause: Duration) -> Self {
        self.trickle = Some(pause);
        self
    }

    pub(crate) fn after(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    pub(crate) fn held_by(mut self, gate: &Arc<tokio::sync::Semaphore>) -> Self {
        self.gate = Some(Arc::clone(gate));
        self
    }
}

pub(crate) type Handler = Arc<dyn Fn(&Recorded) -> Reply + Send + Sync>;

/// A TLS (or plain) HTTP/1.1 server on loopback that records requests and answers by script.
pub(crate) struct FakeServer {
    pub(crate) addr: SocketAddr,
    /// Connections accepted (TCP).
    pub(crate) accepted: Arc<AtomicUsize>,
    /// TLS handshakes completed.
    pub(crate) handshakes: Arc<AtomicUsize>,
    pub(crate) requests: Arc<Mutex<Vec<Recorded>>>,
    task: JoinHandle<()>,
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeServer {
    pub(crate) async fn tls(config: Arc<rustls::ServerConfig>, handler: Handler) -> Self {
        Self::start(Some(config), handler, false).await
    }

    pub(crate) async fn plain(handler: Handler) -> Self {
        Self::start(None, handler, false).await
    }

    /// A TLS server that answers as soon as it has read a request's head, without reading the
    /// body (the recorded body is empty), as a server that refuses an upload does.
    pub(crate) async fn tls_answering_before_the_body(
        config: Arc<rustls::ServerConfig>,
        handler: Handler,
    ) -> Self {
        Self::start(Some(config), handler, true).await
    }

    async fn start(
        config: Option<Arc<rustls::ServerConfig>>,
        handler: Handler,
        before_body: bool,
    ) -> Self {
        let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let handshakes = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let task = {
            let accepted = Arc::clone(&accepted);
            let handshakes = Arc::clone(&handshakes);
            let requests = Arc::clone(&requests);
            tokio::spawn(async move {
                while let Ok((tcp, _)) = listener.accept().await {
                    let conn = accepted.fetch_add(1, Ordering::SeqCst);
                    let config = config.clone();
                    let handler = Arc::clone(&handler);
                    let requests = Arc::clone(&requests);
                    let handshakes = Arc::clone(&handshakes);
                    tokio::spawn(async move {
                        match config {
                            Some(config) => {
                                let Ok(tls) = TlsAcceptor::from(config).accept(tcp).await else {
                                    return;
                                };
                                handshakes.fetch_add(1, Ordering::SeqCst);
                                serve_http(tls, conn, handler, requests, before_body).await;
                            }
                            None => serve_http(tcp, conn, handler, requests, before_body).await,
                        }
                    });
                }
            })
        };
        Self {
            addr,
            accepted,
            handshakes,
            requests,
            task,
        }
    }

    pub(crate) fn recorded(&self) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

async fn serve_http<S: AsyncRead + AsyncWriteExt + Unpin>(
    stream: S,
    conn: usize,
    handler: Handler,
    requests: Arc<Mutex<Vec<Recorded>>>,
    before_body: bool,
) {
    let mut reader = BufReader::new(stream);
    loop {
        let Some(recorded) = read_request(&mut reader, conn, !before_body).await else {
            return;
        };
        requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(recorded.clone());
        let reply = handler(&recorded);
        if let Some(delay) = reply.delay {
            tokio::time::sleep(delay).await;
        }
        if let Some(gate) = &reply.gate
            && let Ok(permit) = gate.acquire().await
        {
            permit.forget();
        }
        let stream = reader.get_mut();
        match reply.trickle {
            Some(pause) => {
                // flake-ok: simulated trickling server, the pause between bytes is the behaviour under test.
                for byte in &reply.bytes {
                    if stream.write_all(&[*byte]).await.is_err() || stream.flush().await.is_err() {
                        return;
                    }
                    tokio::time::sleep(pause).await;
                }
            }
            None => {
                if stream.write_all(&reply.bytes).await.is_err() {
                    return;
                }
            }
        }
        let _ = stream.flush().await;
        if reply.close {
            let _ = stream.shutdown().await;
            return;
        }
    }
}

async fn read_request<S: AsyncRead + Unpin>(
    reader: &mut BufReader<S>,
    conn: usize,
    read_body: bool,
) -> Option<Recorded> {
    let mut line = String::new();
    if reader.read_line(&mut line).await.ok()? == 0 {
        return None;
    }
    let mut parts = line.trim_end().splitn(3, ' ');
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).await.ok()? == 0 {
            return None;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (name, value) = h.split_once(':')?;
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    let find = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let mut body = Vec::new();
    if !read_body {
        // The caller answers on the head alone.
    } else if let Some(length) = find("content-length") {
        body.resize(length.parse().ok()?, 0);
        reader.read_exact(&mut body).await.ok()?;
    } else if find("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).await.ok()?;
            let size = usize::from_str_radix(size.trim().split(';').next()?, 16).ok()?;
            if size == 0 {
                let mut end = String::new();
                reader.read_line(&mut end).await.ok()?;
                break;
            }
            let at = body.len();
            body.resize(at + size, 0);
            reader.read_exact(body.get_mut(at..)?).await.ok()?;
            let mut crlf = [0_u8; 2];
            reader.read_exact(&mut crlf).await.ok()?;
        }
    }
    Some(Recorded {
        conn,
        method,
        target,
        headers,
        body,
    })
}

// ---------------------------------------------------------------------------------------------
// The injector.

/// A server that records the bytes it receives and answers nothing.
pub(crate) struct RawServer {
    pub(crate) addr: SocketAddr,
    received: Arc<Mutex<Vec<u8>>>,
}

impl RawServer {
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = received.clone();
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let sink = sink.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = conn.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        sink.lock()
                            .unwrap()
                            .extend_from_slice(buf.get(..n).unwrap_or_default());
                    }
                });
            }
        });
        Self { addr, received }
    }

    pub(crate) fn received(&self) -> Vec<u8> {
        self.received.lock().unwrap().clone()
    }
}
