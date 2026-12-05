<p align="center"><img src="ui/public/icon.svg" width="112" height="112" alt="Cadence icon"></p>

# Cadence

Run work with agents and people on one board, from a written goal to verified
delivery.

A person or an agent can start an issue. The project’s
[delivery policy](docs/guides/delivery.md) determines when review and approval
are required. An issue is complete when its agreed outcome is verified.

Cadence runs as a **hosted workspace** (a board at `<slug>.cadencecloud.app`) or
as a **native install** on your own machine. Start hosted unless you need your
work to stay local.

**Development stage:** implementation in progress. Provider support is an
acceptance-tested capability, not a promise of universal session attachment.

## Start hosted

Teammates do not need to install anything. Open the invitation, sign in with the
address that received it, choose **Join company**, then **Open app**.

For terminal access without a daemon, follow the
[client-only installation guide](docs/INSTALL-AGENT.md#client-only-installation-cad-1425).
Add `$HOME/.local/bin` to your `PATH` if needed.
Use `cadence-client register` to create and sign in to a new workspace, or
`cadence-client login <slug>` to sign in to an existing one. Then use the
workspace slug in each hosted command:

```sh
cadence-client --org <slug> issue ls --open
```

The client-only installer uses `gh` to verify build provenance.
Use `cadence-client update` to update that installation.
To run agents on your computer, follow the separate
[runner setup guide](docs/guides/hosted-workspace.md#connect-a-computer-optional).

## Run locally on Linux

A native install keeps the tracker, daemon and board on one Linux host.
Prebuilt releases support x86_64 and ARM64:

```sh
curl -fsSL https://github.com/favcrm/cadence/releases/latest/download/install.sh -o install.sh
sh install.sh
"$HOME/.local/bin/cadence" --version
```

The installer verifies archive and binary digests and the version. Add
`$HOME/.local/bin` to your `PATH` if needed, then run:

```sh
cadence setup --local
cadence ui login
```

Local setup starts the daemon and board. Open the one-time link printed by
`cadence ui login`. Daemon and board operation are not supported on macOS;
use the client-only route for hosted work on Apple Silicon. See
[native installation](docs/INSTALL-AGENT.md) for platform requirements and
[operator updates](docs/INSTALL-AGENT.md#updates-and-current-limits) for an
existing native install.

### Build from source

From the repository root, use the [pinned Rust toolchain](rust-toolchain.toml)
with rustup. To embed the board, install Node 22 and Bun 1.4.4 and build the UI
before installing the CLI package:

```bash
bun install --cwd ui --frozen-lockfile
bun run --cwd ui build
cargo install --path crates/cadence-cli --locked --bin cadence --features ui
```

For the CLI without embedded board assets, use
`cargo install --path crates/cadence-cli --locked --bin cadence`. To serve a
separately built board with that binary, pass `--dist /path/to/ui/dist` to
`cadence ui start`.

## What it gives you

- **Durable messaging** — every assignment, acknowledgement and result is a
  persisted message; delivery and reporting survive restarts.
- **Real endpoints** — owned tmux panes for TUI providers (Devin, Cursor,
  Claude `--tui`) and managed headless endpoints (Codex ws, Claude
  stream-json, Pi rpc via `join <pm> pi`); sessions resume by their
  native ids.
- **A git-backed tracker** — issues are Markdown files in a private repo
  (`~/.cadence/tracker` on a fresh install, `~/pm` on an existing one);
  every write is one commit, `issue log`/`blame` work from git alone.
- **Verified delivery** — for code changes, the project policy can require
  reviews and approval on the exact revision being delivered. See
  [Delivery](docs/guides/delivery.md).
- **A board** — read/write SPA + JSON API on loopback; one writer
  implementation behind CLI and API alike.
- **A sandbox** — `cadence dev up` (alias `sandbox`) runs a disposable second
  instance with its own state dir, tracker and port.

## Documentation

- [First run](docs/FIRST-RUN.md) — choose a hosted or local setup.
- [Hosted workspace guide](docs/guides/hosted-workspace.md) — work with teammates,
  run agents and use workspace apps.
- [App catalog](docs/guides/app-catalog.md) — find, install and update apps.
- [CLI guide](docs/CLI.md) — command concepts. Use `cadence help <verb>` for
  options supported by your installed version.
- [Release record](docs/RELEASING.md) — packaged platforms and release contents.

## Contributing

Start with [CONTRIBUTING.md](CONTRIBUTING.md) for lane setup, builds and checks.
The [architecture map](docs/ARCHITECTURE.md) describes ownership across the
Rust workspace (`crates/` and `src/`), board (`ui/`) and shared contracts.
Use the [worktree lifecycle guide](docs/WORKTREE-LIFECYCLE.md) for lane cleanup.

## Company outputs

For proposals, quotations, reports and letters, give the drafting agent the
[Company outputs skill](skills/company-outputs/SKILL.md). It uses approved
templates and reference material to create drafts, and can save a result as a
reusable template. Drafting does not approve, issue or send the output.

## Hosted platform & documentation

Cadence powers the hosted **AgenticOS** workspace at
[agenticos.hk](https://agenticos.hk/), pairing this execution board with
multi-agent team coordination, an approval guard before external actions, and
installable business apps (`CRM`, `WABA`, `Works`, and `Meeting Minutes`) at
[agenticos.hk/apps/](https://agenticos.hk/apps/).

Full platform guides, Workspace MCP setup instructions, and host contract
references live at [docs.agenticos.hk](https://docs.agenticos.hk/).

## Principles

- Preserve native session identity and visible terminal conversations.
- Separate terminal submission, explicit acknowledgement and verified work.
- Persist messages and events; stop on uncertain execution instead of replaying edits.
- Keep provider permissions intact and source state outside the repository.
- Review the exact worker revision before calling a task complete.

## License

MIT. This project is not affiliated with provider vendors or other projects named Cadence.
