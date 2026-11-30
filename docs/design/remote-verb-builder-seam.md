---
title: Request-builder seam for the remote verb dispatcher
version: 1.0-draft
date: 2026-11-30
status: Draft for review — not approved for implementation
tickets: CAD-2946 (this note), CAD-2945 (S1b implementation)
source: main at c2c6008ecfb1e8127e054d2f0b665e344745e784
---

# Request-builder seam for `verb_for`

S1b of `docs/design/cadence-module-audit-and-refactor-20261130.md` splits the two
remote-transport modules. This note covers the half that is a runtime design
problem rather than a file move: the hosted verb dispatcher in
`src/cli/remote.rs`.

## Measured shape

- `fn verb_for(command: &Commands, command_path: Option<&str>) -> Result<(&'static str, serde_json::Map<String, Value>)>`.
- It spans `src/cli/remote.rs:62–1954` — 1,892 lines.
- `Commands` has 84 top-level variants; the dispatcher touches 18 families
  (`Issue` appears 22 times in the body, then Agent/App/Project/Message/Master/
  Inbox/Delivery and single-variant arms).
- It is already partly extracted, which proves the pattern: `wiki_for`,
  `issue_query::args`, `issue_text::edit_args`, `merge_gate`,
  `review_assignments`, `blob_cat`, `media_artifact`, `document_template`.
- Commands handled *outside* it: `Org` and `Support` in `run_with_finish`, and
  the `Settings`/`Master` managed-caller guard there. Those stay.
- Its only production caller is `run_with_finish` (`src/cli/remote.rs:3436`);
  the rest are `read_contract_tests` cases (`~4270` onward), including verb and
  refusal assertions.

The arms build `(verb, args)` and read local inputs inline: `--file` with a
64 KiB cap (delivery policy), stdin through `read_stdin_remote`, and
`command_path` for `unavailable`. Any seam must keep those effects and their
exact messages.

## Proposed seam

One builder per family, returning the same tuple the dispatcher returns:

```rust
pub(super) type Built = (&'static str, serde_json::Map<String, Value>);

pub(super) struct Ctx<'a> {
    pub command_path: Option<&'a str>,
}

// src/cli/remote/issue.rs, delivery.rs, platform.rs, …
pub(super) fn build(action: &IssueAction, ctx: &Ctx<'_>) -> Result<Built>;
```

`verb_for` becomes a match that selects the family and delegates:

```rust
fn verb_for(command: &Commands, command_path: Option<&str>) -> Result<Built> {
    let ctx = Ctx { command_path };
    match command {
        Commands::Issue { action } => issue::build(action, &ctx),
        Commands::Delivery { action } => delivery::build(action, &ctx),
        // …
        _ => Err(unavailable(command_path)),
    }
}
```

Rules:

- Builders take the family's action enum by reference; the dispatcher owns the
  `match`, so no arm re-matches the top-level command.
- Reads stay inline in this stage. Only the *duplicated* capped file read and
  stdin read become shared parent helpers (`read_local_file`, `read_stdin_remote`);
  no new trait or injected reader.
- `unavailable(command_path)` stays only in the dispatcher.
- Shared validators move with their family only when one family uses them;
  otherwise they stay in the parent.
- Moved code is not reformatted. The diff is a move plus `mod`/`use` lines, so a
  reviewer can read it as a relocation.

## Slices, in order

| # | Family moved | Notes |
|---|---|---|
| 1 | Delivery | Two arms, one `--file` read; establishes the pattern |
| 2 | Platform + Connection | Shares the platform handle/tool validators |
| 3 | Artifact/Blob/Media, WorkspaceSkill, Routine, Status | Small arms plus existing helpers |
| 4 | Agent, Team, Channel, Message, Send, Inbox, MyWork | Mostly argument mapping |
| 5 | Project, App, Master, Settings | Guards stay in `run_with_finish` |
| 6 | Issue remainder | Largest; `issue_query`/`issue_text` already extracted |

Each slice is one PR. A slice moves its arms verbatim, deletes them from
`verb_for`, and adds its module.

## Acceptance, every slice

- `cadence commands --all` is byte-identical before and after; the PR captures
  both outputs.
- `read_contract_tests` is unchanged and passes. No test is edited, skipped or
  deleted.
- No verb, argument, or refusal message changes; the moved text is the old text.
- `scripts/pre-push-check` plan and CI are green (fmt, clippy both feature sets,
  build, ui).
- The slice strictly shrinks `verb_for`; the final slice leaves it at or under
  120 lines and every family file at or under 1,500.

## Risks

- **Large diffs.** One family per PR, moves only; no opportunistic cleanup.
- **Borrowing.** Builders borrow the action; the dispatcher keeps ownership and
  drops the arm it just delegated.
- **Hidden cross-family helpers.** Promote a helper to the parent when a second
  family needs it; never copy it.
- **Exact strings.** Several tests assert refusal text and `command_path`
  wording; the seam must not rewrite them.
- **Review load.** Six small PRs beat one enormous one; the gate is unchanged.

## Non-goals

- No CLI, verb, argument or refusal change; no new public API.
- No `run_with_finish` restructure, no change to `Org`/`Support`/settings
  guards.
- No `src/remote_cli.rs` transport split here (S1b-2).
