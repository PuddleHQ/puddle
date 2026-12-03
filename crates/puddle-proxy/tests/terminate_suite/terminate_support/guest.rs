// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

pub(crate) struct Guest {
    pub(super) link: Arc<Link>,
    ca: Arc<WorkspaceCa>,
    in_container: bool,
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.link.close();
    }
}

/// The guest's yamux session to its route, dialled when the first stream is opened and that
/// stream opened at once, as the agent does. The host drops a session that sends nothing within
/// its first-byte timeout (30 s), so a session dialled before a slow tool starts would be gone by
/// the time the tool connects.
pub(super) struct Link {
    pub(super) endpoint: PathBuf,
    pub(super) control: tokio::sync::OnceCell<Control>,
    pub(super) driver: Mutex<Option<JoinHandle<()>>>,
}

impl Link {
    /// A new stream on the session, or `None` once the session is gone.
    pub(super) async fn open_stream(&self) -> Option<StreamHandle> {
        let control = self
            .control
            .get_or_init(|| async {
                let conn = puddle_ipc::connect(&self.endpoint).await.unwrap();
                let mut session = Session::new_client(conn, client_config());
                let control = session.control();
                let driver =
                    tokio::spawn(async move { while let Some(Ok(_)) = session.next().await {} });
                *self.driver.lock().unwrap_or_else(PoisonError::into_inner) = Some(driver);
                control
            })
            .await;
        control.clone().open_stream().await.ok()
    }

    fn close(&self) {
        let driver = self
            .driver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(driver) = driver {
            driver.abort();
        }
    }
}

impl Guest {
    pub(super) fn new(route: &Route, ca: Arc<WorkspaceCa>) -> Self {
        Self {
            link: Arc::new(Link {
                endpoint: route.endpoint().path().to_owned(),
                control: tokio::sync::OnceCell::new(),
                driver: Mutex::new(None),
            }),
            ca,
            in_container: false,
        }
    }

    /// A new stream into the route, as the agent opens one for each connection it relays.
    pub(crate) async fn open_stream(&self) -> StreamHandle {
        self.link
            .open_stream()
            .await
            .expect("the guest's session to the route is up")
    }

    /// A client the agent marks as being in a container: its `CONNECT`s carry the origin header.
    pub(crate) fn in_container(mut self) -> Self {
        self.in_container = true;
        self
    }

    /// A TLS client config trusting `roots` only.
    pub(crate) fn client_config(
        roots: &[CertificateDer<'static>],
        alpn: &[&[u8]],
    ) -> rustls::ClientConfig {
        let mut store = rustls::RootCertStore::empty();
        for root in roots {
            store.add(root.clone()).unwrap();
        }
        let mut config = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(store)
            .with_no_client_auth();
        config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
        config
    }

    /// Opens a `CONNECT authority` tunnel; the status line and the tunnel's stream.
    pub(crate) async fn connect_to(&mut self, authority: &str) -> (u16, BufReader<StreamHandle>) {
        self.connect_with(authority, &[]).await
    }

    /// [`Self::connect_to`] with `headers` (whole lines without the line end) on the `CONNECT`.
    pub(crate) async fn connect_with(
        &mut self,
        authority: &str,
        headers: &[&str],
    ) -> (u16, BufReader<StreamHandle>) {
        let mut stream = self.open_stream().await;
        let mut extra = if self.in_container {
            format!("{ORIGIN_HEADER}: {CONTAINER}\r\n")
        } else {
            String::new()
        };
        for header in headers {
            extra.push_str(header);
            extra.push_str("\r\n");
        }
        stream
            .write_all(
                format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n{extra}\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let code = line.split(' ').nth(1).unwrap().parse().unwrap();
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).await.unwrap();
            if h == "\r\n" || h.is_empty() {
                return (code, reader);
            }
        }
    }

    /// `CONNECT authority`, then a TLS handshake that trusts the workspace CA, with `sni` as the
    /// name asked for (the authority's host by default).
    pub(crate) async fn tls(&mut self, authority: &str, sni: Option<&str>) -> io::Result<Client> {
        self.tls_with(authority, sni, &[b"http/1.1"], true).await
    }

    pub(crate) async fn tls_with(
        &mut self,
        authority: &str,
        sni: Option<&str>,
        alpn: &[&[u8]],
        send_sni: bool,
    ) -> io::Result<Client> {
        let (code, reader) = self.connect_to(authority).await;
        assert_eq!(code, 200, "CONNECT {authority}");
        self.tls_over(reader, authority, sni, alpn, send_sni).await
    }

    /// The TLS handshake of [`Self::tls_with`], on a `CONNECT` that has been answered already.
    pub(crate) async fn tls_over(
        &self,
        reader: BufReader<StreamHandle>,
        authority: &str,
        sni: Option<&str>,
        alpn: &[&[u8]],
        send_sni: bool,
    ) -> io::Result<Client> {
        let roots = [self.ca.certificate().der().clone()];
        let mut config = Self::client_config(&roots, alpn);
        config.enable_sni = send_sni;
        let name = sni.unwrap_or_else(|| authority.rsplit_once(':').unwrap().0);
        let tls = TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from(name.to_owned()).unwrap(), reader)
            .await?;
        Ok(Client {
            alpn: tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec),
            stream: BufReader::new(tls),
        })
    }

    /// A TLS handshake to `authority` trusting `roots` (for spliced hosts).
    pub(crate) async fn tls_trusting(
        &mut self,
        authority: &str,
        roots: &[CertificateDer<'static>],
    ) -> io::Result<Client> {
        let (code, reader) = self.connect_to(authority).await;
        assert_eq!(code, 200);
        let config = Self::client_config(roots, &[b"http/1.1"]);
        let name = authority.rsplit_once(':').unwrap().0.to_owned();
        let tls = TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from(name).unwrap(), reader)
            .await?;
        Ok(Client {
            alpn: None,
            stream: BufReader::new(tls),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// A raw HTTP/1.1 client over the guest's TLS stream.

pub(crate) type TlsStream = tokio_rustls::client::TlsStream<BufReader<StreamHandle>>;

pub(crate) struct Client {
    pub(crate) alpn: Option<Vec<u8>>,
    pub(crate) stream: BufReader<TlsStream>,
}

#[derive(Debug)]
pub(crate) struct Response {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Response {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

impl Client {
    pub(crate) async fn send(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
        self.stream.flush().await.unwrap();
    }

    /// Sends `GET path` with `Host: host` and reads the response.
    pub(crate) async fn get(&mut self, host: &str, path: &str) -> Response {
        self.send(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .await;
        self.response("GET").await
    }

    pub(crate) async fn response(&mut self, method: &str) -> Response {
        self.try_response(method).await.expect("a response")
    }

    pub(crate) async fn try_response(&mut self, method: &str) -> Option<Response> {
        read_response(&mut self.stream, method).await
    }

    /// Closes the TLS connection cleanly, as a client that is done.
    pub(crate) async fn close(mut self) {
        let _ = self.stream.shutdown().await;
        let mut rest = Vec::new();
        let _ =
            tokio::time::timeout(Duration::from_secs(2), self.stream.read_to_end(&mut rest)).await;
    }

    /// Whether the server side has closed the connection.
    pub(crate) async fn closed(&mut self) -> bool {
        let mut byte = [0_u8; 1];
        matches!(
            tokio::time::timeout(Duration::from_secs(2), self.stream.read(&mut byte)).await,
            Ok(Ok(0) | Err(_))
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Logs, to prove no secret reaches them.
