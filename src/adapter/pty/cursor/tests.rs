use super::{analyze_cursor, argv_chat, store_db_chat, CursorProfile};
use crate::adapter::pty::profile::TuiProfile;
use serde_json::{json, Value};
use std::path::PathBuf;

#[test]
fn draft_left_of_padded_hint_is_unsubmitted_text() {
    // A real draft shares the row with the right-aligned hint and
    // the pane-width padding after it. The hint is chrome; the
    // draft is not.
    let line = format!(
        "  → ship the fix{gap}ctrl+c to stop{pad}",
        gap = " ".repeat(40),
        pad = " ".repeat(12),
    );
    assert!(line.ends_with(' ') && line.contains("ship the fix"));
    let p = analyze_cursor(&format!("work\n{line}\n  /mock · main\n"), None);
    assert!(p.input_nonempty, "{p:?}");
    assert!(!p.idle, "{}", p.reason);
}

#[test]
fn draft_starting_with_the_interrupt_phrase_is_unsubmitted_text() {
    // The draft itself begins with `ctrl+c to stop`. Trailing
    // chrome repeats the phrase after padding. Keeping only the
    // text before the first occurrence reads the row as empty, and
    // a visible empty input is a submitted turn.
    let line = format!(
        "  → ctrl+c to stop the deploy{gap}ctrl+c to stop{pad}",
        gap = " ".repeat(20),
        pad = " ".repeat(8),
    );
    assert!(line.ends_with(' '));
    assert!(line.trim_end().ends_with("ctrl+c to stop"));
    let p = analyze_cursor(&format!("work\n{line}\n  /mock · main\n"), None);
    assert!(
        p.input_nonempty,
        "a draft that starts with the hint phrase must stay text: {p:?}"
    );
}

#[test]
fn markers_absent_and_prompt_in_region_is_idle() {
    // A bare frame with the input row in the status region and a
    // status bar below it: no busy/approval evidence anywhere.
    let p = analyze_cursor(
            "  Cursor Agent\n  → Plan, search, build anything\n  Cursor Grok 4.6 High\n  /tmp/x · main\n",
            None,
        );
    assert!(p.idle && !p.busy_marker && !p.approval_menu);
}

#[test]
fn bare_prompt_as_last_row_is_not_the_input() {
    // The input row is never the frame's last row — the model/cwd
    // bar always sits below it. A bare `→` ending the frame (the
    // input row scrolled out, or transcript text) must not read
    // as a prompt: missing it fails closed, never idle.
    let p = analyze_cursor("work done\n→ ", None);
    assert!(!p.idle && !p.prompt_visible);
    assert_eq!(p.reason, "no prompt line visible");
}

#[test]
fn prompt_glyph_above_status_region_is_transcript_text() {
    // A `→` row more than STATUS_LINES above the last row is
    // transcript text, not the input — e.g. a pasted glyph or a
    // menu cursor that scrolled up.
    let mut screen = String::from("work\n→ transcript arrow\n");
    for i in 0..20 {
        screen.push_str(&format!("transcript row {i}\n"));
    }
    let p = analyze_cursor(&screen, None);
    assert!(!p.idle && !p.prompt_visible);
    assert_eq!(p.reason, "no prompt line visible");
}

#[test]
fn spinner_words_without_a_glyph_still_block() {
    // The status row above the input carries a spinner word + its
    // token counter even when the glyph column is unreadable.
    let p = analyze_cursor(
        "transcript\n  Thinking  12 tokens\n  → Add a follow-up\n  Cursor Grok 4.6 High\n",
        None,
    );
    assert!(!p.idle && p.busy_marker);
    assert_eq!(p.reason, "tui is busy (status row above the input line)");
}

#[test]
fn queued_follow_up_box_is_busy_evidence() {
    // The `┌─ follow-ups ─┐` box interior can become the row above
    // the input — its title/footer are staged-queue evidence.
    let p = analyze_cursor(
            "work\n │ enter steer · ↑ select/edit · esc cancel │\n  → Add a follow-up\n  /mock · main\n",
            None,
        );
    assert!(!p.idle && p.busy_marker);
}

#[test]
fn tip_rows_between_spinner_and_input_are_neutral() {
    // A `Tip:` row sits between the busy status row and the input
    // on real frames — skipping it must still find the spinner;
    // without one the tip alone is documentation, never busy.
    let busy = analyze_cursor(
            " ⠠⠛ Running  43 tokens\n    Tip: Try Cursor Grok 4.6 via /model\n  → Add a follow-up\n  /mock · main\n",
            None,
        );
    assert!(!busy.idle && busy.busy_marker, "{}", busy.reason);
    let idle = analyze_cursor(
            "  Tip: Use /skills to give Cursor specialized knowledge\n  → Plan, search, build anything\n  /mock · main\n",
            None,
        );
    assert!(idle.idle && !idle.busy_marker, "{}", idle.reason);
}

#[test]
fn menu_options_are_not_prompt_drafts() {
    // A menu's selected option leads with `→` like the input —
    // a cluster of menu chrome in the region reads as a menu,
    // not as "unsubmitted text".
    let p = analyze_cursor(
        "  /skills\n   → + Create new skill\n   ↓ more below\n   Esc to close\n",
        None,
    );
    assert!(!p.idle && p.approval_menu);
    // The typed `/skills` line sits directly above the option
    // block — it's the menu's subject.
    assert_eq!(p.reason, "/skills");
}

#[test]
fn lone_navigation_hint_is_not_a_menu() {
    // Transcript text can quote a navigation hint — one hint
    // alone never opens a menu. The `→` row still isn't a
    // prompt: ending the frame means the input scrolled out, so
    // the frame fails closed rather than idle.
    let p = analyze_cursor("work\nasked how to navigate menus\n→ ", None);
    assert!(!p.idle && !p.approval_menu);
    // Even with a real prompt, a lone hint quoted in the
    // transcript region is not approval evidence.
    let p = analyze_cursor(
        "docs say ↑↓ to navigate\n  → Plan, search, build anything\n  Grok 4.6\n",
        None,
    );
    assert!(p.idle && !p.approval_menu, "{}", p.reason);
}

#[test]
fn approval_anchor_wins_over_transcript() {
    // `Not in allowlist` beside a real option row is a pending
    // approval — anchor plus menu structure decides.
    let p = analyze_cursor(
            "$ cadence self\nNot in allowlist: cadence\n  → Run (once) (y)\n    Skip & tell the agent what to do instead (esc or n)\n",
            None,
        );
    assert!(!p.idle && p.approval_menu);
}

/// CAD-152: no Cursor input-box shape is proven, so recover-submit
/// cannot read a Cursor draft — the profile keeps the fail-closed
/// default and names the attach route.
#[test]
fn draft_rows_refuse_for_cursor() {
    let err = screen_profile()
        .draft_rows("→ Kickoff AOS-11: read the brief")
        .unwrap_err();
    assert!(
        err.contains("Cursor drafts cannot be read reliably") && err.contains("agent attach"),
        "{err}"
    );
}

/// A profile for `approval_answer` tests — the method only reads
/// the screen, so the launch fields are dummies.
fn screen_profile() -> CursorProfile {
    CursorProfile {
        chats_dir: PathBuf::from("/tmp"),
        command: "cursor-agent".to_string(),
        model: None,
        permission_mode: None,
    }
}

/// The permission select's option block (from `approval.txt`) —
/// every option carries its hotkey.
fn permission_menu() -> &'static str {
    " $  whoami in .\n Run this command?\n Not in allowlist: whoami\n  → Run (once) (y)\n    Add Shell(whoami) to allowlist? (tab)\n    Run Everything (shift+tab)\n    Skip & tell the agent what to do instead (esc or n)\n"
}

#[test]
fn answer_sends_the_chosen_options_hotkey() {
    let prof = screen_profile();
    assert_eq!(
        prof.approval_answer(permission_menu(), "1").unwrap(),
        vec!["y"]
    );
    assert_eq!(
        prof.approval_answer(permission_menu(), "3").unwrap(),
        vec!["BTab"]
    );
    // `(esc or n)` takes the last alternative.
    assert_eq!(
        prof.approval_answer(permission_menu(), "4").unwrap(),
        vec!["n"]
    );
}

#[test]
fn answer_counts_options_above_the_highlight() {
    // The `→` highlight sits on the SECOND printed option — option
    // 1 is the row above it, so its hotkey (`y`), never the
    // highlighted row's (`tab`).
    let screen = " Run this command?\n Not in allowlist: whoami\n    Run (once) (y)\n  → Add Shell(whoami) to allowlist? (tab)\n    Run Everything (shift+tab)\n";
    let prof = screen_profile();
    assert_eq!(prof.approval_answer(screen, "1").unwrap(), vec!["y"]);
    assert_eq!(prof.approval_answer(screen, "2").unwrap(), vec!["Tab"]);
    assert_eq!(prof.approval_answer(screen, "3").unwrap(), vec!["BTab"]);
}

#[test]
fn answer_index_is_bounded_by_the_visible_block() {
    let prof = screen_profile();
    for choice in ["5", "4000000000", "0"] {
        assert!(
            prof.approval_answer(permission_menu(), choice).is_err(),
            "{choice} must refuse"
        );
    }
    // Chrome with no `→` option block refuses outright — never a
    // blind arrow walk.
    let anchor_only = " Run this command?\n Not in allowlist: whoami\n";
    assert!(prof.approval_answer(anchor_only, "1").is_err());
    assert!(prof.approval_answer(anchor_only, "4000000000").is_err());
}

#[test]
fn hotkey_hint_outside_the_allowlist_falls_back() {
    // `(C-c)` is not a menu key — the allowlist sends arrows
    // instead of passing the token to tmux.
    let screen = " Run this command?\n  → Run (once) (C-c)\n    Cancel (esc or n)\n";
    let prof = screen_profile();
    assert_eq!(prof.approval_answer(screen, "1").unwrap(), vec!["Enter"]);
    assert_eq!(prof.approval_answer(screen, "2").unwrap(), vec!["n"]);
}

#[test]
fn parenthesized_transcript_line_is_not_an_option() {
    // `foo(bar)` is not a hotkey — a `→` transcript row plus that
    // line used to parse as a two-option block, letting `answer`
    // send Enter into a real input box. `opt_row` now requires
    // an allowlisted hotkey on non-selected rows, so no block
    // forms and neither detect nor answer engages.
    let screen = "echo ran ok\n  → ls -la\n foo(bar)\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu, "{p:?}");
    let prof = screen_profile();
    assert!(prof.approval_answer(screen, "1").is_err());
    // And the input-box case outright: `→` input prompt over a
    // parenthesized transcript row.
    let prompt = " foo(bar)\n  → \n  Grok 4.6\n";
    assert!(!analyze_cursor(prompt, None).approval_menu);
    assert!(prof.approval_answer(prompt, "1").is_err());
}

#[test]
fn last_row_highlight_still_detects_and_answers() {
    // A highlighted option can be the frame's last row — nothing
    // renders below it. The block must still qualify via the
    // option row above it.
    let screen = " Run this command?\n Not in allowlist: whoami\n    Run (once) (y)\n  → Skip & tell the agent what to do instead (esc or n)\n";
    let p = analyze_cursor(screen, None);
    assert!(p.approval_menu, "{p:?}");
    let prof = screen_profile();
    assert_eq!(prof.approval_answer(screen, "1").unwrap(), vec!["y"]);
    assert_eq!(prof.approval_answer(screen, "2").unwrap(), vec!["n"]);
}

#[test]
fn scrolled_option_block_refuses_to_answer() {
    // `↓ more below` under the block means option 1 is off-screen
    // — answering `1` would hit the first *visible* row instead.
    let screen = " Run this command?\n    Run (once) (y)\n    Add Shell(whoami) to allowlist? (tab)\n  → Skip & tell the agent what to do instead (esc or n)\n   ↓ more below\n";
    let prof = screen_profile();
    let err = prof.approval_answer(screen, "1").unwrap_err().to_string();
    assert!(err.contains("scrolled"), "{err}");
    // Detection still sees the menu — the refusal is only about
    // which row a number picks.
    assert!(analyze_cursor(screen, None).approval_menu);
    // A marker ABOVE the block is the same truncation.
    let screen = " Run this command?\n   ↑ more above\n  → Add Shell(whoami) to allowlist? (tab)\n    Skip & tell the agent what to do instead (esc or n)\n";
    assert!(prof.approval_answer(screen, "1").is_err());
}

#[test]
fn transcript_echoes_without_keys_are_not_a_menu() {
    // Two adjacent `→` transcript echoes carry no `(key)` hint —
    // every real option row advertises one, so a block of echoes
    // must not qualify even with an anchor on screen.
    let screen = " Run this command?\n  → earlier submitted prompt\n  → another submitted prompt\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu, "{p:?}");
    let prof = screen_profile();
    assert!(prof.approval_answer(screen, "1").is_err());
}

#[test]
fn rust_style_parens_are_not_option_keys() {
    // Round-4 review: `hotkey` used to accept ANY single ascii
    // alphanumeric inside a trailing paren — `Ok(v)`, `Some(x)`,
    // `f(1)`, `Err(e)` all parsed as keyed option rows, so Rust
    // output under an anchor could fake a menu block. The key must
    // end the row AND come from the named/observed allowlist.
    let prof = screen_profile();
    for row in [" foo(b)", " Ok(v)", " Some(x)", " f(1)", " Err(e)"] {
        let screen = format!(" Run this command?\n{row}\n  → ls -la\n");
        assert!(!analyze_cursor(&screen, None).approval_menu, "{row}");
        assert!(prof.approval_answer(&screen, "1").is_err(), "{row}");
    }
    // The real keys still resolve: `(y)`, `(tab)`, `(esc or n)`.
    assert_eq!(
        prof.approval_answer(permission_menu(), "1").unwrap(),
        vec!["y"]
    );
}

#[test]
fn input_row_is_never_a_menu_highlight() {
    // A keyed transcript row directly above the live input line
    // used to make the input itself the block's selected option —
    // `answer` then sent Enter into a staged draft. The prompt row
    // is excluded from menu parsing outright.
    let screen = " Run this command?\n    Add Shell(whoami) to allowlist? (tab)\n  → my staged draft\n  Grok 4.6 · ~/repo\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu, "{p:?}");
    // The draft still reads as a draft — menu refusal must not
    // blind the draft signal.
    assert!(
        p.input_nonempty && p.reason == "unsubmitted text in the input line",
        "{p:?}"
    );
    let prof = screen_profile();
    assert!(prof.approval_answer(screen, "1").is_err());
}

#[test]
fn function_call_parens_are_not_key_hints() {
    // Round-5 review: the allowlist alone left `let v = take(n)`
    // keyed — `(n)` at end-of-row satisfied it. The hint paren
    // must be a separate trailing token, whitespace-separated from
    // the label — function-call parens never qualify.
    for row in [
        "    let v = take(n)",
        "    return f(y)",
        "    exit(status)",
        "    Option::Some(esc)",
    ] {
        let screen = format!(" Run this command?\n{row}\n{row}\n  → Run (once) (y)\n");
        assert!(
            !analyze_cursor(&screen, None).approval_menu,
            "{row} must not be a keyed row"
        );
    }
    // Real whitespace-separated hints still parse.
    for row in [
        "    Run (once) (y)",
        "    Skip (esc or n)",
        "    Add to allowlist? (tab)",
    ] {
        let screen = format!(" Run this command?\n  → Run (once) (y)\n{row}\n");
        let p = analyze_cursor(&screen, None);
        assert!(p.approval_menu, "{row}");
    }
}

#[test]
fn unidentified_input_row_cannot_become_sel() {
    // Round-5 should-fix: when the input `→` row fails its frame
    // test — the model bar is cut off the capture — `prompt_row`
    // is None and the row used to become the block's selected
    // option, letting `answer` send a bare Enter into a staged
    // draft. The keyed-above path now needs the `→` row's own
    // `(key)`, which a draft never carries.
    let screen =
        " Run this command?\n    Add Shell(whoami) to allowlist? (tab)\n  → deploy to prod\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu, "{p:?}");
    let prof = screen_profile();
    assert!(prof.approval_answer(screen, "1").is_err());
    // The same draft mid-frame (model bar visible) stays a draft.
    let screen = " Run this command?\n    Add Shell(whoami) to allowlist? (tab)\n  → deploy to prod\n  Grok 4.6 · ~/repo\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu && p.input_nonempty, "{p:?}");
    // And a draft ENDING in a key-looking suffix is still a draft
    // — the `(y)` is typed text, never the row's own hotkey.
    let screen = " Run this command?\n    Add Shell(whoami) to allowlist? (tab)\n  → deploy to prod (y)\n  Grok 4.6 · ~/repo\n";
    let p = analyze_cursor(screen, None);
    assert!(!p.approval_menu && p.input_nonempty, "{p:?}");
    assert!(prof.approval_answer(screen, "y").is_err());
}

fn profile(dir: &std::path::Path, params: serde_json::Value) -> CursorProfile {
    CursorProfile {
        // A real temp dir — `launch_command` merges the allowlist
        // into `<chats>/../cli-config.json`, so a bogus path would
        // write a config at the filesystem root in tests.
        chats_dir: dir.join("chats"),
        command: "cursor-agent".to_string(),
        model: params
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        permission_mode: params
            .get("permission_mode")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    }
}

#[test]
fn launch_argv_resume_and_flags() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile(
        dir.path(),
        json!({"model": "grok-4", "permission_mode": "force"}),
    );
    assert_eq!(
        p.launch_command(Some("chat-1")).unwrap(),
        format!(
            "{} --trust --model 'grok-4' --force --resume 'chat-1'",
            p.command
        )
    );
    let p = profile(dir.path(), json!({"permission_mode": "auto-review"}));
    assert_eq!(
        p.launch_command(Some("chat-2")).unwrap(),
        format!("{} --trust --auto-review --resume 'chat-2'", p.command)
    );
    // An unset mode keeps cursor's own default — no flag emitted.
    let p = profile(dir.path(), json!({}));
    assert_eq!(
        p.launch_command(Some("chat-3")).unwrap(),
        format!("{} --trust --resume 'chat-3'", p.command)
    );
    // Values are shell-quoted even if hand-edited past validation.
    let p = profile(dir.path(), json!({"permission_mode": "bogus; rm -rf /"}));
    assert_eq!(
        p.launch_command(Some("c'hat")).unwrap(),
        format!("{} --trust --resume 'c'\\''hat'", p.command)
    );
}

#[test]
fn ownership_proofs() {
    // store.db fd proof: a process holding
    // <chats>/<hash>/<chat>/store.db owns that chat.
    let dir = tempfile::tempdir().unwrap();
    let chats = dir.path().join("chats");
    let db = chats.join("abc123").join("chat-9").join("store.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let file = std::fs::File::create(&db).unwrap();
    let pid = std::process::id();
    assert_eq!(
        store_db_chat(&chats, pid).as_deref(),
        Some("chat-9"),
        "our own fd on store.db must prove chat-9"
    );
    drop(file);
    // argv proof: only a cursor-agent argv[0] counts — our own
    // test process's cmdline names no chat.
    assert_eq!(argv_chat(pid), None);
    // A trailing slash in the chats dir must not break the
    // fd-link prefix match.
    let file = std::fs::File::create(&db).unwrap();
    assert_eq!(
        store_db_chat(&chats.join(""), pid).as_deref(),
        Some("chat-9"),
    );
    drop(file);
}

/// CAD-872: the fd link is resolved by the kernel, so a chats dir
/// reached through a symlink must still match.
#[test]
fn store_db_chat_matches_through_a_symlinked_chats_dir() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real-chats");
    let db = real.join("abc123").join("chat-sym").join("store.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let link = dir.path().join("link-chats");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let _file = std::fs::File::create(&db).unwrap();
    assert_eq!(
        store_db_chat(&link, std::process::id()).as_deref(),
        Some("chat-sym")
    );
}

#[test]
fn argv_proof_fabricated() {
    // A process whose argv[0] names cursor-agent and carries
    // `--resume <chat>` proves that chat — fabricated with
    // `exec -a` so the test needs no real binary.
    let mut holder = std::process::Command::new("bash")
        .args([
            "-c",
            "exec -a cursor-agent python3 -c 'import time; time.sleep(30)' --resume chat-fab-9",
        ])
        .spawn()
        .unwrap();
    let mut found = None;
    for _ in 0..100 {
        if let Some(chat) = argv_chat(holder.id()) {
            found = Some(chat);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(found.as_deref(), Some("chat-fab-9"));
    // An argv[0] that does not name cursor-agent proves nothing
    // even with `--resume` on its cmdline.
    let mut other = std::process::Command::new("bash")
        .args([
            "-c",
            "exec -a bash python3 -c 'import time; time.sleep(30)' --resume chat-not-mine",
        ])
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !std::fs::read(format!("/proc/{}/cmdline", other.id()))
        .is_ok_and(|argv| argv.ends_with(b"--resume\0chat-not-mine\0"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "negative argv fixture never exec'd"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(argv_chat(other.id()), None);
    let _ = holder.kill();
    let _ = other.kill();
    let _ = holder.wait();
    let _ = other.wait();
}

/// CAD-872: a pane whose cursor-agent argv names a chat but holds
/// no `store.db` fd does not own it (a TUI still starting, or about
/// to exit on a deleted chat); the fd is what proves ownership.
#[test]
fn owned_session_needs_the_fd_not_argv_alone() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile_in(dir.path());
    let mut holder = std::process::Command::new("bash")
        .args([
            "-c",
            "exec -a cursor-agent python3 -c 'import time; time.sleep(30)' --resume chat-argv-only",
        ])
        .spawn()
        .unwrap();
    let mut seen = false;
    for _ in 0..100 {
        if argv_chat(holder.id()).is_some() {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(seen, "the argv claim must be visible for the test to bite");
    // Still a claim (takeover refusal, foreign-owner naming) ...
    assert!(p
        .attachments()
        .iter()
        .any(|(pid, chat)| *pid == holder.id() && chat == "chat-argv-only"));
    // ... but not proof that the pane holds the chat.
    assert_eq!(p.owned_session(holder.id()), None);
    let _ = holder.kill();
    let _ = holder.wait();
}

/// A profile rooted in a temp dir: `cli-config.json` lands next
/// to `chats/` inside it.
fn profile_in(dir: &std::path::Path) -> CursorProfile {
    CursorProfile {
        chats_dir: dir.join("chats"),
        command: "cursor-agent".to_string(),
        model: None,
        permission_mode: None,
    }
}

fn allow_entries(dir: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join("cli-config.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["permissions"]["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect()
}

/// CAD-310: the sandbox gate guards the write, not the launch. An
/// entry already present never asks; a missing one is refused
/// before a byte is written or backed up.
#[test]
fn allowlist_gate_runs_only_when_the_merge_would_write() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile_in(dir.path());
    let config = dir.path().join("cli-config.json");
    let refuse = || -> crate::error::Result<()> {
        Err(crate::error::Error::rejected("gate: sandbox refused"))
    };
    std::fs::write(
        &config,
        r#"{"version":1,"permissions":{"allow":["Shell(cadence)"],"deny":[]}}"#,
    )
    .unwrap();
    let before = std::fs::read(&config).unwrap();
    p.merge_cadence_allowlist(&refuse).unwrap();
    assert_eq!(std::fs::read(&config).unwrap(), before);
    std::fs::write(
        &config,
        r#"{"version":1,"permissions":{"allow":[],"deny":[]}}"#,
    )
    .unwrap();
    let before = std::fs::read(&config).unwrap();
    let err = p.merge_cadence_allowlist(&refuse).unwrap_err();
    assert!(err.to_string().contains("gate: sandbox refused"), "{err}");
    assert_eq!(std::fs::read(&config).unwrap(), before);
    assert!(!dir.path().join("cli-config.json.bak").exists());
}

#[test]
fn allowlist_merge_creates_config_when_absent() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    assert_eq!(allow_entries(dir.path()), ["Shell(cadence)"]);
    assert!(!dir.path().join("cli-config.json.bak").exists());
    // Idempotent: a second run leaves the file untouched.
    let before = std::fs::read_to_string(dir.path().join("cli-config.json")).unwrap();
    p.ensure_cadence_allowlist().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("cli-config.json")).unwrap(),
        before
    );
}

#[test]
fn allowlist_merge_preserves_document() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cli-config.json");
    // `permissions` without `allow` — the array is created.
    std::fs::write(
        &config,
        "{\n  \"permissions\": {\"deny\": []},\n  \"display\": {\"mode\": \"zen\"}\n}\n",
    )
    .unwrap();
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        doc["permissions"]["allow"].as_array().unwrap(),
        &vec![Value::String("Shell(cadence)".to_string())]
    );
    assert_eq!(doc["display"]["mode"].as_str().unwrap(), "zen");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("cli-config.json.bak")).unwrap(),
        "{\n  \"permissions\": {\"deny\": []},\n  \"display\": {\"mode\": \"zen\"}\n}\n"
    );
}

#[test]
fn allowlist_merge_existing_entry_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cli-config.json");
    std::fs::write(
        &config,
        "{\"permissions\": {\"allow\": [\"Shell(ls)\", \"Shell(cadence)\"]}}",
    )
    .unwrap();
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    // Entry present → no write, no .bak, bytes unchanged.
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "{\"permissions\": {\"allow\": [\"Shell(ls)\", \"Shell(cadence)\"]}}"
    );
    assert!(!dir.path().join("cli-config.json.bak").exists());
}

#[test]
fn allowlist_merge_refuses_malformed_config() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cli-config.json");
    std::fs::write(&config, "{ not json").unwrap();
    let p = profile_in(dir.path());
    let err = p.ensure_cadence_allowlist().unwrap_err().to_string();
    assert!(err.contains("not valid JSON"), "{err}");
    assert!(err.contains("refusing to launch"), "{err}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{ not json");
    // A well-formed file with a non-array allow is malformed too.
    std::fs::write(&config, "{\"permissions\": {\"allow\": \"cadence\"}}").unwrap();
    let err = p.ensure_cadence_allowlist().unwrap_err().to_string();
    assert!(err.contains("malformed"), "{err}");
    assert!(err.contains("`permissions.allow` is not an array"), "{err}");
}

#[test]
fn allowlist_merge_survives_a_crashed_write() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cli-config.json");
    std::fs::write(&config, "{\"permissions\": {\"allow\": [\"Shell(ls)\"]}}").unwrap();
    // A crash mid-write leaves a uniquely-named temp sibling behind
    // and the original bytes intact — never a torn config.
    let tmp = PathBuf::from(format!(
        "{}.cadence-tmp.{}.{}",
        config.display(),
        std::process::id(),
        "deadbeefdeadbeefdeadbeefdeadbeef"
    ));
    std::fs::write(&tmp, "{\"partial json that never").unwrap();
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "{\"permissions\": {\"allow\": [\"Shell(ls)\"]}}"
    );
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    // The stale temp is abandoned, not consumed — the next merge
    // uses a fresh unique name; the merged file is whole and ordered.
    assert_eq!(allow_entries(dir.path()), ["Shell(ls)", "Shell(cadence)"]);
    // The `.bak` kept the original bytes — and its mode.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("cli-config.json.bak")).unwrap(),
        "{\"permissions\": {\"allow\": [\"Shell(ls)\"]}}"
    );
}

#[test]
fn allowlist_merge_keeps_the_source_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cli-config.json");
    std::fs::write(&config, "{\"permissions\": {\"allow\": []}}").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o640)).unwrap();
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    // Config and backup are created with the source's mode from
    // the start — no world-readable window on the auth file.
    assert_eq!(mode(&config), 0o640);
    assert_eq!(mode(&dir.path().join("cli-config.json.bak")), 0o640);
}

#[test]
fn allowlist_merge_writes_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real-config.json");
    std::fs::write(&real, "{\"permissions\": {\"allow\": [\"Shell(ls)\"]}}").unwrap();
    let link = dir.path().join("cli-config.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let p = profile_in(dir.path());
    p.ensure_cadence_allowlist().unwrap();
    // The link survived as a link — the merge landed on the
    // target, not on a regular file that replaced the symlink.
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(allow_entries(dir.path()), ["Shell(ls)", "Shell(cadence)"]);
    // `.bak` and the atomic temp landed beside the target.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("real-config.json.bak")).unwrap(),
        "{\"permissions\": {\"allow\": [\"Shell(ls)\"]}}"
    );
}

#[test]
fn unrecorded_pane_chat_is_never_adopted() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile_in(dir.path());
    // (None, Some): a pane holding a chat nobody recorded — e.g.
    // after the stored id was cleared — must not be adopted.
    // Refusing keeps the boundary fail-closed; the next open
    // mints a fresh chat.
    let err = p
        .resolve_session(None, Some("foreign-chat".to_string()))
        .unwrap_err();
    assert!(err.to_string().contains("refusing to adopt"), "{err}");
    // The wanted-chat cases are unchanged.
    assert_eq!(
        p.resolve_session(Some("a"), Some("a".to_string())).unwrap(),
        "a"
    );
    assert!(p.resolve_session(Some("a"), Some("b".to_string())).is_err());
}

/// `prepare_session` runs `sh -c "<command> create-chat"` — a
/// fabricated command prints whatever shape the test needs. It
/// also merges the allowlist first, so the profile needs a real
/// tempdir (`<chats>/../cli-config.json`), not a bogus path. The
/// dir only has to outlive the call: the merge and the mint both
/// finish before `prepare_session` returns.
fn mint_with(command: &str) -> crate::error::Result<Option<String>> {
    let dir = tempfile::tempdir().unwrap();
    CursorProfile {
        chats_dir: dir.path().join("chats"),
        command: command.to_string(),
        model: None,
        permission_mode: None,
    }
    .prepare_session()
}

#[test]
fn mint_anchors_on_uuid_shape() {
    // Warnings around the id are fine — only the uuid token
    // counts.
    let p = mint_with("printf 'a warning line\\n%s\\n' 11111111-2222-3333-4444-555555555555");
    assert_eq!(
        p.unwrap().as_deref(),
        Some("11111111-2222-3333-4444-555555555555")
    );
    // No id-shaped token at all fails closed.
    let err = mint_with("echo create-chat failed upstream")
        .unwrap_err()
        .to_string();
    assert!(err.contains("printed no chat id"), "{err}");
    // Two different ids is ambiguous — never pick one.
    let err = mint_with(
            "printf '%s\\n%s\\n' 11111111-2222-3333-4444-555555555555 aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("ambiguous"), "{err}");
    // A failing command reports its stderr.
    let err = mint_with("false").unwrap_err().to_string();
    assert!(err.contains("create-chat failed"), "{err}");
}
