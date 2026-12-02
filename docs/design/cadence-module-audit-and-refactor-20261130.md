---
title: Cadence module-boundary audit and staged refactor plan
version: 1.0-draft
date: 2026-11-30
status: Draft for review — not approved for implementation
tickets: CAD-2937
source: main checkout at 6672164ed; origin/main at 57f34592ad9115af02dc40d911d60050f16ee2f9
---

# Cadence module audit and staged refactor plan

Source-verified against the checkout above. Line counts are from `git ls-files`
at that tree; the findings they support are structural and do not depend on the
few commits between the checkout and `origin/main`.

Tracked home: `design-plans/` is gitignored in this repository, so this plan
lives at the tracked, allowlisted path `docs/design/`. Every tracked design doc
carries its own `!docs/design/<file>` entry in `.gitignore`; this one does too.

## Why this document

Cadence works, but its build graph and review surfaces have grown around one
binary crate. A change anywhere in `src/` rebuilds the whole 833k-line package,
and the largest files are wide enough that a reviewer cannot hold one in their
head. This plan records what is actually there, names the seams worth cutting,
and stages the work so every step is behaviour-preserving and provable with the
repository's existing checks.

It is deliberately conservative: no rewrite, no crate explosion, no new
tooling. Rust guidance used here is the stable, boring part of the ecosystem:
small crates with narrow public surfaces (Rust API Guidelines), workspace
dependency direction (Cargo workspaces), and integration tests that exercise
public behaviour rather than internal wiring.

## What was measured

| Measurement | Value |
|---|---|
| Tracked Rust lines / files | 875,363 / 1,169 |
| Lines outside `tests/`, `*tests.rs`, `*_acceptance.rs` | 726,887 |
| Root binary package `src/` | 833,388 lines |
| `crates/cadence-core` | 20,676 lines / 34 files |
| `crates/cadence-ops`, `cadence-daemon`, `cadence-ui` | 84 + 86 + 33 lines |
| `crates/cadence-cli` Rust sources | 0 (the binary lives at the repo root) |
| Test-heavy lines (875,363 − 726,887) | 148,476 |

Largest modules under `src/` (lines / files):

| Module | Lines | Files |
|---|---|---|
| `daemon` | 197,012 | 254 |
| `store` | 95,742 | 100 |
| `issue` | 86,182 | 134 |
| `ui` | 78,726 | 119 |
| `cli` | 59,294 | 121 |
| `adapter` | 34,129 | 42 |
| `platform` | 27,157 | 33 |
| `wiki` | 19,845 | 26 |

Largest production files:

| File | Lines | Note |
|---|---|---|
| `src/daemon/team_assistants_refusal.rs` | 9,228 | independent refusal acceptance, kept inside `src/` |
| `src/remote_cli.rs` | 8,892 | hosted transport |
| `src/cli/remote.rs` | 8,463 | first-party verbs over that transport |
| `src/daemon.rs` | 7,626 | supervisor + dispatch + state |
| `src/ui/serve.rs` | 4,830 | |
| `src/local_assignment.rs` | 4,781 | |
| `src/daemon/members_rpc.rs` | 4,612 | |
| `src/delivery/hosted_gate.rs` | 4,537 | gate evaluator, human-class |
| `src/store/connection_dispatch.rs` | 4,131 | |
| `src/review.rs` | 3,582 | |

Process I/O is spread out: 94 tracked files spawn `git`, 7 spawn `gh`, and 9
files read the checkout origin (11 call sites). CAD-2935 consolidated the URL
parser into `cadence_core::github::origin_slug`, now used from 10 call sites,
but each caller still builds its own command invocations and error mapping.

## Findings, strongest first

### F1. The build graph is effectively one crate

The workspace declares six members, but only `cadence-core` carries real code;
`cadence-ops`, `cadence-daemon` and `cadence-ui` are thin re-export shims and
the CLI binary lives in the root package. Every edit inside `src/` therefore
compiles one 833k-line unit, and CI pays that cost on each target (Linux, the
two cross-builds, and wasm for core). The extraction that would buy the most is
not "more crates" but moving pure, low-dependency domains out of the binary.

### F2. Two transport files, one concern

`src/remote_cli.rs` (8,892) and `src/cli/remote.rs` (8,463) implement the same
remote transport from two directions — client mechanics and verb dispatch —
and have grown by accreting verb families. `src/daemon.rs` (7,626) mixes boot,
dispatch and state, while `src/daemon/` already holds 254 files of RPC family
code. These are the three highest-leverage splits because their boundaries are
already visible in the call graph.

### F3. Acceptance and test code lives inside production paths

148,476 lines are test or acceptance code, but a large share sits in `src/`
(`tests/suite.rs` 20,228, `src/remote_cli/tests.rs` 11,231,
`src/daemon/team_assistants_refusal.rs` 9,228). That code compiles into the
library test target, is rebuilt with production edits, and widens the
changed-tests selection around files that did not change behaviour. The files
themselves are legitimate — the placement is not.

### F4. Process boundaries are repeated, not shared

94 files invoke `git` themselves. The parser was consolidated, but quoting,
environment isolation, failure classification and output decoding are still
re-implemented near each call site. A single process seam with an injectable
runner would let tests call the decision functions directly instead of
constructing repositories and subprocesses, which is the repo's stated testing
preference.

## Target shape

Dependency direction, top to bottom; arrows never point back up:

```text
cadence-cli (verbs)      cadence-ui (view models, wasm-safe)
        \                       /
         cadence-daemon (rpc server, sessions)
                     |
              cadence-store (state, sqlite)
                     |
              cadence-git / cadence-ops (process I/O)
                     |
               cadence-core (ids, URLs, policies, typed errors)
```

Rules once the shape holds:

- `cadence-core` stays dependency-light and wasm-safe (`core-wasm` CI).
- Process calls happen only in the process seam; no ad-hoc `Command::new`.
- One facade per axis (`issue::service`, `delivery::gate`); submodules private,
  `pub(crate)` by default.
- Typed errors at crate edges; no stringly-typed error crossing a boundary.
- Production files stay at or below 1,500 lines; acceptance files never live in
  `src/`.

## Staged plan

Each stage is one reviewable PR (or a small series), behaviour-preserving, and
verified by checks that already exist. No stage weakens a test or a gate.

### Guardrails (review practice, not a stage)

The file budget and the "acceptance files live under `tests/`" rule are review
practice: reviewers name them when a PR crosses them, and existing PRs are not
retro-fitted. Turning either into a scripted refusal is a gate change and gets
its own ticket with an acceptance test (the repository's rule for a rule a
script enforces); this plan does not assume it.

### S1a — Finish the process seam

Move the remaining origin reads (`backup`, `issue::cloud`, `issue::doctor`,
`finish::git`, `finish::hosted`, `reconcile::probe`, `issue::sync`,
`test_queue`) onto `cadence_core::github` plus one command runner in
`cadence-ops`. Acceptance: the four CAD-2935 acceptance tests still pass
unchanged, `cargo check` and clippy on both feature sets, no caller builds its
own `git remote get-url` invocation.

### S1b — Split the transport pair

Turn `src/remote_cli.rs` and `src/cli/remote.rs` into verb-family modules
(auth, issues, delivery, wiki, agents, platform) behind one facade each, keeping
the existing dispatch signature. Acceptance: CLI parse tests and the hosted
gate refusals (`cad2110`/`cad1946` families) pass unchanged; neither file
remains over budget; no verb changes its arguments or refusals.

### S1c — Split the daemon supervisor

Turn `src/daemon.rs` into `daemon/{boot,dispatch,state,supervisor}.rs` and group
the RPC families under `daemon/rpc/` matching the existing file names.
Acceptance: daemon unit tests plus the suite subset for RPC behaviour pass; no
JSON field, refusal or startup order changes.

### S2 — Extract only what the measurements justify

Extract `cadence-git` (process seam, URL parsing, status posting) from
`cadence-core`/`cadence-ops` first; it has the clearest dependency direction and
the most call sites. Consider `cadence-store` second, and only if its inbound
dependencies stay below what the daemon already needs. Do not extract a crate
that would create a cycle or force `cadence-core` to depend on I/O.

Acceptance: workspace builds for every CI target including `core-wasm`; `cargo
tree` shows no new cycle; the binary still links and the CLI surface is
unchanged.

CAD-2956 owns the Git increment: `cadence-git` holds checkout-origin command
policy, GitHub identity parsing and exact-head QA status posting. The native
agent still owns bounded child execution; ops uses that same origin adapter.
The new crate does not depend on a native Cadence crate or enter the core wasm
graph. `cadence-store` stays in place: `src/store/schema.rs` calls native
rollout migration authorization, and `src/rollout.rs` uses `Store`. The
provider registry is coupled to Store types as well. Break those dependencies
before making another crate.

### S3 — Test topology

Move acceptance modules to `tests/acceptance/*.rs` targets (or a
`cadence-acceptance` crate if the count justifies it) and keep unit tests
adjacent to the code they test. Acceptance: `changed-tests` still selects the
same coverage, the suite runs the moved targets, and no test is deleted or
weakened.

CAD-2961 moves the native task-take and persisted-settlement checks (CAD-2737
and CAD-2739) into `tests/acceptance/`, registered in the existing `suite`
target under `test-seam`. Their files and assertions are unchanged. The
selector's existing fallback for `tests/**` still runs both the suite and the
daemon test tree.

## Verification used by every stage

- `scripts/pre-push-check` (Boat) before each push.
- `cargo fmt --check`, clippy on both feature sets, the existing focused tests
  for the touched module.
- CI: build, clippy, ui, core-wasm, cross-builds, delivery-gate.
- A reviewer confirms the public verb surface and refusals are unchanged.

## Non-goals

- No big-bang rewrite, no behaviour change, no new public API.
- No crate extraction for its own sake; counts alone do not justify a crate.
- No test or gate weakening, and no moving of a check to make a split easier.
- No retro-fitting of open PRs; the budget applies to new work.

## Risks

- **Active lanes.** Many worktrees touch `daemon`, `store` and `issue`; splits
  will conflict. Mitigation: one axis per PR, rebase on `origin/main` before
  review, coordinate with open lanes listed in `tools/agent-worktrees.sh`.
- **Hidden coupling.** `pub(crate)` and globals may cross the proposed seams;
  measure with `cargo tree` and a compile of every target before claiming a
  split is clean.
- **wasm constraint.** `cadence-core` must stay wasm-safe; moving I/O into it
  would break `core-wasm` first.
- **Review load.** The gate is strict; a large move still needs the same
  reviews. Small stages are cheaper than one perfect design.

## Appendix — measurement commands

```bash
git ls-files '*.rs' | xargs wc -l | tail -1
git ls-files '*.rs' | grep -Ev '^(tests/)|(^|/)tests?\.rs$|_acceptance\.rs$|/tests/' | xargs wc -l | tail -1
git ls-files 'src/*.rs' 'src/**/*.rs' | xargs wc -l   # per-module aggregation
git ls-files '*.rs' | xargs grep -l 'Command::new("git")' | wc -l
git ls-files '*.rs' | xargs grep -l 'Command::new("gh")' | wc -l
git ls-files '*.rs' | xargs grep -l 'remote", "get-url"' | wc -l
```

References: Rust API Guidelines
(<https://rust-lang.github.io/api-guidelines/>) and Cargo workspaces
(<https://doc.rust-lang.org/cargo/reference/workspaces.html>).
