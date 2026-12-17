use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use uuid::Uuid;

use super::super::{
    registry, Identity, InterruptOutcome, ProviderAdapter, SteerOutcome, TurnImage, TurnMessage,
    TurnResult,
};
use super::identity::OpenIdentityCtx;
use super::pi_confine::{launch_workdir, refuse_confined_devin_agent};
use super::pi_guard::write_pi_guard;
use super::pi_launch::{
    agenticos_read_extension, launch_command, pi_worker_config_dir, write_pi_turn_guard,
};
use super::pi_review_gateway;
use super::{
    selected_model_admits_image, settle_pi_turn, PiAdapter, ReviewGatewayTurnGuard, TurnAcc,
    DEFAULT_TURN_IDLE, INTERRUPT_GRACE, TASK_INPUT_PREFIX,
};
use crate::error::{Error, Result};
use crate::store::Agent;

impl ProviderAdapter for PiAdapter {
    fn set_session_profile(&self, profile: crate::master::Profile) {
        *self.profile.lock().unwrap() = profile;
    }

    fn session_profile(&self) -> crate::master::Profile {
        *self.profile.lock().unwrap()
    }

    fn note_activity(&self) {
        *self.shared.last_activity.lock().unwrap() = Instant::now();
    }

    fn activity_at(&self) -> Option<Instant> {
        Some(*self.shared.last_activity.lock().unwrap())
    }

    /// Every open is a fresh `pi --mode rpc --no-session` process:
    /// `get_state` yields its session id, which becomes the Cadence
    /// thread id — a new thread each (re)open, so the daemon rebuilds
    /// context from the continuity pack instead of resuming Pi state.
    /// `params.model` rides `--model` (Pi resolves `provider/id` and
    /// pattern syntax at startup); `params.effort` goes through
    /// `set_thinking_level` and is verified against `get_state`, since
    /// Pi silently falls back on an unsupported level.
    fn open(&self, agent: &Agent) -> Result<Identity> {
        refuse_confined_devin_agent(agent)?;
        // CAD-1085: when the reviewed root profile is active there is exactly
        // one native launch path — the owner's measured OCI console. A missing
        // coordinator/owner refuses; a host same-UID process is never a
        // fallback. The older split seam (`agent_uid`) keeps its own refusal
        // only for deployments without the reviewed profile.
        let protected_profile = crate::protected_runtime::protected_profile_active();
        #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
        if self.agent_uid.is_some() || protected_profile {
            super::super::pi_guest::protected_prereqs_satisfied()?;
            return Err(Error::rejected(
                "protected managed-Pi launch requires Linux x86_64",
            ));
        }
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let protected = if protected_profile {
            None
        } else if let Some(uid) = self.agent_uid {
            let generation = Uuid::new_v4().simple().to_string();
            Some(super::super::pi_guest::GuestCtx::establish(
                agent,
                &self.env,
                uid,
                &generation,
            )?)
        } else {
            None
        }; // No caller flag/marker/command can construct this context.
        let master = crate::master::is_master(&agent.alias);
        let params = agent.params.clone().unwrap_or(Value::Null);
        let want = self.validate_pi_model(agent, &params, master)?;
        // CAD-1085: open the owned console before the transport exists so the
        // adapter's generation tag is the measured runtime's, and so a failed
        // bootstrap refuses before any prompt state is touched.
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let mut protected_console = if protected_profile {
            let provider = crate::daemon::protected_runtime::console_provider()?;
            Some(provider.open_console(
                crate::daemon::protected_runtime::ConsoleSubject {
                    alias: &agent.alias,
                    agent_uid: &agent.uid,
                    created: agent.created,
                },
                &self.log_path,
            )?)
        } else {
            None
        };
        self.shared.master.store(master, Ordering::SeqCst);
        if master && self.agent_uid.is_none() && !protected_profile {
            let agenticos_reads = agenticos_read_extension(&self.env)?.is_some();
            write_pi_guard(
                &self.state_dir,
                agenticos_reads,
                *self.profile.lock().unwrap(),
            )?;
        }
        self.shared.guard_ready.store(false, Ordering::SeqCst);
        let guard_path = if self.agent_uid.is_none() && !protected_profile {
            Some(write_pi_turn_guard(&self.state_dir, &agent.alias)?.canonicalize()?)
        } else {
            None
        }; // Immutable protected guard/graph policy is not elected here.
        let (command, confinement) = if self.agent_uid.is_none() && !protected_profile {
            launch_command(&self.env, &self.state_dir, agent)?
        } else {
            (vec!["cadence-protected-fd-exec-only".into()], None)
        };
        if let Some(policy) = &confinement {
            let role = if master { "master" } else { "worker" };
            self.log_confinement(role, policy)?;
        }
        #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
        let generation = if let Some(console) = protected_console.as_ref() {
            console.generation_tag.clone()
        } else {
            protected
                .as_ref()
                .map(|ctx| ctx.segments().generation_hex())
                .unwrap_or_else(|| Uuid::new_v4().simple().to_string()[..12].to_string())
        };
        #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
        let generation = Uuid::new_v4().simple().to_string()[..12].to_string();
        *self.shared.generation.lock().unwrap() = generation.clone();
        self.shared.dead.store(false, Ordering::SeqCst);
        let (mut env, role_env) =
            self.build_launch_env(agent, master, &want, confinement.is_some())?;
        let idle_secs = params
            .get("turn_idle_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TURN_IDLE.as_secs());
        *self.shared.idle_window.lock().unwrap() = Duration::from_secs(idle_secs.max(1));
        *self.shared.max_turn.lock().unwrap() = params
            .get("turn_max_secs")
            .and_then(Value::as_u64)
            .map(|s| Duration::from_secs(s.max(1)));
        *self.shared.last_activity.lock().unwrap() = Instant::now();
        let transport = self.transport_for(&command, master, &generation);
        // The write-back channel is armed BEFORE launch — Pi can emit
        // a blocking extension_ui_request from its first line, and a
        // dispatch that found no transport would leave it unanswered.
        *self.shared.transport.lock().unwrap() = Some(Arc::clone(&transport));
        // Own the candidate before launch. Every initialization error,
        // including launch/effort setup, must revoke its prompt capability.
        // Keep all fallible post-launch work inside one cleanup boundary.
        *self.transport.write().unwrap() = Arc::clone(&transport);
        let workdir = launch_workdir(agent).to_string_lossy().into_owned();
        let initialized = (|| {
            if let (Some(role), Some(node)) = (
                params.get("omp_review_role").and_then(Value::as_str),
                self.env.var("CADENCE_OMP_REVIEW_NODE"),
            ) {
                if self.agent_uid.is_some() || protected_profile {
                    return Err(Error::rejected(
                        "local OMP review gateway requires a local worker",
                    ));
                }
                let gateway = pi_review_gateway::ReviewGateway::start(
                    &self.env,
                    Path::new(&node),
                    role,
                    &want,
                    params
                        .get("effort")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    &pi_worker_config_dir(&self.state_dir, &agent.alias)?,
                    &mut env,
                )?;
                *self.shared.review_gateway.lock().unwrap() = Some(gateway);
            }
            #[cfg(all(unix, target_os = "linux", target_arch = "x86_64"))]
            let pid = if let Some(console) = protected_console.take() {
                *self.protected_caller.lock().unwrap() = Some(Arc::new(console.caller));
                *self.protected_agent_uid.lock().unwrap() = Some(agent.uid.clone());
                transport.adopt_console(console.console)?
            } else {
                match protected {
                    Some(ctx) => {
                        let routing =
                            crate::protected_pi_profile::Routing::for_agent(master, &want)
                                .map_err(Error::rejected)?;
                        transport.launch_protected(ctx, &routing, &self.log_path)?
                    }
                    None => transport.launch(&workdir, &self.log_path, &env, &role_env)?,
                }
            };
            #[cfg(not(all(unix, target_os = "linux", target_arch = "x86_64")))]
            let pid = transport.launch(&workdir, &self.log_path, &env, &role_env)?;
            self.apply_initial_effort(&params)?;
            self.inspect_runtime_commands(guard_path.as_deref());
            self.verify_opened_identity(OpenIdentityCtx {
                agent,
                master,
                want: &want,
                pid,
                generation,
            })
        })();
        if initialized.is_err() {
            self.close();
        }
        initialized
    }

    fn bind_turn_images(&self, images: &[TurnImage]) -> Result<()> {
        if images.is_empty() {
            self.shared.turn_images.lock().unwrap().clear();
            return Ok(());
        }
        let mut encoded = Vec::with_capacity(images.len());
        for image in images {
            if image.bytes.len() > crate::attachment_image::IMAGE_MAX_BYTES
                || !crate::attachment_image::raster_mime(image.media_type)
            {
                return Err(Error::pre_write(
                    "retained image is outside the native prompt bound, so it was not sent",
                ));
            }
            encoded.push(json!({
                "type": "image",
                "mimeType": image.media_type,
                "data": base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    &image.bytes,
                ),
            }));
        }
        *self.shared.turn_images.lock().unwrap() = encoded;
        Ok(())
    }

    fn preflight_turn_images(&self) -> Result<()> {
        let state = self.checked("get_state", json!({})).map_err(|e| {
            Error::rejected(format!(
                "the selected model's image input support cannot be verified before send: {e}"
            ))
        })?;
        selected_model_admits_image(&state).map_err(|e| Error::rejected(e.to_string()))
    }

    /// One durable message → one `prompt` command → provider settlement.
    /// The response gates acceptance; a correlated OMP result may fail later.
    fn run_turn(
        &self,
        prompt: &str,
        client_message_id: &str,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        self.run_turn_slotted(
            prompt,
            None,
            TurnMessage::unclaimed(client_message_id),
            on_started,
        )
    }

    /// CAD-1009: the token is minted here, before the prompt is sent, so
    /// the scoped-turn line shows exactly the token `on_started` hands
    /// the daemon.
    fn run_turn_slotted(
        &self,
        prompt: &str,
        slot: Option<&str>,
        message: TurnMessage<'_>,
        on_started: &dyn Fn(&str),
    ) -> Result<TurnResult> {
        let _review_gateway = ReviewGatewayTurnGuard(&self.shared.review_gateway);
        if !self.shared.turn_images.lock().unwrap().is_empty() {
            let state = match self.checked("get_state", json!({})) {
                Ok(state) => state,
                Err(error) => {
                    self.shared.turn_images.lock().unwrap().clear();
                    return Err(error);
                }
            };
            if let Err(error) = selected_model_admits_image(&state) {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        }
        let generation = self.shared.generation.lock().unwrap().clone();
        let turn_id = registry::PI_MANAGED_TURN_TOKENS.mint(&generation);
        // CAD-1085 r7: bind the durable server-owned model task BEFORE any
        // prompt frame. No authority comes from prompt text or task args; the
        // guard is held for the turn and fences on drop/settle/interrupt.
        let _native_task = self.bind_native_task(&message, &turn_id)?;
        let prompt = &super::super::with_turn_token(prompt, slot, &turn_id);
        *self.shared.interrupt_at.lock().unwrap() = None;
        // A settled-but-unconsumed turn is stale — it belongs to a
        // message the daemon already fenced.
        {
            let mut queue = self.shared.outcomes.lock().unwrap();
            while let Some(stale) = queue.pop_front() {
                self.shared
                    .emit("cadence/stale_result", &json!({"stop": stale.stop}));
            }
        }
        *self.shared.turn.lock().unwrap() = TurnAcc::default();
        let guarded = self.native_turn_steering();
        if guarded {
            let binding =
                match self.guard_command("bind", &turn_id, &format!("bind-{turn_id}"), None) {
                    Ok(binding) => binding,
                    Err(error) => {
                        self.shared.turn_images.lock().unwrap().clear();
                        return Err(error);
                    }
                };
            if binding.get("outcome").and_then(Value::as_str) != Some("bound") {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(Error::rejected("Pi runtime refused the new turn binding"));
            }
        }
        let submitted = if guarded {
            // RPC does not expose expandPromptTemplates:false. Do not let a
            // plain task body invoke our private slash-control commands.
            format!("{TASK_INPUT_PREFIX}{prompt}")
        } else {
            prompt.to_string()
        };
        let master = self.shared.master.load(Ordering::SeqCst);
        let mut held = self.shared.turn_images.lock().unwrap();
        let payload = if held.is_empty() {
            json!({"message": submitted})
        } else if master {
            // A pre-tool history refusal retries this same prompt. Keep the
            // blocks for that one retry; the worker path cannot retry.
            json!({"message": submitted, "images": held.clone()})
        } else {
            let images = std::mem::take(&mut *held);
            json!({"message": submitted, "images": images})
        };
        drop(held);
        let resp = match self.request("prompt", payload) {
            Ok(resp) => resp,
            Err(error) => {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        };
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            self.shared.turn_images.lock().unwrap().clear();
            if guarded {
                // Definite prompt refusal can leave an unused pending binding.
                // Clear only that exact unused binding, never an active run.
                let _ =
                    self.guard_command("abandon", &turn_id, &format!("abandon-{turn_id}"), None);
            }
            return Err(self.command_error("prompt", &resp));
        }
        *self.shared.active_turn.lock().unwrap() = Some(turn_id.clone());
        on_started(&turn_id);
        let start = Instant::now();
        *self.shared.last_activity.lock().unwrap() = start;
        let idle_window = *self.shared.idle_window.lock().unwrap();
        let max_turn = *self.shared.max_turn.lock().unwrap();
        let waited = (|| -> Result<TurnAcc> {
            let mut queue = self.shared.outcomes.lock().unwrap();
            loop {
                if let Some(acc) = queue.pop_front() {
                    return Ok(acc);
                }
                if self.shared.dead.load(Ordering::SeqCst) {
                    return Err(Error::unknown(
                        "Pi process exited before the turn settled; outcome is unknown",
                    ));
                }
                let now = Instant::now();
                let last = *self.shared.last_activity.lock().unwrap();
                let idle_left = (last + idle_window).saturating_duration_since(now);
                if idle_left.is_zero() {
                    return Err(Error::unknown(format!(
                        "No provider event for {}s; outcome is unknown",
                        idle_window.as_secs()
                    )));
                }
                let max_left = max_turn.map(|cap| (start + cap).saturating_duration_since(now));
                if matches!(max_left, Some(d) if d.is_zero()) {
                    return Err(Error::unknown(format!(
                        "Turn exceeded turn_max_secs ({}s); provider outcome needs review",
                        max_turn.unwrap_or_default().as_secs()
                    )));
                }
                let interrupt_deadline = self
                    .shared
                    .interrupt_at
                    .lock()
                    .unwrap()
                    .map(|at| at + INTERRUPT_GRACE);
                if let Some(at) = interrupt_deadline {
                    if now >= at {
                        return Err(Error::unknown(
                            "No agent_settled after abort; provider outcome is unknown",
                        ));
                    }
                }
                let mut remaining = idle_left;
                if let Some(d) = max_left {
                    remaining = remaining.min(d);
                }
                if let Some(at) = interrupt_deadline {
                    remaining = remaining.min(at.saturating_duration_since(now));
                }
                let (guard, _) = self
                    .shared
                    .outcome_cv
                    .wait_timeout(queue, remaining.min(Duration::from_millis(250)))
                    .unwrap();
                queue = guard;
            }
        })();
        *self.shared.active_turn.lock().unwrap() = None;
        self.persist_pending_session_file();
        let mut acc = match waited {
            Ok(acc) => acc,
            Err(error) => {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(error);
            }
        };
        if guarded {
            // The actor cannot dispatch its next kickoff until this returns.
            // Settlement has closed runtime admission. Clear any accepted but
            // unconsumed native input left by cancellation before a successor.
            // An uncertain cleanup fences the kickoff rather than risking replay.
            if let Err(error) = self.checked("clear_queue", json!({})) {
                self.shared.turn_images.lock().unwrap().clear();
                return Err(Error::unknown(format!(
                    "Pi native input cleanup was not confirmed: {error}"
                )));
            }
        }
        let interrupted_here = self.shared.interrupt_at.lock().unwrap().take().is_some();
        let master = self.shared.master.load(Ordering::SeqCst);
        let settled = settle_pi_turn(&mut acc, master, interrupted_here);
        if settled.limited {
            // Durable failure record. Tool bodies stay on the thread
            // entries already recorded; this event only classifies the
            // refusal and states that the turn was not replayed.
            self.shared.emit(
                "cadence/serialized_body_limited",
                &json!({"turn": turn_id, "replayed": false}),
            );
        }
        *self.shared.rejected_turn.lock().unwrap() = settled.reset_session.then(|| turn_id.clone());
        if !settled.reset_session {
            self.shared.turn_images.lock().unwrap().clear();
        }
        Ok(TurnResult {
            turn_id,
            status: settled.status.to_string(),
            text: acc.text.unwrap_or_default(),
            stop_reason: acc.stop,
            error: settled.error,
        })
    }

    /// Slice 1 brokers no provider-initiated requests — extension UI
    /// dialogs are auto-cancelled and recorded.
    fn respond(&self, _request_id: &Value, _result: Value) -> Result<()> {
        Err(Error::rejected(
            "managed pi endpoints broker no requests in slice 1 — extension UI \
             dialogs are auto-cancelled and recorded as pi_ui_request events",
        ))
    }

    /// Pi's own `abort` — the turn ends with `stopReason:"aborted"`
    /// then `agent_settled`; the waiter bounds the hang to
    /// `INTERRUPT_GRACE`. The write never blocks; only when stdin is
    /// gone, full or busy does it fall back to SIGINT on the provider's
    /// own process group.
    fn interrupt(&self) {
        *self.shared.interrupt_at.lock().unwrap() = Some(Instant::now());
        let transport = self.transport.read().unwrap().clone();
        if transport.try_send(json!({"type": "abort"})).is_err() {
            transport.interrupt();
        }
    }

    /// Interrupt `turn_id` only while it is the turn in flight.
    fn interrupt_turn(
        &self,
        turn_id: &str,
        _settle: &dyn Fn() -> Result<bool>,
    ) -> Result<InterruptOutcome> {
        // Held across the send: `run_turn` clears the active turn under
        // this lock, so an interrupt can never land on the next turn.
        let active = self.shared.active_turn.lock().unwrap();
        if active.as_deref() != Some(turn_id) {
            return Ok(InterruptOutcome::NotRunning);
        }
        self.interrupt();
        Ok(InterruptOutcome::Delivered)
    }

    fn native_turn_steering(&self) -> bool {
        self.shared.guard_ready.load(Ordering::SeqCst) && !self.shared.dead.load(Ordering::SeqCst)
    }

    fn steer_turn(
        &self,
        turn_id: &str,
        text: &str,
        client_message_id: &str,
    ) -> Result<SteerOutcome> {
        if !self.native_turn_steering() {
            return Err(Error::rejected(
                "Pi runtime has no verified turn-input guard",
            ));
        }
        let active = self.shared.active_turn.lock().unwrap();
        if active.as_deref() != Some(turn_id) {
            return Ok(SteerOutcome::NotRunning);
        }
        let proof = self.guard_command("steer", turn_id, client_message_id, Some(text))?;
        match proof.get("outcome").and_then(Value::as_str) {
            Some("queued") => Ok(SteerOutcome::Queued),
            Some("skipped_inactive") => Ok(SteerOutcome::NotRunning),
            Some("rejected") => Err(Error::rejected("Pi runtime refused turn-bound guidance")),
            _ => Err(Error::unknown(
                "Unrecognized Pi runtime turn-input disposition",
            )),
        }
    }

    /// CAD-551: the operator's provider-session verbs. `stop` rides the
    /// daemon's `interrupt` path rather than this one.
    fn session_commands(&self) -> &'static [&'static str] {
        &[
            "state", "stats", "models", "model", "levels", "effort", "compact", "new", "stop",
        ]
    }

    fn session_command(&self, command: &str, arg: Option<&str>) -> Result<Value> {
        match command {
            "state" => self.checked("get_state", json!({})),
            "stats" => self.checked("get_session_stats", json!({})),
            "models" => self.checked("get_available_models", json!({})),
            "levels" => self.checked("get_available_thinking_levels", json!({})),
            // Bare `/model` lists — the same answer `models` gives.
            "model" => match arg {
                Some(a) => self.session_set_model(a),
                None => self.checked("get_available_models", json!({})),
            },
            // Bare `/effort`: the levels plus the live one.
            "effort" => match arg {
                Some(a) => self.session_set_effort(a),
                None => {
                    let levels = self.checked("get_available_thinking_levels", json!({}))?;
                    let state = self.checked("get_state", json!({}))?;
                    Ok(json!({
                        "levels": levels.get("levels").cloned().unwrap_or(Value::Null),
                        "current": state.get("thinkingLevel").cloned().unwrap_or(Value::Null),
                    }))
                }
            },
            "compact" => self.checked("compact", json!({})),
            "new" => {
                let out = self.checked("new_session", json!({}))?;
                // The session id changed — answer the fresh state so the
                // caller's header lands on it.
                let state = self.checked("get_state", json!({}))?;
                Ok(json!({"new_session": out, "state": state}))
            }
            other => Err(Error::rejected(format!(
                "the '{other}' command is not supported by pi"
            ))),
        }
    }

    /// CAD-1076: a master session whose history the provider refuses
    /// stays refused on every later call, so the turn it refused before
    /// any work is answered with a fresh provider session (once).
    fn reset_rejected_session(&self, result: &TurnResult) -> Result<bool> {
        let mut rejected = self.shared.rejected_turn.lock().unwrap();
        if rejected.as_deref() != Some(result.turn_id.as_str()) {
            return Ok(false);
        }
        *rejected = None;
        drop(rejected);
        // A reset that did not happen is no reset: the turn keeps the
        // provider's own error, and the daemon does not retry.
        if let Err(e) = self.checked("new_session", json!({})) {
            self.shared.turn_images.lock().unwrap().clear();
            self.shared.emit(
                "cadence/pi_session_reset_failed",
                &json!({"turn": result.turn_id, "error": e.to_string()}),
            );
            return Ok(false);
        }
        Ok(true)
    }

    fn disconnected(&self) -> bool {
        self.transport.read().unwrap().disconnected()
    }

    /// EOF on stdin is a clean shutdown to `pi --mode rpc`; the
    /// transport's TERM→KILL sequence covers a stubborn child. The
    /// owner-initiated teardown marks the endpoint dead itself — the
    /// reader's trailing EOF is then a tagged stale disconnect that can
    /// never kill a later `open` (I4).
    fn close(&self) {
        self.shared.review_gateway.lock().unwrap().take();
        let transport = self.transport.read().unwrap().clone();
        transport.close_stdin();
        // A console attachment has no local child; its reader thread observes
        // EOF once the owner closes the console.
        transport.wait_exit(Duration::from_secs(3));
        transport.close();
        self.persist_pending_session_file();
        self.shared.on_disconnect();
        // CAD-1085: detach first, then stop exactly this agent's owned runtime.
        let attached = self.protected_caller.lock().unwrap().take();
        let uid = self.protected_agent_uid.lock().unwrap().take();
        if attached.is_some() {
            if let (Some(uid), Ok(provider)) =
                (uid, crate::daemon::protected_runtime::console_provider())
            {
                provider.stop_agent(&uid, "agent closed");
            }
        }
    }
}
