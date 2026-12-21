use std::collections::HashMap;

use serde_json::{json, Value};

use crate::issue::{board, model};

use super::pct_decode;

const LIMIT: usize = 64;

pub(super) fn query(raw: &str) -> Option<Vec<String>> {
    let mut ids = Vec::new();
    for part in raw.split('&') {
        if ids.len() == LIMIT {
            return None;
        }
        let (key, value) = part.split_once('=')?;
        if pct_decode(key)?.as_str() != "id" {
            return None;
        }
        let id = pct_decode(value)?;
        if !model::valid_id(&id) {
            return None;
        }
        ids.push(id);
    }
    (!ids.is_empty()).then_some(ids)
}

pub(super) fn resolve<'a>(views: impl Iterator<Item = &'a board::View>, ids: &[String]) -> Value {
    let mut requested: HashMap<_, _> = ids.iter().map(|id| (id, None)).collect();
    for view in views {
        if let Some(project) = requested.get_mut(&view.issue.front.id) {
            *project = Some(&view.issue.project);
        }
    }
    let issues: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let project = requested.remove(id)??;
            Some(json!({"id": id, "project": project}))
        })
        .collect();
    json!({"issues": issues})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_enforces_id_grammar_and_counts_duplicates() {
        for invalid in [
            "",
            "id",
            "id=",
            "id=CAD-0",
            "id=cad-1",
            "id=CAD-1&extra=x",
            "id=CAD-1&",
            "id=CAD-%",
            "id=CAD-1,OPS-2",
            "id=CAD-1234567890",
        ] {
            assert!(query(invalid).is_none(), "{invalid}");
        }
        assert!(query(&vec!["id=CAD-1"; 64].join("&")).is_some());
        assert!(query(&vec!["id=CAD-1"; 65].join("&")).is_none());
        assert_eq!(query("%69d=CAD%2D01").unwrap(), vec!["CAD-01"]);
    }
}
