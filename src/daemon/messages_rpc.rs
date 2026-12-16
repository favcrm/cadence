//! CAD-534: `cadence daemon` messages RPC handlers — moved verbatim from src/daemon.rs.

use super::*;

use crate::issue;

#[path = "messages_rpc/lifecycle.rs"]
mod lifecycle;
#[path = "messages_rpc/read_ask.rs"]
mod read_ask;

/// A server-derived send binding, never selected by message parameters.
pub(super) enum SendBinding<'a> {
    IssueLane {
        issue: &'a str,
        worktree: &'a str,
        authorized_until: f64,
    },
    TopicPost(&'a str),
    ChannelMention(crate::store::human_threads::ChannelPostRequestBinding<'a>),
    HostedReview,
}

struct SteerAuthCheck<'a> {
    alias: &'a str,
    target: Option<&'a store::Agent>,
    params: &'a Value,
    is_steering: bool,
    nudge: bool,
}

struct NudgeAdmitCheck<'a> {
    alias: &'a str,
    text: &'a str,
    target: Option<&'a store::Agent>,
    params: &'a Value,
    is_steering: bool,
}

struct NativeNudgeDelivery<'a> {
    target: Option<&'a store::Agent>,
    adapter: &'a Arc<dyn ProviderAdapter>,
    text: &'a str,
    message: &'a str,
    sender: &'a store::Sender,
    steer: &'a store::Steer<'a>,
}

/// CAD-565: the largest window one `message read` returns — Unicode
/// scalars, matching the pty paste ceiling so a single page can carry
/// anything a pane could.
pub(super) const MESSAGE_READ_LIMIT: usize = 4_000;

const MESSAGE_LIST_LIMIT_DEFAULT: usize = 20;
const MESSAGE_LIST_LIMIT_MAX: u64 = 50;
const KNOWN_MESSAGE_STATES: &[&str] = &[
    "queued",
    "submitting",
    "running",
    "completed",
    "failed",
    "interrupted",
    "cancelled",
    "unknown",
    "available",
    "refused",
];

fn known_message_state(state: &str) -> bool {
    KNOWN_MESSAGE_STATES.contains(&state)
}

/// Who may list `target`. Stricter than `message_read` for an unproven
/// caller: listing enumerates ids, so an unproven connection is refused
/// even when it could read a body it already named.
pub(super) fn admit_message_list(who: &caller_rule::Who, target: &str) -> Result<()> {
    match who {
        caller_rule::Who::Operator => Ok(()),
        caller_rule::Who::Agent(caller) if caller == target => Ok(()),
        caller_rule::Who::Agent(caller) => Err(Error::rejected(format!(
            "message_list refused: agent '{caller}' cannot list another \
             agent's mail (caller rule)"
        ))),
        caller_rule::Who::Unproven(why) => Err(Error::rejected(format!(
            "message_list refused: an unproven caller cannot list mail ({why})"
        ))),
    }
}

/// Whether a normal send actually supplied `value`: absent, null, false and
/// empty containers are the shapes the CLI fills for unset flags, so they
/// carry no instruction and are not treated as a field.
fn send_field_supplied(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(rows) => !rows.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    }
}

/// The only normal-send fields a cloud target accepts. A cloud agent is one
/// remote conversational turn: it has no live pane to steer, no local queue
/// to prioritize or supersede, no task/job lane and no dispatch to attach. A
/// supplied field outside this set is refused whole — never silently dropped,
/// and never reinterpreted as a new paid turn. The local path's own refusals
/// for these fields (`send --nudge`, forged `turn_id`, `expected_recipient_uid`,
/// `issue`/`worktree`, `--task`, `reply_to`) run inside `send_with_…`, which a
/// cloud alias never reaches, so this is that same envelope for the cloud
/// route — checked BEFORE any transport call.
fn admit_cloud_send(params: &Value) -> Result<()> {
    const CLOUD_SEND_FIELDS: &[&str] = &["alias", "text", "message"];
    let object = params
        .as_object()
        .ok_or_else(|| Error::rejected("cloud agent send parameters must be an object"))?;
    let Some((key, value)) = object.iter().find(|(key, value)| {
        send_field_supplied(value) && !CLOUD_SEND_FIELDS.contains(&key.as_str())
    }) else {
        return Ok(());
    };
    if key == "nudge" || (key == "source" && value.as_str() == Some(store::NUDGE_SOURCE)) {
        return Err(Error::rejected(
            "cloud agent send refused: --nudge is not steering for a cloud agent — it has no \
             live pane to steer, and this is not turned into a new paid turn; send a normal \
             message instead",
        ));
    }
    Err(Error::rejected(format!(
        "cloud agent send refused: '{key}' is not a cloud-agent send field — a cloud agent \
         has no live pane, local queue, lane or dispatch, so only text and message apply; \
         nothing was sent"
    )))
}

impl Shared {
    /// One retained library image: `{asset_id, revision, sha256}` proved
    /// against the catalog and the stored original digest. No bytes move.
    fn prove_media_refs(&self, value: &Value) -> Result<Value> {
        let rows = value
            .as_array()
            .filter(|rows| rows.len() == 1)
            .ok_or_else(|| Error::rejected("media_refs takes exactly one library image"))?;
        let row = rows[0]
            .as_object()
            .ok_or_else(|| Error::rejected("media_refs entry must be an object"))?;
        if row.len() != 3
            || !row.contains_key("asset_id")
            || !row.contains_key("revision")
            || !row.contains_key("sha256")
        {
            return Err(Error::rejected("media_refs entry fields are closed"));
        }
        let asset_id = row["asset_id"]
            .as_str()
            .filter(|id| crate::store::app_media::valid_id(id))
            .ok_or_else(|| Error::rejected("media_refs asset_id is not a catalog asset id"))?;
        let revision = row["revision"]
            .as_i64()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::rejected("media_refs revision must be a positive integer"))?;
        let sha256 = row["sha256"]
            .as_str()
            .filter(|s| {
                s.strip_prefix("sha256:").is_some_and(|hex| {
                    hex.len() == 64
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            })
            .ok_or_else(|| Error::rejected("media_refs sha256 is not a retained digest"))?;
        let original = self.store.app_media_pin(asset_id, revision, sha256)?;
        self.with_media_source_current(&original, || {
            if self.store.app_media_revision(asset_id)? != revision {
                return Err(Error::rejected("media reference changed before send"));
            }
            Ok(json!([{
                "asset_id": asset_id,
                "revision": revision,
                "sha256": sha256,
            }]))
        })
    }

    /// The pinned library image's delivered bytes, proved before a send is
    /// accepted. The delivery path re-proves the pin and the receiver; this
    /// preflight only prevents a receipt for an image the turn could not take.
    fn pinned_image_size(&self, pin: &Value) -> Result<u64> {
        let rows = pin
            .as_array()
            .filter(|rows| rows.len() == 1)
            .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
        let asset_id = rows[0]["asset_id"]
            .as_str()
            .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
        let revision = rows[0]["revision"]
            .as_i64()
            .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
        let sha = rows[0]["sha256"]
            .as_str()
            .ok_or_else(|| Error::rejected("pinned library image is malformed"))?;
        let image = self
            .store
            .app_media_pinned_display(asset_id, revision, sha)?
            .ok_or_else(|| {
                Error::rejected("pinned library image no longer matches the retained bytes")
            })?;
        crate::attachment_image::validate_raster(&image.bytes, image.media_type).map_err(|e| {
            Error::rejected(format!("pinned library image was refused before send: {e}"))
        })?;
        Ok(image.bytes.len() as u64)
    }

    /// `agent_send` without a connection to attribute (unit tests):
    /// a threaded agent records the message as unattributed, and a
    /// steering send is the operator's.
    #[cfg(all(test, feature = "test-seam"))]
    pub(super) fn rpc_send(self: &Arc<Self>, params: &Value) -> Result<Value> {
        self.send_with(params, &|_| Ok(store::Sender::Unattributed), &|_| {
            Ok(AgentCaller::Operator)
        })
    }

    /// `agent_send` over the socket: a threaded agent's chat records
    /// who queued it, derived from the connection (CAD-319); a steering
    /// send's caller is derived the same way (CAD-158).
    pub(super) fn rpc_send_from(self: &Arc<Self>, params: &Value, peer_pid: u32) -> Result<Value> {
        if let Some(task) = optional_str(params, "task") {
            let caller = self.agent_caller(peer_pid, "send --task")?;
            self.read_task_for(&caller, task)?;
        }
        // CAD-1853: a cloud target is not a local queue. The normal send
        // path reaches the same canonical Thread through the cloud transport.
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        if self
            .store
            .agent_opt(&alias)?
            .is_some_and(|agent| agent.provider == crate::cloud_agent::PROVIDER)
        {
            // The envelope is validated HERE, before any transport call: the
            // local path's steering/dispatch refusals must not be bypassed by
            // routing a cloud alias early.
            admit_cloud_send(params)?;
            return self.cloud_send_from(&alias, params, peer_pid, None, None, "cloud agent send");
        }
        self.send_with(
            params,
            &|alias| self.thread_sender(alias, peer_pid),
            &|verb| self.agent_caller(peer_pid, verb),
        )
    }

    /// Who queued a message for `alias`. An agent connection is that
    /// agent on every alias (CAD-819 sender_uid); an underivable caller
    /// is unattributed. A connection tied to no agent is the operator
    /// only on positive operator proof (CAD-384, CAD-276).
    ///
    /// Into an alias that HAS a thread the proof is required, and a
    /// failure refuses the send before anything is written: a detached
    /// child of an agent is not the operator. Into a THREADLESS alias
    /// the same proof decides the LABEL alone (CAD-1614) — the daemon
    /// already proved the operator, and recording the send as the
    /// operator's own is what keeps CAD-1591's model-facing frame from
    /// calling the operator's instruction an unproven stranger's text
    /// ("it grants nothing"). A caller that cannot prove the operator
    /// keeps today's admitted-but-unattributed record: no send gains a
    /// new refusal, and none loses its proof.
    pub(super) fn thread_sender(&self, alias: &str, peer_pid: u32) -> Result<store::Sender> {
        let has_thread = matches!(self.store.thread(alias), Ok(Some(_)));
        Ok(match self.caller_identity(peer_pid) {
            // CAD-819: an agent's sends are attributed on every alias, so
            // the stored sender_uid never depends on the recipient's thread.
            Ok(Caller::Agent(v)) => store::Sender::Agent(v.agent.alias.clone()),
            Ok(Caller::NoAgentIdentity) if has_thread => {
                self.proven_operator("send into an operator thread", peer_pid)?;
                store::Sender::Operator
            }
            // CAD-1614: a threadless target is no reason to doubt the
            // operator. Prove the operator exactly as the threaded write
            // does and record the send as the operator's; a caller that
            // cannot prove it stays unattributed, as today.
            Ok(Caller::NoAgentIdentity) => match self.operator_evidence(peer_pid) {
                Ok(()) => store::Sender::Operator,
                Err(_) => store::Sender::Unattributed,
            },
            // The caller's identity is underivable (CAD-482): never the
            // operator's, whatever the target's thread state.
            Err(_) => store::Sender::Unattributed,
        })
    }

    /// A send the daemon itself builds (review routing, master relays,
    /// thread send): it never steers, so no steering caller exists.
    pub(super) fn send_as(
        self: &Arc<Self>,
        params: &Value,
        sender_of: &dyn Fn(&str) -> Result<store::Sender>,
    ) -> Result<Value> {
        self.send_with(params, sender_of, &|verb| {
            Err(Error::rejected(format!(
                "{verb} refused: this send carries no caller to steer with"
            )))
        })
    }
    /// CAD-225: a daemon follow-up turn on an issue's lane — the
    /// checkup's fix turn and the delivery loop's revision hand-back.
    /// Server-only: never an RPC verb, never caller-addressable.
    ///
    /// `worker` is the message's target and must be the issue's
    /// canonical owner; `mid` is the caller's stable correlation id.
    /// The caller holds `unattended_lock` READ across this call so a
    /// grant replacement cannot interleave between the revalidation
    /// and the enqueue (same order as dispatch: grant-read first, then
    /// deeper locks — never the reverse).
    ///
    /// An unbound issue (no native unattended run) takes the ordinary
    /// `send_as` path unchanged. A bound issue must still authorize:
    /// `unattended_dispatch_authority` revalidates the live grant and its
    /// unique registered checkout — a revoked, expired, malformed or
    /// inconsistent grant is an `Err`, never a quiet fall-back to a
    /// plain send. The follow-up then carries the lane's `issue`/
    /// `worktree` tags re-derived from the lane's latest dispatch
    /// queue tag (`worker_issue_lane`), after proving that worktree
    /// still resolves inside the grant's registered repository root.
    /// `worker_issue_turn` correlates the tagged `source='review'` row
    /// (unattributed sender → `sender_uid` NULL) as the lane's latest
    /// owned turn — no second correlation path, no caller-supplied
    /// tags (the CAD-378 guard still refuses `issue`/`worktree` request
    /// fields; the typed `bound_lane` also carries the live grant deadline).
    /// Caller holds grant READ then delivery lock and supplies its current
    /// record. True means a bound follow-up; false preserves legacy sends.
    pub(super) fn send_issue_followup(
        self: &Arc<Self>,
        rec: &crate::delivery::Record,
        mid: &str,
        text: &str,
    ) -> Result<bool> {
        let issue = rec.issue.as_str();
        let worker = rec.worker.as_str();
        let authority = self.unattended_dispatch_authority(issue)?;
        let sender_of = &|_: &str| Ok(store::Sender::Unattributed);
        let steer_refused = &|verb: &str| {
            Err(Error::rejected(format!(
                "{verb} refused: this send carries no caller to steer with"
            )))
        };
        let Some(authority) = authority else {
            // Unbound legacy lane — the pre-grant behavior, unchanged.
            self.send_with(
                &json!({"alias": worker, "text": text, "message": mid, "source": "review"}),
                sender_of,
                steer_refused,
            )?;
            return Ok(false);
        };
        let root = authority.checkout;
        // Bound run: the canonical owner is the only worker a follow-up
        // may target — a reassigned lane ends the run's authority to
        // enqueue, it never re-aims it.
        let pm = self.pm()?;
        let (_project, dir) = issue::write::issue_dir(&pm, issue)?;
        let (front, _) = issue::write::load_front(&dir)?;
        if front.owner.as_deref() != Some(worker) {
            return Err(Error::rejected(format!(
                "{issue}'s unattended run targets its authorized worker — \
                 a follow-up to {worker} is refused"
            )));
        }
        // The lane tag comes from the lane's latest dispatch queue
        // tag — the native record of where this run currently executes.
        // A bound issue with no dispatch kickoff never got its turn, so
        // there is no lane to follow up on.
        let lane = self
            .store
            .worker_issue_lane(issue, worker)?
            .ok_or_else(|| {
                Error::rejected(format!(
                    "{issue}'s unattended run has no native dispatch turn on \
                     {worker} — a follow-up cannot derive its lane"
                ))
            })?;
        // The recorded lane must still resolve inside the grant's
        // registered repository checkout — the same proof
        // `dispatch_send` re-ran on the kickoff itself.
        let actual = issue::project::repo_identity(Path::new(&lane)).ok_or_else(|| {
            Error::rejected(format!(
                "{issue}'s recorded lane has no proven repository identity"
            ))
        })?;
        if actual.0.as_path() != Path::new(&root) {
            return Err(Error::rejected(format!(
                "{issue}'s recorded lane resolves outside its grant's \
                 authorized repository — the follow-up is refused"
            )));
        }
        let head = rec
            .head
            .as_deref()
            .filter(|head| !head.is_empty())
            .ok_or_else(|| Error::rejected("a bound follow-up needs its current recorded head"))?;
        if let Some(intent) = self.store.unattended_merge_intent(issue, head)? {
            let (repo, number) =
                crate::issue::task_report::parse_pr_url(rec.pr.as_deref().unwrap_or_default())?;
            if !intent["repo"]
                .as_str()
                .is_some_and(|bound| bound.eq_ignore_ascii_case(&repo))
                || intent["pr"].as_u64() != Some(number)
                || intent["worker"].as_str() != Some(worker)
            {
                return Err(Error::rejected("the recorded merge intent does not bind this follow-up; operator inspection is required"));
            }
            let base_ref = intent["base_ref"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| Error::rejected("the recorded merge intent has no target branch; operator inspection is required"))?;
            let view = crate::delivery::pr_view(&self.delivery_gh.to_string_lossy(), &repo, number)
                .map_err(|error| Error::rejected(format!("merge-request state is unreadable ({error}); operator must inspect/remove it before repair")))?;
            if view["headRefOid"].as_str() != Some(head)
                || view["state"] != "OPEN"
                || view["baseRefName"] != base_ref
            {
                return Err(Error::rejected(
                    "the PR no longer names this open head; operator must inspect it before repair",
                ));
            }
            // A removed request may have an advanced base, never a different destination.
            let base = view["baseRefOid"]
                .as_str()
                .filter(|oid| !oid.is_empty())
                .ok_or_else(|| {
                    Error::rejected("the current PR has no base commit; repair is refused")
                })?;
            let auto = view.get("autoMergeRequest").ok_or_else(|| {
                Error::rejected(
                    "merge-request evidence is missing; operator must inspect it before repair",
                )
            })?;
            if !auto.is_null() {
                return Err(Error::rejected("the PR still has an armed auto-merge request; operator must remove it before a new head is produced"));
            }
            let entry = super::delivery_requirements_rpc::unattended_queue_entry(
                self, &repo, number, head, base, base_ref,
            ).map_err(|error| Error::rejected(format!("queue-removal proof is unreadable ({error}); operator must inspect/remove it before repair")))?;
            if entry.is_some() {
                return Err(Error::rejected("the PR still has a native queue entry; operator must remove it before a new head is produced"));
            }
        } else if rec.state == crate::delivery::State::Enqueued
            || rec.unattended_pending
            || rec.disable_auto
            || rec.observed.as_ref().is_some_and(|view| view.auto_merge)
        {
            return Err(Error::rejected("the lane has merge-request state without a native intent; operator must inspect/remove it before repair"));
        }
        // Re-prove authority after network reads; carry that expiry into enqueue.
        // Same global writer lock as supported tracker edits; unrelated
        // report files remain outside this read-only snapshot's admission scope.
        let _tracker = pm.lock_for_paths(&[dir.join("issue.md")])?;
        let authorized_until = match self.unattended_dispatch_authority(issue)? {
            Some(reproved) if reproved.checkout == root => reproved.expires_at,
            _ => {
                return Err(Error::rejected(
                    "the bound repository authority changed before follow-up enqueue",
                ));
            }
        };
        const COMPLETION: &str = " End your returned result (or explicit message result text) with a final `SHA: <same full committed head as the done report>` line.";
        let mut body = String::with_capacity(text.len() + COMPLETION.len());
        body.push_str(text);
        body.push_str(COMPLETION);
        let mut params = json!({"alias": worker, "message": mid, "source": "review"});
        params["text"] = Value::String(body);
        self.send_with_human_expected(
            &params,
            sender_of,
            steer_refused,
            None,
            None,
            Some(SendBinding::IssueLane {
                issue,
                worktree: lane.as_str(),
                authorized_until,
            }),
        )?;
        Ok(true)
    }

    /// `send_as` with the caller a steering send (CAD-158) is authorized
    /// against, derived from the connection by `steer_caller`.
    pub(super) fn send_with(
        self: &Arc<Self>,
        params: &Value,
        sender_of: &dyn Fn(&str) -> Result<store::Sender>,
        steer_caller: &dyn Fn(&str) -> Result<AgentCaller>,
    ) -> Result<Value> {
        self.send_with_human_expected(params, sender_of, steer_caller, None, None, None)
    }

    /// CAD-1412: `send_with` with an optional expected recipient uid. The
    /// same guards run for every caller (confinement, PTY, control
    /// characters, delivery, steering); the uid is checked only by the
    /// enqueue transaction. `None` is the ordinary path, unchanged.
    pub(super) fn send_with_expected(
        self: &Arc<Self>,
        params: &Value,
        sender_of: &dyn Fn(&str) -> Result<store::Sender>,
        steer_caller: &dyn Fn(&str) -> Result<AgentCaller>,
        expected_uid: Option<&str>,
    ) -> Result<Value> {
        self.send_with_human_expected(params, sender_of, steer_caller, None, expected_uid, None)
    }

    /// The one send body (CAD-1374 + CAD-1412 + CAD-1591): the optional
    /// verified human (typed, daemon-derived) and the optional expected
    /// recipient uid are independent derivations — neither is a request
    /// field, and the recipient uid is never treated as the human
    /// performer. `thread_send` passes both; every other caller reaches
    /// this through a wrapper above with `None`/`None` for whichever it
    /// does not derive.
    /// The server-owned binding supplies either a bounded issue lane or the
    /// room/topic post whose request is committed atomically with this queue.
    /// Request fields cannot set either binding or the grant deadline.
    pub(super) fn send_with_human_expected(
        self: &Arc<Self>,
        params: &Value,
        sender_of: &dyn Fn(&str) -> Result<store::Sender>,
        steer_caller: &dyn Fn(&str) -> Result<AgentCaller>,
        human: Option<&Value>,
        expected_uid: Option<&str>,
        binding: Option<SendBinding<'_>>,
    ) -> Result<Value> {
        let hosted_review = matches!(&binding, Some(SendBinding::HostedReview));
        let (bound_lane, request_post, channel_binding) = match binding {
            Some(SendBinding::IssueLane {
                issue,
                worktree,
                authorized_until,
            }) => (Some((issue, worktree, authorized_until)), None, None),
            Some(SendBinding::TopicPost(post)) => (None, Some(post), None),
            Some(SendBinding::ChannelMention(cb)) => (None, None, Some(cb)),
            Some(SendBinding::HostedReview) | None => (None, None, None),
        };
        let alias = self.resolve_alias(required_str(params, "alias")?)?;
        let text = required_str(params, "text")?;
        let target = self.store.agent_opt(&alias)?;
        if let Some(target) = &target {
            crate::adapter::pi::refuse_confined_devin_agent(target)?;
            if self.is_gateway_review(target) {
                if !hosted_review {
                    return Err(Error::rejected(
                        "OMP reviewer accepts only its assigned kickoff",
                    ));
                }
                let message = required_str(params, "message")?;
                self.check_review_turn(&alias, message, text, false)?;
            } else if hosted_review {
                return Err(Error::rejected(
                    "hosted review kickoff has no reviewer target",
                ));
            }
        } else if hosted_review {
            return Err(Error::rejected(
                "hosted review kickoff has no reviewer target",
            ));
        }
        // CAD-158: `--priority urgent` / `--supersedes` steer the
        // recipient's queue — the operator or its own PM only
        // (`AgentMutation::Steer`), the caller derived from the
        // connection like every agent mutation, never from a field.
        let priority = optional_text(params, "priority")?
            .map(store::Priority::parse)
            .transpose()?
            .unwrap_or_default();
        let supersedes = Self::parse_send_supersedes(params)?;
        // CAD-250: `--nudge` — turnless steering for a live pty pane. The
        // flag is the only way in: a caller-supplied `source: "nudge"`
        // takes the same checks rather than bypassing them.
        let nudge = params
            .get("nudge")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || optional_str(params, "source") == Some(store::NUDGE_SOURCE);
        let mut steer = store::Steer {
            priority,
            supersedes: &supersedes,
            ..store::Steer::NONE
        };
        let steering_caller = self.authorize_send_steering(
            &SteerAuthCheck {
                alias: &alias,
                target: target.as_ref(),
                params,
                is_steering: steer.is_steering(),
                nudge,
            },
            steer_caller,
        )?;
        if let Some(caller) = &steering_caller {
            (steer.by, steer.by_kind) = caller.audit();
        }
        Self::reject_forbidden_send_fields(params)?;
        // A pty endpoint pastes literally and fails a body with control
        // characters at delivery; refuse it here so `send` never answers
        // `queued` for a message that cannot be delivered (CAD-218).
        let pty = target.as_ref().is_some_and(|a| a.endpoint_kind == "pty");
        let native_adapter = if nudge {
            self.admit_nudge_send(&NudgeAdmitCheck {
                alias: &alias,
                text,
                target: target.as_ref(),
                params,
                is_steering: steer.is_steering(),
            })?
        } else {
            None
        };
        if pty && crate::adapter::pty::has_control_chars(text) {
            return Err(Error::rejected(
                "PTY messages must be a single line without control characters \
                 — put a long body in a file and send its path",
            ));
        }
        let task = optional_str(params, "task");
        let composed = self.compose_send_task_body(&alias, text, task, pty)?;
        let text = composed.as_deref().unwrap_or(text);
        // An explicit reply_to always wins; absent one, a worker joined
        // to a group (params.upstream) reports results to its PM by
        // default. `enqueue` still validates the target.
        // A nudge owes no report: no upstream default either.
        let reply_to = optional_str(params, "reply_to")
            .map(str::to_string)
            .or_else(|| (!nudge).then(|| self.upstream_of(&alias)).flatten());
        let message = optional_str(params, "message")
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        // Caller-supplied provenance (`bootstrap` from join, etc.).
        // Identifier-charset only — internal sources like
        // `worker_result` contain characters this rejects, so the
        // internal routing contract cannot be forged through agent_send.
        let source = if nudge {
            store::NUDGE_SOURCE
        } else {
            optional_str(params, "source").unwrap_or("user")
        };
        proto::identifier(source, "Message source")?;
        // CAD-574: the operator's chat may cite the needs-me rows it
        // asks about — `{kind,id}` pairs the board renders against the
        // message. The field is `thread_send`'s alone (its own
        // allowlist): an agent or operator `send`/`ask` carrying it is
        // refused whole, never silently stripped.
        let refs = match params.get("refs") {
            None | Some(Value::Null) => None,
            Some(v) => Some(thread_refs(v)?),
        };
        let (app, home_conversation) = self.resolve_send_app_and_conversation(&alias, params)?;
        // CAD-1168: `thread_send`'s `attachments` — retained-file ids
        // resolved to their stored metadata rows (existence + size
        // re-checked server-side, scope bound to the verified app
        // binding above). The field is `thread_send`'s alone, like
        // `refs`/`app`: a `send`/`ask` carrying it is refused whole,
        // before any file is looked at, never silently stripped.
        let sender = sender_of(&alias)?;
        if refs.is_some() && sender != store::Sender::OperatorChat {
            return Err(Error::rejected(
                "refs is a thread_send field — only the operator's chat cites \
                 needs rows; `cadence send` and `agent_send` carry none",
            ));
        }
        let (attachments, attachment_visual_bytes) = self.resolve_send_attachments(
            &alias,
            params,
            &sender,
            app.as_ref(),
            home_conversation.as_deref(),
        )?;
        let media_refs = match params.get("media_refs") {
            None | Some(Value::Null) => None,
            Some(_) if sender != store::Sender::OperatorChat => {
                return Err(Error::rejected(
                    "media_refs is a thread_send field — only the operator's chat pins a library image",
                ));
            }
            Some(value) => Some(self.prove_media_refs(value)?),
        };
        if nudge && (attachments.is_some() || media_refs.is_some()) {
            return Err(Error::rejected(
                "--nudge is steering, not a new turn — it cannot carry attachments or a \
                 library image; send a normal queued message",
            ));
        }
        self.validate_send_visual_budget(
            &alias,
            &message,
            attachment_visual_bytes,
            media_refs.as_ref(),
        )?;
        Self::validate_send_operator_chat_fields(
            &alias,
            &sender,
            home_conversation.as_deref(),
            app.as_ref(),
        )?;
        if let Some(adapter) = native_adapter {
            return self.deliver_native_nudge(&NativeNudgeDelivery {
                target: target.as_ref(),
                adapter: &adapter,
                text,
                message: &message,
                sender: &sender,
                steer: &steer,
            });
        }
        // CAD-1586: a fresh send to a master whose stored launch
        // configuration provably refuses every launch is refused
        // `master_unlaunchable` here — after every request check,
        // before the durable enqueue — so no route can queue a turn no
        // launch can deliver. Busy, starting, stopping and
        // offline-but-launchable masters are unaffected.
        // A retry of an ID that already names a row is decided by the
        // store's exact-envelope comparison; the refusal is for new sends.
        if crate::master::is_master(&alias) && !self.store.message_exists(&message)? {
            self.master_send_preflight(&alias)?;
        }
        let (duplicate, state) = self.store.enqueue_steered_for_with_channel_binding(
            &alias,
            expected_uid,
            text,
            reply_to.as_deref(),
            &message,
            source,
            task,
            bound_lane.map(|(issue, _, _)| issue),
            bound_lane.map(|(_, worktree, _)| worktree),
            &sender,
            &steer,
            refs.as_ref(),
            app.as_ref(),
            attachments.as_ref(),
            home_conversation.as_deref(),
            human,
            media_refs.as_ref(),
            bound_lane.map(|(_, _, until)| until),
            None,
            request_post,
            channel_binding,
        )?;
        // Each superseded row's `reply_to` got a notice in the same
        // transaction — wake those recipients like `message cancel` does.
        for id in &supersedes {
            if let Some(old) = self.store.message(id)? {
                if let Some(result) = old.result.as_ref() {
                    self.notify_routed_target(&old, result);
                }
            }
        }
        self.notify_agent(&alias);
        self.wake();
        let mut receipt = json!({"message": message, "state": state, "duplicate": duplicate});
        // CAD-251: an undrained mailbox warns the sender — never refuses.
        if let Some(warning) = self.inbox_warning(&alias) {
            receipt["warning"] = json!(warning);
        }
        Ok(receipt)
    }

    fn parse_send_supersedes(params: &Value) -> Result<Vec<String>> {
        match params.get("supersedes") {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(ids)) => ids
                .iter()
                .map(|id| {
                    id.as_str().map(str::to_string).ok_or_else(|| {
                        Error::rejected("supersedes must be an array of message ids")
                    })
                })
                .collect(),
            Some(_) => Err(Error::rejected(
                "supersedes must be an array of message ids",
            )),
        }
    }

    fn authorize_send_steering(
        &self,
        check: &SteerAuthCheck<'_>,
        steer_caller: &dyn Fn(&str) -> Result<AgentCaller>,
    ) -> Result<Option<AgentCaller>> {
        // CAD-520 r3: a nudge steers a live pane mid-turn — the same
        // queue mutation as --priority/--supersedes — so it takes the
        // same caller rule, derived from the connection, never a field.
        if !check.is_steering && !check.nudge {
            return Ok(None);
        }
        let verb = if check.is_steering {
            "send --priority/--supersedes"
        } else {
            "send --nudge"
        };
        reject_identity_fields(check.params, verb)?;
        let target = check
            .target
            .ok_or_else(|| Error::rejected("Unknown managed agent"))?;
        let caller = steer_caller(verb)?;
        let pm = self.effective_pm(target)?;
        super::caller_rule::may_mutate_agent(
            &caller,
            check.alias,
            pm.as_deref(),
            AgentMutation::Steer,
            verb,
        )
        .map_err(Error::rejected)?;
        Ok(Some(caller))
    }

    fn reject_forbidden_send_fields(params: &Value) -> Result<()> {
        // CAD-467 wrote `issue`/`worktree` on the message row at send,
        // steer-gated — but the steer gate checks caller-versus-target,
        // never the values, so a PM could mark a send to its own worker
        // with a forged lane (CAD-378 R6). Now only daemon-derived paths
        // write the tags: `dispatch_send` sets them from the lane the
        // daemon itself resolves, `task_dispatch` from the job's rows,
        // `send_issue_followup` from the lane's latest dispatch tag
        // through the typed `bound_lane` argument. A caller field is
        // refused outright — silently dropping it would let a retry
        // pass as untagged and mis-suppress the reported-kickoff
        // duplicate check, and would hide the forgery attempt.
        if optional_str(params, "issue").is_some() || optional_str(params, "worktree").is_some() {
            let verb = "send --issue/--worktree";
            reject_identity_fields(params, verb)?;
            return Err(Error::rejected(format!(
                "{verb} refused: only a dispatch sets a message's lane tags — \
                 `cadence dispatch` records the issue and lane worktree from \
                 the daemon's own resolution; plain sends carry none"
            )));
        }
        // CAD-565: `turn_id` is the daemon's running-turn token — a
        // nudge binds to the turn that is running when the daemon
        // claims it, checked atomically; a caller field could only ever
        // be a forged reference, so it is refused whole rather than
        // silently ignored.
        if params.get("turn_id").is_some() {
            return Err(Error::rejected(
                "send refused: `turn_id` is not a request field — the daemon \
                 binds turns at delivery; forged turn references are refused",
            ));
        }
        // CAD-1591: `expected_recipient_uid` is a typed derivation —
        // `thread_send` parses, validates and strips it before reaching
        // this body, so a request still carrying it can only be a
        // caller-supplied field on another verb. It is refused whole
        // rather than silently ignored: an agent could otherwise name
        // the constraint and believe a fence ran that never did.
        if params.get("expected_recipient_uid").is_some() {
            return Err(Error::rejected(
                "send refused: `expected_recipient_uid` is not a request \
                 field — the recipient constraint is a daemon-typed \
                 derivation of `thread_send` alone",
            ));
        }
        Ok(())
    }

    fn admit_nudge_send(
        &self,
        check: &NudgeAdmitCheck<'_>,
    ) -> Result<Option<Arc<dyn ProviderAdapter>>> {
        for field in [
            "sender",
            "from",
            "sender_alias",
            "session_id",
            "thread_id",
            "generation",
            "expectedTurnId",
            "expected_turn_id",
            "endpoint",
        ] {
            if check.params.get(field).is_some() {
                return Err(Error::rejected(format!(
                    "send --nudge: '{field}' is not accepted; sender and runtime binding are daemon-derived"
                )));
            }
        }
        if check.is_steering {
            return Err(Error::rejected(
                "--nudge is pasted at once and never queued — it takes no \
                 --priority or --supersedes",
            ));
        }
        if optional_str(check.params, "task").is_some() {
            return Err(Error::rejected(
                "--nudge is steering, not task work — it takes no --task",
            ));
        }
        if check.text.chars().count() > NUDGE_MAX_CHARS {
            return Err(Error::rejected(format!(
                "a nudge is at most {NUDGE_MAX_CHARS} characters — send longer \
                 guidance as a normal message or a file path"
            )));
        }
        let mut native_adapter = None;
        if let Some(agent) = check.target.filter(|a| a.endpoint_kind != "pty") {
            let supported = registry::spec_opt(&agent.provider, &agent.endpoint_kind)
                .is_some_and(|spec| spec.supports_native_turn_steering());
            if !supported {
                return Err(Error::rejected(format!(
                    "--nudge requires a pty or a verified native exact-turn guard — '{}' is {}/{}; send a normal queued message instead",
                    check.alias, agent.provider, agent.endpoint_kind
                )));
            }
            let adapter = self.adapter_for(check.alias)?;
            if !adapter.native_turn_steering() {
                return Err(Error::rejected(
                    "this live runtime has no verified native exact-turn input guard",
                ));
            }
            if check.text.trim().is_empty() {
                return Err(Error::rejected("native guidance must not be blank"));
            }
            native_adapter = Some(adapter);
        }
        if optional_str(check.params, "reply_to").is_some() {
            return Err(Error::rejected(
                "--nudge owes no report, so it takes no reply_to",
            ));
        }
        // N1: a nudge is for an endpoint that exists now — never queued
        // for a stopped or fenced agent to receive later. The endpoint is
        // a pty pane or a verified native adapter.
        let live = self
            .lifecycle
            .lock()
            .unwrap()
            .agents
            .contains_key(check.alias)
            && check.target.is_some_and(|a| {
                (a.endpoint.is_some() || native_adapter.is_some())
                    && matches!(a.state.as_str(), "idle" | "busy")
            });
        if !live {
            return Err(Error::rejected(format!(
                "agent {} has no live endpoint (pty pane or verified native guard)",
                check.alias
            )));
        }
        Ok(native_adapter)
    }

    fn compose_send_task_body(
        &self,
        alias: &str,
        text: &str,
        task: Option<&str>,
        pty: bool,
    ) -> Result<Option<String>> {
        // `send --task` attaches the delivery to a task — ad-hoc
        // PM↔worker follow-up inside a job's delivery record. CAD-160:
        // an open task's message is composed to restate its objective
        // and outstanding criteria, fitted to the endpoint's ceiling.
        let Some(task) = task else {
            return Ok(None);
        };
        let ceiling = if pty {
            crate::adapter::pty::MAX_BODY
        } else {
            store::ENQUEUE_BYTES
        };
        Ok(Some(
            self.store
                .compose_task_message(task, alias, text, ceiling)?,
        ))
    }

    fn resolve_send_app_and_conversation(
        &self,
        alias: &str,
        params: &Value,
    ) -> Result<(Option<Value>, Option<String>)> {
        // CAD-802: `thread_send`'s App binding arrives already
        // server-verified (threads_rpc proved it against the store);
        // re-prove here so `agent_send`/`send` can never carry one.
        let app = match params.get("app") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let normalized = thread_app(v, &self.store)?;
                // An installation-only binding is proven by the catalog.
                if normalized.get("context_id").is_none() {
                    self.known_install(normalized["install_id"].as_str().unwrap_or_default())?;
                }
                Some(normalized)
            }
        };
        // CAD-1098: `conversation` only selects among the conversations
        // of the verified App binding's installation. It is checked
        // here (exists, unarchived, same installation, subject still
        // verifies) and again inside the enqueue transaction; it never
        // decides scope, subject or installation.
        let conversation = match params.get("conversation") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => {
                proto::identifier(id, "conversation ID")?;
                Some(id.as_str())
            }
            Some(_) => return Err(Error::rejected("conversation must be a string id")),
        };
        match (app, conversation) {
            (Some(mut app), Some(id)) => {
                self.verify_conversation_selector(alias, &app, id)?;
                app["conversation"] = json!(id);
                Ok((Some(app), None))
            }
            (None, Some(id)) => {
                if !crate::master::is_master(alias) {
                    return Err(Error::rejected(
                        "only the Master can select a Home conversation",
                    ));
                }
                self.prove_home_conversation(Some(id))?;
                Ok((None, Some(id.to_string())))
            }
            (app, None) => Ok((app, None)),
        }
    }

    fn resolve_send_attachments(
        &self,
        alias: &str,
        params: &Value,
        sender: &store::Sender,
        app: Option<&Value>,
        home_conversation: Option<&str>,
    ) -> Result<(Option<Value>, u64)> {
        match params.get("attachments") {
            None | Some(Value::Null) => Ok((None, 0u64)),
            Some(_) if *sender != store::Sender::OperatorChat => Err(Error::rejected(
                "attachments is a thread_send field — only the operator's chat \
                 attaches retained files; `cadence send` and `agent_send` carry none",
            )),
            Some(_) if !crate::master::is_master(alias) => Err(Error::rejected(
                "attachments go only to the master (home or app conversation turns) — \
                 other agents cannot read retained chat files",
            )),
            Some(v) => {
                let account_id = params
                    .get("session")
                    .map(|proof| self.chat_upload_session_account(proof))
                    .transpose()?
                    .flatten();
                let home_thread = if app.is_none() {
                    Some(match home_conversation {
                        Some(selected) => selected.to_string(),
                        None => self.prove_home_conversation(None)?,
                    })
                } else {
                    None
                };
                let (value, visual_bytes) = thread_attachments(
                    self,
                    v,
                    app,
                    account_id.as_deref(),
                    params.get("session").is_some(),
                    home_thread.as_deref().unwrap_or_default(),
                )?;
                Ok((Some(value), visual_bytes))
            }
        }
    }

    fn validate_send_visual_budget(
        &self,
        alias: &str,
        message: &str,
        attachment_visual_bytes: u64,
        media_refs: Option<&Value>,
    ) -> Result<()> {
        // Visual delivery is proved before a fresh send receives a receipt:
        // bounded conversion (an SVG is screened, then rendered), the selected
        // live runtime/model's image support, and the combined turn-image
        // bound. Delivery re-proves scope, digest and the model for queued
        // changes.
        let pinned_bytes = match media_refs {
            Some(pin) => self.pinned_image_size(pin)?,
            None => 0,
        };
        let visual_total = attachment_visual_bytes
            .checked_add(pinned_bytes)
            .ok_or_else(|| Error::rejected("native image sizes overflow"))?;
        if visual_total > crate::attachment_image::TURN_IMAGE_TOTAL_MAX as u64 {
            return Err(Error::rejected(format!(
                "the turn carries {visual_total} bytes of native images — over the \
                 {}-byte cap; remove or downscale an attachment",
                crate::attachment_image::TURN_IMAGE_TOTAL_MAX
            )));
        }
        if visual_total > 0 && !self.store.message_exists(message)? {
            // No live adapter means the selected model's image support cannot
            // be proved now. Refuse the fresh send rather than accept a queued
            // turn that provably fails later; a retry of an already-enqueued
            // message is not a new receipt.
            let adapter = self.adapter_for(alias)?;
            adapter.preflight_turn_images()?;
        }
        Ok(())
    }

    fn validate_send_operator_chat_fields(
        alias: &str,
        sender: &store::Sender,
        home_conversation: Option<&str>,
        app: Option<&Value>,
    ) -> Result<()> {
        // CAD-1098: app conversations are the master's. Another agent has
        // no per-conversation session, so an app binding to it is refused.
        if home_conversation.is_some() && *sender != store::Sender::OperatorChat {
            return Err(Error::rejected(
                "Home conversation is a thread_send-only selector",
            ));
        }
        if app.is_some() && !crate::master::is_master(alias) {
            return Err(Error::rejected(
                "an app binding is only for the master's chat — other agents \
                 have no per-app conversations",
            ));
        }
        if app.is_some() && *sender != store::Sender::OperatorChat {
            return Err(Error::rejected(
                "app is a thread_send field — only the operator's chat carries \
                 a verified App binding; `cadence send` and `agent_send` carry none",
            ));
        }
        Ok(())
    }

    fn deliver_native_nudge(&self, req: &NativeNudgeDelivery<'_>) -> Result<Value> {
        let target = req
            .target
            .ok_or_else(|| Error::rejected("Unknown managed agent"))?;
        // Direct submission through the concurrent-control seam: the actor
        // is still waiting for its original kickoff's provider result.
        // The store atomically binds/claims this turnless row, so it cannot
        // be replayed by the normal actor queue or a concurrent duplicate.
        let (duplicate, _, bound) =
            self.store
                .begin_native_nudge(target, req.text, req.message, req.sender, req.steer)?;
        if !duplicate {
            if let Some(turn) = bound.as_deref() {
                let (disposition, reason) =
                    match req.adapter.steer_turn(turn, req.text, req.message) {
                        Ok(crate::adapter::SteerOutcome::Queued) => ("queued", None),
                        Ok(crate::adapter::SteerOutcome::NotRunning) => ("skipped_inactive", None),
                        Err(
                            Error::Rejected(reason)
                            | Error::Provider(reason)
                            | Error::PreWrite(reason),
                        ) => ("rejected", Some(reason)),
                        // Without a definitive refusal, acceptance may have
                        // happened. Preserve uncertainty, never requeue.
                        Err(error) => ("unknown", Some(error.to_string())),
                    };
                self.store
                    .finish_native_nudge(req.message, disposition, reason.as_deref())?;
            }
        }
        let stored = self
            .store
            .message(req.message)?
            .ok_or_else(|| Error::internal("Native steering row vanished"))?;
        self.wake();
        Ok(json!({
            "message": req.message,
            "state": stored.state,
            "duplicate": duplicate,
            "turn_id": stored.turn_id,
            "delivery": "native_turn_steering",
            "disposition": stored.result,
        }))
    }
}

#[cfg(test)]
mod message_list_admit {
    use super::admit_message_list;
    use crate::daemon::caller_rule::Who;

    #[test]
    fn only_the_operator_or_the_recipient_may_list() {
        assert!(admit_message_list(&Who::Operator, "worker").is_ok());
        assert!(admit_message_list(&Who::Agent("worker".into()), "worker").is_ok());
        let other = admit_message_list(&Who::Agent("peer".into()), "worker").unwrap_err();
        assert!(other.to_string().contains("cannot list another"), "{other}");
        let unproven = admit_message_list(&Who::Unproven("no pane".into()), "worker").unwrap_err();
        assert!(unproven.to_string().contains("unproven"), "{unproven}");
    }
}
