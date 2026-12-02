// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;

/// An injector with a script that records what it was asked.
pub(crate) struct TestInjector {
    script: Box<dyn Fn(&RequestView<'_>) -> InjectDecision + Send + Sync>,
    pub(crate) seen: Mutex<Vec<(String, String)>>,
    pub(crate) calls: AtomicUsize,
}

impl std::fmt::Debug for TestInjector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestInjector")
    }
}

impl TestInjector {
    pub(crate) fn new(
        script: impl Fn(&RequestView<'_>) -> InjectDecision + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            script: Box::new(script),
            seen: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        })
    }

    /// Injects `Authorization: Basic <canary>` into every request.
    pub(crate) fn always() -> Arc<Self> {
        Self::new(|_| inject(CANARY))
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(crate) fn paths(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, t)| t.clone())
            .collect()
    }
}

pub(crate) fn inject(secret: &str) -> InjectDecision {
    InjectDecision::Inject(Injection::new(
        "binding-1",
        vec![
            InjectedHeader::new("authorization", SecretValue::new(format!("Basic {secret}")))
                .unwrap(),
        ],
    ))
}

pub(crate) fn refuse(status: u16, code: ReasonCode) -> InjectDecision {
    InjectDecision::Refuse(InjectRefusal::new(status, code, "refused by the test"))
}

impl Injector for TestInjector {
    fn decide<'a>(
        &'a self,
        _context: &'a InjectContext<'a>,
        request: &'a RequestView<'a>,
    ) -> BoxFuture<'a, InjectDecision> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((request.method().to_owned(), request.target().to_owned()));
        let decision = (self.script)(request);
        Box::pin(std::future::ready(decision))
    }
}

// ---------------------------------------------------------------------------------------------
// The proxy under test.

/// Resolves each name to fixed addresses (every `with` call for a name adds one), whatever the
/// port. A name given a `later` answer (a rebinding resolver) gets it from the second lookup on,
/// whatever it was asked for. Every lookup is counted.
#[derive(Debug, Default)]
pub(crate) struct Fixed {
    names: Mutex<HashMap<String, Vec<SocketAddr>>>,
    later: Mutex<HashMap<String, Vec<SocketAddr>>>,
    pub(super) lookups: Arc<AtomicUsize>,
}

impl Fixed {
    pub(crate) fn with(self, name: &str, addr: SocketAddr) -> Self {
        self.names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(name.to_owned())
            .or_default()
            .push(addr);
        self
    }

    pub(crate) fn then(self, name: &str, addr: SocketAddr) -> Self {
        self.later
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(name.to_owned())
            .or_default()
            .push(addr);
        self
    }
}

impl Resolver for Fixed {
    fn resolve<'a>(
        &'a self,
        name: &'a DomainName,
        _port: u16,
    ) -> BoxFuture<'a, io::Result<Vec<SocketAddr>>> {
        let nth = self.lookups.fetch_add(1, Ordering::SeqCst);
        let later = if nth > 0 {
            self.later
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(name.as_str())
                .cloned()
        } else {
            None
        };
        let found = later.or_else(|| {
            self.names
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(name.as_str())
                .cloned()
        });
        Box::pin(async move {
            found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such name"))
        })
    }
}
