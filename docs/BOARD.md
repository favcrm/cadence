# Cadence board

The native project tracker keeps one folder per issue in a private directory.
Its CLI and loopback board HTTP API share the native writer implementation
(`src/issue/write.rs`). Hosted workspaces use their own storage and supported
operations; see [hosted workspaces](guides/hosted-workspace.md).

- **Tracker dir:** `~/pm` (or `CADENCE_PM_DIR`) for an existing
  installation; `<home>/tracker` (`~/.cadence/tracker`) for a first run
  that has no earlier tracker, state dir or hosted config — see
  [CLI.md](CLI.md#cadence-home-overrides-and-isolation-cad-1922). A
  private git repo — never pushed anywhere public.
- **Notes dir:** `/var/www/agent-notes` (`notes_dir` in `pm.yaml`) —
  kickoff/QA/verdict chains, read-only.
- **Runtime:** the cadence daemon socket, read-only. The board and CLI
  work fine with the daemon down; the runtime strip just shows
  `daemon unreachable`.
- **Board:** `http://cadence.localhost:18000` through the dev gateway
  (nginx → `127.0.0.1:3010`).

A board with a configured public identity can opt into
`cadence ui start --board-public-only` or set
`CADENCE_BOARD_PUBLIC_ONLY=1` for `cadence setup`. The mode requires
the complete `AGENTICOS_BOARD_HOST`, `AGENTICOS_BOARD_ISSUER`, and
`AGENTICOS_BOARD_COMPANY` identity configuration and persists in `ui.json`
across ordinary UI restarts. It is off for local development unless explicitly
enabled. In this mode, ordinary board requests must name the public board
Host and protected routes still pass their session and role gates.
A local-Host `/api/health` remains for setup and update probes only and
returns `ok` and `build`; other local-Host requests are refused. This closes
a direct loopback read path inside the hosted container. The image's
`:3011` relay and agent/daemon process isolation have separate release
gates; enabling this option alone does not establish
their security.
The persisted mode has no `--no-board-public-only` shortcut: a hosted board
that cannot enforce it should stay unavailable. A running UI refuses a
change to this mode or its public identity or bind; stop it before starting
with new settings. `cadence ui start --reset` validates replacement options
before overwriting `ui.json`, but it is not a production rollback by itself.
Activation needs an operator-reviewed image/configuration backup and restore
runbook; a failed guard must not automatically fall back to the sessionless
local surface.

A protected deployment can also serve credential entry on a separate HTTPS
origin pinned by its runtime profile. A signed-in public board owner manages
custody and authorizes one pending request at a time from the board. The
handoff opens the form only at the pinned origin and only for that request.
The originating public owner session must still be authorized by a live
membership authority; standalone signed login alone is not sufficient.
The ordinary board and loopback never collect the credential. The entry
host does not serve ordinary workspace APIs or offer device or local login
in public-only mode.

## My work

My work (`/my-work`) lists PM issues assigned to the signed-in human. It reuses
the current issue read model and links to the existing Issue page for requirements,
comments, references and progress. Refresh rereads the tracker; reassignment removes
the issue from the previous owner's personal result. Loading, empty and unavailable
states do not invent work. No local agent, model provider or Git repository is needed.
Refresh retains keyboard focus while its read is pending and announces the busy
state on the page. Refreshing again cancels the previous read; a late response
cannot replace the newer result.

The queue reads one page at a time (CAD-1703). Tabs split Active (doing, review,
ready and backlog, grouped in that order), Done, Dropped and All, each with its
count. Search matches an issue's id or title; Project, Priority and Blocked only
narrow the results, and Sort orders by last update, priority or creation. The
server applies all of them, so a search finds done issues that were never loaded.
The view lives in the URL (`/my-work?tab=done&search=smtp&project=cadence`), so
reloading or sharing the link restores it. Load more appends the next 50 rows;
its cursor names the last row shown, not an offset, so a row that changed tabs
in between is neither repeated nor skipped among the rest. A refresh or live
update re-reads the rows already loaded (up to 500) rather than dropping them.

`GET /api/my-work` accepts exactly `tab`, `q`, `project`, `priority`, `blocked`,
`sort`, `cursor` and `limit` (1-100, default 50); any other parameter, a repeat
or a malformed value is a 400. The response adds `total` for the tab, `counts`
per tab and per status (every filter except the tab), `next_cursor`, and the
`projects` the caller holds issues in. Rows are a queue projection (status,
priority, blocked, checks, comment count, `updated`), not the full board card.

Each compact card has an Inspect button and a separate Details link. Inspect
opens a native modal snapshot; full details, history, evidence and execution
remain on the existing Issue page. Returning from Details restores the queue's
scroll and focused item. On narrow screens the drawer fills the viewport, with
Close and full-details navigation pinned around its scrolling body.

The personal drawer permits two existing revision-bound writes: a comment and
an explicit status Save. Selecting a status alone never writes, and an unchanged
status cannot be saved. Derived/container status locks only the status control;
it does not prohibit an otherwise authorized comment. Current membership,
write permission and fresh issue reads are required for either action. Failed
or conflicting writes retain the draft and never replay automatically. Drafts
and pending submission tokens survive close/reopen in memory, scoped to the
issue and verified session; changing identity clears them.

A denied issue read (401/403/404) retires its personal card and draft even if
the drawer has already closed. A write refusal instead triggers fresh reads
and permission verification: it does not itself prove the issue is unreadable.
Older projection responses cannot restore a retired row.

Assignment context is optional and is read for one issue at a time:
`GET /api/my-work/issues/<ID>` answers whether that issue is still the caller's
and, when it is, its recorded handoff. The peek uses it both for its
Assignment row and for the membership its writes require, because the queue
holds only the loaded page. A bounded, shared first-parent Git history walk
proves the current ownership transition against a pinned history head;
unresolved history, actors, corrupt objects or changed snapshots return
unavailable context. Git authors and later no-op edits are not assigners.
Self-assignment requires the exact verified human receipt, never the shared
`operator` spelling. Provenance work finishes before the final caller/policy
check and is limited by a shared deadline and object-read budget.

My work remains an assigned-task queue, not a personal read-receipt or follow-up
list. Status represents shared task progress; opening Inspect changes neither
status nor attention state. Comment counts are totals, not unread indicators.
Done and dropped issues stay reachable under their tabs; no personal tracking
fields are introduced.

The board derives the owner from its live session and rechecks the caller after
the read. No query parameter names an owner, subject or role. Local board sessions use the existing
`operator` attribution; named hosted Owners and Members retain their own user handles.
Existing project access is applied before deriving cards, relationships and epic
roll-ups; being assigned an issue never grants access to its project. Owner
administrative visibility does not replace the Owner's individual attribution.
Only readable issue targets contribute parent, blocker, related and duplicate
links. This scoped PM projection is not an execution-eligibility decision.
The read is discarded if its project-access set or effective caller authority
changes while it is being prepared. This personal filter introduces no new grant
and does not activate Private projects or qualify assistant/filesystem isolation.

`cadence --org <org> my-work` provides the same PM read for a signed-in hosted org
through the existing `cli.read` actor-envelope protocol. The native server derives
the owner from the verified user actor and accepts no arguments. A local-org CLI
invocation explains that a hosted org is required. Existing project, issue, setup,
membership and `agent connect` commands remain their current interfaces; this feature
adds no setup/access screens, work-proof format or agent-execution dashboard.


## Issue folder

```
~/pm/
├── pm.yaml                 # schema, statuses, link types, artifact cap, notes_dir,
│                           #   [pi] model/provider-package allowlists (CAD-559),
│                           #   [review] pair/never reviewer catalog (CAD-362)
├── README.md               # the rules, for agents and humans
├── cadence/
│   ├── project.yaml        # key, prefix: CAD, repos, components, tags, default_owner
│   │                       #   (dispatch hint only — never stamped on new issues)
│   ├── CAD-16/
│   │   ├── issue.md        # YAML frontmatter + body; ## Acceptance checkboxes
│   │                       #   (a bare `- [ ]` is a stub and does not count)
│   │   ├── comments/
│   │   │   └── 20260917T172400Z-fable-cc.md   # one file per comment, create-only
│   │   └── artifacts/      # files under artifact_max_bytes (1 MiB)
│   └── CAD-17/issue.md
├── sportslog/project.yaml  # prefix: SPL
└── ops/project.yaml        # prefix: OPS, work with no repo
```

`issue.md` frontmatter:

```yaml
---
id: CAD-16                  # must equal the folder name
title: claude provider: managed stream-json endpoint
status: backlog             # file status; notes/rollup/job can override it —
                            # but a file `done`/`dropped` is terminal: notes
                            # never outrank it
priority: P1                # P0..P3
owner: cookie-cesium        # optional — the lane doing the work
claim:                      # optional (CAD-383) — who holds the issue while
  by: pm-opus               #  it is in flight, since when, and a note; set
  at: 2026-09-23T14:31:14Z  #  by `issue claim` and by the start/dispatch
  note: claude subagent lane #  that puts it into work — see Claims below
component: adapter          # optional, must be declared by the project
tags: [claude, provider]    # optional; [a-z0-9][a-z0-9-]{0,31}, ≤12, stored
                            # sorted + de-duplicated; from project.yaml's
                            # `tags:` list when the project declares one
parent: CAD-30              # optional, one level of sub-issues — an issue
                            # with children is an epic
blocked_by: [CAD-12, CAD-14]
relates: [CAD-18]
duplicate_of: CAD-7         # optional
refs:                       # pointers, not files
  - {kind: pr, url: https://github.com/favcrm/cadence/pull/16, label: "PR #16"}
  - {kind: note, path: /var/www/agent-notes/20260917-…-kickoff.md}
created: 2026-09-17T16:01:23Z
---
```

## Derived, never stored

| Field | Rule |
|---|---|
| `status` | A container's status rolls up from its children; else a bound job's task states (`dispatched`/`running`/`revising` → `doing`, `review` and `verified` → `review`, `done` → `done`, `blocked` only flags `blocked_reason`); else a terminal file status (`done`/`dropped` — merge evidence or an explicit set, which no note can reopen); else the latest note carrying `Issue: <id>` (`-kickoff` → `doing`, `-qa` → `review`, `-verdict` → `review` — a verdict is a review outcome, pass or not; notes never derive `done` — on that side the file field carries it, set by reconcile/`mark_done_on_merge` on merge evidence or by hand); else the file. `verified` stays `review` until `job accept`. `status_source` says which: `rollup` \| `job` \| `notes` \| `file`. Draft tasks are unstarted templates and never drive the board. |
| `blocks` / `duplicates` | Inverses of `blocked_by` / `duplicate_of`, computed at read time. |
| `ready` | Leaf issue with status `backlog` or `ready` that is not blocked. |
| `blocked` | A `blocked_by` target is absent or is neither `done` nor `dropped`, or a task in the selected job is blocked. |
| counts, activity, sessions | Comments/artifacts/refs lengths; merged notes+comments+git log; agents bound through `agent.tasks` × `jobs.issue_id` — exact, never a text scan. |

When several jobs bind to an issue, the newest nonterminal job wins by numeric
creation time; equal times use the job ID in descending order. If every job is
terminal, the newest terminal job wins. If any job in the group has a
nonnumeric creation time, the selector retains its previous string-and-ID
ordering; this fallback does not establish that the job state is safe or current.

Statuses: `backlog ready doing review done dropped`. Issues are never
deleted — `dropped` is the end state. `dropped` issues don't render on
the board (`issue ls` still lists them).

## Pi adapter implementation

`src/adapter/pi.rs` owns the RPC transport and turn lifecycle. Its private
modules separate launch argv, paths and environment (`pi_launch.rs`),
confinement profiles (`pi_confine.rs`), the generated tool guard
(`pi_guard.rs`), and provider catalogues (`pi_devin_catalog.rs` and
`pi_agenticos.rs`). Public adapter entry points remain at `adapter::pi`.

The managed master and worker confinement profiles resolve the real Pi program
and grant the same validated read-only managed dependencies — the install's
version pointer, the selected release and the selected Node. A confined worker
can therefore start a managed Pi launcher without receiving neighboring
releases, release/private credentials, the operator's `HOME`, or any write
access outside its existing profile. A non-managed launcher layout grants none
of these.

The worker profile additionally grants the canonical resolver target of
`/etc/resolv.conf` as a read-only file, and only when that exact target is
`/run/systemd/resolve/stub-resolv.conf` or `/run/systemd/resolve/resolv.conf`.
Only the selected regular file is granted: never `/run`, `/run/systemd`, the
`resolve` directory, a sibling resolver file, an arbitrary symlink target, or
private files. A `/etc/resolv.conf` that is already a regular file needs no
extra grant. The master profile and the confinement helper validation are
unchanged.

## `[pi]` in pm.yaml — the operator's Pi policy (CAD-559)

`pm.yaml` can carry a `[pi]` table pinning what a managed pi agent may
launch on. Pi falls back silently twice — an unresolvable `--model`
becomes whatever the provider picks, and an unpinned extension loads
whatever the operator's npm dir happens to hold — so the policy is
fail-closed on both:

```yaml
pi:
  providers: ["pi-devin@0.2.1"]            # extension pkgs, name@version
  agentic_providers: []                   # additional model provider namespaces
  models:
    allow: ["devin/swe-2-high", "openrouter/z-ai/glm-5.3-flash"]
    master_allow: ["openrouter/z-ai/glm-5.3-flash"]   # optional role list (CAD-575)
    worker_allow: ["devin/swe-2-high"]              # optional role list (CAD-575)
    default: {master: "openrouter/z-ai/glm-5.3-flash", worker: "devin/swe-2-high"}
```

- `models.allow` is the vocabulary a pi agent may run.
  `master start --model`, `join --model`, a `model_defaults` role or
  provider default, and `agent set --next-launch model=…` all resolve
  against it, and the adapter re-checks the stored value on every
  open. `models.master_allow` / `models.worker_allow` (CAD-575) are
  optional per-role replacements: a present role list is what that
  role may run (an empty one allows nothing), a missing one falls
  back to `allow`. A confined master cannot run `devin/*` — the
  pi-devin extension shells out to a Devin CLI the sandbox cannot
  credential — so the master's list is typically the openrouter/other
  subset. Confined managed Pi workers also refuse `devin/*` before
  registration or dispatch: pi-devin needs the operator's Devin login,
  and granting that file would let a worker's tools disclose it.
  Choose a non-Devin model for a confined worker, or have the operator
  explicitly start an unconfined worker to use `devin/*`. The example
  worker default above therefore requires an unconfined worker.
  An absent `[pi]` (or an empty
  applicable list) allows nothing — a pi registration, start, or
  relaunch refuses rather than fall back. `model_policy:
  provider_default` is refused outright for pi.
- Agentic Pi providers execute their own tools rather than returning
  completions to Pi's harness. The Cursor package registers `cursor`
  and runs `agent --print --trust --workspace`; its tools bypass Pi's
  `--tools` and the master's `pi-guard`. `cursor` is always classified
  agentic. Declare other such **model provider namespaces** in
  `agentic_providers`; these are not npm package pins. Agentic models
  are refused for the Pi master at resolution, every open, `agent set`
  and `/model`, even when included in `master_allow`. Master models
  must use `provider/id`, so classification happens before launch.
  Currently the master is the only role whose tool policy depends on
  `pi-guard`. Pi workers may still use other allowed agentic models; only
  inherited OS confinement governs their child tools. The native
  Cadence Cursor adapter is separate and unchanged. `pi-devin` streams
  completions and leaves Pi executing the tools, so it remains compatible
  with this gate (its credential/confinement limitations above still apply).
  Pinned extensions still load in every role; declare any additional
  tool-executing provider before allowing its models. Per-role package
  loading is a separate hardening step.
- **Pi Cursor transport is refused for every role (CAD-603).** The inspected
  `@netandreus/pi-cursor-provider@0.1.4` puts the serialized conversation in
  one positional argument to `agent --print`, exposing it in process arguments
  and failing with `E2BIG` once that argument exceeds Linux's limit. Neither
  `models.allow` nor role metadata can opt out. This intentionally narrows
  CAD-602's worker compatibility for Cursor only; other agentic worker
  providers and completion-only providers keep their existing behavior.
  Registration, defaults, every open, next-launch changes and `/model` use
  the same restriction. A bare worker id is checked again against Pi's actual
  resolved namespace before any conversation is sent.
  A model switch verifies its resolved namespace too; unsafe, mismatched or
  unverifiable results close the Pi transport before another prompt can run.
  Both open and switch require a nonempty actual provider namespace and model
  id; missing/empty metadata or a display name cannot substitute for identity.
  Switches compare the complete resolved `provider/id`. Verified bare worker
  ids remain supported at open.
  Candidate launch and all open initialization share one error-cleanup boundary;
  effort/setup failure closes the transport just as model verification failure does.
  Use the native adapter:
  `cadence join <pm> cursor --model grok-4.7-high`; it delivers prompts through
  its terminal rather than a conversation argv. Installed packages and operator
  pins are not modified. A future upstream stdin fix needs a separate reviewed
  transport capability change before Pi Cursor can be enabled again. Cursor's
  [official output documentation](https://docs.cursor.com/en/cli/reference/output-format)
  recognizes piped stdin; that capability alone does not fix this extension's
  existing argv implementation.
- `models.default.{master,worker}` fills a start that names no model.
  After launch the adapter asks `get_state` what model is actually
  running; a provider answering with a different one fails the open
  and the agent fences `attention` with the reason. Write allow
  entries as `provider/id` to pin the provider: the `get_state` check
  matches the running model on the **reported id alone** when the
  allow entry is a bare id, so `"swe-2-high"` passes whichever
  provider serves it — `devin/swe-2-high`, and equally any future
  provider that happens to register the same id. `"devin/swe-2-high"`
  only passes when the provider reports `devin` too.
- `providers` pins the only Pi extension packages that load. Each
  `name@version` resolves under the **operator's** pi npm dir
  (`$PI_CODING_AGENT_DIR/npm/node_modules`, default `~/.pi/agent`) —
  never the agent's private config dir, so a confined master cannot
  pick its own extensions. The installed `package.json` `version` must
  equal the pin and its `pi.extensions` files must exist; they become
  operator-pinned `-e` argv entries (`--no-extensions` stays on), and the
  package and its validated installed runtime dependency closure join the
  confined master and worker read sets, read-only. This does not grant the
  whole npm tree. A missing package, invalid dependency closure, drifted
  version or an entry escaping the package dir refuses the launch.
- A hosted AgenticOS image may set
  `CADENCE_PI_AGENTICOS_READ_EXTENSION=/opt/executor/cadence-read.mjs`.
  This is an operator environment opt-in for the **master only**, separate
  from company `pm.yaml`: the path must be an existing absolute regular
  file with no symlink components. Cadence adds that file as an explicit
  `-e` after its master guard, admits only `workspace_get` and
  `account_get` to Pi's `--tools` list, and permits exactly those two
  names through the guard. The image-owned extension must enforce the
  reviewed v1 GET routes; Cadence does not enable the rest of the
  AgenticOS manifest, including drafts and sends. Without the variable,
  the existing master and worker toolsets are unchanged. A file in the
  image alone does not activate this path.
- A pin may carry a **content digest** — `name@version#sha256-<64
  lowercase hex>` (CAD-572). Every launch then hashes the installed
  package's own files and refuses on any mismatch, so a hand-edited
  file that leaves `version` alone (the 2026-09-26 `pi-devin` ide
  patch is the case) no longer passes as the published tarball. The
  digest covers every file under the package dir — dotfiles included,
  symlinks by their target string, never followed — and **excludes
  `node_modules/`**: the pin covers the package's own files, not its
  dependency tree. To record a digest: pin the package with
  `#sha256-` followed by 64 zeros, let one launch refuse, and copy the
  `installed sha256-…` value the refusal prints into `pm.yaml`. A
  deliberate local patch (a vendored fix) is then pinned by
  re-recording the digest after the edit — the pin records *which*
  bytes are trusted, not that they equal the registry's.

To add a model: append the spec under `models.allow` (`provider/id` or
a bare id — whatever `pi --model` accepts), then pick it via
`--model`, `agent set`, or the role default. To add or bump a provider
package: `pi install <name>@<version>` as the operator first, then pin
the identical `name@version` (plus the content digest when the package
is trusted by bytes) — a silent `npm update` drifts the install away
from the pin and refuses the next launch instead of loading an
unvetted build.

### Which models to use

See [the repository model instructions](../AGENTS.md#pi-agents-and-models-cad-559-cad-855).
The CLI and operator-owned runtime policy enforce launch permissions.
An explicit authenticated operator selection takes precedence over those
preferences, within the applicable runtime allowlist and instructions.
Workers and reviewers use Pi; Devin is not an exclusive model transport.
Built-in `openai-codex/*` models do not require the `pi-devin` extension.
The OpenRouter worker/reviewer prohibition and existing master exception
remain unchanged. A catalog entry or this documentation does not authorize
an unlisted model or a production configuration change.

## Project access policy

A project's access policy is stored in `<pm>/<project>/project.yaml`.
Projects without a recorded policy retain their existing access, and new
projects default to `workspace_visible`.

`private` is a defined policy value, but this build refuses to record it:
`private_available()` remains `false` while the isolation paths and their
acceptance checks are incomplete. Do not rely on project policy as a
completed isolation boundary.

Hosted boards keep the policy in the workspace rather than `project.yaml`.
Project settings show the recorded hosted visibility and resolve grants to
workspace member IDs; only a workspace owner can change them. A project with no
stored policy is shown as unrecorded, not as a newly recorded policy. Hosted
boards also refuse new private policies until isolation is qualified. Selecting
Private in the editor is only a draft while that gate is closed; it cannot be
saved.

`POST /api/assist/job_request` requires a JSON `issue` field (the hosted
platform call uses `arguments.issue`): an existing issue in a project the
member can read. Every valid request is accepted durably, whether the issue
is free or already held by another nonterminal job. The immediate response
is exactly `{request_id, status:"accepted"}` and is identical for a replay;
it names no job and no occupancy state. A request whose issue is held waits
as a pending accepted request and is promoted autonomously by the daemon
watch to at most one draft job when the issue becomes free. Every promotion,
including the first, re-proves the request's ORIGINAL issuing credential
(never the member's latest) and the member's current project/issue grant
before its effects. It needs the operator-enrolled `hosted-board`
`assist.revalidate` service credential; a revoked credential, removed member,
inaccessible issue or unavailable service fails closed. The request does not
approve or dispatch work. One issue can have only one nonterminal job.
Replaying a request key cannot retarget it to a different issue, and a replay
refuses once the job that request created is bound to an issue the member can
no longer read. The replay does not depend on the ownership ledger, so a
request whose promotion was interrupted still replays.

`member_job_list` adds owner-only `requests` rows
`{request_id, issue, status, job, reason}`, filtered by the issues the member
can read now. `pending` never exposes a job id, even if a crash left an
internal job or ownership binding; `created` exposes the canonical job only
after its ledger, subscription and notice are durable and its provenance is
unambiguous. The list reports `promotion_worker` (`running` or `unavailable`).
A pending row's `reason` is `null` while waiting,
`promotion_worker_unavailable` when no joined worker runs,
`promotion_unavailable` when the original credential or service cannot be
re-proven, or `promotion_attempt_failed` when an effect or recorded binding
cannot be proven. No reason names another job or its occupancy. An unprovable
completed binding needs operator recovery; it is not silently rebound.

Member-assistant job lists, evidence, events, sharing, subscription and
reconciliation require a readable issue binding. A subscriber can read only
while the owner shares the job; disabling sharing retains the subscription
record but withholds its reads until sharing resumes.

Member-private job deliveries are recorded separately from the shared delivery
loop. Each result binds the exact job, task, revision, dispatch message,
recorded report SHA (including an explicit null) and result bytes. Only the
current owner with the required project access can receive them in
`member_job_list.private_deliveries`; a subscriber cannot. A proven operator
can inspect them with `cadence delivery private-ls`. The projection's
`private_deliveries_state` is `unavailable` when a native completion cannot be
matched to the ledger; stale running entries are withheld. This is a
point-in-time consistency check, not a claim about the cause of the mismatch.
`cadence delivery private-reconcile` replays provable native evidence without
rerunning work or publishing it.

For this delivery ledger, sharing requires an explicit, proven local operator
action: `cadence delivery publish` names the delivery, its bound issue and
project, and the selected result messages. It writes an issue comment, not a
PR; there is no member publication operation or PR publication target. A
pending attempt can be resolved with `cadence delivery publish-reconcile`.
Ambiguous legacy records remain available only for operator inspection and
recovery. Other tracker report writers are not yet covered by this gate; do
not rely on it as a publication boundary for all private work.

The cloud-sandbox dispatch preflight refuses jobs whose ownership is private
or ambiguous before its entitlement probe and dispatch effects. That runner
records shared issue references and pushes a Git ref; the preflight is not yet
fenced against a later provenance change, so it is not a complete privacy
boundary. A previously attempted remote create has an unknown outcome and is
left for operator inspection; the refusal does not assert that the remote job
stopped.

An issue-only message is withheld from a reader who cannot access a private
job on that issue: without task provenance it cannot be distinguished from the
job's work. This may also hide unrelated issue activity. Scoped message pages
withhold cloud-origin and cloud-derived rows rather than borrowing the board's
operator cloud proof; other cloud paths are not yet qualified.
For a scoped `cadence message ls`, rows omit the table-global message sequence;
use a returned message ID with `--since` to continue terminal history. Live
messages remain in the list regardless of that anchor. A proven operator keeps
the numeric sequence in the management view.
Scoped agent and task details also omit message sequence positions; scoped task
verdicts and member job evidence omit verdict sequence positions. Authorized
content remains available, and the operator retains numeric management views.

Scoped agent status is `busy` only when the reader can see running work for
that agent; otherwise it is unavailable, not an idle or live verdict. Scoped
fleet `live` is `null`, and a state filter other than `busy` is refused.
Operators retain the runtime state, liveness count and full state filters.

Scoped `cadence job events <job>` and `cadence events --job <job>` use
encrypted continuation cursors and stable keyed event IDs instead of global
event positions. Continue with an event's returned `cursor` via `--after`;
an empty continuation returns the same cursor. Scoped readers cannot use legacy
numeric event checkpoints, and missing key material refuses the read rather
than resetting it or returning numeric positions. A proven operator retains
the numeric view. Relayed member job-event pages must acknowledge the opaque
format on every response; an older daemon cannot serve that scoped feed.

Scoped `cadence events <agent>` uses the same opaque format. Its tail contains
only visible rows; continue with the returned cursor via `--after`. A cursor
is bound to the reader, agent registration, workspace and readable project
set, so a change of access refuses an old cursor instead of resetting it.
The board requires the daemon to acknowledge the scoped format before it
shows member event history. Agent event watermarks remain operator-only.

Scoped `cadence topic read <topic>` returns post IDs without global positions.
Use the page's opaque `before` value with `--before` to read older posts. A
native topic reader must request the opaque format; missing keys, numeric
checkpoints and older daemons refuse rather than silently restarting. Private
room cursors are also bound to the member's current join cutoff.
For project topics, a subscription alone does not grant project read access;
job and peer topics also require access to the associated job. Fleet topics
remain explicitly subscriber-shared. Topic fan-out and retained mailbox
copies are not yet covered by this read guard and must not be treated as a
private-data boundary.

Scoped `cadence monitor alerts <monitor>` returns stable alert IDs, opaque
continuation cursors and per-alert acknowledgement tokens. Continue with
`--after <cursor>` and acknowledge an authorized native-agent alert with
`cadence monitor ack <monitor> --ack <token>`; numeric positions remain
operator-only. The board's numeric acknowledgement route is operator-only,
and member alert rows are read-only. The CLI requires the daemon to confirm
either a scoped page or a proven operator's numeric page; an older daemon that
does neither is refused. Native scoped acknowledgement holds the tracker and
slot guards while rechecking identity, project access, monitor
coverage and private-job denials in the same transaction as the alert write.
The response's scoped acknowledgement token is encoded before commit; if
encoding fails, the alert and its acknowledgement event stay unchanged.
This serializes supported authority changes; it does not isolate an agent that
can modify the same user's files or database directly.

Native inbox reads and acknowledgements require a proven operator or a
connection attributed to the named inbox alias. A passive inbox has no actor
of its own, so the latter is not a usable native consumer identity. Explicit
agent and service consumer grants are not yet implemented. Scoped inbox
cursors and topic-notice filtering are also not yet migrated; this does not
establish project isolation for a non-operator mailbox.

The synthetic unread-recovery preview at
`/20261108-004316/cad2215-unread-recovery/` was owner-accepted on 2026-11-08;
its source is `design-plans/cad2215-unread-recovery/`. It demonstrates an
explicit per-conversation start without deleting older markers. The product
flow and server-side watermark are not implemented yet.

Signed `member_assist_history` reads require `cursor_format: "opaque-v1"`.
They return stable keyed entry IDs and randomized, direction-bound continuation
tokens instead of global thread positions. Tokens are bound to the verified
member, assistant conversation and workspace; numeric, foreign or invalid
tokens refuse rather than restarting. Operator-only entries are filtered before
the page limit, and conversation metadata excludes the shared update timestamp.
The board requires the per-page opaque acknowledgement and refuses an older
daemon's numeric or unexpected metadata.

Human-room history and post/Ask receipts omit global topic positions. History
returns opaque backward cursors, a stable keyed identity for the current
human/room/join scope, and a separate opaque read token for each visible post.
Read markers remain numeric inside the store and are not reset by the cutover.
The board checks capability and executes each scoped call on the same daemon
connection, then requires that response's opaque-format acknowledgement.
Invalid, stale or foreign cursors are refused; the UI blocks automatic
continuation and offers an explicit room reload without resetting its marker.
An unavailable write receipt can mean the post already committed; retries use
the same client ID.

Direct-agent `thread_read` requires `cursor_format: "opaque-v1"` and returns
stable keyed row IDs and randomized, principal-, direction-, thread- and
workspace-bound cursors instead of global positions. Project/private and cloud
source filtering precede pagination. A proven operator retains numeric thread
positions. `cadence thread show` requires the corresponding per-response
acknowledgement and refuses an older or malformed daemon page.

`thread_search` (CAD-2663) lets a native agent (Claude, Codex, Pi or OMP) find
an exact fact in its own conversation after a compaction. It runs as
`cadence thread search "<phrase>"` from the agent's shell, and as the
`thread_search` MCP tool on Codex. The daemon searches only the conversation
the caller's running turn belongs to, and the request cannot name an agent,
thread or conversation. A row qualifies only when its message reached the
agent: delivered, and not the running turn. An issue-bound message is
included only while the caller's project scope and private-job denials admit
it. A message with no issue or task is included, as the continuity pack
carries it.

A query is an exact phrase or up to 6 words. Entries holding the whole phrase
rank first, then entries ranked by how many of the words they hold, newest
first. One search reads the newest 4,000 such entries and returns at most 10
hits and 4 KiB of snippets. Each hit has an opaque handle, bound to the
caller, thread, turn and read scope. `--around <handle>` reads up to 6 entries
either side, with each entry clipped to 1.5 KiB and the window capped at
8 KiB. Text is returned as stored, which is already secret-redacted, and turn
tokens are redacted on the way out. No global position or payload is
returned. A continuity pack names the route in one line of its header.

This is not yet a complete private-activity boundary. Relayed member and
`read_as` thread pages still expose global positions. On an ordinary thread, a
cloud row whose owner has **no** enrolled credential for the target is
withheld (`cloud_agent_authority_missing`) instead of failing the page, so its
presence is not disclosed. A record that exists but has expired, is
ambiguous, or names another verified owner still refuses the page, and that
refusal remains an existence signal; proving the owner identity independently
of the hidden row would close it.

For scoped job-event, agent-event, topic, monitor-alert, human-room,
member-assistant history and direct-agent thread reads, an operator provisions
the fixed
`<state-dir>/scoped-cursors.json` record and raw key files, then runs
`cadence daemon cursor-key-init` from a proven operator connection:

```json
{
  "version": 1,
  "identity_key_file": "/secure/cadence-cursors/identity.key",
  "active_key_id": "0123456789abcdef0123456789abcdef",
  "keys": [{
    "id": "0123456789abcdef0123456789abcdef",
    "key_file": "/secure/cadence-cursors/cursor.key"
  }]
}
```

Replace these example paths with owner-controlled absolute paths. Each
distinct key file contains exactly 32 raw bytes, is a single-link regular file
with mode `0600` under a `0700` owner-only directory, and is outside the state,
tracker and backup trees. The state directory is `0700`; the record is `0600`.
Symlinked or unsafe paths are refused. Initialization is idempotent for the
same key set; changing that set or its bytes fails closed. The active ID may
switch among keys already in the bound set. Retain the key set for restarts.
A portable import creates a new workspace namespace, so source-workspace
cursors do not resume there.

The board projects live updates per signed member, including after project
access changes. This is not yet a completed privacy boundary: global sequence
numbers can reveal intervening activity, and same-UID processes and files are
not isolated.

Relayed member job-list, agent-list/detail/event, thread and master-state reads
require the daemon's matching per-response scope acknowledgement. A daemon
that does not confirm the projection is unavailable to that reader; the board
must not use its global response. In particular, a missing or older member-job
ack makes the whole list unavailable, not just its private-delivery rows. An
older board does not enforce this boundary, even against a newer daemon. Keep
private projects unavailable until both components are upgraded, old board
processes are gone, and the remaining checks pass.

Member agent detail rechecks the current agent and job scopes before returning
the row. If the scoped event read fails or either scope changes, it returns an
unavailable response instead of an earlier row or a raw daemon error. Concurrent
visible job or agent changes can require a retry. Operator detail rechecks the
live role before returning and retains event-error reporting for recovery.

For a relayed member, master-state turn and queue metadata are withheld. A
non-Home master app conversation requires an explicit grant for that exact
member, installation and conversation, pinned to its approved bundle and
context. A later read rechecks revocation, installation drift and membership;
project and private-job checks still apply to its bound messages. Anonymous
and other relays without a member grant cannot read it. The owner manages those
grants on one exact installation: `GET /api/app-installations/{id}/member-access`
lists the installation's conversations, its grants (active and revoked) and the
live roster a grant may name; `POST` on the same path grants one conversation to
one `member_sub` with the approved `expected_digest`; `POST
/api/app-installations/{id}/member-access/revoke` withdraws that one exact pair.
All three are operator-only, take the installation from the path, ignore any
body field that claims the caller's identity or tenancy, and relay the board's
verified public session so the daemon re-reads the live roster itself. A local
operator with no public session may list and revoke but cannot grant, because
no live roster can prove the member; an unprovable roster fails the read
rather than returning an empty one. There is no installation-wide or
conversation-less revoke on this surface.

Each explicit app-conversation grant has an authorization epoch, and an
in-flight member thread or master-state read rechecks it. Schema v67 assigns
epochs to existing grants without changing their access or recreating history.
The final recheck can still race a revocation, and daemon and board socket
writes are not fenced across revocation. Do not rely on the epoch as a strict
in-flight revocation boundary. Opaque thread watermarks and the accepted
unread-recovery flow are also not implemented.

Project authorization uses the exact verified user subject, not its lossy
display handle. Subjects that do not fit the existing 64-character handle
grammar have no private-project or personal-wiki identity; public wiki reads
remain subject to their ordinary public policy. This does not establish the
remaining project or local-process isolation boundary.

Agent-memory wiki paths are scoped to the lesson's project; personal wiki
search uses separate per-user corpora so another user's private pages do not
change a member's search ranking.

The intended boundary includes local agents and MCP. The tracker is stored in
ordinary files: board and daemon checks do not isolate a process that can read
them. Existing same-UID agent and local CLI/MCP paths are not yet isolated;
CAD-2216 tracks the implementation and independent verification.

## `cadence issue` — the only writer

```bash
cadence issue init                          # create pm.yaml + README + git init and
                                            # install the git hooks: pre-commit runs
                                            # `issue lint`, post-commit background-
                                            # pushes `origin`. Idempotent — ours are
                                            # refreshed, a foreign hook is kept and
                                            # reported, never overwritten
cadence issue doctor                        # read-only health: root, git repo,
                                            # remote, each hook (present/executable/
                                            # ours), lint, push lag, the
                                            # push-failures.log tail; exit !=0 on a
                                            # failing check
cadence issue project add cadence --prefix CAD --repo ~/Project/cadence \
    --component adapter --owner cookie-cesium
                                            # --tag t (repeatable) declares the
                                            # project's tag vocabulary
cadence project new reminders --repo ~/code/reminders [--prefix REM] \
    [--goal "…"] [--agent pm=1,dev=2] [--issue CAD-9]
                                            # CAD-358, the operator or the master
                                            # (by connection), via the
                                            # daemon: project.yaml + a seeded
                                            # PROJECT.md (goal, agents, default
                                            # stages, no milestones) in one commit;
                                            # re-running it changes nothing; a
                                            # different repo, key `agents`, a bad
                                            # key, a non-git path, the tracker or
                                            # the daemon state dir writes nothing
cadence --org <slug> project new fav-bd --name "Fav BD" [--prefix FBD]
                                            # CAD-1999, hosted org only: register
                                            # an empty project in the org's own
                                            # registry — no repo, no PROJECT.md.
                                            # --name is the human label and is
                                            # required; the same key, name and
                                            # prefix is the same project. A key
                                            # already registered (or already
                                            # present only as its tickets'
                                            # project) with a different name or
                                            # prefix, or a prefix another project
                                            # uses, refuses without writing. The
                                            # live human workspace owner is the
                                            # only caller the board admits.
cadence --org <slug> issue project ls       # CAD-1999: the org's projects —
                                            # registered ones plus the projects
                                            # that exist only as their tickets'
                                            # key (name = key for those).
                                            # --sort/--limit/--fields are local
                                            # transforms and refuse remotely
cadence --org <slug> issue project timeline <key> [--since 7d] [--kind status,review] [--open] [--limit 50] [--before <cursor>]
                                            # CAD-2240: the project's timeline,
                                            # newest first (hosted only); page
                                            # on with the `next_before` cursor
cadence --org <slug> issue ls --project fav-bd
                                            # CAD-1999: one project's tickets; an
                                            # empty registered project reads as an
                                            # empty list. One key per call.
cadence issue new "title"                   # --project wins, else CADENCE_PROJECT,
                                            # else the cwd repo's remote/path; no
                                            # match fails closed. --parent, --priority,
                                            # --blocked-by, --owner, --component, --id,
                                            # --tag t (repeatable), --epic <ID>
                                            # (= --parent)
cadence issue ls [--project p] [--ready] [--json]
    [--tag t]... [--status s]... [--epic <ID>]  # CAD-437: one grammar — a value
    [--owner o] [--component c]             # flag repeats and comma-joins (ANY
    [--priority P1] [--type t]              # of its values); different flags AND;
    [--milestone m2] [--stage s]            # an unknown value is an error.
    [--health h] [--plan [st]] [--since t]  # --tag is the exception: every tag
    [--until t] [--open]                    # must be present. --epic lists its
    [--sort k] [--limit n] [--fields f,…]   # children, --open = not done/dropped,
                                            # --since/--until bound the issue's
                                            # last-update time (24h, 7d, ISO,
                                            # epoch); table without --json
cadence issue epic ls [--project p] [--json]
    [--stage s] [--health h] [--milestone m]# same grammar: any-of per flag, AND
    [--sort k] [--limit n] [--fields f,…]   # across flags — epics = type: epic, or
                                            # issues with children: total, counts
                                            # per status, done_ratio, blocked,
                                            # owners + a `work` block: stage,
                                            # size-weighted progress, health
cadence issue epic show CAD-38 [--json]     # the epic's row + its children:
                                            # status, owner, priority, tags; stage
                                            # exit criterion and health reasons
cadence issue epic stage CAD-38 verify [--note why]
                                            # CAD-405 stage move via the daemon: one
                                            # commit; one stage forward, any back;
                                            # forward into build/release = operator
cadence issue project approve-work <key>    # CAD-405, operator only: PROJECT.md
                                            # stages/operator_stages take effect
                                            # only while they match this approval;
                                            # CAD-826: same for the `delivery:`
                                            # policy (see below)
cadence milestone ls|show [m2] [--project p] [--json]
    [--stage s] [--health h] [--sort k]     # milestones (PROJECT.md, `milestone:`
    [--limit n] [--fields f,…]              # or an m<n>-… tag) with rolled-up
                                            # weighted progress and health —
                                            # same filter grammar
cadence issue ls --at <rev> [--project p] [--json]
                                            # the board as it was at <rev> —
                                            # cards report status_source: file
cadence issue show CAD-16 [--json]
cadence issue acceptance CAD-16 --from acceptance.md
                                            # replace or insert the unique
                                            # level-two Acceptance checklist;
                                            # input is nonempty - [ ]/- [x]
                                            # lines and unrelated body stays
cadence issue log CAD-16 [--limit 50]       # parsed git log for the issue
                                            # folder: sha, at, by, kind,
                                            # summary, fields for `set`
cadence issue diff CAD-16 [<rev>] [--to <rev>]
                                            # field-level from/to, body line
                                            # counts, comment/artifact files
cadence issue blame CAD-16                  # per field: the entry that last
                                            # changed it (value, sha, at, by)
cadence issue retro CAD-16 [--json]         # read-only retrospective: rounds,
                                            # caught defects, flakes, timings,
                                            # proposed lessons + explicit
                                            # unknowns from tracker/notes/
                                            # store evidence — nothing written
cadence issue trailer CAD-16                # prints `Issue: CAD-16` — the
                                            # trailer line for code commits
cadence issue start CAD-16                  # mints .cadence/wt/cad-16-<slug> on
    [--repo <path>] [--name <slug>]         # cadence/cad-16-<slug> in the project
    [--base <ref>] [--owner <who>]          # repo, records branch+worktree refs,
    [--job --pm <alias> --spec <file>       # moves backlog|ready to doing, prints
     [--assignee <alias>]]                  # the trailer; --job also opens the M3
                                            # job + scoped task (daemon required)
    [--by <who>] [--take-over <reason>]     # refused on a doing/review issue
                                            # someone else holds (see Claims)
cadence issue claim CAD-16 [--by <who>]     # record/refresh a claim the dispatch
    [--note <text>] [--take-over <reason>]  # check sees; backlog|ready → doing
cadence issue release CAD-16 [--by <who>]   # the holder gives the claim up
    [--note <text>]
cadence issue set CAD-16 status=doing owner=fable-cc
cadence issue set CAD-16 tags=claude,provider
                                            # replaces the tag list; `tags=` clears
cadence issue set CAD-16 CAD-17 CAD-18 status=ready priority=P1
                                            # bulk: ids first, then pairs — one
                                            # commit, nothing written unless every
                                            # id and value is valid
cadence issue tag CAD-16 CAD-17 add ui      # add|rm tags on one issue or several;
cadence issue tag CAD-16 rm ui api          # same one-commit, all-or-nothing batch.
                                            # Issues the edit leaves unchanged stay
                                            # out of the commit; a batch that
                                            # changes nothing is refused
cadence issue link CAD-16 blocked_by CAD-12 # also relates|parent|duplicate_of
cadence issue unlink CAD-16 blocked_by CAD-12
cadence issue ref CAD-16 pr https://… --label "PR #16"
cadence issue comment CAD-16 -m "text" --author me
cadence issue attach CAD-16 ./shot.png      # copies into artifacts/, 1 MiB cap
cadence issue edit CAD-16 --set status=review --tag +ui,-wip \
  --link blocked_by:CAD-12 --ref pr:https://… --attach ./shot.png \
  --acceptance acc.md --comment-file -      # many parts, ONE commit, all-or-
                                            # nothing: every part is validated
                                            # first, a bad one refuses the whole
                                            # edit naming its flag. `-` reads
                                            # stdin (one body per call). Prints
                                            # {id, rev, changed}. Same writers,
                                            # lock, lint and Actor rules as the
                                            # single-purpose verbs above
cadence issue lint                          # schema, links, depth, sizes, symlinks
                                            # → exit !=0 on errors; warnings
                                            #   (e.g. ready/doing/review with an
                                            #   open blocked_by) never fail it
cadence issue sync [--no-push] [--dry-run] [--resolve ours|theirs]
cadence issue groom [--dry-run] [--grace SECS]
                                            # CAD-812: advisory backlog freshness
                                            #   — the `issue sweep` sibling for
                                            #   dormant backlog|ready leaves. Flags
                                            #   `needs-triage` + a comment +
                                            #   `last_groomed_at` on stale/superseded
                                            #   verdicts; never moves status.
cadence issue set CAD-16 owner=             # empty value clears the field
```

Acceptance authoring is deliberately separate from dispatch. The command
accepts a nonempty checklist file with explicit checked or unchecked state and
replaces the issue's unique level-two Acceptance section, or inserts that
section when it is absent. It refuses duplicate headings, malformed or empty
input, missing issues and missing files before writing. issue show --json
returns ordered acceptance items with text, checked and done fields; the
existing global checks counter remains for compatibility. `dispatch` reads the
same section-scoped items: an issue with none is warned about, not refused
(CAD-159 — see Dispatch and finish).

A native tracker write is recorded in the PM Git repository under the
tracker write lock, with atomic `issue.md` replacement where applicable.
Hosted workspace writes use their own storage and supported operations.
The native `issue::write` validates field values — on `new`, `set` and the HTTP
PATCH alike — so a bad value can never be committed and lint stays the
safety net: `status` is one of the six, `priority` is P0–P3, `component`
must be declared by the issue's project (`""` clears it), `tags` are
well-formed, at most 12, stored sorted and de-duplicated — and drawn
from the project's `tags:` list when `project.yaml` declares one (no
list accepts any well-formed tag; an absent `tags` means none) — and
every link target must exist — on `link`/`unlink` and on the `--blocked-by`/
`--parent` create fields alike. Writes also validate what lint would
catch: `blocked_by`/parent cycles, depth > 2, oversize artifacts.
A bulk `set`/`tag` is still one commit: its subject names every id
(`CAD-16, CAD-17: set status=ready`) and carries one `Issue:` trailer
per id, so each issue's `log` and `blame` read it as their own.
Symlinks inside the tracker are never followed — a linked folder or
`issue.md` is invisible to reads, an error in lint, and refused by
writes.

### PROJECT.md `delivery:` — the per-project delivery policy

The lifecycle, the trusted path lists, the evidence each review takes and the
human approval are in [Delivery](guides/delivery.md). This section is the
`delivery:` schema.

A project may declare the delivery policy the loop will run under in
`<pm>/<key>/PROJECT.md` frontmatter. Like the work gates it lives in
PROJECT.md and not `project.yaml` (strict `deny_unknown_fields` — an
older binary would refuse the whole file), and it takes effect only
once the operator approves it: `cadence issue project approve-work
<key>` records the resolved policy and its `sha256:` digest beside the
stage-gate digest. On a hosted org the owner's save with
`issue project delivery` is the approval. A malformed `delivery:` refuses the whole approval;
the daemon computes both fields from the file it read — a
`delivery`/`delivery_digest` param is ignored. With no section the
recorded policy is `null` and the digest is the default policy's. The
digest is canonical across reordered keys and defaults written out or
left implicit — but `risk` rule order is significant, so reordering
rules changes it and needs re-approval.

`integration_branch` optionally permits one additional PR target beside the
repository default branch. It must be a canonical branch name, not
a `refs/` path or revision expression, and match the current, exactly approved
policy. An unapproved, removed or malformed section cannot enable it through
the last-approved fallback. Re-approve through the operator connection after
changing the target; this option does not replace any CI, review or approval
requirements and is compatible with the supported `solo_operator` profile.
Requirements and readiness bind the actual target as `base_ref`, alongside
the head/base OIDs and policy digest. Protection and required checks come from
that target, including slashed branch names. Retargeting invalidates the
evidence even when both branches share an OID; old readiness records without
`base_ref` need fresh binding. Enqueue comments include an exact
`Base branch: <name>` line. Omitting the option preserves existing policy digests.
Native merge approval and legacy merge check/enqueued phases enforce the same
target admission for every policy activation, including custom and fallback
policies. Operator merge approval does not approve a project integration target.

```yaml
delivery:
  merge: {method: squash, queue: true}    # optional; method: squash|merge|rebase
  integration_branch: staging              # optional; operator-approved extra target
  max_revise: 2                           # optional; 1..=10
  reviews:                                # required, non-empty: the names
    standards: {kind: agent, focus: standards}      # focus: general|standards|
    spec:      {kind: agent, focus: spec-security}  #   spec-security|browser-qa
    browser:   {kind: agent, focus: browser-qa}
    devin:     {kind: check, app: devin-ai-integration, mode: advisory}  # or required
    operator:  {kind: operator}
  risk:                                   # required, non-empty: a delivery
    - require: [standards, spec]          # must satisfy every review
    - when: {paths: ["ui/**"]}            # `require`d by every rule whose
      require: [browser]                  # `when` holds; no `when` = always
    - when: {paths: [".github/**"], lines_over: 1500, files_over: 40}
      require: [operator]
  heavy:     {lines_over: 800, files_over: 10}    # optional
  oversized: {lines_over: 3000, files_over: 40}   # optional
```

`merge`, `max_revise`, `heavy` and `oversized` fall back to built-in
defaults (`squash` through the merge queue), and the default policy is one
`review` agent review (`focus: general`) required unconditionally.
Unknown keys are refused at every level. Validation: review names are
tags; an `agent` needs a `focus` from the allowlist above and takes no
`app`/`mode`; a `check` needs an `app` — a GitHub App slug
(`^[a-z0-9][a-z0-9-]{0,99}$`) or an all-digits App id — and a `mode`
(`advisory` never blocks) and takes no `focus`; an `operator` takes no
other key. `reviews`, `risk` and each `require` are non-empty, with no
duplicates and every `require` name defined — and never an advisory
check. A `when` holds ≥ 1 condition; `lines_over`/`files_over` are ≥ 1
and `paths` are non-empty entries in the same repo-relative,
file-level glob grammar the `areas:` reader and an issue's `paths=`
field use (`*` and `?` match inside one path segment, a `**` segment
any number of segments, a trailing `/` everything under it — no
leading `/` or `~`, no empty/`.`/`..` segment, `#`, `\`, `,` or
control characters; validated by the same path check and
matched by the same matcher, so the two grammars can't diverge). `heavy` sits strictly
under `oversized`. The policy schema requires at least one unconditional
`agent` or `operator` review rule; a `check` cannot satisfy that schema
floor. The shared requirements evaluator can nevertheless classify an
eligible routine change with zero mandatory reviews. Required checks, outcome
evidence and any additional downstream gate still apply.

While the file's section is not the approved one, every reader falls
back — to the approved policy, else the defaults — and reports the
policy in `cadence issue project ls --json` as
`delivery: {source: default|file|approved, digest, note}`. A section
equal to the defaults reads `file` only while no custom policy is
approved — once one is, even a default-equivalent edit keeps the
approved policy in force (`approved`, `delivery_unapproved`), so an
agent cannot swap a stricter policy for the defaults silently. The
notes: `delivery_unapproved: …` when the section changed, was removed
or is malformed since approval (the approved policy stays in force),
and `delivery_error: …` when it is malformed with none; `issue lint`
warns the same. The shared requirements evaluator consumes the effective
policy and trusted change evidence; the final enqueue gate can impose further
requirements. Inspect the actual result for the target and exact head.

The merge gate counts the `standards` and `spec-security` review axes itself.
Counting reviews by a rule's `agent`, `check` or `operator` kind is not applied
yet: the section is validated and approved, and the gate does not count against
its `reviews` names. Read the gate with `delivery check`.

## Multi-host trackers — `issue sync`

The post-commit hook pushes `origin` opportunistically after every
write, but when two hosts both write before either pushes, the losing
push is rejected non-fast-forward and the tracker's branch diverges.
`cadence issue sync` is the recovery: it fetches `origin`, rebases the
local branch onto `origin/<branch>`, lints the merged tree, then pushes
the result. The branch must be clean, no rebase or merge may be in
progress, and `origin` must exist — each refusal names the offending
paths.

A same-file conflict aborts the rebase and restores the tree exactly as
found (same HEAD, clean status), reporting each conflicted path with
both the local and remote commit subjects — exit 1, nothing pushed.
`--resolve ours|theirs` instead takes the named side whole for every
conflict and continues; a replayed commit that becomes empty is
skipped. A rebase that merges cleanly but fails `issue lint` aborts the
same way — the tree is restored and the push never happens.

`--dry-run` fetches and reports `ahead`/`behind` plus `would_conflict`
paths without touching the tree or the remote; `--no-push` rebases and
lints but leaves the push for a later sync. `issue doctor` reports the
same ahead/behind counts against `origin/<branch>` and points at
`issue sync` whenever the local side is behind.

## Native tracker history — from git

A native tracker write is recorded as a commit whose subject carries the verb
(`CAD-16: set status=review (operator (ui))`), so the tracker's own
log is the audit trail. Each commit also carries trailers after a
blank line: `Issue: <ID>` once per issue the write touches (link and
unlink record both ends) and `Actor: <who>` — resolved from an
explicit `--author`/`--by`, the API actor string, `CADENCE_ALIAS`,
else `operator`. Lint never requires trailers on historical commits;
`issue doctor` reports the trailer share of the last 50 commits,
informational only. The history verbs are strictly read-only — no
lock, no commit, no fetch — and work on a tracker with no remote. A
PM dir that is not a git repository refuses cleanly.

- `issue log <ID> [--limit N]` walks `git log` for the issue folder
  (`issue.md`, `comments/`, `artifacts/` — `--follow` stays off so
  identical templates never leak a sibling's commits) and parses each
  entry: `sha` (short), `at` (RFC 3339 UTC), `by` (the `Actor:`
  trailer, else the ` (actor)` suffix, else `comment by <name>`, else
  the commit author), `kind`
  (`created|set|tag|link|unlink|ref|comment|attach|other`), `summary`
  (subject minus the id prefix and actor), and a `fields` map for
  `set` entries. Commits that are not cadence-shaped — hand edits,
  reverts, sync replays with foreign subjects — appear as `other`
  with the raw subject; nothing in the walk can fail on them.
- `issue diff <ID> [<rev>] [--to <rev>]` diffs two snapshots of
  `issue.md` field by field — `{field, from, to}` over the fixed
  frontmatter keys — plus `body_changed`, added/removed body line
  counts, and comment/artifact files added or removed. Bare `diff`
  compares the issue's newest change with its parent; `<rev>` is a
  from-revision (`diff <ID> <first-sha> --to HEAD` shows everything
  since creation). Revs must resolve to commits reachable from `HEAD`
  — unknown or unrelated revs are refused by name.
- `issue blame <ID>` reports, for every frontmatter field currently
  set, the history entry that last changed it (`value`, `sha`, `at`,
  `by`) — derived by comparing parsed frontmatter at each commit with
  its parent, not by reading raw `git blame` line output.
- `issue ls --at <rev> [--project P]` exports the tree at `<rev>`
  (`git archive | tar`) into a temp dir, loads it through the normal
  loader, and discards the export. Job and note derivation is a
  property of *now*, so every card reports `status_source: "file"`
  (containers still `rollup` — that is the tree's own truth). The
  response carries `at: {sha, time}`.
- `issue trailer <ID>` prints the exact `Issue: <ID>` trailer line so
  agents and hooks can tag code commits without guessing the format.
  The issue's detail (`issue show --json`, `GET /api/issues/<ID>`,
  the drawer's Commits section) lists matching commits from the
  project's `project.yaml` repos: the newest ≤20 on any ref whose
  message carries an `Issue: <ID>` trailer or names the id as a
  whole word in the subject (the `(CAD-47)` squash-merge convention)
  as `{repo, sha, at, author, subject}` — read-only `git log --all`
  bounded to 2000 commits and 5s per repo; a missing or non-git repo
  path lands in `commits_skipped`, never an error.

The board API serves the same entries:
`GET /api/issues/<ID>/history?limit=N` (default 50) — same shape as
`issue log`. The drawer's History section lists them newest-first,
10 at a time with a "show more" that refetches a larger limit.

## Issue worktrees — `issue start`

`issue start <ID>` is the one command a worker runs to begin: it mints
`.cadence/wt/<id-lower>-<slug>` on branch `cadence/<id-lower>-<slug>`
inside the project repo, records both as refs on the issue, moves
`backlog`/`ready` to `doing` (other statuses are left alone), sets
`owner` when empty (`--owner`, else the resolved actor), records the
requester as the `claim` when the issue has none, and prints
everything the worker needs — worktree, branch, base `{ref, sha}` and
the `Issue: <ID>` trailer — as JSON.

- **Repo** resolves `--repo`, then the cwd's repo when it is one of
  the project's `project.yaml` repos, then the project's only repo —
  else it refuses naming the candidates. An explicit `--repo` must be
  one of the declared repos (code-commit discovery only walks those);
  an undeclared path is refused with the declared list and a pointer
  to `repos` in `project.yaml`. **Base** resolves `--base`, else the
  repo's configured integration branch (`repos[].base`, for example
  `staging`), else fetches the branch named by `origin/HEAD`, else the
  remote's symbolic HEAD (`git ls-remote --symref origin HEAD`), and
  pins that commit. A repository with no `origin` remote uses its
  current branch. When `origin` exists but its integration branch
  cannot be resolved, start refuses — it does not adopt the main
  checkout's current branch. When that checkout's tip is not contained
  in the integration commit, the lane is still cut from the integration
  commit and the output's `base.warning` names the mismatch. A fetch
  failure refuses setup with a retry/explicit `--base` remedy.
- The worktree is minted through the same helper as
  `cadence devin --worktree` (shared `src/worktree.rs`), including the
  `.gitignore` `.cadence/` rule — added only when missing.
- The worktree's cargo builds share one dependency cache — only for
  checkouts that are cargo packages: `issue start` links the
  hashed-content subdirs of the lane's `target/debug/` — `deps`,
  `.fingerprint`, `build`, `incremental` plus cargo's three lock
  files (`.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock`)
  — into `<repo>/.cadence/target/shared/debug`, so dependency
  artifacts compile once per host. `examples` is deliberately not
  linked: cargo uplifts example binaries to unhashed
  `debug/examples/<name>` paths, so sharing would hand one lane
  another lane's example — the same hole as sharing `debug/` whole.
  The lane's `debug/` itself stays a real dir, so uplifted binaries
  like `debug/cadence` are per-lane files — one lane's `cargo test`
  can never exec another lane's binary. Because the lock files are
  shared, concurrent lanes serialise *whole builds* on cargo's own
  locking: the second lane prints `Blocking waiting for file lock on
  build directory` until the first finishes — dedup in exchange for
  queueing, never parallel compiles into one dir. Sharing covers the
  debug host target only: `--release` and `--target <triple>` outputs
  stay per-lane, and a `RUSTFLAGS` change or `cargo clippy` run
  rewrites shared fingerprints — lanes with differing flags will
  thrash each other's cache entries (correct, but rebuild-y). A
  `build: {target_dir: per-worktree}` section in `project.yaml`
  keeps the lane fully private (a previously linked farm is
  unlinked). A checkout with no `Cargo.toml` gets no farm at all —
  no `target/` is created and a `target/debug/build` it already owns
  is never moved. A `build.target-dir` anywhere in cargo's config
  chain — the worktree's own `.cargo/config.toml`, an ancestor's, or
  `$CARGO_HOME/config.toml` — overrides the whole mechanism: the
  farm is not planted and the recorded `cargo_target` is the
  operator's dir; nothing under `.cargo/` is ever written by
  cadence, so a tracked config survives byte-for-byte. A
  `CARGO_TARGET_DIR` env overrides the same way it always has. The
  effective dir is recorded as `cargo_target` on the `worktree` ref
  and printed as `target_dir`; a stale recorded value is corrected
  on re-start with its own commit. If a pre-existing cargo lock file
  is held by a running build, `issue start` refuses rather than
  leaving the lane half-shared — the lock check runs before any of
  the lane's artifacts move, so a live build loses nothing; retry
  when the lane is idle. Pre-existing artifacts merge into the
  shared dirs; a name already present stays the lane's copy under a
  `<name>.local` sibling, and a path that is a symlink to somewhere
  else — an operator's own link — is refused, not silently
  half-shared.
- The worktree gets a `.env` with `CARGO_BUILD_JOBS` and
  `CADENCE_BUILD_SLOT` for the slot service. To keep `issue finish`'s
  clean-tree guard green, `issue start` appends
  the root-anchored patterns `/.env` and `/.env.tmp` to the repo's
  `info/exclude` — under flock, idempotent — which for a linked
  worktree is the COMMON git dir: the entries are permanent and cover
  every worktree's and the main checkout's root `.env`. Deleting them
  is manual (edit `<common-git-dir>/info/exclude`); `issue finish`
  deliberately does not, because other worktrees still use theirs.
- `.cadence/managed-checkouts.json` records repository, purpose, tool,
  owner, checkout path, branch and the exact setup SHA. A `preparing`
  record is written before creating a new development lane; retries heal
  setup and expose `setup-failed`/interrupted records instead of inferring
  ownership from a name or directory prefix. Issue refs remain authoritative
  for development lanes. Review and validation callers use the same ledger
  for exact-SHA ownership and explicit `released`/`retained` state. Retained,
  released and releasing lanes are not implicitly reactivated by open issue
  refs. A present released checkout is recoverable only through explicit
  `checkout resume`; retained checkouts must first be explicitly released.
  The ledger lock spans destructive release and its final state write so a
  concurrent retain cannot be ignored.
- `cadence issue checkout inventory --repo <repo>` emits one structured,
  read-only `cadence.worktree-inventory/1` report, including the repo-scoped
  merged-lane and idle-cache cleanup plan. Unknown linked trees are
  inventory-only; explicitly adopt one with complete fields:
  ```sh
  cadence issue checkout adopt --repo <repo> --path <path> \
    --purpose validation --tool <tool> --owner <owner> --pinned-sha <full-sha>
  cadence issue checkout resume --repo <repo> --path <path> \
    --pinned-sha <full-sha> --reason "<reason>"
  ```
  Adoption validates the Git common directory and exact HEAD. `checkout release`
  and `checkout retain` only record the disposition — they never delete a
  checkout, branch, receipt or artifact; retain applies only to active records.
  Resume accepts only an existing, exactly registered `released` checkout at
  its recorded branch/detached state and supplied full SHA. It never resets Git
  or writes issue refs; development may advance only on its recorded branch.
  To recover an interrupted `releasing` record, inspect it and explicitly run
  `checkout release --reason "<verified recovery reason>"` after the release lock
  is available, then resume at the verified current SHA. No automatic recovery
  or cleanup is performed.
- `cadence issue reclaim` is a read-only plan by default. It reports the
  merged-lane sweep and idle lane-local target cache estimates using the same
  guards as the scheduled pass; `--apply` opts into only the existing finish
  and target-cache policy. New tool-checkout deletion remains report-only.
  A truncated byte walk is `null`/unknown, never an invented estimate.
- One tracker commit records a `branch` ref (label = repo basename)
  and a `worktree` ref (absolute path), the status/owner updates and
  the CAD-42 `Issue:`/`Actor:` trailers under subject
  `<ID>: start <branch>`.
- One issue, one lane (CAD-274): when the issue already has exactly
  one open worktree ref, `issue start` reuses that lane only if its
  lifecycle record is not retained, released or releasing — with or
  without `--name`, and even after the title (hence the default slug)
  changed. It re-applies the cargo target config, re-attaches the
  branch if the dir was removed, and returns `created: false`; no
  worktree, branch or ref is minted and no commit lands unless the
  refs needed a fix (a stale recorded `cargo_target`, a missing half
  of the pair) — then one `<ID>: start <branch> (refs refreshed)`
  commit. A `--name` for a different slug is refused, naming the open
  lane's slug and path; so are two or more open worktree refs (listed
  — close the stale ones with `issue finish <ID> --worktree <path>`).
  A new `--name` needs every earlier lane finished first. Without an
  open ref, a start under the same names as a finished lane re-opens
  its closed refs rather than duplicating them. It refuses — naming
  both — when the branch exists but points somewhere unrelated to a
  recorded worktree.
- `--job --pm <alias> --spec <file> [--assignee <alias>]` opens the
  M3 job through `job_new`: the job carries `--issue`, `--repo` and
  `--base-ref <base sha>`, and the `task_worktree`/`task_branch`/
  `task_base_sha`/`task_assignee` params scope the default `<job>-t1`
  task — exactly one task, already bound to the worktree — and
  `task_acceptance` carries the issue's acceptance items (the same
  listing `dispatch` inlines, below), so the task's kickoff lists
  them. The daemon,
  the PM alias and any assignee (the PM itself or a member of its
  group) are probed *before* anything is created, so a daemon-down,
  unknown-PM or bad-assignee run leaves no worktree, branch or
  commit.

Ref kinds `branch` and `worktree` are written by `issue start` (the
drawer renders them as `repo: branch` and `wt/<name>` chips); adding
them by hand via `issue ref` works but is unusual — and a tracker
whose pre-commit hook runs a pre-CAD-43 `cadence` will refuse these
refs at lint time, so upgrade the installed binary first.

## Dispatch and finish — `dispatch`, `issue finish`

`dispatch <ISSUE> --to <worker> --note <kickoff>` is the PM's one-step
hand-off: it runs `issue start --owner <worker>` (idempotent — an
already-started issue is reused), then enqueues exactly one
single-line kickoff built from a fixed template:

```
read <note> — <ISSUE>: <summary or issue title>. Your worktree exists:
<worktree> (branch <branch>, base <sha7>). Commit trailer:
Issue: <ISSUE>. PR to main; reply to <reply-to>.
```

then adds a tracker comment `Dispatched to <worker>: <note>` and a
`message` ref carrying the queued message id. `--reply-to` defaults to
`CADENCE_ALIAS` and is required when that is unset. `--job --spec
<file>` instead opens the M3 job through `issue start --job --pm
<reply-to> --assignee <worker>` and sends the kickoff through
`job dispatch`, so the task and the message are bound.

**Acceptance (CAD-159, ADR-0002 phase 1).** Dispatch reads the issue's
`## Acceptance` items through the same section-scoped readback as
`issue show --json` (a bare `- [ ]` stub is not an item). With at
least one item the kickoff lists them on its single line —
` Acceptance: 1) [ ] "first"; 2) [x] "second".` appended to the plain
template, or the `<job>-t1` task's acceptance on the `--job` path,
which the daemon's kickoff inlines; both paths use the same listing.
Each item is numbered and its text is a JSON string literal (CAD-300),
so text such as `a; [x] b` stays one unchecked item —
`1) [ ] "a; [x] b"` — and cannot read as an extra or checked one. The
quoting escapes `"` and `\`, writes tab as `\t` and every other control
character and U+2028/U+2029 as `\uXXXX`, so the kickoff stays one
control-free line and the text is recoverable exactly
(`task_acceptance::parse_acceptance_listing` reads it back). Criteria are
never truncated, dropped or replaced by a pointer (CAD-160): when the
plain kickoff would pass the 4000-char pty ceiling, the title (or
`--summary`) is shortened and ends in `…`; when the items cannot fit
even so, the dispatch refuses before anything is created, naming the
ceiling and the note. On the `--job` path the task stores the whole
listing, and dispatch builds the kickoff `job dispatch` will send (same
spec path, scope, criteria and report contract, at the assignee's own
ceiling — 48000 bytes for a Devin cloud session) before `issue start`.
Its scope is the lane `issue start` will bind, resolved by the same
function start uses — the issue's open worktree when it has one
(CAD-274), else one named from `--name` or the title — so a lane
started earlier under another `--name` is measured as it is (CAD-388
R2-1). A list that cannot fit refuses naming the ceiling and the spec
file, leaving no worktree, branch or job (see JOBS.md). With **no** items, both paths **warn and
still dispatch** (PM decision 2026-09-23, ADR-0002 §8.3 — refusal is a
follow-up once live issues are backfilled): the warning names the
issue and `cadence issue acceptance <ID> --from <file>`, prints on
stderr as `warning: …`, and the JSON carries it as
`acceptance: {items, criteria, warning}` (`warning` is `null` when
items exist). It is recorded exactly once, as an `Acceptance warning:`
line on that dispatch's `Dispatched to …` tracker comment — a
duplicate run records nothing, and its warning says the kickoff was
not re-sent rather than `Dispatched anyway.` — so the PM counts unspecified
dispatches with `grep -l 'Acceptance warning:' <pm>/*/*/comments/*`.

Everything is checked before anything is created: the note is
readable, the daemon is reachable, the worker exists and is not
fenced (`attention`), for `--job` it is the PM or a member of its
group, and the composed body passes the pty single-line and
forbidden-prefix rules. A second identical run reuses the worktree but
refuses to queue a duplicate while the first kickoff is still queued
or running — the output says so. Delivery itself stays the daemon's
business: no `--ready`, no forced claims; the output prints the queued
message id and the worker's probe verdict so the operator knows
whether it lands now or when the pane idles.

**Task context delivery (CAD-1822, CAD-1846, CAD-2001).** Plain dispatch,
explicit `dispatch --job --spec`, and native issue-linked job task dispatch use the
same project-source and current-policy lesson selection for the actual
worker's role. They pin the task contract and the assigned project's tracked
sources, but only when that project's tracked
`docs/cadence/projects/<key>/project-context.yaml` — or, when that is not
tracked, `docs/cadence/project-context.yaml` — at HEAD sets
`agent_delivery: true`. One checkout can serve several projects, so the
per-project path is preferred and lets each project keep its own opt-in;
the shared default serves only the project its `project:` names, and a
manifest naming another project is refused, never read as this project's.
Absent or false leaves every existing dispatch path unchanged. A
tracked manifest the daemon cannot read or parse cannot prove the
opt-in, so delivery stays off and dispatch is unchanged; once
`agent_delivery: true` is parsed, an invalid manifest, a missing
required source or an over-cap payload refuses. Selection
is daemon-side: the issue's registered project's declared local
repository and the manifest at HEAD. Required documents are
selected regardless of role; optional ones by the worker's runtime
role (`dev` by default, `qa` for reviewer/QA, `pm`/`devops` exact).
The schema-2 pin includes canonical issue prose (without tracker frontmatter
or duplicated acceptance lines), complete acceptance, the project revision
and each source's `id`/`path`/`revision`/`sha256`/bytes. Plain task revisions
are SHA-256 of the captured `issue.md`. A job task retains its distinct task
and parent issue identities; its composite revision also covers the complete
effective spec, stored task criteria, native revision and exact execution/report
contract, so a spec-only change cannot masquerade as retained context. The
kickoff carries scope and the native report/SHA contract without duplicating
the spec or criteria. These persist in a `context_pin` event bound to that
message id — a retried send keeps its first pin, and two queued
dispatches cannot share one. Before the first managed turn the daemon
appends the full contract and sources, quoted as data inside its own
envelope; a confirmed retained session with the same task, conversation
and provider session/generation receives no duplicate source body, and
a new, lost or compacted session restores the complete mandatory
payload. Optional continuity history is a prefix: it is delivered only
when the whole pack fits the remaining combined budget, otherwise it
is omitted whole with a recorded reason — never at the expense of the
task contract or required sources. A definite provider result — completed,
failed or interrupted — writes a `context_supplied` receipt (target,
task/source revisions, included/withheld/omitted reasons,
session/generation, appended bytes) — supply, not model use. A
pre-submission refusal, an uncertain outcome or a not-rendered paste
writes none. For an
opted-in task the daemon establishes the alias's native home
conversation at pin time, so enqueue notes, provider compaction notes
and receipts all name the same thread. Before delivery the actor also
records one durable activation binding per pin in that conversation —
the exact pin, task and task revision. A follow-up with no pin of its
own restores from that binding, never from the alias's latest queued
pin and never from optional event rollups, so losing a supply receipt
never loses the task; only `context_supplied` proves residency. A
failed activation write refuses the turn before provider submission. The
pin (or a disabled selection) commits in the same admission transaction
as the accepted message row, so a kickoff becomes claimable only after
both are durable and a rejected or duplicate envelope writes nothing. A
native dispatch whose assigned scope is not opted in passes a disabled
selection that persists one exact-message `context_disabled` marker only
if the alias already has feature state at that commit — never for a
never-opted-in legacy alias. Before delivering it the actor clears the
conversation's active binding (one `context_deactivated` marker, only for
a real prior binding) and a failed clear refuses the turn before the
provider. An already-accepted id is decided by the store's exact-envelope
comparison: an exact lost-acknowledgement retry returns the known accepted
outcome without re-capturing project context or adding metadata, while a
genuinely new id is still evaluated for required sources. Same-issue
re-dispatch after opt-out therefore
cannot reuse the previous pin, while a legitimate issue follow-up
without a disabled marker keeps the immutable current pin. These
markers carry no source bodies and are not written per turn. Delivery
planning verifies acceptance presence against the actual delivered body
in order — never inferred from the message source or a non-empty
manifest; a body that does not carry every criterion gets the complete
canonical acceptance. A retained turn reports only sources confirmed
resident by an earlier receipt, plus the actual prior gap
state/reason for anything still undelivered; if a required source is
not confirmed resident the turn degrades to a delta and appends it.
The body itself must fit the combined cap, and the actor's two-byte
join is counted in every budget. Known local adapter-added prompt
material is reserved conservatively in the same cap — currently the
44-byte guarded Pi-adapter task prefix for every registry-defined Pi-family
provider, even while its guard is off. This is a local byte reservation, not provider-window
accounting; the receipt records it as `adapter_reserved_bytes`, never as
appended source. An opted-in plain issue's changed actionable contract or
kickoff body supersedes a reported plain duplicate. The completed-contract
comparison excludes tracker bookkeeping, not narrative/title/criteria;
live retries still return before recapture.
A missing
required source, an unusable manifest, a combined payload over 48 000
bytes, a pinned project context on an endpoint that cannot receive
prompt content, or a pin naming another task refuses before the turn
(and, before `issue start`, at dispatch) with `context refused: <code>: …`, where
`<code>` is `missing-required-source`, `scope-conflict`,
`unavailable-project`, `unsupported-endpoint`, `mandatory-overflow` or
`cross-task-binding`. Required acceptance is never truncated. An agent's
own later file or `message read` calls are its tool use, recorded in the
thread; they are never counted as the daemon's automatic injection. A
required document over the reader's
64 KiB cap, or a required set that cannot fit the combined cap, refuses
by design — the project must split or demote it in its tracked manifest
rather than have it silently truncated. A revised task dispatched again
keeps the earlier message and ref as history: a different kickoff body
for the same completed worker/lane is an explicit revision, not a
duplicate.

For opted-in job tasks, spec files must resolve within the canonical issue
directory, that issue's actual task worktree, or a tracked regular-file path
at HEAD in the declared project repository. Descriptor-relative reads reject
symlink escapes and hardlinks; arbitrary external paths are refused. Tracked
spec paths supply their current bounded UTF-8 working bytes with an exact
content digest, **not** a claim that those bytes were verified at a Git SHA.
Opt-out does not read the spec through this context pipeline. Old incomplete
pins are not silently upgraded to complete contracts; dispatch a new revision.
For a new opted-in job whose default spec is exactly its canonical `issue.md`,
the daemon pins `spec_sha256` over the complete Markdown body, including every
criterion, rather than tracker frontmatter. Claim/lane/message-ref bookkeeping
therefore cannot invalidate the job's own spec. Material body changes still
refuse; the accepted job digest is never refreshed. The context manifest
separately retains the exact raw captured issue/source revision. Other spec
files retain their raw-byte job hash. A task-specific checklist does not replace
requirements in the effective canonical spec: only criteria already represented
verbatim are deduplicated. Older canonical jobs with raw-source hashes are not
silently converted; recreate/reconcile their binding when that hash no longer
matches the effective spec.

Eligible lessons reuse the existing accepted-memory matching/rendering policy;
no approval or verification rule is relaxed. One optional `native:lessons`
source carries the bounded rendered lessons and selected IDs. Stale/withheld,
load-failure and whole-source budget omissions remain explicit gaps.
`--no-lessons` suppresses this source. The opted-in path does not also append
the legacy lessons sidecar. Supply receipts record lesson IDs, not proof of
model use or source verification.

CLI retry identity is checked before source capture or `issue start`.
A live plain kickoff cannot suppress an explicit job kickoff, nor can a
completed kickoff for a sibling task. A matching open job's canonical
`<job>-t1` task returns its accepted live/completed message without recapturing
sources or creating another job. An unaccepted draft is reused only after
its assignee, issue/lane, branch/base, criteria and spec locator match.
Ambiguous open jobs, conflicting live modes or an unprovable/ceased accepted
binding refuse for reconciliation; native task redispatch remains explicit.
Material task/job/worker identity is rechecked in the admission transaction
before the pin, message and task revision become visible together.
An explicit task-bound follow-up cannot borrow another task's active pack;
a passive report remains ambient rather than activating its reported task.

### Claims — who may start or dispatch an issue in flight (CAD-383)

Two sessions implementing the same ticket is the failure this prevents:
a PM had set `owner`, but neither `dispatch` nor `issue start` read it.
Now both check the issue's **holders** — `claim.by` (the PM that took
it) and `owner` (the lane doing the work) — against the **requesters**
a command speaks for:

| Command | Requesters |
| --- | --- |
| `dispatch` (plain and `--job`) | the PM (`--reply-to`, default `CADENCE_ALIAS`) and the worker (`--to`) |
| `issue start` | `--by`, else `--pm` (with `--job`), else `CADENCE_ALIAS`, else `operator` — plus the owner it would record (`--owner`/`--assignee`) |
| `issue claim` / `issue release` | `--by`, else `CADENCE_ALIAS`, else `operator` |

- **Shared name → unchanged.** Re-dispatching to the same worker, the
  claiming PM handing the issue to another of its workers, dispatching
  to the current owner, and an idempotent re-start all go through as
  before.
- **No shared name, status `doing`/`review` → refused** before anything
  is created (no worktree, branch, commit, message or job), naming the
  holder and the claim age: `D-1 is doing and held by pm-a (owner w1),
  claimed 2h ago — dispatch by pm-b → w3 refused …`. The error's code is
  `claimed`.
- **`--take-over "<reason>"`** (on `dispatch`, `issue start`, `issue
  claim`) proceeds anyway. The reason is required (one line, ≤500
  bytes). The take-over replaces `claim` (by the requester, reason as
  its note) and `owner` (the new worker, else the requester) and is
  recorded as a `Take-over by <who> from <holder>, claimed <age>:
  <reason>` comment in its own commit — `claim take-over by <who> from
  <holder>` in `issue log` (kind `claim`). It commits before the lane
  is touched, so a later lane failure leaves the take-over standing.
- **`backlog`/`ready` with an owner → warning only** (`warning: …` on
  stderr, `claim.warning` in the JSON), and the owner is kept. An owner
  there is a triage assignment or the project's `default_owner`, not
  work in flight; refusing would block every dispatch of an issue
  created with a default owner. Done/dropped issues are not protected
  either. Unowned, unclaimed issues pass silently in every status.

The start that puts an unclaimed issue into work records the claim —
`dispatch` records the PM, `issue start` the requester — in the same
commit as the refs, so the dispatching PM stays a holder after the
worker becomes `owner`. Claim age is `now − claim.at`; an issue owned
before claims existed is dated by the tracker commit that last changed
its `owner:` line — a bounded `git log -G '^owner:'` for the one issue
a claim check refuses; `status`, `overview` and the board's poll read it
from the same line-time cache as the status clock, never a git walk per
issue. "age unknown" past the bound.

**A PM whose lanes run outside cadence** (Claude Code subagents, Codex,
a human) leaves no dispatch message ref — the claim is the only signal,
so record it before the lane starts:

```bash
cadence issue claim CAD-383 --by pm-opus --note "claude subagent, branch fix/cad383-owner-check"
```

One commit: the claim, `backlog|ready → doing`, and a `Claimed by …`
comment. `owner` stays the lane: a claim leaves it alone, so the worker
a later `dispatch` names becomes owner (a take-over displaces the old
lane and makes the claimant owner until it dispatches one). Re-claiming your own claim refreshes `at` —
a heartbeat for long work. A claim on someone else's doing/review
issue refuses unless `--take-over`; so does the owner lane claiming an
issue its PM holds. `cadence issue release CAD-383 [--note …]` clears
the claim (and `owner` when it is the releaser); status is left alone,
and only a holder may release. `issue set owner=…` and the board's
PATCH are manual edits and are not checked.

Claims show up where people look: `issue show`/`issue ls --json` and
the board cards carry `claim: {by, at, note, age_secs}`; `cadence status`
lists each agent's owned or claimed doing/review issues with their age
(`CAD-383(2h)`) and a `claims:` footer line for holders with no agent
row; `cadence overview` (and the board's project summary) lists every
in-flight claim under its project. `cadence job dispatch <task>` is not
checked — it re-sends a task whose job was minted through the checked
`issue start --job`/`dispatch --job` path.

`issue finish <ID>` is the other end — safe cleanup of the recorded
worktree+branch pair. An issue with several open worktree refs needs
`--worktree <path>` to name one (a bare finish refuses, listing them);
when that directory is already gone, `--worktree` closes the missing
worktree ref only; a surviving branch stays open and its commits are
preserved (`refs_only: true`, `branch_note` and `checkout_disposition`
name the result). If both the checkout and branch are missing, refs can be
closed as tracker history without touching Git objects. A moved branch or
checkout is not guessed at. It refuses, naming what it found, while:

- the issue's `owner` agent has a queued/running message or a pty pane
  that probes busy (the daemon must be reachable — it refuses rather
  than guesses; an `inbox` owner is a durable mailbox, never busy),
- a process has cwd or an open file descriptor under the checkout; failed
  process enumeration is a refusal, not evidence that the tree is idle,
- the worktree has uncommitted changes — ignored paths like the
  `ui/node_modules` build symlink don't count (the refusal lists what
  does),
- any non-ignored file (tracked or untracked) in the worktree was
  modified within the last 30 minutes (`ACTIVE_WINDOW` in
  `src/issue/finish.rs`) — a worker cadence cannot see, such as a
  subagent with no registered pane, still leaves fresh files; the
  refusal names the newest file and its age. A fresh checkout counts:
  a lane started minutes ago is in use (CAD-275),
- the branch has not started — zero commits beyond the commit it was
  cut from (the oldest entry of its reflog) — which is never "merged",
  even though its tip sits on the default branch; `--force` finishes
  an abandoned lane and reports `not_started: true` (CAD-275), or
- the branch's work survives nowhere: not merged into the integration
  branch and not pushed to a remote-tracking ref. "Merged" means the
  exact tip is an ancestor of the integration commit or is the head of
  a merged GitHub PR into the integration branch on origin's own
  repository (CAD-2181). `git cherry` and reverse-applied patches may
  inform status, but never authorize deletion. Finish can also remove
  a local branch when its tree matches the resolved integration commit
  exactly: every tracked file and mode is already there. If the work
  survives nowhere, push it or merge it. `merged_by` reports which merge
  rule matched, if any.

Native `issue reconcile` and `issue finish` use `repos[].base` from
`project.yaml`, then the local `origin/HEAD`. Only a repo without an
`origin` may fall back to the checkout's current branch, and a lane
cannot be its own target. If neither source names a target in a repo
with an origin, set `repos[].base` or restore `origin/HEAD`. An exact
GitHub PR can prove delivery before the integration commit is fetched;
local ancestry and tree comparisons require the commit. Neither
command fetches the integration branch to guess where the work landed.

For an issue with only a linked GitHub PR and no live lane, reconcile still
requires a merge into that PR repository's integration branch. Register
the checkout in `repos`, or declare its `remote` and `base` together
when no checkout is available. A linked PR must land in the lane's
repository (when there is a live lane) and into the verified branch.
A registered checkout using a local Git mirror as `origin` can use
its local `origin/HEAD` if `remote` identifies the PR's repository.
Reconcile rechecks the ticket's refs and claim before writing `done`;
native finish rechecks the repository when PR evidence covers a deletion.

`issue finish` then runs `git worktree remove`, deletes the local branch (with
`--remote` the remote one too), and lands one tracker commit
`<ID>: finish <branch>` that marks both refs `closed: true` — kept as
history, so a later `issue log` still shows where the work lived.
`git worktree remove` takes the worktree dir and nothing else — the
removal unlinks the lane's cache symlinks without following them, so
the shared dep cache is never deleted here. When a `cargo_target`
was recorded, the output reports it with `cargo_target_exists`, a
literal check on the path after the removal (a target inside the
worktree reports `false`; the field is omitted when nothing was
recorded). The issue's status is not touched: status follows the job
or the PM.
`--force` overrides ordinary work/activity refusals and is recorded —
the `overrode` list in the output and a `Forced: true` trailer on the
commit. It cannot override a failed process, daemon-binding, dirty-tree
or activity enumeration; an unknown check is not evidence of no live use.
`--keep-branch` removes only the worktree.

## Project memory — `cadence memory`

One claim per canonical file at `<pm>/<project>/memory/<slug>.md`; Wiki
continues to project those files. There is no second vault or memory database.
The body remains a fact, `**Why:**` and `**How to apply:**`. Existing types
`rule | gotcha | decision | recipe` describe the claim's purpose, not its trust.

### Versioned schema and rollout

`src/memory/mod.rs::Front` and `src/memory/policy.rs::PolicyV2` are the
authoritative serialized schema. New proposals are always server-stamped
policy revision 2, including proposals read from a file. Imported author,
approval, verification or usage fields cannot create authority. There is no
caller-selectable v1 mode and no per-project activation switch.

The optional `policy` distinguishes the existing v1 representation from v2.
V2 records retain:

- claim nature (`mechanical | judgement`), source provenance, project-local
  approval audience and optional native team-role restrictions;
- immutable typed evidence references and an optional declarative check
  identifier/source revision/target revision — never an executable command;
- native authorship/contributors, confirmed model evidence where available,
  operator source attestations, digest/cycle-bound reviews and decisions;
- bounded latest usage-report receipts and report counts. Full audit history
  stays in the canonical record, not the default agent context.

For a Wiki citation, refusal or an unreadable revision is a skipped check, not
proof that the page is absent. Absence requires an admitted, successfully read
pinned commit. Neither result is a pass.

Existing v1 records are neither rewritten nor silently adopted. Their native
two-reviewer/PM lifecycle remains in `memory::submit_review`,
`memory::finalize_native` and the legacy retrieval evaluator. Incomplete
historical receipts remain readable but cannot authorize retrieval. Explicit
legacy adoption belongs to CAD-382.

This is a source rollout, not an installation instruction. After an approved
installation, every new proposal uses v2; existing files retain their version.
Mechanical promotion is intentionally blocked until CAD-348 supplies genuine
native logic-check evidence. A hash, command string, review or operator source
attestation cannot stand in for a check result. Curator scheduling is CAD-349;
this change launches no curator or provider.

### Native commands

Example candidate, not pre-approved guidance:

```bash
cadence memory propose --project demo --type gotcha --nature judgement \
    --scope-path 'src/adapter/**' --source CAD-1 -m 'Review a context pack against its recorded revision.

**Why:** an unpinned source can change after review.

**How to apply:** inspect the recorded revision before applying this claim.'

cadence memory show <slug> --project demo --json
cadence memory review <slug> --project demo --operation accept --verdict pass \
    --digest <sha256> --evidence 'source and applicability checks'
cadence memory accept <slug> --project demo --digest <sha256> \
    --evidence 'decision on this exact judgement'
cadence memory classify <slug> --project demo --digest <sha256> \
    --evidence 'operator source-provenance attestation'
cadence memory revalidate <slug> --project demo --digest <sha256> \
    --evidence 'why the existing claim must be withheld'
cadence memory verify <slug> --project demo --digest <sha256> \
    --evidence 'current-cycle policy decision'
cadence memory invalidate <slug> --project demo --digest <sha256> \
    --evidence 'why the claim is no longer valid'
cadence memory reject <slug> --project demo --digest <sha256> \
    --evidence 'why the candidate is refused'
cadence memory supersede <old> <new> --project demo  # refused pending CAD-464

cadence memory feedback <slug> --project demo --digest <sha256> \
    --message <own-running-message> --token <current-turn> --kind used
cadence memory ls [--project k]... [--status s]... [--type t]... [--json]
cadence memory match --issue <ID> [--provider p] [--role dev] [--json]
cadence memory match --turn [--path p]... [--component c]... [--tag t]... [--json]
cadence memory lint [--project k]
```

`memory match --turn` is a native agent's own-task lookup (CAD-2662). The daemon
reruns dispatch's lesson selection for the issue the caller's running turn is
bound to, adds any `--path`, `--component` and `--tag`, and records a
`lessons_supplied` event. The project, issue, provider and role come from that
turn, so `--turn` refuses `--issue`, `--project`, `--provider` and `--role`.
Codex agents get the same lookup as the `memory_match` and `memory_propose` MCP
tools. A native agent may omit `--project` on `propose`; the proposal then goes
into its turn's project. Anyone else must pass it.

`propose` refuses a blank or omitted `--source`, and it refuses a scope
with no retrieval axis. `--scope-project`, `--scope-component`,
`--scope-path`, `--scope-tag`, and `--scope-provider` are axes.
`--scope-role` selects an audience; it is not an axis. An empty scope
matches nothing, so the write is refused rather than stored invisible.
`propose` also accepts `--audience project|role|company`, repeated
`--scope-role`, typed JSON `--evidence-ref` and typed JSON
`--verification-condition`. Role audience requires explicit selectors.
Wiki evidence references use the full lowercase 40-hex commit of the Wiki
tracker, not a live `fnv1a:` token or a content SHA-256. Existing references
with unsupported selectors remain readable but cannot produce a complete
evidence analysis. A condition's optional `wiki_target_revision` pins a Wiki
tracker commit independently of the project-repository `target_revision`.
When a project target is present without a Wiki target, Wiki applicability is
reported as skipped rather than compared across repositories.

Company audience changes approval requirements, **not** cross-project
visibility. `accept`, `verify`, `reject`, `classify`, `revalidate` and
`invalidate` bind the caller's explicit digest; the CLI does not silently
approve whichever revision happens to be current.

### Authority and decisions

`src/daemon/memory_rpc.rs` uses the shared native caller verifier: current
owned pane proof or managed-root enrollment, including native UID, registration,
generation and process identity. A missing agent identity is not operator
proof; operator actions require `Shared::proven_operator`. Request labels,
provider transport names and configured/requested models are not evidence.
Ready events must match the native endpoint model/generation; managed owner
generation remains a separate native proof binding.

`memory::policy::qualify` is the approval-matrix evaluator. Read its computed
requirements and current refusal reason with `memory show --json`
(`policy.requirements`, `quorum`, `evidence`); the Memory screen reads the same
projection. Do not substitute a fixed vote count. Unknown underlying model
vendors do not qualify as independent curators. An operator cannot replace the
required first curator.

Native operator proposals have operator origin, but origin alone is not a
decision. `classify` is operator-only source attestation on a current
agent-claimed v2 record; it rotates the semantic digest/cycle and retains
history. It neither proves a passing check nor approves the company-level
extra requirement. External-derived candidates remain quarantined until an
actual operator release; agents cannot assert their own provenance.

Review and decision receipts bind the semantic claim digest and cycle.
Claim/body, applicability, provenance or verification-condition changes
invalidate old receipts. Review/feedback timestamps and counters do not
rewrite the claim digest. Writes use the record-scoped PM lock, locked reread
and scoped commit; stale revisions and refused actors leave no partial record.
Supersede remains refused until crash-atomic pair recovery exists.

HTTP memory curation stays closed. Browser authentication and Origin checks
do not turn a browser request into native reviewer or operator proof.

### Validity, age and authenticated reports

V2 statuses are `proposed | quarantined | accepted | pending-revalidation |
invalidated | rejected | superseded`. Pending records are withheld; native
revalidation decisions can restore accepted state. Rejection and invalidation
are terminal in place and retain the claim and prior decisions.

`memory::matching::withhold_reason` combines explicit staleness with v2
inactivity expiry. An accepted v2 claim expires from supply after 28 days
without an authenticated reported use, initially measured from acceptance.
Expiry does not delete or rewrite it. A current owned-turn `used` report can
renew inactivity after manual reading, including an expired accepted claim.
Reviews, decisions, `wrong` and `reread` reports do not count as use.
Source classification may rotate the digest, but classification/revalidation
retain the original acceptance inactivity anchor; neither starts a new lifetime.

`memory_feedback` derives the reporter and trusted issue/job-task project
from the live native assignment. Foreign recipients, retired/completed turns,
wrong tokens, stale claim digests and caller-supplied receipts/counters/times
are refused. Only report aggregates and the latest receipt per kind are kept;
raw turn tokens are not copied into canonical memory. Counts mean reports,
not unique uses, observed consumption or proven benefit.
Do not paste the current token into `--evidence`: feedback containing its raw
token there is refused before persistence, without echoing or silently redacting it.

Feedback takes the record-scoped tracker lock and rereads/CAS-checks the claim
before `Store::with_memory_feedback` rechecks current native ownership and
assignment inside the fenced writer. The writer covers the atomic canonical
file save, not Git hooks. A native transaction error restores the original
bytes before any Git commit; the tracker lock remains held through the later
audit commit. This prevents a turn retired during lock contention from renewing
guidance and avoids re-entering Store from a Git hook while its mutex is held.

Policy review age, source provenance, inactivity and mechanical verification
are distinct. V2 policy decisions never stamp `verified_at` or claim
verification at a SHA. Existing v1 verification labels continue to read their
native verify receipt; verification age alone decays that label, while an
explicit stale mark withholds. `ls --stale` remains evidence-age inspection,
not a synonym for all validity/role refusals; `match --json` lists applicable
withholding reasons.

### Applicability and efficient context

Existing scope axes retain their union semantics: project-wide, component,
repo-relative path glob, issue tag or target provider. Native team-role
restrictions are an additional gate. Dispatch and briefing pass the assigned
team role, never an authorization-role fallback; an unknown role withholds
role-restricted guidance. All matching stays within the canonical project.

Revisioned kickoffs select one optional lessons source, bounded by
`memory::render_lessons` to 12 entries / 4 KiB and omitted whole when the pack
cannot fit it. Its revision hashes rendered claim/application text and evidence
labels, not audit receipts or usage counters. Feedback does not cause repeated
history injection or a counter-only pack revision. `--no-lessons` selects none.
Legacy non-pack dispatch retains its bounded lessons sidecar; a pack kickoff
does not inject that same guidance twice.

Briefings supply eligible project-wide rules under their separate 8-entry /
4-KiB cap. Withheld items disclose identity/reason, never claim/application
instructions. List/detail JSON and the read-only screen expose bounded policy
summaries; v2 decision summaries show the latest eight entries plus full counts.
Canonical/Wiki history remains available for deliberate inspection.

Unreadable files are excluded and reported, not treated as accepted empty
records. `memory lint` and `issue lint` share `memory::check_front`; readers
report malformed files and unsafe scope globs as load errors. The existing
five-line / 512-byte fact and 200-character / two-`**` glob limits are unchanged.

## `cadence ui` — the reader

```bash
cadence ui run                  # foreground, 127.0.0.1:3010
cadence ui start [--port 3010]  # detached; pid + ui.log under state dir
cadence ui status               # pid, /api/health probe, effective options
cadence ui stop [--tailscale-off]
cadence ui login [--tailnet] [--rotate]   # single-use sign-in link (2 min)
cadence ui sessions [--revoke <id> | --revoke-all]

cadence ui tailscale start [--port 9450] [--read-only]
cadence ui tailscale stop
cadence ui tailscale status     # sharing state, tailnet URL, identity probe, QR
```

`run`/`start` take `--dist <dir>` to serve an unpacked SPA. Built with
`--features ui`, the binary embeds `ui/dist` (index.html,
assets/index.js, assets/index.css, and the latin woff2 files — Vite
emits fixed names) so `--dist` is unnecessary. `start` merges flags
over the persisted `ui.json` in the state dir and saves the result —
a later plain `ui start` reuses it, `--reset` forgets it, and
`ui status` prints the effective options. Extra flags:
`--allow-host <name>` / `--allow-origin <origin>` (repeatable — extend
the Host/Origin allowlists), `--read-only` (workspace writes answer `403`,
the SPA hides its edit controls; sign-in/sign-out remain available; `--no-read-only` clears a persisted
one), `--device-login-issuer <origin> --device-login-org <ws-id>
--device-login-subject <id>` (remote operator sign-in through the
AgenticOS device grant, CAD-777/841 — issuer + org + at least one
allowlisted subject, or none; the flags are a thin client that pushes
the triple to the daemon's store through the operator-secret RPC, so
they apply live to a running board and never persist in `ui.json`;
`ui start --reset` does not touch the daemon store either — only
`cadence ui device-login clear` turns the flow off; default off).

Private local reads require a session by default (CAD-1452).
`--allow-anonymous-reads` explicitly permits local unsigned reads;
`--no-allow-anonymous-reads` clears a persisted allowance. This policy is
independent of `--read-only`: disabling writes does not grant read access.
Configuring it together with a hosted board identity or tailnet sharing is
refused. Changing an already-running board's read policy requires restarting
that board explicitly.

**Signing in (CAD-313, ADR 0004; read boundary CAD-1452).** Private board
reads and operator writes need a session. `cadence ui login`, run from your own shell, prints a link —
`http://cadence-<port>.localhost:<port>/login#n=<nonce>` (`--tailnet`:
the tailnet URL) — that works once, within 120 s, for one browser.
`cadence-<port>.localhost` is this board's own name: every `*.localhost`
resolves to loopback, and cookies are scoped by host, not port, so a
cookie on this name is never sent to another board, an agent's dev
server or anything else on `127.0.0.1`, `localhost` or
`cadence.localhost` (the gateway vhost), whatever the port. Loopback
sessions are opened and honoured on this Host only; on any other Host
the board cannot accept a local sign-in and refuses private reads and writes.
Opening the link sets an HttpOnly, `SameSite=Strict` session cookie (`Secure` and
`__Host-` on the https tailnet origin) valid 24 h idle, 7 days at most,
and hands the page a second key it keeps in this browser's `localStorage`
(per origin, port included) and sends as `X-Cadence-Session` on every
request. The cookie alone is no session: a server on another port that
receives it (cookies ignore ports) never has the key, and a cross-site
page cannot set the header. A new tab, a reload or a browser restart
reuses that key; clearing the browser's storage needs a fresh link. Links to
this machine in agent-written markdown are shown, never clickable.
The nonce rides in the URL fragment, which a browser never sends to a
server, so it never reaches `ui.log`. The link is minted only for a
caller that passes positive operator proof **and** presents the
operator secret, `<state>/operator/secret` (`0600` in a `0700`
directory, read under ssh-style strict modes and never repaired: a
loose mode is refused with the `chmod` to run). Agents are refused.
`cadence ui sessions` lists sessions (display id, origin, created, last
used, user agent) and revokes one or all; `ui login --rotate` replaces
the secret and revokes everything first. Lost the browser or the
cookie? Run `ui login` again. The secret, nonces and tokens are never in
argv, the environment, a log or a backup; `operator/sessions.json` holds
token hashes only. There is no failed-login rate limit: a nonce is 256
random bits, and a shared failure budget would let an agent lock the
operator out with no credential at all. A second link opened in the same
tab (only the fragment changes, so no page load) is picked up by the
login view's `hashchange` listener.

**Loading, recovery and persistence (CAD-1452).** Both local Cadence and
hosted AgenticOS boards verify the existing session before mounting private
navigation, records, polling or streams. The accepted design reference is
[the authentication preview](https://preview.simplebuild.site/20261015-061045/cadence-auth-loading/?e=1792131045&t=er1MMIdOAYNzo0KDOke6vw)
(owner accepted 2026-10-15; source `design-plans/cad1452-auth-boundary/`).
Local sign-in remains the one-use link (or configured device flow); hosted
sign-in remains the AgenticOS membership/assertion handoff.

Navigation, a same-tab reload, a new tab and a browser restart reuse the
cookie and the browser's saved key; they do not mint a new session or extend
its absolute expiry. Clearing the browser's storage needs a fresh link.
Hosted cookies retain their existing host-only lifetime.
An unanswered verification conceals the admitted workspace and stops its
effects, preserving same-session drafts and credentials for Retry. A
confirmed sign-out, expiry or identity change clears private observations
and rejects stale in-flight responses. A session-required `401` supersedes
older pending verification; a feature's ordinary role-based `403` does not
sign the board session out. Signed-in members pass the read boundary without
operator privileges. Authentication and write authority remain separate.

**`operator` in `/api/meta` (CAD-432, CAD-1193).** A signed-in session says
who you are, not that you are the operator. `GET /api/meta` computes
`operator` only with `?operator=1` (the UI asks once per page load);
without it the field is `null`. With it, `true`/`false` is a proven answer
and `null` means unknown: a dependency (the daemon's `daemon_info` or
`agent_list`) did not answer in budget, and the board fails closed, never
granting the role. A sandbox board therefore answers at all only with a
live daemon on the same state dir, and answers `true` only when the board
process, and the browser that asks, run outside any agent pane or managed
endpoint and the board was not launched by the daemon; a board started from
an agent pane gets a proven `false`.

Private async work owns one operation across response headers, body decoding
and any follow-up request, state adoption or navigation. Pause, caller cancellation or
session reset permanently abandons that operation; re-verification cannot
revive it. A paused draft may be retried explicitly with a fresh operation.
Cancellation uses baseline-compatible signal forwarding, not `AbortSignal.any`.
Already-accepted server mutations are not rolled back by abandoning a client
continuation.

Chat and Wiki uploads abort the underlying transfer on pause. Wiki retains
same-session queued files for explicit **Retry uploads**, never automatic
replay after verification; an identity reset discards those files. Verification
retry restores the previous live control's keyboard focus or returns focus to
the admitted workspace.
Hosted language-preference reads and saves share the same operation lifetime
and typed session-refusal boundary. Local language choices remain browser-only.
Queued agent-history reads retire on pause before acquiring a read slot;
re-verification creates fresh work rather than reviving old cached promises.
Private notification toasts share the admitted workspace's boundary; a pause
clears their room titles/actions and dismissal timers, without discarding drafts.
Notification actions check their originating generation before follow-up reads.
Browser-alert work captures its private lifetime before queue/browser waits and
checks it before consent or remote effects. Signed-out local subscription cleanup
can still finish, but never starts an authenticated request after re-admission.

Private SSE uses authenticated fetch streaming rather than URL-carried tab
keys. The server revalidates the live session every five seconds with a
two-second validation deadline; thread polls add at most two seconds.
Buffered bytes cannot be retracted, and a blocked OS write is not a strict
socket-close deadline. No later private frame is authorized after a failed
recheck. File previews/downloads fetch with the same session proof; temporary
preview URLs are revoked on pause, session reset or unmount, and untrusted
document frames remain sandboxed. Template downloads recreate fresh URLs
from retained results on same-session recovery.

Hosted tabs normally share a WebSocket for live updates. If it is still
connecting after 10 seconds, the board closes the attempt and uses the
existing authenticated HTTP stream, as it does for a refused upgrade.
An open socket is not subject to the connection deadline.

**Remote sign-in without SSH (CAD-777, daemon-owned since CAD-841).**
Device login is configured on the *daemon*, never by the board:
`cadence ui device-login set --issuer <origin> --org <ws-id>
--subject <id>` writes `<state>/operator/device-login.json` through an
operator-proof + operator-secret RPC (`show` prints it, `clear`
removes it; the same pair `--device-login-*` flags on `ui run`/`ui
start` is a thin client over `set` — pushed by the foreground process
before any board spawns, and never persisted to `ui.json`). With a
config resolved, `POST /api/session/device/code`
requests an AgenticOS device grant for exactly that workspace and
answers the user code + verification link plus a pending id; `POST
/api/session/device/poll` exchanges the approval for a session
with the same cookie shape as `/api/session`. The issuer device code
lives only in the board's pending map (bounded, TTL-pruned) and the
`agc_` credential is verified and dropped — neither ever reaches the
browser. The daemon verifies the presented grant live against the
daemon-owned config — read again under the mint lock after the issuer
answer, so a `set`/`clear` landing mid-verify retires the in-flight
sign-in (`device_authority_changed`, 403) — and derives the
subject itself — request fields cannot forge it — then mints only
when that subject is on the config's allowlist; any other verified
workspace member is refused `device_subject_not_allowed` (403 on the
poll route, no cookie). The allowlist names the one or few operators
who sign in remotely — `cadence auth status` prints your subject id
under `principal.subject_id`, and a refusal names the subject it saw.
Sessions minted this way live 12 h idle, 24 h at most, one per
verified subject, operator-mapped to the allowlisted subject only;
agent peers are refused without side effects.
Because the board asks the daemon per request, a `set`/`clear` takes
effect on a running board at once — no restart — and a stopped or
restarted board leaves the config untouched. When device login is
configured, the header's Sign in menu offers
"Sign in with AgenticOS" — it shows the user code and approval link
and polls until the grant settles. Unconfigured boards answer both
routes 404. The login audience
(`read draft`) never enrolls a provider connection; issuing the grant
still needs the issuer's device flag and an approver.

**SSH forwarding fallback.** An SSH-forwarded browser can show
`signed_in: true` while operator decisions fail positive peer proof:
the host may see the forward's client socket without a visible owning
process. When remote device login is configured, prefer that supported
sign-in mode rather than SSH. For SSH setups, an operator may instead
run a separate loopback-only relay from their own host shell (outside
every Cadence agent/pane), then forward the laptop's board port to the
relay:

```sh
# Host: board listens on 127.0.0.1:3193; choose an unused relay port.
setsid -f env -i PATH=/usr/bin:/bin /usr/bin/socat \
  TCP-LISTEN:3194,bind=127.0.0.1,reuseaddr,fork TCP:127.0.0.1:3193
# Laptop: close the old forward before replacing it.
ssh -N -L 3193:127.0.0.1:3194 ubuntu@<board-host>
```

Open `http://cadence-3193.localhost:3193` and sign in with the
browser's own one-time link. The relay must remain loopback-only and
operator-owned; the board still proves the relay peer and requires the
normal operator session. A relay without a session is refused, and
neither the relay nor SSH changes the authorization proof. If positive
peer proof still fails, use the CLI or supported tailnet access instead
of weakening the check.

## Remote access — `ui tailscale`

`cadence ui tailscale start` publishes the board on the tailnet through
`tailscale serve` — the loopback bind never changes, Tailscale's proxy
terminates TLS and forwards to `127.0.0.1:<ui port>`:

```
phone/laptop ── https:<dns>:9450 (tailnet) ──▶ tailscaled
                                                 │ http://127.0.0.1:3010
                                                 ▼
                                            cadence ui
```

`start` checks `tailscale status --json` first and refuses plainly when
tailscale is missing, logged out, not `Running`, or the tailnet has no
HTTPS certs enabled (admin console → DNS → HTTPS Certificates). It then
ensures the `https:<port> → http://127.0.0.1:<ui port>` mapping
idempotently — an identical existing mapping is reused, a *different*
one on the same port is a hard refusal, never overwritten. The tailnet
DNS name (with and without the port) joins the Host allowlist and
`https://<dns>[:port]` the Origin allowlist. `tailscale start` works
whether the board is running or not: it persists the options and
restarts the detached server (brief outage, announced) so the new
allowlists take effect. `ui start --tailscale[=<port>]` is the same
flow for scripts.

`ui tailscale stop` removes only the mapping cadence recorded — checked
against the live serve config, so a foreign mapping on the port is left
alone and named — drops the tailnet options from `ui.json`, and
restarts the board local-only if it was running. Plain `ui stop`
leaves the mapping in place; `ui stop --tailscale-off` is the same
removal without the restart semantics. `funnel` is never invoked —
tailnet-only, no public exposure.

Writers are attributed per request. `Tailscale-User-Login` resolves
the actor to `<login> (tailscale)` — the tracker commit's `Actor:`
trailer names the person who wrote — only for a request **proven** to
come through the `tailscale serve` HTTPS proxy (CAD-336). The HTTPS
proxy is the one path that replaces client-sent `Tailscale-User-*`
headers with the login tailscaled itself resolved; Host and a loopback
peer prove nothing, since any local process can send both. The proof
(`src/tailnet_proof.rs`) runs these checks in order and fails closed
on the first that cannot be read or does not hold:

| Check | Holds when |
|---|---|
| `loopback` | the TCP peer is a loopback address |
| `tailscaled_socket` | tailscaled's LocalAPI socket is at `/run/tailscale/tailscaled.sock` (or `/var/run/…`) and is a socket, not a symlink — its owner is tailscaled's uid |
| `localapi` | the LocalAPI answers `status`, `prefs` and `serve-config` (read-only, over that socket; cached 2 s) |
| `kernel_networking` | `status.TUN` is true. Under userspace networking tailscaled itself dials `127.0.0.1:<port>` for any tailnet peer the ACL lets reach the port — tagged nodes too — so its sockets carry that peer's bytes |
| `not_operator_user` | the board's uid is not tailscaled's `OperatorUser` (`prefs`, the name resolved to a uid; a name that resolves to no user refuses) |
| `operator_latched` | the board's uid was never the operator during this board process's life: read at board startup and at every later read. One sighting, or a failed startup read, refuses tailnet identity until the board restarts |
| `no_tcp_forwarder` | no `TCPForward` handler (`tailscale serve --tcp=N tcp://…`) anywhere in the serve config — background, foreground sessions, services — targets the board's port. A raw forwarder passes the client's headers through untouched |
| `client_socket` | the connection's client socket is listed in `/proc/net/tcp{,6}` |
| `socket_owner` | that socket was created by tailscaled's uid — the table's `uid` column, readable for another user's socket |
| `foreign_uid` | tailscaled's uid is not the board's; otherwise any same-uid process could pose as it |

A request that fails is attributed to its own peer process — the
agent it is tied to, or else nobody: it has no origin, so no session
can be used or opened on it, and without one its writes are refused
(see [Write identity](#write-identity)) — and its identity headers are
never read. A request that is proven but carries **no** `Tailscale-User-Login`
(a Funnel client from the internet, a tagged node) names nobody: its
writes are refused (`403`, `check: "caller_identity"`), never written
as `operator (ui)`. `GET /api/meta` reports `{read_only, actor,
tailnet_proof, tailnet_url, version, build_commit, build_time,
daemon}`: `actor` is the identity this request would write as,
`tailnet_proof` is `null` for a request that is not tailnet-shaped,
else `{"proven": true, "login": true|false}` or `{"proven": false,
"check", "why"}` naming the check that refused. `ui tailscale status`
sends a local forged login and prints the check that ignored it (or
`FORGEABLE` if it resolved).

**The boundary.** Tailnet logins are trusted only when the board's
user is **not** tailscaled's operator user. That user may reconfigure
`tailscale serve` without root, so it — and every process running as
it, agents included — can make tailscaled dial the board at any time:
add a TCP forwarder, open a connection through it, remove the
forwarder, and send forged headers later. No read of the serve config
can see a connection that is already open, so `no_tcp_forwarder` only
catches a standing or accidental forwarder; `not_operator_user` and
`operator_latched` shut the deliberate case out. The latch matters
because the operator can clear itself (`tailscale set --operator=`
needs no root) after opening such a connection: a board that ever saw
its user as operator never trusts a tailnet login again. **After
clearing the operator, restart the board** (`cadence ui stop` then
`cadence ui start`, or `ui tailscale start`, which restarts it) — that
also drops every connection the old process held.

**What is proven**, when every check holds: the connection was opened
by tailscaled (its uid, not the board's), which runs in kernel
networking mode, whose operator user is not the board's user, and whose
serve config — as read at most 2 s earlier — forwards no raw TCP to the
board, and the board's user was not the operator at any point in this
board process's life. Then a process at the board's uid can neither
open such a connection nor make tailscaled open one — **unless it can
become root** (next list).

**What is not proven:**

- **root — including a board user that can gain root.** Where the
  board's user has passwordless sudo (`NOPASSWD`, or membership in a
  group sudo lets run without a password), any same-user process — an
  agent included — can run `sudo tailscale serve --tcp …` and make
  tailscaled connect as root. On such a host tailnet logins are
  **never** trustworthy against same-user processes, whatever the
  checks say. **This host is such a host:** the board user `ubuntu` is
  in the `sudo` group and `sudo -n true` succeeds. Trusting tailnet
  logins needs a board user without passwordless sudo;
- **tailscaled's operator user, if it is another account.** It can
  still make tailscaled dial the board as above; set no operator, or
  one you trust as much as root;
- **Funnel and tagged nodes.** They reach the board through the real
  HTTPS proxy without a login: proven to come through serve, but naming
  nobody — so their writes are refused. Funnel on the board's port
  needs root or the operator user; cadence never enables it;
- **this node itself.** A local process can open the tailnet URL like
  any tailnet client; the proxy then names this node's owner.

The proof also fails closed on a tailscaled whose LocalAPI socket is
elsewhere, that runs as the board's own uid, or whose LocalAPI refuses
the board's user: tailnet logins are then never recorded.

**Keeping tailnet attribution.** A host where `ui tailscale start` ran
without sudo has made the board's user tailscaled's operator
(`tailscale set --operator=$USER`), and every tailnet request is then
refused at `not_operator_user`: no login is recorded, and a tailnet
write falls to the peer-process rule — `403` wherever the daemon's
agent store exists, because tailscaled's socket belongs to another
user (reads still work). To keep tailnet attribution, clear the operator
with `sudo tailscale set --operator=` and **restart the board**
(`operator_latched` refuses until then), on a board user without
passwordless sudo (above). Serve edits then need root:
`sudo tailscale serve --bg --https=<port> http://127.0.0.1:<ui port>`
before `ui tailscale start` (which reuses an identical mapping), and
`sudo tailscale serve --https=<port> off` in place of the removal
`ui tailscale stop` would do.

Threat model in four lines:

1. **Tailnet-only** — `tailscale serve`, never `funnel`; nothing is
   exposed outside your tailnet.
2. **Loopback bind** — the board binds `127.0.0.1`: reachable from the
   tailnet only through tailscaled, and from any local process
   directly.
3. **Host + Origin allowlists** — the tailnet name is the only new
   allowed Host; `https://<dns>:<port>` the only new write Origin.
   Everything else is `421`/`403` exactly as before.
4. **Header trust rule** — `Tailscale-User-*` identity headers count
   only from a peer the checks above prove to be the serve HTTPS
   proxy; from anything else they are ignored.

`--read-only` on `tailscale start` is the browse-only share: every
write route answers `403` with `check: "read_only"` and the SPA hides
quick-add, drag, edit, link/ref, attach and comment controls.

### API — reads

| Route | Returns |
|---|---|
| `GET /api/health` | unsigned: `ok`, `build`, `embedded` only; admitted readers also receive `pm_dir`, `pm_present`, project/issue counts and `daemon`. Unknown credential validation is unavailable, not unsigned success |
| `GET /api/meta` | safe local bootstrap: `read_only`, explicit local `anonymous_reads`, tri-state `signed_in` (`null` means unavailable), `hosted`, `session` (display identity/timestamps or `null`, never credentials), `login_hint`, `device_login`, `tab_signed_out`, `actor`, `tailnet_proof`, `tailnet_url`, serving build/version and daemon build projection. `operator` is a separate tri-state proof requested with `?operator=1`; a signed-in member need not be an operator. Hosted metadata remains session-gated |
| `GET /api/setup[?fresh=1]` | the `/setup` wizard's checks (CAD-327): `cadence setup`'s list run **detect only** — no `apply`, nothing created, started or written; the `ui` check is answered by the serving board. `{checks: [{check, status, detail, fix, group}], master: {providers: [{bin, ready, start, warning}]}, checked_at, detect_only: true}`, `group` one of `environment`/`provider`/`master`. `master.providers` (CAD-448) is the master step's provider choice — every CLI `master start` accepts, each ready one with its exact `master start --provider <bin>` command once the `master` check's own prerequisites are met (the offer then absorbs the check's bare `master start` fix: one command for the action); a host that cannot confine adds `--unconfined` and carries the `UNCONFINED_WARNING` risk text in `warning`, and `master_login` states the same risk. Provider probes follow setup's rules (a version token and an exit code or a file's presence — never their output), each bounded at 5 s. One run is reused for 60 s and concurrent requests share it; `fresh=1` (or `true`) re-runs unless the last run is under 5 s old, and each answer says `ran_now`, `age_ms` and `recheck_in_ms`. **Operator on the host only:** `403` before any probe runs on a read-only board (`check: "read_only"`), for a request through the tailnet (`"tailnet"`, proven or not) and for a non-loopback peer (`"loopback"`) — the payload shows HOME's layout, installed CLIs and their sign-in state, and the daemon's pid and socket. Write methods answer `405` |
| `GET /api/projects` | folders, prefixes, components, declared tags, repos, issue counts |
| `GET /api/issues?project=` | card views: derived status, readiness, `tags`, counts, `rev`, the CAD-405 `work` block (type, milestone, size/weight; stage, progress and health on epics). The `issue ls` filters, combinable (AND across keys): `tag=` (repeat or comma-join — all of), `status=`/`type=`/`milestone=`/`owner=`/`component=`/`priority=`/`epic=<ID>` (repeat or comma-join — any of), `plan=` (`any` or a plan state), `open=1`; `400` on a value that could never match (unknown status/priority, bad tag or id grammar) |
| `GET /api/epics?project=` | epics (`type: epic` or issues with children) — the `issue epic ls --json` payload: `total`, `counts` per status, `done_ratio`, `blocked`, `owners`, `children`, and the CAD-405 `work` block (stage, weighted progress, health — docs/design/WORK-MODEL.md) |
| `GET /api/milestones?project=` | CAD-432: the `cadence milestone ls --json` rows — per (project, milestone): `title`/`exit` from `PROJECT.md`, `configured`, size-weighted `progress` over its work items, `health` (the worst of its epics', at risk too on a blocked loose item) with `reasons`, its `epics` and loose `issues`; `400` on a bad key |
| `GET /api/issues/:id` | the drawer payload: frontmatter, body, links both ways, refs, files, comments, notes chain, merged activity |
| `GET /api/issues/:id/file` | raw `issue.md`, `text/markdown` |
| `GET /api/issues/:id/activity` | the merged activity stream only |
| `GET /api/issues/:id/history?limit=N` | parsed git history for the issue — same entries as `issue log` (default limit 50, `400` on a bad limit); an epic's stage move is a `stage` entry with `from`, `to` and `note`, a plan decision a `plan` entry (CAD-432) |
| `GET /api/issues/:id/artifacts/:name` | one artifact file — inline for a small safe list (`text/plain` for md/txt/logs/code, images), **`Content-Disposition: attachment` for everything else, always for html/svg/xml/js/pdf**. Every artifact response carries `Content-Security-Policy: sandbox; default-src 'none'` and `Cache-Control: no-store`; names must satisfy the write grammar (no `/`, no leading dot); symlinks → `404` |
| `GET /api/agents` | worker agent rows enriched with the exact task/issue binding (`agent.tasks` × `jobs.issue_id`) + running/queued/fenced/parked totals and `by_issue` for card strips; `endpoint_kind: inbox` mailboxes are counted separately under `inboxes`; `daemon:"unreachable"` when the socket is down; `profiles` (CAD-1989) lists the Settings > Agents profiles as `{id, alias, role, team_role, catalogue, look, job, model, runtimes}` (`job` is the operator's: the board's shared payload always carries `null`, and the daemon returns it only to a proven operator), `runtimes` being the aliases registered with `--profile <id>` (empty means "Idle · no runtime") |
| `POST /api/agent-profiles` | `{alias, catalogue, job?, model?}` — CAD-1989: a hire saves a Settings > Agents profile from the catalogue role and nothing else: no runtime row, no home directory, no launch. `job` is sent only when edited (else the role's instructions); `model` is `inherit` unless one registered model is chosen (an explicit model stays strict). Operator only over the daemon's `agent_profile_create`; `409 alias_taken` when a profile or a runtime has the alias. A runtime attaches later with `cadence join <group> <provider> --profile <id>` and `cadence agent context <id>` reads the profile (the operator, or the agent whose own runtime is registered against it; anyone else is refused). The alias grammar is lowercase letters, digits and dashes, starting with a letter or digit; a runtime cannot take an alias a profile holds. The job is readable by the operator and a runtime registered against the profile; a group-root agent that registers a member against a profile also reads it (its `join` needs it for the briefing) | `201 {profile}` |
| `GET /api/agents/:alias` | the agent drawer: `agent_show` + last 20 events + `tasks`/`on` bindings + `recovery`/`resume` commands; `404` on unknown alias, `400` on alias grammar |
| `GET /api/memories?project=&status=&type=&component=&path=` | memory cards from projects readable by the caller — same filters as `memory ls`; `memory_errors` includes load failures only for readable projects |
| `GET /api/memories/:project/:slug` | one readable memory: frontmatter, body and evidence analysis; Wiki citations use the proven board caller's access. An unattributed or refused caller is refused rather than treated as anonymous; inaccessible and unknown memories share a generic `404`, `400` on grammar |
| `GET /api/overview` | the Home rail and Apps payload: `needs_me`, `drift`, `projects`, `github`, `daemon`, `generated_at` — same shape as `cadence overview --json` |
| `GET /api/stream` | server-sent events — `event: issues` on tracker change, `event: jobs`/`event: agents`/`event: monitoring` on daemon state change; each frame's data names the board resources it invalidates (`{"resources":["agents","issue","overview"]}`); `: ping` immediately and every 15 s of silence; `405` on HEAD; deltas only (baselines at connect) |
| `GET /api/threads/<alias>?after=&limit=` | one page of the agent's durable chat (CAD-319) over the daemon's `thread_read`: `{thread, entries, cursor}`; `?tail=1` (the newest page) or `?before=<seq>` read backwards and add `more_before` (CAD-328; `400` combined with `after`); `404` unknown alias, `501` a daemon without threads. Any admitted board reader can read agent threads, as with `/api/agents/<alias>`; private local/hosted admission happens first. A live turn token quoted in thread prose is only redacted at `export` |
| `GET /api/threads/<alias>/stream` | server-sent events — one `event: entry` frame per thread entry with `id: <seq>`; resumes after `Last-Event-ID` (else `?after=`); `: ping` on each idle poll; closes when a daemon poll fails or session admission is lost; the authenticated UI reconnects from the last event ID; `405` on HEAD |
| `GET /api/master/summary?since=<epoch secs>` | "since you left" (CAD-328) over the daemon's `master_summary` (CAD-339), never posted to the thread: plans proposed and decided, tickets moved, reports, open questions, `routing_backlog`; `400` without a numeric `since`, `501 unsupported_daemon` on a daemon without the master, `503` daemon down |

Memory evidence receipts include two deliberately bounded fixtures. A body line
`contradicts: <slug>` marks a same-project, same-scope contradiction. The
overfit fixture flags a fact line shaped `<environment> cron = <comma-separated
minutes> was broken` as an incident-specific answer; citations and the Why/How
sections are not searched for this pattern. It does not detect other overfit or
establish semantic truth. Citation-derived receipt text and errors redact
credential-shaped values, including warn-only and operator-allowlisted matches.
If analysis fails, the `unknown` receipt retains the candidate and condition
identifiers and reports the checks as incomplete with a sanitized error.
A `pass` means only the receipt's listed mechanical checks passed; it is not a
review, verification authorization, or finalization.

### API — writes

Native board issue writes go through `issue::write` — the same functions
the native CLI runs — so its API is a second front door, not a second writer.
Memory authority is separate: browser HTTP has no native socket/PTY identity
and is refused after the normal write guards. A successful native issue call
records a Git commit whose subject carries the actor:
`CAD-16: set status=review (operator (ui))`.

| Route | Body | Returns |
|---|---|---|
| `POST /api/session` | `{nonce}` — a `ui login` link's fragment; answers `{session_key}` for the page. Write guards apply, the Host must be this board's own name (or the proven tailnet) and `Origin` this request's own; the link must be for this origin. The peer is attributed first: an agent, or a peer the board cannot attribute (its socket already closed), spends the link and gets nothing (`session_from_agent` / `caller_identity`); so does a board whose own daemon connection is an agent's (the daemon checks) | `200 {session_key}` + `Set-Cookie`; `403 login_link` naming `already_used`, `expired`, `wrong_origin` or `unknown`; `403 session_origin` on any other Host |
| `POST /api/session/logout` | `{}` | `204`, the presenting session ended and its cookie cleared |
| `POST /api/issues` | `{project, title, priority?, owner?, component?, tags?, parent?, blocked_by?, body?}` | `201` |
| `POST /api/reports` | `{kind: question\|feedback\|idea\|bug, project, title, priority?, body?}` — file a report through the canonical intake path (CAD-140): ideas land on `project`, every other kind routes to the `cadence` project server-side; secret-shaped bodies refuse `400` | `201` with `{issue, card, report}` |
| `POST /api/ideas/:id/decide` | `{action: approve\|reject\|park, reason?, park_until?, expect_rev}` (CAD-140) — the operator's idea decision, bound to the shown revision (REQUIRED; a moved issue is `409 stale_view`) and attributed to the deciding actor (`request_actor`) on the recorded object | `200` with the decision |
| `PATCH /api/issues/:id` | `{status?, priority?, owner?, component?, tags?, title?, body?, if_rev?}` — `""` clears owner/component; `tags` replaces the list (`[]` clears) under the CLI's validation; `body` replaces the markdown only | `200` |
| `POST /api/issues/:id/links` | `{type: blocked_by\|relates\|parent\|duplicate_of, target, if_rev?}` | `200` |
| `DELETE /api/issues/:id/links` | same shape | `200` |
| `POST /api/issues/:id/refs` | `{kind, url\|path, label?, if_rev?}` — exactly one of url/path | `200` |
| `POST /api/issues/:id/comments` | `{body, if_rev?}` — author is the derived caller (`operator`, or a pane's alias), kind `ui`, markdown stored verbatim | `200` |
| `POST /api/issues/:id/artifacts?name=<base>` | raw bytes, create-only | `200` |
| `POST /api/memories/:project/:slug/accept` | `{body?}` — guarded route shape, then refused because HTTP cannot prove a native agent endpoint; body edits are never accepted | `400` with an actionable refusal |
| `POST /api/memories/:project/:slug/reject` | `{}` — refused for the same missing native endpoint proof | `400` with an actionable refusal |
| `POST /api/plans/:epic/approve` | `{}` — the operator approves a proposed plan (CAD-328) over the daemon's operator-only `plan_approve` (CAD-360): the plan's backlog tickets move to ready in one commit. Read-only, the write guards and caller attribution run first; a caller attributed to an agent gets `403 operator_only`. No identity field is read (`deny_unknown_fields`); and the board runs CAD-276's positive operator proof on its own TCP peer (`crate::peer::tcp_peer_operator_proof`: no pane or managed provider on its ancestry, not a descendant of the daemon process, no agent environment, session leader on its ancestry — a `tailscale serve` request proven by CAD-336 passes as its login), refusing `403 operator_proof` before anything is written; the daemon then checks the board's own connection again | `200` with the decision; `409` already decided; `404` unknown epic; `501` a daemon without plans |
| `POST /api/plans/:epic/reject` | `{reason}` — same path and refusals; a missing or blank reason is `400 reason_required` before the daemon is asked | same |
| `POST /api/delivery/:id/merge` | `{"sha"}` (REQUIRED) — the operator's merge approval on a ticket the worker loop PASSed (CAD-431, CAD-140): the same write path, `403 operator_only` for an agent and `403 operator_proof` without positive operator proof, before anything runs. The board relays the daemon's approve-and-land transaction and shells no `gh` itself: the daemon re-reads the PR, voids a moved head (`409 head_moved`, nothing recorded), records the approval object carrying the head SHA and the deciding actor (`request_actor` — the tailnet login, `operator (ui)` on loopback), and enqueues pinned to it. A missing head is `400 sha_required` | `200` with the loop record plus `approval_id`/`approved_by`; `409 head_moved`; `400` not ready (no PASS, CI not green, PR not open) |
| `POST /api/delivery/:id/decline` | `{reason}` — same path and refusals; relays the daemon's operator-only `delivery_decline`; a blank reason is `400 reason_required` | `200` with the loop record |
| `POST /api/epics/:epic/stage` | `{stage, note?}` — CAD-432: move an epic's stage over the daemon's `epic_stage` (CAD-405); the board never writes the tracker for it. The relay runs on the board's own connection, which the daemon attributes to the operator, so **every** board move needs the operator, not only moves into an `operator_stages` stage: read-only, the write guards, `403 operator_only` for an agent-attributed caller and `403 operator_proof` for a peer without the positive proof — the plan routes' path — before anything is written; no identity field is read (`deny_unknown_fields`). The relay sets `operator_decision: true`, and the daemon then requires the operator on the board's connection for any target, so a board an agent started is refused too (`403 operator_proof`) instead of landing the move as that agent's. Agents move stages with `cadence issue epic stage` over their own connection. The daemon's rules still apply: one step forward, any step back to the floor | `200` `{epic, from, to, forward, needs_operator, by, at, …}`; `400` a skip or unknown stage; `409` already there; `404` unknown epic |
| `POST /api/issues/:id/answers` | `{question, text}` — the operator's answer (CAD-328) to the open question report `question` on `:id`: an `answer` task report (CAD-341) authored `operator`, never from the request or the board's environment; `403 operator_only` for an agent caller and `403 operator_proof` for a peer that is not provably the operator (same proof as the plan routes); `400` when `question` is not a question report on the ticket or `text` is blank. Then the daemon's `answer_route` (CAD-447) queues one message to the question's author with the answer and the report path — the reply's `route` says whether it was sent (`undeliverable` when the asker is gone; the answer stands either way) — and a best-effort `reports_changed` so the master's report router (CAD-339) picks it up at once | `201` `{issue, card, warnings, route}` |
| `POST /api/threads/:alias/messages` | `{text, message?, expected_recipient_uid?}` — the operator's chat message (CAD-319): starts the thread on first use and queues `text` to the agent like `cadence send`. `expected_recipient_uid` (CAD-1591) is an optional identity constraint, never authority: a nonempty uid the daemon's enqueue transaction compares to the recipient's current uid — a mismatch refuses before any message or thread side effect, and an omitted field keeps the ordinary path. Refused `403 caller_agent` when the caller is attributed to an agent (pane or managed endpoint tool process); the daemon refuses agent connections again. Tied to no agent is the operator by default, not positive proof (CAD-313) | `200` with the send receipt and `thread` |
| `POST /api/master/identity` | `{expected_revision, name?, tone?, look?}` — at least one of name/tone/look; operator session and positive native operator proof, no actor/alias selectors. The opaque revision covers the protected identity files and effective avatar; a stale editor is refused before mutation. `look` uses the existing eleven-slug avatar catalogue | `{identity: {name, tone, look, revision}, applies: "next_turn"}`; the actor includes committed identity in its next model turn, including after a provider session reset |

Success bodies are `{issue, card, warnings}` — the fresh payloads, so
the UI needs no second fetch. `warnings` notes a `ready`/`doing`/`review`
status that still has open blockers (usable, just flagged). Conflicts
are `409` with `conflict: if_rev | status_derived | exists` plus the
current card; a `job`-, `notes`- or `rollup`-derived status refuses
`status` writes with the reason. `if_rev` is the `rev` field — a hash of
`issue.md` — for optimistic concurrency; a stale one returns `409` and
the current rev. Unknown JSON fields are rejected
(`deny_unknown_fields`); JSON bodies cap at 256 KiB, artifact uploads at
`artifact_max_bytes` (1 MiB) enforced while reading — the body is never
fully buffered first.

### Write identity

**Who is trusted as the operator (CAD-313, CAD-428).** Exactly one
kind of request: one that presents a live **operator session** — the
cookie a `cadence ui login` link was exchanged for AND the page's
session key in `X-Cadence-Session` (either alone is no session) — on the origin it
was issued for (loopback on the board's own `cadence-<port>.localhost`
name, or the proven `tailscale serve` proxy), with `Origin` equal to
its own scheme and Host, from a peer tied to no agent (or another
uid's proxy whose socket is still open). Every write is admitted by
its class in `src/ui/operator.rs`'s `WRITE_ROUTES` before any handler
runs: agent-allowed (issue writes, monitor acks) takes the session or
the one agent the peer is tied to; operator-only (plan approve/reject,
answers, delivery merge/decline, model defaults, thread messages, epic
stage moves, and every write route not listed) takes the session and
then positive process proof on the HTTP peer (`operator_proof`, as the
daemon does for its own operator verbs). `/api/meta?operator=1`
(CAD-432) reports exactly that check, plus the proof on the board
process itself. Nothing else is the operator:
not a loopback peer, not a relay — nginx, the gateway vhost, `socat`,
an agent's own proxy: the board sees the relay, never who is behind it
— not a Host, not a `Tailscale-User-*` or `X-Forwarded-*` header, and
not the absence of a pane tie. Without a session such a request is
refused, `403`, `check: "operator_session_required"`, and nothing is
written.

| Session | Peer | Result |
|---|---|---|
| live | tied to an agent | refused `session_from_agent`; the session is revoked and the daemon records `operator_session_from_agent` |
| live | the proven `tailscale serve` proxy | the operator, as `<login> (tailscale)` (a proven request with no login is refused) |
| live | tied to no agent, or unattributable with its client socket still open and another uid's (sshd, tailscaled) | the operator, `operator (ui)` |
| live | unattributable otherwise — its socket already closed (a sender that hung up at once to escape attribution) or this uid's with no visible owner | refused `caller_identity`; nothing is written |
| none | tied to an agent | that agent — on agent-allowed routes (issue writes, monitor acks) only |
| none | tied to no agent, a relay, or the proxy | refused `operator_session_required` |
| none | unattributable | refused `caller_identity` |

A cookie-bearing write without `Origin`, or with any `Origin` but its
own, is refused (`check: "origin"`). A session opened on loopback is no
session on the tailnet and the reverse, and a session on
`cadence-<port>.localhost` is no session on `127.0.0.1` or any other
Host. The accepted residual (ADR 0004 §1.3, phase 2 under CAD-280):
any same-uid process that passes `operator_proof` and reads the
operator secret can mint its own link. A process cadence did not
launch — an agent CLI the operator started by hand, outside every
pane cadence registered — passes the proof with no evasion at all; an
agent's `setsid -f` child with a scrubbed env and stdio passes by
evasion. No test pins the second.

Agent attribution — which agent a request without a session writes
as — is unchanged:

The cross-site guards below stop browsers, not local processes: any
process with a shell can send `X-Cadence-Board: 1` and a board Origin.
So every write — issue routes, monitor acks and model defaults —
derives its caller from the same shared module as the daemon's
pane-attention verbs (`agent answer`; `src/peer.rs`, CAD-254,
CAD-263), never from anything the request says:

1. The TCP peer's process: the connection's client-side socket in
   `/proc/net/tcp{,6}` gives an inode; every process holding
   `socket:[inode]` in `/proc/<pid>/fd` is a peer.
2. Each peer is matched against the daemon's live registered panes
   (`agent_list`: `pty` endpoints with a pid and generation). A peer
   is that pane's agent when either **process signal** holds:
   - the pane pid is on the peer's `/proc` ancestry — the only
     unforgeable signal: a process can leave a pane's ancestry but
     never join another's;
   - one of the peer's stdio fds (0–2) is the pane's pts — a `setsid`
     or double-forked child of a pane keeps its stdio, so it stays
     attributed after the detach. This tie is **caller-choosable**:
     any same-user process can open another pane's `/dev/pts/N` onto
     its stdio (see the residual below).

3. Each peer is also matched against the daemon's live **managed
   endpoints** (`agent_list`: a `claude` or `codex` `managed` /
   `managed-ws` endpoint with a pid — the provider process the daemon
   launched, CAD-335). A peer is that endpoint's agent when the
   provider pid is on its `/proc` ancestry: a headless `claude -p`
   running its Bash tool, or a codex app-server's shell, that curls the
   board writes as that agent. Ancestry is the only managed signal —
   the provider's stdio is pipes and log files the daemon holds, so
   there is no pty to tie. The pid is the row's live pid: the daemon
   clears it when the endpoint closes, stops or errors.

   Both kinds of row count only while the start time the daemon
   recorded with the pid (`pid_start`, CAD-385) matches the live
   process: a row whose pid was reused ties nothing, and a tie to a row
   with no recorded start (an older daemon's list) refuses the write,
   naming the remedy.

   The pane's `CADENCE_ALIAS` in the peer's environment is **not** a
   board signal on its own: any process can export it, so
   `CADENCE_ALIAS=B curl …` from a pane-less process is never agent B
   (and, holding no session, is refused). (`agent answer` does consult it,
   only to *refuse* a caller tied to the target pane and to label its
   audit stamp — there it can narrow, never authorize.)

| Peer | Writes as |
|---|---|
| tied to exactly one registered pane, or descends from exactly one live managed endpoint's provider | that agent's alias — commit subject, `Actor:` trailer, comment author, ack `by`; never `operator`. A model-defaults write is refused (`403`, `check: "operator_only"`): the board relays it over its own daemon connection, which the daemon's operator gate sees instead of the caller (CAD-337) |
| walks cleanly and is tied to no agent (the operator's browser, an ssh tunnel, the loopback gateway, the tailnet `socat` relay, a detached agent child) | `operator (ui)` **with the operator's session**; refused `operator_session_required` without one |
| proven `tailscale serve` proxy (see Remote access) | `<login> (tailscale)` with a session; refused without one |
| cannot be attributed — socket owned by another user's process, ancestry unreadable, tied to several agents, or a store exists but the daemon cannot list its agents | refused: `403`, `check: "caller_identity"`, naming why |

**"Tied to no agent" is not proof of the operator** — it is the
absence of every signal above, and since CAD-313 it is never enough:
the operator's own peer (a browser behind a relay or an ssh tunnel)
carries no signal either, so the operator proves itself by possession
of the session instead.

No `cadence.sqlite3` in the state dir means no agent was ever
registered, so there is provably no pane or managed endpoint — writes
still need the session, and the daemon (the session authority) must be
up for any operator write.
A different host (non-loopback peer with no local client socket) is
never a pane here. Reads are unchanged.

The limit: attribution follows the process that holds the TCP
connection and the process signals it carries. A same-user relay a pane
can reach but that carries neither is attributed to no agent — which,
since CAD-313, means refused unless the request carries the operator's
session:

- **the loopback gateway** (nginx or any long-lived proxy the operator
  started): its worker holds the connection, descends from no pane,
  carries no pane's `CADENCE_ALIAS` and holds no pane pty — refused
  without a session (CAD-428), `operator (ui)` with one;
- **an ssh tunnel** (`ssh -L` from a pane back to this host): the
  board's peer is the host's `sshd` session process — the same;
- **a detach with redirected stdio** (`setsid -f … </dev/null
  >/dev/null 2>&1`): no ancestry and no pane pty — refused without a
  session, whatever `CADENCE_ALIAS` it still carries;
- **a detached or orphaned managed-endpoint process**: a managed
  provider's `setsid -f` or double-forked descendant leaves the
  provider's ancestry, and a managed endpoint has no pty to fall back
  on — refused without a session. A managed endpoint whose pid is not
  recorded (the launch has not finished) matches nothing either; a
  recycled provider pid could attribute an unrelated process *to* that
  agent (a narrowing, never operator).

- **a borrowed pane pty** (accepted residual, CAD-276): a same-user
  process on no pane's ancestry that opens a registered pane's
  `/dev/pts/N` onto its stdio is attributed as *that pane's* agent —
  lateral authorship forgery between agents, with no operator
  privilege. The pty tie was kept because dropping it would have sent a
  `setsid` child of a pane back to `operator (ui)`; since CAD-313 that
  child is refused instead, and CAD-280 re-decides the tie. The residual is
  documented in `src/peer.rs`; the former `tests/board.rs` pin was retired
  with CAD-1073, so no current test flips it deliberately.

Same-user is not a hostile isolation boundary. The operator session
closes the ambient default (a local caller tied to no agent, and every
relay, used to be `operator (ui)`); it does not stop a same-uid process
that deliberately steals the secret and evades `operator_proof` — ADR
0004 phase 2 (CAD-280) makes the secret unreadable to agents.

### Security posture

Private reads require the session above; unsigned local browsing requires
the explicit `--allow-anonymous-reads` policy and never applies to hosted
boards. Safe bootstrap, liveness/build probes and existing one-use capability
routes are exceptions, not blanket read access. Operator authority remains
a separate proof. The write path also adds four cross-site guards, checked
in order before any body is read or writer runs; refusals name the check in
`403` JSON:

1. **Route + method.** Writes are `POST`/`PATCH`/`DELETE` on known
   shapes only; a known shape with the wrong method is `405`, anything
   else `404`.
2. **Exact content type.** JSON routes require exactly
   `application/json`; the artifact route requires exactly
   `application/octet-stream`. A cross-site HTML form can only send
   "simple" types (`text/plain`, `x-www-form-urlencoded`, `multipart`)
   — all refused here.
3. **`X-Cadence-Board: 1`.** A custom header a cross-site request
   cannot send without a CORS preflight — and this server never
   answers a preflight: `OPTIONS` is `405` and no response ever carries
   `Access-Control-*`.
4. **Origin / fetch metadata.** If `Origin` is present it must be one
   of the allowlisted board origins (the `Host` allowlist over http);
   if `Sec-Fetch-Site` is present it must be `same-origin`.

A `--read-only` board short-circuits even earlier: every write route
answers `403` (`check: "read_only"`) before the content-type check.

Then the I1 containment still holds:

- loopback bind only (`127.0.0.1`); `Host` allowlist → `421`
- issue ids must match `<PREFIX>-<n>` before any filesystem use → `400`;
  artifact names match the same `[A-Za-z0-9._-]` basename grammar
- static paths canonicalize inside `--dist` → traversal `400`
- symlinks are never followed: a linked project/issue folder, `issue.md`,
  comment, artifact file or `artifacts/` dir is invisible to reads, an
  error in `lint`, and refused by writes
- every response carries `X-Content-Type-Options: nosniff` and
  `Referrer-Policy: no-referrer`; HTML gets `default-src 'self'` CSP;
  artifact bodies get `sandbox; default-src 'none'` and only the safe
  allowlist renders inline — html/svg/xml/js/pdf always download
- artifact reads serve regular files only, never follow `..`, and a
  symlinked artifact is `404`
- no arbitrary file read, no command execution, no git/PR/dispatch
  endpoints — that list must not grow without auth

The honest limit: anyone who can open `http://127.0.0.1:3010` from this
machine — a local process, or a browser tab on an allowed origin — can
write the tracker; a process tied to a pane writes as that agent
(see [Write identity](#write-identity)). That is the threat model: a private repo on a
single-operator host, loopback plus the guards above. Auth is deferred
to I3+.

## Overview — needs-me + deploy drift

Home's rail answers what is waiting for the viewer. The former `/overview`
page is retired; Home and Apps still use `GET /api/overview`, which derives
its payload at read time. `cadence overview [--json] [--watch <secs>]` renders
the same data as a terminal list.

**Needs me** — one row per subject, ranked by urgency then age, each with
`{kind, title, age, project, link, command, audience, audience_reason}`.
Plan, question, merge-decision, unattended-hold and master-permission rows may also carry
display-only `short_title` (about 50 characters) and `why` (one sentence),
sanitized server-side and omitted when the source is empty or reads as a
command (the word `cadence` anywhere, a backtick, `${` or `$(`); nothing reads them back
(CAD-1219). A pending master-permission row's `short_title` is its
sanitized reason and `why` appears only once the request is decided; plan
and merge rows carry no `why` (only `short_title` where they have one); a
question whose summary is refused uses its body. The board never shows
agent text as a title on its own, and shows a permission's whole reason
(`permission.reason`) as text to read before Allow (CAD-1293).
*Class* is where a kind starts; *Owner* is who must act on it:

| Rank | Kind | Class | Owner | Command |
|---|---|---|---|---|
| 10 | `merge` — open PR with `qa-verdict=success` and green checks | team | the issue owner (`cadence/<id>-…` head branch) | `gh pr merge <n> --repo <slug> --squash --admin --match-head-commit <sha>` |
| 17 | `unattended_held` — bounded workflow work cannot safely continue | operator | operator; Details contain the reason and next inspection step | `cadence delivery ls` |
| 20 | `approval` — a brokered permission request is open | operator | — | `cadence agent respond <a> --request <h> --decision accept` (provider input requests: `--answers-file <f>`) |
| 20 | `idea_plan` — an idea in `review` tagged `plan-ready` (CAD-139). A `parked` or `idea-stale` review does not raise `review_no_pr` | operator | — | `cadence idea decide <id> approve` |
| 20 | `idea_duplicate` — a backlog idea linked `duplicate_of` another open issue | operator | — | `cadence issue show <id>` |
| 20 | `approval_menu` — a sampled pty approval menu | team | the agent's PM (`params.upstream`) | `cadence agent answer <a> <choice>` |
| 30 | `fenced` — agent in `attention` | operator | — (only the operator may unfence or reconcile, CAD-374; the PM escalates) | `cadence agent unfence <a>` |
| 40 | `stalled` — turn silent past the fence threshold | team | the agent's PM | `cadence agent show <a>` |
| 40 | `silent_end` — turn ended at an idle pane, never reported | team | the agent's PM | `cadence send <a> --nudge --text "finish and report …"` (a nudge owns no turn, so it pastes past the unreported one; `cadence agent attach <a>` is the manual alternative — CAD-250) |
| 40 | `awaiting_report` — a delivered pty turn still owes its report while other turns queue behind it (CAD-250) | team | the agent's PM | `cadence agent show <a>` |
| 50 | `drift` — merged commits not running while every pane is idle | dependency | — | `cadence daemon restart --when-idle --ui` |
| 60 | `pr_no_verdict` — open PR with no `qa-verdict` status | team | the issue owner | `gh pr view <n> --repo <slug>` |
| 70 | `review_no_pr` — issue in `review` with no open `pr` ref and no `cadence/<id>-…` PR branch | team | the issue owner | `cadence issue show <id>` |
| 80 | `blocked_ready` — every `blocked_by` target is `done` | team | the issue owner | `cadence issue set <id> status=ready` |
| 82 | `backlog_stale` — a `backlog`/`ready` leaf the groom pass flagged `needs-triage` (its `paths:` moved under it, a covering ticket closed in its window, or its `blocked_by` closed but it never advanced) | team | the issue owner | `cadence issue show <id>` |
| 85 | `intake` — an untriaged `cadence report` | team | the issue owner | `cadence report show <id>` |
| 86 | `intake_relay` — a report the intake consumer could not publish or hand to the PM (quota, stopped PM, retry, still queued) | team | the configured relay PM alias | `cadence intake status <project>` |
| 90 | `ci_red` — the newest default-branch SHA with a `ci.yml` verdict failed (`failure`, `timed_out`, `startup_failure`); pending and cancelled SHAs neither raise nor clear it | team | none | `gh run view <run> --repo <slug>` |
| 92 | `ci_unverified` — a default-branch SHA whose `ci.yml` push run was cancelled (or never ran) and no later SHA's own run has passed; clears once one does, while the SHA keeps its label | team | none | `gh run rerun <run> --repo <slug>` (cancelled), else `gh run list --repo <slug> --workflow ci.yml --branch <branch>` |
| 95 | `inbox_stale` — a mailbox past its unread threshold with no recent read | team | the inbox owner (group root, else `operator`) | `cadence inbox <a>` |
| 100 | `inbox_unread` — unread messages on an `inbox` endpoint | info | — | `cadence inbox <a>` |
| 110 | `tracker_behind` — tracker repo behind `@{upstream}` | info | — | `cadence issue sync` |

**Audience** (CAD-253) — `cadence overview` resolves who each row is
for and both the CLI and the board only render it: "Needs your
decision" is `audience: operator`, "Team handling" is `team`, then
`dependency` and `info`. A team-class row escalates to `operator` when
no live owner can act on it — `audience_reason` says why:

| `audience_reason` | When |
|---|---|
| `no owner` | the row names no owner (a root agent, an unowned issue, CI) |
| `owner is the operator` | the owner is `operator` |
| `owner <a> is absent` | no registered agent has that alias |
| `owner <a> is dead` / `is fenced` / `is stopped` | `agent_list` says so (`dead`, state `attention`, state `stopped`) |
| `owner <a> has no inbox consumer` | the owner is a mailbox with a stale inbox |
| `owner <a> unknown — daemon unreachable` | liveness cannot be read |
| `unhandled <n>m` | the owner is live but the row's condition has stood past 60 minutes (`ESCALATE_AFTER_SECS`), counted from `since` |

A team row with a live owner inside the hour reads `owner <a> can act`;
operator-class rows read `operator decision`; `dependency` and `info`
rows never escalate and carry no reason. A merged row takes its most
urgent cause's audience (each entry in `causes` keeps its own
`audience` and `since`). "Needs your decision" always shows, reading
"Nothing needs your decision" when no row is the operator's.

The unhandled clock is `since` — epoch seconds when the row's
*condition* began, never its subject's age (an issue created a month
ago that entered review ten minutes ago has been unhandled ten
minutes):

| Kind | `since` |
|---|---|
| `intake_relay` | the relay receipt or comment action `updated_at` |
| `review_no_pr`, `intake` | when the issue entered its effective status: a file status is the tracker's last commit changing the `status:` line (read from the tracker's line-time cache in its git dir, keyed by HEAD: an unmoved HEAD reads the file, a fast-forward walks only the new commits, any other move walks the whole history again — 3 s budget per build; past it, rows get no clock and one `degraded` note); a notes status is the deriving note's time; a rollup or job status has none |
| `blocked_ready` | the newest of its blockers' status clocks (when the last one reached done) |
| `fenced` | the earliest `completed` of the agent's `unknown` messages; a fence without one (a disconnect while idle, a restart mismatch) uses the row's `updated` — every write that enters `attention` stamps it, so it is a lower bound on time fenced |
| `stalled` / `silent_end` | `now − silent_secs` / `now − ended_secs` from the daemon's stall view |
| `awaiting_report` | `now − awaiting_report.since_secs` — delivery, or the latest ack |
| `inbox_stale` | `now − oldest_unread_age_secs` |
| `merge` | the latest check completion or status post on the head's rollup (merge-ready since) |
| `pr_no_verdict` | the earliest check start on the head's rollup — a head with no checks has none |
| `ci_red`, `ci_unverified` | the classified SHA's run `created_at` |
| `approval_menu`, and anything else | none |

A row whose `since` is null escalates only when its owner cannot act,
and its reason never says `unhandled`. `age` is unchanged — it still
orders rows inside a rank.

An unattended hold and a worker fence coalesce only when the native queue proves
the same owned unknown or failed turn. The held turn determines the project;
the worker's registered cwd may belong to another project. The fenced recovery
row stays primary and retains both causes; unrelated fences remain visible.
A failed provider turn is not an unknown outcome that can be reconciled as
completed. Acknowledging either observation does not resolve its underlying
condition.

Both CI rows share one subject, `ci:<slug>@<branch>`, so a red and
unverified main is one row with two causes. They come from the
branch's `ci.yml` push runs (`actions/workflows/ci.yml/runs`), never
the legacy commit-status API — Actions writes check runs, so that API
reads `pending, total_count: 0` on a red main. Each of the last 20
first-parent SHAs (`git log --first-parent` in the declared clone,
local refs only) is `passed`, `failed`, `pending`, `cancelled` or
`missing`, judged only by its own run: another workflow (Handover), a
later SHA or an absent run never makes a SHA `passed`. A cancelled or
missing SHA shows `covered by <sha>` once a later SHA's own run passes.
The payload carries the classification as `main_ci[]`; a repo without a
`ci.yml` workflow has no block.

GitHub data (open PRs, default-branch CI runs) comes from `gh` behind a
60-second default cache in the state dir (`overview-gh.json`, keyed by the
slug set, written temp-then-rename); an outage serves the last good
body as `github.state: "stale"` — or `"unavailable"` when there is no
good body — and the screen still renders. Daemon-dependent rows
(approvals, fenced, stalled, inbox, drift) vanish when the socket is
down, reported as `daemon.reachable: false`. Reachability is the
`health` RPC — a daemon that predates `daemon_info` stays reachable
(its agent rows appear) while drift reports the build as unknown.

The board/CLI process can set `CADENCE_OVERVIEW_GH_CACHE_SECS` to 60–3600
seconds; unset, invalid or out-of-range values use 60. For example, 300
allows five-minute display freshness and reduces periodic refresh frequency
by 80% compared with 60, assuming continuous reads and successful fetches.
This is a scheduling calculation, not a measured daemon CPU improvement.
Set it on every board/CLI reader sharing that cache: a reader with a shorter
interval can still refresh it sooner. Existing `as_of` timestamps and
stale/unavailable states retain their meaning. Repository selection comes
from the tracker's deduplicated GitHub project remotes.
`cadence session` shares the cache but keeps its existing 60-second bound.

Overview GitHub reads run in the board/CLI process and write this JSON
cache, not the daemon's SQLite store. The board's delivery sync has its
own 60-second default, page-view budget and failure backoff; this setting
does not change it or the reviewed-head merge guards (CAD-446).

Recurring `agent_list` board summaries fetch running message rows and count
historical parked deliveries in SQL, rather than decoding completed bodies
and results every tick. The parked count still examines historical results;
it is not constant-time. Overview probes pass `active_only: true` to
`agent_show`, keeping queued/submitting/running messages and unresolved
unknowns for fence evidence; `cadence self` sends the same field, so it
reads no history. A request with neither `limit` nor `since` keeps full
current-agent history, which the board drawer and every in-process caller
rely on (CAD-879). `cadence agent show` is the bounded path: it sends
`limit` (default 20) and the daemon returns the newest `limit` finished
messages plus every unfinished one, with `messages_omitted` counting what
was left out; `--since <message id|unix ts>` adds a lower bound, `--limit N`
changes the window (`--since` without `--limit` drops the default 20-message
window and lists everything after that point), and `--all` sends neither
field. `messages_omitted` appears only on a `limit`/`since` read. A `limit`
that is present but not a non-negative integer is rejected. Absence of the
fields means today's behaviour, so an older client is unaffected. Both
variants retain turn-token redaction; reads do not unfence, resume or launch
an agent. The `start: skipping fenced agent` log is a
daemon-start observation, not a periodic scheduler action (CAD-627).

**Deploy drift** — the daemon reports its `build_commit` via the
`daemon_info` RPC (`build.rs` compiles `CADENCE_BUILD_COMMIT`/
`CADENCE_BUILD_TIME`/remote/root into every binary; `cadence
--version` prints them and `/api/meta` repeats them). The tracker
project whose repo matches that build — normalised remote first, then
checkout path — gets a `rev-list --count <build_commit>..<default
branch>` walk: `drift.count` commits not yet running, subjects bounded
at 20, squash-merged PR numbers parsed from `(#n)`. `unknown` or
unresolvable commits are `known: false` — "cannot tell", never zero.

**Projects** — one row each: open counts by derived status plus the
oldest `review` issue's age.

## Frontend

Issue details (`/projects/<project>/issues/<id>`) use shared section links and a
full-width workspace. Overview renders the original Markdown body once, with a
compact acceptance count; checklists and dispatch permission still use the
existing parser and operator gate. Activity shows actual recorded events,
newest dated updates first, with undated reports last. Issue status alone is
not merge evidence. Issue, lane and history failures expose retry and identify
retained information as last known; failed reads do not become empty states.
Issue navigation resets local forms and dialogs. Comments have a labeled editor,
preview, single-flight pending feedback, and retain drafts after failure.
Pull request links lead to GitHub for live checks/queue; recorded review reports
remain visible even before a PR exists. The board has no merge-approval action.

Outbox (`/outbox`) is the operator's history of posts released to the local
publication destination. It does not imply delivery to an external channel.
The responsive, full-width list shows newest posts first, with project,
publication date (year and UTC), preview and attachment count. Search matches
every term against titles, previews, project keys, publication IDs and attachment
names; the exact project filter is local to this screen. `outbox_q` and
`outbox_project` preserve those filters across item navigation and browser
history without changing the shared router's project-scope rules. A direct
`?item=<effect_id>` link reads that item independently of the list. Failed reads
offer retry, failed collection refreshes label the retained data as stale, and
late item responses are dropped after navigation, retry or access revocation.
Post content uses the shared Markdown renderer and reader typography;
attachments retain their names/sizes, with the publication ID and local folder
inside a disclosure. An unproven viewer sees the sign-in explanation and makes
no protected Outbox request. This view adds no publication or file-management
actions.

Hosted quotation and invoice templates live in **Home → To do → Template
approvals**, including on workspaces without the Wiki file lifecycle. From a
saved Canvas draft, **Review template** opens the same review at that exact
version. The drawer leads with a short or continuation SAMPLE PDF in a new tab
and the calculation rules. **Fields and version details** shows the fill-in
fields, version history, full digest and any recorded approval source. Samples
contain synthetic values only. Authoring packs still use the agent and CLI.

Only the workspace owner can approve a version for reuse. That decision binds
the version's content digest; it does not approve any future document. **Use
template** adds a request for the approved version to the Home composer without
sending it or overwriting the existing draft. This does not issue, number, or
send an invoice. **Settings → Templates** is available only on native boards.

On a hosted board advertising `wiki_managed_files` (CAD-2477), **Wiki** is
the shared library for durable files and knowledge. An assigned approver
opens **Home → To do → Review** to read the submitted version in Wiki.
Opening a file does not clear the follow-up; approval does. Recent recorded
approval and delivery outcomes appear in **Updates** for the people involved
who still have access. The private-assistant Home shows these document
follow-ups without mounting the Master's queues or activity. On the owner's
workspace Home they appear alongside the existing actions. The two kinds
of Home keep their existing access rules.

The file's Wiki link and linked ticket Evidence point to the exact version.
Approval and archive/restore are file actions; approval does not deliver the
file. The owner edits **Document policy** in **Settings → Workspace → General**.
Old Documents links open Wiki (Archived links keep that view); the old policy
link opens General or a permitted Settings default. Hosted boards that do
not advertise the capability still use the two older destinations below.

Documents (`/documents`, CAD-2286) is hosted only: the review side of the
document lifecycle that `artifact submit` starts
(`docs/guides/hosted-workspace.md`). One shared probe,
`GET /api/document-types`, decides whether it exists. The nav item shows on a hosted
board only once the probe answers the `cad2286.document-lifecycle.v1`
capability. A `404`, a `501 not_implemented` or another capability hides it,
and that answer holds until the private session changes. A failed probe is an
error with Retry, and a failed re-read keeps the last good answer. The screen
has Active and Archived tabs (`?archived=1`); Active has stage chips (All, In
review, Approved, Delivered, Draft; `?stage=`) that filter the server's list in
the browser. The server lists recent files only, so an empty Active tab says
older documents may not appear. A title opens the file in the canvas: its
approver gets the version under review, everyone else the newest version they
can see. Every control only hides, and the hosted workspace decides each
action. Approve shows on an in-review row to the approver in force: a confirmed
type's named member, otherwise the workspace owner. It sends the version it
showed, so an approval never covers a version the approver did not open. A
member approving their own version is refused by the server (`self_approval`),
because the wire carries no author. An owner who is the approver may approve
their own, and this session's row then says "Approved by you (self)". Archive
and Restore are the owner's; Restore returns the stage the document had before
it was archived. A platform operator session changes nothing. Each write asks
for confirmation and reports a refusal in that code's own words. A list that
answers `404` after the probe said available means review was turned off: the
screen says so and asks the probe again once.

Settings → Documents (`/settings/documents`) is mounted when the hosted board
names `documents` in `settings_sections`, which it does while the lifecycle is
on. It lists each type's approval rule, approver, archive delay and recipient
note, and the baseline that a type follows until it is confirmed. The rows are
the probe's answer, not a second read. Approver names come from
`/api/team/members`; an unreadable roster shows ids and never says an approver
has left. Only the workspace owner (operator proof, not read-only, not a
platform operator session) adds, edits and confirms a type. Everyone else sees
the page without controls. A member's answer for a type, for example through
the assistant, is pending: the owner sees "Needs your confirmation" and
Confirm, which sends the row's `rev`. The owner's own save is confirmed at
once. The form checks what the server checks: a name of 1–40 characters, a
note of at most 200, no control characters and 1–3650 days. It also refuses a
name of "." or "..", and a new name that an existing type already has in any
case, so adding never replaces a type. A confirmed approver who is no longer a
member is flagged to the owner, because nobody can approve that type until it
is edited.

`ui/`: Vite + React 19 + TypeScript + Tailwind 4, Bun 1.4.4 with Node 22 for scripts and tests.
See the [Screen UI design guidance](../ui/screen-ui/DESIGN.md) for the shared
palette, IBM Plex Sans/Mono typography and control styles.

```bash
cd ui
bun install --frozen-lockfile
CADENCE_DEV_BOARD_PORT=3117 bun run dev  # Vite HMR; /api → isolated sandbox board
bun run typecheck  # tsrs --noEmit (TypeScript 7, Rust checker)
bun run lint       # oxlint --deny-warnings (rules: ui/.oxlintrc.json)
bun run build      # → local ui/dist (--features ui embeds it)
```

The UI build also emits precompressed Brotli (`.br`) and gzip (`.gz`)
siblings. The embedded board negotiates these for its HTML, JavaScript and
CSS; `--dist` mode uses available sibling files. Compression runs at build
time, not per request. Static file responses keep `Cache-Control: no-store`
and vary on `Accept-Encoding`, including raw responses. A client that
refuses identity and every available coding receives `406`; otherwise a
missing acceptable compressed sibling falls back to the original bytes.

Start an isolated sandbox board and use the Rust restart loop in
[CONTRIBUTING.md](../CONTRIBUTING.md#isolated-board-development) before running
the Vite server. The configured dev port must match that sandbox board.

### Assistant identity

The chat header, answer sender, composer and About panel use the committed
identity of that conversation's actor. A custom name is literal in English and
Traditional Chinese; the localized role label is only the unset-name fallback.
An unavailable profile is not reported as an unnamed or successfully saved one.

Member-assistant setup is optional and request-first. The assistant may ask
"What would you like to call me?" and "How would you like me to communicate?",
one question per turn; skip/later do not block work. On Native, the existing
fenced ACK accepts `name` (the assistant), `tone`, `user_name` (how to address the
user), `preferences` and `look`. Later edits preserve the existing bootstrap
state and conversation. Name/tone remain in the managed IDENTITY.md/SOUL.md
sections; user address/preferences stay in private USER.md. Subsequent valid turns read
the committed profile. A personal avatar selection is an ordinary chat request,
not a browser-side profile write, and remains pending until state confirms it.
The profile patch is bounded by UTF-8 value bytes: 4096 per field and 16384
across supplied values (including a supplied look), not JSON encoding or the
merged stored profile. Avatar params are validated before profile-file effects.

The avatar renderer and eleven looks are the existing `AgentAvatar` catalogue.
A new personal assistant pins its immutable alias-derived look once in
`params.look`; renaming, setup deferral, reload and login never reroll it.
Existing pins win, and an unpinned Master keeps the robot.

On hosted boards with scoped assistants, **Agents** shows your own assistant
first and the company Master only to workspace owners. **Teammate assistants**
lists other current members with their workspace display name and a default
assistant avatar. The cards are informational: they do not show setup or activity
and do not let anyone, including an owner, open a teammate’s assistant.
**My assistant** opens your own profile at `/agents/assistant`, and its Home
link opens your private chat even when you own the workspace. Hired profiles
on these boards open by ID at `/agents/profile/<id>`, so a legacy profile
named `assistant` remains separate and accessible.

Native Master-backed Home/app conversations are still workspace-owned. Their
headers keep that scope visible at narrow widths too. The About panel offers
proven operators a bounded name/personality/avatar editor through
`POST /api/master/identity` (`master_identity_set` natively). IDENTITY.md and
SOUL.md use the protected writer and digest record, never agent self-edit.
Identity reads check the protected source digests before per-turn use. A
coordinator identity save refuses existing drift in any protected source before
writing; it records only the fields changed and verifies the post-save briefing
sources rather than blessing unrelated edits.
`MASTER_IDENTITY_LOCK` serializes verified reads with protected file/digest/params
publication, including direct Master file edits and installation. A legitimate
save cannot be mistaken for external drift while its digest is being published.
`Shared::prompt_with_profile` includes committed name/personality in the initial
prompt and any permitted fresh-session retry, including Pi `/new` and pre-tool
history recovery. The UI reports next-turn application, not a change to an
already-running turn. An editor retains its draft and base revision on a
concurrent update; explicitly reload the saved identity to edit the newer base.
The About panel preserves Escape dismissal and returns focus after a save.
A rename does not change the `master` routing alias, ownership, permissions or
retained history. Personal-assistant Home/app routing
and scoped assistant-to-Master queries remain the separate CAD-1818 phase.

The tenant Worker port (AOS-378) uses the same shared UI without changing its
existing recipients: subject-owned Home/app conversations are personal, while
the reserved owner-only Recruit conversation uses the workspace coordinator.
The server adds `actor_identity: {scope, conversation_id, identity}` to the
selected conversation's master state and initial streamed snapshot; the UI
reads `/api/master/state?conversation=<id>` and refuses mismatched projections.
Only an absent projection retains Native's coordinator contract. A present
malformed projection or failed/stale canonical read is unavailable, with no
borrowed profile, ownership claim or edit control.
Before the first hosted Home message, the thread may still be null. Home binds
the valid personal projection from its default master-state response, whose
server-issued conversation ID already exists; the first streamed entries do
not need a reload to acquire the name or scope. That validated binding is also
adopted by the empty thread before its hosted stream opens, so initial turn
snapshots and Stop/Cancel use the same ID without relaxing stream admission.
App/Recruit panes still require their selected conversation ID and never borrow
that default Home projection.
Hosted app turn indicators and Stop/Cancel reconciliation use the selected
conversation's state too; an idle Home snapshot cannot hide its running turn.

Worker personal profiles are canonical actor-private Workspace-DO rows, not
Native Markdown files. The actor-bound `assistant_profile` tool uses the same
fields and bootstrap states, while protected workspace edits remain owner-only
HTTP actions. Initial personal avatars are pinned from the immutable
tenant-scoped subject; a rename never rerolls them. User address/preferences
never enter UI identity projections or workspace context. Recruit's About panel
is the workspace editor; editing it does not rename the user's assistant.
Both source repositories and the matching UI release must pass their normal
promotion/release gates before this behavior is available in a hosted tenant.

### App routing QA handovers

Use `/apps/<app-key>` (for example `/apps/social-content`) for installed-app
navigation. Installation IDs remain internal scope identifiers and API path
parameters; `/app-installations/<id>` is a compatibility bookmark, not a second
app entry point. A legacy bookmark may redirect only when its exact active
installation maps unambiguously to the canonical route. Missing, removed,
ambiguous or inaccessible mappings must fail safely, never select another
installation. Preserve context, conversation, record and app-view selection.

Legacy and canonical links share the same access, list-error and identity
checks. A compatibility redirect carries `install=<original-id>` so a stale
list or a later reinstall cannot transfer the link to a replacement with the
same app key. An existing conflicting pin refuses before redirect or app
mount; it is never overwritten. The redirect replaces history and preserves
the original query and fragment, adding only a missing installation pin.

Installed apps use the board header for `Apps / App name / Section`; the
version is secondary metadata, and a default section adds no duplicate leaf.
Sections come only from the active app's declared `section_query`, using the
verified installation declaration before screen readiness and in native outlets.
Section labels use the same app-provided locale resolver as sidebar navigation.
Parent navigation retains installation/context pins and unrelated query
parameters while clearing record and segment selection. The aligned
**Assistant** button controls the right-hand chat pane without remounting the
conversation or app frame. A collapsed chat leaves no rail; on narrow screens
the workspace and assistant share one pane. App-content navigation temporarily
selects the narrow workspace; a conversation link reveals the assistant. Neither
changes the saved Assistant preference. Context-only URL writes do not select a pane.
Workflow launchers and developer
tools live in the header's **More actions** menu. Narrow layouts keep account,
board status, update, language and theme controls in the existing mobile navigation.
App actions remain unavailable until the current installation receipt is verified.
Pending approvals stay installation-scoped across cached app switches and
override the untouched collapsed default; an explicit choice
still wins. Canvas edit requests reveal the current composer; editable inputs
receive focus without sending or replacing the draft.
App-to-chat requests also clear a temporary narrow workspace selection.
Non-modal app canvases start below the board header and end before the assistant.
Expansion is disabled when it cannot add width.

Every setup or Browser QA handover states these separately:

- The actually served backend build and board address, with the existing
  build/version evidence used to identify them.
- The actually served UI revision: the embedded build, or the Vite checkout
  revision and any uncommitted changes when testing a development UI.
- The reviewed candidate's exact head, whether or not it is served.
- The installed app package version and digest, when relevant, using existing
  installation metadata.

Mark unknown provenance as unverified. A requested restart, successful build,
fixture harness or canonical-looking URL is not evidence that the candidate is
installed or served. Identify fixture/component evidence as such rather than
claiming a real board acceptance run. At desktop and narrow widths, exercise
canonical navigation and a representative old contextual deep link; verify
that the installation/context is retained and missing access fails safely.
This procedure grants no permission to refresh staging or production.

### QA board for hosted surfaces (CAD-2291)

Member chat, the Browser panel, member app screens, Documents and Settings →
Documents exist only on a hosted board, and an agent session cannot sign in to
one. The QA board serves a checkout's UI with those routes answered from
fixtures as a synthetic hosted member (or owner), so a Browser QA run needs no
hand-written stub:

```bash
node ui/scripts/qa-board.mjs up --checkout <path> [--name <n>] [--cadence <bin>]
node ui/scripts/qa-board.mjs status [--name <n>]
node ui/scripts/qa-board.mjs down [--name <n>]
```

`up` needs `<checkout>/ui/node_modules` (hard-link the shared one when
`ui/bun.lock` matches; never `bun install` there) and `openssl`. It starts,
on free ports in 3110-3199:

- a `cadence dev` sandbox board for native routes, under
  `/tmp/qa-board-<name>` (mode 700, short for the socket path limit);
- Vite from `<checkout>/ui`, with `/api` sent to the fixture proxy;
- the fixture proxy. It answers `/api/meta` (a signed-in hosted member with the
  sandbox's build identity), `/api/locale`, `member-assistant/*`,
  `/api/browser` with `/view` and `/stop`, and one member app screen: the
  repo's starter app (`app-toolchain/template/app`) through the binary's own
  frame (`cadence app frame-kit`), with an installation, context and run shaped
  like `ui/scripts/app-fixtures/producer.ts`. It also answers the document
  routes (`/api/document-types[/<label>[/confirm]]`, `/api/documents` and
  `/api/documents/<id>/approve|archive|restore`) as the hosted board answers
  the preset viewer, with writes kept in its own copy of the rows, and
  `/api/team/members` under the `hosted` settings or the `owner` viewer.
  Every other route goes to the sandbox; a sandbox 401 is answered as a 404, so
  it cannot sign the member out, and is counted;
- a stand-in HTTPS live view with a self-signed certificate made at start
  (browse with `--ignore-https-errors`). Its Done button ends a takeover.

The fixtures are in `ui/scripts/qa-board/fixtures/`. Before serving them, `up`
compiles `ui/scripts/qa-board/validate.ts` against the checkout's `ui/src`
with the ui tests' compiler options and runs every payload through the UI's
own client code (`parseBrowserRead`, `readBrowser`, `viewBrowser`,
`stopBrowser`, `readPersonalIdentity`, `mutatePersonalProfile`, the member
thread store, `sendToAssistant`, `screenTag`, `screenProjection`, `shapeFor`,
`parseMount`, `readTeamMembers`, `settingsRedirect`, `sessionAdmissible`, and
the documents client and access rules, which it drives through every write for
each viewer preset). A refused payload is named and `up` stops: the board is
proved by running it, so there is no separate unit test. `/api/meta` and
`/api/locale` have no exported parser: meta is checked by `writeBlock` and
`kickoffBlock`, and both by the live render.

`up` prints its provenance as JSON: the checkout's sha and whether it is clean,
the sandbox build from `/api/version`, the fixtures' revision, the ports and
the URLs. Open the UI at the printed `http://localhost:<port>/`: the app frame
accepts an http parent only on a `localhost` name. `down` stops exactly the
recorded processes, runs `cadence dev reset`, removes the state directory and
reports any process, port or file left. If its record (`state.json`) cannot be
read, `down` stops and removes nothing, reports `unreadable` and exits 1:
inspect by hand.

The control endpoint is on the fixture proxy's port:

- `POST /__qa/state` takes `{"browser": "handoff" | "handoff-signed-in" |
  "active" | "ended", "state", "signedIn", "url", "instructions", "locale":
  "en" | "zh-TW" | null}`, every field optional: a preset, then overrides. A
  browser state `parseBrowserRead` refuses is answered 400. The UI polls the
  session while it is live; a locale change shows after a reload.
- The same body takes the document presets, also optional:
  - `documents`: `available` (the default) or `not-served`, where every
    document route answers `404 not_found`. The fixture meta is hosted, so the
    Documents nav shows from the start. Any `documents` value rebuilds the rows
    and types from the fixtures and clears `document_refusals`.
  - `document_refusals`: a list of `approve`, `archive`, `restore`, `set-type`
    and `confirm-type`; each listed route answers its refusal from
    `fixtures/document-refusals.json` ahead of its normal answer.
  - `settings`: `native` (the default) sends no `settings_sections`, so every
    native Settings page stays. `hosted` sends the list the hosted board sends
    the viewer (`HOSTED_SECTIONS` in `validate.ts`), with `documents` while the
    documents preset is `available`.
  - `viewer`: `member` (the default) or `owner`. `owner` serves meta as the
    hosted board serves the roster's owner (`operator: true`, session role
    `operator`), so Archive and Restore show, and with `settings: hosted` the
    type form too. The member view answers the owner's writes with
    `403 owner_only`, and its `set-type` on a new or pending type answers
    pending; a confirmed type is `owner_only`. The member sees every fixture
    row, where a real member sees only what `artifact find` would show them
    plus what they review.
  - Changing `viewer` resets no rows. Start clean as the member with
    `{"documents":"available","document_refusals":[],"settings":"native","viewer":"member"}`,
    or as the owner with
    `{"viewer":"owner","settings":"hosted","documents":"available"}`.
- CAD-2471, the canvas app view. The proxy answers the app's assistant routes
  (`assistant/actions|operations|permissions`) with one finished operation
  whose resource links include customers, so "Open in canvas" can be driven.
  The control body takes `app_access`: `member` (the default) or `none`, which
  answers the app's detail, contexts and mount `403`, as for a viewer without
  access to the app.
- CAD-2419, the workspace skill library on the Skills tab of the hosted
  profile `qa-writer` (`/agents/qa-writer?tab=skills`). The proxy adds that
  profile to the sandbox's `GET /api/agents` roster. It answers
  `/api/agent-profiles/ap_qa_writer` (GET, and POST at the stored revision)
  and `/api/workspace-skills[/<name>[/approve|revoke|delete]]` from
  `fixtures/workspace-skills.json` and `fixtures/skills-profile.json`.
  Writes go to its own copy. The member is answered `403 owner_required`.
  `weekly-report` is used by 12 active and 2 archived agents, each with a
  profile of its own, and a profile save keeps every skill's `used_by` in step,
  so "Turn off for this agent" can be exercised. The QA board refuses an approval past `approved_max` (3) with
  `approved_limit`. The same body takes:
  - `skills`: `available` (the default), `not-served` (every library route
    answers 404, so the section is hidden) or `failing` (the list answers
    503). Any `skills` value restores the library and the profile from the
    fixtures.
  - `profile_changed: true`: another writer saved the profile. Its revision
    moves on, so the page's next Assigned toggle is stale.
- `GET /__qa/state` returns the current state, including `viewer`, `settings`,
  `documents` (`probe`, `refusals`, and in `changed` the documents
  approved, archived or restored and the types written since the last
  `documents` preset) and `skills` (`probe`, and the profile's `revision` and
  `skills`). `GET /__qa/counts` returns the requests per fixture
  route, the live-view requests and the sandbox routes whose 401 was masked.
  Document writes count under templated keys
  (`POST /api/documents/:id/approve`, likewise `archive` and `restore`;
  `POST /api/document-types/:label` and `POST /api/document-types/:label/confirm`),
  and the Archived tab's list counts apart as `GET /api/documents?archived=1`.

Every result from the QA board is **fixture evidence**, not a real hosted
board run, and the report says so. A check on a real hosted board stays an
operator canary.

The original mock is `ui/design/board-mock-v4.html`. In I2 cards drag
between columns (derived/container cards don't — the reason shows on
hover), the issue page edits fields/body/links/refs, comments and attaches
artifacts. The Issues workspace opens in list view; each title in the list
or board links to the full issue, while an explicit Preview action opens a
modal summary with load/error/retry feedback. Writable users can create an
issue from either view using the same form, which preserves its draft on a
failed request or transient metadata read failure. The form stays visible but
cannot submit while write access is unknown; a different session starts a new
draft. The project's selection is pinned when the form opens, even if the
workspace view or project scope changes. Read-only users see no creation
action. In I3 the board is live: the SPA
opens an `EventSource` on `/api/stream` and each frame refetches only the
resources its data names (`ui/src/lib/cache.ts`: one store per resource,
requests coalesced, a failed refresh keeps the last good payload as
stale) — EventSource reconnects on its own and the 30 s/focus poll stays
as the fallback. Issue counts in the sidebar, board header and overview
summary all derive from `ui/src/lib/counts.ts` over the cards, with epics,
done and dropped named as exclusions. A project's Agents view binds an
agent by dispatch (a job task on one of the project's issues) or by
ownership (owner of a `doing`/`review` issue) — the `cadence status`
ISSUES rule (`ui/src/lib/scope.ts`). The Agents screen shows current work,
queue warnings and activity in compact rows/cards. Search and status filters
operate within the selected project, with Current selected initially; stopped
workers and mailboxes remain discoverable through explicit filters and All.
The board accepts daemon message activity times in epoch seconds and older ISO
text, so the Last activity column uses real timestamps when supplied. Fenced
agents rank first, followed by agents needing input, quota recovery or
investigation of unknown/stalled work. Mailbox queues do not count as working
agents. A native modal drawer retains model/effort/provenance/quota evidence,
verbatim recovery and resume
commands, identity, params, capabilities, tasks, bound issues, running messages
and the event tail. Collection observations stay available if the detail read
fails. Missing project issue data is reported rather than guessing assignments.
A fence banner on the board links straight to the drawer. Settings → Memory is a
full-width lesson browser. Labelled project/status/type filters keep project
scope in the route; local search matches claims, IDs, projects and scope. One
lesson opens at a time with readable Markdown, applicability and the server's
review or agent-availability result. Evidence freshness comes from retrieval,
so accepted, available and withheld remain distinct; age alone does not withhold.
Technical provenance and revision digests sit in a native disclosure. Loading,
empty, partial-file-error and failed reads remain distinct and retryable;
zero readable lessons with file errors never claims a valid empty store;
closing, hiding or changing a lesson invalidates its pending detail read. Memory curation is read-only in the browser: proposed entries show
their native quorum/finalization state, while accept, reject, and supersede
require an authenticated native agent endpoint.

Settings → Update is a full-width release workspace. The installed release and
latest approved release are shown together, with the last check time and visible
operator access explanation. Refresh/retry reads status and remains available to
read-only viewers; manual checks and update starts retain the server's operator
guards. Loading, unavailable installation information, failed/stale reads, a
start request, an acknowledged request and an observed running/pending update
remain distinct. Old or unmounted reads cannot replace newer observations.
Checking, acknowledged and active updates poll promptly; actions are single-flight
and disabled while status is unavailable, stale or an update/check is active.
Reported drain warnings stay visible and advisory: active turns can finish during
the updater's drain; the pipeline remains responsible for lease enforcement.
Changelog and full commit/schema details use native disclosures. The progress log
opens for an active update, can be read by keyboard, and follows new lines only
while the reader is at the end; Jump to latest resumes following. Results separate
health-confirmed success, rollback, a no-op, failure and an unconfirmed outcome.
The existing update API, pipeline and permissions are unchanged.

Settings → Master permissions is a full-width saved-rule workspace. Proven
writable-operator metadata or a signed-in read-only board is required before
requesting the list. The metadata operator flag reports write capability and is
false on a read-only board; the existing protected GET still proves the caller's
operator read permission on the HTTP/RPC path. A signed-in read-only member can
be refused by that proof, with a retryable error and no write controls. Access
loss or a protected-read 401/403 hides data and invalidates pending reads;
changing the metadata session ID starts a fresh lifetime even when sign-in
booleans remain the same. Transient failures alone retain last-known rules. Labelled local
search and effect/match filters retain complete command arguments, working
folders and saved provenance; native disclosures show the exact rule ID and
argument arrays. Exact commands and argument patterns both require the saved
working folder; argument patterns retain the daemon's literal head, matching
argument count and path-boundary wildcard semantics. Deny takes precedence.
Loading, empty, filtered-empty, initial failure and stale observations remain
distinct and retryable. Read-only operators can inspect and refresh. Revocation
confirms the precise rule inline, explains that removing a deny removes a
restriction, prevents concurrent writes and refreshes after the POST settles.
Cancel returns focus to its rule; settled writes return focus to Refresh/Retry.
A successful revoke remains distinct from a failed follow-up read; stale data
cannot revoke another rule. Existing RPC/HTTP operator proofs, API shapes and
rule policy remain unchanged. Live permission decisions stay in Home.

Settings → Agents has Harnesses, Profiles, and Providers & models tabs.
Declarations do not install programs, create adapters, change credentials or
alter running sessions. Installation, versions and fleet usage are observed
separately from editable declarations. Native CLI models do not use Pi
allowlists; Pi scopes distinguish master and worker runtime permissions.
A profile's team role selects model preferences, never runtime authority.
Drawers scroll vertically on short or narrow screens so job descriptions,
model details, file targets and actions remain reachable without clipping.
New harness and provider drawers keep the registry ID separate from the display
label (for example, `claude` versus “Claude Code”). Closing a drawer keeps edits
to existing rows in the page draft; Discard resets that draft and its status.
An existing model's blank or duplicate ID stays visible as a validation error;
Save model stays disabled until the ID is corrected.
An empty registry shows empty states, not the mockup's demo rows. Providers &
models follows the approved mockup without a Role defaults editor; stored
defaults are preserved and inherited profiles still resolve them. Launch
eligibility comes from saved-state Preview, not an optimistic unsaved badge.
The operator-approved clean presentation omits the registry banner, subtitles
and explanatory paragraphs. Information buttons expose page and field help on
hover, keyboard focus or tap in styled, viewport-bounded top-layer tooltips.
Escape dismisses help before closing its drawer; outside taps and scrolling
dismiss help too. Touch pointers get 44px targets. Validation, failures, live
status and concise empty states stay visible; Save and Discard remain grouped
on narrow screens.

Save commits harness/provider/model declarations, role defaults, Pi policy,
pins and profile definitions in one revision-bound SQLite transaction.
Conflicts and validation failures retain the draft; Discard restores the saved
revision. Sync and Preview require saved state. Full settings reads include
profile job bodies, so RPC and HTTP both require operator proof. Read-only
operator sessions can inspect but cannot mutate settings. Catalog Refresh reads the supported
`omp models <provider> --json --no-extensions` listing and shows its actual
source and fetch time; discovered models are not launch permission. Import
adds missing rows to the draft with Pi permission off. Picking a combobox row
fills metadata; opening an existing row preserves its saved values.
Provider pins accept `name@version` or `name version`; Save stores the canonical
`name@version` form. The legacy model-defaults writer preserves the Agents
overlay and refuses edits to it; use Agents Save for those fields.

At daemon startup, legacy `pm.yaml [pi]` and non-master
`agents/<profile>/AGENT.md` definitions are imported once. The SQLite settings
authority is then used by CLI, daemon and adapter launch paths; subsequent
file edits do not replace it. Retired-source drift is informational. The
master's own instructions and integrity protections remain separate.
Regular files directly under `agents/` are not profile definitions and are
left untouched. Symlinks, special files and invalid actual profiles still
refuse import rather than being followed or silently discarded.

Portable coordination exports omit settings authority alongside model defaults.
An execution-disabled portable restore does not import legacy settings or
recreate those authority rows. Its existing read-only and no-launch fences
remain in force.

`cadence join <pm> <provider> --profile <id>` snapshots the saved job, team role,
model selection, settings revision and profile digest for the new session.
An explicit model or native provider-default selection can override the
profile preference, but cannot bypass known model/harness compatibility or
Pi policy. Existing sessions retain their stored instructions. New or changed
jobs must fit both the AGENT.md character cap and the 32,000 UTF-8 byte launch
instruction limit. Larger imported jobs remain preserved; Preview and launch
explain the refusal until they are shortened.
Profile usage lists active sessions. Stopped/offline sessions retain their
snapshots and audit history but do not prevent profile deletion.

Sync writes supported derived `.pi/agents/<id>.md` and
`.claude/agents/<id>.md` exports under the PM root. It preserves unmanaged files,
refuses symlinked ancestors and never replaces a concurrently created target.
Managed updates write the validated, single-link file descriptor rather than
replacing its path; their ownership header survives partial writes, allowing
a later Sync to repair an interrupted derived export. These files are not the
canonical launch source. Preview reports the saved selection, compatibility,
installation and permission refusals, including host Pi-confinement defaults,
without starting an agent session.

The SPA has real routes (CAD-326, `ui/src/lib/router.ts`): `/` Home,
`/projects[/:slug[/epics|/milestones|/context]]`, `/agents[/:alias]`, `/setup` and
`/settings[/memory]`; the nav shows Home, Projects, Agents and Settings.
Home's desktop rail always shows To do and Updates; on narrow screens it opens
as a dismissible drawer. Home About links to the active assistant's Instructions
tab: the Master profile for a confirmed workspace actor with access, or My
assistant when a signed-in personal actor has its own roster row. A missing
personal row never falls back to Master.

Threads notifications (CAD-1423) group received messages by authorized conversation
in the header inbox. Unread respects both actually viewed thread messages and the
notification-dismissal cursor; All retains received conversation history after
either cursor advances. Mark all read dismisses notifications without marking
unviewed transcript messages read.
All includes every eligible conversation, not a truncated first page. The bell's
unread total covers that complete authorized history.
Use Notification settings in the inbox to manage browser alerts.
A successful preference save or browser-alert sync clears that operation's
warning without hiding a failure in the other.

Agent-pair Threads stay read-only (CAD-1591): a message whose recorded
sender is a still-registered agent carries a "Reply as you" action that
opens the operator's existing DM to that participant — an operator reply,
never a reply impersonating either agent. The composer shows a context
strip with the original message id, a bounded quoted excerpt and a
backlink to the pair conversation it came from, and the sent body appends
a `Replying to your message <id>` quote block; the quote is context, never
a routing field, so origin and reply_to are untouched and the send is an
ordinary operator DM. The recorded sender's uid rides every attempt as
`expected_recipient_uid`: a removed or replaced participant is refused by
the daemon's enqueue transaction before any side effect, never silently
re-addressed, and a removed, legacy or unproven sender is never offered
the action at all. The reply draft is scoped to the recorded sender uid
and original message id (`threads-reply:<uid>:<messageId>`), so it can
never merge into or displace the ordinary DM draft and clears with a
private-session reset; it lives in page state, not the URL, so a copied
link cannot fabricate a reply context. Drafting never sends. After an
accepted send the context stays until an explicit Cancel — only the exact
submitted intent is marked sent, nothing is unconditionally cleared — so
post-submit edits remain visible with their reply context.

Browser alerts require explicit device opt-in through the browser's native
permission and subscription flow. Alerts are generic by default; opening one
still requires normal thread authorization. Muting a conversation or enabling
the 22:00–08:00 quiet-hours preset suppresses interruptions, not unread messages.
Sound and message previews are off by default. Posts and delivery remain turnless.

An enrolled browser reports its visible thread through
`POST /api/human-threads/push/presence` with `device_id`, a per-page `tab_id` and
`room` (null clears that tab). The server verifies device ownership; these IDs
never confer authority. Reports refresh every 15 seconds and expire after 30
seconds of server time. Presence from any visible tab suppresses that device,
without another tab's null report clearing it or suppressing other devices.
Leaving the thread, hiding or closing a page releases only that page's report.
Re-enrollment after revocation creates a fresh consent without transplanting old
device presence or delivery metadata. A different human cannot take over a live
endpoint. Private VAPID signing material remains in Host custody, not Native.

Home is chat-first (CAD-328, `ui/src/features/home/`): the master's
thread (`/api/threads/master`) rendered by kind — the operator's
message, `assistant_text` as commentary, runs of `tool_call` /
`tool_result` as one collapsed line, `turn_result` as the answer — and
streamed live with `streamInto`: entries merge by `seq`, so a reconnect
(`?after=<last seq>`) neither drops nor repeats one. It opens on the
newest page (`?tail=1`, 200 entries) and pages back with "load earlier"
(`?before=`); at most 300 items render at once, and the composer keeps
its draft to itself, so typing never re-renders the thread. The composer posts
with a client message id, shows the message at once and retires it when
the stored `operator` entry with that id arrives; it is disabled, with
the reason, on a read-only board or while the master is not running.
While a turn works, its own rows carry a timestamped Assistant name row
with a subtle Working indicator (CAD-1462) — anchored to the turn's own
message id, never the list tail, so a newer queued or failed pending
message cannot steal it; the truthful queued/submitting/compacting
status line and Stop stay in the floating composer dock, outside the
message rows. Attachments the operator picked show as compact wrapping
chips above the composer (one status/remove icon slot each, +N more
past three), and a sent message's files render as read-only chips under
its bubble (CAD-1419/CAD-1462).

Below 640px, Home uses a one-row toolbar without a breadcrumb. A
signed-out reader can still sign in from the toolbar and find language
and theme choices in the navigation drawer. The master assistant header
shows Latest when activity arrives while a reader is
away from the end, without covering or fading the thread.
The floating dock puts attach, draft and send in one row. Longer drafts
expand, and the thread keeps enough room below its last message to clear
the dock and the Needs-you button.

The shared turn bar (CAD-1700) names the conversation actually ahead of a
queued message, including Home's server-issued thread id. The master queue
projection includes every queued message, so a position beyond twenty still
retains Queued, View and Cancel after optimistic state retires. View opens
that predecessor, not necessarily the running turn's app. Read-only viewers
keep View and Review, but never Stop, Cancel or Retry. Review skips decided
permission history and reaches the pending actionable card. Mounted cards
refresh on pushed permission changes and ignore superseded reads. The bar
retries the stored failure it displays with a fresh message id and its
original content/app binding. An unrelated transport failure keeps its own
same-id row Retry; neither action uses a later draft.
An unresolved conversation id never claims an unthreaded running turn;
the surface can still identify its own pending or stored operator message.
The installed-app chat header shows the assistant and active conversation,
with Copy last answer when available and Collapse. Use `/new` or `/clear` to
start a fresh app conversation. Existing conversation links still open their
scoped conversation.

The shell loads conversation replies on mount and observes them while their
pane is offscreen: an app reply opens its exact conversation, and a Home
reply opens `/`. Only a foreground conversation is marked seen; a hidden
tab cannot consume a foreground announcement. Seeing a conversation clears
its dots and toast in every tab without clearing another unread room.
The conversation-list and thread-read `reply_seq` values are computed from
nonblank agent `assistant_text` / `turn_result` entries; creation,
operator/system entries and tool progress do not count. Home uses the
complete thread watermark, even when its reply is older than the loaded
200-entry tail. Seen and announced reply sequences live only in browser
IndexedDB, not a server unread table. Readwrite transactions serialize
cross-tab changes and eligible toast delivery: an observer that cannot show
the reply consumes no announcement, and an aborted write retracts its toast.
localStorage carries only change signals. Old browser-local timestamp and
sequence maps are ignored.

The shared board watcher samples the master stamp every 250 ms while other
tracker/agent work keeps its one-second cadence. Master invalidations
bypass the client's trailing legacy batch. Each connection to
`/api/threads/master/stream` starts with an authoritative `master` state
snapshot, before any resumed `entry` frame. App actions additionally wait
for the captured install/context operation reader to reconcile that
connection; read errors keep the bar last-known. Opening the socket or
switching context cannot make cached turn state live.
`Last-Event-ID` takes precedence over the query cursor.

A plan the thread mentions (or a `plan` row in Needs you) renders as a
card — goal, tickets with size and acceptance, weighted progress, and
Approve / Reject-with-reason through the plan endpoints above. The
Needs-you rail is the overview's operator rows (`plan` and `question`
rows from CAD-339 first), each with owner, age and one action; a
question is answered in place through `/answers`. A return after an
hour (last-seen per browser in localStorage) shows a "since you left"
card from `/api/master/summary`; a daemon without it shows "not
available". Fields the master adds are read through adapters
(`needs.ts`, `sinceLeft.ts`, `plan.ts`), so a missing one degrades a row
instead of breaking the screen. The server answers any client route with `index.html` and a
missing file (under `/assets/` or with an extension) with 404. Links from
before the router (`/?tab=board&project=cadence`) redirect to their
route. Colours are CSS variables with a light and a dark theme — system
preference unless the header toggle stored a pick.

`/setup` (CAD-327, CAD-695) is a full-width readiness workspace with four
sections: environment, agent CLIs (version and sign-in), master agent,
and projects. It starts at the first section needing attention once
both reports arrive, then keeps the section the user chooses. Home is a
normal navigation link. Each failed check carries its complete selectable
command and a copy button with success or fallback feedback. “Check again”
requests `GET /api/setup?fresh=1` and refreshes registered projects;
nothing is applied from the browser. Loading, missing observations and
failed refreshes do not show current readiness. Failed refreshes, including host-only refusals, remain in the shared
observation state across navigation; returning retries the stale report.
A host-only refusal also discards the prior host report, so a subsequent
availability failure cannot reveal it; only an admitted success restores it.
A cached run shows its age and the host's cooldown; project failures remain distinct from an
empty project list. Setup summary readiness requires the named section
observations, including master/login even when there is no suggested fix;
optional skill or worker CLI observations do not block it.

The master section (CAD-448) offers every provider `master start` accepts,
with its exact provider command once prerequisites are met. Host risk
warnings remain beside those commands. Required readiness and the Home
setup nudge retain the existing host checks: state dir, tracker, daemon,
master, master login, and a signed-in master-capable CLI with a fix to run.
A check without a fix never holds that nudge open. Dismissing the nudge is
remembered per browser (`localStorage`, or for the page when storage is
blocked). The workspace also shows UI and optional CLI observations.

Unresolved access makes no Setup request. A read-only board shows host
instructions instead of checks; an HTTP host-only refusal shows the same
instructions. This screen does not change the server's operator and
loopback protections.

A filter bar above the columns slices the board by tag, epic, owner and
component — chips with counts, multi-select: tags narrow (all of them),
the other three widen within themselves (any of them). The selection
lives in the URL (`/projects/cadence?tag=ui,api&epic=CAD-38&owner=ann&
component=adapter&group=epic`), so a filtered view is a link. In board view,
"group by epic" renders one swimlane per epic with its progress bar (done ÷
children, dropped excluded — over all children, not only the visible
ones) and a last lane for issues with no epic. The grouping control is hidden
in list view, where it has no visual effect. Cards show their tags;
the full issue page edits them through the same PATCH, `if_rev` included, with
the project's declared tags as toggle chips.

## Seeding

`scripts/seed-pm.sh [pm-dir]` runs the whole dataset through the CLI —
one commit per write, ending with `issue lint`. It refuses to run over
an existing `pm.yaml`; point `CADENCE_PM_DIR` at a fresh dir for a test
seed.
