//! The Devin TUI profile: screen signatures, the `analyze` reduction,
//! launch argv, and session ownership proven through Devin's native
//! session locks.
//!
//! Native session ownership is *proven*, not assumed: the pane's
//! process tree must hold the flock at
//! `~/.local/share/devin/cli/session_locks/<session>.lock`. A lock held
//! by a foreign process means another TUI owns the session — open
//! refuses rather than taking it over, and a changed owner fails
//! closed.

use std::path::PathBuf;
use std::time::Duration;

use crate::adapter::{Probe, ProviderEnv};
use crate::error::{Error, Result};

use super::profile::{open_deadline_override, DraftView, TuiProfile};
use super::{descends_from, lock_holders, resolve_on_path, shlex_quote};

/// Bounded wait for the launched Devin TUI to take a native session lock.
const OPEN_DEADLINE: Duration = Duration::from_secs(30);
/// How much of the screen bottom counts as the menu region: a
/// numbered approval menu (~12 rows) plus the busy input box and
/// status bar that can stay visible below it, so the menu's own
/// chrome sits up to ~18 rows above the frame's end. Only the
/// menu-exclusive anchors below match inside it — transcript text
/// quoting a lone option label or legend fragment never counts.
/// (Busy is anchored tighter still: the status row directly above the
/// input box — see `analyze_devin`.)
const MENU_LINES: usize = 24;

/// Devin TUI screen signatures — THE one place they live. A provider
/// TUI update means editing this table, never the gate logic. Every
/// string is verbatim from the shipped binary or a live pane capture.
mod devin_screen {
    /// Glyph leading the input line (also the first option of an open
    /// approval menu — approval is checked before input parsing).
    pub const PROMPT: &str = "❭";
    /// The input line's placeholder text — presence means EMPTY input.
    pub const PLACEHOLDER: &str = "Ask Devin to build features";
    /// The input line's watermark while a turn runs — also EMPTY input.
    /// A submitted body echoes into the transcript and the input gets
    /// this placeholder; reading it as a staged draft would misjudge a
    /// healthy turn as unsubmitted (observed live with a ~3.6KB body).
    pub const BUSY_PLACEHOLDER: &str = "Guide Devin while it works";
    /// Spinner labels on the status row directly above the input box
    /// while a turn runs — `<label> · Ns (esc twice to interrupt)`.
    pub const SPINNER: &[&str] = &["Thinking", "Typing", "Running tools"];
    /// Interrupt hints on that same status row. Busy evidence only in
    /// that position: a `Did you know` tip in the region can quote the
    /// same strings and stays neutral.
    pub const INTERRUPT: &[&str] = &[
        "(esc again to interrupt)",
        "(esc twice to interrupt)",
        "Cancel agent (esc twice)",
    ];
    /// An open select/permission menu — the anchors below are
    /// menu-exclusive and a single match decides alone: the
    /// selection footer's legend, which only ever renders on a menu
    /// (`↑↓ select · ↵ confirm · esc cancel` verbatim on the approval
    /// select, `↓↑ to select` on the directory-trust prompt). Anchors
    /// match on the trimmed row's leading glyph, so a transcript row
    /// quoting `↵ confirm` mid-sentence stays inert.
    pub const ANCHOR: &[&str] = &["↑↓ select", "↓↑ to select", "↵ confirm"];
    /// The directory-trust select's own legend — the only menu that
    /// draws `↓↑` (the approval select uses `↑↓`). Its row names a
    /// launch-blocking prompt: the pane is parked for an interactive
    /// trust answer, not a mid-turn approval.
    pub const TRUST_ANCHOR: &str = "↓↑ to select";
    /// Option labels and lone legend fragments — quotable inside a
    /// long transcript, so they only count as a cluster alongside real
    /// menu structure (a second hint, or numbered option rows).
    pub const HINT: &[&str] = &[
        "(Approve",
        " to select",
        "esc cancel",
        "Yes, switch to bypass mode",
        "No, keep",
        "always allow",
    ];
    /// TUI-side staged queue while busy (A26 sibling: text was staged,
    /// not dropped — still not safe to add to).
    pub const QUEUED: &[&str] = &["Press Enter to send queued messages"];
}

/// Leading characters Devin's TUI interprets before the prompt text —
/// observed live in a scratch pane (CAD-32): `/` opens the slash-
/// command menu, `!` switches to bash mode, `@` opens the file-picker.
/// `#` stays a literal draft and is deliberately absent.
pub const FORBIDDEN_PREFIXES: &[char] = &['/', '!', '@'];

/// A numbered menu option row: `· 3 Yes, …` or the `❭`-led selected
/// row. Returns the printed number so `approval_answer` can validate a
/// choice against the rows actually on screen.
fn option_line(line: &str) -> Option<u32> {
    let t = line.trim_start();
    let t = t
        .strip_prefix('·')
        .or_else(|| t.strip_prefix('❭'))?
        .trim_start();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !t[digits.len()..].starts_with(char::is_whitespace) {
        return None;
    }
    digits.parse().ok()
}

/// A footer/legend or option-label row matching hint `h` — anchored
/// on a legend glyph (`↑↓ select`, `↵ confirm`), a `·`-separated
/// legend cell (`· esc cancel`), an option row, or the trimmed row's
/// leading text — so a transcript quoting the same words mid-line
/// does not count.
fn hint_row(l: &str, h: &str) -> bool {
    if !l.contains(h) {
        return false;
    }
    let t = l.trim_start();
    t.starts_with(h)
        || t.contains(&format!("· {h}"))
        || option_line(l).is_some()
        || t.starts_with('↑')
        || t.starts_with('↓')
        || t.starts_with('↵')
}

/// A row carrying menu structure — a numbered or unnumbered option, a
/// `·`/`❭`-led select row, or an anchored legend/hint row. The menu's
/// own subject line (`Allow this tool call?`) is deliberately NOT one:
/// it is ordinary free text directly above the block.
fn menu_row(l: &str) -> bool {
    let t = l.trim_start();
    option_line(l).is_some()
        || t.starts_with('·')
        || t.starts_with('❭')
        || devin_screen::ANCHOR.iter().any(|a| t.starts_with(a))
        || devin_screen::HINT.iter().any(|h| hint_row(l, h))
}

/// A row that can belong to the live bottom frame — menu rows, the
/// box's `─`/`═` rules, the busy status row, a `Did you know`/`Tip:`
/// banner row, or transparent blank padding. Anything else is free
/// text: transcript output, `⏺`/`└` tool echoes, the menu subject.
fn frame_row(l: &str) -> bool {
    let t = l.trim_start();
    t.is_empty()
        || menu_row(l)
        || t.chars().filter(|c| matches!(c, '─' | '═')).count() >= 8
        || devin_screen::SPINNER.iter().any(|m| l.contains(m))
        || devin_screen::INTERRUPT.iter().any(|m| l.contains(m))
        || devin_screen::QUEUED.iter().any(|m| l.contains(m))
        || t.starts_with('✱')
}

/// The input line at row `i`: a `❭`-led row that is not a numbered
/// option, whose next non-blank row is never menu chrome — a real
/// select's `❭` highlight sits on option/legend rows, while the input
/// row sits on the box's bottom rule, the model bar, or nothing.
fn input_row(lines: &[&str], i: usize) -> bool {
    let t = lines[i].trim_start();
    if !t.starts_with(devin_screen::PROMPT) || option_line(lines[i]).is_some() {
        return false;
    }
    !lines[i + 1..]
        .iter()
        .find(|n| !n.trim().is_empty())
        .is_some_and(|n| menu_row(n))
}

/// The live menu region is the contiguous run of frame rows walking up
/// from the bottom — and it ends at the first free-text row. A real
/// permission menu renders inside the busy frame (option block, legend,
/// spinner, the `Guide Devin` box) with nothing but chrome between it
/// and the input row; a transcript quoting a menu verbatim sits above
/// the cut whenever the agent's own prose or an editable input row
/// intervenes. That position is the corroboration the legend text
/// cannot supply — a quoted `↑↓ select` is transcript text too, more
/// specific but not more trustworthy.
///
/// Residual: a quote that adjoins the busy frame verbatim — the
/// legend as the agent's last printed row, directly against the live
/// spinner and watermark box — is textually identical to a real menu
/// and still passes; closing that needs signal outside the screen
/// text (cursor position, provider state).
/// An EDITABLE input row — empty, placeholder, or a staged draft,
/// anything but the busy watermark — vetoes the region outright: a
/// real approval menu is modal and only ever renders above the busy
/// box, so menu-looking rows above a live editable `❭` are a quote,
/// and `answer` would key the choice into the draft.
fn devin_window<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let input = (0..lines.len()).rev().find(|i| input_row(lines, *i));
    match input {
        Some(i) => {
            let draft = lines[i]
                .trim_start()
                .trim_start_matches(devin_screen::PROMPT)
                .trim();
            if !draft.starts_with(devin_screen::BUSY_PLACEHOLDER) {
                // Editable input: no live menu can exist above it.
                return &lines[lines.len()..];
            }
            let mut start = i;
            while start > 0 && frame_row(lines[start - 1]) {
                start -= 1;
            }
            &lines[start..i]
        }
        // No input row on screen (a bare menu fragment): contiguous
        // frame rows up from the last row.
        None => {
            let mut start = lines.len();
            while start > 0 && frame_row(lines[start - 1]) {
                start -= 1;
            }
            &lines[start..]
        }
    }
}

/// The line naming what the menu asks: the last non-blank row above
/// the option list — a `└`-led command detail (`$ printenv FOO`) or a
/// bare header (`Allow this tool call?`).
fn menu_subject(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.trim_end().lines().collect();
    let last_opt = lines.iter().rposition(|l| option_line(l).is_some())?;
    let mut first_opt = last_opt;
    while first_opt > 0 && option_line(lines[first_opt - 1]).is_some() {
        first_opt -= 1;
    }
    lines[..first_opt]
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            l.trim()
                .trim_start_matches('└')
                .trim_start_matches('⏺')
                .trim()
                .chars()
                .take(100)
                .collect()
        })
}

/// Reduce a captured Devin screen to gate facts. The last `❭` line is
/// the input line; text after it that is not the placeholder is a
/// staged draft. Menus and busy markers win over prompt parsing — a
/// `❭` leads the first approval option too. Approval menus are only
/// read in the bottom status region (the transcript above can
/// legitimately print the same strings), and busy is anchored tighter
/// still: the busy watermark in the input line, or the status row
/// directly above the box — the spinner label or interrupt hint.
/// A `Did you know` tip in the region is neutral: it quotes the same
/// hints as documentation, never as a status row. The region is
/// anchored at the last NON-BLANK row — `capture-pane` pads the
/// capture to pane height, so a young session on a tall pane has
/// blank rows below the real content.
pub fn analyze_devin(screen: &str) -> Probe {
    let content = screen.trim_end();
    // The menu region is wider than the busy anchor: a numbered
    // approval menu can sit ABOVE a still-visible busy input box, so
    // its option rows and footer land up to ~18 rows above the frame
    // end. devin_window first cuts the region to the contiguous frame
    // chrome walking up from the input row — transcript quoting a menu
    // verbatim is separated from the live frame by the agent's own
    // prose, and an editable input row vetoes the region outright.
    // Anchors (the selection footer's legend, matched on the
    // trimmed row's leading glyph) decide alone inside the window;
    // hints (option labels, lone legend fragments) need real menu
    // structure beside them — numbered option rows or a second hint —
    // because transcript text can legitimately quote one.
    let menu_lines: Vec<&str> = content
        .lines()
        .rev()
        .take(MENU_LINES)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    // Only the contiguous frame chrome walking up from the input row
    // can be menu structure — a transcript quoting a menu verbatim
    // leaves the agent's prose between the quote and the live frame,
    // and an editable `❭` input row vetoes everything above it. The
    // quoted legend is transcript text too: more specific, not more
    // trustworthy.
    let menu_lines: &[&str] = devin_window(&menu_lines);
    let footer = menu_lines.iter().any(|l| {
        let t = l.trim_start();
        devin_screen::ANCHOR.iter().any(|a| t.starts_with(a))
    });
    let options = menu_lines
        .iter()
        .filter(|l| option_line(l).is_some())
        .count();
    let hints = devin_screen::HINT
        .iter()
        .filter(|h| menu_lines.iter().any(|l| hint_row(l, h)))
        .count();
    let approval_menu = footer || (options >= 2 && hints >= 1) || hints >= 2;
    // The directory-trust prompt is the one menu whose legend is
    // `↓↑ to select` — the launch-blocking cousin of the mid-turn
    // approval select. Named apart so `open` can report it instead of
    // waiting out the session-lock deadline.
    let trust_prompt = approval_menu
        && menu_lines
            .iter()
            .any(|l| l.trim_start().starts_with(devin_screen::TRUST_ANCHOR));
    let lines: Vec<&str> = screen.lines().collect();
    let prompt_idx = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with(devin_screen::PROMPT));
    let prompt_visible = prompt_idx.is_some();
    let draft = prompt_idx
        .map(|i| {
            lines[i]
                .trim_start()
                .trim_start_matches(devin_screen::PROMPT)
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    // Busy is decided by positive evidence tied to the input box: the
    // busy watermark in the input line itself, or the status row
    // directly above the box — the spinner label or interrupt hint.
    // Blank rows and the box's rules (which can carry embedded status
    // text like `(bypass permissions on)`) sit between the two and are
    // skipped; a `Did you know` tip in the region is neutral — it
    // quotes the same hints as documentation, never as a status row.
    let status_row = prompt_idx.and_then(|i| {
        lines[..i].iter().rev().find(|l| {
            let t = l.trim();
            !t.is_empty() && t.chars().filter(|c| matches!(c, '─' | '═')).count() < 8
        })
    });
    let status_busy = status_row.is_some_and(|row| {
        devin_screen::SPINNER.iter().any(|m| row.contains(m))
            || devin_screen::INTERRUPT.iter().any(|m| row.contains(m))
            || devin_screen::QUEUED.iter().any(|m| row.contains(m))
    });
    // The TUI-side send queue is its own fact: `Press Enter to send
    // queued messages` means text is staged mid-turn and one more
    // Enter flushes it into the running turn.
    let queue_pending =
        status_row.is_some_and(|row| devin_screen::QUEUED.iter().any(|m| row.contains(m)));
    let input_nonempty = !draft.is_empty()
        && !draft.starts_with(devin_screen::PLACEHOLDER)
        && !draft.starts_with(devin_screen::BUSY_PLACEHOLDER);
    // Defence in depth: the busy watermark in the input line is itself
    // a busy signal, checked before the status row so the reason stays
    // precise — and so the verdict survives even if the row ever falls
    // outside the capture.
    let watermark_busy = draft.starts_with(devin_screen::BUSY_PLACEHOLDER);
    let busy_marker = status_busy || watermark_busy;
    // The busy watermark also means the guide box takes steering text —
    // the `--nudge` path pastes there. A modal menu covers the box, and
    // a staged draft (watermark absent) must never be appended to.
    let steerable = watermark_busy && !approval_menu;
    let (idle, reason) = if trust_prompt {
        (
            false,
            "folder-trust prompt is open — answer it in the pane or re-join \
             with a trusted cwd"
                .to_string(),
        )
    } else if approval_menu {
        (
            false,
            menu_subject(content).unwrap_or_else(|| "approval menu is open".to_string()),
        )
    } else if watermark_busy {
        (
            false,
            "tui is busy (guide watermark in the input line)".to_string(),
        )
    } else if status_busy {
        (
            false,
            "tui is busy (status row above the input box)".to_string(),
        )
    } else if !prompt_visible {
        (false, "no prompt line visible".to_string())
    } else if input_nonempty {
        (false, "unsubmitted text in the input line".to_string())
    } else {
        (true, "idle".to_string())
    };
    Probe {
        idle,
        reason,
        input_nonempty,
        prompt_visible,
        busy_marker,
        approval_menu,
        trust_prompt,
        steerable,
        queue_pending,
    }
}

/// The Devin profile: `devin` CLI argv, native session locks under
/// `session_locks/`, and the Devin screen analyzer.
pub struct DevinProfile {
    /// `~/.local/share/devin/cli/session_locks` — overridable in tests.
    locks_dir: PathBuf,
    /// Absolute `devin` argv resolved at construction.
    command: String,
    /// `params.permission_mode` replayed into every launch argv —
    /// fresh and `-r` resume alike. `None` keeps Devin's own default.
    permission_mode: Option<String>,
}

impl DevinProfile {
    /// Resolve the profile from the environment: the locks dir
    /// (`CADENCE_DEVIN_LOCKS`, else the real `session_locks`) and the
    /// launch command (`CADENCE_DEVIN_COMMAND` used verbatim — tests
    /// pass `python3 mock.py <dir>` — else a `devin` found on PATH,
    /// shell-quoted for the pane shell).
    pub fn new(env: &ProviderEnv) -> Result<Self> {
        let locks_dir = env
            .var("CADENCE_DEVIN_LOCKS")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var("HOME").unwrap_or_default())
                    .join(".local/share/devin/cli/session_locks")
            });
        let command = match env.var("CADENCE_DEVIN_COMMAND") {
            Some(cmd) if !cmd.is_empty() => cmd,
            _ => resolve_on_path("devin").map(|p| shlex_quote(&p))?,
        };
        Ok(Self {
            locks_dir,
            command,
            permission_mode: None,
        })
    }

    /// Set the launch permission mode from the agent's stored params —
    /// replayed into every launch argv, fresh and `-r` resume alike.
    pub fn with_permission_mode(mut self, mode: Option<String>) -> Self {
        self.permission_mode = mode;
        self
    }

    fn lock_path(&self, session: &str) -> PathBuf {
        self.locks_dir.join(format!("{session}.lock"))
    }
}

impl TuiProfile for DevinProfile {
    fn name(&self) -> &'static str {
        "Devin"
    }

    fn launch_command(&self, resume: Option<&str>) -> Result<String> {
        let mut argv = self.command.clone();
        // `--permission-mode` is a top-level flag — it combines with
        // `-r` on resume exactly as on a fresh launch.
        if let Some(mode) = &self.permission_mode {
            argv.push_str(&format!(" --permission-mode {}", shlex_quote(mode)));
        }
        if let Some(want) = resume {
            argv.push_str(&format!(" -r {}", shlex_quote(want)));
        }
        Ok(argv)
    }

    fn exit_banner(&self) -> &'static str {
        "Devin exited. This pane will close."
    }

    /// The native session whose lock is held by a descendant of
    /// `pane_pid`, or `None` when the pane owns no session.
    fn owned_session(&self, pane_pid: u32) -> Option<String> {
        let entries = std::fs::read_dir(&self.locks_dir).ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(session) = name.strip_suffix(".lock") else {
                continue;
            };
            if lock_holders(&entry.path())
                .iter()
                .any(|&pid| descends_from(pid, pane_pid))
            {
                return Some(session.to_string());
            }
        }
        None
    }

    /// Adopt the pane's owned session, refusing a mismatch with the
    /// wanted one — a changed owner fails closed, never adopts.
    fn resolve_session(&self, desired: Option<&str>, found: Option<String>) -> Result<String> {
        match (desired, found) {
            (Some(want), Some(found)) if *want == found => Ok(found),
            (Some(want), Some(found)) => Err(Error::provider(format!(
                "pane owns session '{found}', expected '{want}' — \
                 changed owner fails closed"
            ))),
            (Some(want), None) => Err(Error::provider(format!(
                "pane does not hold the Devin session lock for '{want}'"
            ))),
            (None, Some(found)) => Ok(found),
            (None, None) => Err(Error::provider(
                "pane exists but owns no Devin session lock",
            )),
        }
    }

    /// Refuse takeover: a lock held outside our (future) pane means
    /// another TUI already owns the native session.
    fn refuse_takeover(&self, session: &str) -> Result<()> {
        if let Some(foreign) = lock_holders(&self.lock_path(session)).first() {
            return Err(Error::rejected(format!(
                "Devin session '{session}' is locked by another terminal \
                 (pid {foreign}); close it first — no takeover"
            )));
        }
        Ok(())
    }

    /// The pane owns `native` while a descendant of its pid holds the
    /// session lock.
    fn verify_ownership(&self, native: &str, pane_pid: u32) -> Result<()> {
        if lock_holders(&self.lock_path(native))
            .iter()
            .any(|&pid| descends_from(pid, pane_pid))
        {
            Ok(())
        } else {
            Err(Error::provider(format!(
                "pane does not hold the Devin session lock for '{native}'"
            )))
        }
    }

    fn open_deadline(&self) -> Duration {
        open_deadline_override().unwrap_or(OPEN_DEADLINE)
    }

    /// Devin's idle placeholder is verified against the live TUI —
    /// `probe.idle` is the readiness claim; no human `agent ready` is
    /// required for a plain send (CAD-520).
    fn probe_is_ready_claim(&self) -> bool {
        true
    }

    fn analyze(&self, screen: &str, _cursor: Option<(u32, u32)>) -> Probe {
        analyze_devin(screen)
    }

    /// The draft is the input box's interior: the last `❭` input row
    /// and any wrapped rows under it, down to the box's bottom rule.
    /// No rule below the input row means the box is cut off — the
    /// draft cannot be delimited, so the recovery refuses.
    fn draft_rows(&self, styled: &str) -> std::result::Result<DraftView, String> {
        let screen = super::sgr::strip(styled);
        let lines: Vec<&str> = screen.trim_end().lines().collect();
        let start = (0..lines.len())
            .rev()
            .find(|&i| input_row(&lines, i))
            .ok_or("no Devin input row on screen")?;
        let rule = |l: &str| l.chars().filter(|c| matches!(c, '─' | '═')).count() >= 8;
        let end = (start + 1..lines.len()).find(|&i| rule(lines[i])).ok_or(
            "the Devin input box has no bottom rule on screen — the draft cannot be delimited",
        )?;
        let mut rows = vec![lines[start]
            .trim_start()
            .trim_start_matches(devin_screen::PROMPT)
            .trim()
            .to_string()];
        rows.extend(lines[start + 1..end].iter().map(|l| l.trim().to_string()));
        // The box's rule spans it; a row's text is at most that less
        // the `❭ ` prompt's two columns.
        let width = lines[end].trim().chars().count().saturating_sub(2);
        Ok(DraftView {
            rows,
            width: Some(width),
        })
    }

    fn respond_rejection(&self) -> &'static str {
        "pty endpoints have no approval channel — answer Devin \
         permission prompts in the terminal itself"
    }

    /// Numbered menus take the option's digit key (verified live:
    /// `8` dismisses the permission select as `No` in one keystroke);
    /// an unnumbered select falls back to arrows + Enter. The option
    /// scan sees only the live frame region — `devin_window` cuts
    /// quoted menu text sitting above the real frame, so a transcript
    /// can never make this emit a keystroke into the input line.
    fn approval_answer(&self, screen: &str, choice: &str) -> Result<Vec<String>> {
        let region: Vec<&str> = screen
            .trim_end()
            .lines()
            .rev()
            .take(MENU_LINES)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let region: &[&str] = devin_window(&region);
        let options: Vec<u32> = region.iter().filter_map(|l| option_line(l)).collect();
        let n: u32 = choice.parse().map_err(|_| {
            Error::rejected(format!(
                "'{choice}' is not a menu index — Devin menus take the \
                 option's printed number"
            ))
        })?;
        if n == 0 {
            return Err(Error::rejected("menu indices start at 1"));
        }
        if options.is_empty() {
            // Unnumbered select: the option block is the contiguous
            // run of `·`/`❭`-led rows around the `❭` highlight — up
            // and down, never just the suffix below it, and never a
            // blind count when no highlight row is on screen. `region`
            // is already the live frame window.
            let marker = |l: &&str| {
                let t = l.trim_start();
                t.starts_with('·') || t.starts_with('❭')
            };
            // The highlight row must have option rows or a legend
            // right below it — the input box's `❭` is followed by the
            // box's rules, not menu rows.
            let sel = region
                .iter()
                .enumerate()
                .rev()
                .find(|(i, l)| {
                    l.trim_start().starts_with('❭')
                        && region[i + 1..]
                            .iter()
                            .find(|n| !n.trim().is_empty())
                            .is_some_and(|n| {
                                marker(n) || devin_screen::HINT.iter().any(|h| hint_row(n, h)) || {
                                    let t = n.trim_start();
                                    devin_screen::ANCHOR.iter().any(|a| t.starts_with(a))
                                }
                            })
                })
                .map(|(i, _)| i)
                .ok_or_else(|| {
                    Error::rejected(
                        "cannot locate the option rows on this menu — \
                         answer it in the pane",
                    )
                })?;
            let mut start = sel;
            while start > 0 && marker(&region[start - 1]) {
                start -= 1;
            }
            let mut end = sel;
            while end + 1 < region.len() && marker(&region[end + 1]) {
                end += 1;
            }
            let count = (end - start + 1) as u32;
            // A lone `❭` row is the input box, not a one-option menu —
            // its next non-blank row being a legend made it look like
            // a sel row, but a real menu always lists a `·` sibling.
            if count < 2 {
                return Err(Error::rejected(
                    "cannot locate the option rows on this menu — \
                     answer it in the pane",
                ));
            }
            if n > count {
                return Err(Error::rejected(format!(
                    "no option {n} on this menu — it lists {count}"
                )));
            }
            let want = (n - 1) as usize;
            let cur = sel - start;
            let (dir, steps) = if want >= cur {
                ("Down", want - cur)
            } else {
                ("Up", cur - want)
            };
            let mut keys = vec![dir.to_string(); steps];
            keys.push("Enter".to_string());
            return Ok(keys);
        }
        if !options.contains(&n) {
            return Err(Error::rejected(format!(
                "no option {n} on this menu — it lists {}",
                options
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        // A single digit is one keypress — the menu selects on it
        // outright. A multi-digit index must never reach tmux as one
        // literal: `send-keys "10"` presses `1` then `0`, and the
        // first press alone would pick option 1 while `0` lands as
        // stray input. Navigate from the highlighted row instead.
        if n < 10 {
            return Ok(vec![n.to_string()]);
        }
        let region: Vec<&str> = screen
            .trim_end()
            .lines()
            .rev()
            .take(MENU_LINES)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let cur = region
            .iter()
            .rev()
            .find(|l| l.trim_start().starts_with('❭'))
            .and_then(|l| option_line(l))
            .filter(|c| options.contains(c))
            .ok_or_else(|| {
                Error::rejected(
                    "cannot locate the highlighted option on this menu — \
                     answer it in the pane",
                )
            })?;
        let want = options.iter().position(|o| *o == n).unwrap();
        let at = options.iter().position(|o| *o == cur).unwrap();
        let (dir, steps) = if want >= at {
            ("Down", want - at)
        } else {
            ("Up", at - want)
        };
        let mut keys = vec![dir.to_string(); steps];
        keys.push("Enter".to_string());
        Ok(keys)
    }

    /// Devin interrupts on a second Esc (`esc twice to interrupt`).
    fn interrupt_keys(&self) -> &'static [&'static str] {
        &["Escape", "Escape"]
    }

    fn forbidden_prefixes(&self) -> &'static [char] {
        FORBIDDEN_PREFIXES
    }
}

#[cfg(test)]
mod tests;
