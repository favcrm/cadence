//! CAD-535: `cadence agent` — moved verbatim from src/main.rs.

use super::cloud_agent;
use super::join;
use super::local_agent;
use super::*;

/// `agent show` lists this many terminal messages by default (CAD-879);
/// unfinished ones are always listed.
pub(crate) const DEFAULT_SHOW_MESSAGES: u64 = 20;

/// The `agent_show` request for `agent show` (CAD-879): bounded unless
/// `--all`. A `--since` alone is its own bound; otherwise the recent
/// window. The daemon treats absent `limit`/`since` as the full history.
fn show_params(alias: &str, limit: Option<u64>, since: Option<String>, all: bool) -> Value {
    let mut params = json!({"alias": alias});
    if !all {
        if limit.is_some() || since.is_none() {
            params["limit"] = json!(limit.unwrap_or(DEFAULT_SHOW_MESSAGES));
        }
        if let Some(since) = since {
            params["since"] = json!(since);
        }
    }
    params
}

#[cfg(test)]
mod bridge_tests {
    use super::*;

    #[test]
    fn hosted_bridge_verbs_map_to_the_existing_actions() {
        assert!(matches!(
            AgentAction::Connect {
                cloud: false,
                local: false,
                alias: Some("w".into()),
                workspace: None,
                repo: None,
                name: None,
                fyi_only: false,
                allow_spawn: false,
                spawn_repos: vec![],
                harnesses: vec![],
                max_concurrent: None,
            }
            .bridge(),
            Some(local_agent::LocalAgentAction::Connect { .. })
        ));
        assert!(matches!(
            AgentAction::Watch.bridge(),
            Some(local_agent::LocalAgentAction::Watch)
        ));
        assert!(matches!(
            AgentAction::Assignments.bridge(),
            Some(local_agent::LocalAgentAction::Status)
        ));
        assert!(matches!(
            AgentAction::Disconnect.bridge(),
            Some(local_agent::LocalAgentAction::Disconnect)
        ));
        // The hosted bridge keeps the release opt-in and its default; deleting
        // this assertion lost that mapping check once already.
        for release_lane in [false, true] {
            assert!(matches!(
                AgentAction::Reassign {
                    assignment: "a1".into(),
                    to: None,
                    cancel: true,
                    release_lane,
                }
                .bridge(),
                Some(local_agent::LocalAgentAction::Reassign {
                    release_lane: expected,
                    ..
                }) if expected == release_lane
            ));
        }
        assert!(AgentAction::List {
            all: false,
            state: vec![],
            provider: vec![],
            kind: vec![],
            project: vec![],
            sort: None,
            limit: None,
            fields: vec![],
            placement: None,
            json: false,
        }
        .bridge()
        .is_none());
    }
}

#[cfg(test)]
mod show_params_tests {
    use super::*;

    #[test]
    fn cad879_show_is_bounded_unless_all() {
        assert_eq!(
            show_params("w", None, None, false),
            json!({"alias": "w", "limit": 20})
        );
        assert_eq!(
            show_params("w", Some(5), None, false),
            json!({"alias": "w", "limit": 5})
        );
        assert_eq!(
            show_params("w", None, Some("m1".into()), false),
            json!({"alias": "w", "since": "m1"})
        );
        assert_eq!(
            show_params("w", Some(3), Some("m1".into()), false),
            json!({"alias": "w", "limit": 3, "since": "m1"})
        );
        assert_eq!(show_params("w", None, None, true), json!({"alias": "w"}));
    }
}

/// `--until` condition for `agent wait` (CAD-886).
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum WaitUntil {
    Reported,
    Idle,
    Attention,
    Any,
}

impl WaitUntil {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reported => "reported",
            Self::Idle => "idle",
            Self::Attention => "attention",
            Self::Any => "any",
        }
    }
}

// Arguments of `agent join`. Boxed inside `AgentAction` so the command
// enum stays the size of its other variants; this is the same payload as
// the root `join` command, parsed once per process.
#[derive(clap::Args)]
pub(super) struct AgentJoin {
    /// Group handle — the PM agent's alias or native session id.
    pub(super) group: String,
    /// Worker provider: devin, codex, claude, pi, cursor or fake.
    pub(super) provider: String,
    /// Resume an existing native session as the worker (devin slug,
    /// a Claude session id with --tui, or a Cursor chat id).
    #[arg(short = 'r', long)]
    pub(super) resume: Option<String>,
    /// Run the worker's interactive terminal in an owned tmux pane
    /// — the provider's pty endpoint (claude: `cadence agent join <pm>
    /// claude --tui`; devin is always a TUI and needs no flag).
    #[arg(long)]
    pub(super) tui: bool,
    /// Do not attach this terminal once the endpoint is up.
    #[arg(long)]
    pub(super) detach: bool,
    /// Working directory for the worker [default: the group agent's cwd].
    #[arg(long)]
    pub(super) cwd: Option<PathBuf>,
    /// Routing alias [default: <provider>-<random>].
    #[arg(long)]
    pub(super) alias: Option<String>,
    /// pm, worker, or reviewer. `reviewer` is who a delivery review
    /// may be routed to; it does not grant PM authority.
    #[arg(long, default_value = "worker")]
    pub(super) role: String,
    /// Worker filesystem sandbox, recorded on registration. Codex
    /// sends it on `thread/start`; for a codex worker the default
    /// is workspace-write — `read-only` only when asked. Other
    /// providers store the value without consuming it and keep the
    /// read-only default.
    #[arg(long, value_parser = ["read-only", "workspace-write"])]
    pub(super) sandbox: Option<String>,
    /// File with role instructions, embedded in the worker's briefing
    /// under a role-instructions section (codex also receives them
    /// natively as developer instructions). Refused with
    /// `--no-bootstrap` on every provider but codex — the briefing is
    /// their only delivery channel there.
    #[arg(long)]
    pub(super) instructions_file: Option<PathBuf>,
    /// Saved Agents settings profile. Its instructions and defaults are
    /// resolved by the daemon and snapshotted for this new session.
    #[arg(long, conflicts_with_all = ["instructions_file", "no_bootstrap"])]
    pub(super) profile: Option<String>,
    /// Run the worker in an isolated checkout of the PM's repo:
    /// `git worktree add <repo>/.cadence/wt/<name> -b cadence/<name>`.
    #[arg(long)]
    pub(super) worktree: Option<String>,
    /// Skip the briefing file, AGENTS.md block and bootstrap
    /// message entirely.
    #[arg(long)]
    pub(super) no_bootstrap: bool,
    /// Opt the worker into verified auto-ready (pty providers only):
    /// the daemon probes the pane and self-claims when visibly idle.
    #[arg(long)]
    pub(super) auto_ready: bool,
    /// Write the cadence marker block into the worker's repo
    /// AGENTS.md once the endpoint opens (persisted, re-applied on
    /// resume). Off by default — joins leave the repo untouched.
    #[arg(long)]
    pub(super) agents_md: bool,
    /// Model flag for providers `claude`, `cursor`, `codex` and `pi`
    /// (e.g. sonnet, haiku, gpt-5.6-luna, anthropic/claude-sonnet-4).
    #[arg(long)]
    pub(super) model: Option<String>,
    /// Use the provider's native model instead of a daemon default.
    /// This does not pass a model argument to the provider.
    #[arg(long, conflicts_with = "model")]
    pub(super) provider_default_model: bool,
    /// Team role used only to look up a model default. Does not
    /// change runtime pm/worker authorization. `ops` is stored as
    /// `devops`.
    #[arg(long)]
    pub(super) team_role: Option<String>,
    /// Reasoning effort for providers `claude`, `codex` and `pi`
    /// (`--effort`; pi's `set_thinking_level` vocabulary also takes
    /// `off` and `minimal`). Each provider's vocabulary is validated
    /// against the launch params at registration; for pi the
    /// adapter also verifies what stuck through `get_state`.
    #[arg(long, value_parser = ["off", "minimal", "low", "medium", "high", "xhigh", "max"])]
    pub(super) effort: Option<String>,
    /// Codex approval policy, stored in params and replayed on
    /// resume [default: never]. Refused for other providers.
    #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(
        registry::CODEX_APPROVAL_POLICIES.iter().copied()))]
    pub(super) approval_policy: Option<String>,
    /// Permission mode, replayed on resume. Claude takes its own
    /// modes [default: manual]; devin takes auto, accept-edits,
    /// smart or dangerous; cursor takes auto-review or force.
    /// Refused with `--cloud`.
    #[arg(long)]
    pub(super) permission_mode: Option<String>,
    /// Extra auto-allowed tool patterns for provider `claude`;
    /// repeatable. `Bash(cadence *)` is always included.
    #[arg(long)]
    pub(super) allow: Vec<String>,
    /// Permission-mode shortcut: bypassPermissions for claude,
    /// dangerous for devin, force for cursor.
    #[arg(long, conflicts_with = "permission_mode")]
    pub(super) bypass: bool,
    /// Seconds without any provider event before a claude, codex or
    /// pi turn is declared unknown [default: 900]. Managed endpoint only.
    #[arg(long, conflicts_with = "tui", value_parser = clap::value_parser!(u64).range(1..))]
    pub(super) turn_idle_secs: Option<u64>,
    /// Optional absolute turn cap in seconds for provider `claude`,
    /// `codex` or `pi`. Managed endpoint only.
    #[arg(long, conflicts_with = "tui", value_parser = clap::value_parser!(u64).range(1..))]
    pub(super) turn_max_secs: Option<u64>,
    /// Broker a claude worker's tool-permission prompts through
    /// `agent requests` / `agent respond` instead of auto-denying
    /// them. Managed endpoint only; refused with `--bypass` and
    /// `--tui`.
    #[arg(long, conflicts_with_all = ["bypass", "tui"])]
    pub(super) broker_approvals: bool,
    /// Seconds a brokered prompt waits on an operator decision
    /// before the tool call is denied [default: 900].
    #[arg(long, requires = "broker_approvals", value_parser = clap::value_parser!(u64).range(1..))]
    pub(super) permission_timeout_secs: Option<u64>,
    /// Open a Devin Cloud session instead of a local pty. Provider
    /// must be `devin`.
    #[arg(long)]
    pub(super) cloud: bool,
    /// Semicolon-separated cloud create params. Requires `--cloud`.
    #[arg(long, value_name = "PARAMS", requires = "cloud")]
    pub(super) cloud_params: Option<String>,
    /// Landlock-confine the worker (provider `pi`, CAD-556): the
    /// child sees only its worktree, the repo's shared git dir and
    /// dep caches, the toolchain, its own state dir and the PM
    /// tracker — `agent show` prints the emitted policy. Refused
    /// on a host without Landlock; unset defers to the pm.yaml
    /// `[host] confine_pi_workers` default.
    #[arg(long)]
    pub(super) confine: bool,
    /// Explicitly unconfined — overrides a `[host]
    /// confine_pi_workers` default for this one worker.
    #[arg(long, conflicts_with = "confine")]
    pub(super) no_confine: bool,
}

#[derive(Subcommand)]
pub(crate) enum AgentAction {
    /// Register an agent and start its actor.
    Register {
        alias: String,
        /// Provider driver: codex (managed) or fake (test double).
        #[arg(long)]
        provider: String,
        /// Endpoint kind: managed (stdio), managed-ws (official-TUI
        /// attachable WebSocket app-server), pty (official TUI in an
        /// owned tmux session), cloud (Devin Cloud v3 API) or fake
        /// (test double).
        #[arg(long, default_value = registry::DEFAULT_ENDPOINT_KIND)]
        endpoint: String,
        /// pm, worker, or reviewer. `reviewer` is who a delivery review
        /// may be routed to; it does not grant PM authority.
        #[arg(long, default_value = "worker")]
        role: String,
        /// read-only or workspace-write.
        #[arg(long, default_value = "read-only")]
        sandbox: String,
        /// File with reusable provider instructions.
        #[arg(long)]
        instructions_file: Option<PathBuf>,
        /// Endpoint option as key=value (pty: session=<native-id> to
        /// resume an existing Devin session). Repeatable.
        #[arg(long = "param")]
        params: Vec<String>,
        /// Team role used only to look up a model default. Does not
        /// change runtime pm/worker authorization. `ops` is stored as
        /// `devops`.
        #[arg(long)]
        team_role: Option<String>,
        /// Use the provider's native model instead of a daemon default.
        /// Refused together with `--param model=…` and on endpoints
        /// that cannot accept a model.
        #[arg(long)]
        provider_default_model: bool,
        /// Working directory for the provider session [default: current
        /// directory]. Meaningless for `--provider inbox` — a mailbox
        /// has no working directory.
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// List registered agents. Inside a cadence pane (`CADENCE_ALIAS`
    /// resolves to a registered agent) the output is scoped to the
    /// caller's group — the group root plus agents whose
    /// `params.upstream` names it — and the root row is marked
    /// `"group_root": true`. Filters narrow that scope, never widen
    /// it. Value flags repeat and comma-join and match ANY of their
    /// values; different flags AND.
    #[command(after_long_help = cadence_agent::filter::GRAMMAR)]
    #[command(visible_alias = "ls")]
    List {
        /// Show every agent even inside a cadence pane.
        #[arg(long)]
        all: bool,
        /// Agent state (starting idle busy waiting_input attention
        /// stopping stopped offline); repeatable — daemon-side.
        #[arg(long, value_delimiter = ',')]
        state: Vec<String>,
        /// Provider (codex claude devin cursor fake inbox …);
        /// repeatable — daemon-side.
        #[arg(long, value_delimiter = ',')]
        provider: Vec<String>,
        /// Endpoint kind (managed managed-ws pty cloud fake inbox);
        /// repeatable — daemon-side.
        #[arg(long, value_delimiter = ',')]
        kind: Vec<String>,
        /// Tracker project the agent's `cwd` resolves to; repeatable —
        /// an agent whose cwd maps to no project never matches. Needs
        /// a PM dir.
        #[arg(long, value_delimiter = ',')]
        project: Vec<String>,
        /// Sort by alias state provider kind role project cwd model;
        /// `-KEY` descending.
        #[arg(long, allow_hyphen_values = true)]
        sort: Option<String>,
        /// Keep only the first N rows.
        #[arg(long)]
        limit: Option<usize>,
        /// Keep only these keys in each row (comma-joined).
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        /// Only agents whose process runs there: local (this host),
        /// cloud (provider-hosted) or queue (a mailbox). Derived from
        /// `(provider, endpoint_kind)`, never chosen by the caller.
        #[arg(long, value_enum)]
        placement: Option<PlacementArg>,
        /// Output is JSON already — accepted for grammar parity.
        #[arg(long)]
        json: bool,
    },
    /// Show one agent, its recent messages and event cursor. Lists the
    /// last 20 messages plus every unfinished one unless bounded
    /// otherwise.
    Show {
        alias: String,
        /// Terminal messages to list (newest N; unfinished ones are
        /// always listed).
        #[arg(long, conflicts_with = "all")]
        limit: Option<u64>,
        /// Only messages after this message id or unix timestamp.
        /// Without `--limit` this drops the default 20-message window.
        #[arg(long, conflicts_with = "all")]
        since: Option<String>,
        /// Every message since the agent registered.
        #[arg(long)]
        all: bool,
    },
    /// List pending provider requests (approvals, input).
    Requests { alias: String },
    /// Block until the agent reports, idles or needs attention. The
    /// wait happens on the daemon side (no CLI polling): one RPC that
    /// returns one JSON line
    /// `{alias, state, reason, message?, turn?, waited_secs}`. Exit 0
    /// when the condition is met, 75 on timeout, an error kind
    /// otherwise. `attention` covers a fence/`unknown`, a pending
    /// approval menu, a provider rate-limit stall, and the agent
    /// stopping. `reported` fires when a turn files a result
    /// (`completed|failed`); a turn that ends without one
    /// (`interrupted|unknown|cancelled`) ends the wait as `settled` so
    /// it never hangs on a terminal state. Default `any` fires on
    /// attention first, then reported, settled, idle.
    Wait {
        alias: String,
        /// Condition to wait for [default: any].
        #[arg(long, value_enum, default_value_t = WaitUntil::Any)]
        until: WaitUntil,
        /// Max wait: seconds or an s/m/h/d-suffixed duration
        /// (default 10m). The daemon clamps to 1h; 0 checks once
        /// without blocking.
        #[arg(long, default_value = "10m")]
        timeout: String,
        /// Only wait for this message's terminal state (narrows
        /// reported|any; refused with idle|attention).
        #[arg(long)]
        message: Option<String>,
    },
    /// Answer a pending provider request.
    Respond {
        alias: String,
        /// Request handle from `agent requests`.
        #[arg(long)]
        request: String,
        /// accept or decline for approval requests.
        #[arg(long)]
        decision: Option<String>,
        /// JSON answers file for input requests.
        #[arg(long)]
        answers_file: Option<PathBuf>,
        /// Operator note carried on a brokered decline — handed to the
        /// provider as the denial message.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Reconcile every `unknown` message fencing the agent, then resume
    /// it (`--no-resume` leaves it stopped). Same reconcile rules and
    /// events as `message reconcile`; history is never discarded.
    Unfence {
        alias: String,
        /// Terminal state recorded for each reconciled message
        /// [default: interrupted].
        #[arg(long, value_enum, default_value_t = ReconcileStatus::Interrupted)]
        status: ReconcileStatus,
        /// Single-line note recorded with each reconcile event.
        #[arg(long)]
        note: Option<String>,
        /// Reconcile without restarting the agent.
        #[arg(long)]
        no_resume: bool,
    },
    /// Replace the agent's standing instructions (operator only). The
    /// reply's `applies` says when the agent sees them; the agent is not
    /// restarted.
    Instructions {
        alias: String,
        /// File with the new instructions.
        #[arg(long)]
        file: PathBuf,
    },
    /// List the catalogue roles (id, title, job) a hire can use. Read-only.
    Roles,
    /// List this workspace's agent profiles. Read-only: a profile is a
    /// description a runtime registers against, never a credential.
    Profiles,
    /// Read, create, edit or archive one agent profile (CAD-2101). The board
    /// decides who may; a managed agent is refused here and proposes the
    /// change instead.
    Profile {
        #[command(subcommand)]
        action: super::agent_profile::ProfileAction,
    },
    /// Enroll a hosted CLI login as an agent profile (CAD-2758 / AOS-739).
    Enroll {
        #[command(subcommand)]
        action: super::agent_enroll::EnrollAction,
    },
    /// Print one agent profile's context: the profile and the job a runtime
    /// registered against it (`cadence join <group> <provider> --profile <id>`) is
    /// briefed with. A hosted org adds the wiki pages under
    /// `agents/<id>/{profile,knowledge,memory}` the caller's own access allows.
    /// Read-only; it authenticates nobody.
    Context {
        /// The profile id the board prints (the alias locally, `ap_…` hosted).
        id: String,
    },
    /// Propose hiring a catalogue role (the master, on its live turn): the
    /// operator reviews a card and hires from it. Registers nothing.
    ProposeHire {
        /// A catalogue role id (`GET /api/agent-roles`), e.g. `accountant`.
        #[arg(long)]
        role: String,
        /// The name to suggest; omitted, the board picks `<role>-<n>`.
        #[arg(long)]
        name: Option<String>,
        /// A job tailored to the ask; omitted, the role's own job is used.
        #[arg(long)]
        job_file: Option<PathBuf>,
    },
    /// Stop the agent's actor (queued messages are retained).
    Stop { alias: String },
    /// Resume a stopped agent on its saved native thread. Like a
    /// provider launch: waits for the endpoint to open (bounded), then
    /// attaches this terminal by default — `--detach` opts out, and a
    /// non-TTY or nested-tmux context prints the attach command instead.
    Resume {
        alias: String,
        /// Do not attach once the endpoint is up.
        #[arg(long)]
        detach: bool,
    },
    /// Show or run the official attach command for an attachable
    /// endpoint (managed-ws: `codex resume --remote`; pty: tmux attach).
    Attach {
        alias: String,
        /// Execute the attach in this terminal instead of printing it.
        #[arg(long)]
        run: bool,
    },
    /// Claim a gated endpoint is ready for one submission (pty only).
    /// Runs the same screen probe verified auto-ready uses and refuses
    /// a visibly busy pane — `--force` claims anyway and is recorded.
    /// Consumed by a single send, expires quickly.
    /// Claims stack — N claims release N queued messages.
    Ready {
        alias: String,
        /// Claim even when the pane probes busy.
        #[arg(long)]
        force: bool,
    },
    /// Print the current terminal contents of a pty endpoint.
    Capture { alias: String },
    /// Reduce a pty pane to gate facts: `{idle, reason, input_nonempty,
    /// prompt_visible, busy_marker, approval_menu}` — the same probe the
    /// verified auto-ready mode runs before self-claiming.
    Probe { alias: String },
    /// Send one menu-choice keystroke to a pty pane currently probing
    /// `approval_menu` — refuses anything else, like `agent ready`
    /// refuses a busy pane. `<choice>` is the option's printed index;
    /// records `approval_answered` with the answerer and the menu line.
    Answer {
        alias: String,
        /// The option's printed index on the open menu.
        choice: String,
        /// Operator note recorded with the answer event.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Submit a pty message that was pasted but never submitted — the
    /// draft still sits in the input line while the message stays
    /// `running` — with exactly one Enter, never a re-paste, so the
    /// message keeps its turn token and report path (CAD-152).
    ///
    /// Refuses and sends nothing unless every check holds at action
    /// time: the message is the agent's pending pasted turn (running,
    /// unacknowledged, token from the live endpoint generation), the
    /// pane shows a non-empty input with no busy marker and no approval
    /// menu, and the visible draft is the message body (normalised for
    /// wrapping). Each refusal names its check. A second recovery of the
    /// same message refuses. Only the operator or the agent's PM may
    /// run it (caller rule, CAD-149). Records `submit_recovered` or
    /// `submit_recover_refused` — never the message body. Exits 1 when
    /// the Enter went out but the draft did not visibly leave the input
    /// (unconfirmed: inspect, never retried).
    RecoverSubmit {
        alias: String,
        /// The stuck message's id.
        #[arg(long)]
        message: String,
        /// The endpoint generation you inspected (from `agent show`);
        /// refuses if the endpoint has been relaunched since.
        #[arg(long)]
        generation: Option<String>,
    },
    /// Merge `key=value` pairs into an agent's endpoint params — e.g.
    /// `agent set <alias> auto_ready=verified` opts a live agent into
    /// daemon-verified readiness.
    ///
    /// `agent set <alias> gc_keep=true` sets the explicit agent-gc keep:
    /// every gc path skips it, including a stopped row past the age
    /// window. `gc_keep=false` (or a bare `gc_keep`) clears it.
    ///
    /// `agent set <alias> auto_stop=off` opts an agent out of the
    /// daemon's idle auto-stop (default ON: an agent with nothing queued,
    /// running, awaiting a report or unknown for 60 minutes is stopped,
    /// resumably); `auto_stop_idle_secs=<n>` sets this agent's own bound
    /// (0 = off). A bare `auto_stop` / `auto_stop_idle_secs` removes the
    /// override.
    ///
    /// `--next-launch` stores launch params (`model`, `effort`) for the
    /// agent's next open instead — the live process is untouched; `agent
    /// stop` + `agent resume` picks them up.
    ///
    /// Caller rule (CAD-149), derived from the calling process, never
    /// from a name: the operator and the agent's own PM may set any
    /// allowed key; an agent may set only its own `--next-launch`
    /// model/effort; a peer is refused. Each change is recorded as
    /// `params_updated` with the caller and old/new values. Residual
    /// (CAD-280): a process detached from every pane (`setsid -f env
    /// -i …`) passes the operator check, so `by: "operator"` is not
    /// proof the operator acted.
    Set {
        alias: String,
        /// key=value pairs; a bare `key` (no `=`) removes it.
        pairs: Vec<String>,
        /// Store `model`/`effort` for the next launch rather than live.
        #[arg(long)]
        next_launch: bool,
    },
    /// Remove a dead agent's registry row — and with it the message and
    /// event history no job references (job kickoffs, verdict messages
    /// and job-scoped events stay). Refuses while an endpoint is live
    /// (`agent stop` first), the actor still owns the alias, or the
    /// alias has open messages or non-terminal assigned tasks. Only the
    /// operator or the agent's own PM may remove it (CAD-304); every
    /// removal records `agent_removed` with the caller.
    Remove {
        alias: String,
        /// Remove despite open messages/tasks: queued messages are
        /// cancelled and running ones interrupted through the normal
        /// finish path (their `reply_to` is notified); recorded as an
        /// `agent_remove_forced` event on the daemon stream. Never
        /// deletes or decides an `unknown` message: refused while one
        /// exists — reconcile it first (`message reconcile`, or `agent
        /// unfence --no-resume` for a fencing one). Non-terminal tasks
        /// assigned to the alias are unassigned (state and history
        /// kept; the job's PM is told to `job dispatch <task> --to
        /// <worker>`), so a later agent under the alias inherits none.
        #[arg(long)]
        force: bool,
    },
    /// Write (or refresh) an agent's briefing file + AGENTS.md block and
    /// enqueue it as a durable message — the retrofit for agents
    /// launched before briefings existed. Refuses an unknown alias;
    /// pty targets still need the usual ready claim.
    Bootstrap { alias: String },
    /// Sweep dead agent records: endpoint NULL and state `attention` or
    /// `stopped`. Prints what it removed. No memory or disk remedy.
    /// Each candidate passes the `agent remove` caller rule: the operator
    /// sweeps all, a PM only its own members (the rest are listed as
    /// `not_permitted`).
    ///
    /// Records only: it deletes registry rows with their message and
    /// event history. It frees no disk and is no memory remedy — the one
    /// process it touches is a fenced pty agent's surviving pane, killed
    /// so no orphan outlives its row. A removed agent can no longer be
    /// resumed.
    ///
    /// Both this command and the daemon timer use the same eligibility
    /// rule: enabled agents, agents with `gc_keep`, and agents with a
    /// queued, running or unknown message are kept. The timer
    /// additionally skips a pty agent whose pane is still up. The timer
    /// runs ONLY when pm.yaml sets `[host] agent_gc_older_than_secs`
    /// (off by default; 7-day floor; at most hourly) and records
    /// `agent_gc_removed` per row on the daemon event stream. The timer
    /// kills nothing: it frees no memory and no disk. `cadence daemon
    /// status` shows the setting.
    Gc {
        /// Only remove agents last updated more than this long ago
        /// (e.g. 30m, 12h, 7d; bare number = seconds). Below the 7-day
        /// floor requires --force, like the timer's floor.
        #[arg(long)]
        older_than: Option<String>,
        /// Sweep rows younger than the 7-day floor (explicit override).
        #[arg(long)]
        force: bool,
    },
    /// Archive a stopped, idle, unkept agent (operator-only). Preview with
    /// `--plan`, then apply with `--reason` and one `--expect alias=digest`.
    Archive {
        /// Explicit aliases (1-50, no duplicates).
        aliases: Vec<String>,
        /// Recorded in the agent_archived event; required to apply.
        #[arg(long)]
        reason: Option<String>,
        /// Print the reviewable preview; writes nothing.
        #[arg(long)]
        plan: bool,
        /// alias=digest from the preview; repeat for every alias.
        #[arg(long = "expect")]
        expected: Vec<String>,
    },
    /// Restore an archived agent (operator-only). Requires one
    /// `--expect-rev alias=<lifecycle_rev>` per alias.
    Restore {
        /// Explicit aliases (1-50, no duplicates).
        aliases: Vec<String>,
        /// alias=lifecycle_rev from `agent show`; repeat for every alias.
        #[arg(long = "expect-rev")]
        expected: Vec<String>,
    },
    /// Join a new worker agent to a group. `<group>` is the PM agent —
    /// its alias or provider-native id — and `<provider>` is devin,
    /// codex, claude, pi, cursor or fake. The worker's results route back
    /// to the PM by default (its params gain `"upstream"`). This
    /// terminal attaches once the endpoint is open, same rules as
    /// `cadence devin`. `--cloud` (provider devin) opens a Devin Cloud
    /// session; `--cloud-params` is the same semicolon-separated
    /// `key=value` list as `cadence devin --cloud-params`. From inside
    /// an agent's pane only a group root (no upstream) may join, and
    /// only into its own group (CAD-149). This is the canonical path;
    /// the root `join` spelling still parses.
    Join {
        #[command(flatten)]
        args: Box<AgentJoin>,
    },
    /// List a hosted workspace directory page. Presence is observed, not execution capability.
    Directory {
        /// Previous page's after_id (lag_<UUID>); null means exhausted.
        #[arg(long)]
        after_id: Option<String>,
    },
    /// Store an informational FYI; never invokes agent_send or a model.
    ///
    /// Use the stable id from `agent directory`. A stored receipt does not mean
    /// delivered, read or executed. Issue/wiki references are pointers only;
    /// existing read/start/update authorization remains authoritative.
    Notify {
        /// Stable lag_<UUID> in the selected hosted workspace.
        agent_id: String,
        /// Literal text, 1..4000 UTF-16 code units.
        #[arg(long)]
        text: String,
        /// Explicit retry key, 1..120 units. Keep workspace/member/agent/content identical on retry.
        #[arg(long)]
        operation_id: String,
        /// Issue id pointer; repeatable, at most 16 references total.
        #[arg(long = "issue")]
        issues: Vec<String>,
        /// Wiki id/path pointer; no content is read or uploaded.
        #[arg(long = "wiki")]
        wiki: Vec<String>,
    },
    /// Read the native daemon's durable FYI inbox; never claim or execute work.
    Inbox {
        /// Clear displayed FYI notices only, not claims or the hosted receipts.
        #[arg(long)]
        clear: bool,
    },
    /// Bind this machine to a hosted workspace.
    ///
    /// `--local` (the default) claims queued work and runs it here.
    /// `--cloud` connects that workspace's Worker/Pi agent and is the
    /// consent for paid model turns. A turn is `cadence send <alias>`.
    Connect {
        /// Connect the workspace's Worker/Pi agent. Consents to paid
        /// model turns. The alias defaults to `cloud`.
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        /// Claim hosted work and run it on this machine. This is the default.
        #[arg(long, conflicts_with = "cloud")]
        local: bool,
        /// Local alias. For `--local`, the actor that reads the issue.
        /// For `--cloud`, the Threads alias [default: cloud].
        #[arg(long)]
        alias: Option<String>,
        /// Saved workspace slug for `--cloud`. Defaults to the only saved
        /// login; required when more than one is saved.
        #[arg(long, requires = "cloud")]
        workspace: Option<String>,
        /// Local git checkout. Without it the alias is only saved.
        #[arg(long, conflicts_with = "cloud")]
        repo: Option<PathBuf>,
        /// Lane slug. Defaults to `work`.
        #[arg(long, conflicts_with = "cloud")]
        name: Option<String>,
        /// Register this explicit agent for FYI only; preserve the assignment default.
        #[arg(long, conflicts_with = "cloud")]
        fyi_only: bool,
        /// Opt-in to spawning local harness workers from the hosted board.
        #[arg(long, conflicts_with = "cloud")]
        allow_spawn: bool,
        /// Allowlisted repo binding (`name=path` or `path`) for hosted spawn; repeatable.
        #[arg(
            long = "spawn-repo",
            value_name = "NAME=PATH|PATH",
            conflicts_with = "cloud"
        )]
        spawn_repos: Vec<String>,
        /// Allowlisted harnesses for hosted spawn (comma-separated, e.g. agy,omp,pi,claude,codex).
        #[arg(long, value_delimiter = ',', conflicts_with = "cloud")]
        harnesses: Vec<String>,
        /// Maximum concurrent spawned lanes allowed on this runner.
        #[arg(long, conflicts_with = "cloud")]
        max_concurrent: Option<u32>,
    },
    /// Keep picking up later assignments until disconnected or interrupted.
    Watch,
    /// Show this machine's alias and the assignments the board returned.
    Assignments,
    /// Stop local pickup without stopping actors or cancelling claims.
    Disconnect,
    /// Move or cancel a live assignment.
    Reassign {
        assignment: String,
        /// Directory user id that should take the work.
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        cancel: bool,
        /// After cancellation, try to release its merged, clean, idle lane.
        /// Cancellation does not stop the actor, even if release is refused.
        #[arg(long, requires = "cancel", conflicts_with = "to")]
        release_lane: bool,
    },
    /// Clear a local release guard for an already absent, unregistered lane.
    /// Does not delete a branch or verify merge evidence.
    ReconcileRelease { assignment: String },
    /// Report a claim this machine already holds.
    Report {
        assignment: String,
        /// `running`, `blocked`, `failed`, or `result`.
        #[arg(long)]
        state: String,
        #[arg(long)]
        text: Option<String>,
        /// 40 or 64 lowercase hex characters. Required for a dev result.
        #[arg(long, conflicts_with = "artifact")]
        head: Option<String>,
        /// Exact issue-linked `hosted:` artifact reference for a repo-free result.
        #[arg(long)]
        artifact: Option<String>,
    },
    /// Save one optional legacy tool/publisher credential; does not activate tooling.
    Tool {
        /// Legacy `provider.draft` or `publish.send`; normal account images need neither.
        #[arg(long)]
        lane: String,
    },
    /// Inspect or reconcile a Worker/Pi connection. Connecting is
    /// `agent connect --cloud`, not a verb here. `--placement cloud` is
    /// only a list filter. A turn is `cadence send <alias>`.
    #[command(name = "cloud")]
    Cloud {
        #[command(subcommand)]
        action: cloud_agent::CloudAgentAction,
    },
}

impl AgentAction {
    /// The hosted local-binding verbs, mapped onto the existing
    /// implementation. `None` for every ordinary agent verb, so routing
    /// stays a single check instead of a second command family.
    pub(crate) fn bridge(&self) -> Option<local_agent::LocalAgentAction> {
        use local_agent::LocalAgentAction as L;
        Some(match self {
            Self::Connect { cloud: true, .. } => return None,
            Self::Connect {
                alias,
                repo,
                name,
                fyi_only,
                allow_spawn,
                spawn_repos,
                harnesses,
                max_concurrent,
                ..
            } => L::Connect {
                alias: alias.clone(),
                repo: repo.clone(),
                name: name.clone(),
                fyi_only: *fyi_only,
                allow_spawn: *allow_spawn,
                spawn_repos: spawn_repos.clone(),
                harnesses: harnesses.clone(),
                max_concurrent: *max_concurrent,
            },
            Self::Directory { after_id } => L::Directory {
                after_id: after_id.clone(),
            },
            Self::Notify {
                agent_id,
                text,
                operation_id,
                issues,
                wiki,
            } => L::Notify {
                agent_id: agent_id.clone(),
                text: text.clone(),
                operation_id: operation_id.clone(),
                issues: issues.clone(),
                wiki: wiki.clone(),
            },
            Self::Inbox { clear } => L::Inbox { clear: *clear },
            Self::Watch => L::Watch,
            Self::Assignments => L::Status,
            Self::Disconnect => L::Disconnect,
            Self::Reassign {
                assignment,
                to,
                cancel,
                release_lane,
            } => L::Reassign {
                assignment: assignment.clone(),
                to: to.clone(),
                cancel: *cancel,
                release_lane: *release_lane,
            },
            Self::ReconcileRelease { assignment } => L::ReconcileRelease {
                assignment: assignment.clone(),
            },
            Self::Report {
                assignment,
                state,
                text,
                head,
                artifact,
            } => L::Report {
                assignment: assignment.clone(),
                state: state.clone(),
                text: text.clone(),
                head: head.clone(),
                artifact: artifact.clone(),
            },
            Self::Tool { lane } => L::Tool { lane: lane.clone() },
            _ => return None,
        })
    }
}

pub(super) fn run(state_dir: PathBuf, action: AgentAction) -> Result<i32> {
    let result = match action {
        AgentAction::Register {
            alias,
            provider,
            endpoint,
            cwd,
            role,
            sandbox,
            instructions_file,
            params,
            team_role,
            provider_default_model,
        } => {
            let instructions = match instructions_file {
                Some(path) => Some(std::fs::read_to_string(path)?),
                None => None,
            };
            let mut obj = serde_json::Map::new();
            for kv in &params {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| Error::rejected("--param entries must be key=value"))?;
                if k.is_empty() {
                    return Err(Error::rejected("--param key must not be empty"));
                }
                obj.insert(k.to_string(), Value::String(v.to_string()));
            }
            let has_explicit_model = obj.contains_key("model");
            let params_json = (!obj.is_empty()).then(|| Value::Object(obj).to_string());
            // `--provider inbox` is the mailbox registration —
            // the endpoint kind follows the provider, and no
            // working directory is involved.
            let inbox = registry::is_inbox_provider(&provider);
            let endpoint = if inbox && endpoint == registry::DEFAULT_ENDPOINT_KIND {
                registry::INBOX.to_string()
            } else {
                endpoint
            };
            if provider_default_model {
                if has_explicit_model {
                    return Err(Error::invalid(
                        "conflicting_model_policy",
                        "an explicit model cannot be combined with --provider-default-model",
                    ));
                }
                if !registry::supports_model(&provider, &endpoint) {
                    return Err(Error::invalid(
                        "unsupported_model_setting",
                        format!(
                            "provider '{provider}' endpoint '{endpoint}' does not accept a model"
                        ),
                    ));
                }
            }
            let cwd = match cwd {
                Some(c) => c,
                None => std::env::current_dir()?,
            };
            client::rpc(
                &state_dir,
                "agent_register",
                json!({
                    "alias": alias, "provider": provider,
                    "endpoint_kind": endpoint, "cwd": cwd,
                    "role": role, "sandbox": sandbox,
                    "instructions": instructions,
                    "params": params_json,
                    "team_role": team_role,
                    "model_policy": if provider_default_model {
                        Some("provider_default")
                    } else {
                        None::<&str>
                    },
                }),
            )?
        }
        AgentAction::List {
            all,
            state,
            provider,
            kind,
            project,
            sort,
            limit,
            fields,
            placement,
            json: _,
        } => {
            // Stamp rows with their tracker project when the filter or
            // the sort reads it.
            let stamp = !project.is_empty() || sort.as_deref() == Some("project");
            let mut out = list_agents(&state_dir, &state, &provider, &kind, &project, all, stamp)?;
            if let Some(want) = placement {
                retain_by_placement(&mut out, want.placement());
            }
            shape_rows(
                &mut out,
                "agents",
                sort.as_deref(),
                &[
                    ("alias", "alias"),
                    ("state", "state"),
                    ("provider", "provider"),
                    ("kind", "endpoint_kind"),
                    ("role", "role"),
                    ("project", "project"),
                    ("cwd", "cwd"),
                    ("model", "model"),
                ],
                "alias",
                limit,
                &fields,
            )?;
            out
        }
        AgentAction::Show {
            alias,
            limit,
            since,
            all,
        } => {
            let params = show_params(&alias, limit, since, all);
            client::rpc(&state_dir, "agent_show", params)?
        }
        AgentAction::Requests { alias } => {
            client::rpc(&state_dir, "agent_requests", json!({"alias": alias}))?
        }
        AgentAction::Wait {
            alias,
            until,
            timeout,
            message,
        } => {
            // The wait lives on the daemon: pass the bound through and
            // keep this request's deadline above it (bound + 60 s) so a
            // met condition is never cut short and misread as a timeout.
            let bound = parse_duration(&timeout)? as u64;
            let out = client::rpc_timeout(
                &state_dir,
                "agent_wait",
                json!({"alias": alias, "until": until.as_str(),
                       "timeout": bound, "message": message}),
                Duration::from_secs(bound.saturating_add(60)),
            )?;
            print_json(&out);
            return Ok(0);
        }
        AgentAction::Respond {
            alias,
            request,
            decision,
            answers_file,
            reason,
        } => {
            let answers = match answers_file {
                Some(path) => Some(serde_json::from_str::<Value>(&std::fs::read_to_string(
                    path,
                )?)?),
                None => None,
            };
            client::rpc(
                &state_dir,
                "agent_respond",
                json!({"alias": alias, "request": request,
                       "decision": decision, "answers": answers,
                       "reason": reason}),
            )?
        }
        AgentAction::Unfence {
            alias,
            status,
            note,
            no_resume,
        } => {
            let mut result = client::rpc(
                &state_dir,
                "agent_unfence",
                json!({"alias": alias, "status": status.as_str(),
                       "note": note, "resume": !no_resume}),
            )?;
            if no_resume {
                print_json(&result);
                return Ok(0);
            }
            // The daemon waited for the open; surface what it
            // actually did. A failed resume gets the same
            // recovery hint `agent resume` prints.
            let show = client::rpc(&state_dir, "agent_show", json!({"alias": alias}))?;
            let agent = show["agent"].clone();
            result["endpoint"] = agent["endpoint"].clone();
            if result["resumed"] != json!(true) {
                if result["state"] == "attention" {
                    result["next"] = fenced_next(
                        &alias,
                        agent["error"].as_str().unwrap_or_default(),
                        show["unknown"].as_i64().unwrap_or(0),
                    );
                }
                print_json(&result);
                return Ok(0);
            }
            let (provider, kind) = (
                agent["provider"].as_str().unwrap_or_default(),
                agent["endpoint_kind"].as_str().unwrap_or_default(),
            );
            if !registry::attachable(provider, kind) || agent["endpoint"].is_null() {
                print_json(&finish_resume(&state_dir, &alias, result));
                return Ok(0);
            }
            result["next"] = json!({"attach": format!("cadence agent attach {alias}")});
            print_json(&finish_resume(&state_dir, &alias, result));
            if atty_stdin() && std::env::var_os("TMUX").is_none() {
                return attach_agent(&state_dir, &alias, true);
            }
            return attach_agent(&state_dir, &alias, false);
        }
        AgentAction::Stop { alias } => {
            client::rpc(&state_dir, "agent_stop", json!({"alias": alias}))?
        }
        AgentAction::Resume { alias, detach } => {
            return resume_agent(&state_dir, &alias, detach);
        }
        AgentAction::Attach { alias, run } => {
            return attach_agent(&state_dir, &alias, run);
        }
        AgentAction::Ready { alias, force } => {
            // The claimer identity is recorded for audit —
            // CADENCE_ALIAS when the claim came from a pane.
            let by = std::env::var("CADENCE_ALIAS").ok();
            client::rpc_relay(
                &state_dir,
                "agent_ready",
                json!({"alias": alias, "by": by, "force": force}),
            )?
        }
        AgentAction::Probe { alias } => {
            client::rpc(&state_dir, "agent_probe", json!({"alias": alias}))?
        }
        AgentAction::Answer {
            alias,
            choice,
            reason,
        } => {
            let by = std::env::var("CADENCE_ALIAS").ok();
            client::rpc(
                &state_dir,
                "agent_answer",
                json!({"alias": alias, "choice": choice, "by": by, "note": reason}),
            )?
        }
        AgentAction::RecoverSubmit {
            alias,
            message,
            generation,
        } => {
            let out = client::rpc(
                &state_dir,
                "agent_recover_submit",
                json!({"alias": alias, "message": message, "generation": generation}),
            )?;
            print_json(&out);
            return Ok(if out["state"] == "submitted" { 0 } else { 1 });
        }
        AgentAction::Set {
            alias,
            pairs,
            next_launch,
        } => {
            let mut patch = serde_json::Map::new();
            for kv in &pairs {
                match kv.split_once('=') {
                    Some((k, v)) => patch.insert(k.to_string(), Value::String(v.to_string())),
                    // A bare key deletes it from params.
                    None => patch.insert(kv.clone(), Value::Null),
                };
            }
            if patch.is_empty() {
                return Err(Error::rejected(
                    "agent set needs key=value pairs — e.g. \
                     `cadence agent set <alias> auto_ready=verified`",
                ));
            }
            client::rpc(
                &state_dir,
                "agent_set",
                json!({"alias": alias, "patch": patch, "next_launch": next_launch}),
            )?
        }
        AgentAction::Capture { alias } => {
            let out = client::rpc(&state_dir, "agent_capture", json!({"alias": alias}))?;
            if let Some(text) = out["capture"].as_str() {
                print_line(text);
                return Ok(0);
            }
            out
        }
        AgentAction::Instructions { alias, file } => {
            let text = crate::cli::read_master_command_file(
                &state_dir,
                Some(&file),
                cadence_agent::store::MAX_INSTRUCTIONS_BYTES as u64,
            )?;
            let mut out = client::rpc(
                &state_dir,
                "agent_instructions_set",
                json!({"alias": alias, "instructions": text}),
            )?;
            cadence_ops::briefing::deliver_job_update(&state_dir, &alias, &text, &mut out);
            out
        }
        AgentAction::Roles => {
            let roles: Vec<Value> = cadence_agent::agent_roles::ROLES
                .iter()
                .map(|r| json!({"id": r.id, "title": r.title, "job": r.job}))
                .collect();
            print_json(&json!({"roles": roles}));
            return Ok(0);
        }
        AgentAction::Profiles => {
            let list = client::rpc(&state_dir, "agent_list", json!({}))?;
            json!({"profiles": list["profiles"]})
        }
        AgentAction::Context { id } => {
            client::rpc(&state_dir, "agent_profile_context", json!({"id": id}))?
        }
        AgentAction::Profile { action } => {
            return super::agent_profile::run_native(state_dir, &action);
        }
        AgentAction::Enroll { action } => {
            return super::agent_enroll::run_native(&action);
        }
        AgentAction::ProposeHire { role, name, job_file } => {
            // The job is read through the master's command-file rules, never
            // a raw read.
            let job = match job_file {
                Some(path) => Some(crate::cli::read_master_command_file(
                    &state_dir,
                    Some(&path),
                    cadence_agent::store::MAX_INSTRUCTIONS_BYTES as u64,
                )?),
                None => None,
            };
            client::rpc(
                &state_dir,
                "hire_propose",
                json!({"role": role, "name": name, "job": job}),
            )?
        }
        AgentAction::Remove { alias, force } => client::rpc(
            &state_dir,
            "agent_remove",
            json!({"alias": alias, "force": force}),
        )?,
        AgentAction::Bootstrap { alias } => {
            let file = brief_agent(&state_dir, &alias, true, None)?;
            print_json(&json!({"alias": alias, "briefing": file,
                               "message": format!("bootstrap-{alias}")}));
            return Ok(0);
        }
        AgentAction::Gc { older_than, force } => {
            let secs = older_than.as_deref().map(parse_duration).transpose()?;
            require_gc_floor(secs, force)?;
            client::rpc(
                &state_dir,
                "agent_gc",
                json!({"older_than": secs, "force": force}),
            )?
        }
        AgentAction::Archive {
            aliases,
            reason,
            plan,
            expected,
        } => {
            if plan {
                client::rpc(
                    &state_dir,
                    "agent_archive_plan",
                    json!({"aliases": aliases}),
                )?
            } else {
                let reason = reason.ok_or_else(|| {
                    Error::usage("agent archive needs --reason (or --plan for a preview)")
                })?;
                let pairs = parse_expected(&expected)?;
                require_same_aliases(&aliases, &pairs)?;
                let entries: Vec<Value> = pairs
                    .iter()
                    .map(|(alias, digest)| json!({"alias": alias, "digest": digest}))
                    .collect();
                client::rpc(
                    &state_dir,
                    "agent_archive",
                    json!({"expected": entries, "reason": reason}),
                )?
            }
        }
        AgentAction::Restore { aliases, expected } => {
            let pairs = parse_expected_revs(&expected)?;
            require_same_aliases(&aliases, &pairs)?;
            let entries: Vec<Value> = pairs
                .iter()
                .map(|(alias, rev)| json!({"alias": alias, "lifecycle_rev": rev}))
                .collect();
            client::rpc(&state_dir, "agent_restore", json!({"expected": entries}))?
        }
        AgentAction::Join { args } => {
            let AgentJoin {
                group,
                provider,
                resume,
                tui,
                detach,
                cwd,
                alias,
                role,
                sandbox,
                instructions_file,
                worktree,
                no_bootstrap,
                auto_ready,
                agents_md,
                model,
                provider_default_model,
                team_role,
                effort,
                approval_policy,
                permission_mode,
                allow,
                bypass,
                turn_idle_secs,
                turn_max_secs,
                broker_approvals,
                permission_timeout_secs,
                cloud,
                cloud_params,
                confine,
                no_confine,
                profile,
            } = *args;
            return join::run(
                state_dir,
                group,
                provider,
                resume,
                tui,
                detach,
                cwd,
                alias,
                role,
                sandbox,
                instructions_file,
                worktree,
                no_bootstrap,
                auto_ready,
                agents_md,
                model,
                provider_default_model,
                team_role,
                effort,
                approval_policy,
                permission_mode,
                allow,
                bypass,
                turn_idle_secs,
                turn_max_secs,
                broker_approvals,
                permission_timeout_secs,
                cloud,
                cloud_params,
                confine,
                no_confine,
                profile,
            );
        }
        AgentAction::Cloud { action } => return cloud_agent::run(state_dir, action),
        AgentAction::Connect {
            cloud: true,
            workspace,
            alias,
            ..
        } => return cloud_agent::connect(state_dir, workspace, alias),
        // Routed before this function by the caller; refused here so a
        // future routing bypass cannot claim locally.
        AgentAction::Connect { .. }
        | AgentAction::Directory { .. }
        | AgentAction::Notify { .. }
        | AgentAction::Inbox { .. }
        | AgentAction::Watch
        | AgentAction::Assignments
        | AgentAction::Disconnect
        | AgentAction::Reassign { .. }
        | AgentAction::ReconcileRelease { .. }
        | AgentAction::Report { .. }
        | AgentAction::Tool { .. } => {
            return Err(Error::usage(
                "agent connect/watch/assignments/disconnect/reassign/reconcile-release/directory/notify/inbox/report/tool require a selected hosted org. Nothing was sent or claimed.",
            ))
        }
    };
    print_json(&result);
    Ok(0)
}

fn parse_expected(pairs: &[String]) -> Result<Vec<(String, String)>> {
    if pairs.is_empty() {
        return Err(Error::usage(
            "agent archive needs --expect alias=digest for every alias",
        ));
    }
    pairs
        .iter()
        .map(|pair| {
            pair.split_once('=')
                .filter(|(alias, digest)| !alias.is_empty() && !digest.is_empty())
                .map(|(alias, digest)| (alias.to_string(), digest.to_string()))
                .ok_or_else(|| Error::usage("--expect must be alias=digest"))
        })
        .collect()
}

fn parse_expected_revs(pairs: &[String]) -> Result<Vec<(String, i64)>> {
    if pairs.is_empty() {
        return Err(Error::usage(
            "agent restore needs --expect-rev alias=lifecycle_rev for every alias",
        ));
    }
    pairs
        .iter()
        .map(|pair| {
            let (alias, rev) = pair
                .split_once('=')
                .ok_or_else(|| Error::usage("--expect-rev must be alias=lifecycle_rev"))?;
            let rev = rev
                .parse::<i64>()
                .map_err(|_| Error::usage("--expect-rev lifecycle_rev must be an integer"))?;
            if alias.is_empty() {
                return Err(Error::usage("--expect-rev needs an alias"));
            }
            Ok((alias.to_string(), rev))
        })
        .collect()
}

fn require_same_aliases<T>(aliases: &[String], pairs: &[(String, T)]) -> Result<()> {
    let positional: std::collections::HashSet<&str> = aliases.iter().map(String::as_str).collect();
    let expected: std::collections::HashSet<&str> =
        pairs.iter().map(|(alias, _)| alias.as_str()).collect();
    if positional != expected {
        return Err(Error::usage(
            "positional aliases and --expect/--expect-rev must name the same set",
        ));
    }
    Ok(())
}

/// CAD-804: the manual sweep honours the same 7-day floor as the timer.
/// A shorter window is refused unless the caller explicitly overrides it;
/// a mistyped `--older-than 1h` is otherwise unrecoverable.
fn require_gc_floor(secs: Option<f64>, force: bool) -> Result<()> {
    if let Some(secs) = secs {
        if secs < cadence_daemon::AGENT_GC_FLOOR_SECS as f64 && !force {
            return Err(Error::rejected(format!(
                "agent gc --older-than {secs}s is below the 7-day floor ({}s) — \
                 pass --force to sweep younger rows",
                cadence_daemon::AGENT_GC_FLOOR_SECS
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod gc_floor_tests {
    use super::*;

    #[test]
    fn below_the_floor_requires_force() {
        assert!(require_gc_floor(Some(3600.0), false).is_err());
        assert!(require_gc_floor(Some(3600.0), true).is_ok());
        assert!(require_gc_floor(Some(7.0 * 86_400.0), false).is_ok());
        assert!(require_gc_floor(None, false).is_ok());
    }
}
