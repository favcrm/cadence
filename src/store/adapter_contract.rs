//! Adapter contract types and ceilings shared by `store` and `adapter`
//! without creating a non-`registry` `store -> adapter` dependency.

/// Native identity returned by a successful `open`.
pub struct Identity {
    pub thread_id: String,
    pub session_id: String,
    pub model: Option<String>,
    /// Provider-confirmed reasoning effort for the opened native thread,
    /// when the endpoint reports one (Codex app-server does).
    pub effort: Option<String>,
    pub pid: u32,
    /// Attachable endpoint (`ws://…`, `tmux://…`) when the kind has one.
    pub endpoint: Option<String>,
    /// Live endpoint generation minted per `open` (pty uses it for
    /// stale-report rejection); `None` where not applicable.
    pub generation: Option<String>,
    /// How the endpoint came up for attachable surfaces: `"adopted"`
    /// when an existing pane was re-attached (same pid and native
    /// session), `"respawned"` when a new pane was launched on the
    /// recorded session. `None` for kinds with no such distinction.
    pub attach: Option<&'static str>,
}

/// The pty paste ceiling in bytes: a body longer than this fails
/// pre-write. Kickoffs and task-bound messages are composed to fit it —
/// prose gives way, acceptance criteria never do (CAD-160).
pub const MAX_BODY: usize = 4000;

/// AOS-324 caps the job `spec` at 20,000 characters. The kickoff builder
/// and the pre-dispatch admission both use this ceiling, so a spec that
/// would be refused remotely is refused before any local write.
pub const SANDBOX_SPEC_BYTES: usize = 20_000;
