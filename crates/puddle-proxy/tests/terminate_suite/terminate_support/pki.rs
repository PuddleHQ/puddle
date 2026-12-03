// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// A certificate authority of the fake internet and the leaves it signs.
pub(crate) struct Pki {
    issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
    pub(crate) root: CertificateDer<'static>,
}

/// What is wrong with a leaf, if anything.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flaw {
    None,
    Expired,
    NotYetValid,
    /// Signed by a root nobody trusts.
    UnknownRoot,
    /// Valid for another name.
    WrongName,
    /// Self-signed, no CA at all.
    SelfSigned,
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

impl Pki {
    pub(crate) fn new() -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(
            rcgen::DnType::CommonName,
            format!("fake internet root {}", NEXT.fetch_add(1, Ordering::SeqCst)),
        );
        let cert = params.self_signed(&key).unwrap();
        Self {
            root: cert.der().clone(),
            issuer: rcgen::Issuer::new(params, key),
        }
    }

    pub(crate) fn server_config(&self, name: &str, flaw: Flaw) -> Arc<rustls::ServerConfig> {
        self.server_config_with(name, flaw, false)
    }

    /// As [`Self::server_config`]; `ask_client` makes the server ask for a client certificate and
    /// go on without one.
    pub(crate) fn server_config_with(
        &self,
        name: &str,
        flaw: Flaw,
        ask_client: bool,
    ) -> Arc<rustls::ServerConfig> {
        let sans = if flaw == Flaw::WrongName {
            "other.example".to_owned()
        } else {
            name.to_owned()
        };
        // `name` may list several names, comma separated: the certificate is valid for each.
        let mut params =
            rcgen::CertificateParams::new(sans.split(',').map(str::to_owned).collect::<Vec<_>>())
                .unwrap();
        params.distinguished_name.push(
            rcgen::DnType::CommonName,
            name.split(',').next().unwrap_or(name),
        );
        match flaw {
            Flaw::Expired => {
                params.not_before = rcgen::date_time_ymd(2000, 1, 1);
                params.not_after = rcgen::date_time_ymd(2001, 1, 1);
            }
            Flaw::NotYetValid => {
                params.not_before = rcgen::date_time_ymd(2090, 1, 1);
                params.not_after = rcgen::date_time_ymd(2091, 1, 1);
            }
            _ => {
                params.not_before = rcgen::date_time_ymd(2020, 1, 1);
                params.not_after = rcgen::date_time_ymd(2090, 1, 1);
            }
        }
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = match flaw {
            Flaw::UnknownRoot => Self::new().sign(&params, &key),
            Flaw::SelfSigned => params.self_signed(&key).unwrap(),
            _ => self.sign(&params, &key),
        };
        let builder = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap();
        let builder = if ask_client {
            let mut roots = rustls::RootCertStore::empty();
            roots.add(self.root.clone()).unwrap();
            let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider(),
            )
            .allow_unauthenticated()
            .build()
            .unwrap();
            builder.with_client_cert_verifier(verifier)
        } else {
            builder.with_no_client_auth()
        };
        let config = builder
            .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::from(key))
            .unwrap();
        Arc::new(config)
    }

    fn sign(&self, params: &rcgen::CertificateParams, key: &rcgen::KeyPair) -> rcgen::Certificate {
        params.signed_by(key, &self.issuer).unwrap()
    }

    /// A client for the proxy to reach this PKI's servers (and the system's).
    pub(crate) fn tls_client(&self) -> TlsClient {
        TlsClient::new([self.root.clone()]).unwrap()
    }
}

// ---------------------------------------------------------------------------------------------
// The fake upstream.
