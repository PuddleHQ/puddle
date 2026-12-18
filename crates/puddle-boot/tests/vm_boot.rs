// SPDX-License-Identifier: AGPL-3.0-or-later
//! The boot hook on real microVMs (K on Linux KVM, W on Windows WHP): the VM bar.
//!
//! Runs on the msb adapter (`puddle-compute-msb`) over the VM harness's private msb home,
//! with the static `puddle-agent` from `PUDDLE_AGENT_BIN` (built by
//! `ci/build-agent.sh`). The checks themselves only use the `Runtime` trait.
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test helpers outside #[test] fns: a failed setup fails the test"
)]

use std::path::PathBuf;
use std::time::Duration;

use puddle_boot::{
    BootError, BootFailure, BootHook, BootPlan, Gate, GatedSandbox, GitIdentity, with_boot_mounts,
    write_assets,
};
use puddle_compute::fake::FakeRuntime;
use puddle_compute::{ExecRequest, Runtime, Sandbox, SandboxSpec};
use puddle_compute_msb::{MsbConfig, MsbRuntime};
use puddle_guest_env::{ProxySettings, guest_proxy_config};
use puddle_test_kit::eventually_async;
use puddle_types::{GuestEnv, GuestFile, GuestPath, ImageRef, SandboxName, SessionUser};
use puddle_vm_tests::Settings;

/// The adapter on the run's private msb home (the VM harness), and the run's settings.
async fn runtime() -> (MsbRuntime, Settings) {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
    let settings = Settings::from_lookup(|var| std::env::var(var).ok()).expect("VM test settings");
    let pair = settings.prepare().expect("msb runtime pair");
    let home = settings.home();
    let config = MsbConfig::new(&home, pair.msb, pair.libkrunfw, home.join("guest-share"))
        .with_runtime_log_level(settings.msb_log_level.clone())
        .with_keep_logs_dir(settings.kept_logs());
    (MsbRuntime::open(config).await.expect("open msb"), settings)
}

/// Pulls `image`, trying again after a failure: the test is about the boot hook, not about the
/// public registry, whose blob requests now and then end in an HTTP/2 stream reset on a hosted
/// runner (run 50195273607, `mcr.microsoft.com`: the client's own retries all hit it). A repeat
/// pull starts from the layers already in the cache.
#[expect(
    clippy::print_stderr,
    reason = "VM test: a failed pull and the retry go to the log as evidence"
)]
async fn pull(rt: &MsbRuntime, image: &ImageRef) -> puddle_compute::ImageConfig {
    const TRIES: u32 = 3;
    // flake-ok: a bounded retry of a network pull, not a wait for a condition; the last try is the unwrap below
    for attempt in 1..TRIES {
        match rt.pull_image(image).await {
            Ok(config) => return config,
            Err(err) => {
                eprintln!("pull {image} failed (try {attempt} of {TRIES}), again in 10 s: {err}");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }
    rt.pull_image(image).await.unwrap()
}

/// Where a test writes its boot assets: under the guest-share root, the only place mounts may
/// come from.
fn assets_dir(rt: &MsbRuntime, tag: &str) -> PathBuf {
    rt.config().guest_share.join(format!("boot-{tag}"))
}

/// A run-prefixed sandbox name.
fn sandbox_name(settings: &Settings, tag: &str) -> SandboxName {
    SandboxName::new(&format!("{}-boot-{tag}", settings.prefix)).unwrap()
}

/// The guest agent binary (the static build, `ci/build-agent.sh`), copied into `dir` so the
/// mount source is under the guest-share root.
fn agent_binary(dir: &std::path::Path) -> PathBuf {
    let built = PathBuf::from(
        std::env::var_os("PUDDLE_AGENT_BIN")
            .expect("PUDDLE_AGENT_BIN: the static puddle-agent (ci/build-agent.sh)"),
    );
    let copy = dir.join("puddle-agent");
    std::fs::copy(&built, &copy).expect("copy the agent into the guest-share root");
    copy
}

async fn sh<S: Sandbox>(sb: &GatedSandbox<S>, script: &str) -> (i32, String) {
    let out = sb
        .exec(ExecRequest::sh(script).as_user("root"))
        .await
        .unwrap();
    (out.status.code, out.stdout_text().trim_end().to_owned())
}

/// Boots `image` with a CA file from a "provider", a git identity and the proxy env, and checks
/// every VM item of the bar, after create and again after stop + start.
#[expect(
    clippy::print_stderr,
    reason = "VM test: the git version the guest and the hook state goes to the log as evidence"
)]
async fn check_image(image: &str, tag: &str) {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(image).unwrap();
    let config = pull(rt, &image).await;
    let mut env = GuestEnv::new();
    env.set("HTTPS_PROXY", "http://127.0.0.1:3128").unwrap();
    env.set("HTTP_PROXY", "http://127.0.0.1:3128").unwrap();
    let ca = GuestFile::new(
        GuestPath::new("/usr/local/share/ca-certificates/puddle/test-root.crt").unwrap(),
        include_bytes!("vm_test_root.pem").to_vec(),
    );
    let plan = BootPlan::builder(&config)
        .env(&env)
        .file(ca)
        .git_identity(GitIdentity::new("VM Test", "vm@example.org").unwrap())
        .build()
        .unwrap();
    let dir = assets_dir(rt, tag);
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, tag);
    let spec = with_boot_mounts(
        SandboxSpec::new(name.clone(), image).with_env(&env),
        assets,
        Some(&agent_binary(&dir)),
    );
    let gate = Gate::new();
    let hook = BootHook::new();
    let sb = hook.create(rt, spec, &plan, &gate).await.unwrap();
    // alpine:3 ships the CA bundle without update-ca-certificates; the hook skips the step.
    let report = &sb.boot_report().stdout;
    assert!(
        report.contains("update-ca-certificates ran")
            || report.contains("update-ca-certificates skipped (not in this image)"),
        "{report}"
    );

    // The host reads the guest's git version from the hook's report: the line is there exactly when
    // the image has git (busybox's `command -v` included), and it is the version git itself prints.
    let (code, said) = sh(&sb, "git --version 2>/dev/null").await;
    let line = report
        .lines()
        .find(|l| l.starts_with("puddle-boot: git version "));
    eprintln!("{tag}: guest says {said:?}, hook says {line:?}");
    if code == 0 {
        assert_eq!(
            line.map(|l| l.trim_start_matches("puddle-boot: ")),
            Some(said.trim()),
            "{report}"
        );
        assert!(sb.boot_report().git_version().is_some(), "{report}");
    } else {
        assert_eq!(line, None, "{report}");
        assert_eq!(sb.boot_report().git_version(), None);
    }

    check_boot(&sb, &config, "create").await;
    check_entrypoint(&sb, &config).await;
    sb.stop().await.unwrap();
    // After a restart the guest is back at default sysctls: the hook redoes them, and
    // skips the unchanged CA step.
    let again = hook.start(rt, &name, &plan, &gate).await.unwrap();
    assert!(
        again
            .boot_report()
            .stdout
            .contains("update-ca-certificates skipped")
    );
    check_boot(&again, &config, "restart").await;
    check_entrypoint(&again, &config).await;
    again.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
}

/// The per-boot checks.
async fn check_boot<S: Sandbox>(
    sb: &GatedSandbox<S>,
    config: &puddle_compute::ImageConfig,
    boot: &str,
) {
    // inotify limits and the BPF lock.
    let (_, v) = sh(sb, "cat /proc/sys/fs/inotify/max_user_watches /proc/sys/fs/inotify/max_user_instances /proc/sys/kernel/unprivileged_bpf_disabled").await;
    assert_eq!(v, "524288\n1024\n1", "{boot}");
    // The image PATH is the suffix of a login shell's PATH (msb prepends /.msb/scripts).
    let image_path = config.env_var("PATH").unwrap_or("/usr/bin:/bin");
    let (_, path) = sh(sb, "sh -lc 'printf %s \"$PATH\"'").await;
    assert!(path.ends_with(image_path), "{boot}: {path}");
    // git settings through the include (checked with git where the image has it).
    let (code, fsync) = sh(
        sb,
        "command -v git >/dev/null && git config --system core.fsync",
    )
    .await;
    if code == 0 {
        assert_eq!(fsync, "added");
        assert_eq!(
            sh(sb, "git config --system core.fsyncMethod").await.1,
            "batch"
        );
        assert_eq!(sh(sb, "git config user.email").await.1, "vm@example.org");
    } else {
        let file = sh(sb, "cat /etc/puddle/gitconfig").await.1;
        assert!(file.contains("fsync = added") && file.contains("fsyncMethod = batch"));
    }
    // Machine settings, and no credential helper anywhere Puddle writes.
    let (_, ms) = sh(sb, "cat /root/.vscode-server/data/Machine/settings.json").await;
    assert!(ms.contains("\"process\"") && ms.contains("\"remote.autoForwardPortsFallback\": 0"));
    let (code, _) = sh(
        sb,
        "grep -ril credential /etc/gitconfig /etc/puddle /root/.vscode-server/data/Machine",
    )
    .await;
    assert_eq!(code, 1, "{boot}: a credential setting was written");
    // The agent is back within 1 s after kill -9. The agent's pid comes from a shell loop, not
    // one awk over every stat file: busybox awk stops at the first file whose process has exited
    // since the glob, so with the image's ENTRYPOINT starting processes it missed the agent.
    let kill = r#"exec 2>&1
for s in /proc/[0-9]*/stat; do
    read -r pid comm _ 2>/dev/null <"$s" && [ "$comm" = "(puddle-agent)" ] && agent="${agent:-} $pid"
done
kill -9 ${agent:?no puddle-agent process}"#;
    let (code, out) = sh(sb, kill).await;
    assert_eq!(code, 0, "{boot}: {out}");
    eventually_async(
        &format!("{boot}: the agent is back"),
        Duration::from_secs(1),
        || async { sh(sb, "grep -q ' 0100007F:0C38 ' /proc/net/tcp").await.0 == 0 },
    )
    .await;
}

/// `docker:dind`: the ENTRYPOINT is chained and dockerd runs with the proxy env, after the first boot and
/// after a restart. Images without an ENTRYPOINT chain nothing.
async fn check_entrypoint<S: Sandbox>(sb: &GatedSandbox<S>, config: &puddle_compute::ImageConfig) {
    let (code, _) = sh(sb, "test -f /run/puddle/entrypoint.pid").await;
    if config.entrypoint.is_empty() {
        assert_eq!(code, 1, "chained without an ENTRYPOINT");
        return;
    }
    let env = wait_for_environ(
        || sh(sb, "tr '\\0' '\\n' </proc/$(pidof dockerd)/environ"),
        Duration::from_secs(30),
    )
    .await;
    assert!(
        env.contains("HTTPS_PROXY=http://127.0.0.1:3128"),
        "dockerd's environment lacks the proxy: {env}"
    );
}

/// Polls `read` (a guest command that prints a process's environment, exit 0 once the process
/// exists) until the environment is there, and returns it. A process that has just been
/// exec'd already answers to its new name while the kernel has not yet set up its environment:
/// `/proc/<pid>/environ` then reads as empty with exit 0 (loaded host, big binary), so an empty
/// answer means "not yet", never "no proxy".
async fn wait_for_environ<F, Fut>(mut read: F, within: Duration) -> String
where
    F: FnMut() -> Fut,
    Fut: Future<Output = (i32, String)>,
{
    eventually_async("dockerd to be up with an environment", within, || {
        let answer = read();
        async move {
            let (code, env) = answer.await;
            if code == 0 && !env.is_empty() {
                Ok(env)
            } else {
                Err(format!("exit {code}, {} bytes", env.len()))
            }
        }
    })
    .await
}

#[tokio::test]
async fn an_environ_that_reads_empty_mid_exec_is_not_the_answer() {
    let mut answers = vec![
        (1, String::new()),
        (0, String::new()),
        (0, String::new()),
        (0, "PATH=/bin\nHTTPS_PROXY=http://127.0.0.1:3128".to_owned()),
    ]
    .into_iter();
    let env = wait_for_environ(
        || std::future::ready(answers.next().unwrap()),
        Duration::from_secs(5),
    )
    .await;
    assert!(env.contains("HTTPS_PROXY=http://127.0.0.1:3128"), "{env}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_boot_hook_debian_devcontainer() {
    Box::pin(check_image(FakeRuntime::DEBIAN, "deb")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_boot_hook_alpine() {
    Box::pin(check_image(FakeRuntime::ALPINE, "alp")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_boot_hook_docker_dind() {
    Box::pin(check_image(FakeRuntime::DIND, "dind")).await;
}

/// How many stop/start rounds [`vm_docker_dind_answers_after_every_restart`] makes.
const DIND_ROUNDS: u32 = 25;

/// What one `docker:dind` boot came to: the daemon answers (`Ok`), or its entrypoint exited and
/// what the guest said (`Err`). A daemon that does neither within the wait fails the test there.
async fn dockerd_answers<S: Sandbox>(sb: &GatedSandbox<S>) -> Result<(), String> {
    eventually_async(
        "dockerd to answer or its entrypoint to exit",
        Duration::from_secs(60),
        || async {
            let (code, version) =
                sh(sb, "docker version --format '{{.Server.Version}}' 2>&1").await;
            if code == 0 && !version.is_empty() {
                return Ok(Ok(()));
            }
            // The entrypoint (dockerd) has exited this boot: it will not come up.
            let (ended, said) = sh(sb, "cat /run/puddle/entrypoint.exit").await;
            if ended != 0 {
                return Err(format!("docker version: {version}"));
            }
            let (_, log) = sh(sb, "tail -n 5 /run/puddle/entrypoint.log").await;
            Ok(Err(format!(
                "docker version: {version}; entrypoint.exit: {said}; entrypoint.log tail:\n{log}"
            )))
        },
    )
    .await
}

/// A stop gives dockerd its SIGTERM and the time to shut down, so its state survives any number
/// of restarts. dockerd runs detached from the command that started it (the image's entrypoint);
/// when a stop kills it instead, its network store is left half-written and a later boot's dockerd
/// quits with "conflicts with network ... (docker0)", on every boot after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_docker_dind_answers_after_every_restart() {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(FakeRuntime::DIND).unwrap();
    let config = pull(rt, &image).await;
    let plan = BootPlan::builder(&config).build().unwrap();
    let dir = assets_dir(rt, "dindr");
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, "dindr");
    let spec = with_boot_mounts(
        SandboxSpec::new(name.clone(), image),
        assets,
        Some(&agent_binary(&dir)),
    );
    let gate = Gate::new();
    let hook = BootHook::new();
    let mut sb = hook.create(rt, spec, &plan, &gate).await.unwrap();
    let mut without = Vec::new();
    for round in 0..=DIND_ROUNDS {
        if let Err(said) = dockerd_answers(&sb).await {
            eprintln!("boot {round}: no dockerd: {said}");
            without.push(round);
        }
        if round == DIND_ROUNDS {
            break;
        }
        sb.stop().await.unwrap();
        sb = hook.start(rt, &name, &plan, &gate).await.unwrap();
    }
    sb.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
    eprintln!(
        "{} of {} boots without dockerd",
        without.len(),
        DIND_ROUNDS + 1
    );
    assert_eq!(without, Vec::<u32>::new(), "boots without dockerd");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_image_without_sh_gives_a_clear_error() {
    let (rt, settings) = runtime().await;
    let image = ImageRef::new("gcr.io/distroless/static-debian12").unwrap();
    let config = pull(&rt, &image).await;
    let plan = BootPlan::builder(&config).no_agent().build().unwrap();
    let dir = assets_dir(&rt, "nosh");
    let assets = write_assets(&dir).unwrap();
    // The agent binary is the merge tool for the Machine settings, so it is always mounted.
    let spec = with_boot_mounts(
        SandboxSpec::new(sandbox_name(&settings, "nosh"), image),
        assets,
        Some(&agent_binary(&dir)),
    );
    let err = BootHook::new()
        .create(&rt, spec, &plan, &Gate::new())
        .await
        .unwrap_err();
    let BootError::Hook { failure, .. } = &err else {
        panic!("{err:?}")
    };
    assert!(matches!(**failure, BootFailure::NoShell { .. }), "{err}");
}

/// The Docker CLI config as `docker login` saves it: the file it read plus `auths` and
/// `credHelpers`, written whole with tab indents.
fn docker_login(config: &str) -> String {
    let mut v: serde_json::Value = serde_json::from_str(config).unwrap();
    v["auths"] = serde_json::json!({"registry.example.test": {"auth": "dXNlcjpwdWRkbGU="}});
    v["credHelpers"] = serde_json::json!({"gcr.io": "gcloud"});
    let two_spaces = serde_json::to_string_pretty(&v).unwrap();
    let lines: Vec<String> = two_spaces
        .lines()
        .map(|l| {
            let body = l.trim_start_matches(' ');
            format!("{}{body}", "\t".repeat((l.len() - body.len()) / 2))
        })
        .collect();
    lines.join("\n")
}

async fn write_guest<S: Sandbox>(sb: &GatedSandbox<S>, path: &str, text: &str) {
    let out = sb
        .exec(
            ExecRequest::sh(format!("cat > {path}"))
                .as_user("root")
                .with_stdin(text.as_bytes().to_vec()),
        )
        .await
        .unwrap();
    assert_eq!(out.status.code, 0);
}

/// The Docker CLI config from `puddle-guest-env` is merged, so a `docker login` survives
/// restarts byte for byte; when the provider stops listing it only Puddle's keys go; a file the
/// merge tool can't parse is left alone and the boot goes on. On Alpine (busybox ash runs the
/// hook; the static agent is the merge tool).
async fn check_merge() {
    const DOCKER: &str = "/root/.docker/config.json";
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(FakeRuntime::ALPINE).unwrap();
    let config = pull(rt, &image).await;
    let proxy = guest_proxy_config(&ProxySettings::default(), &config.env).unwrap();
    let docker = proxy
        .files
        .iter()
        .find(|f| f.path().as_str() == DOCKER)
        .cloned()
        .unwrap();
    let plan = |files: Vec<GuestFile>| {
        BootPlan::builder(&config)
            .env(&proxy.env)
            .files(files)
            .build()
            .unwrap()
    };
    let with = plan(vec![docker.clone()]);
    let without = plan(vec![]);
    let dir = assets_dir(rt, "merge");
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, "merge");
    let spec = with_boot_mounts(
        SandboxSpec::new(name.clone(), image).with_env(&proxy.env),
        assets,
        Some(&agent_binary(&dir)),
    );
    let gate = Gate::new();
    let hook = BootHook::new();

    // Boot 1: Puddle creates the file (0600: it will hold credentials).
    let sb = hook.create(rt, spec, &with, &gate).await.unwrap();
    let (_, created) = sh(&sb, &format!("cat {DOCKER}")).await;
    assert_eq!(
        format!("{created}\n").as_bytes(),
        docker.contents(),
        "boot 1"
    );
    assert_eq!(sh(&sb, &format!("stat -c %a {DOCKER}")).await.1, "600");
    let login = docker_login(&created);
    write_guest(&sb, DOCKER, &login).await;
    sb.stop().await.unwrap();

    // Boots 2 and 3: the login is still there, byte for byte, and so are Puddle's proxies.
    for boot in [2, 3] {
        let sb = hook.start(rt, &name, &with, &gate).await.unwrap();
        let report = &sb.boot_report().stdout;
        assert!(!report.contains("left as it is"), "boot {boot}: {report}");
        assert_eq!(
            sh(&sb, &format!("cat {DOCKER}")).await.1,
            login,
            "boot {boot}"
        );
        sb.stop().await.unwrap();
    }

    // Boot 4: no provider lists the file: Puddle's keys go, the login stays.
    let sb = hook.start(rt, &name, &without, &gate).await.unwrap();
    let (_, text) = sh(&sb, &format!("cat {DOCKER}")).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("proxies").is_none(), "boot 4: {text}");
    assert_eq!(
        v["auths"]["registry.example.test"]["auth"],
        "dXNlcjpwdWRkbGU="
    );
    assert_eq!(v["credHelpers"]["gcr.io"], "gcloud");
    write_guest(&sb, DOCKER, "{ \"auths\": oops").await;
    sb.stop().await.unwrap();

    // Boot 5: a file that isn't JSON is left as it is; the boot goes on.
    let sb = hook.start(rt, &name, &with, &gate).await.unwrap();
    let report = &sb.boot_report().stdout;
    assert!(
        report.contains(&format!(
            "{DOCKER} left as it is: the file is not valid JSON"
        )),
        "boot 5: {report}"
    );
    assert_eq!(
        sh(&sb, &format!("cat {DOCKER}")).await.1,
        "{ \"auths\": oops"
    );
    sb.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
}

/// VS Code's Machine settings are merged as JSONC, so the user's own settings, comments
/// and trailing commas survive restarts byte for byte; an invalid file is left as it is. On
/// Alpine, like [`check_merge`].
async fn check_machine_merge() {
    const MACHINE: &str = puddle_boot::MACHINE_SETTINGS_GUEST;
    const USER: &str = "// mine\n{\n    \"editor.fontSize\": 14, // big\n    \"github.gitAuthentication\": true,\n    \"remote.portsAttributes\": {\n        \"8080\": { \"label\": \"web\" },\n    },\n}\n";
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(FakeRuntime::ALPINE).unwrap();
    let config = pull(rt, &image).await;
    let plan = BootPlan::builder(&config).build().unwrap();
    let dir = assets_dir(rt, "machine");
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, "machine");
    let spec = with_boot_mounts(
        SandboxSpec::new(name.clone(), image),
        assets,
        Some(&agent_binary(&dir)),
    );
    let gate = Gate::new();
    let hook = BootHook::new();

    // Boot 1: Puddle creates the file; the user then edits it.
    let sb = hook.create(rt, spec, &plan, &gate).await.unwrap();
    let (_, created) = sh(&sb, &format!("cat {MACHINE}")).await;
    assert!(
        created.contains("\"remote.autoForwardPortsSource\": \"process\""),
        "{created}"
    );
    write_guest(&sb, MACHINE, USER).await;
    sb.stop().await.unwrap();

    // Boot 2: the user's keys and comments stay, Puddle's arrive, the guard wins.
    let sb = hook.start(rt, &name, &plan, &gate).await.unwrap();
    let (_, merged) = sh(&sb, &format!("cat {MACHINE}")).await;
    assert!(
        merged.starts_with("// mine\n{\n    \"editor.fontSize\": 14, // big\n"),
        "{merged}"
    );
    assert!(
        merged.contains("\"8080\": { \"label\": \"web\" },"),
        "{merged}"
    );
    assert!(
        merged.contains("\"github.gitAuthentication\": false"),
        "{merged}"
    );
    assert!(
        merged.contains("\"remote.autoForwardPortsFallback\": 0"),
        "{merged}"
    );
    sb.stop().await.unwrap();

    // Boot 3: nothing changes, byte for byte.
    let sb = hook.start(rt, &name, &plan, &gate).await.unwrap();
    assert_eq!(sh(&sb, &format!("cat {MACHINE}")).await.1, merged, "boot 3");
    write_guest(&sb, MACHINE, "{ \"editor.fontSize\": oops").await;
    sb.stop().await.unwrap();

    // Boot 4: an invalid file is left as it is; the boot goes on.
    let sb = hook.start(rt, &name, &plan, &gate).await.unwrap();
    let report = &sb.boot_report().stdout;
    assert!(
        report.contains(&format!(
            "{MACHINE} left as it is: the file is not valid JSONC"
        )),
        "boot 4: {report}"
    );
    assert_eq!(
        sh(&sb, &format!("cat {MACHINE}")).await.1,
        "{ \"editor.fontSize\": oops"
    );
    sb.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_merged_machine_settings_keep_the_users_jsonc_across_boots() {
    Box::pin(check_machine_merge()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_merged_docker_config_keeps_a_docker_login_across_boots() {
    Box::pin(check_merge()).await;
}

async fn as_agent<S: Sandbox>(sb: &GatedSandbox<S>, script: &str) -> (i32, String) {
    let out = sb
        .exec(ExecRequest::sh(script).as_user("agent"))
        .await
        .unwrap();
    let said = format!("{}{}", out.stdout_text(), out.stderr_text());
    (out.status.code, said.trim_end().to_owned())
}

/// The session user `agent` on a real image: made by the hook at the first free uid, with its
/// home and Puddle's files there its own, root through `sudo` when the image has it, low ports
/// open, and the same user after a restart.
async fn check_session_user(image: &str, tag: &str, uid: &str, has_sudo: bool) {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(image).unwrap();
    let config = pull(rt, &image).await;
    let plan = BootPlan::builder(&config)
        .session_user(SessionUser::Agent)
        .build()
        .unwrap();
    let dir = assets_dir(rt, tag);
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, tag);
    let spec = with_boot_mounts(
        SandboxSpec::new(name.clone(), image),
        assets,
        Some(&agent_binary(&dir)),
    );
    let gate = Gate::new();
    let hook = BootHook::new();
    let sb = hook.create(rt, spec, &plan, &gate).await.unwrap();
    let report = &sb.boot_report().stdout;
    assert!(
        report.contains(&format!("session user agent added (uid {uid})")),
        "{report}"
    );
    check_agent_boot(&sb, uid, has_sudo).await;
    sb.stop().await.unwrap();
    let again = hook.start(rt, &name, &plan, &gate).await.unwrap();
    assert!(
        !again.boot_report().stdout.contains("added"),
        "{}",
        again.boot_report().stdout
    );
    check_agent_boot(&again, uid, has_sudo).await;
    again.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
}

async fn check_agent_boot<S: Sandbox>(sb: &GatedSandbox<S>, uid: &str, has_sudo: bool) {
    let report = &sb.boot_report().stdout;
    let sudo = if has_sudo {
        "sudo at"
    } else {
        "no sudo in this image"
    };
    assert!(
        report.contains(&format!("session user agent (uid {uid}), {sudo}")),
        "{report}"
    );
    let (code, said) = as_agent(sb, "id -un; id -u; echo \"$HOME\"").await;
    assert_eq!(
        (code, said.as_str()),
        (0, format!("agent\n{uid}\n/home/agent").as_str())
    );
    // Puddle's files below the home, and the directories it made for them, are the user's.
    // A plain exec as the session user sees its name, like a login does (the fork's agentd sets
    // `USER` and `LOGNAME` next to `HOME`).
    let (code, said) = as_agent(sb, "printenv USER; printenv LOGNAME").await;
    assert_eq!(
        (code, said.as_str()),
        (0, "agent\nagent"),
        "USER and LOGNAME"
    );
    let machine = puddle_boot::machine_settings_path(SessionUser::Agent);
    let (code, said) = as_agent(
        sb,
        &format!("ls -ld /home/agent /home/agent/.vscode-server {machine} | awk '{{print $3}}' | sort -u; touch /home/agent/.vscode-server/w"),
    )
    .await;
    assert_eq!(
        (code, said.as_str()),
        (0, "agent"),
        "the home is the user's"
    );
    let (code, said) = as_agent(sb, "cat /proc/sys/net/ipv4/ip_unprivileged_port_start").await;
    assert_eq!((code, said.as_str()), (0, "0"));
    if has_sudo {
        let (code, said) = as_agent(sb, "sudo -n id -u && sudo -n -i sh -c 'id -un; pwd'").await;
        assert_eq!((code, said.as_str()), (0, "0\nroot\n/root"), "sudo is root");
    }
}

/// What a variable of the plan reaches: `sudo` (the keep list), a bash that reads no login file
/// (the block in `/etc/bash.bashrc`) and zsh (`/etc/zsh/zshenv`, only when zsh is installed), and
/// the same after a restart with a changed value (the block is replaced, never added twice).
async fn check_variables_survive_sudo_and_new_shells(image: &str, tag: &str) {
    let (rt, settings) = runtime().await;
    let rt = &rt;
    let image = ImageRef::new(image).unwrap();
    let config = pull(rt, &image).await;
    let dir = assets_dir(rt, tag);
    let assets = write_assets(&dir).unwrap();
    let name = sandbox_name(&settings, tag);
    let spec_for = |env: &GuestEnv| {
        with_boot_mounts(
            SandboxSpec::new(name.clone(), image.clone()).with_env(env),
            assets.clone(),
            Some(&agent_binary(&dir)),
        )
    };
    let plan_for = |env: &GuestEnv| {
        BootPlan::builder(&config)
            .session_user(SessionUser::Agent)
            .env(env)
            .build()
            .unwrap()
    };
    let mut env = GuestEnv::new();
    env.set("KEPT_T_VAR", "one two 'quoted' $HOME").unwrap();
    let gate = Gate::new();
    let hook = BootHook::new();
    let sb = hook
        .create(rt, spec_for(&env), &plan_for(&env), &gate)
        .await
        .unwrap();
    check_variable(&sb, "one two 'quoted' $HOME").await;
    sb.stop().await.unwrap();
    env.set("KEPT_T_VAR", "three").unwrap();
    let again = hook.start(rt, &name, &plan_for(&env), &gate).await.unwrap();
    // The sandbox's own environment is the old value until the host applies it (a different
    // piece); the files carry the new one, which is what a new terminal reads.
    let (code, said) = as_agent(
        &again,
        "env -u KEPT_T_VAR bash -ic 'printf \"%s\" \"$KEPT_T_VAR\"' 2>/dev/null",
    )
    .await;
    assert_eq!(
        (code, said.as_str()),
        (0, "three"),
        "a new bash after a restart"
    );
    let (code, said) = as_agent(&again, "grep -c '>>> Puddle shell >>>' /etc/bash.bashrc").await;
    assert_eq!((code, said.as_str()), (0, "1"), "one block, replaced");
    again.stop().await.unwrap();
    rt.remove(&name).await.unwrap();
}

async fn check_variable<S: Sandbox>(sb: &GatedSandbox<S>, value: &str) {
    // `sudo` keeps it (the keep list), where the default drops everything.
    let (code, said) = as_agent(sb, "sudo -n sh -c 'printf \"%s\" \"$KEPT_T_VAR\"'").await;
    assert_eq!((code, said.as_str()), (0, value), "sudo keeps the variable");
    // `sudo -i` and a bash without a login read the files.
    let (code, said) = as_agent(
        sb,
        "echo 'printf \"%s\" \"$KEPT_T_VAR\"' | env -u KEPT_T_VAR sudo -n -i",
    )
    .await;
    assert_eq!(
        (code, said.as_str()),
        (0, value),
        "sudo -i reaches the login files"
    );
    let (code, said) = as_agent(
        sb,
        "env -u KEPT_T_VAR bash -ic 'printf \"%s\" \"$KEPT_T_VAR\"' 2>/dev/null",
    )
    .await;
    assert_eq!((code, said.as_str()), (0, value), "a bash without a login");
    // Debian's own text in the file is still there.
    let (code, said) = as_agent(sb, "grep -c 'System-wide .bashrc' /etc/bash.bashrc").await;
    assert_eq!((code, said.as_str()), (0, "1"), "the image's lines stay");
    let (code, said) = as_agent(
        sb,
        "if command -v zsh >/dev/null; then env -u KEPT_T_VAR zsh -c 'printf \"%s\" \"$KEPT_T_VAR\"'; \
         else test -e /etc/zsh/zshenv && echo made-without-zsh || printf '%s' \"$KEPT_T_VAR\"; fi",
    )
    .await;
    assert_eq!(
        (code, said.as_str()),
        (0, value),
        "zsh, or no zsh file without zsh"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_variables_survive_sudo_and_reach_new_bash_and_zsh_shells() {
    Box::pin(check_variables_survive_sudo_and_new_shells(
        FakeRuntime::DEBIAN,
        "varsh",
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_session_user_agent_debian_devcontainer() {
    // The image has `vscode` at uid 1000 and sudo.
    Box::pin(check_session_user(
        FakeRuntime::DEBIAN,
        "sudeb",
        "1001",
        true,
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn vm_session_user_agent_alpine() {
    // busybox only: no useradd, no sudo, uid 1000 free.
    Box::pin(check_session_user(
        FakeRuntime::ALPINE,
        "sualp",
        "1000",
        false,
    ))
    .await;
}
