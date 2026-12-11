use super::{analyze_devin, DevinProfile, MENU_LINES};
use crate::adapter::pty::profile::TuiProfile;
use crate::adapter::registry::DEVIN_PERMISSION_MODES;
use std::path::PathBuf;

fn profile(mode: Option<&str>) -> DevinProfile {
    DevinProfile {
        locks_dir: PathBuf::from("/nonexistent"),
        command: "devin".to_string(),
        permission_mode: mode.map(str::to_string),
    }
}

#[test]
fn launch_argv_replays_permission_mode_fresh_and_resume() {
    for mode in DEVIN_PERMISSION_MODES {
        let p = profile(Some(mode));
        assert_eq!(
            p.launch_command(None).unwrap(),
            format!("devin --permission-mode '{mode}'")
        );
        assert_eq!(
            p.launch_command(Some("slug-1")).unwrap(),
            format!("devin --permission-mode '{mode}' -r 'slug-1'")
        );
    }
}

#[test]
fn launch_argv_omits_flag_when_mode_unset() {
    let p = profile(None);
    assert_eq!(p.launch_command(None).unwrap(), "devin");
    assert_eq!(
        p.launch_command(Some("slug-1")).unwrap(),
        "devin -r 'slug-1'"
    );
}

#[test]
fn permission_mode_is_shell_quoted() {
    // Values are validated upstream, but a hand-edited params row
    // must never reach the pane shell unquoted.
    let p = profile(Some("dangerous; rm -rf /"));
    let argv = p.launch_command(None).unwrap();
    assert_eq!(argv, "devin --permission-mode 'dangerous; rm -rf /'");
}

/// Real idle screen captured from a live Devin pane.
const IDLE: &str = "\
❭ Ask Devin to build features, fix bugs, or work on your code
──────────────────────────────────────────────────────────────────
SWE-2 Max                                          Context: 43k / 262k";

/// The input box's horizontal rule — can carry embedded status
/// text (`(bypass permissions on)`).
const RULE: &str = "──────────────────────────────────────────────────────────────────";

/// Idle pane with a `Did you know` tip banner between the
/// transcript and the input box — captured verbatim from a live
/// pane (CAD-50). The tip body quotes the same Ctrl+O hint the
/// busy status row shows; it must stay neutral.
const IDLE_TIP: &str = "\
transcript tail

 ✱ Did you know
   Press Ctrl+O to view the full thinking trace

──────────────────────────────────────────────────────────────────
❭ Ask Devin to build features, fix bugs, or work on your code
──────────────────────────────────────────────────────────────────
SWE-2 Max                                          Context: 43k / 262k";

/// Busy pane with the same tip banner still visible — the status
/// row directly above the box is the busy evidence (captured
/// shape; the rule carries `(bypass permissions on)`).
const BUSY_TIP: &str = "\
 ✱ Did you know
   Press Ctrl+O to view the full thinking trace
⡆⠀ Running tools · 5m 51s (esc twice to interrupt)
─────────────── (bypass permissions on) ────────────────────────────
❭ Guide Devin while it works
───────────────────────────────────────────────────────────────────
SWE-2 Max                          Context: 153k / 262k tokens (58%)";

/// Real approval menu captured verbatim from a live Devin pane
/// (v3000.10.31): option list plus the `↑↓ select · ↵ confirm ·
/// esc cancel` footer.
const APPROVAL: &str = "\
Allow this tool call?
❭ 1 Yes  (Approve once)
· 2 Yes, allow `env` commands
· 3 Yes, always allow `env` commands in `cadence-smoke-repo`
· 4 Yes, always allow `env` commands in all projects
· 5 Yes, switch to bypass mode
· 6 Edit command
· 7 Describe change to command
· 8 No
↑↓ select · ↵ confirm · esc cancel";

/// A numbered menu with ten options — the highlight sits on
/// `❭ 1`, and option 10 must be arrowed to: `send-keys "10"`
/// would press `1` (selecting it outright) then leak `0`.
const LONG_MENU: &str = "\
Allow this tool call?
❭ 1 Yes
· 2 B
· 3 C
· 4 D
· 5 E
· 6 F
· 7 G
· 8 H
· 9 I
· 10 No
↑↓ select · ↵ confirm · esc cancel";

/// CAD-152: the draft is the input box's interior — the `❭` row
/// and its wrapped rows down to the bottom rule; without that rule
/// the box cannot be delimited and the read refuses.
#[test]
fn draft_rows_read_the_input_box_interior() {
    let prof = profile(None);
    let one = IDLE.replacen(
        "Ask Devin to build features, fix bugs, or work on your code",
        "Kickoff AOS-11: read the brief",
        1,
    );
    assert_eq!(
        prof.draft_rows(&one).unwrap().rows,
        vec!["Kickoff AOS-11: read the brief"]
    );
    let wrapped = format!(
            "transcript tail\n{RULE}\n❭ Kickoff AOS-11: read the\n  brief and report\n{RULE}\nSWE-2 Max"
        );
    let draft = prof.draft_rows(&wrapped).unwrap();
    assert_eq!(
        draft.rows,
        vec!["Kickoff AOS-11: read the", "brief and report"]
    );
    // The box rule's width less the `❭ ` prompt.
    assert_eq!(draft.width, Some(RULE.chars().count() - 2));
    let cut = "transcript tail\n❭ Kickoff AOS-11: read the brief";
    let err = prof.draft_rows(cut).unwrap_err();
    assert!(err.contains("no bottom rule"), "{err}");
    assert!(prof.draft_rows("no prompt at all").is_err());
}

#[test]
fn multi_digit_answer_navigates_instead_of_typing() {
    let prof = profile(None);
    // Option 10 is nine rows below the highlighted option 1.
    assert_eq!(
        prof.approval_answer(LONG_MENU, "10").unwrap(),
        vec!["Down", "Down", "Down", "Down", "Down", "Down", "Down", "Down", "Down", "Enter"]
    );
    // A single digit still takes its key.
    assert_eq!(prof.approval_answer(LONG_MENU, "8").unwrap(), vec!["8"]);
    // Beyond the printed list still refuses.
    assert!(prof.approval_answer(LONG_MENU, "11").is_err());
}

#[test]
fn idle_prompt_is_pasteable() {
    let p = analyze_devin(IDLE);
    assert!(p.idle, "{} / {}", p.idle, p.reason);
    assert!(p.prompt_visible && !p.input_nonempty);
    assert!(!p.busy_marker && !p.approval_menu);
}

#[test]
fn approval_menu_wins_over_prompt_shape() {
    // The menu's first option also leads with `❭` — menu detection
    // must outrank prompt parsing or it reads as a draft.
    let p = analyze_devin(APPROVAL);
    assert!(!p.idle);
    assert!(p.approval_menu);
    // The reason names what the menu asks — the line above the
    // option list.
    assert_eq!(p.reason, "Allow this tool call?");
}

#[test]
fn status_row_markers_block_even_with_prompt() {
    // Busy evidence lives on the status row directly above the
    // input box — spinner labels, interrupt hints, the staged-
    // queue hint. The same strings elsewhere stay neutral.
    for row in [
        "⠸  Thinking · 0s (esc twice to interrupt)",
        "⡆⠀ Running tools · 5m 51s (esc twice to interrupt)",
        "Typing · 2s (esc again to interrupt)",
        "Cancel agent (esc twice)",
        "Press Enter to send queued messages",
    ] {
        let screen = format!("{row}\n{RULE}\n❭ Guide Devin while it works\n{RULE}\nSWE-2 Max");
        let p = analyze_devin(&screen);
        assert!(!p.idle && p.busy_marker, "{row}: {}", p.reason);
    }
}

#[test]
fn idle_tip_banner_is_neutral_not_busy() {
    // CAD-50: the `Did you know` tip quotes the Ctrl+O hint the
    // busy status row shows — a tip between transcript and box is
    // neutral, never busy evidence.
    let p = analyze_devin(IDLE_TIP);
    assert!(p.idle, "{} / {}", p.idle, p.reason);
    assert!(p.prompt_visible && !p.input_nonempty);
    assert!(!p.busy_marker && !p.approval_menu);
}

#[test]
fn busy_with_tip_still_blocks() {
    // The tip stays neutral but the status row directly above the
    // box is authoritative — a really busy pane still reads busy.
    // The watermark on the input line reports first.
    let p = analyze_devin(BUSY_TIP);
    assert!(!p.idle && p.busy_marker, "{} / {}", p.idle, p.reason);
    assert_eq!(p.reason, "tui is busy (guide watermark in the input line)");
}

#[test]
fn status_row_above_box_reports_busy_reason() {
    // A spinner row with the idle placeholder still in the input
    // (turn just started): the status row is the busy evidence.
    let screen = format!(
            "⠸  Thinking · 2s (esc twice to interrupt)\n{RULE}\n❭ Ask Devin to build features, fix bugs, or work on your code\n{RULE}\nSWE-2 Max"
        );
    let p = analyze_devin(&screen);
    assert!(!p.idle && p.busy_marker);
    assert_eq!(p.reason, "tui is busy (status row above the input box)");
}

#[test]
fn markers_elsewhere_in_region_do_not_count() {
    // A marker quoted in the region but NOT on the status row is
    // transcript-like content — only the row directly above the
    // box is authoritative.
    let screen = format!(
            "note: (esc twice to interrupt) appeared in output\nordinary row\n{RULE}\n❭ Ask Devin to build features, fix bugs, or work on your code\n{RULE}\nSWE-2 Max"
        );
    let p = analyze_devin(&screen);
    assert!(p.idle, "{} / {}", p.idle, p.reason);
    assert!(!p.busy_marker);
}

#[test]
fn busy_watermark_is_empty_input_not_a_draft() {
    // Observed live (F7): after a ~3.6KB body submits, the text
    // echoes into the transcript and the input line shows the busy
    // watermark `❭ Guide Devin while it works` — an EMPTY input,
    // not a staged draft. Reading it as a draft made the render
    // check miss a healthy turn and fence a working pane.
    let busy = "\
Sentence 37 of the long-body observation fills the input line. TAILMARKER-9Z7X-END
⠸  Thinking · 0s (esc twice to interrupt)
──────────────────────────────────────────────────────────────────
❭ Guide Devin while it works
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let p = analyze_devin(busy);
    assert!(!p.idle && p.busy_marker, "{}", p.reason);
    assert!(!p.input_nonempty, "busy watermark must read as empty");
}

#[test]
fn staged_tui_queue_is_busy_not_idle() {
    // A26 sibling: the TUI shows queued input while busy — adding
    // more to it is still unsafe. The hint renders on the status
    // row directly above the box.
    let screen = format!(
            "Press Enter to send queued messages\n{RULE}\n❭ Guide Devin while it works\n{RULE}\nSWE-2 Max"
        );
    let p = analyze_devin(&screen);
    assert!(!p.idle && p.busy_marker);
}

#[test]
fn typed_draft_is_not_idle() {
    let screen = IDLE.replacen(
        "Ask Devin to build features, fix bugs, or work on your code",
        "half-typed human draft",
        1,
    );
    let p = analyze_devin(&screen);
    assert!(!p.idle && p.input_nonempty);
    assert_eq!(p.reason, "unsubmitted text in the input line");
}

#[test]
fn no_prompt_line_is_not_idle() {
    let p = analyze_devin("compiling…\nsome output without a prompt");
    assert!(!p.idle && !p.prompt_visible);
    assert_eq!(p.reason, "no prompt line visible");
}

#[test]
fn markers_in_transcript_do_not_count_as_busy() {
    // The transcript may legitimately print the marker strings
    // (this repo's own source does). Only the bottom status region
    // is authoritative — a marker scrolled above it must not stall
    // an idle pane.
    let mut screen = String::new();
    for marker in [
        "(esc twice to interrupt)",
        "Guide Devin while it works",
        "↑↓ select · ↵ confirm · esc cancel",
        "Press Enter to send queued messages",
    ] {
        screen.push_str(&format!("transcript line: {marker}\n"));
    }
    for i in 0..MENU_LINES {
        screen.push_str(&format!("ordinary output row {i}\n"));
    }
    screen.push_str(IDLE);
    // Same verdict with and without capture-pane's blank padding.
    for blanks in [
        "",
        "\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n",
    ] {
        let padded = format!("{screen}{blanks}");
        let p = analyze_devin(&padded);
        assert!(p.idle, "{} / {}", p.idle, p.reason);
        assert!(!p.busy_marker && !p.approval_menu);
    }
}

#[test]
fn markers_on_the_status_row_still_block() {
    // The spinner row directly above the box is the live status —
    // it blocks even when the rest of the region looks calm.
    let screen = format!(
            "⠀⠇ Thinking · 30s (esc twice to interrupt)\n{RULE}\n❭ Ask Devin to build features, fix bugs, or work on your code\n{RULE}\nSWE-2 Max"
        );
    let p = analyze_devin(&screen);
    assert!(!p.idle && p.busy_marker);
}

#[test]
fn trailing_blank_rows_do_not_hide_busy() {
    // capture-pane pads to pane height: a young session on a tall
    // pane leaves blank rows below the real content. The status
    // region must anchor at the last non-blank row — otherwise a
    // busy pane reads idle and the daemon pastes into it.
    let busy = "\
⠸  Thinking · 12s (esc twice to interrupt)
──────────────────────────────────────────────────────────────────
❭ Guide Devin while it works
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let screen = format!("{busy}{}", "\n".repeat(30));
    let p = analyze_devin(&screen);
    assert!(!p.idle, "busy pane with trailing blanks read idle");
    assert!(p.busy_marker, "{:?}", p);
}

#[test]
fn trailing_blank_rows_do_not_hide_approval() {
    let screen = format!("{APPROVAL}{}", "\n".repeat(30));
    let p = analyze_devin(&screen);
    assert!(!p.idle && p.approval_menu, "{:?}", p);
    assert_eq!(p.reason, "Allow this tool call?");
}

#[test]
fn approval_menu_above_the_busy_box_is_still_a_menu() {
    // CAD-102: the incident layout — the numbered menu renders
    // ABOVE a still-visible busy input box, so its option rows and
    // footer land ~18 rows above the frame end, outside the busy
    // anchor. Reading it as "busy (guide watermark)" is the bug:
    // a menu is not ordinary busy — it needs an operator answer.
    let screen = "\
❭ run the shell command: printenv FOO
 ⏺ Running command
 └ $ printenv FOO

❭ 1 Yes  (Approve once)
· 2 Yes, allow `printenv` commands
· 3 Yes, always allow `printenv` commands in `tmp`
· 4 Yes, always allow `printenv` commands in all projects
· 5 Yes, switch to bypass mode
· 6 Edit command
· 7 Describe change to command
· 8 No
↑↓ select · ↵ confirm · esc cancel

──────────────────────────────────────────────────────────────────
❭ Guide Devin while it works
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let p = analyze_devin(screen);
    assert!(!p.idle && p.approval_menu, "{:?}", p);
    // The menu wins over the watermark busy below it — and the
    // reason names the command being approved, not generic busy.
    assert_eq!(p.reason, "$ printenv FOO");
}

#[test]
fn numbered_options_need_menu_structure() {
    // Transcript text quoting a lone option label or legend word
    // stays inert — hints only count beside real menu structure.
    let screen = "\
earlier the menu offered `No, keep` as the last choice
❭ Ask Devin to build features
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let p = analyze_devin(screen);
    assert!(p.idle && !p.approval_menu, "{:?}", p);
}

#[test]
fn busy_watermark_alone_is_not_idle() {
    // Defence in depth: the guide watermark in the input line is a
    // busy signal even when no other marker survives the region
    // maths (e.g. the banner scrolled just above the window).
    let screen = "\
some transcript output
❭ Guide Devin while it works
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let p = analyze_devin(screen);
    assert!(!p.idle && p.busy_marker);
    assert_eq!(p.reason, "tui is busy (guide watermark in the input line)");
    assert!(!p.input_nonempty);
}

/// An unnumbered select (`↓↑ to select` legend, `❭`-led
/// highlight, `·`-led options) for the answer tests.
fn unnumbered_menu() -> &'static str {
    " Trust this directory?\n❭ Yes, trust it\n· No, keep asking\n↑↓ select · ↵ confirm · esc cancel\n"
}

#[test]
fn answer_on_unnumbered_menu_navigates_the_block() {
    let prof = profile(None);
    // The highlight sits on option 1 — Down once selects the
    // second printed option.
    assert_eq!(
        prof.approval_answer(unnumbered_menu(), "2").unwrap(),
        vec!["Down", "Enter"]
    );
    assert_eq!(
        prof.approval_answer(unnumbered_menu(), "1").unwrap(),
        vec!["Enter"]
    );
}

#[test]
fn answer_counts_options_above_the_highlight() {
    // The highlight is on the SECOND printed option — option 1 is
    // the row above it, so `answer 1` moves Up, never Enter.
    let screen = " Trust this directory?\n· Yes, trust it\n❭ No, keep asking\n↑↓ select · ↵ confirm · esc cancel\n";
    let prof = profile(None);
    assert_eq!(
        prof.approval_answer(screen, "1").unwrap(),
        vec!["Up", "Enter"]
    );
    assert_eq!(prof.approval_answer(screen, "2").unwrap(), vec!["Enter"]);
}

#[test]
fn answer_index_is_bounded_by_the_visible_block() {
    let prof = profile(None);
    // A huge index must never reach key allocation — the menu
    // lists two options, so anything past 2 refuses.
    for choice in ["3", "4000000000", "0"] {
        assert!(
            prof.approval_answer(unnumbered_menu(), choice).is_err(),
            "{choice} must refuse"
        );
    }
    // And a menu shape with no option block at all refuses
    // outright — never a blind arrow walk.
    let footer_only = "transcript\n↑↓ select · ↵ confirm · esc cancel\n";
    assert!(
        prof.approval_answer(footer_only, "1").is_err(),
        "unparseable options must refuse"
    );
    assert!(prof.approval_answer(footer_only, "4000000000").is_err());
}

#[test]
fn quoted_legend_text_is_not_a_menu() {
    // The same words mid-line in a transcript stay inert — only
    // glyph-anchored legend rows and option rows count.
    let screen = "\
docs say \"esc cancel\" dismisses the prompt and that you can always allow tools
❭ Ask Devin to build features
──────────────────────────────────────────────────────────────────
SWE-2 Max                                      Alt+Enter for multiline prompts";
    let p = analyze_devin(screen);
    assert!(p.idle && !p.approval_menu, "{:?}", p);
}

/// CAD-102 r6: a transcript that quotes a real menu verbatim —
/// anchor, numbered options, the selection legend — above a live
/// IDLE input box. The quoted legend is transcript text, so the
/// frame decides instead: the agent's own prose sits between the
/// quote and the live `❭` box, and an editable input row vetoes
/// menu structure outright. `answer` must refuse — the keystroke
/// is the consequence that matters, not the probe flag.
#[test]
fn devin_quoted_menu_above_idle_box_is_inert() {
    let screen = "\
● The pane showed:

  Allow this tool call?
  ❭ 1 Yes  (Approve once)
  · 2 Yes, allow `env` commands
  · 8 No
  ↑↓ select · ↵ confirm · esc cancel

  So it is waiting.

──────────────────────────────────────────────────────────────────
❭ Ask Devin to build features, fix bugs, or work on your code
──────────────────────────────────────────────────────────────────
SWE-2 Max                                          Context: 43k / 262k";
    let p = analyze_devin(screen);
    assert!(!p.approval_menu, "{p:?}");
    assert!(p.idle, "{p:?}");
    let prof = profile(None);
    assert!(prof.approval_answer(screen, "2").is_err());
    assert!(prof.approval_answer(screen, "8").is_err());
    // Even flush against the box — no intervening prose — the
    // editable `❭` vetoes it.
    let flush = "\
Allow this tool call?
❭ 1 Yes  (Approve once)
· 8 No
↑↓ select · ↵ confirm · esc cancel
──────────────────────────────────────────────────────────────────
❭ half-typed draft
──────────────────────────────────────────────────────────────────
SWE-2 Max                                          Context: 43k / 262k";
    let p = analyze_devin(flush);
    assert!(!p.approval_menu && p.input_nonempty, "{p:?}");
    assert!(prof.approval_answer(flush, "1").is_err());
}

/// The same quote above a live BUSY box: the spinner and the
/// `Guide Devin` watermark are real, so the editable-input veto
/// does not fire — but the agent's prose between the quote and
/// the busy frame still cuts the window, and `answer` must refuse
/// rather than fire the digit mid-turn.
#[test]
fn devin_quoted_menu_above_busy_box_is_inert() {
    let screen = "\
● The pane showed:

  Allow this tool call?
  ❭ 1 Yes  (Approve once)
  · 2 Yes, allow `env` commands
  · 8 No
  ↑↓ select · ↵ confirm · esc cancel

  So it is waiting.
⠸ Running tools · 2m 10s (esc twice to interrupt)
──────────
❭ Guide Devin while it works
";
    let p = analyze_devin(screen);
    assert!(!p.approval_menu, "{p:?}");
    assert!(p.busy_marker, "{p:?}");
    let prof = profile(None);
    assert!(prof.approval_answer(screen, "2").is_err());
}
