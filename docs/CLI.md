# CLI: which verb ships a build

Two loops, decided by the store's mode, not by what the caller types.

## Production: `cadence update`

One verb ships a build to a production store: it claims the rollout lease,
backs up the store, records the backup as the lease receipt, installs the
attested build side by side, drains, switches, health-checks and releases
the lease.

An already-linked release is not necessarily active. If the daemon still
answers with another build or is down, `update` finishes activation without
reinstalling the release. It still reads the target's schema and takes a
fresh backup under the current rollout lease before switching. A linked
target whose schema is older than the store refuses before any update
side effect. When the target daemon is already running, the update remains
a no-op.

```
cadence update --check                                   # what would happen
cadence update                                           # newest approved candidate
cadence update --to <full-40-hex-sha>                    # pin a commit
cadence update --check --to <sha>                        # report (and verify) that sha
cadence update --rollback
cadence update --as operator:<name>                      # explicit audit label (optional)
```

`cadence update` always maintains a local install: a saved remote
default org never routes it, and no registry row is created or switched
to make it work. A bare run binds the `local` connection when one is
registered, else the ambient state/tracker roots. An explicit selector
stays deliberate: `--org <remote>` or `CADENCE_ORG=<remote>` refuses as
local-only before any transport, credential read or container wake, and
`--org local`/`CADENCE_ORG=local` selects the registered local
connection. A `--state-dir` pin stays a plain local binding.

The `cadence org=local ...` receipt identifies the installation being
maintained, not the saved default for ordinary commands. Native update and
`--check` also print their local-only scope on stderr. When resolving the
command already read the local registry, the receipt may name the saved
default separately; it is not used or changed by the update.

The change summary is a list of merged pull-request titles, not a complete
changelog. An owned release snapshot does not carry those titles, and an
unavailable or incomplete comparison cannot prove an empty summary. In
`--check --json`, `changes_available: false` with `changes: null` and
`change_count: null` means unavailable; an available empty summary uses
`true`, `[]` and `0`. The board treats older cached reports without the
availability field as unknown rather than as zero changes.

On the board's `GET /api/update`, an unavailable-summary check is carried in
`check_with_unavailable_summary` while the legacy `check` field is null.
Updated clients use that field; a tab loaded before the update sees its
check as unavailable rather than crashing or receiving a fabricated empty
summary.

`cadence update` is operator-only and proves it the same way
`rollout claim --as` does: the process must run outside every pane and
managed endpoint, which a process in a registered agent's pane or a pane
descendant cannot satisfy. A forged `--as` changes nothing. Scrubbing alone does
not help a process cadence launched, but scrubbing and detaching can, and a
hand-started process needs less: see `docs/AUDIT.md`. `--as operator:<name>` is now optional: it only names
the audit label. Without it, the run is labelled from the proven local
OS identity (the real uid and pid), never from `$USER`,
`$CADENCE_ALIAS` or a client-supplied field.

On a runtime the tracker's `pm.yaml` marks image-managed (`[hosted]`
`lease` configured), `cadence update` refuses before touching anything:
AgenticOS owns the binary lifecycle there and ships updates by
replacing the container image. A `CADENCE_AGENTICOS_URL` integration or
a container marker alone is not a managed runtime — a native host that
talks to AgenticOS still self-updates. Updating an image-managed
deployment means shipping a new image, not running `cadence update`
inside it.

A native update also synchronizes bundled public guidance
(`~/.agents/skills`, plus provider links) from the build that is active
when the command finishes. That includes a run that is already up to date
and both explicit and automatic rollback. The sync is the existing
non-force install: missing or stale managed files and repairable links are
written from that build's embedded bytes, and a second run with matching
files writes nothing. A build that predates `cadence skill sync` exposes
only a forced manual install, so its bytes are first staged outside the
home and then applied with the same non-force rules — a repeat run still
writes nothing and matching files keep their timestamps. It does not
restart a healthy daemon only to refresh
skills. `--check` and `update status` stay read-only; the target build's
guidance is not claimed verified before activation. `cadence skill install
[name]` remains the manual repair. A guidance failure is reported as
needs-attention and does not roll back a healthy binary or change the
update's exit status. File match and provider links do not mean an agent
session has reloaded the guidance — start a fresh session or reread it at
a task boundary. Client-only update does not install guidance or start a
daemon. A sandbox profile still does not write the shared home.

After a successful switch, the updater process can still be the previous
binary while the local daemon answers on the new build. Guidance calls this
expected only when the switch and health receipt, the old updater build and
the observed daemon build agree. A mismatch during a rollback or an
unconfirmed switch remains a warning. If either build is unknown, guidance
says that it cannot make the comparison.

In an unmanaged native session, `cadence skill status` and `cadence skill show`
inspect this machine even when a hosted org is the saved default. An explicit
remote `--org` or `CADENCE_ORG` is refused rather than ignored. Managed and
grant-bound sessions retain their existing routing and permission checks.
This does not change skill installation authority or client-only policy.

`--to` runs the same checks as `upgrade --sha`: the sha is on main, CI's
`test` job passed on that exact sha, the sha256 and manifest match, and the
build-provenance attestation verifies for the repository. A sha that is not
on main, or has no attested build, is refused with a sentence naming the
reason. Without `--to`, behavior is unchanged.

`--release-source https://<host>` (CAD-1455, opt-in) consumes the published
release from an owned endpoint instead of live GitHub queries: the catalogue
selects the subject (discovery only), the retained package's receipt,
build/promotion/completion Sigstore bundles and signed source-facts verify
offline, and the publication-time snapshot answers on-main, ancestry and
schema. An explicit source failure refuses — there is no silent GitHub API
fallback. Omit it to keep the default GitHub route; see
docs/RELEASING.md "Owned release source".

## Client only: `cadence update` (CAD-1425, CAD-1437)

One command serves both installations. A client-only installation
(`install.sh --client-only`, receipt `<prefix>/client-install.json`) selects
the public updater from its receipt, before any org or state work:

```
cadence update --check                    # selects the target and reports it; no download, no verify, no change
cadence update                            # newest public release, forward only
cadence update --version v0.2.0           # a newer pinned release
```

On a client-only installation `update` accepts only `--check`,
`--version TAG` and `--release-source` (the owned `public-client`
endpoint; CAD-1455 — same offline proof, forward-only rule and explicit
failure refusal). Every other native option (`--rollback`, `--to`,
`--now`, `--drain`,
`--keep`, `--json`, `--progress`, `--backup-dir`, `--repo`, `--link`,
`--releases-dir`, `--as`, even at its default value), `update status`, and a
global `--org`, `--state-dir` or `--wake-timeout` refuse with exit 3 before
any network, state or native work. A saved default org is ignored.

On an ordinary daemon installation `update` keeps the native behaviour above,
and `--version` refuses there with exit 3. A client-only installation is
identified only by its receipt; a receipt that is present but malformed
refuses and never falls back to a public update.

The same updater runs only from a client-only installation. It resolves locally whatever the
saved org default is, never uses or changes remote credentials, and never
contacts a tenant. `--check` only reports the selected target; it does not
download or verify the artifact. A real upgrade fetches only the fixed public
GitHub release through the operator's own GitHub CLI (`gh`) session, and runs a
candidate only after its build-provenance attestation verifies and its
manifest matches this platform and version. It does not downgrade, delete old
releases or touch the daemon.

Older client updaters can reject newer release manifests after the CI check
list or macOS runner changes. If an installed updater reports a manifest
mismatch, use the signed release's `install.sh --client-only` to reinstall;
the old updater cannot repair its own manifest validation.

From a client-only installation, local daemon and state commands refuse with
exit 3. Remote org verbs route to their org, and bounded
login, auth, org and offline management stays available.

An unmanaged client-only installation can read its bundled guidance offline:

```sh
cadence-client skill show cadence --file SKILL.md
```

This reads the copy embedded in the installed executable, not a workspace or
an installed provider skill; it makes no request and does not change the
workspace default. Omit `--file` for the bundled file manifest. Managed
callers keep their existing routing and permission checks; installation and
status commands remain unchanged. Reading it does not mean an already-running
agent session has reloaded it.

This mode needs a published release whose `cadence update --help` carries the
client-only marker (`Upgrade a client-only installation`). The published
v0.1.1 predates the unified command and still has only `client-update`; it
cannot be upgraded to `update` in place. The one-time migration is a reinstall
with the `install.sh --client-only` shipped with the next signed
unified-command release. Two rejections follow from the marker:
- A new candidate run through the old v0.1.1 updater is refused: that updater
  has no `update` client support and no `client-update` probe matches it.
- v0.1.1's native-only `update --help` lacks the marker, so the new installer
  and the new updater refuse v0.1.1 as a client.
The old `client-update` command is removed with no alias.

## Development: `cadence dev`

`cadence dev` starts a disposable local Cadence with its own state dir,
tracker and board port (3110-3199). `cadence sandbox` remains a supported
command alias. This manages a development instance, not containers or VMs;
per-agent filesystem confinement and provider sandboxes remain separate.

```
cadence dev up [--name <n>] [--build <path>]   # create/start; writes the dev marker into the store
eval "$(cadence dev env)"                      # point this shell at it
cadence dev reload [--name <n>] [--build <path>]  # restart from a local binary (clean shell, not one `dev env` exported)
cadence dev status | down | env | ls | reset <name>
```

Dev commands stay local even when the saved org selects hosted production.
They do not change that selection or access the hosted org's credentials,
transport or container wake path. An explicitly remote `--org` or
`CADENCE_ORG` refuses; explicit local state/tracker bindings and managed
callers' identity restrictions remain in force.

`reload`, `down` and `reset` delete or restart a sandbox, so they refuse in a
shell that `dev env` exported (the exports name the sandbox's own roots, and a
marker is not proof). Do not simply retry them from a clean shell. First check
the sandbox root the refusal names: if it is a live installation (a tracker, a
daemon database, hosted credentials), its marker is planted — stop, and run
nothing. Only when this shell came from `cadence dev env` and that root is a
disposable sandbox, run the verb with the sandbox exports removed: `env -u
CADENCE_STATE_DIR -u CADENCE_PM_DIR -u XDG_CONFIG_HOME -u CADENCE_PROFILE
cadence dev down <name>` (likewise `dev reload --name <name>`, which takes
`--name`, and `dev reset <name>`). The refusal prints the same warning first.
So the sequence `eval "$(cadence dev env kk)"; cadence dev reload` is not
available in one shell: open a clean shell for the restart.

`dev reload` defaults to the newest of the repo's `target/release/cadence` and
`target/debug/cadence`. It claims no rollout lease, checks no attestation and
takes no backup.

For source-build tracker smoke, put the selected build directory on the
development process's `PATH` as well. Tracker Git hooks invoke
`cadence issue lint`; an older installed CLI can otherwise reject a new
schema even though `--build` selected the new daemon. Keep that executable
binding inside the disposable instance; do not replace the production binary
to make a local smoke pass.

Daemon and board startup must return valid JSON with a nonempty string
`state`; malformed or missing startup state is an error, not null success.
Initialization and stop commands are checked by exit status only.

### What makes a store a dev store

A store may change build without the rollout lease, and may run an unattested
binary, only when both hold:

1. it carries the dev marker `<state>/.cadence-dev`, written by `dev up`, which
   names the store's own resolved path (a copy elsewhere proves nothing); and
2. its root is a direct child of the sandbox base (`$CADENCE_SANDBOX_ROOT`,
   else `$XDG_STATE_HOME/cadence-sandbox`).

`CADENCE_PROFILE=sandbox:<name>` is not consulted for this: exporting it on
any other store unlocks nothing. `dev reload` refuses (and stops and starts
nothing) on a plain `--state-dir`, a marker copied outside the base, the
production state dir, or an unmarked store with the profile exported.
Production's rules (lease, backup receipt, attestation) are unchanged.
A sandbox created before the dev marker existed (before #831) loses the
lease exemption until `cadence dev up` re-marks it: run `cadence dev up` once
per old sandbox after the update that ships this change.

### Hosted production is not a dev instance

AgenticOS owns an image-managed runtime's binary lifecycle; update its image
rather than running the native updater inside it. Local development uses
separate state, tracker and non-production credentials. Do not remove agent
confinement or hosted write fencing because an outer container exists.

Daemon startup and the updater share a reader in the lifecycle module.
A missing `pm.yaml` or absent `hosted:` table leaves hosted lifecycle off;
other read failures, malformed YAML and invalid `hosted:` tables refuse.
A present null value or bare `hosted:` key is invalid; use
`hosted: { lease: off }` to explicitly disable lifecycle.
Reading this configuration acquires or renews no lease.

## Recovery / internals: `rollout` and `upgrade`

These are hidden from `cadence --help`, work unchanged, and exist for recovery
and scripts. Prefer `cadence update`; it does their steps in order.

- `cadence rollout claim | status | release | handoff | backup | grant ...`:
  the durable lease that gates a build change and a schema crossing.
  `rollout status` with no backup receipt prints a hint naming `cadence update`.
- `cadence upgrade --sha <sha> | --latest-main [--dry-run] [--restart]`: the
  low-level verified install that `update` calls. `--allow-unattested` rolls
  back to a hand-built release already on disk.

## Root names

The default `cadence --help` lists nouns. Actions sit under them.

- `issue epic propose`, `issue epic approve` and `issue epic reject` write a plan. `plan propose`, `plan approve` and `plan reject` are the same writes. `plan ls` and `plan show` stay: `issue epic ls` and `issue epic show` are the epic board, not the proposal list.
- `agent join <group> <provider>` adds a worker. `cadence join` still parses.
- `message send` is the canonical enqueue. `cadence send` still parses.
- Dispatch stays `cadence dispatch <id> --to <alias>`. It starts an issue, so it is not under `agent`.

### Hosted support cases

Support cases are separate from ordinary issues and require a hosted workspace
and its existing `cadence login`. Native Cadence has no support-case service.

```sh
cadence --org acme support new --subject "Cannot sign in" --impact blocked --file description.txt
printf '%s\n' 'What I tried and what happened' | cadence --org acme support new --subject "Question" --impact question --file -
cadence --org acme support status SUP-0123456789ABCDEF
cadence --org acme support ls
cadence --org acme support ls --offset 50
```

Impact is `blocked`, `degraded`, or `question`. Diagnostic context is available
only from the Board. Create and status print the case receipt as JSON; list
prints `cases` and `hasMore`, with 50 cases per
page. A create prints its generated request UUID to stderr before sending.
Keep it: if the outcome is unknown, repeat the exact same input with
`--request-id <UUID>` rather than submitting a new request. No automatic retry
or ordinary-issue fallback occurs. The hosted server must be deployed first;
an older server reports that support cases are not implemented.

### Goal-intake plans

On a native tracker, use `cadence plan propose --project KEY --file PLAN.md`
to submit a goal for operator review. Add `intake:` to the normal plan
frontmatter, with `constraints` (an explicit list), `success_criteria` (at
least one), and optional `unknowns`. Put `sources:` (registered project
context document IDs) and `paths:` (tracked module paths) immediately under
each ticket heading. Use the nearest tracked directory for a new file. Every
outcome needs an Acceptance checklist; `reuse: ISSUE-ID` maps it to an
existing issue in this project. It must already declare the mapped paths
and acceptance criteria. Reuse counts toward progress but does not assign it,
edit it, or grant permission to run it under this plan. A new outcome can
depend on it by section number or issue ID; that dependency retains its own
approval and dispatch rules.

`cadence plan show EPIC` reports the pinned commit, document digests and
outcome scopes, with the reason if evidence is blocked. Exact retries return
the existing epic. Unresolved unknowns prevent approval. A new claim or
kickoff requires closed prerequisites and unchanged approved scope and cited
sources. A tracked module must also exist at the commit selected for the
lane, including when you pass `--base`. For a prerequisite mapped by this
intake, dropping it is not completion; a completed prerequisite omitted
from a revision still has to match its last approved scope.

To update the evidence, submit a plan file with `revises: EPIC` under
`intake:` and have the operator approve it. Revise an approved intake
directly, not through an intervening unapproved proposal. A revision
cannot revive unfinished work excluded by an earlier revision or retire an
unfinished prerequisite that retained work still needs. Approval supersedes
the old scope without stopping active work. Fresh kickoff rechecks the
approval before enqueue; retransmitting an accepted kickoff keeps its
original receipt. Existing coordinator and worker admission rules still apply.
A job kickoff pins that revision's complete issue acceptance for
task-bound follow-ups. Separately authored task criteria still apply
where compatible; they do not expand the approved issue scope.
Renewing a stale claim rechecks the same evidence, even for its previous holder.
Sandbox jobs use a branch without creating a host worktree. A verified draft
reuses its pinned base; a new job keeps the issue's single open sandbox branch.

## Finding a command

`cadence commands` and `cadence schema` are offline. They do not open a
daemon, tracker, login, or organization, and they do not authorize the
command they describe. The live parser and handler stay authoritative.
Neither command reads credentials or defaults, and neither has a `--json`
flag: stdout is one JSON object.

```
cadence commands                         # core verbs
cadence commands "comment issue"         # at most five paths
cadence commands "issue comment" --limit 20
cadence commands --all                   # every public path
cadence schema issue comment
cadence schema agent wait
cadence schema issue ls                  # known hosted-client restrictions
cadence commands "create project"
cadence schema project new
```

`commands` with a query returns `{schema_version, commands, total, truncated}`.
Each hit has `path`, `aliases`, and `summary`. No match exits 0 with an
empty `commands` array. `--limit` is 1–20 and needs a query. `--all`
conflicts with a query and with `--limit`. A bad combination exits 2 with
the usual usage error on stderr.

`schema` returns `{schema_version, path, usage, description, aliases, arguments}`
for that one path. Argument entries are parser metadata (identifier,
spelling, aliases, required, arity, action, possible values, help), not
default values. A public alias resolves to the canonical path. An unknown
or hidden path exits 2 and writes nothing to stdout.

Some arguments include `hosted: { "client_route": "unsupported", "reason": ... }`.
This records a refusal by the installed CLI before it contacts a hosted
workspace. An absent annotation does not promise hosted support: the live
workspace version, its configuration and the caller's permissions may differ.
Local options remain available as documented.

`project new` has different effects by destination. Locally it can register a
repository and seed `PROJECT.md`; on a selected hosted workspace it registers
an empty project, requires `--name` and an authorized live human owner, and
does not create a local repository. Inspect `cadence schema project new` before
acting.

`issue project timeline <key>` reads a hosted workspace's project timeline
(ticket changes, comments, role messages and reviews, newest first) with
`--since`, `--kind`, `--open`, `--limit` and `--before <cursor>`; a local board
refuses it.

These streams stay raw and are not part of discovery: inbox and events
NDJSON, logs and content bytes, a bare `build-slot acquire` token, and
`build-slot run` child stdout.

## Boards and placement

Two selectors, never one:

- `--org <slug>` selects whose board the command acts on — `local` (the
  default) or a hosted workspace. It never says where an agent runs.
- `--placement local|cloud|queue` filters `agent list` and `status` by
  where the runtime executes: `local` on the daemon's host, `cloud`
  for a provider-hosted runtime (including Worker/Pi conversations),
  `queue` for a mailbox. The value is derived from
  `(provider, endpoint_kind)`; the flag only selects it.

`--org acme --placement local` is therefore the local-assignment plane:
the board owns the ticket and this machine runs it. `--org local` alone
is the standalone board, not "the local agent".

The hosted binding lives under the `agent` noun:
`agent connect|watch|assignments|disconnect|reassign|report|tool`, each taking
`--org <hosted>`. `agent report` is the explicit claim reporter.
`agent connect --fyi-only` registers an extra alias and leaves the
assignment default in place.

`cadence send <alias> --wait[=SECS]` waits for the turn's terminal state
(the same path as the hidden `message ask`). A remote send is a durable
enqueue only and refuses `--wait`.

## Guidance diagnostics

Plain local `cadence doctor` includes `checks.guidance`, comparing only the
bundled `cadence` files with the copy in the caller's `$HOME/.agents/skills`.
It reports `missing`, `stale`, `current`, or `unknown`; the storage check still
determines its exit code. This does not establish provider discovery or what a
running session read. `cadence skill sync` refreshes bundled guidance;
`cadence skill install <name>` replaces the selected bundle after you review
local changes.

`cadence doctor --agent <alias> [--skill <bundled-name>]` checks the named
native agent, defaulting to `cadence`. Run it **inside that runner** to check
the bundled copies in `$HOME/.agents/skills` and `./.agents/skills` for the
invocation. The daemon verifies that the caller is the named runner before
the CLI checks either directory. An outside invocation reads no target files
and leaves `copies` null; run inside the runner or supply the guidance
through an authorized task route.

`installed` (exit 0) means a copy matches this CLI's bundle, not that the
provider discovers or has read it. Managed Pi/omp reports `disabled` (exit 1)
even with a matching copy. If neither can be established, the report is
`unknown` (exit 1). The `copies` and `discovery` fields keep these facts separate.

`cadence --org <org> doctor --agent <profile-id> [--skill <name>]` instead
checks profile assignment and the workspace catalog's approved revision and
digest, using the selected caller. It reports `not_assigned`, `missing`,
`unapproved`, `available`, or `unknown`; `available` concerns the profile's
board dispatch only, not an actual run or SOP compliance. Older boards,
refusals and malformed metadata are unknown. Targeted hosted diagnostics
require an explicit `--org`; `--offline` sends no requests and reports unknown.
Targeted reports exit 0 only for available. These options do not change
ordinary hosted connection checks or `doctor --host`.

## Cadence home, overrides and isolation (CAD-1922)

One resolver (`src/home.rs`) answers every Cadence path, and `cadence doctor
--host` reports the branch it took under the `layout` check. It only resolves:
nothing here creates, moves, copies or deletes an installation's data.

**A first run** — no existing tracker, state directory or hosted config is
present anywhere — uses one consolidated home, `~/.cadence` (or
`$CADENCE_HOME` when set):

| Path | Contents |
| --- | --- |
| `~/.cadence/state/` | runtime state, socket, database (0700) |
| `~/.cadence/tracker/` | Git tracker |
| `~/.cadence/vault/` | knowledge vault |
| `~/.cadence/workspace/` | operational upload workspace |
| `~/.cadence/repos/` | managed repo checkouts |
| `~/.cadence/config/` | hosted config and credentials, private (0700; files 0600) |

The executable stays wherever it was installed (`~/.local/bin`). A directory
the consolidated home creates is made 0700 (the home root and every missing
ancestor below it, on the first credential write) and the home root of a first
run is kept 0700; a directory that already exists keeps its mode, and an
existing installation's directories are never re-chmod'ed.

**An existing installation keeps the paths it has**: tracker `~/pm`, runtime
state `$XDG_STATE_HOME/cadence` or `~/.local/state/cadence`, vault
`<tracker>/wiki`, hosted config and credentials `$XDG_CONFIG_HOME/cadence`.
Any one of those present keeps every path on the legacy branch, so resolution
cannot switch a live install away from its data. A bare `state/`, `tracker/` or
`config/` directory under `~/.cadence` — an `overview-gh.json` cache, lane
worktrees under `~/.cadence/wt` — is not an installation and never overrides a
legacy one; `cadence doctor --host` reports such a stray home, and nothing in
it is removed. The branch is sticky: once `~/.cadence` holds real installation
data (the tracker's `pm.yaml`, the daemon database `state/cadence.sqlite3`, or
the hosted `config/orgs.json` / `config/remote-auth/credential.json`), a legacy path that turns
up later (a stray `~/pm`, an old saved binding) can neither flip the
installation nor be preferred silently — **both at once is refused**, naming
every root, so nothing is guessed. A probe that cannot be answered (a
permission error, a dangling symlink) counts as present, so an installation the
resolver could not inspect is never switched. There is **no automatic
migration, no implicit default switch and no new empty tracker**: moving an
existing installation is a separate operator-approved, backed-up operation with
validation and rollback, which this build does not perform. A
`~/.cadence/LAYOUT` marker, the directory's existence or same-uid ownership are
reported at most; none of them switches a live install.

The vault follows the tracker the consolidated branch owns: `<home>/tracker`
keeps `<home>/vault`, and every other tracker — the legacy `~/pm`, or any
`CADENCE_PM_DIR` that is not that one, including one that merely sits under the
home — keeps `<tracker>/wiki`. An explicit `CADENCE_HOME` is the exception it
always was: it keeps `<home>/vault` for every tracker. The branch's own
tracker, not the string prefix of a path, decides the rest, so a
per-directory override (`cadence switch local` exports the pair, a sandbox
exports its own) only overrides its own directory and never moves the vault or
the hosted config.

A CI job, container or test suite with its own `$HOME` is a first run like any
other and gets `~/.cadence` **inside that isolated home** — never the host's
installation. Name it explicitly with `CADENCE_HOME` when the environment
wants a fixed root.

**Documented overrides.** `CADENCE_HOME`, `XDG_CONFIG_HOME` and `--auth-dir`
must be absolute and a relative value is refused; `CADENCE_PM_DIR`,
`CADENCE_STATE_DIR` and `XDG_STATE_HOME` are used as given, as they always
were.

- `CADENCE_HOME` — the consolidated home root. Use it for a system install
  (`CADENCE_HOME=/var/lib/cadence`), for a separate profile, or to return to
  `~/.cadence` after an installation exists elsewhere. Hosted credentials
  follow the evidence, not the flag: an exported `XDG_CONFIG_HOME` names
  their root (`$XDG_CONFIG_HOME/cadence`, whether or not it exists yet), a
  legacy root that already holds something keeps them, and otherwise they
  live in `<CADENCE_HOME>/config` — including when
  `CADENCE_PM_DIR`/`CADENCE_STATE_DIR` are also set.
- `CADENCE_PM_DIR` — tracker, in either layout. Overrides only the tracker.
- `CADENCE_STATE_DIR` — runtime state, in either layout. Overrides only the
  state dir.
- `--state-dir` — the same per command, and what a sandbox passes. Naming a
  legacy root counts as the same explicit choice of that installation as the
  exported variable.
- `--auth-dir` — hosted credentials, per command.

None of these chooses the layout, with one exception: exporting
`CADENCE_STATE_DIR` or `CADENCE_PM_DIR`, or passing `--state-dir`, *at a legacy root* (`$XDG_STATE_HOME/
cadence`, `~/.local/state/cadence`, `~/pm`) is an explicit choice of that
installation, and it resolves to the legacy branch — creating that directory
would otherwise make the installation ambiguous on the next run. Every other
override (including the pair `cadence switch local` exports into its own
process) changes its own directory and nothing else, so one command cannot
flip the vault or the hosted config mid-run.

`CADENCE_HOME` is refused when it contains `..` or when any existing ancestor
is a symlink: that root is authoritative for credentials, so a planted link
above it would redirect them.

`XDG_CONFIG_HOME` names the config root of a legacy installation, and of any
run given an explicit `CADENCE_HOME`, where it names the credential root
whether or not it exists yet. A consolidated installation — a genuine first
run, or one already living in `~/.cadence` — keeps its config under its own
home even when the variable is exported: writing the first credential into the
legacy root would make the next run see both layouts and refuse the
installation as ambiguous. With `HOME` absent and no explicit home or
sandbox profile, an absolute `XDG_CONFIG_HOME` still names the hosted config
root. An absolute `CADENCE_HOME` without either variable uses its own `config`
directory. An invalid declared home or stale sandbox profile refuses rather
than falling back to another root. Inside the consolidated home a symlinked
`~/.cadence`, `~/.cadence/config` or credential directory is refused.

The state directory holds the daemon socket, so `<state>/cadence.sock` must
fit the 107-byte Unix socket limit; `setup` and `dev up` refuse a longer path
rather than failing later.

`cadence dev` instances are isolated on every axis: `dev up` exports
`CADENCE_PROFILE`, `CADENCE_STATE_DIR`, `CADENCE_PM_DIR` and
`XDG_CONFIG_HOME` for its own root, and the resolver maps that profile to the
sandbox root as the home — `CADENCE_HOME` is deliberately *not* exported, so
the overlap guard can read it as evidence of a real installation. A caller's
consolidated home, system install or hosted credentials therefore never leak
in, and every verb refuses a root
that overlaps production's state dir, tracker, home or config dir — including
one named by an exported `CADENCE_HOME`. `status`, `env` and the global opt-in
gate exempt an exported dir that is exactly the sandbox's own, so a shell
exported by `dev env` can inspect itself; `reset`, `down` and `reload` keep
the strict inventory with no exemption. A sandbox
created before this change keeps its old vault at `<root>/pm/wiki`; its
vault now resolves to `<root>/vault`, so `cadence dev reset <name>` starts it
over rather than migrating it.

## Native cloud-agent connections (CAD-1853)

This unreleased integration connects a **local** Cadence coordinator to the
matching AgenticOS Worker/Pi cloud-chat runtime. It is not a hosted Linux/git
executor or the personal assistant. There is no `cloud-agent` command.
`agent connect --local` (the default) claims hosted work and runs it here.
`agent connect --cloud` connects the Worker/Pi agent; that flag is the
consent for paid model turns. A turn is `send`. Both native and platform
versions must support the new contract.

From an operator connection, grant the saved workspace explicit cloud scopes,
then connect it:

```sh
cadence login acme --cloud-agent
cadence agent connect --cloud
cadence send cloud --text "Explain this task" --wait 60
```

The workspace hint for `login` is positional (`cadence login <slug>`): global
`--org` is the legacy bound-login workspace id and conflicts with
`--cloud-agent`. With one saved login, `--cloud` uses it. With more than
one, pass `--workspace <slug>`. Neither flag changes the local coordinator,
and global `--org` must not be used as the cloud connection's target. The
Threads alias defaults to `cloud`; `--alias` overrides it. A local
`--state-dir` pin remains supported.
Connect performs identity/capability discovery, not a model invocation.
Existing `cli.*`, wiki or settings permission does not imply cloud consent.

`cadence login acme --cloud-agent` is that same board login plus
`bridge.enroll`, `cloud_agent.read`, and `cloud_agent.write`. It combines
with `--web` and `--settings`. The issuer may not drop the CLI pair or those
three cloud scopes, and a login without the flag cannot gain them from a
response. One workspace keeps one saved login, so the board and
`agent connect --cloud` use it together. Renewal rotates that login and must
return the same scopes. An operator can enroll a managed local peer with
`agent cloud enroll-peer <connection-id> --agent <alias>`. It requires the
supported split-UID process boundary and live registration proof; same-UID
peers are refused before cloud access. Each peer uses its own cloud-only child
credential, never the human login. Credentials stay with the daemon and are
not exported to the peer, browser or command output.

Normal `send` and its terminal wait use canonical messages. An asynchronous
peer request receives the existing UID-bound result report automatically.
**Threads owns the conversation**; Agent pages show runtime, capabilities and
provider-session metadata and link to it. Provider transcripts are distinct
from local work history. Refreshing the same owner's credential preserves
context; another issuer/subject or agent registration cannot inherit it.

Generic body reads, including direct message IDs and board previews, apply the
same source/owner admission to canonical cloud history. Routed local reports
retain their immutable sender/recipient UID binding **and** require the current
caller's read authority on each backing cloud connection. One connection's proof
never authorizes another, and an empty snapshot grants no authority over replies
that arrive after admission.

Generic `thread_read`, `agent_show` and `agent_events` responses withhold cloud
request/result content on expected cloud-scope denials, missing cloud authority
or remote uncertainty, while preserving ordinary local history. An optional
`cloud_withheld` reason code identifies incomplete history; it is absent on a
clean read. Identity, isolation, provenance, execution-mode and local storage
failures remain hard errors. Dedicated cloud read/send refusals are unchanged.

Thread pages retain their raw scanned cursors even when every entry is hidden.
The thread stream emits `event: cloud_withheld` with
`{"cloud_withheld":"<reason>"}` or `{"cloud_withheld":null}` to clear it, including
when no entries arrive. Home and Threads show **Cloud content unavailable**,
evict cached cloud-marked rows without discarding ordinary history or pending
messages, and reload cloud history after read authority is restored.

`agent cloud ls|show` inspect connections. Connecting is `agent connect --cloud`, not a verb under `agent cloud`. `agent cloud read <connection-id>
<operation-id>` reconciles an existing receipt without a new submission.
`agent cloud send` accepts an explicit `--operation-id`; reuse that ID and the
identical payload when resolving an interrupted request, not a new ID. A
`--no-wake` request stays locally queued until explicitly woken. One unsettled
turn holds its provider session; a busy refusal does not retain another turn.
Unknown outcomes retain their original binding and reconcile by readback.

This runtime advertises no tools, skills, MCP, profile/memory sync, shell, git,
business-effect approval or cancellation. `agent cloud cancel` reports
unsupported rather than claiming a stop. `agent cloud disconnect` stops local
admission/readback and drops local consent; it does not cancel accepted remote
work. A new grant cannot revive queued work whose original cloud authority
was revoked.

Local Workerd/scripted-model and native transport fixtures do not establish a
live Cloudflare/model qualification. That requires an explicitly authorized
isolated tenant/model route and a real split-UID peer runtime, separately from
source checks, reviews, deployment and installation.

## Agent endpoints (CAD-1857)

An endpoint is one agent's receiving identity — `email`, `webhook` or
`schedule` — bound to exactly one stored workflow. It is created **disabled
and unverified**; `verify` and `enable` are separate steps. Skills are not
chosen on the endpoint: a workflow step declares its own `uses:` skill.

```
cadence endpoint add <agent> --kind email --slug billing \
  --project <key> --workflow <name>
cadence endpoint ls [--agent <alias>] [--state enabled|disabled]
cadence endpoint show <id>
cadence endpoint verify <id>
cadence endpoint enable <id>
cadence endpoint disable <id>
cadence endpoint rm <id>
```

`add` pins the stored workflow's source digest (`sha256:…`). A duplicate
`(kind, slug)`, an unknown agent or workflow, an invalid slug and a malformed
digest are refused. A slug is 1–20 lowercase letters, digits or hyphens. The
endpoint is bound to the agent's durable `uid`; re-registering an alias does
not move it.

Ingress, wake, address/secret allocation and the v2 projection are separate
tickets; this registry does not accept events by itself.

## Settings > Agents management (CAD-1586)

`cadence settings agents` manages the same authoritative document and revision
as Settings > Agents. It never writes SQLite, `pm.yaml` or generated profiles
directly. JSON output separates saved configuration, host observations,
catalog results and history.

| Family | Operations |
| --- | --- |
| `show`, `apply`, `history` | Inspect the snapshot; atomically apply `--file <config.json>` or `--file -`; inspect recorded history |
| `harness` | `list`, `show`, `put`, `remove`; installed/version/live remain observations |
| `provider` | `list`, `show`, `put`, `remove`; inference-provider metadata, not connection credentials |
| `model` | `list`, `show`, `put`, `rename`, `remove`, `scope`; effective Pi master/worker allowlists are reported |
| `catalog` | `refresh`, `import --model <id>` or `--all-new`; imported Pi models start `off` |
| `role` | `list`, `set`, `clear`; team-role defaults and inherited provider selections |
| `profile` | `list`, `show`, `put`, `rename`, `remove`, `preview`, `sync` |
| `pin` | `list`, `put`, `remove`; metadata only, never package installation |
| `grant` | `request`, `list`, `allow`, `reject`, `revoke`; exact settings authority, not blanket agent privileges |

Use `cadence schema settings agents <family> <operation>` for exact fields.
Sparse `put` updates preserve omitted fields; creation requires the fields
that have no stored value. Pi models created without a scope start `off`.
Native-CLI models do not use the Pi scope gate.

Document changes require `--expected-revision` from the observed snapshot.
A stale revision exits 5 without partially updating configuration; the CLI
does not retry against a newer document. Model renames update settings
references atomically. Active-use and reference checks remain enforced.

```sh
REV=$(cadence settings agents show | jq -r '.revision')
cadence settings agents harness list
cadence settings agents model list
REV=$(cadence settings agents profile put review --role dev --model inherit \
  --job-file review-job.md --expected-revision "$REV" | jq -r '.revision')
cadence settings agents profile preview review --harness pi \
  --expected-revision "$REV"
cadence settings agents profile sync review --expected-revision "$REV"
```

Capture the new revision after each configuration change. Saving does not
sync exports. Sync reports per-file status and a `snapshot`; it preserves
unmanaged files. A sync that may have changed an export reports an unknown
outcome: inspect `cadence settings agents show` in the same workspace before
repeating it. Preview starts no process and proves neither authentication nor
future launch success. Launch saved profiles through the existing
`cadence join ... --profile review` path.

### Dedicated AgenticOS model gateway

The protected native master can use an owner-configured AgenticOS gateway.
Configure the protected runtime and its encrypted custody first. The ordinary
same-UID sandbox is not eligible.

- In the root-owned `native-model.json` profile, select `routes.agenticos`
  instead of `routes.devin` and choose exactly one origin class:
  - Same host: use literal `https://127.0.0.1:<port>` origins and
    `tls_root_pem` containing the private gateway CA certificate; omit
    `tls_mode`. The certificate must have a `127.0.0.1` IP SAN.
  - Production: set both `origins` and `default_origin` to the exact origin
    `https://api-v2.agenticos.hk` (with `origins` as an array containing that
    string), set `tls_mode` to `webpki`, and omit `tls_root_pem`. Rustls
    verifies the public WebPKI chain and hostname.
  Mixed modes, other hosts or aliases, explicit production ports, paths and
  queries refuse. Plain HTTP, proxies and redirects are not used.
- Omit the Devin `sdk` section. The frozen catalog has one explicit
  `author/model` variant per family. Configure the protected guest for
  `agenticos` and that model. Effort defaults to `off`; the exact model
  `agenticos/tencent/hy4` also accepts explicit `high`. Other AgenticOS models
  accept only `off`. In Settings > Agents, grant that model to the master only.
  Set the route's `workspace_id` to the AgenticOS workspace that issues the
  device credential; this is not the native board id.
- In AgenticOS, approve a device credential for `model.infer` only. In the
  local Cadence operator session, run
  `cadence connection enroll agenticos --shape native-model-api-key --no-open`.
  Open its trusted credential-entry link and enter the scoped device bearer.
  Do not pass it on the command line or put it in Pi configuration.

Before Pi receives a prompt, Cadence binds the model task to the actor's
current durable take of that message. An earlier attempt or a message ID
on its own cannot open a task.

Cadence sends one bounded gateway request for the admitted model turn. It
uses the broker's durable request id for idempotency. The protected guest
receives the terminal model receipt, not upstream connection headers or a
live token stream. The gateway owns provider and billing authorization.
For Hy4 with `high`, the admitted gateway request includes
`"reasoning":{"effort":"high"}`; with `off` the field is omitted. Deploy the
compatible AgenticOS ingress and adapter before using `high`.

### Managing-agent authorization

An unapproved agent can petition and list its own requests, not read or edit
organization-wide settings. Grant decisions require proven operator authority
(a verified, appropriately scoped human owner on the hosted path).

```sh
# Agent: request the exact operation, payload and observed revision.
cadence settings agents grant request model.scope --expected-revision "$REV" \
  --payload '{"id":"vendor/model","scope":"master"}' --reason "Recover master"
# Operator: inspect the request, then approve it against the observed revision.
cadence settings agents grant list
cadence settings agents grant allow "$REQUEST_ID" --expected-revision "$REV"
# The same agent: execute the approved operation.
cadence settings agents model scope vendor/model master \
  --expected-revision "$REV" --grant "$GRANT_ID"
```

Reads also accept `--grant`. Grants bind the real requester, registration,
organization, operation, payload and revision; they are single-use, revocable
and expire after 15 minutes. Requester identity is never a CLI field.
For `apply` or profile job files, approval binds the payload read from the file,
not its pathname. Changed content is refused. Optional `--digest sha256:<hex>`
checks canonical payload JSON, not a raw-file `sha256sum`. An argv-only master
permission cannot authorize a Settings mutation or issue another grant.
App-scoped assistant turns gain no settings authority.

A profile's job (standing instructions) is readable by the operator and by a
runtime registered against that profile (`agent context <profile>`); other
agents and members get none (`agent list` omits it, `agent context` refuses).
One stated exception: a group-root agent can register a member against a
profile, and so can read that job through `agent show`, because a root's `join`
needs the job to write the member's briefing.

### Master recovery and hosted use

`cadence master status [--grant <id>]` reports model selection, configuration
launch refusal, applicable allowlist and queue state. Unknown authentication
is reported as unknown. A new send blocked by known configuration returns
`master_unlaunchable` before enqueue; a busy master is a different condition.
An already-accepted stable message ID is reconciled first: an identical
retry returns its existing receipt even if the master is now blocked, while
reuse with a different envelope is rejected. Neither retry queues another copy.

After an authorized model-scope repair, `cadence master resume --grant <id>`
uses an exact `master.resume` grant and the existing resume implementation.
It resumes queued work without resubmitting messages. It neither unfences an
unknown outcome nor grants start/stop/deployment authority.

Owner-operated hosted commands use the explicitly selected `--org`. Request
Settings access with `cadence login --settings`; existing `cli.read`/`cli.write`
credentials do not imply `settings.read`/`settings.write`. The gateway
counterpart is AOS-290. Both gateway and native runtime must support the new
operations; an unavailable or unauthorized remote operation never falls back
to local settings.

Managed outside workers cannot reuse the stored owner's remote credential:
these Settings and master operations refuse with
`settings_agent_session_required` before loading credentials. Agent-specific
hosted CLI login is deferred to CAD-1592. Managing agents running on the local
or hosted runtime use that runtime's local daemon and exact grants instead.


## Company time zone (CAD-2378)

A workspace has one company time zone, an IANA name such as `Asia/Hong_Kong`.
Every schedule runs in it. The owner sets it in Settings > General. When it is
unset it is the first social connection's zone, else UTC. `cadence routine
create` without `--tz` stores the company zone; an explicit `--tz` is kept, and
an invalid name is refused. Existing routines keep their stored zone.

A person can pick a display zone in Settings > Preferences. It changes only how
the board shows times to that person, always with the zone's name; it never
changes when a routine runs. The board serves both at `/api/time-zone`; a board
that predates it answers 404 and the UI shows times in UTC.

## Hosted incoming delivery tools

Use the hosted tool catalog to discover the same incoming-delivery reads as
chat and Workspace MCP. These calls inspect email and webhook receipts; they
do not manage the endpoint, wake a routine, or approve a proposal.

```bash
cadence --org <org> platform tools --json
cadence --org <org> platform call endpoint_delivery_list --input '{"kind":"email","limit":10}'
cadence --org <org> platform call endpoint_delivery_read --input '{"endpoint_id":"<endpoint-id>","delivery_id":"<delivery-id>"}'
```

Use receipt IDs from the list to read evidence and any recorded routine
outcome. Access follows the calling identity's workspace and endpoint grants.
An authentication-withheld email has no body. Webhook evidence exposes safe
event fields, not arbitrary payload data. HTTP `202` at the edge does not
prove tenant delivery or routine execution. A read may return a pending
proposal ID; only an authorized owner can decide it in the board.
If the catalog does not list these tools, the selected board or caller does
not provide access. There is no fallback to native endpoint administration.

## Connected-read recovery

A local `platform call` for a connected read uses `--request` as its stable
handle. If omitted, the CLI creates one before requesting the read. An
unknown outcome reports both that handle and the provider key; it does not
automatically retry the call.

To reconcile, repeat the same call in the same workspace with the same account,
connection, input and charge control, passing the reported **handle** as
`--request`. Do not pass the `read-`-prefixed provider key as the handle: the
daemon adds that prefix. The platform may still report the original call as in
progress; do not start a new key merely because the first answer was lost.

The CLI requires a daemon that advertises connected-read recovery. An older
daemon is refused before dispatch; update and restart it before making the
call. Discovery and the read use the same daemon connection, so a daemon
replacement cannot redirect an admitted read to an older process.

Direct `platform_call` RPC callers must provide `request` for a connected
read. Without a caller-held handle, a lost daemon reply would leave no safe
way to recover the provider key, so the daemon refuses before dispatch.

## Observation output

`status`, `overview`, `memory ls`, and `build-slot status` print a table
on a terminal. A pipe, `CADENCE_JSON=pretty` or `compact`, or an explicit
`--json` prints the same payload as JSON. `--json` wins over
`CADENCE_JSON=table`. `CADENCE_JSON=table` keeps the table when stdout
is a pipe. Any other `CADENCE_JSON` value warns once on stderr and is
ignored.

`issue ls --fields` and `--summary`, and `--fields` on `issue epic ls`,
`milestone ls`, and `memory ls`, follow that decision. They do not need
a separate `--json` when stdout is already JSON, and they are refused
on a table.

For live local `issue ls` and `issue show`, JSON includes `job_state.state`:
`known`, `unavailable`, or `malformed`. When job state is not known,
readiness is not asserted; the unfiltered tracker read remains available.
Malformed state includes invalid daemon response frames and issue-bound job
rows without usable selection fields or task summaries.
`issue ls --ready` and `--blocked` refuse rather than report an authoritative
filtered list. Text output warns on stderr. Historical `--at` reads keep
their historical derivation without consulting the daemon. Job and approval
probes use bounded deadlines.

`CADENCE_JSON=pretty` or `compact` also controls JSON from org commands,
hosted answers and offline result receipts. Raw text and byte streams retain
their own formats.

CLI-owned finite console output does not interrupt a command when its consumer
closes stdout or stderr; the command's own result still determines the exit
status. Other I/O errors remain failures. A follower stops before its next
read, execution or sync after a stdout write detects a closed consumer, while
finishing the current page, acknowledgement or sync result. Closing stderr
alone does not cancel work. A follower cannot detect closure until it writes;
inbox child-process output is not an observation by the parent.

With `--watch`, machine mode writes one compact JSON value per line and
no terminal-control bytes, including when `CADENCE_JSON=pretty`. A
terminal watch without JSON still redraws the table in place.

`build-slot release` prints the daemon receipt as JSON. `released: false`
stays a failure receipt; it is not rewritten as a success sentence.
`build-slot acquire` without `--json` is still the bare token.

## Portable coordination export and inspection

Use the native exporter for an authorized local source. A dirty tracker can
be captured privately without committing, stashing, or changing its live
HEAD, index, hooks, or files:

```sh
cadence export --state-dir /path/to/source-state \
  --portable --tracker /path/to/source-tracker \
  --snapshot-working-tree --out /private/new-package

cadence --org local inspect-portable /private/new-package
```

`--snapshot-working-tree` includes tracked modifications and deletions plus
non-ignored untracked regular files. Ignored tracked files remain included.
File/directory replacements are captured as deleted tracked files plus new
regular files, not rejected as directory members.
It preserves raw bytes and executable-bit semantics. Source hooks and
clean/smudge filters never run. This snapshot does not refuse regular
installed hooks in `.git/hooks`, or a plain `[core]` `hooksPath` key. The
`hooksPath` value is ignored rather than followed; hook files and `.git`
metadata are not package members, and the source checkout is not modified.
That allowance is snapshot-only. Ordinary export still refuses active hooks
and `core.hooksPath`. There is no bypass flag and no source-hook cleanup.
Import, activation, and app-data export are unchanged.

Existing metadata and config restrictions otherwise remain in force:
linked worktrees, config includes, prohibited path or command config keys,
Git filters, unmerged or sparse index entries, symlinks,
hardlinks, nonregular files, and unrepresentable paths still refuse rather
than being silently omitted. The output must be new and outside the source
tracker, including through symlinked parents. Without the flag, the existing
clean-tracker export is unchanged.

The capture is a private clean Git snapshot, not a change to the source.
The generated snapshot's Git objects are packed before metadata admission,
so distinct captured files do not each consume a loose-object metadata entry.
This does not run maintenance on the source or raise its metadata limits.
The existing exporter takes its online database snapshot, applies the
coordination projection and credential scrub/scan, and builds the package.
Independent package validation, comparison with the captured tracker inventory,
and a final source-tracker recheck must pass before no-replace publication.
Owned temporary capture and staging directories are cleaned on refusal.
Temporary tracker captures and their Git indexes, historical exports, and
recovery-hook worktrees request owner-only `0700` at creation, before tracker
content is written; a more restrictive umask can narrow it.
A source-change refusal is not an automatic retry.

A coordination export refuses a source that holds private or private-capable
state: queued but unpromoted member requests, member-private job ownership,
shares, stall checks and job subscriptions, member assistants, app member
grants in any state (revoked tombstones included), app contexts, app team
defaults (`app-teams.json`), per-installation app record files under
`app-records/`, app conversations, chat attachments (`chat_files`, the legacy
workspace custody `.cadence/chat-files`, and the state `chat-files/`), chat
upload accounts (`chat_upload_accounts`), issue artifacts (`artifacts`,
`artifacts/`), member-private job specs (`assist_jobs/`), upload staging under
`wiki-uploads/`, human-room transcripts and membership, cloud-agent state (its
tables, a `provider=agenticos-cloud` alias or a `source=cloud_agent` message),
a recorded private delivery or publication, a publication comment in the
tracker, or a project whose `project.yaml` records `visibility: private`.
These are all data the coordination profile never carries, and each can hold
private work with no remaining grant, conversation or marker to classify it, so
presence refuses rather than omitting it behind the coordination label. Empty
or absent custody roots (`app-records/`, `chat-files/`, `artifacts/`,
`assist_jobs/`, `wiki-uploads/`, an empty `app-teams.json` object) stay clean;
an unreadable or unparseable one refuses.

Chat attachment custody has no single establishable root. The legacy PM-rooted
custody is `<pm dir>/.cadence/chat-files` (both the root and nested `pm/`
layouts are inspected). The operational custody is a per-user tree under the
workspace the daemon resolved from its captured provider environment; the
daemon persists no binding for it, and this process's `HOME`/`CADENCE_HOME`
would name a different root, so it is never guessed. A store restore can
replace the database with an older copy while that root keeps attachment bytes
no surviving row names, so an empty `chat_files` or `chat_upload_accounts`
table does not prove it empty. Proving absence needs a complete,
restore-surviving record of every operational workspace this store has ever
used, and no such record exists: a forward-only sidecar or the current
environment cannot establish history. An otherwise-clean source therefore
refuses unless the operator states the fact for that source with
`--attest-chat-custody-absent`. The flag records the assertion in the
manifest's `package_exclusions`; it never overrides a classifiable private
record, which still refuses. Without it, a source that holds no private row
still refuses, because an unknown root cannot be proved empty.

The profile carries no ownership, grants, conversations or receipts for that
work, so packaging it would expose the work without its provenance.
Classification runs on the live store before any snapshot copy is written — a
refusal creates nothing at all — and again on the private snapshot after the
catalog check, before the projection or any tracker blob is copied. Because the
store snapshot, the pinned tracker tree and the private ledger are not one
atomic snapshot, the source is classified once more after the package is
complete, and the ordinary export also re-proves the tracker is still the clean
pinned revision; private work or a moved tracker observed during packaging
refuses publication. Private content that appears after that re-check is not in
the package. A refusal names the classes found — never a member, request, job,
conversation, project or file — publishes no package, and leaves the source
store, tracker and state directory unchanged. The check covers the classes that
leave evidence in the store, the tracker tree or the state directory; it does
not claim to detect arbitrary private text that left no row, ledger record or
marker. Keep the source workspace as the record of that private work and export
a workspace that holds none of it. A record that cannot be read or decoded
refuses too: an unreadable policy is not a public one.

`inspect-portable` and every restore apply the same rule to the package. The
package's PM root is derived from its verified member inventory, not from the
manifest field, and a mismatch refuses; a project-shaped record the carried
root cannot authorize refuses even when no `pm.yaml` is present; a staged store
that carries an app conversation, a human-room topic or a cloud-agent marker,
and a tracker that carries a publication comment or a private or undecodable
project record, refuse instead of being imported with their grants and
receipts left behind. Each tracker member is read once and that same buffer is
hashed and classified — on export into the package, on inspection, and on the
staged restore before publication — so a concurrent replacement cannot show a
public blob to the classifier and a private one to the hash.

The coordination projection still removes any residual cloud-agent or
human-room rows in one transaction
on the private database copy, as defence in depth behind that classification.
Foreign keys remain enabled; their checks are
deferred until commit so that removal does not
fail on an intermediate state. A foreign-key failure at commit refuses the
export without publishing a package. The source database is unchanged.

Credential scanning treats the exact CLI flag `--author` as attribution,
not an authentication argument. Sensitive argument names and `AUTHOR=...`
assignments retain their credential checks. Recognizable provider tokens
still refuse, including when supplied as `--author` values.

History remains strict by default: credential-bearing message bodies refuse
export. With explicit operator consent, add `--redact-history-secrets` to a
`--portable` export (with or without `--snapshot-working-tree`) to sanitize
UTF-8 text in `messages.body` on the private copy only. The existing redactor
replaces credential-shaped spans, including warn-only findings and private-key
blocks, so this deliberately trades exported-history fidelity for sanitization.
Source history, message IDs, structured fields and tracker files are unchanged.
Non-text and invalid-UTF-8 bodies are not handled by this extra pass; all cells
still face the normal final scan. Credentials elsewhere still refuse export.

```sh
cadence export --state-dir /path/to/source-state \
  --portable --tracker /path/to/source-tracker \
  --snapshot-working-tree --redact-history-secrets --out /private/new-package
```

Redaction runs before the private-copy `VACUUM` so old bytes are not retained
in freed pages. The manifest and both export/inspection receipts report
`redacted_message_bodies`: a number (including zero) records opt-in and counts
changed bodies, not credential occurrences; a missing manifest field or null
receipt field means no opt-in. Exclusions disclose the transformation. This
metadata is exporter-declared provenance, not proof of source fidelity, and
does not bypass inspection, import admission, or any other credential check.

Portable `pm.yaml` validation accepts tracker metadata plus the native closed
`pi`, `host`, and `hosted` configuration sections. Files are copied byte for
byte, including comments; settings are not stripped or reserialized. Unknown
fields and non-mapping runtime sections refuse. Blocking credential findings
in raw configuration text or decoded runtime string values refuse export,
inspection, and inactive restore without echoing the values.

These sections remain configuration data, not credentials or permission to
start executors or acquire a lease. Inactive guards remain in force. Receivers
must include this configuration decoder: older builds can reject these keys
even when the portable format and database schema versions match.

Success prints JSON with `manifest_sha256`, `exporter_revision`, schema,
tracker revision, member count/bytes, exclusions, and `source_capture`
(original HEAD, snapshot HEAD, file/byte counts, inventory SHA-256 and capture
policy). Keep this receipt privately alongside, not inside, the package. The database and
tracker are **not a transactionally atomic snapshot**; the receipt explicitly
sets `atomic_database_and_tracker=false`.

`inspect-portable` independently checks an existing package's exact file set,
paths, hashes and sizes, then SQLite integrity, catalog/schema and the
inactive authority exclusions. It refuses WAL-mode database headers before
opening SQLite, preventing sidecar writes into the supplied package; native
exports use rollback mode. It prints JSON and does not restore or start a
daemon. It uses the normal local command authorization path; `--org local`
avoids a saved remote-org default. It neither authenticates the producer nor
proves present-day source fidelity, and always reports `import_ready=false`.
Destination compatibility and owner authorization remain separate checks.

This is a **coordination package, not a full workspace backup**:
`full_workspace=false`. App/business data, credentials/grants, local
checkouts and runtime files are excluded; execution authority is removed
and imported actors/dispatch disabled. Private member work is not excluded
from a package that also carries the work itself: its presence refuses the
export, so a published package never publishes a private job, conversation or
grant without its provenance. Manifest SHA-256 detects changed
bytes, not a producer who rewrites both the package and its manifest.
Neither command grants an agent new source access or production privileges,
uploads data, imports a tenant, reconnects executors or activates a root.

## Hosted portable migration

`cadence --org <saved-org> restore --portable` uses the registered issuer's
`/v1/hosted-cadence/portable-migrations` API. It requires a compatible hosted
deployment, an enrolled CLI session and current workspace-owner membership;
the workspace header is a binding, not authority. Local controller admission
and activation are unchanged.

- `restore --portable /private/package --preflight` verifies the package
  locally and reads the destination binding without uploading or replacing.
- `restore --portable /private/package --request-id <stable-id>` uploads an
  inactive import. Keep the request id before sending anything.
- Add `--replace` and the exact `--expected-package-digest`,
  `--expected-destination-digest` and `--expected-generation` from preflight
  for an explicit replacement. The hosted service retains and verifies the
  old root before selecting a new epoch.
- `restore --portable --status <operation-id>` reads durable status.
  If the begin response was lost, use `--status request:<stable-id>`.
  Neither status form needs the source package or repeats a mutation.
- `restore --portable --rollback <operation-id>` restores the retained root
  with the **original** `--request-id` and the current destination digest and
  generation from status. Rollback is a separate, explicitly bound action.

The remote destination digest binds workspace/root/generation/lease facts;
it is not a checksum of destination file bytes. Retained-root byte verification
is separate. Uploads use the sealed packed-v1 member inventory and are checked
against the local manifest; the client sends each step at most once. Before any
manifest or pack upload, the
client reads `GET /:operationId/inputs` and skips only the manifest and packs
the server reports as durably completed. Untouched pending spans upload under
the same operation and request id. An unknown or unrecognized input effect
stops the upload with no re-send; recover with `--status <operation-id>`
(or `--status request:<stable-id>`), never by inventing a new id or repeating
an upload. Packages above 19,998 logical data members are refused; the
manifest's own inventory entry is the 19,999th.

Imports, replacements and rollbacks remain execution-disabled. A replacement
does not manufacture native activation receipts, enable imported actors or
start a master; ordinary wake/store access remains held. A completed mutation
must carry its terminal receipt. Pending, failed and unknown outcomes exit
nonzero; a successful status query can report any recorded phase without
claiming that the migration completed.

### Offline activation (AOS-339)

A hosted workspace whose root is replaced stays inactive: the imported snapshot
carries the native `committed_inactive` marker, and the daemon refuses to start
on it. An applier container cannot reach the live controller's operator
connection, so the activation runs offline, on a destination that does not yet
exist:

- `restore --portable <package> --activate-preflight` is read-only. It prints
  the package digest and the exact `required_reconciliation` list (every
  non-terminal message, job, task and monitor with its current status). Nothing
  is written.
- `restore --portable <package> --state-dir <new-dir> --activate-disabled
  --reconciliation <file>` restores the package into `<new-dir>` and activates
  it in one step, manual mode with execution disabled. `<new-dir>` must not
  exist; an existing empty directory, a managed root or a live state dir is
  refused before any write, and a refusal leaves no destination behind. The
  reconciliation file names every row from the preflight, each `retain_inert`;
  a missing, extra, duplicate or wrong-status entry refuses.

The output starts fenced: the daemon admits the root, opens the store without a
restart sweep, starts no actor and refuses every RPC outside the read-only
allowlist. The live `--activate` form (a controller operator connection, on an
existing root) is unchanged and remains the only path for a root that already
exists.

## Exit codes

A failure prints one JSON object on stderr (`{"error", "kind"}`) and exits
with the code for that kind. The table — code, kind, meaning and whether a
retry is safe — lives in `skills/cadence/SKILL.md` under "Errors and exit
codes"; it is the one copy, so this file does not repeat the numbers.
Verbs that wrap another program pass its exit code through, and `--help`
and `--version` exit 0.
