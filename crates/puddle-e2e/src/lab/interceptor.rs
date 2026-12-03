// SPDX-License-Identifier: AGPL-3.0-or-later
//! mitmproxy (`mitmdump`) as two corporate proxies: a TLS interceptor whose root is made for the
//! run, and a proxy that demands NTLM. Needs `PUDDLE_MITMDUMP_BIN`; with it unset `start` skips,
//! unless `PUDDLE_REQUIRE_MITMPROXY=1`, which makes a missing mitmproxy a failure (CI sets it).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{
    KillOnDrop, LOCAL, Prefix, READY, Requirement, StartCost, StartSlot, configured_or_skip, procs,
    read, require_file, stop, wait_ready,
};

/// The test root of one interceptor: made before the proxy starts and handed to it, so a test
/// can put it in a trust store (or leave it out) before any connection.
pub struct Root {
    pem: String,
    der: Vec<u8>,
    key_pem: String,
}

impl Root {
    /// A new self-signed CA named after `prefix`.
    ///
    /// # Panics
    /// When key generation fails.
    #[must_use]
    pub fn generate(prefix: &Prefix) -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        // A real root says it may sign certificates; Python 3.13 and newer refuse one that does not.
        params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        params.distinguished_name.push(
            rcgen::DnType::CommonName,
            format!("Puddle lab interceptor root {}", prefix.as_str()),
        );
        let cert = params.self_signed(&key).unwrap();
        Self {
            pem: cert.pem(),
            der: cert.der().to_vec(),
            key_pem: key.serialize_pem(),
        }
    }

    /// The certificate, PEM.
    #[must_use]
    pub fn pem(&self) -> &str {
        &self.pem
    }

    /// The certificate, DER.
    #[must_use]
    pub fn der(&self) -> &[u8] {
        &self.der
    }
}

/// The split-DNS addon for `names`, each with the port that replaces the one asked for (`None`
/// keeps it).
fn split_dns(names: &[(&str, Option<u16>)]) -> String {
    let set = names
        .iter()
        .map(|(n, port)| {
            let port = port.map_or_else(|| "None".to_owned(), |p| p.to_string());
            format!("\"{n}\": {port}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    include_str!("split_dns_addon.py").replace("{__NAMES__}", &format!("{{{set}}}"))
}

/// The NTLM addon: it answers `502` for a `.invalid` name it does not know, and passes the
/// `names` the split-DNS addon resolves on to their server.
fn ntlm_addon(names: &[(&str, Option<u16>)]) -> String {
    let set = names
        .iter()
        .map(|(n, _)| format!("\"{n}\""))
        .collect::<Vec<_>>()
        .join(", ");
    include_str!("ntlm_proxy_addon.py").replace("{__NAMES__}", &format!("{{{set}}}"))
}

/// Names without a port of their own.
fn plain(names: &[&str]) -> Vec<(String, Option<u16>)> {
    names.iter().map(|n| ((*n).to_owned(), None)).collect()
}

fn borrowed(names: &[(String, Option<u16>)]) -> Vec<(&str, Option<u16>)> {
    names.iter().map(|(n, p)| (n.as_str(), *p)).collect()
}

/// The port in mitmproxy's `HTTP(S) proxy listening at 127.0.0.1:39551.` log line.
fn listening_port(log: &str) -> Option<u16> {
    let rest = log.split("proxy listening at ").nth(1)?;
    let line = rest.lines().next()?.trim_end_matches('.');
    line.rsplit(':').next()?.parse().ok()
}

/// Waits until `child` has logged the port it bound, and returns it.
///
/// # Panics
/// When the child exits first or logs nothing within `within`; the message then says what the
/// child's processes were doing and how long the machine took to start a trivial program.
fn wait_listening(child: &mut Child, log_path: &Path, within: Duration) -> u16 {
    let waited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        puddle_test_kit::eventually_blocking("mitmproxy did not log its port", within, || {
            if let Some(port) = listening_port(&read(log_path)) {
                return Ok(port);
            }
            if let Ok(Some(status)) = child.try_wait() {
                panic!("mitmproxy exited early ({status})\n{}", read(log_path));
            }
            Err(format!("no port logged yet\n{}", read(log_path)))
        })
    }));
    waited.unwrap_or_else(|panic| {
        let evidence = procs::stall_evidence(child);
        // A child that never logged its port would outlive the panic and keep the runner's pipes open.
        drop(child.kill());
        drop(child.wait());
        let why = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("mitmproxy did not log its port");
        panic!("{why}\n{evidence}")
    })
}

/// A running `mitmdump`; stopped on drop.
struct Mitm {
    child: Child,
    port: u16,
    prefix: Prefix,
    dir: tempfile::TempDir,
    started: StartCost,
}

impl Mitm {
    /// `extra` are the mode-specific arguments; `root` is installed as the signing CA.
    fn spawn(kind: &str, root: Option<&Root>, extra: &[String], addons: &[String]) -> Option<Self> {
        let bin = std::env::var_os("PUDDLE_MITMDUMP_BIN");
        // A missing program is a skip (`None`); `configured_or_skip` panics instead when required.
        configured_or_skip(
            bin.is_some(),
            Requirement::from_env("PUDDLE_REQUIRE_MITMPROXY"),
            "PUDDLE_REQUIRE_MITMPROXY",
            "set PUDDLE_MITMDUMP_BIN to run against mitmproxy",
        )
        .then_some(())?;
        let bin = bin.unwrap();
        require_file(&bin, "PUDDLE_MITMDUMP_BIN");
        let prefix = Prefix::new(kind);
        // Held until the proxy listens; the wait for it is not part of the start's cost.
        let slot = StartSlot::take(prefix.as_str());
        let begun = Instant::now();
        let dir = tempfile::Builder::new()
            .prefix(prefix.as_str())
            .tempdir()
            .unwrap();
        let confdir: PathBuf = dir.path().join("conf");
        fs::create_dir(&confdir).unwrap();
        if let Some(root) = root {
            // mitmproxy reads its signing CA from one file: the key, then the certificate.
            fs::write(
                confdir.join("mitmproxy-ca.pem"),
                format!("{}{}", root.key_pem, root.pem),
            )
            .unwrap();
        }
        let mut command = Command::new(bin);
        command
            // The log is read while the proxy runs; Python buffers a redirected stdout.
            .env("PYTHONUNBUFFERED", "1")
            // Port 0: mitmproxy binds the port itself and logs the one it got, so no other
            // process can take it between a pick and the bind.
            .args(["--listen-host", &LOCAL.to_string(), "--listen-port", "0"])
            .arg("--set")
            .arg(format!("confdir={}", confdir.display()))
            .args(["--set", "flow_detail=1", "--set", "termlog_verbosity=info"])
            // The origins in tests have certificates of their own roots; the interceptor's
            // upstream leg does not check them (a client's own check is what a test measures).
            .args(["--set", "ssl_insecure=true"]);
        for (n, addon) in addons.iter().enumerate() {
            let path = dir.path().join(format!("addon{n}.py"));
            fs::write(&path, addon).unwrap();
            command.arg("-s").arg(path);
        }
        let log = fs::File::create(dir.path().join("mitm.log")).unwrap();
        let mut child = KillOnDrop::new(super::track(
            command
                .args(extra)
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        ));
        let log_path = dir.path().join("mitm.log");
        let port = wait_listening(child.child(), &log_path, READY);
        drop(slot);
        wait_ready(port, Some(child.child()), READY, || read(&log_path));
        let started = StartCost::measure(&prefix, begun, Some(child.child()));
        Some(Self {
            child: child.release(),
            port,
            prefix,
            dir,
            started,
        })
    }

    fn log_path(&self) -> PathBuf {
        self.dir.path().join("mitm.log")
    }

    fn log(&self) -> String {
        // The log is a file the proxy flushes per line; a moment covers the last flow.
        std::thread::sleep(Duration::from_millis(300));
        read(&self.dir.path().join("mitm.log"))
    }
}

impl Drop for Mitm {
    fn drop(&mut self) {
        stop(&mut self.child);
    }
}

/// A TLS-intercepting explicit proxy: every `CONNECT` is terminated and re-signed with the run's
/// [`Root`], as a corporate inspection proxy does.
pub struct Interceptor {
    mitm: Mitm,
    root: Root,
}

impl Interceptor {
    /// Starts the interceptor, or `None` (skip) without `PUDDLE_MITMDUMP_BIN`. `names` are
    /// resolved only by the interceptor, to loopback (split DNS: this host cannot resolve them).
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start(names: &[&str]) -> Option<Self> {
        Self::start_on_ports(&plain(names))
    }

    /// As [`Self::start`], with a port for each name: the interceptor connects the name there
    /// whatever port the client asked for (a decrypted Git host is always on 443, which a lab
    /// cannot bind).
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start_on_ports(names: &[(String, Option<u16>)]) -> Option<Self> {
        let root = Root::generate(&Prefix::new("root"));
        let addon = split_dns(&borrowed(names));
        let mitm = Mitm::spawn("interceptor", Some(&root), &[], &[addon])?;
        Some(Self { mitm, root })
    }

    /// An interceptor that also demands NTLM sign-in before it opens a tunnel, as a company proxy
    /// that wants the Windows sign-in and inspects TLS does: the handshake of [`NtlmProxy`] on
    /// the `CONNECT`, then every tunnel terminated and re-signed with the run's [`Root`].
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start_signing_in(names: &[&str]) -> Option<Self> {
        Self::start_signing_in_on_ports(&plain(names))
    }

    /// As [`Self::start_signing_in`], with a port for each name (see [`Self::start_on_ports`]).
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start_signing_in_on_ports(names: &[(String, Option<u16>)]) -> Option<Self> {
        let root = Root::generate(&Prefix::new("root"));
        let names = borrowed(names);
        let addons = [ntlm_addon(&names), split_dns(&names)];
        let mitm = Mitm::spawn("interceptor", Some(&root), &[], &addons)?;
        Some(Self { mitm, root })
    }

    /// The port the interceptor listens on (`127.0.0.1`).
    #[must_use]
    pub fn port(&self) -> u16 {
        self.mitm.port
    }

    /// The file the interceptor logs to (flows, and the sign-in legs when it demands NTLM).
    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        self.mitm.log_path()
    }

    /// The sign-in legs seen so far, in order (none unless it was started with
    /// [`Self::start_signing_in`]).
    #[must_use]
    pub fn legs(&self) -> Vec<NtlmLeg> {
        self.mitm.log().lines().filter_map(parse_leg).collect()
    }

    /// The root every intercepted certificate chains to.
    #[must_use]
    pub fn root(&self) -> &Root {
        &self.root
    }

    /// This fixture's per-run prefix.
    #[must_use]
    pub fn prefix(&self) -> &Prefix {
        &self.mitm.prefix
    }

    /// What the start cost, in wall-clock and CPU time.
    #[must_use]
    pub fn start_cost(&self) -> StartCost {
        self.mitm.started
    }

    /// The flow log: one line per intercepted request (`GET https://host/path ... 200`).
    #[must_use]
    pub fn log(&self) -> String {
        self.mitm.log()
    }
}

/// One line of the NTLM proxy's handshake log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NtlmLeg {
    /// The proxy demanded NTLM (no usable token yet).
    Demand {
        /// The client connection (first 8 characters of mitmproxy's id).
        conn: String,
    },
    /// The client sent a Type 1 message and got the proxy's challenge.
    Challenge {
        /// The client connection.
        conn: String,
    },
    /// The client sent a Type 3 message and was accepted.
    Accepted {
        /// The client connection.
        conn: String,
        /// `DOMAIN\user` from the Type 3 message.
        user: String,
        /// Whether the response was NTLMv2-sized.
        long_response: bool,
    },
}

/// A proxy that answers `407` with an NTLM challenge and accepts any well-formed Type 3. It tests
/// the protocol (three legs on one connection), not the identity. Tunnels are not intercepted.
pub struct NtlmProxy {
    mitm: Mitm,
}

impl NtlmProxy {
    /// Starts the proxy, or `None` (skip) without `PUDDLE_MITMDUMP_BIN`. `names` are resolved
    /// only by the proxy, to loopback.
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start(names: &[&str]) -> Option<Self> {
        Self::start_on_ports(&plain(names))
    }

    /// As [`Self::start`], with a port for each name (see [`Interceptor::start_on_ports`]).
    ///
    /// # Panics
    /// When mitmproxy is required but missing, or does not start.
    #[must_use]
    pub fn start_on_ports(names: &[(String, Option<u16>)]) -> Option<Self> {
        let names = borrowed(names);
        Mitm::spawn(
            "ntlm",
            None,
            &["--ignore-hosts".into(), ".*".into()],
            &[ntlm_addon(&names), split_dns(&names)],
        )
        .map(|mitm| Self { mitm })
    }

    /// The port the proxy listens on (`127.0.0.1`).
    #[must_use]
    pub fn port(&self) -> u16 {
        self.mitm.port
    }

    /// This fixture's per-run prefix.
    #[must_use]
    pub fn prefix(&self) -> &Prefix {
        &self.mitm.prefix
    }

    /// What the start cost, in wall-clock and CPU time.
    #[must_use]
    pub fn start_cost(&self) -> StartCost {
        self.mitm.started
    }

    /// The proxy's log.
    #[must_use]
    pub fn log(&self) -> String {
        self.mitm.log()
    }

    /// The file the proxy logs to.
    #[must_use]
    pub fn log_path(&self) -> PathBuf {
        self.mitm.log_path()
    }

    /// The handshake legs seen so far, in order.
    #[must_use]
    pub fn legs(&self) -> Vec<NtlmLeg> {
        self.mitm.log().lines().filter_map(parse_leg).collect()
    }
}

fn parse_leg(line: &str) -> Option<NtlmLeg> {
    let rest = &line[line.find("NTLM ")? + 5..];
    let mut words = rest.split_whitespace();
    let kind = words.next()?;
    let conn = words.next()?.to_owned();
    match kind {
        "leg1" => Some(NtlmLeg::Challenge { conn }),
        "leg3" => {
            let user = rest
                .split("user=")
                .nth(1)?
                .split_whitespace()
                .next()?
                .to_owned();
            Some(NtlmLeg::Accepted {
                conn,
                user,
                long_response: rest.contains("long_response=True"),
            })
        }
        "407" => Some(NtlmLeg::Demand { conn }),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
