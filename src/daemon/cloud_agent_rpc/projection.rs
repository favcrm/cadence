//! Cloud-agent projection state, admission snapshots, and read transport.

use super::super::{required_str, AgentCaller};
use crate::cloud_agent::{self, wire::HostedCloudTransport, CloudTransport, Sender, Source};
use crate::error::{Error, Result};
use crate::remote_cli::RemoteTarget;
use serde_json::Value;

pub(super) fn sender_from_caller(caller: &AgentCaller) -> Sender {
    match caller {
        AgentCaller::Operator => Sender::Operator,
        AgentCaller::Agent(alias) => Sender::Agent(alias.clone()),
    }
}

pub(super) fn allow(params: &Value, keys: &[&str], verb: &str) -> Result<()> {
    let object = params
        .as_object()
        .ok_or_else(|| Error::rejected(format!("{verb} parameters must be an object")))?;
    if let Some(key) = object.keys().find(|key| !keys.contains(&key.as_str())) {
        return Err(Error::invalid(
            "cloud_agent_identity_field",
            format!(
                "{verb} refused: '{key}' is not a transport field — sender, role, tenant, \
                 session and remote ids are derived by the daemon, never supplied"
            ),
        ));
    }
    Ok(())
}

pub(super) fn cloud_agent_id(params: &Value) -> Result<&str> {
    let id = required_str(params, "cloud_agent_id")?;
    if id.len() < 8 || id.len() > 64 || !id.starts_with("cld-") {
        return Err(Error::invalid(
            "cloud_agent_invalid_id",
            "cloud_agent_id must be a local cloud-agent id",
        ));
    }
    Ok(id)
}

/// What one admission covers for one operation, fixed when the read began.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    /// The operation had settled before this read was admitted, and — for the
    /// one operation the platform was asked about — the platform's own answer
    /// is terminal-completed. Its whole durable row set may be projected.
    Settled,
    /// The operation was admitted but had NOT settled when this read began.
    /// Only the caller's own request text may be projected: a settlement that
    /// lands later is never served under an admission that did not cover it.
    Request,
}

/// Only cloud-scope refusals and remote uncertainty become incomplete
/// history. Identity, isolation, execution and local storage errors propagate.
pub(super) fn projection_denial(error: Error) -> Result<String> {
    match error.code() {
        Some(
            code @ ("cloud_agent_not_connected"
            | "cloud_agent_consent_required"
            | "cloud_agent_scope_revoked"
            | "cloud_agent_unauthorized"
            | "cloud_agent_unavailable"
            | "cloud_agent_uncertain"
            | "cloud_agent_receipt_conflict"
            | "cloud_agent_reply_missing"
            | "cloud_agent_authority_missing"),
        ) => Ok(code.to_string()),
        _ if matches!(error, Error::OutcomeUnknown(_)) => Ok("cloud_agent_uncertain".to_string()),
        _ => Err(error),
    }
}

/// Distinguish transport uncertainty from a local receipt-write failure that
/// the dedicated read path may also wrap as `cloud_agent_uncertain`.
pub(super) struct ProjectionReadTransport {
    pub(super) remote_failed: std::cell::Cell<bool>,
}

impl CloudTransport for ProjectionReadTransport {
    fn connect(
        &self,
        target: &RemoteTarget,
        conversation_id: &str,
        source: Option<&Source>,
    ) -> Result<cloud_agent::RemoteAgent> {
        let answer = HostedCloudTransport.connect(target, conversation_id, source);
        self.remote_failed.set(answer.is_err());
        answer
    }

    fn submit(
        &self,
        target: &RemoteTarget,
        request: &cloud_agent::SubmitRequest<'_>,
    ) -> Result<cloud_agent::RemoteOperation> {
        HostedCloudTransport.submit(target, request)
    }

    fn read(
        &self,
        target: &RemoteTarget,
        conversation_id: &str,
        operation_id: &str,
        source: &Source,
    ) -> Result<cloud_agent::RemoteOperation> {
        let answer = HostedCloudTransport.read(target, conversation_id, operation_id, source);
        self.remote_failed.set(answer.is_err());
        answer
    }

    fn cancel(
        &self,
        target: &RemoteTarget,
        conversation_id: &str,
        operation_id: &str,
        source: &Source,
    ) -> Result<()> {
        HostedCloudTransport.cancel(target, conversation_id, operation_id, source)
    }
}

/// What a single row may project under this admission.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    /// Project the row whole.
    Full,
    /// Project only the caller's own request text (an unsettled operation).
    Request,
    /// Never project this row.
    Never,
}

/// What the platform itself reported for the one operation an admission
/// asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlatformState {
    /// Terminal-completed: the stored receipt is the caller's own settled
    /// content, so it may be projected.
    Completed,
    /// Nonterminal or failed — or a settled receipt its terminal answer
    /// contradicts, which the read above refuses outright. Either way no
    /// stored reply text is presented.
    Unsettled,
}

/// One cloud connection's admitted operation states.
pub(super) struct CloudScope {
    pub(super) cloud_agent_id: String,
    pub(super) source: Source,
    pub(super) admitted: std::collections::BTreeMap<String, Admission>,
}

/// One alias' cloud rows as a non-thread reader sees them: which ids are
/// cloud content, which of those this caller may project, and why the rest
/// were withheld. Produced by [`super::Shared::admit_cloud_rows`] from a single
/// snapshot of the same predicate the thread readers use.
pub(in crate::daemon) struct CloudRowAdmission {
    pub(in crate::daemon) cloud: std::collections::BTreeSet<String>,
    pub(in crate::daemon) readable: std::collections::BTreeSet<String>,
    pub(in crate::daemon) withheld: Option<String>,
}

/// The caller's own admitted view of one alias.
///
/// THE RULE, enforced by construction in [`CloudProjection::row`]: a
/// projection renders a row only if that row was affirmatively admitted in a
/// snapshot taken when the read began — BEFORE any authority proof — and the
/// projection re-resolves that snapshot whenever an observation names
/// anything outside it ([`CloudProjection::needs_readmission`]). Nothing is
/// admitted by default: an unknown message id, a row that appeared during a
/// wait, and a derived row that resolved after admission are all withheld
/// until a fresh admission names them, so a read can never widen the set of
/// rows it renders beyond what authority was proven for.
///
/// A cloud alias carries the caller's own source per connection, and every
/// projected row must resolve to an operation that source was admitted for,
/// in the state the admission covered. An ordinary local alias projects
/// unchanged — except for cloud-DERIVED rows (a routed `worker_result` whose
/// immutable origin reaches a cloud request/result): those are cloud content
/// off the cloud alias too. Delivery-bound UIDs (or the operator) still need
/// current read admission on each backing connection.
pub(in crate::daemon) struct CloudProjection {
    /// A denied cloud alias must not become an ordinary empty snapshot.
    cloud_alias: bool,
    /// Observed cloud ids, including denied ones. New ids require readmission;
    /// already-denied ids do not trigger a second proof in the same call.
    pub(super) known: std::collections::BTreeSet<String>,
    scopes: Vec<CloudScope>,
    /// Cloud-derived rows on an ordinary alias by message id, with the
    /// delivered UID binding.
    pub(super) derived:
        std::collections::HashMap<String, crate::store::cloud_agent::CloudDerivedRow>,
    /// Current read admission, separate from immutable delivery provenance.
    /// The ordinary mail of an ordinary alias, enumerated in the same
    /// snapshot. This is what makes that alias' own rows admitted explicitly
    /// rather than by absence from [`Self::derived`]. Empty when this
    /// projection is unscoped (the alias carries no cloud content at all) or
    /// scoped (a cloud alias' rows route through [`Self::scopes`]).
    ordinary: std::collections::BTreeSet<String>,
    /// The caller's verified agent UID, when the connection derives one.
    viewer: Option<String>,
    /// The verified logical owner (issuer + subject) proved for EACH admitted
    /// backing connection, by `cloud_agent_id`. One alias can hold several
    /// connections, so a proof for one of them must never admit another's
    /// retained content: every derived row is compared with the owner proved
    /// for its OWN connection, and an unproved connection denies.
    pub(super) admitted_owners: std::collections::HashMap<String, crate::store::cloud_agent::Owner>,
    /// The connection is provably the operator.
    operator: bool,
    /// Why cloud content was withheld for this read, if it was. The read still
    /// succeeds and the page carries this, so a reader is told the cloud
    /// history is incomplete rather than shown an empty one as if complete.
    pub(in crate::daemon) withheld: Option<String>,
    /// Denials attributed to the caller's own cloud messages. A scoped
    /// thread may report one only after that message passes its thread,
    /// project and private-work filters.
    pub(super) scoped_denials: std::collections::HashMap<String, String>,
}

impl Default for CloudProjection {
    /// Nothing admitted: every row withholds. The fail-closed projection for
    /// content that cannot be classified at all.
    fn default() -> Self {
        Self {
            cloud_alias: true,
            known: std::collections::BTreeSet::new(),
            scopes: Vec::new(),
            derived: std::collections::HashMap::new(),
            ordinary: std::collections::BTreeSet::new(),
            viewer: None,
            admitted_owners: std::collections::HashMap::new(),
            operator: false,
            withheld: None,
            scoped_denials: std::collections::HashMap::new(),
        }
    }
}

impl CloudProjection {
    pub(in crate::daemon) fn scoped_denial(&self, message_id: &str) -> Option<&str> {
        self.scoped_denials.get(message_id).map(String::as_str)
    }

    /// A member relayed by the board cannot use its operator cloud proof.
    pub(in crate::daemon) fn member_ordinary_message(&self, id: &str) -> bool {
        !self.cloud_alias && self.ordinary.contains(id)
    }

    /// Whether a row this read ALREADY PROJECTED is still admissible under
    /// this (fresh) projection with the content the page carries. A settled
    /// admission accepts; a request-only admission accepts only when the
    /// projected row carries no `result`/`error`, because its redaction would
    /// remove content this page already shows; an unadmitted row refuses.
    /// Mirrors [`Self::messages`] without copying any payload.
    pub(in crate::daemon) fn admits_projected_row(&self, message: &crate::store::Message) -> bool {
        match self.row(&message.id) {
            Row::Full => true,
            Row::Request => message.result.is_none() && message.error.is_none(),
            Row::Never => false,
        }
    }

    /// Whether a row stays ADMITTED at all under this (fresh) projection:
    /// settled or request-only both qualify, an unknown or denied row does
    /// not. For content derived from a named row the page does not return,
    /// where no `result`/`error` is projected.
    pub(in crate::daemon) fn admits_row(&self, message_id: &str) -> bool {
        !matches!(self.row(message_id), Row::Never)
    }

    /// A cloud alias, admitted per operation for this caller's own source.
    pub(super) fn cloud(
        scopes: Vec<CloudScope>,
        known: std::collections::BTreeSet<String>,
    ) -> Self {
        Self {
            cloud_alias: true,
            known,
            scopes,
            derived: std::collections::HashMap::new(),
            ordinary: std::collections::BTreeSet::new(),
            viewer: None,
            admitted_owners: std::collections::HashMap::new(),
            operator: false,
            withheld: None,
            scoped_denials: std::collections::HashMap::new(),
        }
    }

    pub(super) fn missing_authority(known: std::collections::BTreeSet<String>) -> Self {
        Self {
            known,
            withheld: Some("cloud_agent_authority_missing".to_string()),
            ..Self::default()
        }
    }

    /// An ordinary alias holding cloud-derived rows: those rows are bound to
    /// the UIDs their delivery carried, and the alias' own mail is admitted
    /// by enumeration — the snapshot names exactly the rows that were
    /// ordinary when the read began.
    pub(super) fn derived_rows(
        rows: Vec<crate::store::cloud_agent::CloudDerivedRow>,
        ordinary: Vec<String>,
        viewer: Option<String>,
        operator: bool,
    ) -> Self {
        Self {
            cloud_alias: false,
            known: std::collections::BTreeSet::new(),
            scopes: Vec::new(),
            derived: rows
                .into_iter()
                .map(|row| (row.message_id.clone(), row))
                .collect(),
            ordinary: ordinary.into_iter().collect(),
            viewer,
            admitted_owners: std::collections::HashMap::new(),
            operator,
            withheld: None,
            scoped_denials: std::collections::HashMap::new(),
        }
    }

    /// The admission covering the operation that a projected row's canonical
    /// message id names, on this caller's own source. The operation row is the
    /// attribution witness: the cloud request/reply carries no caller-supplied
    /// owner, and the canonical message id IS the operation id. `None` means
    /// the row is not the caller's own admitted operation.
    fn admission(&self, message_id: &str) -> Option<Admission> {
        self.scopes
            .iter()
            .find_map(|scope| scope.admitted.get(message_id).copied())
    }

    /// Whether the delivery binding of a derived row reaches this caller.
    /// THE rule for a routed cloud row: the operator, or a verified agent
    /// that is the delivery's sender or recipient. Every reader of such a row
    /// asks this, directly or through [`Self::bound`], so the two cannot
    /// drift into disagreeing about who may read a cloud result.
    fn cloud_row_readable(&self, sender_uid: Option<&str>, recipient_uid: Option<&str>) -> bool {
        if self.operator {
            return true;
        }
        let Some(viewer) = self.viewer.as_deref() else {
            return false;
        };
        sender_uid == Some(viewer) || recipient_uid == Some(viewer)
    }

    pub(super) fn bound(&self, row: &crate::store::cloud_agent::CloudDerivedRow) -> bool {
        self.cloud_row_readable(row.sender_uid.as_deref(), row.recipient_uid.as_deref())
    }

    /// What this snapshot admits for one message id. Default DENY: a row the
    /// snapshot did not name is withheld, never assumed ordinary — an id
    /// absent from the derived map may be a routed cloud result that resolved
    /// after admission, and rendering it would hand another source's reply to
    /// whoever asks.
    pub(super) fn row(&self, message_id: &str) -> Row {
        if self.cloud_alias {
            return match self.admission(message_id) {
                Some(Admission::Settled) => Row::Full,
                Some(Admission::Request) => Row::Request,
                None => Row::Never,
            };
        }
        if let Some(row) = self.derived.get(message_id) {
            // The backing operation's immutable owner must be the owner this
            // caller proved for THAT connection. A different human who
            // legitimately connects on the same tenant/alias proves authority
            // for its own source, never for the retained content of the one it
            // replaced — and a proof for one connection never covers another.
            let proved = row
                .cloud_agent_id
                .as_ref()
                .and_then(|id| self.admitted_owners.get(id));
            let same_owner = match (
                proved,
                row.owner_issuer.as_deref(),
                row.owner_subject.as_deref(),
            ) {
                (Some(viewer), Some(issuer), Some(subject)) => {
                    viewer.issuer == issuer && viewer.subject == subject
                }
                _ => false,
            };
            return if same_owner && self.bound(row) {
                Row::Full
            } else {
                Row::Never
            };
        }
        // An ordinary alias: only the mail this snapshot enumerated.
        if self.ordinary.contains(message_id) {
            Row::Full
        } else {
            Row::Never
        }
    }

    /// Whether this observation names anything the admission snapshot does
    /// not cover, so the read must re-resolve the whole page's admission
    /// before projecting it.
    ///
    /// Two things land here. On a cloud alias, a row of the caller's own
    /// source that settled after the snapshot was taken. On an ordinary
    /// alias, an id the snapshot enumerates neither as ordinary mail nor as a
    /// bound derived row — which is exactly what a routed cloud result
    /// resolving after admission (or mail arriving during a wait) looks like.
    /// Either way the caller has not been admitted for it, so a read that
    /// projects it under the old snapshot would widen its own view beyond
    /// what authority was proven for.
    ///
    /// It is deliberately NOT a revocation check: an id this snapshot already
    /// names stays "covered" here even when the grant, credential, owner or
    /// upstream read scope behind it was withdrawn afterwards. A reader that
    /// selects rows and answers later must re-resolve the admission after
    /// selection instead (`Shared::reprove_selected_cloud_rows` in the
    /// agents-events reader), because that narrowing is invisible to this
    /// predicate.
    pub(in crate::daemon) fn needs_readmission<'a>(
        &self,
        store: &crate::store::Store,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<bool> {
        // Empty snapshots never become allow-all. Known denials remain
        // denials for this invocation; only newly observed ids or a
        // request-only operation that has since settled require readmission.
        for id in ids {
            if !self.cloud_alias {
                if !self.ordinary.contains(id) && !self.derived.contains_key(id) {
                    return Ok(true);
                }
                continue;
            }
            if !self.known.contains(id) {
                return Ok(true);
            }
            for scope in &self.scopes {
                let Some(operation) = store.cloud_agent_operation(&scope.cloud_agent_id, id)?
                else {
                    continue;
                };
                if !scope.source.matches(&operation) {
                    continue;
                }
                let covered = match scope.admitted.get(id) {
                    Some(Admission::Settled) => true,
                    Some(Admission::Request) => !operation.settled(),
                    None => true,
                };
                if !covered {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(in crate::daemon) fn entries(
        &self,
        _store: &crate::store::Store,
        mut entries: Vec<crate::store::ThreadEntry>,
    ) -> Result<Vec<crate::store::ThreadEntry>> {
        entries.retain_mut(|entry| {
            let row = match entry.message_id.as_deref() {
                Some(id) => self.row(id),
                // A cloud thread carries no unattributable entry: an entry
                // with no canonical message cannot be shown to be the
                // caller's own. An ordinary alias keeps its own.
                None if !self.cloud_alias => Row::Full,
                None => Row::Never,
            };
            let keep = match row {
                Row::Full => true,
                Row::Request => entry.kind == crate::store::KIND_MESSAGE,
                Row::Never => false,
            };
            if keep {
                // Mark cloud content where it lives, so a reader that is not
                // the operator can drop it without having to see the request
                // and the reply on the same page. The board layer enforces the
                // member rule; it cannot see the daemon's admission.
                let origin = entry.message_id.as_deref().and_then(|id| {
                    if self.cloud_alias {
                        self.scopes
                            .iter()
                            .find(|scope| scope.admitted.contains_key(id))
                            .map(|scope| scope.cloud_agent_id.as_str())
                    } else {
                        self.derived
                            .get(id)
                            .and_then(|row| row.cloud_agent_id.as_deref())
                    }
                });
                if let Some(origin) = origin {
                    let mut payload = match entry.payload.take() {
                        Some(Value::Object(payload)) => payload,
                        _ => serde_json::Map::new(),
                    };
                    payload.insert("cloud_agent".to_string(), Value::String(origin.to_string()));
                    entry.payload = Some(Value::Object(payload));
                }
            }
            keep
        });
        Ok(entries)
    }

    pub(in crate::daemon) fn messages(
        &self,
        _store: &crate::store::Store,
        messages: Vec<crate::store::Message>,
    ) -> Result<Vec<crate::store::Message>> {
        let mut kept = Vec::with_capacity(messages.len());
        for mut message in messages {
            match self.row(&message.id) {
                Row::Full => kept.push(message),
                Row::Request => {
                    // The request is the caller's own text; the settled
                    // receipt on the same row is not.
                    message.result = None;
                    message.error = None;
                    kept.push(message);
                }
                Row::Never => {}
            }
        }
        Ok(kept)
    }

    pub(in crate::daemon) fn admits_event(&self, event: &crate::store::Event) -> bool {
        match event.payload.get("message").and_then(Value::as_str) {
            Some(id) => match self.row(id) {
                Row::Full => true,
                // An unsettled operation must not expose settlement data.
                Row::Request => event.payload.get("result").is_none(),
                Row::Never => false,
            },
            // Alias-level metadata carries no request or result text.
            None => true,
        }
    }
}
