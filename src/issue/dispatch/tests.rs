use super::kickoff::{
    acceptance_warning, check_body, check_job_kickoff, kickoff_body, with_acceptance,
};
use super::*;
use crate::adapter::pty;
use crate::task_acceptance::acceptance_listing;
use crate::task_acceptance::parse_acceptance_listing;

fn kickoff() -> String {
    kickoff_body(
        "D-1",
        "Title",
        Path::new("/tmp/note.md"),
        Path::new("/r/.cadence/wt/d-1-title"),
        "cadence/d-1-title",
        "0123456789abcdef",
        "pm",
        "devin",
        "pty",
    )
}

/// CAD-159: an empty section and a stub-only section both yield no
/// items — no listing, the kickoff is unchanged, and the warning
/// names the issue and the authoring command.
#[test]
fn empty_and_stub_only_acceptance_has_no_listing() {
    for body in [
        "Title\n\n## Acceptance\n\n",
        "Title\n\n## Acceptance\n\n- [ ]\n- [x]   \n",
    ] {
        let items = parse::acceptance_items(body);
        assert!(items.is_empty(), "{body:?}");
        assert_eq!(acceptance_listing(&items), None);
        assert_eq!(with_acceptance(kickoff(), &items), kickoff());
    }
    let warning = acceptance_warning("D-1", true);
    assert!(
        warning.contains("D-1") && warning.contains("cadence issue acceptance D-1 --from <file>"),
        "{warning}"
    );
}

/// Populated acceptance is listed inline, one line, numbered and
/// quoted, checked state kept, control characters escaped.
#[test]
fn populated_acceptance_is_listed_inline() {
    let body =
        "T\n\n## Acceptance\n\n- [ ] first\tpart\n- [x] second\n\n## Notes\n- [ ] not acceptance\n";
    let items = parse::acceptance_items(body);
    assert_eq!(
        acceptance_listing(&items).as_deref(),
        Some(r#"1) [ ] "first\tpart"; 2) [x] "second""#)
    );
    let body = with_acceptance(kickoff(), &items);
    assert!(
        body.ends_with(r#" Acceptance: 1) [ ] "first\tpart"; 2) [x] "second"."#),
        "{body}"
    );
    check_body(&body, "fake").unwrap();
}

/// CAD-300: item text a reader could mistake for the listing's own
/// syntax — `; `, `[x]`, a `2)` number, quotes, backslashes — and
/// characters a single-line pty body cannot carry (tab, ESC, DEL,
/// NEL, U+2028/U+2029) round-trip exactly through the kickoff, which
/// stays one line and control-character free.
#[test]
fn tricky_items_round_trip_through_the_kickoff() {
    let items = vec![
        AcceptanceItem {
            text: "alpha; [x] beta".into(),
            checked: false,
        },
        AcceptanceItem {
            text: r#"done; 3) [ ] "fake" \ C:\path"#.into(),
            checked: true,
        },
        AcceptanceItem {
            text: "tab\there esc\u{1b}[31m del\u{7f} nel\u{85} ls\u{2028}ps\u{2029}end".into(),
            checked: false,
        },
        AcceptanceItem {
            text: "[x] looks checked but is not".into(),
            checked: false,
        },
    ];
    let listing = acceptance_listing(&items).unwrap();
    let (back, rest) = parse_acceptance_listing(&listing)
        .unwrap_or_else(|| panic!("listing does not parse: {listing}"));
    assert_eq!(back, items, "{listing}");
    assert_eq!(rest, "", "{listing}");
    let body = with_acceptance(kickoff(), &items);
    check_body(&body, "fake").unwrap();
    assert!(
        !body
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "{body:?}"
    );
    let tail = body.split_once(" Acceptance: ").unwrap().1;
    let (back, rest) = parse_acceptance_listing(tail).unwrap();
    assert_eq!(back, items, "{body}");
    assert_eq!(rest, ".", "{body}");
}

/// CAD-160 (replaces CAD-300 QA R3's "sent without the clause"):
/// a near-limit `--summary` is prose, so it gives way — shortened,
/// ending in `…` — and every acceptance item goes out whole.
#[test]
fn long_summary_gives_way_to_whole_criteria() {
    let summary = "s".repeat(3800);
    let items = vec![AcceptanceItem {
        text: "y".repeat(200),
        checked: false,
    }];
    let body = plain_kickoff(
        "D-1",
        &summary,
        Path::new("/tmp/note.md"),
        Path::new("/r/.cadence/wt/d-1-title"),
        "cadence/d-1-title",
        "0123456789abcdef",
        "pm",
        &items,
        "devin",
        "pty",
    )
    .unwrap();
    check_body(&body, "fake").unwrap();
    assert!(body.len() <= pty::MAX_BODY, "{} bytes", body.len());
    assert!(body.contains("D-1: sss"), "{body}");
    assert!(body.contains("s…. Your worktree exists"), "{body}");
    assert!(
        body.ends_with(&format!(" Acceptance: 1) [ ] \"{}\".", "y".repeat(200))),
        "{body}"
    );
}

/// CAD-1373: the business-knowledge pointer rides the plain kickoff.
/// It is short, the ceiling fit still cuts prose first, and the
/// acceptance tail survives a near-limit title.
#[test]
fn plain_kickoff_points_company_questions_at_the_skill_and_keeps_acceptance() {
    let items = vec![AcceptanceItem {
        text: "z".repeat(150),
        checked: false,
    }];
    let body = plain_kickoff(
        "D-2",
        &"t".repeat(3800),
        Path::new("/tmp/note.md"),
        Path::new("/r/.cadence/wt/d-2-title"),
        "cadence/d-2-title",
        "0123456789abcdef",
        "pm",
        &items,
        "devin",
        "pty",
    )
    .unwrap();
    check_body(&body, "fake").unwrap();
    assert!(body.len() <= pty::MAX_BODY, "{} bytes", body.len());
    assert!(body.contains("Business knowledge"), "{body}");
    assert!(
        body.ends_with(&format!(" Acceptance: 1) [ ] \"{}\".", "z".repeat(150))),
        "{body}"
    );
}

/// CAD-300 (QA R4): a duplicate run dispatched nothing, so its
/// warning must not say "Dispatched anyway".
#[test]
fn duplicate_warning_does_not_claim_a_dispatch() {
    let sent = acceptance_warning("D-1", true);
    let dup = acceptance_warning("D-1", false);
    assert!(sent.ends_with("Dispatched anyway."), "{sent}");
    assert!(!dup.contains("Dispatched anyway"), "{dup}");
    for w in [&sent, &dup] {
        assert!(
            w.contains("cadence issue acceptance D-1 --from <file>"),
            "{w}"
        );
    }
}

/// CAD-160 (replaces the CAD-159 readback pointer): a list that
/// cannot fit whole refuses — plain and `--job` alike — naming the
/// ceiling and the note or spec file; it is never replaced by a
/// pointer. Both checks run before `issue start`.
#[test]
fn criteria_that_cannot_fit_refuse_naming_ceiling_and_file() {
    let items: Vec<AcceptanceItem> = (0..60)
        .map(|i| AcceptanceItem {
            text: format!("criterion {i} {}", "x".repeat(80)),
            checked: false,
        })
        .collect();
    let err = plain_kickoff(
        "D-1",
        "Title",
        Path::new("/tmp/note.md"),
        Path::new("/r/.cadence/wt/d-1-title"),
        "cadence/d-1-title",
        "0123456789abcdef",
        "pm",
        &items,
        "devin",
        "pty",
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("4000-char"), "{err}");
    assert!(err.contains("note /tmp/note.md"), "{err}");
    assert!(err.contains("Nothing was created or queued"), "{err}");
    let err = job_check(&items, "pty").unwrap_err().to_string();
    assert!(err.contains("4000-char"), "{err}");
    assert!(err.contains("spec file /tmp/spec.md"), "{err}");
    job_check(&items[..10], "pty").unwrap();
}

fn items(n: usize) -> Vec<AcceptanceItem> {
    (0..n)
        .map(|i| AcceptanceItem {
            text: format!("criterion {i} {}", "x".repeat(80)),
            checked: false,
        })
        .collect()
}

/// The `--job` pre-check against a `devin/<kind>` assignee.
fn job_check(items: &[AcceptanceItem], kind: &str) -> Result<()> {
    check_job_kickoff(
        "D-2",
        items,
        Path::new("/tmp/spec.md"),
        "d-2-job",
        "cadence/d-2-job",
        &"0".repeat(40),
        &json!({"provider": "devin", "endpoint_kind": kind}),
    )
}

/// CAD-160 (QA N1): the `--job` pre-check builds the kickoff the
/// daemon will send, so a listing that fits alone but not beside
/// the fixed fields (QA's 37-item probe) refuses before
/// `issue start` — naming the criteria, not a sender's text. (QA
/// N6) a Devin cloud assignee is held to its own 48000 ceiling.
#[test]
fn job_pre_check_reserves_the_kickoffs_fixed_fields() {
    // QA's probe: 37 items — a 3864-byte listing, 3878 bytes as the
    // kickoff's ` Acceptance: ….` clause — under 4000 alone.
    let gap = items(37);
    assert_eq!(acceptance_listing(&gap).unwrap().len(), 3864);
    let err = job_check(&gap, "pty").unwrap_err().to_string();
    assert!(
        err.contains("D-2's acceptance criteria (3864 bytes)"),
        "{err}"
    );
    assert!(err.contains("4000-char"), "{err}");
    assert!(err.contains("spec file /tmp/spec.md"), "{err}");
    assert!(err.contains("Nothing was created or queued"), "{err}");
    assert!(!err.contains("text"), "{err}");
    // A cloud kickoff carries 48000: the same list, and one past
    // 4000, go out; one past 48000 does not.
    job_check(&gap, "cloud").unwrap();
    job_check(&items(60), "cloud").unwrap();
    let err = job_check(&items(600), "cloud").unwrap_err().to_string();
    assert!(err.contains("48000-char"), "{err}");
}
