# Design contract: CAD-1019 remote CLI — login maps the org; allowlisted commands on the remote daemon

Historical phase-1 design for the remote CLI transport; the references and
credential-lifetime questions below record that design stage, not the current
deployment contract. For current login/renewal semantics see
[REMOTE-AUTH](../REMOTE-AUTH.md); for explicit local-agent registration,
WSS/FYI delivery and teammate collaboration see the
[Hosted workspace guide](../guides/hosted-workspace.md). The current published
app CLI is documented in [Workspace app catalog](../guides/app-catalog.md#selected-remote-immutable-published-releases).

## Client module layout

[`remote_cli.rs`](../../src/remote_cli.rs) is the hosted client facade. The
command dispatcher builds the verb and its arguments; it does not own the
hosted transport. The private client modules separate:

- `protocol`: allowlists, requested scopes, and whether a verb can write;
- `call`: credential selection, authorize/call ordering, the deadline, and
  retry decisions shared by CLI and wiki verbs;
- `session` and the credential modules: saved identity, renewal, and actor
  selection; `http` owns the bounded request helper;
- `reply` and verb-family modules: common response classification and the
  receipts and refusals specific to each family.

Keep retries in the existing call path. An eligible pre-forward waking reply
may retry with a fresh envelope; a write that may have committed stays unknown
and returns its existing reconciliation guidance. A module move does not change
which identity is used, which replies are trusted, or the order of the checks.

## Evidence answers to the phase-1 questions (revised)

**Q1 — which sign-in does the CLI reuse?** Not the board's
`/api/session/device/*` routes (they refuse `Origin::Public` at
`src/ui/operator.rs:1390` and run `/proc` peer attribution at `:1414` — a
remote caller can never satisfy either). And not the plain `agc_` tools grant:
the PM direction and the AOS-122 precedent both point to the **hosted-cadence
device grant** — `POST /v1/hosted-cadence/device/{code,token}` with PKCE,
owner-only approval, minting an `hct_` bridge credential
(`apps/api/src/hosted-cadence/device.ts`, on `origin/cadence/aos-122-wiki-authority`
head `62f6ad0`; Cadence's client already exists as
`src/remote_enrollment.rs::enroll_browser`, `:1136`). Login no longer means
the 30-day `agc_` contract; see "Credential lifetime" below.

**Q2 — does the ingress admit a non-browser client?** Yes for the new shape.
AOS-122 adds board-host routes that never consult the cookie:
`POST /__platform/wiki/authorize` (bridge bearer → signed `wikienv_` actor
envelope) and `POST /__platform/wiki/call` (envelope + still-live bearer →
forward to `/api/wiki/<action>` inside the awake container)
— `apps/api/src/board/routes.ts` on the AOS-122 branch, `:1245-1400`. AOS-128
generalizes the second hop to `/__platform/cli/call` carrying a **cli actor
envelope** and a verb name; no feature flag. The worker performs auth *before*
any runtime resolution (`checkWikiCall` model,
`hosted-cadence/wiki.ts:439-560`): signature vs `loadBoardKeys`, `aud` =
public board host, `organization_id` = the slug's workspace, the action
inside granted scopes, and the presenting bearer still resolving to the exact
issuing credential — so a revoked or sibling credential never reaches a
container. The container relay already forwards `authorization` and caps
bodies at 16 MiB (`board/relay-proof.ts:5-25`). Wake semantics change: the
wiki `/call` is awake-only (`runtime_unavailable` 503 otherwise); the PM
notes AOS-128 specifies a `503` + `Retry-After` *waking* reply the CLI waits
on — details land with AOS-128.

**Q3 — do the board HTTP APIs cover the launch verbs?** Same answer as
before, and the transport now absorbs it: verbs map to a `cli.call`-style
server dispatch, not per-verb REST. The verb table (server-side, inside the
container) names each allowed command and maps it to the read-model or
daemon-RPC call the local CLI would make (`issue ls` is a tracker read —
`src/issue/cli.rs:682` opens `Pm::open_default` — so the remote equivalent is
the board read-model's board slice, `serve.rs:1180`; `agent list` →
`GET /api/agents` data, `serve.rs:1244`; writes like `issue new`/`comment`
→ the existing `AgentAllowed` routes' handlers, `operator.rs:216-225`).

**Q4 — login→org mapping.** The hosted device grant pins `organization_id`,
`organization_slug` and `audience` (the board origin) server-side at approve
time (`hosted-cadence/device.ts:300-330` — the bridge insert joins
`workspaces.slug` and refuses a mismatch). `cadence login` therefore records
into CAD-657's registry (`src/cli/org.rs` `Destination::Remote{endpoint,
org_id}`, inert until this work): `org_id = organization_id`,
`endpoint = <audience>` (which is `https://<slug>.cadencecloud.app`), plus
the enrollment record reference. The slug comes only from the issuer's grant,
never derived from `org_id` — same rule as `platform_account.rs`. A later
verified grant for an already-stored slug replaces that remote row's endpoint
and workspace id (workspace recreation or rotation); a `local` row with the
same name is never replaced. Select as default only with `--use`.

## Credential lifetime (revised — load-bearing)

The browser-minted `hct_` bridge expires at `min(now + 300s, owner-session
expiry)` (`hosted-cadence/device.ts:288-296`) and `enroll_browser`'s child
inherits that bound — a 5-minute credential cannot serve a persistent CLI
login. Two consequences:

- **The stored credential is the cli envelope chain, not the bridge.** Login
  = `hcd_` device grant → `hct_` bridge → enroll a `cli`-client child (the
  `enroll` step `remote_enrollment.rs` already runs for the result sender,
  with `requested_capabilities` = the CLI set) → each remote call mints a
  ≤300 s `cli actor envelope` at `/__platform/cli/authorize`. What persists
  locally is the enrollment record (`remote_enrollment.rs`'s `Sealed`
  hygiene: 0700 dir, 0600 record, checksum, lock). When the bridge expires,
  CLI commands fail with "re-login" — renewal is CAD-740's scope, and this
  contract does not extend the bridge TTL.
- **That expiry is a design risk to flag in review**: 5-minute login means
  remote CLI is effectively per-operation unless AOS-128 also defines a
  longer-lived grant for interactive use (a "cli session" capability or a
  longer bridge TTL under the owner session's bound). The contract holds
  either way; the acceptance smoke test will pin which.

## Invariants

- I1: A remote command carries exactly one credential — the cli actor
  envelope (plus its `hct_` issuer underneath, sent as the call's bearer per
  the AOS-122 revalidation pattern) — to exactly one destination: the
  `audience`/endpoint the issuer recorded at login. The host is never
  derived from `org_id`, never taken from a redirect `Location`, never
  recomputed per request.
- I2: `/__platform/cli/call` is a verb allowlist, not an RPC tunnel. The
  worker refuses a verb outside the granted capabilities before resolving a
  runtime; Cadence's handler refuses anything its table doesn't name; no
  request field names a caller, org or destination (forbidden-field refusal,
  the `checkWikiCall` `forbidden` list pattern at `wiki.ts:478`).
- I3: No fallback. Wrong audience, expired/revoked credential, wrong-org
  envelope, a redirect, an unavailable or waking remote, or a refused verb
  ends the command with an error; it never re-resolves to local or another
  org. A `503` waking reply with `Retry-After` is waited on per AOS-128's
  rule — bounded, counted, and still fails closed after the bound.
- I4: Destination resolution is pinned once per command; `org switch` during
  a running command cannot move it. A `CADENCE_ALIAS` caller keeps its
  inherited local daemon when `--org` is omitted and never consults the
  registry default. An explicit `--org` is accepted only when the live local
  daemon shows exactly one running message whose immutable kickoff binding
  names that org and records an original member and issuer; the endpoint
  and organization id come from the binding, and the saved login must still
  name that same member and issuer on every credential load, including a
  post-resolution reload or renewal. Audience, scope, and renewal checks
  otherwise run unchanged. A binding without both original pins is not
  eligible. A different org, no binding, queued, terminal, or unresolved
  work, more than one running message, and an explicit `--state-dir` or
  tracker pin stay refused. `org switch` stays refused.
- I5: Login never changes an existing default org without `--use`; a second
  workspace login adds an org and leaves the default untouched; concurrent
  logins for different orgs cannot clobber each other's records (existing
  `enrollment.lock` + registry lock).
- I6: Status/inspect show org, endpoint, mode, enrollment expiry and login
  state — never `hcd_`/`hct_`/envelope material.

## Verb allowlist (v1)

Reads: `issue ls`, `issue show`, `issue history`, `agent list`,
`agent show`, `message read`, `message inbox`, `team list`,
`issue project ls`, `issue project timeline`, `status`.
Writes shipped by CAD-1179: `issue new`, `issue comment`, `issue set`
(frontmatter fields only — status/priority/owner/component/title/tags/
type/milestone/size; body edits are not part of the field vocabulary).
`issue project policy` maps to `project_policy` (cli.write). Arguments are
exactly `{project, visibility, grants}`: `visibility` is `workspace-visible`
or `private` (canonical spellings; `private` stays refused until the
isolation gate passes), and `grants` is the full replacement member list
(`users/<handle>` or `operator`), not a merge. All three fields are required;
missing or null values are refused without a write. An explicit empty
`grants` array clears the recorded list. The success body is
`{project, policy, committed}` — a policy record, not an issue card.
Human Owner only (`role_at_issue=owner` and `principal_kind=user`); a
member or an owner-role agent is refused before a write. The native policy
commit records `Actor: users/<handle>` from that verified Owner, not the
container's ambient alias. Local CLI writes retain their existing actor
resolution. `issue project add` and `issue project set-remote` stay local.
CAD-2240: `issue project timeline <key>` maps to `project_timeline`
(cli.read; arguments `{project, limit?, before?, kinds?, since?, open_only?}`),
the same read the board's Timeline tab makes. A board that predates the verb
(`501`, or `400 invalid_request`/`unknown_verb` from an older relay when no
`--before` was sent) is refused with "this board cannot serve the project
timeline yet"; there is no fallback. The client validates the project key and
dedupes `--kind` first so that a 400 is unambiguous.
CAD-1999: `project new` maps to `project_new` (cli.write, live human owner
only) and `issue project ls` maps to `project_ls` (cli.read). A hosted
project exists before any ticket does — the tenant board keeps its own
registry, and `project_ls` also reports the projects that exist only as
their tickets' key (for those, `name` is the key). `project_new` arguments
are exactly `{key, name, prefix?}`: `key` is 1-32 lowercase letters, digits
or hyphens, `name` is the required human label (1-200 bytes, kept distinct
from the key), and `prefix` is the issue-id prefix (1-16 letters/digits
starting with a letter; upper-cased; derived from the key when absent —
letters/digits, up to 16, starting with a letter, else `ISSUE`; a local
project keeps its own 1-8 character default of the key's first three
letters/digits). The body is `{project: {key, name, prefix, issues},
duplicate}`; repeating the same key, name and prefix is the same project
(`duplicate: true`), while a key already registered — or already present
only as its tickets' project — with a different name or prefix is `409
project_exists`, and a prefix another project already uses is `409
prefix_conflict`. Nothing is renamed or deleted remotely. A `project_new`
answer that is lost, unparsable (empty, 204, non-JSON), missing the
requested project (a `null`, `{ok:true}` or foreign body), carrying a
missing, invalid or different issue-id prefix, or a 5xx naming no
pre-forward state is `outcome_unknown`:
reconcile with `issue project ls` before repeating, since the same key, name
and prefix is the same project. `issue ls --project <key>` now crosses the
wire (the route filters one key; a repeated flag refuses) and reads an empty
registered project as an empty list. `issue project add` still cannot
register a repo or components remotely.
`message send`/`send` (CAD-1568) map to `message_send` (cli.write):
a durable coordination enqueue to the hosted master for a verified human
workspace owner. The recipient fence is the canonical `master` agent
only: the raw spelling must be `master` *and* the daemon resolves the
exact `master` agent row — a native session/thread id that happens to
spell `master` never substitutes. The selected row's UID is retained through
shared send and checked inside the enqueue transaction, so lifecycle removal
or replacement cannot redirect the request. No refusal silently reroutes or
enqueues elsewhere. Personal-assistant and local-worker recipients are
typed unsupported-class refusals: separate assistant authority or local
assignments are required, never a reroute or generic container execution.
Generic member-to-member remote `send` and local-worker follow-up remain refused
on this transport. The separate [directory-addressed FYI flow](../guides/hosted-workspace.md#a-teammates-own-agent-collaboration-flow)
stores informational notices only; it does not extend this allowlist.
Arguments are exactly `{alias, text, message}`
— three strings. `message` is the caller-chosen stable id: required, the
identifier grammar, never `sys-*`. It is the dedupe and reconciliation key —
a resubmitted id with identical content is the same message (`duplicate`
true on the receipt), and the same id with different content — or an id
another member owns — is a typed `message_id_conflict`, never a retry.
The original signed cli envelope rides to the daemon, which re-verifies it
and stamps the principal-derived sender (`cli-<handle>`), never "operator"
and never a caller-named source. The enqueue binds the recipient's Home
`message_conversation`: a first-ever send creates the master's Home thread
transactionally with the durable message, and every later send reports the
same `conversation`. The reply is the complete enqueue receipt —
`{message, alias, state, duplicate, workspace_id, sender_subject, sender,
conversation}`: the echoed stable id and canonical `master` alias, the
lifecycle state and duplicate bool, the verified immutable workspace ID
(not the slug), the authenticated human's canonical subject, the `cli-*`
display sender, and the persisted conversation id. The receipt is durable
enqueue acceptance — never delivery, execution or a result; the outcome is
`message read`'s report. A 2xx answer missing or falsifying any of those
correlated fields is `unknown`, the same verdict as a lost reply: never a
false success, never a blind replay — reconcile by the stable id.
`cadence message read <id>` returns only that human's CLI-sent message —
the body window plus `state`, sanitized `result`, `error`, `alias` and
`awaiting_report` — carrying the same `workspace_id`, `sender_subject`,
`sender` and `conversation` binding. Agent/service envelopes do not
inherit the parent's `sub` ownership. Absent and foreign IDs share
`not_found`; browser member-chat records are not CLI-owned. Reconcile
the original identity and workspace before a same-ID retry; no automatic
post-forward replay. Passive inbox inspection requires a human owner and
does not expose managed assistants' private conversation. Accepted/queued
is not delivery or completion; an offline recipient stays queued.

Canonical-recipient acceptance is exercised at two boundaries. The independent
`cad1584_http_master_native_collision_refused_then_canonical_home_preserved`
check sends signed owner requests through the real isolated HTTP relay,
requires refusal without a durable enqueue for native-ID collisions, and pairs
that refusal with canonical-master Home, duplicate and owned-read controls.
`cad1584_selected_uid_lifecycle_fence_refuses_removal_and_replacement`
retains the selected UID, removes or replaces its registration, and exercises
the shared-send transaction fence. The latter proves the selected-row boundary,
not a deterministic lifecycle interleaving inside the HTTP handler. Run both
with `cargo test --locked --features test-seam --lib cad1584_ -- --test-threads 2`
under the repository's build-slot admission.

Platform team administration shipped by CAD-1504: `team list` and
`team invites` (`cli.read`), plus `team invite`, `team revoke-invite`,
`team set-role` and `team remove` (`cli.write` plus a current Owner). These are
**platform-owned verbs**: the Worker answers them from the workspace
membership directory after the same `checkCliCall` gate and before runtime
resolution, so they never wake or forward to a container. `team list` returns a
privacy-minimized directory (user id, name, role) and never an email,
invitation token or credential; `team invites` and the invite responses never
carry the accept token. The `role` argument on `team invite`/`team set-role` is
the requested **target** role; caller authority comes only from the verified
envelope, and authority-shaped argument keys stay refused. Client-side
refusals before any bytes leave the process: a managed `CADENCE_ALIAS`
(including an empty one) and a local-org destination, neither of which becomes
a hosted or fallback call. An explicit post-effect `mutation_outcome_uncertain`
/ `invite_email_uncertain` is reported as an unknown outcome to reconcile with
a read, never as a retryable availability error (see `docs/REMOTE-AUTH.md`).
A team mutation whose reply is lost or arrives as a bare 5xx is the same
unknown outcome: the Worker commits it in the same batch that records the
receipt, so the write may already have landed.

Client-side refusals (CAD-1179 — refused before any bytes leave the
process): `issue new` without `--project`, or with `--id`/`--status`;
`issue comment` with `--author`/`--kind` (authorship is the envelope
actor); `issue set` without a nonempty `--if-rev`, with `--force` (the hosted
route accepts no force field), or naming more than
one ticket (revisions are per-ticket — the hosted route checks it under
the tracker lock via `set_fields_if_rev`, and a stale token answers the
conflict payload rather than writing). `project_new` refuses `--repo`,
`--goal`, `--agent` and `--issue` (they register a checkout and seed a
PROJECT.md a hosted org has no path to) and requires a nonempty `--name` of
at most 200 bytes; a managed caller (`CADENCE_ALIAS`/grant-bound) refuses
before the request, because a project create is the live owner's own act and
the stored login is not an agent's to spend. `issue project ls` refuses
`--sort`/`--limit`/`--fields` (the route returns the registry as it is), and
`issue ls` refuses more than one `--project` (the route filters a single key).
`project_policy` is not retried after a refusal, a conflict, or an ambiguous
failure — the same wake-only retry as the other writes. A malformed project
key is rejected by the tracker key grammar before any path join. Remote
`send`/`message send`
without `--message`, or with `--ready`/`--force`, `--nudge`,
`--priority`/`--supersedes`, `--reply-to` or `--task` (local-endpoint,
steering and routing surfaces a remote caller cannot carry) refuse before
a request; `--file` bodies are read client-side (`-` = stdin) under the
daemon's enqueue byte cap — an oversized body is refused, never truncated.

Refused remotely (default-deny): every operator-only daemon verb
(`agent join/stop/resume`, `daemon *`, `operator_*`, `rollout`, `master/*`,
`approve`, `merge`, secrets), verbs naming local paths (`issue init`,
`attach`, chunked wiki `put` — CAD-913's own envelope contract), and
`issue start`/`dispatch` are not container verbs. On a selected remote org
they coordinate this user's local agent through
`/__platform/hosted-cadence/:organizationId/local-assignments`
(`hosted-cadence-local-assignment.v1`). Local completion, including
`cadence message result`, keeps the claim stored with that message, not a
newer reclaim, and does not take `--org`. While that message is the alias's
single running assignment, hosted ticket, wiki, and tool commands pass the
binding's `--org` under its original member and issuer. A later login is not
adopted. A managed worker is not instructed to `org switch` or to unset
`CADENCE_ALIAS`. A worktree alone is not execution.
Operator-only verbs need the remote operator proof tied to CAD-657's
source-authority decision — out of scope for v1.

`agent connect --alias <alias> --repo <checkout>` configures this
machine and picks up current assignments once. Run `agent watch` for
ongoing pickup, with a five-second poll and the org pinned for that process.
Background pickup leaves blocked work alone; after resolving its blocker,
explicitly reconnect or start that issue again. State-filtered reads prevent a
recent terminal history page from hiding older queued work.
Disconnect clears the saved alias and ends pickup; it neither stops existing
actors nor cancels their claims. Each assignment generation has a separate
worktree, and reconnect reuses its reserved actor message rather than starting
the issue twice. A blocked claim resumes before handoff, so a fast result is
never overwritten by a later `running` report.

Completion is local-first: the durable message result is committed before
the background reporter contacts the board. A held or unavailable report
does not block actor completion, local pickup, daemon readiness or shutdown.
The next daemon startup recovers a terminal result even if it finished before
the pending-report record was written, and delivers its original claim.
An unknown outcome is not converted into a success or failure. A fenced
claim stops retrying without being recorded as an accepted result.

The complete provider result remains in the local message. Automatic hosted
summaries fit both 4,000 Unicode codepoints and 8,192 bytes for the complete
pretty-serialized JSON request, retaining the reported revision when present.
An oversized manual report is refused before HTTP. A durable `result.sha`
takes precedence; managed endpoints may instead report the final `SHA: <hex>`
line in their durable result text. Missing or invalid reported revisions make
the hosted completion fail, even when the checkout has a HEAD or advances
before recovery. Neither path infers a revision from that mutable checkout.

## Auth chain

`cadence login --issuer <api-origin> --org <workspace-id>` →
`/v1/hosted-cadence/device/code` (PKCE; ordinary portal login and
`--org` login request `cli.read`, `cli.write`, `wiki.read`, and
`wiki.write`; `cadence login --web` requests `cli.read`, `cli.write`,
`web.read`, and `web.prepare` and no wiki scopes; renewal resends the
stored set and does not widen it) → a current workspace member approves on the app →
`/v1/hosted-cadence/device/token` → `hct_`
bridge + minted cli-actor enrollment record (locally sealed) → each command:
`POST https://<slug>.cadencecloud.app/__platform/cli/authorize` (bridge
bearer → envelope, ≤300 s, `aud` = board host, `organization_id` = slug's
workspace) → `POST …/__platform/cli/call` `{envelope, verb, arguments}`
with the same bearer → worker verifies signature + live credential rebind +
verb scope, wakes/peeks runtime per AOS-128, forwards the allowlisted verb to
the container's `/api/cli/<verb>` (or equivalent dispatch) with the envelope
as bearer → Cadence re-verifies the envelope (JWKS via the configured
issuer), derives the named actor, runs the verb's existing daemon/read-model
call, refuses operator-class work. `Set-Cookie` plays no part; the relay's
header allowlist already passes `authorization`.

## Refusal cases (acceptance-bound)

- Envelope for workspace A at B's host: `aud`/org mismatch fails the
  worker's `checkWikiCall`-equivalent **and** the container's own verify —
  two independent gates, no forward.
- Revoked/rotated/expired `hct_`: the worker's live rebind (`resolveBearer`)
  refuses before wake; a stolen envelope alone is useless because its
  `credential_id` no longer resolves.
- Redirects: none followed; the CLI's ureq agent keeps `max_redirects(0)`
  and treats 3xx as failure (existing `remote_auth`/`remote_enrollment`
  rule).
- Unavailable remote, unknown slug, `runtime_unavailable` past the
  `Retry-After` bound: fixed-string error, no local fallback (I3).
- Unallowlisted verb, or a verb field carrying `/`, `%2f`, `..`, or a
  forbidden identity key: refused at the schema before any runtime touch.
- Agent-tied TCP peer presenting a cli session at the board: refused —
  attribution still runs under the new arm; the envelope names a principal,
  and a pane's socket identity can't mint one (container-side check).

## What AgenticOS must change (AOS-128)

1. `POST /__platform/cli/authorize` on board hosts — `hct_`/`hcs_` bridge
   bearer → signed cli actor envelope; same verify-then-mint shape as
   `wiki/authorize` (`resolveWikiBearer` → `authorizeWikiActor`), with a
   `cli.*` capability vocabulary instead of `wiki.*` prefixes.
2. `POST /__platform/cli/call` — envelope + verb + arguments; live bearer
   rebind; verb allowlist enforced before runtime resolution; forwards to
   the container's CLI dispatch (new Cadence-side route family, its own
   handler — not the wiki one). No feature flag per the PM note.
3. Wake semantics: `503` + `Retry-After` on a sleeping-but-wakeable runtime;
   the exact envelope/wait contract lands with AOS-128 (PM note). The
   cookie catch-all is untouched.
4. Production switch-on of the hosted-cadence device grant flags
   (`HOSTED_CADENCE_DEVICE_ENABLED`, `HOSTED_CADENCE_GATEWAY_ENABLED` —
   `hosted-cadence/device.ts:174-185`) and the CLI capability vocabulary in
   `HOSTED_CADENCE_CAPABILITIES` (`contracts/src/hosted-cadence-auth.ts:7-18`).

## Adversarial tests

| Test name | Proves | Guard | Fails without the guard because |
|---|---|---|---|
| `cli_verb_allowlist_refuses_unlisted` | I2 | server verb table | `verb=shutdown`/`operator_secret_rotate` dispatches |
| `cli_envelope_cross_workspace_refused` | I1 | `aud`/org check at worker AND container | A's envelope reads B's board |
| `cli_revoked_bridge_kills_envelope` | I3 | live bearer rebind at call | a stolen envelope outlives its credential |
| `cli_redirect_never_followed` | I3 | `max_redirects(0)` + 3xx refusal | bearer rides to `Location` |
| `cli_unavailable_no_local_fallback` | I3 | resolve-once + error | command opens the local tracker instead |
| `cli_second_login_keeps_default` | I5 | select-once rule | workspace B login moves the default |
| `cli_switch_mid_command_noop` | I4 | pinned destination per invocation | `org switch` mid-send reroutes it |
| `cli_forged_verb_field_refused` | I2 | strict schema + forbidden keys | a body field names actor/org/destination |
| `cli_agent_peer_cannot_mint` | I2 | container-side attribution | a pane's socket identity mints a `Named` call |
| `cli_concurrent_logins_keep_both_orgs` | I5 | enrollment + registry locks | one login clobbers the other's record |
| `cli_waking_respects_retry_after_bound` | I3 | bounded wait, counted retries | a sleeping remote hangs or spins forever |

## Live probes this design still needs (none taken)

Phase 1 was code-reading only — no requests to any live or staging host
(`demo-company.cadencecloud.app`, tailnet 9460/9461, CDP 9222 are owned
elsewhere). Unverified, listed for PM-arranged ownership:

- `HOSTED_CADENCE_DEVICE_ENABLED`/`HOSTED_CADENCE_GATEWAY_ENABLED` state on
  staging — flag-gated routes; deployed values not probed.
- `GET {issuer}/.well-known/agenticos-board-jwks.json` reachability for the
  container-side envelope verify (AOS-122's `WIKI_ACTOR_JWKS_PATH` pattern —
  hosted deployments resolve `http://api.internal` internally; the public
  path is an alias).
- Whether AOS-128's `cli/call` wakes on a sleeping runtime (PM note says
  503 + `Retry-After`) vs the wiki contract's refuse — read only; the smoke
  test exercises it.
- `POST /__platform/cli/{authorize,call}` end-to-end — cannot exist until
  AOS-128 lands; the acceptance smoke test is that probe, deferred to
  implementation and a designated staging slot.
- Envelope TTL/refresh behavior on a real bridge — confirmed ≤300 s in code;
  no live check.

## Out of scope

Renewal and any bridge-TTL extension (CAD-740 / an AOS decision — the
5-minute login bound is flagged above as the design risk review must weigh),
multi-org UX beyond CAD-657, operator-only verbs over the remote path,
generic RPC passthrough (CAD-913's stance kept), the wiki actions themselves
(CAD-913), container-side CLI dispatch internals (phase 2), all live probing
(above).
