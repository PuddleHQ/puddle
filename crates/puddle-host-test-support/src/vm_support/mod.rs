// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the VM tests of the host share (`vm_host.rs`, `vm_capture.rs`, `vm_git.rs`): a host on a
//! real msb runtime in the test's own scratch home, and a command run as root in a workspace's guest.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "VM test: a failed step fails the test; measurements go to stderr"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "VM test: JSON read from the API, a missing key fails the test"
)]

pub mod kit;
mod vm;

pub use vm::{
    HarnessFactory, VmHost, allowed_connections, as_agent, assert_guest_holds_no_token,
    create_workspace_from, guest, guest_as, guest_live, guest_within, kill_vm, restart_vm_host,
    start_vm_host, start_vm_host_config, start_vm_host_github, start_vm_host_platform,
    start_vm_host_with, wait_for_connection_record,
};

use std::sync::Arc;
use std::time::Duration;

use std::time::SystemTime;

use puddle_certs::{CorporateRoots, SOURCES, StoreSnapshot};
use puddle_e2e::lab::{GitHost, NameProxy, Versions, WebHost, WebOptions};
use puddle_host::{GuestSettings, HostConfig, HostError, HostOptions, HostPaths, Platform};
use puddle_proxy::{BoxFuture, Resolver, SystemResolver};
use puddle_runtime::{RuntimeLayout, RuntimeVersion};
use puddle_types::DomainName;
use puddle_upstream::{Discovery, FakeOs, Mode, ProxyConfig, ProxyRules};
use puddle_vm_tests::{RuntimePair, Settings};

/// The harness has set the environment and checked the runtime pair already.
#[derive(Clone, Default)]
pub struct HarnessPlatform {
    /// The corporate roots the host reports (the guest trusts them, the upstream TLS leg uses them).
    pub roots: CorporateRoots,
}

impl Platform for HarnessPlatform {
    fn check_runtime(&self, _: &RuntimeLayout, _: &RuntimeVersion) -> Result<(), HostError> {
        Ok(())
    }

    fn corporate_roots(&self) -> Result<CorporateRoots, HostError> {
        Ok(self.roots.clone())
    }
}

/// The host's resolver for a fake site that has a real name (`github.com`): the name does not
/// exist here (only the fake company proxy knows it), and every other name goes to the system
/// resolver. Without this the proxy asks the machine's real DNS about the fake site on every
/// connect, and a runner whose resolver stalls for a few seconds stalls every connect with it.
/// A fake site under `.invalid` needs none of this: the proxy never looks that name up.
struct FakeNames {
    names: Vec<String>,
}

impl Resolver for FakeNames {
    fn resolve<'a>(
        &'a self,
        name: &'a DomainName,
        port: u16,
    ) -> BoxFuture<'a, std::io::Result<Vec<std::net::SocketAddr>>> {
        if self
            .names
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name.as_str()))
        {
            return Box::pin(async {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "a fake site: only the company proxy knows it",
                ))
            });
        }
        SystemResolver.resolve(name, port)
    }
}

/// `options` with the names in `names` that have a real name (`github.com`) as fake sites (see
/// `FakeNames`): the host never asks the real DNS about them. A name under `.invalid` is left
/// out, because the proxy never looks it up. [`web_internet`] does this for its names.
pub fn with_fake_names<'a>(
    mut options: HostOptions,
    names: impl IntoIterator<Item = &'a str>,
) -> HostOptions {
    let real_names: Vec<String> = names
        .into_iter()
        .filter(|n| !n.to_ascii_lowercase().ends_with(".invalid"))
        .map(str::to_owned)
        .collect();
    if !real_names.is_empty() {
        options.resolver = Some(Arc::new(FakeNames { names: real_names }));
    }
    options
}

/// `options` with the host's upstream route set to the company proxy `proxy` (the only thing that
/// knows the fake hosts' names).
pub fn through_company_proxy(options: HostOptions, proxy: &NameProxy) -> HostOptions {
    through_company_proxy_port(options, proxy.port())
}

/// [`through_company_proxy`] for a company proxy that is only known by its port on `127.0.0.1`.
pub fn through_company_proxy_port(mut options: HostOptions, port: u16) -> HostOptions {
    let os = FakeOs::new(ProxyConfig {
        rules: ProxyRules::parse(&format!("http://127.0.0.1:{port}")),
        ..ProxyConfig::default()
    });
    options.discovery = Some(Discovery::new(os, puddle_upstream::Config::default()));
    options
}

/// A platform that reports `roots` as the corporate roots: the guest trusts them and the host's
/// upstream TLS leg verifies against them, so a fake host signed by one is a host that works.
pub fn platform_trusting<'a>(
    roots: impl IntoIterator<Item = &'a rustls::pki_types::CertificateDer<'static>>,
) -> HarnessPlatform {
    let mut snapshot = StoreSnapshot::new();
    let mut distinct = std::collections::BTreeSet::new();
    for root in roots {
        snapshot.add(SOURCES[0], root.as_ref().to_vec());
        distinct.insert(root.as_ref().to_vec());
    }
    let platform = HarnessPlatform {
        roots: CorporateRoots::select(&snapshot, SystemTime::now()),
    };
    assert_eq!(
        platform.roots.certificates().len(),
        distinct.len(),
        "the fake hosts' roots are reported as corporate roots"
    );
    platform
}

/// A fake public website behind a company proxy: what a test uses when it needs "some allowed
/// host" to reach, so that it never depends on a real site being up. `web` answers every name
/// given to [`web_internet`] on ports 80 and 443; any other name goes to the real internet as it
/// stands. Start the host with `options` and `platform`.
pub struct WebInternet {
    pub web: WebHost,
    pub proxy: NameProxy,
    pub options: HostOptions,
    pub platform: HarnessPlatform,
    /// The fake `github.com` of [`web_internet_with_github`]; `None` for [`web_internet`].
    pub git: Option<GitHost>,
}

/// The repositories the tests create workspaces from, as `github.com` has them: public, on branch
/// `main`, one commit each.
pub const GITHUB_REPOS: [&str; 2] = ["octocat/Hello-World", "octocat/Spoon-Knife"];

/// The fake `github.com`: a git host answering to that name with [`GITHUB_REPOS`].
async fn github() -> GitHost {
    let git = GitHost::start("github.com", Versions::Both).await;
    for repo in GITHUB_REPOS {
        git.add_repo(repo, false);
    }
    git
}

/// Starts the fake website for `names` and the company proxy that holds them. A name that is not
/// a real service's takes the `.invalid` zone, which the proxy answers "no such name" without a
/// lookup (RFC 6761); a real service's name (`github.com`) is made unresolvable by `FakeNames`.
pub async fn web_internet(
    names: &[&str],
    web_options: WebOptions,
    options: HostOptions,
) -> WebInternet {
    build_web_internet(names, web_options, options, None).await
}

/// [`web_internet`] with a fake `github.com` (see [`GITHUB_REPOS`]) behind the same proxy, for a
/// test whose workspace clones. The host's report of corporate roots names both roots.
pub async fn web_internet_with_github(
    names: &[&str],
    web_options: WebOptions,
    options: HostOptions,
) -> WebInternet {
    build_web_internet(names, web_options, options, Some(github().await)).await
}

async fn build_web_internet(
    names: &[&str],
    web_options: WebOptions,
    options: HostOptions,
    git: Option<GitHost>,
) -> WebInternet {
    let web = WebHost::start(names, web_options).await;
    let proxy = NameProxy::start(&[]).await;
    web.register(&proxy, names);
    let mut fake_names: Vec<&str> = names.to_vec();
    let mut roots = vec![web.root()];
    if let Some(git) = &git {
        proxy.route("github.com:443", git.addr());
        fake_names.push("github.com");
        roots.push(git.root());
    }
    let options = with_fake_names(through_company_proxy(options, &proxy), fake_names);
    let platform = platform_trusting(roots);
    WebInternet {
        web,
        proxy,
        options,
        platform,
        git,
    }
}

/// A fake `github.com` alone, behind a company proxy: for a test that only clones.
pub struct GithubInternet {
    pub git: GitHost,
    pub proxy: NameProxy,
    pub options: HostOptions,
    pub platform: HarnessPlatform,
}

/// Starts the fake `github.com` (see [`GITHUB_REPOS`]) and the company proxy that holds it.
pub async fn github_internet(options: HostOptions) -> GithubInternet {
    let git = github().await;
    let proxy = NameProxy::start(&[("github.com:443", git.addr())]).await;
    let options = with_fake_names(through_company_proxy(options, &proxy), ["github.com"]);
    let platform = platform_trusting([git.root()]);
    GithubInternet {
        git,
        proxy,
        options,
        platform,
    }
}

/// The host configuration over `root`: what [`start_vm_host_with`] and the second process of the
/// refusal test both build, so they name the same data folder the same way.
pub fn harness_config(
    settings: &Settings,
    pair: &RuntimePair,
    root: &std::path::Path,
    agent: std::path::PathBuf,
) -> HostConfig {
    let layout =
        RuntimeLayout::new(pair.msb.parent().unwrap().to_path_buf(), settings.home()).unwrap();
    let mut config = HostConfig::new(HostPaths::new(root), layout, GuestSettings::new(agent));
    config.upstream.discovery.mode = Mode::Direct;
    config.runtime_log_level.clone_from(&settings.msb_log_level);
    config
}

/// The folder the guest tools of the VM tests are kept in between runs: `PUDDLE_VM_TOOLS_CACHE` (CI
/// restores it) or `~/.cache/puddle-vm-tools`; `None` when neither can be named (every run is cold).
pub fn cache_root() -> Option<std::path::PathBuf> {
    cache_root_in(|name| std::env::var_os(name))
}

pub(crate) fn cache_root_in(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    var("PUDDLE_VM_TOOLS_CACHE")
        .map(std::path::PathBuf::from)
        .or_else(|| var("HOME").map(|h| std::path::Path::new(&h).join(".cache/puddle-vm-tools")))
}

/// Points the run's msb image cache (`<home>/cache`) at `shared` (`PUDDLE_VM_IMAGE_CACHE`) when that
/// is set, so the images the tests pull (`docker:dind`, the devcontainers base) come from disk after
/// the first run and no registry is asked. msb looks an image up in its cache first. Left alone when
/// the run's cache already exists (an earlier test of the run made it) or `shared` is `None` (a cold run).
pub(crate) fn share_image_cache(home: &std::path::Path, shared: Option<std::path::PathBuf>) {
    #[cfg(unix)]
    if let Some(shared) = shared {
        let link = home.join("cache");
        if std::fs::symlink_metadata(&link).is_err() {
            std::fs::create_dir_all(&shared).unwrap();
            // Another test of the run may have made the link meanwhile; either way it points here.
            let _ = std::os::unix::fs::symlink(&shared, &link);
        }
    }
    #[cfg(not(unix))]
    let _ = (home, shared);
}

/// A script that writes more than the exec output cap is cut with exit code 0: fail the test
/// by name instead of letting it read a short answer.
pub(crate) fn assert_whole(out: &puddle_compute::ExecOutput, script: &str) {
    assert!(
        !out.stdout_truncated && !out.stderr_truncated,
        "the guest script's output was cut at the exec output cap; run it with `.uncapped()` or print less:\n{script}"
    );
}

/// `"first""second"`: the shell joins them, so the script text never holds the value.
pub(crate) fn split_word(value: &str) -> String {
    let (head, tail) = value.split_at(value.len() / 2);
    format!("\"{head}\"\"{tail}\"")
}

/// What `puddle ssh-bridge <endpoint>` does: relay standard input and output to the endpoint; for
/// `ssh-bridge --closed <state>` it says why there is no way in and fails, as the real bridge does. A test binary that
/// is its own `ProxyCommand` (the ssh config entry names it as the bridge program) calls this with the arguments after `ssh-bridge`.
#[expect(
    clippy::print_stderr,
    reason = "the bridge's own message to ssh, which shows it"
)]
pub fn ssh_bridge(args: &[&str]) -> std::process::ExitCode {
    let Some(&endpoint) = args.first() else {
        eprintln!("puddle: missing endpoint");
        return std::process::ExitCode::from(2);
    };
    if endpoint == "--closed" {
        let Some(closed) = args
            .get(1)
            .and_then(|state| puddle_ssh::Closed::from_arg(state))
        else {
            eprintln!("puddle: --closed needs a known state");
            return std::process::ExitCode::from(2);
        };
        eprintln!("puddle: {}", closed.message());
        return std::process::ExitCode::FAILURE;
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = rt.block_on(puddle_ssh::bridge::run(
        std::path::Path::new(endpoint),
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    rt.shutdown_background();
    match result {
        Ok(_) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("puddle: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// The `main` of a plain VM test program (`harness = false`): answers `--list` and the `ssh-bridge`
/// helper mode, and runs the cases whose name matches an argument, by equality under `--exact`
/// (what nextest passes) and by substring otherwise.
pub fn run_cases(cases: &[(&str, fn())]) -> std::process::ExitCode {
    run_cases_with(&std::env::args().skip(1).collect::<Vec<_>>(), cases)
}

#[expect(
    clippy::print_stdout,
    reason = "the libtest-style lines nextest reads from a program without the harness"
)]
pub(crate) fn run_cases_with(args: &[String], cases: &[(&str, fn())]) -> std::process::ExitCode {
    if args.first().map(String::as_str) == Some("ssh-bridge") {
        let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
        return ssh_bridge(&rest);
    }
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            for (name, _) in cases {
                println!("{name}: test");
            }
        }
        return std::process::ExitCode::SUCCESS;
    }
    let exact = args.iter().any(|a| a == "--exact");
    let wanted: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    for (name, body) in cases {
        let selected = wanted.is_empty()
            || wanted.iter().any(|w| {
                if exact {
                    name == w
                } else {
                    name.contains(w.as_str())
                }
            });
        if selected {
            body();
            println!("test {name} ... ok");
        }
    }
    std::process::ExitCode::SUCCESS
}

/// The unpacked code-server release the editor tests install (`ci/fetch-code-server.sh`).
pub fn code_server_release() -> std::path::PathBuf {
    code_server_release_in(std::env::var_os("PUDDLE_CODE_SERVER_DIR"))
}

/// The release in `folder` (see [`code_server_release`]) as an installed Puddle carries it: one
/// archive and a `code-server.json` that names it (`cargo xtask code-server`), written into `dir`. The host
/// unpacks it at its first start, as after an install.
#[expect(
    clippy::expect_used,
    reason = "a release that cannot be packed fails the test"
)]
pub fn code_server_archived_release(
    folder: &std::path::Path,
    dir: &std::path::Path,
) -> std::path::PathBuf {
    use sha2::Digest as _;
    let archive = dir.join("code-server.tar.zst");
    let file = std::fs::File::create(&archive).expect("create the archive");
    let mut tar = tar::Builder::new(zstd::stream::write::Encoder::new(file, 1).expect("zstd"));
    tar.mode(tar::HeaderMode::Deterministic);
    let (mut files, mut bytes) = (0_u64, 0_u64);
    let mut pending = vec![(folder.to_path_buf(), String::new())];
    while let Some((at, prefix)) = pending.pop() {
        for entry in std::fs::read_dir(&at).expect("read the release") {
            let entry = entry.expect("read the release");
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let path = entry.path();
            if entry.file_type().expect("file type").is_dir() {
                tar.append_dir(&name, &path).expect("pack a folder");
                pending.push((path, format!("{name}/")));
            } else if name != "code-server.json" {
                bytes += entry.metadata().expect("size").len();
                files += 1;
                tar.append_path_with_name(&path, &name)
                    .expect("pack a file");
            }
        }
    }
    tar.into_inner()
        .and_then(zstd::stream::write::Encoder::finish)
        .expect("finish the archive");
    let sha256 = puddle_types::hex_lower(&sha2::Sha256::digest(
        std::fs::read(&archive).expect("read the archive"),
    ));
    let mut manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(folder.join("code-server.json")).expect("the release's code-server.json"),
    )
    .expect("code-server.json is JSON");
    manifest["archive"] = serde_json::json!({
        "file": "code-server.tar.zst", "sha256": sha256, "files": files, "bytes": bytes,
    });
    std::fs::write(dir.join("code-server.json"), manifest.to_string())
        .expect("write code-server.json");
    dir.to_path_buf()
}

#[expect(
    clippy::expect_used,
    reason = "a missing release fails the test, it does not skip it"
)]
pub(crate) fn code_server_release_in(dir: Option<std::ffi::OsString>) -> std::path::PathBuf {
    std::path::PathBuf::from(dir.expect(
        "PUDDLE_CODE_SERVER_DIR: the unpacked code-server release (ci/fetch-code-server.sh)",
    ))
}

#[expect(clippy::expect_used, reason = "a malformed audit page fails the test")]
/// The connection records of `workspace` to `host`, newest first.
pub async fn connections(
    api: &crate::support::Api,
    workspace: &str,
    host: &str,
) -> Vec<serde_json::Value> {
    let page = api
        .get(&format!(
            "/api/audit?workspace={workspace}&type=connection&host_contains={host}&limit=50"
        ))
        .await
        .json();
    page.get("entries")
        .and_then(serde_json::Value::as_array)
        .expect("an entries list")
        .iter()
        .filter_map(|e| e.get("record").cloned())
        .filter(|r| r.get("host").is_some_and(|h| h == host))
        .collect()
}

/// Shell prelude of every command the Docker test runs as the session user: a millisecond clock
/// and a Docker config of its own, so no proxy variable from the CLI's config reaches a container.
/// `dsudo` is `sudo docker` where the image has `sudo`, and plain `docker` (the `docker` group,
/// which the boot grants the session user) where it has none, as `docker:dind` has not.
pub const DOCKER_PRELUDE: &str = r#"now() { echo $(( $(date +%s%N) / 1000000 )); }
export DOCKER_CONFIG=/tmp/docker-without-proxy
mkdir -p "$DOCKER_CONFIG"
dsudo() { if [ -x /usr/bin/sudo ] || [ -x /usr/local/bin/sudo ]; then sudo env DOCKER_CONFIG="$DOCKER_CONFIG" docker "$@"; else docker "$@"; fi; }
"#;

/// Builds the probe image `FROM scratch`: busybox and the loader it needs, copied from the guest's
/// own files, and nothing else. No registry is involved.
pub const PROBE_IMAGE: &str = r"d=/tmp/probe-image
mkdir -p $d/rootfs/bin $d/rootfs/lib
cp /bin/busybox $d/rootfs/bin/busybox
for l in /lib/ld-musl-*.so.1; do cp -L $l $d/rootfs/lib/; done
printf 'FROM scratch\nCOPY rootfs/ /\n' > $d/Dockerfile
dsudo build -q -t probe:local $d";

/// The value after `key=` on the first line of `text` that has it.
pub fn field<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .find_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix(key)))
        .unwrap_or_else(|| panic!("no {key} in: {text}"))
}

/// How many requests the fake website saw with `Host: host`.
pub fn reached_by_host(web: &WebHost, host: &str) -> usize {
    web.seen()
        .iter()
        .filter(|r| r.headers_named("host") == [host])
        .count()
}

/// A container's fetch of `url` on `network`: what proxy variables it sees, then wget's output, the
/// exit code and the milliseconds it took.
pub fn container_fetch(docker: &str, network: &str, url: &str) -> String {
    format!(
        "s=$(now); {docker} run --rm --pull=never --network {network} probe:local /bin/busybox \
         sh -c '/bin/busybox env | /bin/busybox grep -i proxy; /bin/busybox wget -T 10 -q -O - {url}' 2>&1; \
         echo \"exit=$? ms=$(( $(now) - s ))\""
    )
}

/// Reads events until every workspace of `names` has ended an operation, each within `within` of
/// the last end, and returns the step each ended with. One operation per workspace: the event
/// stream keeps what it reads, so the end of one workspace that arrives while another is awaited
/// is not lost.
pub async fn all_ended(
    events: &mut crate::support::Events,
    names: &[String],
    within: Duration,
) -> Vec<(String, String)> {
    let any =
        |event: &serde_json::Value| names.iter().any(|name| crate::support::ended(name)(event));
    let mut done: Vec<(String, String)> = Vec::new();
    while done.len() < names.len() {
        let event = events.until(any, within).await;
        let name = event["workspace"].as_str().unwrap().to_owned();
        if !done.iter().any(|(n, _)| *n == name) {
            done.push((name, event["step"].as_str().unwrap().to_owned()));
        }
    }
    done
}
