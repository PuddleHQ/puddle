// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::HashMap;

use super::*;

#[test]
fn oci_config_becomes_puddles_image_config() {
    let oci = microsandbox_image::ImageConfig {
        env: vec![
            "PATH=/usr/bin:/bin".into(),
            "EMPTY=".into(),
            "A=b=c".into(),
            "BARE".into(),
        ],
        cmd: Some(vec!["bash".into()]),
        entrypoint: Some(vec!["dockerd-entrypoint.sh".into()]),
        working_dir: Some("/src".into()),
        user: Some("vscode".into()),
        labels: HashMap::from([
            ("devcontainer.metadata".to_owned(), "[]".to_owned()),
            ("a".to_owned(), "1".to_owned()),
        ]),
        ..Default::default()
    };
    let c = convert(oci);
    assert_eq!(c.entrypoint, ["dockerd-entrypoint.sh"]);
    assert_eq!(c.cmd, ["bash"]);
    assert_eq!(c.env_var("PATH"), Some("/usr/bin:/bin"));
    assert_eq!(c.env_var("EMPTY"), Some(""));
    assert_eq!(c.env_var("A"), Some("b=c"));
    assert_eq!(c.env_var("BARE"), Some(""));
    assert_eq!(c.working_dir.as_deref(), Some("/src"));
    assert_eq!(c.user.as_deref(), Some("vscode"));
    assert_eq!(
        c.labels.keys().collect::<Vec<_>>(),
        ["a", "devcontainer.metadata"]
    );
}

#[derive(Debug)]
struct Layer(&'static str, Option<Box<Self>>);

impl std::fmt::Display for Layer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Layer {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.1
            .as_deref()
            .map(|l| -> &(dyn std::error::Error + 'static) { l })
    }
}

#[test]
fn an_error_shows_its_causes_once_each() {
    let err = Layer(
        "error sending request",
        Some(Box::new(Layer(
            "client error (Connect)",
            Some(Box::new(Layer(
                "invalid peer certificate: UnknownIssuer",
                None,
            ))),
        ))),
    );
    assert_eq!(
        chain(&err),
        "error sending request: client error (Connect): invalid peer certificate: UnknownIssuer"
    );
    let repeats = Layer("registry error: boom", Some(Box::new(Layer("boom", None))));
    assert_eq!(chain(&repeats), "registry error: boom");
}

#[test]
fn puddles_roots_come_after_msbs_own() {
    let roots = ["-----BEGIN CERTIFICATE-----\nA\n".to_owned()];
    assert_eq!(
        with_roots(vec![b"msb".to_vec()], &roots),
        [b"msb".to_vec(), roots[0].as_bytes().to_vec()]
    );
    assert_eq!(with_roots(Vec::new(), &[]), Vec::<Vec<u8>>::new());
}

#[test]
fn missing_and_empty_fields_are_none_or_empty() {
    let c = convert(microsandbox_image::ImageConfig {
        working_dir: Some(String::new()),
        user: Some(String::new()),
        ..Default::default()
    });
    assert!(c.entrypoint.is_empty() && c.cmd.is_empty() && c.env.is_empty());
    assert_eq!(c.working_dir, None);
    assert_eq!(c.user, None);
    assert!(c.labels.is_empty());
}

fn resolved(layers: usize, total: Option<u64>) -> MsbPull {
    MsbPull::Resolved {
        reference: "img".into(),
        manifest_digest: "sha256:m".into(),
        layer_count: layers,
        total_download_bytes: total,
    }
}

fn downloading(layer_index: usize, downloaded_bytes: u64, total_bytes: Option<u64>) -> MsbPull {
    MsbPull::LayerDownloadProgress {
        layer_index,
        digest: "sha256:l".into(),
        downloaded_bytes,
        total_bytes,
    }
}

fn unpacking(layer_index: usize, bytes_read: u64, total_bytes: u64) -> MsbPull {
    MsbPull::LayerMaterializeProgress {
        layer_index,
        bytes_read,
        total_bytes,
    }
}

#[test]
fn layers_downloading_side_by_side_add_up_against_the_manifest_total() {
    let mut tally = Tally::default();
    let first = tally.apply(&resolved(2, Some(1000))).unwrap();
    assert_eq!(
        first,
        PullProgress {
            phase: PullPhase::Downloading,
            done: 0,
            total: Some(1000)
        }
    );
    tally.apply(&downloading(0, 100, Some(600)));
    let now = tally.apply(&downloading(1, 250, Some(400))).unwrap();
    assert_eq!((now.done, now.total), (350, Some(1000)));
    let later = tally.apply(&downloading(0, 600, Some(600))).unwrap();
    assert_eq!(later.done, 850, "a layer's count replaces its earlier one");
}

#[test]
fn a_manifest_without_sizes_gets_its_total_from_the_layers_once_all_said_theirs() {
    let mut tally = Tally::default();
    tally.apply(&resolved(2, None));
    let one = tally.apply(&downloading(0, 10, Some(100))).unwrap();
    assert_eq!(one.total, None, "one layer's size is not the image's");
    let both = tally.apply(&downloading(1, 10, Some(300))).unwrap();
    assert_eq!((both.done, both.total), (20, Some(400)));
}

#[test]
fn unpacking_counts_from_zero_and_names_a_total_only_when_every_layer_has_one() {
    let mut tally = Tally::default();
    tally.apply(&resolved(2, Some(10)));
    let first = tally.apply(&unpacking(0, 50, 200)).unwrap();
    assert_eq!(first.phase, PullPhase::Unpacking);
    assert_eq!((first.done, first.total), (50, None));
    let second = tally.apply(&unpacking(1, 0, 100)).unwrap();
    assert_eq!((second.done, second.total), (50, Some(300)));
}

#[test]
fn events_that_move_no_count_report_nothing() {
    let mut tally = Tally::default();
    assert_eq!(tally.apply(&MsbPull::StitchComplete), None);
    assert_eq!(
        tally.apply(&MsbPull::Resolving {
            reference: "img".into()
        }),
        None
    );
}

#[test]
fn a_finished_layer_counts_as_fully_downloaded_and_gives_its_size() {
    let mut tally = Tally::default();
    tally.apply(&resolved(1, None));
    let done = tally
        .apply(&MsbPull::LayerDownloadComplete {
            layer_index: 0,
            digest: "sha256:l".into(),
            downloaded_bytes: 300,
        })
        .unwrap();
    assert_eq!((done.done, done.total), (300, Some(300)));
}

#[tokio::test]
async fn dropping_the_guard_ends_a_task_that_has_not_finished() {
    let task = tokio::spawn(std::future::pending::<()>());
    let probe = task.abort_handle();
    drop(EndsOnDrop(task));
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    assert!(probe.is_finished());
}

/// A real connect failure from the client the registry client is built on: nothing listens on
/// the port.
async fn refused_connect() -> reqwest::Error {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    reqwest::get(format!("http://127.0.0.1:{port}/v2/"))
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_failed_connect_says_which_registry_could_not_be_reached() {
    let err = ImageError::Registry(OciDistributionError::RequestError(refused_connect().await));
    let text = explain_connect(&err, "registry.test");
    assert!(
        text.starts_with("could not connect to registry.test: "),
        "{text}"
    );
}

#[test]
fn a_reason_that_is_not_a_failed_connect_is_left_alone() {
    let err = ImageError::Registry(OciDistributionError::UnauthorizedError {
        url: "https://registry.test/v2/".to_owned(),
    });
    assert_eq!(explain_connect(&err, "registry.test"), chain(&err));
}

#[test]
fn a_connect_look_alike_in_the_text_is_not_a_failed_connect() {
    let err = ImageError::ManifestParse("client error (Connect)".to_owned());
    assert_eq!(explain_connect(&err, "registry.test"), chain(&err));
}

#[tokio::test]
async fn a_pull_with_no_manifest_in_time_is_given_up() {
    let (mut events, sender) = progress_channel();
    sender.send(MsbPull::Resolving {
        reference: "r".into(),
    });
    let mut tally = Tally::default();
    let answered =
        drain_progress(&mut events, Duration::from_millis(50), &mut tally, &|_| {}).await;
    assert!(!answered);
    assert!(
        no_answer("registry.test", Duration::from_secs(20))
            .starts_with("could not connect to registry.test: ")
    );
}

#[tokio::test]
async fn a_pull_whose_manifest_came_in_time_runs_to_its_end() {
    let (mut events, sender) = progress_channel();
    sender.send(resolved(1, None));
    let mut tally = Tally::default();
    let task = tokio::spawn(async move {
        // The pause must outlast the 50 ms deadline: it is what the test is about.
        tokio::time::sleep(Duration::from_millis(150)).await;
        drop(sender);
    });
    let answered =
        drain_progress(&mut events, Duration::from_millis(50), &mut tally, &|_| {}).await;
    task.await.unwrap();
    assert!(
        answered,
        "the deadline applies only until the manifest is read"
    );
}

#[tokio::test]
async fn a_second_pull_of_an_image_waits_for_the_first_and_another_image_or_cache_does_not() {
    let cache = Path::new("/cache/one");
    let first = turn_for(cache, "registry.test/a:1").lock_owned().await;
    let same = turn_for(cache, "registry.test/a:1");
    assert!(
        same.try_lock().is_err(),
        "the same image must wait its turn"
    );
    assert!(turn_for(cache, "registry.test/b:1").try_lock().is_ok());
    assert!(
        turn_for(Path::new("/cache/two"), "registry.test/a:1")
            .try_lock()
            .is_ok(),
        "the same image in another cache must not wait"
    );
    drop(first);
    assert!(same.try_lock().is_ok());
}

#[test]
fn a_cache_miss_names_the_missing_entry() {
    let dir = tempfile::tempdir().unwrap();
    let cache = GlobalCache::new(dir.path()).unwrap();
    let reference: Reference = "docker.io/library/alpine:3.20".parse().unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "no cache entry for the reference"
    );
}

fn metadata_json(layers: &[&str]) -> String {
    let digest = |c: char| format!("sha256:{}", c.to_string().repeat(64));
    serde_json::to_string(&microsandbox_image::CachedImageMetadata {
        manifest_digest: digest('b'),
        config_digest: digest('c'),
        raw_manifest_json: "{}".into(),
        raw_config_json: "{}".into(),
        config: microsandbox_image::ImageConfig::default(),
        layers: layers
            .iter()
            .map(|d| microsandbox_image::CachedLayerMetadata {
                digest: digest('a'),
                media_type: None,
                size_bytes: None,
                diff_id: (*d).to_owned(),
            })
            .collect(),
    })
    .unwrap()
}

#[test]
fn a_cache_entry_whose_layer_image_is_gone_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let cache = GlobalCache::new(dir.path()).unwrap();
    let reference: Reference = "docker.io/library/alpine:3.20".parse().unwrap();
    let layer = format!("sha256:{}", "d".repeat(64));
    std::fs::write(
        cache.image_metadata_path(&reference),
        metadata_json(&[&layer]),
    )
    .unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "a layer image is missing from the cache"
    );
}

#[test]
fn a_cache_entry_that_cannot_be_read_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let cache = GlobalCache::new(dir.path()).unwrap();
    let reference: Reference = "docker.io/library/alpine:3.20".parse().unwrap();
    // a folder where the entry's file should be: reading it fails with something other than "not found"
    std::fs::create_dir_all(cache.image_metadata_path(&reference)).unwrap();
    let reason = cache_miss_reason(&cache, &reference);
    assert!(
        reason.starts_with("the cache entry cannot be read: "),
        "{reason}"
    );
}

fn local_context(home: &Path) -> LocalContext {
    LocalContext::builder()
        .home(home)
        .ignore_environment()
        .build()
        .unwrap()
}

#[tokio::test]
async fn a_registry_root_that_is_not_a_certificate_fails_the_pull_before_any_connection() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_context(dir.path());
    let image = ImageRef::new("127.0.0.1:1/none:latest").unwrap();
    let err = Box::pin(pull_within(
        &local,
        &["not a certificate".to_owned()],
        &image,
        None,
        Duration::from_secs(5),
    ))
    .await
    .unwrap_err();
    assert!(
        matches!(&err, ComputeError::ImagePull { image, .. } if image == "127.0.0.1:1/none:latest"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_registry_that_refuses_the_connection_fails_the_pull_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_context(dir.path());
    let image = ImageRef::new("127.0.0.1:1/none:latest").unwrap();
    let err = Box::pin(pull_within(
        &local,
        &[],
        &image,
        Some(&|_| {}),
        Duration::from_secs(5),
    ))
    .await
    .unwrap_err();
    let ComputeError::ImagePull { image, reason } = err else {
        panic!("{err:?}");
    };
    assert_eq!(image, "127.0.0.1:1/none:latest");
    assert!(reason.contains("127.0.0.1:1"), "{reason}");
}

#[tokio::test]
async fn a_registry_that_does_not_answer_in_time_fails_the_pull_with_how_long_it_waited() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_context(dir.path());
    let image = ImageRef::new("127.0.0.1:1/none:latest").unwrap();
    let err = Box::pin(pull_within(&local, &[], &image, None, Duration::ZERO))
        .await
        .unwrap_err();
    let ComputeError::ImagePull { reason, .. } = err else {
        panic!("{err:?}");
    };
    assert!(reason.contains("no answer in 0 s"), "{reason}");
}

#[tokio::test]
async fn a_pull_goes_through_the_registry_proxy_the_context_names() {
    let dir = tempfile::tempdir().unwrap();
    let local = LocalContext::builder()
        .home(dir.path())
        .ignore_environment()
        .registry_proxy("http://127.0.0.1:1")
        .build()
        .unwrap();
    let image = ImageRef::new("registry.invalid/none:latest").unwrap();
    let err = Box::pin(pull_within(
        &local,
        &[],
        &image,
        None,
        Duration::from_secs(5),
    ))
    .await
    .unwrap_err();
    // the proxy refuses the connection, so the failure is about connecting
    assert!(matches!(err, ComputeError::ImagePull { .. }), "{err:?}");
}

/// A server on loopback that answers every request with 404 and closes the connection.
async fn registry_that_has_nothing() -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut conn, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0_u8; 4096];
                let _ = conn.read(&mut buf).await;
                let _ = conn
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });
    addr
}

#[tokio::test]
async fn a_registry_that_answers_but_has_no_such_image_fails_the_pull_with_its_answer() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_context(dir.path());
    let addr = registry_that_has_nothing().await;
    let image = ImageRef::new(&format!("{addr}/none:latest")).unwrap();
    let err = Box::pin(pull_within(
        &local,
        &[],
        &image,
        None,
        Duration::from_secs(30),
    ))
    .await
    .unwrap_err();
    // the registry's answer ended the pull, not the wait for a first answer
    let ComputeError::ImagePull { reason, .. } = err else {
        panic!("{err:?}");
    };
    assert!(!reason.contains("no answer in"), "{reason}");
}

/// What the fake registry serves for `app:1`: one image with one layer.
struct FakeRegistry {
    addr: std::net::SocketAddr,
    /// The path of every request, in arrival order.
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeRegistry {
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    fn image(&self) -> ImageRef {
        ImageRef::new(&format!("{}/app:1", self.addr)).unwrap()
    }
}

fn sha256_of(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(bytes);
    let hex = hash.iter().fold(String::new(), |mut acc, b| {
        use std::fmt::Write as _;
        let _ = write!(acc, "{b:02x}");
        acc
    });
    format!("sha256:{hex}")
}

/// The bytes of the image `app:1`: (layer, config, manifest).
fn image_blobs() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut layer = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut layer);
        let data = b"hello from the layer\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "etc/greeting.txt", &data[..])
            .unwrap();
        builder.finish().unwrap();
    }
    let layer_digest = sha256_of(&layer);
    let config = serde_json::to_vec(&serde_json::json!({
        "architecture": Platform::host_linux().arch.to_string(),
        "os": "linux",
        "config": {
            "Entrypoint": ["/entry"],
            "Cmd": ["serve"],
            "Env": ["PATH=/usr/bin", "MODE=test"],
            "WorkingDir": "/srv",
            "User": "app",
            "Labels": {"purpose": "cache-hit test"}
        },
        "rootfs": {"type": "layers", "diff_ids": [layer_digest]}
    }))
    .unwrap();
    let config_digest = sha256_of(&config);
    let manifest = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": config_digest,
            "size": config.len()
        },
        "layers": [{
            "mediaType": "application/vnd.oci.image.layer.v1.tar",
            "digest": layer_digest,
            "size": layer.len()
        }]
    }))
    .unwrap();
    (layer, config, manifest)
}

/// A registry on loopback that serves one image (`app:1`: a manifest, a config with an entrypoint,
/// environment, working directory, user and label, and one uncompressed layer with one file), the
/// way a real one does: `/v2/`, then the manifest by tag, then the config and layer blobs.
async fn registry_with_an_image() -> FakeRegistry {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (layer, config, manifest) = image_blobs();
    let layer_digest = sha256_of(&layer);
    let config_digest = sha256_of(&config);
    let manifest_digest = sha256_of(&manifest);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        loop {
            let Ok((mut conn, _)) = listener.accept().await else {
                return;
            };
            let seen = Arc::clone(&seen);
            let (layer, config, manifest) = (layer.clone(), config.clone(), manifest.clone());
            let (layer_digest, config_digest, manifest_digest) = (
                layer_digest.clone(),
                config_digest.clone(),
                manifest_digest.clone(),
            );
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0_u8; 4096];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match conn.read(&mut buf).await {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let path = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or_default()
                    .to_owned();
                seen.lock().unwrap().push(path.clone());
                let (status, kind, body): (&str, &str, &[u8]) = if path == "/v2/" {
                    ("200 OK", "application/json", b"{}")
                } else if path.contains("/manifests/") {
                    (
                        "200 OK",
                        "application/vnd.oci.image.manifest.v1+json",
                        &manifest,
                    )
                } else if path.ends_with(&format!("/blobs/{config_digest}")) {
                    (
                        "200 OK",
                        "application/vnd.oci.image.config.v1+json",
                        &config,
                    )
                } else if path.ends_with(&format!("/blobs/{layer_digest}")) {
                    ("200 OK", "application/vnd.oci.image.layer.v1.tar", &layer)
                } else {
                    ("404 Not Found", "application/json", b"{}")
                };
                let digest = if path.contains("/manifests/") {
                    manifest_digest.as_str()
                } else {
                    ""
                };
                let digest_header = if digest.is_empty() {
                    String::new()
                } else {
                    format!("Docker-Content-Digest: {digest}\r\n")
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{digest_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = conn.write_all(head.as_bytes()).await;
                let _ = conn.write_all(body).await;
            });
        }
    });
    FakeRegistry { addr, requests }
}

/// A context whose `config.json` lists `registry` as a plain-HTTP host, the way msb's own
/// configuration reaches the pull.
fn local_context_trusting(home: &Path, registry: &FakeRegistry) -> LocalContext {
    let config = home.join("config.json");
    std::fs::write(
        &config,
        serde_json::json!({"registries": {"hosts": {registry.addr.to_string(): {"insecure": true}}}})
            .to_string(),
    )
    .unwrap();
    LocalContext::builder()
        .home(home)
        .config_path(&config)
        .ignore_environment()
        .build()
        .unwrap()
}

/// A cache that holds `app:1` after one pull from `registry`.
async fn pulled_once(registry: &FakeRegistry) -> (tempfile::TempDir, LocalContext, ImageConfig) {
    let dir = tempfile::tempdir().unwrap();
    let local = local_context_trusting(dir.path(), registry);
    let config = Box::pin(pull_within(
        &local,
        &[],
        &registry.image(),
        None,
        Duration::from_secs(30),
    ))
    .await
    .unwrap_or_else(|e| panic!("{e:?} after {:?}", registry.requests()));
    (dir, local, config)
}

#[tokio::test]
async fn a_pull_from_a_registry_returns_the_images_config_and_reports_its_progress() {
    let registry = registry_with_an_image().await;
    let dir = tempfile::tempdir().unwrap();
    let local = local_context_trusting(dir.path(), &registry);
    let reports = Mutex::new(Vec::new());
    let config = Box::pin(pull_within(
        &local,
        &[],
        &registry.image(),
        Some(&|progress| reports.lock().unwrap().push(progress)),
        Duration::from_secs(30),
    ))
    .await
    .unwrap();
    assert_eq!(config.entrypoint, ["/entry"]);
    assert_eq!(config.cmd, ["serve"]);
    assert_eq!(config.env_var("MODE"), Some("test"));
    assert_eq!(config.working_dir.as_deref(), Some("/srv"));
    assert_eq!(config.user.as_deref(), Some("app"));
    assert_eq!(
        config.labels.get("purpose").map(String::as_str),
        Some("cache-hit test")
    );
    let phases: Vec<PullPhase> = reports.lock().unwrap().iter().map(|p| p.phase).collect();
    assert!(phases.contains(&PullPhase::Downloading), "{phases:?}");
    assert!(
        registry.requests().iter().any(|p| p.contains("/blobs/")),
        "{:?}",
        registry.requests()
    );
}

#[tokio::test]
async fn a_second_pull_of_the_same_image_is_answered_from_the_cache() {
    let registry = registry_with_an_image().await;
    let (_dir, local, first) = pulled_once(&registry).await;
    let asked = registry.requests().len();
    assert!(asked > 0, "{:?}", registry.requests());
    let second = Box::pin(pull_within(
        &local,
        &[],
        &registry.image(),
        None,
        Duration::from_secs(30),
    ))
    .await
    .unwrap();
    assert_eq!(second, first);
    assert_eq!(
        registry.requests().len(),
        asked,
        "a cache hit must not ask the registry"
    );
}

#[tokio::test]
async fn a_cache_entry_missing_its_vmdk_or_fsmeta_image_says_which() {
    let registry = registry_with_an_image().await;
    let (_dir, local, _) = pulled_once(&registry).await;
    let cache = GlobalCache::new(&local.cache_dir()).unwrap();
    let reference: Reference = registry.image().as_str().parse().unwrap();
    let metadata = cache.read_image_metadata(&reference).unwrap().unwrap();
    let manifest = metadata.manifest_digest.parse().unwrap();

    std::fs::remove_file(cache.vmdk_path(&manifest)).unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "the vmdk is missing from the cache"
    );
    std::fs::remove_file(cache.fsmeta_erofs_path(&manifest)).unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "the fsmeta image is missing from the cache"
    );
    let diff_id = metadata.layers[0].diff_id.parse().unwrap();
    std::fs::remove_file(cache.layer_erofs_path(&diff_id)).unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "a layer image is missing from the cache"
    );
}

#[tokio::test]
async fn an_entry_that_was_not_pulled_anonymously_is_pulled_again_from_the_registry() {
    let registry = registry_with_an_image().await;
    let (_dir, local, first) = pulled_once(&registry).await;
    let cache = GlobalCache::new(&local.cache_dir()).unwrap();
    let reference: Reference = registry.image().as_str().parse().unwrap();
    // every file the entry needs is there; only the way it was fetched is not the anonymous one
    let path = cache.image_metadata_path(&reference);
    let mut entry: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    entry["pull_auth"] = "authenticated".into();
    std::fs::write(&path, entry.to_string()).unwrap();
    assert_eq!(
        cache_miss_reason(&cache, &reference),
        "the entry was not pulled anonymously, or its result cannot be read"
    );
    let asked = registry.requests().len();
    let again = Box::pin(pull_within(
        &local,
        &[],
        &registry.image(),
        None,
        Duration::from_secs(30),
    ))
    .await
    .unwrap();
    assert_eq!(again, first);
    assert!(
        registry.requests().len() > asked,
        "an entry of another provenance must not serve an anonymous pull"
    );
}
