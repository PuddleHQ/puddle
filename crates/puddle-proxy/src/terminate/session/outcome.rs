// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a terminated connection did, for the audit record.

use super::{
    ANSWER_WITHHELD, AnswerReport, ConnectionOutcome, Context, ForeignCredentialKind, Host,
    HttpRequestLine, LimitCode, PassThroughCode, ReasonCode, Refused, ScrubNotes, Swapped,
};

/// Most stand-in ids one connection record carries; a workspace has few secrets, and a record
/// stays small however many a guest names.
pub(crate) const MAX_UNSWAPPED_STAND_INS: usize = 16;

/// What a connection did, for the audit record.
#[derive(Debug, Default, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one independent fact the connection record carries"
)]
pub(crate) struct Outcome {
    /// The first request's method and path (no query).
    pub(crate) http: Option<HttpRequestLine>,
    /// The first request a rule on method and path refused.
    pub(crate) refused_by_rule: Option<Refused>,
    /// Whether any request had a credential injected.
    pub(crate) injected: bool,
    /// The binding that supplied it.
    pub(crate) binding_id: Option<String>,
    /// The ids of the stand-ins that went out unchanged (wrong host, or in the request target),
    /// each once, at most [`MAX_UNSWAPPED_STAND_INS`].
    pub(crate) unswapped_stand_ins: Vec<String>,
    /// The ids of the stand-ins whose real values an answer held and got back as the stand-in,
    /// each once, at most [`MAX_UNSWAPPED_STAND_INS`].
    pub(crate) scrubbed_stand_ins: Vec<String>,
    /// The kinds of credential the requests carried that Puddle did not add or swap, each once
    /// (`github_token`, ...); empty when the workspace turned the warning off.
    pub(crate) foreign_credentials: Vec<String>,
    /// The kinds of token the answers held that Puddle does not hold, each once
    /// (`github_token`, ...); empty when the workspace turned the warning off.
    pub(crate) answer_credentials: Vec<String>,
    /// The address first connected to.
    pub(crate) resolved_ip: Option<std::net::IpAddr>,
    /// The company-proxy hop that carried the first connection.
    pub(crate) hop: Option<String>,
    /// How the first connection to the real server (and its TLS handshake) went.
    pub(crate) connect: Option<ConnectionOutcome>,
    /// The guest asked for a name other than the `CONNECT` host in its TLS handshake.
    pub(crate) sni_mismatch: bool,
    /// Puddle could not make the certificate for the host (its CA failed to issue the leaf), so
    /// the guest's handshake failed through no fault of the client.
    pub(crate) certificate_unavailable: bool,
    /// The guest's client refused the certificate (it does not trust the workspace's CA).
    pub(crate) certificate_refused: bool,
    /// The connection was passed through to the real server untouched instead of decrypted (a
    /// host decrypted only because the workspace decrypts every host): the code says why.
    pub(crate) passed_through: Option<PassThroughCode>,
    /// The client refused Puddle's certificate for a host decrypted only because the workspace
    /// decrypts every host: it is passed through from now on.
    pub(crate) learned: bool,
    /// The code of the first refusal the credential rules gave a request (`x-puddle-blocked`).
    pub(crate) refused: Option<ReasonCode>,
    /// The code of the limit that ended the connection or cut one of its streams or pipes
    /// (`limit:<code>`), when one did.
    pub(crate) ended: Option<LimitCode>,
    /// The connection was passed through, and its first bytes began SSH to a Git host's name: they
    /// were not passed on, and the guest got the SSH refusal.
    pub(crate) ssh: bool,
}

impl Outcome {
    /// Notes what the stand-in swap did to a request: a swapped stand-in counts as an injected
    /// credential (its id is the binding unless a binding already is), one that went out
    /// unchanged joins the record's list.
    pub(crate) fn record_stand_ins(&mut self, host: &Host, swapped: &Swapped) {
        if let Some(id) = swapped.swapped.first() {
            self.injected = true;
            self.binding_id.get_or_insert_with(|| id.clone());
        }
        for id in &swapped.unswapped {
            tracing::info!(%host, stand_in = %id, "a stand-in went out unchanged (a host it is not for, or the request target)");
            if self.unswapped_stand_ins.len() < MAX_UNSWAPPED_STAND_INS
                && !self.unswapped_stand_ins.contains(id)
            {
                self.unswapped_stand_ins.push(id.clone());
            }
        }
    }

    /// Notes the credentials a request carried that Puddle did not add or swap, unless the
    /// workspace turned the warning off: the kinds join the record and the notice is raised.
    pub(crate) fn record_foreign(&mut self, cx: &Context, kinds: &[ForeignCredentialKind]) {
        cx.termination.foreign_warning().note(
            &cx.workspace,
            &cx.target.host,
            cx.proxy.sink.as_ref(),
            &mut self.foreign_credentials,
            kinds,
        );
    }

    /// Notes the kinds of token the answers held that Puddle does not hold (see
    /// [`scan_answer`]).
    pub(crate) fn record_unknown_tokens(&mut self, report: &AnswerReport) {
        for kind in report.kinds() {
            if !self.answer_credentials.contains(&kind) {
                self.answer_credentials.push(kind);
            }
        }
    }

    /// Notes what the scrub of the answers did: the stand-ins put back, and an answer cut off
    /// because it held a real value that cannot be replaced.
    pub(crate) fn record_scrubbed(&mut self, notes: &ScrubNotes) {
        for id in notes.ids() {
            if self.scrubbed_stand_ins.len() < MAX_UNSWAPPED_STAND_INS
                && !self.scrubbed_stand_ins.contains(&id)
            {
                self.scrubbed_stand_ins.push(id);
            }
        }
        if notes.withheld() {
            self.refused.get_or_insert(ANSWER_WITHHELD);
        }
    }
}

/// The kind to warn about when the swap found a stand-in of Puddle's own that its registry does
/// not hold (see [`super::super::stale`]).
pub(crate) fn stale_kind(reports: &[&Swapped]) -> Option<ForeignCredentialKind> {
    reports
        .iter()
        .any(|report| {
            report
                .unswapped
                .iter()
                .any(|id| id.starts_with("stale-stand-in:"))
        })
        .then_some(ForeignCredentialKind::StaleStandIn)
}
