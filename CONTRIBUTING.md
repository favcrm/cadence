# Contributing to Cadence

Read [project context](docs/START-HERE.md), the affected row of the
[architecture map](docs/ARCHITECTURE.md), and [AGENTS.md](AGENTS.md) before
starting. The source tree contains the contributor references; additional local
session notes and design plans are not required to navigate a fresh clone.

## Start one lane

Fetch `origin`, then separately search all PR states by issue ID and topic:

```bash
git fetch origin
gh pr list -R favcrm/cadence --state all --search "<ISSUE-ID>"
gh pr list -R favcrm/cadence --state all --search "<TOPIC>"
cadence issue start <ISSUE-ID> --base origin/main
```

Stop if another PR already covers the work. Use the printed lane worktree and
its private target directory. Repeat the fetch and both searches before every
push. Native agents obtain identity with `cadence self` and follow their
briefing; an external session must not borrow a native alias or turn token.

## Fast feedback

Use the checkout’s [pinned Rust toolchain](rust-toolchain.toml) with
rustfmt/clippy, and Python 3.11+ for script checks. For the board, use Node 22
and the Bun version pinned in [ui/package.json](ui/package.json).
Install UI dependencies with `bun install --cwd ui --frozen-lockfile`.
The [nextest installer](scripts/install-cadence-nextest) and
[runner](scripts/cadence-nextest) pin and verify the test executable.

Cheap navigation and formatting checks run without compiling Rust:

```bash
python3 scripts/check-doc-links.py
python3 -m unittest discover -s scripts -p 'test_check_doc_links.py'
rtk proxy cargo fmt --all -- --check
```

For UI changes, run `bun run --cwd ui typecheck`, `bun run --cwd ui test:url-state` and
`bun run --cwd ui build`. Despite its name, `test:url-state` covers the compiled
frontend test directory. Use `bun run --cwd ui test` when that alias is available in
the checked-out package scripts.

Select the affected Rust target and a meaningful filter, and run it on Boat.
Use the daemon library for daemon tests and `suite` for CLI integration:

```bash
scripts/boat-build -- cargo test --locked --features test-seam -p cadence-daemon --lib <FILTER> -- --test-threads 1
scripts/boat-build -- cargo test --locked --features test-seam -p cadence-cli --test suite <FILTER> -- --test-threads 1
```

`scripts/boat-build` keeps one sandbox for this worktree. The first run sends a
shallow git snapshot plus the tracked patch; later runs send the patch only.
`git add` new files first. Prefer `cargo check` when you only need a
compile. The sandbox lifecycle, snapshot and quota are in
[DEV-CYCLE.md](docs/DEV-CYCLE.md) ("One entry point, executed on Boat").
Required CI, review and operator approval stay authoritative.

The `cadence-agent` dev profile reuses compiler state between edits. Each
worktree keeps its own incremental state, so repeated checks trade disk space
for faster rebuilds. Use `CARGO_INCREMENTAL=0` on the Cargo invocation for a
one-off check or when disk is constrained:

```sh
scripts/boat-build -- env CARGO_INCREMENTAL=0 cargo check --locked -p cadence-agent --lib
```

Opting out does not remove existing incremental artifacts. Dependency, test,
CI and release builds keep their existing non-incremental settings.

In the single-job [CAD-1904 measurement](https://github.com/favcrm/cadence/pull/2500),
with dependencies already built, the first library check took 44.63 s without
incremental compilation and 46.88 s with it. Two warm edits took 37.51 s and
36.25 s without it, versus 8.97 s and 8.71 s with it. Warm peak sampled
process-group RSS was 2,556–2,578 MiB without it and 1,679–1,692 MiB with it.
After both edits the check target was 287 MiB without it and 773 MiB with it.
The extra 486 MiB is a sizing example, not a limit on long-lived lanes.
Fully cold incremental builds and combined disk growth across lanes were not
measured. Opt out on one-off lanes or when shared disk is tight.

The check rebuilt both source edits, caught a deliberate compiler error, and
passed after restoring the source. A focused library test built without
incremental compilation; opting out reused that test binary. There is no
measured test-build speedup.

A local compile is the exception, for a binary that has to run here (`cargo
run`, a board smoke, a release artifact). It still takes a build slot and
`CARGO_BUILD_JOBS=4`. `CADENCE_PRE_PUSH_LOCAL=1` is the emergency path for
the push hook. Keep host-wide sccache enabled for that local exception
(`SCCACHE_DIR` forced to `~/.cache/sccache` in `~/.cargo/config.toml` so a
lane tmp `XDG_CACHE_HOME` cannot steal port 4226); only use the documented
one-off `RUSTC_WRAPPER=` diagnostic after a strange local build failure. The
Boat sandbox does not use the host sccache. Shared model changes also require
compilation of all affected targets: a narrow behavior selection cannot find
an incompatible initializer in another test crate.

On a shared Cadence host, a local exception obtains build/test admission
before compilation. Use an authenticated `cadence build-slot run test --
<command>` when your native endpoint can hold a slot. Callers without a pane
use an authorized project recipe through `cadence build-slot launch <RECIPE>
--project cadence --worktree <LANE>`.
Check `cadence build-slot --help` and the project's configured recipes; recipe
names are project configuration, not universal commands. The admitted focused
test recipe for external reviewers — exact `build.recipes` proposal, fixed
invocation and runbook — is documented in
[docs/EXTERNAL-TEST-RECIPE.md](docs/EXTERNAL-TEST-RECIPE.md). If identity or recipe
configuration refuses admission, report that blocker to the operator rather
than running an unadmitted build. A suite lock is separate from build admission.

Ordinary `scripts/cadence-nextest list` can compile test binaries: it skips test
execution and the host suite lock, so obtain build admission first. The shell
checks [test-cadence-nextest](scripts/test-cadence-nextest) and
[test-cadence-nextest-activation](scripts/test-cadence-nextest-activation) also
build and run temporary Rust fixtures and need build/test admission. Source
navigation and explicitly fake Python checks do not compile Rust; do not assume
every script check is compilation-free.

## Fixture isolation and test tiers

For feedback on one retained case, run it through the live suite:
`scripts/cadence-nextest -E 'test(=name)'` locally, or the `stress` workflow on
ephemeral runners for repeated runs. This does not retry required CI or replace
local build admission; the separate mutation workflow still requires a
deliberate assertion failure.

Do not loop a flaky test more than 10 times on the shared host. Use the stress
workflow instead (the branch must contain `stress.yml`):

```bash
gh workflow run stress.yml -R favcrm/cadence --ref <branch> -f filter='test(=name)' \
  -f features=test-seam -f count=30 -f copies=4 -f load=true -f stop_on_fail=false
```

Then watch the run and download `stress-failures-*`. `count` is 1-200, `copies`
1-8, with a 120-minute cap per copy.

Fixture daemons and boards use a short `/tmp/<lane>` root for HOME, XDG paths
and TMPDIR: Unix socket paths cannot exceed 107 bytes. Pass through the real
`RUSTUP_HOME` and `CARGO_HOME` so an isolated HOME can resolve the toolchain.
For `scripts/run-result-tests` and direct `scripts/cadence-nextest` runs,
set `CADENCE_SUITE_LOCK` to the host's designated **absolute** suite-lock path.
Both runners use `scripts/suite-lock-config`; neither invents a per-run path.
Isolated CI continues to supply its explicit runner-temp lock. On shared hosts,
all cooperating suites must use the same file; a per-lane lock coordinates
nothing. Do not delete or replace that file while a caller might hold it.

`CADENCE_SUITE_LOCK_WAIT_SECS` bounds shell-runner acquisition: whole seconds
from 0 to 86400, default 3600; zero refuses contention immediately. The wrapper
reports the path/wait limit to stderr and exits 75 if acquisition times out.
Executed commands retain their own exit status, so exit 75 alone is not proof
of a lock timeout. The wait setting does not reach Cargo/test commands.

The nextest wrapper owns the flock and prevents nested acquisition/descriptor
leaks in children. A full `cadence review` owns its lock instead, using the
review configuration's deadline. Nextest `list` skips the suite lock but still
needs build admission if it compiles. Plain `cargo test` does **not** acquire
this flock merely because the variable is set: fully isolated focused Cargo
checks use build/test admission and fixture isolation, not an implied mutex.
The suite lock is advisory coordination, separate from admission and identity.
Use ports 3110–3199 for boards you start and preserve production services.

## Isolated board development

Use a source-built sandbox for local work after the hosted coordinator becomes
authoritative. The sandbox creates its own tracker, daemon state and board; it
refuses the production state and port. Pick a free port in 3110–3199 and a
short temp root (Unix socket paths have a length limit):

```bash
export CADENCE_SANDBOX_ROOT="$(mktemp -d /tmp/cadence-dev.XXXXXX)"
export CADENCE_DEV_BOARD_PORT=3117
export XDG_CONFIG_HOME="$CADENCE_SANDBOX_ROOT/config"
mkdir -m 700 -p "$XDG_CONFIG_HOME"
unset CADENCE_TOKEN CADENCE_ISSUER CADENCE_ORG
bun install --cwd ui --frozen-lockfile
bun run --cwd ui build
# Local exception: the board process runs on this host. Take a build slot.
CARGO_BUILD_JOBS=4 cargo build --locked --features ui
./target/debug/cadence sandbox up dev --port "$CADENCE_DEV_BOARD_PORT"
bun run --cwd ui dev --host 127.0.0.1
```

Open the Vite URL printed by the final command. UI edits reload there without a
Rust build or cloud deployment; `/api` proxies only to the selected sandbox
board. The Vite development command refuses a missing or out-of-range
`CADENCE_DEV_BOARD_PORT`, including the production port 3010. For Rust edits,
leave Vite running, then rebuild and restart the sandbox:

```bash
# Same local exception: the rebuilt binary has to run on this host.
CARGO_BUILD_JOBS=4 cargo build --locked --features ui
./target/debug/cadence sandbox down dev
./target/debug/cadence sandbox up dev --port "$CADENCE_DEV_BOARD_PORT"
```

Repeat that backend cycle after each Rust edit, with build-slot admission on
shared hosts; Vite reconnects when the board returns. For CLI experiments in
another terminal, export the same `CADENCE_SANDBOX_ROOT` and isolated
`XDG_CONFIG_HOME`, unset `CADENCE_TOKEN`, `CADENCE_ISSUER` and `CADENCE_ORG`,
then use `./target/debug/cadence sandbox env dev` and export its printed values
before issuing commands. These steps isolate the Cadence login record and
`CADENCE_TOKEN` from the sandbox. At the end, run
`./target/debug/cadence sandbox down dev`; the temp root remains available for
inspection and can be removed later by its owner.

Choose tests by the changed contract:

- Pure state/decision tests give quick feedback without process startup or waits.
- Focused integration tests prove process, socket, HTTP and persistence wiring.
- [Changed-tests](.github/workflows/changed-tests.yml) runs the affected daemon
  and CLI integration tests on a PR. The [suite workflow](.github/workflows/tests.yml)
  runs on a schedule and on demand. Default-feature checks retain real
  caller-identity coverage; `test-seam` must not appear in release builds.
  The `ui` feature embeds a built SPA, so do not use `--all-features` as a
  substitute for selecting the right test features.

Retain real timing budgets and operator-lineage proofs. A new or changed
enforced rule ships with one independent acceptance check proving the bad
case is refused, including on the HTTP peer when applicable (AGENTS.md
"Gates and security work"). Do not weaken assertions, skip tests
or add retries to obtain a green result. Rerun a loaded-host timeout alone before
concluding it is a product failure.

## Review and delivery

The [review recipe](cadence-review.toml) declares preparation, ordered gates,
isolated/stress reruns and the full suite. The
[CI workflow](.github/workflows/ci.yml) defines required merge-queue checks.
Use `cadence review <PR>` with the configured host suite lock and admitted
resources for a full review. It reads the recipe from the PR's base revision;
a recipe edited on the candidate branch does not override that trust boundary.
`--no-full` is partial feedback, not full-suite evidence.

The full-suite command is `scripts/cadence-nextest --all-targets --features test-seam`;
an isolated case uses `scripts/cadence-nextest --features test-seam --test <TARGET> -- <TEST> --exact`.
These retain pinned checksums, zero retries, non-empty selections and JUnit
evidence. Judge check exit codes through `rtk proxy`, not filtered output.

Editing `skills/cadence/SKILL.md` goes through review like any rule file.
`src/skill.rs` embeds it; daemon startup and `cadence update` sync it to hosts and
`cadence skill install` repairs a host. Verify the source, installed and embedded
copies, since an older binary can overwrite a local edit. Notify affected agents
at their next task boundary; a running session does not reload it.

Update the owning contract and examples with behavior changes. Check navigation
with `python3 scripts/check-doc-links.py`; it uses Git's tracked inventory, so
an ignored local document cannot satisfy a link. It checks paths, not external
sites or heading fragments.

Post the six-field reflection (expected, evidence, cause, correction, lesson,
next) to the ticket. Hand a fresh-session review (a non-author session with no
inherited context, including a subagent; AGENTS.md "Review") the exact committed
head and PR, with a brief that points at the change and not at your conclusions.

Delivery is the operator's act. You check readiness with
`cadence --org <org> delivery check` and hand the PR over; you never approve,
enqueue or run `gh pr merge`, except `gh pr merge <n> --disable-auto` before
changing a queued head (AGENTS.md "Merging"). The route, the Browser QA rule and the
auto-merge precaution before changing a queued head are in AGENTS.md "Review"
and "Merging".

After your PR merges, finish the ticket and release your lane as AGENTS.md
"Finish" describes. That is the one procedure; do not follow another copy.
