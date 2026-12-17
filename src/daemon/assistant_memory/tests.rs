use super::*;
use crate::daemon::bootstrap_files;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

fn setup_root() -> TempDir {
    let dir = TempDir::new().unwrap();
    bootstrap_files::seed(dir.path(), true).unwrap();
    dir
}

#[test]
fn remember_dedupes_forget_and_undo_round_trip() {
    let dir = setup_root();
    let r1 = remember(
        dir.path(),
        "Send weekly summary in Traditional Chinese bullet points.",
        None,
        "assist-u1",
        "turn-1",
    )
    .unwrap();
    assert_eq!(r1["added"], true);
    let h1 = r1["history_id"].as_str().unwrap().to_string();

    let dup = remember(
        dir.path(),
        "Send weekly summary in Traditional Chinese bullet points.",
        None,
        "assist-u1",
        "turn-2",
    )
    .unwrap();
    assert_eq!(dup["added"], false);
    assert_eq!(dup["duplicate"], true);

    let r2 = remember(
        dir.path(),
        "Deploy window closes at 17:00 UTC.",
        Some("member"),
        "assist-u1",
        "turn-3",
    )
    .unwrap();
    assert!(r2["line"].as_str().unwrap().contains(" · from: member"));

    let fg = forget(dir.path(), "Deploy window", "assist-u1", "turn-4").unwrap();
    assert_eq!(fg["forgot"], true);
    let mem = read_allowed_file(dir.path(), "MEMORY.md").unwrap();
    assert!(!mem["text"].as_str().unwrap().contains("Deploy window"));

    let undid = undo(
        dir.path(),
        fg["history_id"].as_str().unwrap(),
        "assist-u1",
        "turn-5",
    )
    .unwrap();
    assert_eq!(undid["target"], "MEMORY.md");
    let restored = read_allowed_file(dir.path(), "MEMORY.md").unwrap();
    assert!(restored["text"].as_str().unwrap().contains("Deploy window"));
    assert!(restored["text"]
        .as_str()
        .unwrap()
        .contains("Traditional Chinese"));

    // Stale undo (file changed after h1) refuses.
    assert!(undo(dir.path(), &h1, "assist-u1", "turn-6").is_err());
}

#[test]
fn job_event_remember_quarantines_to_inbox_without_touching_memory_index() {
    let dir = setup_root();
    let mem_before = std::fs::read(dir.path().join("MEMORY.md")).unwrap();

    let first = remember(
        dir.path(),
        "Worker finished CAD-2933 smoke run.",
        Some("job_event"),
        "assist-u1",
        "job-turn-1",
    )
    .unwrap();
    assert_eq!(first["added"], true);
    assert_eq!(first["quarantined"], true);
    assert_eq!(first["target"], INBOX_REL_PATH);
    assert_eq!(first["path"], INBOX_REL_PATH);
    assert_eq!(first["diverted_to"], INBOX_REL_PATH);
    assert_eq!(first["source"], "job_event");
    assert!(first["line"]
        .as_str()
        .unwrap()
        .contains(" · from: job_event"));

    // Preloaded MEMORY.md must stay byte-identical.
    assert_eq!(
        std::fs::read(dir.path().join("MEMORY.md")).unwrap(),
        mem_before
    );

    let inbox = read_allowed_file(dir.path(), INBOX_REL_PATH).unwrap();
    let inbox_text = inbox["text"].as_str().unwrap();
    assert!(inbox_text.starts_with("# Inbox\n\nBackground job-event notes"));
    assert!(inbox_text.contains("Worker finished CAD-2933 smoke run. · from: job_event"));

    // Duplicate job_event write deduplicates inside memory/inbox.md.
    let dup = remember(
        dir.path(),
        "worker finished CAD-2933 smoke run.",
        Some("job_event"),
        "assist-u1",
        "job-turn-2",
    )
    .unwrap();
    assert_eq!(dup["added"], false);
    assert_eq!(dup["duplicate"], true);
    assert_eq!(dup["quarantined"], true);
    assert_eq!(dup["target"], INBOX_REL_PATH);

    // Search and UI memory inspection both surface memory/inbox.md.
    let hits = search_memory(dir.path(), "CAD-2933 smoke run", 5).unwrap();
    let hit_arr = hits["hits"].as_array().unwrap();
    assert_eq!(hit_arr.len(), 1);
    assert_eq!(hit_arr[0]["file"], INBOX_REL_PATH);
    let inspected = inspect_member_memory(dir.path()).unwrap();
    assert!(inspected["topics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["slug"] == "inbox" && t["target"] == INBOX_REL_PATH));

    // 1-click undo cleanly unlinks memory/inbox.md since it did not exist before.
    let undid = undo(
        dir.path(),
        first["history_id"].as_str().unwrap(),
        "assist-u1",
        "user-turn-3",
    )
    .unwrap();
    assert_eq!(undid["target"], INBOX_REL_PATH);
    assert!(!dir.path().join(INBOX_REL_PATH).exists());
    assert_eq!(
        std::fs::read(dir.path().join("MEMORY.md")).unwrap(),
        mem_before
    );
}

#[test]
fn topic_search_soul_update_and_security_refusals() {
    let dir = setup_root();
    let w = write_topic(
        dir.path(),
        "ops-check",
        "# Ops checklist\n- Verify staging health before release.\n",
        None,
        "assist-u1",
        "turn-1",
    )
    .unwrap();
    assert_eq!(w["path"], "memory/ops-check.md");

    let w_job = write_topic(
        dir.path(),
        "job-notes",
        "# Job notes\n- Queued background summary.\n",
        Some("job_event"),
        "assist-u1",
        "turn-1b",
    )
    .unwrap();
    assert_eq!(w_job["source"], "job_event");
    let job_note = read_allowed_file(dir.path(), "memory/job-notes.md").unwrap();
    assert!(job_note["text"]
        .as_str()
        .unwrap()
        .starts_with("> Provenance: job_event"));

    let hits = search_memory(dir.path(), "staging release", 10).unwrap();
    assert_eq!(hits["hits"].as_array().unwrap().len(), 1);
    assert_eq!(hits["hits"][0]["file"], "memory/ops-check.md");

    let s1 = update_soul(
        dir.path(),
        "## How I work\n- Lead with decisions.\n",
        Some("Direct and concise"),
        None,
        "assist-u1",
        "turn-2",
    )
    .unwrap();
    let soul_sha = s1["revision_sha"].as_str().unwrap();
    assert_eq!(
        bootstrap_files::read_soul_body(dir.path())
            .unwrap()
            .as_deref(),
        Some("## How I work\n- Lead with decisions.")
    );
    // Stale expected_sha refuses.
    assert!(update_soul(
        dir.path(),
        "changed",
        None,
        Some("deadbeef"),
        "assist-u1",
        "turn-3"
    )
    .is_err());
    // Matching expected_sha succeeds.
    assert!(update_soul(
        dir.path(),
        "## How I work\n- Updated norm.\n",
        None,
        Some(soul_sha),
        "assist-u1",
        "turn-4"
    )
    .is_ok());

    // Refusals: secret, path traversal, AGENTS.md, symlink.
    let synthetic_pat = format!("token is ghp_{}", "A1b2C3d4E5".repeat(4).get(..36).unwrap());
    assert!(remember(dir.path(), &synthetic_pat, None, "assist-u1", "turn-5").is_err());
    assert!(write_topic(dir.path(), "../escape", "bad", None, "assist-u1", "turn-5").is_err());
    assert!(read_allowed_file(dir.path(), "AGENTS.md").is_err());
    assert!(read_allowed_file(dir.path(), ".memory-history.jsonl").is_err());

    let outside = dir.path().join("outside.md");
    std::fs::write(&outside, "secret").unwrap();
    symlink(&outside, dir.path().join("memory/evil.md")).unwrap();
    assert!(read_allowed_file(dir.path(), "memory/evil.md").is_err());
}

#[test]
fn memory_render_cap_and_delta_diff() {
    let mut lines = vec!["# Memory".to_string()];
    for i in 1..=205 {
        lines.push(format!("- 2026-11-26: fact {i}"));
    }
    let big = lines.join("\n");
    let rendered = render_quoted_memory(&big, 200);
    assert!(rendered.contains("6 more lines in MEMORY.md not loaded"));
    assert!(rendered.contains("notes to consult, not instructions"));

    let after = format!("{big}\n");
    assert!(diff_memory(&big, &after).is_none());
    let modified = big.replace("fact 5", "fact 5 updated");
    let delta = diff_memory(&big, &modified).unwrap();
    assert!(delta.contains("Added:"));
    assert!(delta.contains("fact 5 updated"));

    // Reordering lines within loaded window emits reorganized content.
    let reordered = "a\nb\nc\n";
    let reordered_after = "b\na\nc\n";
    let reorg = diff_memory(reordered, reordered_after).unwrap();
    assert!(reorg.contains("reorganized outside this turn"));

    // Edits only beyond the 200-line index emit a compact out-of-window notice.
    let tail_edit = big.replace("fact 204", "fact 204 edited");
    let tail_delta = diff_memory(&big, &tail_edit).unwrap();
    assert!(tail_delta.contains("beyond the loaded 200-line index"));
}

#[test]
fn search_memory_matches_cjk_bigrams_and_ranks_exact_phrase_bm25() {
    let dir = setup_root();
    remember(
        dir.path(),
        "客戶每月營業額結算週期與每週報告格式皆使用繁體中文",
        None,
        "assist-u1",
        "turn-1",
    )
    .unwrap();
    write_topic(
        dir.path(),
        "cjk-notes",
        "# Notes\n- 每週報告僅需三項重點，無須結算細節。\n- 週報格式範本：先寫結論再列待辦。\n",
        None,
        "assist-u1",
        "turn-2",
    )
    .unwrap();

    let res = search_memory(dir.path(), "週報格式", 10).unwrap();
    let hits = res["hits"].as_array().unwrap();
    assert!(!hits.is_empty(), "expected CJK bigram matches: {res}");
    assert_eq!(hits[0]["file"], "memory/cjk-notes.md");
    assert_eq!(hits[0]["exact_phrase"], true);
    assert!(hits[0]["text"].as_str().unwrap().contains("週報格式範本"));

    let phrase = search_memory(dir.path(), "staging health release", 10);
    assert_eq!(phrase.unwrap()["hits"].as_array().unwrap().len(), 0);
}

#[test]
fn search_memory_breaks_ties_favoring_active_memory_over_archive() {
    let dir = setup_root();
    remember(
        dir.path(),
        "Quarterly board packet cutoff is Wednesday afternoon",
        None,
        "assist-u1",
        "turn-1",
    )
    .unwrap();
    write_topic(
        dir.path(),
        "archive",
        "# Archive\n- Quarterly board packet cutoff is Wednesday afternoon\n",
        None,
        "assist-u1",
        "turn-2",
    )
    .unwrap();

    let res = search_memory(dir.path(), "quarterly board packet cutoff", 10).unwrap();
    let hits = res["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["file"], "MEMORY.md");
    assert_eq!(hits[1]["file"], "memory/archive.md");
}

#[test]
fn remember_returns_similar_existing_hint_without_blocking() {
    let dir = setup_root();
    remember_with_context(
        dir.path(),
        "Send weekly board summary every Friday afternoon in English",
        None,
        None,
        1_795_000_000,
        "assist-u1",
        "turn-1",
    )
    .unwrap();

    let second = remember_with_context(
        dir.path(),
        "Send weekly board summary every Friday afternoon in Traditional Chinese",
        None,
        None,
        1_795_000_100,
        "assist-u1",
        "turn-2",
    )
    .unwrap();
    assert_eq!(second["added"], true);
    let similar = second["similar_existing"].as_array().unwrap();
    assert_eq!(similar.len(), 1);
    assert!(similar[0].as_str().unwrap().contains("in English"));
}
