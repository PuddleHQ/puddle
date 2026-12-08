// SPDX-License-Identifier: AGPL-3.0-or-later
//! A fake Git host: the real `git http-backend` behind a TLS server whose root the test hands to
//! whoever must trust it. It records every request (the `Authorization` it saw, the HTTP version
//! it was spoken in) so a test can say what a client sent and what the proxy added.
//!
//! Policy, like a hosted service: a repository marked private answers `401` to a request with no
//! accepted token, and a push needs an accepted token whatever the repository. A token is
//! accepted as `Bearer <token>` or as the password of a `Basic` header (any user name), so the
//! shapes Puddle injects (`Basic x-access-token:<token>`, `Basic :<token>`) both pass.
//!
//! It also answers the small part of the Git LFS protocol a transfer needs: the batch endpoint
//! (`download` and `upload` with an `href` back on this host) and the object endpoint
//! (`GET` and `PUT`). Test code only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use super::LOCAL;

/// One request the host answered.
#[derive(Clone, Debug)]
pub struct Seen {
    /// `GET`, `POST`, ...
    pub method: String,
    /// The path and query as sent.
    pub target: String,
    /// The header fields, names lower-cased, in the order sent.
    pub headers: Vec<(String, String)>,
    /// `HTTP/1.1` or `HTTP/2`.
    pub version: &'static str,
    /// The status it answered.
    pub status: u16,
    /// The request body (the first 64 KiB).
    pub body: Vec<u8>,
}

impl Seen {
    /// The values of the header fields named `name` (any case).
    #[must_use]
    pub fn headers_named(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// Which HTTP versions the host offers through ALPN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Versions {
    /// `http/1.1` only.
    Http1,
    /// `h2` and `http/1.1`: a client that offers `h2` gets it.
    Both,
}

struct State {
    name: String,
    repos: PathBuf,
    accepts: AtomicUsize,
    seen: Mutex<Vec<Seen>>,
    tokens: Mutex<HashSet<String>>,
    private: Mutex<HashSet<String>>,
    objects: Mutex<HashMap<String, Vec<u8>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a [`GitHost`] presents itself.
#[derive(Clone, Debug)]
pub struct GitHostOptions {
    name: String,
    certificate_names: Vec<String>,
    versions: Versions,
    valid: (i32, i32),
}

impl GitHostOptions {
    /// A host answering to `name` with a certificate for it, valid from 2020 to 2090.
    #[must_use]
    pub fn new(name: &str, versions: Versions) -> Self {
        Self {
            name: name.to_owned(),
            certificate_names: vec![name.to_owned()],
            versions,
            valid: (2020, 2090),
        }
    }

    /// The certificate names `cert_name` instead of the host's name (a host with a wrong-name
    /// certificate).
    #[must_use]
    pub fn certificate_for(mut self, cert_name: &str) -> Self {
        self.certificate_names = vec![cert_name.to_owned()];
        self
    }

    /// The certificate also names `name` (another name the same server answers to).
    #[must_use]
    pub fn also_for(mut self, name: &str) -> Self {
        self.certificate_names.push(name.to_owned());
        self
    }

    /// The certificate is valid from the start of year `from` to the start of year `to`.
    #[must_use]
    pub fn valid_between(mut self, from: i32, to: i32) -> Self {
        self.valid = (from, to);
        self
    }
}

/// The fake host. Stops when dropped.
pub struct GitHost {
    addr: SocketAddr,
    root: CertificateDer<'static>,
    state: Arc<State>,
    dir: tempfile::TempDir,
    task: JoinHandle<()>,
}

impl Drop for GitHost {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Whether `git` is on the path; a missing one skips the test unless `PUDDLE_REQUIRE_TOOLS` is
/// set (CI sets it).
///
/// # Panics
/// When `git` is missing and `PUDDLE_REQUIRE_TOOLS` is set.
#[must_use]
pub fn git_available() -> bool {
    let found = std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok();
    assert!(
        found || std::env::var_os("PUDDLE_REQUIRE_TOOLS").is_none(),
        "PUDDLE_REQUIRE_TOOLS is set but git is not on the path"
    );
    if !found {
        // skip-ok: the assert above already failed when PUDDLE_REQUIRE_TOOLS is set
        eprintln!("skipped: git not found");
    }
    found
}

/// The variables git sets for the repository a hook runs in (`git rev-parse --local-env-vars`); none
/// of them is for the repositories the fake host and its callers make.
const REPOSITORY_VARIABLES: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// A `git` command with the repository variables of a running hook removed, no askpass helper and no user or system
/// configuration, so it behaves the same on every machine.
#[must_use]
pub fn clean_git(home: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    for key in REPOSITORY_VARIABLES {
        command.env_remove(key);
    }
    command
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        // An editor's askpass helper, inherited from the developer's shell, would answer a
        // refused client with a dialog instead of the refusal.
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .stdin(Stdio::null());
    command
}

fn run(mut command: std::process::Command) {
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}: {stderr}");
}

impl GitHost {
    /// Starts the host answering to `name`, over a root made for the run.
    pub async fn start(name: &str, versions: Versions) -> Self {
        Self::start_with(&GitHostOptions::new(name, versions)).await
    }

    /// Starts the host the options describe.
    pub async fn start_with(options: &GitHostOptions) -> Self {
        let name = options.name.as_str();
        let dir = tempfile::Builder::new()
            .prefix(super::Prefix::new("githost").as_str())
            .tempdir()
            .unwrap();
        let repos = dir.path().join("repos");
        std::fs::create_dir_all(&repos).unwrap();
        let (root, config) = tls_config(
            "Puddle fake git host root",
            &options.certificate_names,
            options.versions,
            options.valid,
        );
        let state = Arc::new(State {
            name: name.to_owned(),
            repos,
            accepts: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
            tokens: Mutex::new(HashSet::new()),
            private: Mutex::new(HashSet::new()),
            objects: Mutex::new(HashMap::new()),
        });
        let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(accept_loop(
            listener,
            TlsAcceptor::from(config),
            state.clone(),
        ));
        Self {
            addr,
            root,
            state,
            dir,
            task,
        }
    }

    /// Where the host listens.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The root that signed the host's certificate.
    #[must_use]
    pub fn root(&self) -> &CertificateDer<'static> {
        &self.root
    }

    /// A folder for the caller's own files, removed with the host.
    #[must_use]
    pub fn scratch(&self) -> &Path {
        self.dir.path()
    }

    /// Accepts `token` from now on.
    pub fn accept_token(&self, token: &str) {
        lock(&self.state.tokens).insert(token.to_owned());
    }

    /// Stops accepting `token` (a revoked one).
    pub fn revoke_token(&self, token: &str) {
        lock(&self.state.tokens).remove(token);
    }

    /// Makes a bare repository `owner/name` (`name` without `.git`) on branch `main` with one
    /// commit holding `README`, and `private` or not.
    pub fn add_repo(&self, repo: &str, private: bool) {
        let path = self.repo_path(repo);
        std::fs::create_dir_all(&path).unwrap();
        let home = self.scratch().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("gitconfig"), "").unwrap();
        let git = |args: &[&str], cwd: &Path| {
            let mut command = clean_git(&home);
            command.current_dir(cwd).args(args);
            run(command);
        };
        git(&["init", "-q", "--bare", "-b", "main"], &path);
        git(&["config", "http.receivepack", "true"], &path);
        let work = self
            .scratch()
            .join(format!("seed-{}", repo.replace('/', "-")));
        std::fs::create_dir_all(&work).unwrap();
        git(&["init", "-q", "-b", "main"], &work);
        std::fs::write(work.join("README"), format!("{repo}\n")).unwrap();
        git(&["add", "README"], &work);
        git(
            &[
                "-c",
                "user.name=seed",
                "-c",
                "user.email=seed@example.org",
                "commit",
                "-q",
                "-m",
                "seed",
            ],
            &work,
        );
        git(&["push", "-q", path.to_str().unwrap(), "main"], &work);
        if private {
            lock(&self.state.private).insert(repo.to_owned());
        }
    }

    /// The bare repository `owner/name`.
    #[must_use]
    pub fn repo_path(&self, repo: &str) -> PathBuf {
        self.state.repos.join(format!("{repo}.git"))
    }

    /// How many TCP connections the host has accepted, whether or not the TLS handshake finished.
    #[must_use]
    pub fn accepts(&self) -> usize {
        self.state.accepts.load(Ordering::SeqCst)
    }

    /// Every request answered so far.
    #[must_use]
    pub fn seen(&self) -> Vec<Seen> {
        lock(&self.state.seen).clone()
    }

    /// The stored LFS object `oid`, if one was uploaded.
    #[must_use]
    pub fn lfs_object(&self, oid: &str) -> Option<Vec<u8>> {
        lock(&self.state.objects).get(oid).cloned()
    }
}

/// A root made for the run and a leaf for `names` signed by it, valid from the start of year
/// `valid.0` to the start of year `valid.1`: the root, the leaf and the leaf's key.
pub(super) fn issue(
    root_name: &str,
    names: &[String],
    valid: (i32, i32),
) -> (rcgen::Certificate, rcgen::Certificate, rcgen::KeyPair) {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    // A real root says it may sign certificates; Python 3.13 and newer refuse one that does not.
    ca.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    ca.distinguished_name
        .push(rcgen::DnType::CommonName, root_name);
    let ca_cert = ca.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(ca, ca_key);
    let mut leaf = rcgen::CertificateParams::new(names.to_vec()).unwrap();
    leaf.distinguished_name.push(
        rcgen::DnType::CommonName,
        names.first().cloned().unwrap_or_default(),
    );
    // Names the issuer, as every public and company certificate does; Python 3.13 and newer refuse
    // a chain without it.
    leaf.use_authority_key_identifier_extension = true;
    leaf.not_before = rcgen::date_time_ymd(valid.0, 1, 1);
    leaf.not_after = rcgen::date_time_ymd(valid.1, 1, 1);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = leaf.signed_by(&key, &issuer).unwrap();
    (ca_cert, cert, key)
}

/// A root, and a server configuration for a leaf signed by it for `name`.
#[expect(
    deprecated,
    reason = "ring-only tree; rustls 0.23.48 deprecates the ring provider"
)]
pub(super) fn tls_config(
    root_name: &str,
    names: &[String],
    versions: Versions,
    valid: (i32, i32),
) -> (CertificateDer<'static>, Arc<rustls::ServerConfig>) {
    let (ca_cert, cert, key) = issue(root_name, names, valid);
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::from(key))
    .unwrap();
    config.alpn_protocols = match versions {
        Versions::Http1 => vec![b"http/1.1".to_vec()],
        Versions::Both => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    };
    (ca_cert.der().clone(), Arc::new(config))
}

async fn accept_loop(listener: TcpListener, acceptor: TlsAcceptor, state: Arc<State>) {
    // Dropped with this task when `Drop` aborts it, which aborts the connections it still serves.
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let tcp = super::accepted(&listener).await;
        while connections.try_join_next().is_some() {}
        state.accepts.fetch_add(1, Ordering::SeqCst);
        let acceptor = acceptor.clone();
        let state = state.clone();
        connections.spawn(async move {
            let Ok(tls) = acceptor.accept(tcp).await else {
                return;
            };
            let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
            let version = if h2 { "HTTP/2" } else { "HTTP/1.1" };
            let service = service_fn(move |request| {
                let state = state.clone();
                async move { Ok::<_, std::convert::Infallible>(handle(&state, request, version).await) }
            });
            let io = TokioIo::new(tls);
            if h2 {
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(io, service)
                    .await;
            } else {
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(io, service)
                    .await;
            }
        });
    }
}

type Reply = Response<Full<Bytes>>;

fn reply(status: u16, headers: &[(&str, &str)], body: impl Into<Bytes>) -> Reply {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder.body(Full::new(body.into())).unwrap()
}

async fn handle(state: &State, request: Request<Incoming>, version: &'static str) -> Reply {
    let (parts, body) = request.into_parts();
    let body = body
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let mut headers: Vec<(String, String)> = parts
        .headers
        .iter()
        .map(|(n, v)| {
            (
                n.as_str().to_owned(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    if let Some(authority) = parts.uri.authority() {
        // HTTP/2's `:authority` is the one place a Host lives.
        headers.insert(0, ("host".to_owned(), authority.to_string()));
    }
    let target = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string);
    let method = parts.method.as_str().to_owned();
    let answer = answer(state, &method, &target, &headers, &body).await;
    lock(&state.seen).push(Seen {
        method,
        target,
        headers,
        version,
        status: answer.status().as_u16(),
        body: body.iter().copied().take(64 * 1024).collect(),
    });
    answer
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The token an `Authorization` carries, if the host accepts it; the user it stands for.
fn authenticate(state: &State, authorization: Option<&str>) -> Option<String> {
    let value = authorization?;
    let token = if let Some(token) = value.strip_prefix("Bearer ") {
        token.to_owned()
    } else {
        let encoded = value.strip_prefix("Basic ")?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        let text = String::from_utf8(decoded).ok()?;
        text.split_once(':')?.1.to_owned()
    };
    lock(&state.tokens)
        .contains(&token)
        .then(|| format!("user-of-{}", token.len()))
}

/// Splits `/owner/name.git/rest` into the repository (`owner/name`) and the rest.
fn split_repo(path: &str) -> Option<(String, &str)> {
    let rest = path.strip_prefix('/')?;
    let (owner, rest) = rest.split_once('/')?;
    let end = rest
        .find(".git/")
        .or_else(|| rest.strip_suffix(".git").map(str::len))?;
    let (name, tail) = (&rest[..end], &rest[end + ".git".len()..]);
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some((format!("{owner}/{name}"), tail))
}

/// `git http-backend` with the host's own `HOME` and global config, so the developer's `~/.gitconfig`
/// (`uploadpack.hideRefs`, `core.hooksPath`, ...) does not configure the fake server.
fn http_backend_command(repos: &Path) -> Command {
    let home = repos.parent().unwrap_or(repos).join("home");
    let mut command = Command::new("git");
    for key in REPOSITORY_VARIABLES {
        command.env_remove(key);
    }
    command
        .arg("http-backend")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"));
    command
}

async fn answer(
    state: &State,
    method: &str,
    target: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Reply {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let Some((repo, tail)) = split_repo(path) else {
        return reply(
            404,
            &[("content-type", "text/plain")],
            "not a repository path",
        );
    };
    let write = query.contains("service=git-receive-pack")
        || tail.ends_with("/git-receive-pack")
        || (tail.contains("/info/lfs/objects/") && method == "PUT")
        || (tail.ends_with("/info/lfs/objects/batch") && lfs_operation(body) == "upload");
    if repo.ends_with("/moved") {
        // A repository that has moved: the redirect points at another host.
        return reply(
            302,
            &[
                ("location", "https://evil.test/acme/web.git/info/refs"),
                ("content-type", "text/plain"),
            ],
            "moved",
        );
    }
    let private = lock(&state.private).contains(&repo);
    let user = authenticate(state, header(headers, "authorization"));
    if (private || write) && user.is_none() {
        return reply(
            401,
            &[
                ("www-authenticate", "Basic realm=\"fake git host\""),
                ("content-type", "text/plain"),
            ],
            "Authentication required",
        );
    }
    if let Some(oid) = tail.strip_prefix("/info/lfs/objects/") {
        return lfs(state, method, &repo, oid, body);
    }
    backend(state, method, path, query, headers, body, user.as_deref()).await
}

fn lfs_operation(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("operation")
                .and_then(|o| o.as_str().map(str::to_owned))
        })
        .unwrap_or_default()
}

fn lfs(state: &State, method: &str, repo: &str, oid: &str, body: &[u8]) -> Reply {
    match (method, oid) {
        ("POST", "batch") => {
            let value: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let operation = value
                .get("operation")
                .and_then(|o| o.as_str())
                .unwrap_or("download");
            let objects: Vec<serde_json::Value> = value
                .get("objects")
                .and_then(|o| o.as_array())
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|object| {
                    let oid = object.get("oid").and_then(|o| o.as_str()).unwrap_or_default();
                    let size = object.get("size").cloned().unwrap_or_default();
                    let href = format!("https://{}/{repo}.git/info/lfs/objects/{oid}", state.name);
                    let mut actions = BTreeMap::new();
                    actions.insert(operation, serde_json::json!({ "href": href, "header": {} }));
                    serde_json::json!({ "oid": oid, "size": size, "authenticated": true, "actions": actions })
                })
                .collect();
            let out = serde_json::json!({ "transfer": "basic", "objects": objects });
            reply(
                200,
                &[("content-type", "application/vnd.git-lfs+json")],
                out.to_string(),
            )
        }
        ("PUT", oid) => {
            lock(&state.objects).insert(oid.to_owned(), body.to_vec());
            reply(200, &[("content-type", "text/plain")], "stored")
        }
        ("GET", oid) => match lock(&state.objects).get(oid) {
            Some(object) => reply(
                200,
                &[("content-type", "application/octet-stream")],
                object.clone(),
            ),
            None => reply(404, &[("content-type", "text/plain")], "no such object"),
        },
        _ => reply(405, &[("content-type", "text/plain")], "method not allowed"),
    }
}

/// Runs `git http-backend` as CGI for one request.
async fn backend(
    state: &State,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &[u8],
    user: Option<&str>,
) -> Reply {
    let mut body = body.to_vec();
    if header(headers, "content-encoding") == Some("gzip") {
        use std::io::Read as _;
        let mut plain = Vec::new();
        if flate2::read::GzDecoder::new(body.as_slice())
            .read_to_end(&mut plain)
            .is_err()
        {
            return reply(400, &[], "bad gzip");
        }
        body = plain;
    }
    let mut command = http_backend_command(&state.repos);
    command
        .env("GIT_PROJECT_ROOT", &state.repos)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("REMOTE_ADDR", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(content_type) = header(headers, "content-type") {
        command.env("CONTENT_TYPE", content_type);
    }
    if let Some(protocol) = header(headers, "git-protocol") {
        command.env("GIT_PROTOCOL", protocol);
    }
    if let Some(user) = user {
        command.env("REMOTE_USER", user);
    }
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let feed = async move {
        let _ = stdin.write_all(&body).await;
        drop(stdin);
    };
    let read = async move {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out).await;
        out
    };
    let ((), out) = tokio::join!(feed, read);
    let _ = child.wait().await;
    cgi_response(&out)
}

/// A CGI document (header lines, a blank line, the body) as a response.
fn cgi_response(out: &[u8]) -> Reply {
    let split = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| (at, 4))
        .or_else(|| out.windows(2).position(|w| w == b"\n\n").map(|at| (at, 2)));
    let Some((at, gap)) = split else {
        return reply(500, &[("content-type", "text/plain")], "no CGI headers");
    };
    let head = String::from_utf8_lossy(out.get(..at).unwrap_or_default()).into_owned();
    let body = out.get(at + gap..).unwrap_or_default().to_vec();
    let mut status = 200;
    let mut builder = Response::builder();
    for (name, value) in head.lines().filter_map(|line| line.split_once(':')) {
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            status = value
                .split(' ')
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(200);
        } else {
            builder = builder.header(name.trim(), value);
        }
    }
    builder
        .status(status)
        .body(Full::new(Bytes::from(body)))
        .unwrap()
}

/// A tiny HTTP proxy that sends each `CONNECT` tunnel, and each plain-HTTP request named by an
/// absolute URI, to the address registered for the name (or the `name:port`) in its target: the
/// company proxy that is the only one who knows the fake hosts' names. Any other name is
/// connected to as it stands. Stops when dropped.
pub struct NameProxy {
    port: u16,
    names: Arc<Mutex<Vec<(String, SocketAddr)>>>,
    connects: Arc<Mutex<Vec<String>>>,
    /// `true` while the route is down: see [`NameProxy::set_outage`].
    outage: Arc<tokio::sync::watch::Sender<bool>>,
    task: JoinHandle<()>,
}

impl Drop for NameProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The address registered for `authority` (`host:port`): an entry for the whole authority first,
/// then one for the bare name.
fn held(names: &[(String, SocketAddr)], authority: &str) -> Option<SocketAddr> {
    let name = authority.rsplit_once(':').map_or(authority, |(n, _)| n);
    [authority, name]
        .iter()
        .find_map(|wanted| names.iter().find(|(n, _)| n == wanted).map(|(_, a)| *a))
}

/// `head` (a request head ending in a blank line) without its `Proxy-*` header lines: they are
/// for the proxy, and a server that receives a sign-in token meant for the proxy may refuse.
fn without_proxy_headers(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let mut out = String::new();
    for line in text.split_inclusive("\r\n") {
        if !line.to_ascii_lowercase().starts_with("proxy-") {
            out.push_str(line);
        }
    }
    out.into_bytes()
}

/// Whether the host of `authority` (`host:port`) is under a top-level name that RFC 6761
/// reserves and never resolves: `.test` and `.invalid`.
fn is_reserved_name(authority: &str) -> bool {
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    let top = host
        .trim_end_matches('.')
        .rsplit_once('.')
        .map(|(_, top)| top);
    top.is_some_and(|top| top.eq_ignore_ascii_case("test") || top.eq_ignore_ascii_case("invalid"))
}

/// The `host:port` an absolute `http://` URI names (port 80 when it has none); the text itself
/// when it is no such URI.
fn plain_authority(target: &str) -> String {
    let Some(rest) = target.strip_prefix("http://") else {
        return target.to_owned();
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.contains(':') {
        authority.to_owned()
    } else {
        format!("{authority}:80")
    }
}

impl NameProxy {
    /// Starts a proxy that sends tunnels to `names` (`name`, address) to those addresses.
    pub async fn start(names: &[(&str, SocketAddr)]) -> Self {
        let names: Arc<Mutex<Vec<(String, SocketAddr)>>> = Arc::new(Mutex::new(
            names.iter().map(|(n, a)| ((*n).to_owned(), *a)).collect(),
        ));
        let listener = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let connects = Arc::new(Mutex::new(Vec::new()));
        let seen = connects.clone();
        let names_for_self = names.clone();
        let outage = Arc::new(tokio::sync::watch::channel(false).0);
        let outage_for_self = outage.clone();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let mut client = super::accepted(&listener).await;
                while connections.try_join_next().is_some() {}
                let seen = seen.clone();
                let names = names.clone();
                let outage = outage.clone();
                connections.spawn(async move {
                    // A client that signs in to the proxy first (Kerberos, on Windows) sends a
                    // probe request for a name that does not exist and waits for any answer on
                    // the same connection, before it sends the real request.
                    let (head, tunnel, authority) = loop {
                        let mut head = Vec::new();
                        let mut byte = [0_u8; 1];
                        while !head.ends_with(b"\r\n\r\n") {
                            if client.read_exact(&mut byte).await.is_err() {
                                return;
                            }
                            head.extend_from_slice(&byte);
                        }
                        let text = String::from_utf8_lossy(&head).into_owned();
                        let mut words = text.split_whitespace();
                        let tunnel = words.next() == Some("CONNECT");
                        let target_word = words.next().unwrap_or_default();
                        // A plain-HTTP request names its destination in an absolute URI.
                        let authority = if tunnel {
                            target_word.to_owned()
                        } else {
                            plain_authority(target_word)
                        };
                        if !tunnel && authority.starts_with("puddle.invalid:") {
                            if client
                                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                                .await
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                        break (head, tunnel, authority);
                    };
                    lock(&seen).push(authority.clone());
                    if *outage.borrow() {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                        return;
                    }
                    let target = held(&lock(&names), &authority);
                    // A name the fake internet does not hold goes where it says, as through any
                    // open company proxy (the image pull goes through the same chain).
                    let connected = match target {
                        Some(target) => TcpStream::connect(target).await,
                        // Names under `.test` and `.invalid` never resolve (RFC 6761), so the
                        // answer is known without asking the machine's resolver, which on a
                        // host with a dead or slow DNS takes seconds to say the same.
                        None if is_reserved_name(&authority) => {
                            Err(std::io::Error::other("a reserved name does not resolve"))
                        }
                        None => TcpStream::connect(authority.as_str()).await,
                    };
                    let Ok(mut upstream) = connected else {
                        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                        return;
                    };
                    if tunnel {
                        let _ = client
                            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                            .await;
                    } else if upstream
                        .write_all(&without_proxy_headers(&head))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let mut down = outage.subscribe();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
                        _ = down.wait_for(|down| *down) => {}
                    }
                });
            }
        });
        Self {
            port,
            names: names_for_self,
            connects,
            outage: outage_for_self,
            task,
        }
    }

    /// Sends tunnels for `name` (or for `name:port` only, which wins over the bare name) to
    /// `target` from now on, replacing an earlier route for the same name.
    pub fn route(&self, name: &str, target: SocketAddr) {
        let mut names = lock(&self.names);
        names.retain(|(n, _)| n != name);
        names.push((name.to_owned(), target));
    }

    /// Takes the route down (`true`) or brings it back (`false`), as a portable computer that lost its
    /// network does: tunnels that are open end at once, a new one is answered `502`, and
    /// nothing about the registered names changes.
    pub fn set_outage(&self, down: bool) {
        self.outage.send_replace(down);
    }

    /// The port the proxy listens on (on `127.0.0.1`).
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The `CONNECT` targets seen so far (`host:port`).
    #[must_use]
    pub fn connects(&self) -> Vec<String> {
        lock(&self.connects).clone()
    }
}

#[cfg(test)]
mod tests;
