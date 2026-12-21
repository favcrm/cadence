use serde_json::{json, Value};

use crate::issue::{board, model};

use super::pct_decode;

const LIMIT: usize = 8;

pub(super) fn query(raw: &str) -> Option<String> {
    let mut parts = raw.split('&');
    let (key, value) = parts.next()?.split_once('=')?;
    if parts.next().is_some() || pct_decode(key)?.as_str() != "q" {
        return None;
    }
    let decoded = pct_decode(&value.replace('+', " "))?;
    // Match JavaScript trim(): include BOM, but keep NEXT LINE.
    let trimmed =
        decoded.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    if trimmed.is_empty() || trimmed.chars().count() > 256 {
        return None;
    }
    Some(trimmed.to_lowercase())
}

fn candidate(q: &str) -> Option<String> {
    static SEPARATED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^([a-z][a-z0-9]{0,15})(?:[\x09-\x0d ]+|[\x09-\x0d ]*[-‐-—][\x09-\x0d ]*)([0-9]{1,9})$").unwrap()
    });
    let parts = SEPARATED.captures(q)?;
    Some(format!("{}-{}", &parts[1], &parts[2]))
}

pub(super) fn search<'a>(views: impl Iterator<Item = &'a board::View>, q: &str) -> Value {
    let candidate = candidate(q);
    let compact = q.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && q.as_bytes().last().is_some_and(u8::is_ascii_digit)
        && q.len() >= 2
        && q.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let mut buckets: [Vec<&board::View>; 5] = std::array::from_fn(|_| Vec::new());
    let mut matches = 0usize;
    let mut exact = 0usize;
    for view in views {
        let f = &view.issue.front;
        let id = f.id.to_lowercase();
        let compact_id = compact.then(|| id.replacen('-', "", 1));
        if compact_id.as_deref() == Some(q) {
            exact += 1;
        }
        let rank = if id == q {
            1
        } else if candidate.as_deref() == Some(id.as_str()) || compact_id.as_deref() == Some(q) {
            2
        } else if id.starts_with(q)
            || candidate.as_ref().is_some_and(|c| id.starts_with(c))
            || compact_id.as_ref().is_some_and(|c| c.starts_with(q))
        {
            3
        } else if f.title.to_lowercase().contains(q) {
            4
        } else if owner_or_tag_matches(f, q) {
            5
        } else {
            0
        };
        if rank > 0 {
            matches += 1;
            let bucket = &mut buckets[rank - 1];
            if bucket.len() < LIMIT {
                bucket.push(view);
            }
        }
    }
    let issues: Vec<Value> = buckets
        .into_iter()
        .flatten()
        .take(LIMIT)
        .map(|v| {
            json!({
                "id": v.issue.front.id,
                "project": v.issue.project,
                "title": v.issue.front.title,
                "status": v.status,
                "container": v.container,
                "type": model::item_type(&v.issue.front, v.container),
            })
        })
        .collect();
    json!({"issues": issues, "more": matches > LIMIT, "ambiguous": exact > 1})
}

fn owner_or_tag_matches(front: &model::Front, q: &str) -> bool {
    let owner = front.owner.as_deref().unwrap_or("");
    if front.tags.is_empty() {
        return !owner.is_empty() && owner.to_lowercase().contains(q);
    }
    let mut text = owner.to_owned();
    for tag in &front.tags {
        text.push(' ');
        text.push_str(tag);
    }
    text.to_lowercase().contains(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::model::Front;
    use std::path::PathBuf;

    fn view(id: &str, title: &str) -> board::View {
        board::View {
            issue: board::Issue {
                project: "cadence".into(),
                dir: PathBuf::new(),
                front: Front::new(id, title, ""),
                body: String::new(),
                comments: vec![],
                artifacts: vec![],
            },
            status: "doing".into(),
            status_source: "file",
            container: false,
            ready: false,
            blocked: false,
            children: vec![],
            blocks: vec![],
            duplicates: vec![],
            chain: vec![],
            blocked_reason: None,
            checks_done: 0,
            checks_total: 0,
        }
    }

    #[test]
    fn issue_search_contract_fixture() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../ui/tests/fixtures/issue-search.contract.json"
        ))
        .unwrap();
        let views = [view("CAD-42", "Verify ticket")];
        let q = query(&format!("q={}", fixture["query"].as_str().unwrap())).unwrap();
        assert_eq!(search(views.iter(), &q), fixture["response"]);
    }

    #[test]
    fn issue_search_ranking_and_bounds() {
        let mut views = vec![
            view("CAD-2", "cad42"),
            view("CAD-420", "prefix"),
            view("CAD-42", "exact"),
            view("CAD4-2", "other"),
        ];
        views.extend((1..=10).map(|i| view(&format!("ABC-{i}"), "cad42")));
        let response = search(views.iter(), "cad42");
        let rows = response["issues"].as_array().unwrap();
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0]["id"], "CAD-42");
        assert_eq!(rows[1]["id"], "CAD4-2");
        assert_eq!(rows[2]["id"], "CAD-420");
        assert_eq!(rows[3]["id"], "CAD-2");
        assert_eq!(response["ambiguous"], true);
        assert_eq!(response["more"], true);
        assert_eq!(candidate("cad — 42").as_deref(), Some("cad-42"));
    }

    // Run with --nocapture for local timings. The contract is bounded output
    // and an exact hit even at the end of the scan, not a host-specific clock.
    #[test]
    fn issue_search_scale() {
        let mut views = Vec::with_capacity(50_000);
        for size in [1_000, 10_000, 50_000] {
            views.extend(
                (views.len() + 1..=size).map(|i| view(&format!("CAD-{i}"), "Verify ticket")),
            );
            let id = format!("CAD-{size}");
            let exact = id.to_lowercase();
            for q in [exact.as_str(), "verify"] {
                let start = std::time::Instant::now();
                let result = search(views.iter(), q);
                let bytes = serde_json::to_vec(&result).unwrap().len();
                let rows = result["issues"].as_array().unwrap();
                eprintln!(
                    "issue_search rows={size} q={q} hits={} bytes={bytes} elapsed={:?}",
                    rows.len(),
                    start.elapsed()
                );
                if q == "verify" {
                    assert_eq!(rows.len(), LIMIT);
                    assert_eq!(rows[0]["id"], "CAD-1");
                    assert_eq!(result["more"], true);
                } else {
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0]["id"], id);
                    assert_eq!(result["more"], false);
                }
            }
        }
    }

    #[test]
    fn issue_search_query_validation() {
        assert_eq!(query("q=%20CAD%2042%20").as_deref(), Some("cad 42"));
        assert_eq!(query("q=%C2%85CAD-42").as_deref(), Some("\u{85}cad-42"));
        assert_eq!(query("q=%EF%BB%BF%C2%85").as_deref(), Some("\u{85}"));
        for raw in ["", "q=", "q=+", "q=a&q=b", "q=a&project=x", "q=%FF", "q=%"] {
            assert!(query(raw).is_none(), "{raw}");
        }
        assert!(query(&format!("q={}", "é".repeat(256))).is_some());
        assert!(query(&format!("q={}", "é".repeat(257))).is_none());
    }
}
