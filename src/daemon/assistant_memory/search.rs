use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde_json::{json, Value};

use super::{
    normalize_fact_body, open_memory_dir, open_root, read_child_text, sorted_md_entries, MEMORY,
    MEMORY_FILE_MAX, SEARCH_MAX_HITS, TOPIC_FILES_MAX, TOPIC_FILE_MAX,
};
use crate::error::{Error, Result};

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn normalized_phrase(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Extract raw CJK-aware search tokens (ASCII/Latin words + CJK character bigrams
/// with 1-char CJK fallback), preserving duplicates for term-frequency counts.
fn tokenize_raw(text: &str) -> Vec<String> {
    let mut raw = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if is_cjk(ch) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run_len = i - start;
            if run_len == 1 {
                raw.push(chars[start].to_string());
            } else {
                for j in start..i - 1 {
                    let mut gram = String::with_capacity(8);
                    gram.push(chars[j]);
                    gram.push(chars[j + 1]);
                    raw.push(gram);
                }
            }
        } else if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            let mut word = String::new();
            while i < chars.len() {
                let c = chars[i];
                if !is_cjk(c) && (c.is_alphanumeric() || c == '-' || c == '_') {
                    for low in c.to_lowercase() {
                        word.push(low);
                    }
                    i += 1;
                } else {
                    break;
                }
            }
            if word.chars().any(char::is_alphanumeric) {
                raw.push(word);
            }
        } else {
            i += 1;
        }
    }
    raw
}

/// Extract deduplicated CJK-aware search terms capped at `max_terms`.
fn tokenize_search_terms(text: &str, max_terms: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for term in tokenize_raw(text) {
        if seen.insert(term.clone()) {
            out.push(term);
            if out.len() >= max_terms {
                break;
            }
        }
    }
    out
}

/// Find up to `max_hits` existing `MEMORY.md` bullets with high token/bigram
/// overlap so callers receive a non-blocking hint about potential staleness or conflict.
pub(super) fn find_similar_existing(
    before_text: &str,
    cleaned_fact: &str,
    max_hits: usize,
) -> Vec<String> {
    let new_terms = tokenize_search_terms(cleaned_fact, 24);
    if new_terms.len() < 2 {
        return Vec::new();
    }
    let mut scored: Vec<(usize, usize, String)> = Vec::new();
    for line in before_text.lines() {
        let trimmed = line.trim();
        if !(trimmed.starts_with("- ") || trimmed.starts_with("* ")) {
            continue;
        }
        let body = normalize_fact_body(trimmed);
        let existing_terms = tokenize_search_terms(&body, 48);
        if existing_terms.is_empty() {
            continue;
        }
        let existing_set: BTreeSet<&str> = existing_terms.iter().map(String::as_str).collect();
        let shared = new_terms
            .iter()
            .filter(|term| existing_set.contains(term.as_str()))
            .count();
        let min_len = new_terms.len().min(existing_terms.len());
        if shared >= 2 && shared * 2 >= min_len {
            scored.push((shared, existing_terms.len(), trimmed.to_string()));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(max_hits)
        .map(|(_, _, s)| s)
        .collect()
}

fn memory_file_priority(file: &str) -> u8 {
    if file == MEMORY {
        0
    } else if file == "memory/archive.md" {
        2
    } else if file.starts_with("memory/journal/") {
        3
    } else {
        1
    }
}

/// Bounded lexical BM25 + exact-phrase search across `MEMORY.md`, `memory/*.md`,
/// and `memory/journal/*.md`, supporting both Latin tokens and CJK bigrams.
pub fn search_memory(root: &Path, query: &str, limit: usize) -> Result<Value> {
    let q = query.trim();
    if q.is_empty() || q.len() > 256 || q.chars().any(char::is_control) {
        return Err(Error::rejected(
            "search query must be 1..=256 bytes with no control characters",
        ));
    }
    let tokens = tokenize_search_terms(q, 24);
    if tokens.is_empty() {
        return Err(Error::rejected("search query has no searchable terms"));
    }
    let norm_query = normalized_phrase(q);
    let phrase_eligible = tokens.len() > 1 || q.chars().any(is_cjk);
    let root_fd = open_root(root)?;
    let mut files: Vec<(String, String)> = Vec::new();
    if let Some(mem) = read_child_text(&root_fd, MEMORY, MEMORY_FILE_MAX)? {
        files.push((MEMORY.to_string(), mem));
    }
    if let Some(mem_dir) = open_memory_dir(&root_fd, false)? {
        for name in sorted_md_entries(&mem_dir)?
            .into_iter()
            .take(TOPIC_FILES_MAX)
        {
            if let Some(body) = read_child_text(&mem_dir, &name, TOPIC_FILE_MAX)? {
                files.push((format!("memory/{name}"), body));
            }
        }
        if let Ok(journal_dir) = mem_dir.open_child_dir(c"journal") {
            for name in sorted_md_entries(&journal_dir)?.into_iter().rev().take(24) {
                if let Some(body) = read_child_text(&journal_dir, &name, TOPIC_FILE_MAX)? {
                    files.push((format!("memory/journal/{name}"), body));
                }
            }
        }
    }

    struct CandidateLine<'a> {
        file: &'a str,
        priority: u8,
        line_no: usize,
        text: &'a str,
        dl: usize,
        tf: HashMap<String, usize>,
    }

    let mut docs: Vec<CandidateLine<'_>> = Vec::new();
    let mut total_len: usize = 0;
    let mut df: HashMap<&str, usize> = HashMap::new();
    for (file, body) in &files {
        let priority = memory_file_priority(file);
        for (idx, raw_line) in body.lines().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let line_tokens = tokenize_raw(trimmed);
            let dl = tokenize_raw(&normalize_fact_body(trimmed)).len().max(1);
            total_len = total_len.saturating_add(dl);
            let mut tf: HashMap<String, usize> = HashMap::new();
            for tok in line_tokens {
                *tf.entry(tok).or_insert(0) += 1;
            }
            for qt in &tokens {
                if tf.contains_key(qt.as_str()) {
                    *df.entry(qt.as_str()).or_insert(0) += 1;
                }
            }
            docs.push(CandidateLine {
                file: file.as_str(),
                priority,
                line_no: idx + 1,
                text: trimmed,
                dl,
                tf,
            });
        }
    }

    let n_docs = docs.len().max(1) as f64;
    let avgdl = (total_len as f64 / n_docs).max(1.0);
    const BM25_K1: f64 = 1.2;
    const BM25_B: f64 = 0.75;

    let cap = limit.clamp(1, SEARCH_MAX_HITS);
    struct RankedHit {
        exact_phrase: bool,
        score_milli: i64,
        priority: u8,
        file: String,
        line: usize,
        payload: Value,
    }
    let mut ranked: Vec<RankedHit> = Vec::new();
    for doc in docs {
        let mut matched = 0usize;
        let mut bm25 = 0.0f64;
        for qt in &tokens {
            let Some(&freq) = doc.tf.get(qt.as_str()) else {
                continue;
            };
            matched += 1;
            let doc_freq = df.get(qt.as_str()).copied().unwrap_or(1) as f64;
            let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let tf_f = freq as f64;
            let denom = tf_f + BM25_K1 * (1.0 - BM25_B + BM25_B * (doc.dl as f64 / avgdl));
            bm25 += idf * (tf_f * (BM25_K1 + 1.0)) / denom;
        }
        if matched == 0 {
            continue;
        }
        let norm_line = normalized_phrase(doc.text);
        let exact_phrase = !norm_query.is_empty() && norm_line.contains(&norm_query);
        let total_score = if exact_phrase && phrase_eligible {
            bm25 + 5.0
        } else {
            bm25
        };
        let score = (total_score * 1000.0).round() / 1000.0;
        let score_milli = (total_score * 1000.0).round() as i64;
        ranked.push(RankedHit {
            exact_phrase,
            score_milli,
            priority: doc.priority,
            file: doc.file.to_string(),
            line: doc.line_no,
            payload: json!({
                "file": doc.file,
                "line": doc.line_no,
                "matched_terms": matched,
                "exact_phrase": exact_phrase,
                "score": score,
                "text": doc.text,
            }),
        });
    }
    ranked.sort_by(|a, b| {
        b.exact_phrase
            .cmp(&a.exact_phrase)
            .then_with(|| b.score_milli.cmp(&a.score_milli))
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });
    let hits: Vec<Value> = ranked.into_iter().take(cap).map(|h| h.payload).collect();
    Ok(json!({
        "query": q,
        "terms": tokens,
        "hits": hits,
    }))
}
