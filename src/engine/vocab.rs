//! Vocabulary-grounded query expansion and persisted search-outcome matching
//! (2.8, PB-3 #161/#162).
//!
//! Query terms are expanded strictly against verified symbol identifiers
//! already stored in `snapshot.json` (`state.symbols` and `state.dynamic`).
//! No external thesaurus or invented synonyms are ever emitted: when no
//! indexed symbol matches, expansion returns an empty list honestly.
//!
//! Persisted `SearchRow` outcomes (`useful_hub`, `dead_end`, `corrected`) are
//! surfaced to subsequent queries so scouts skip exhausted trails.

use super::name_variants;
use super::query::py_query_identifiers;
use crate::json::Value;
use crate::search::{split_identifier, stem};
use crate::store::State;
use std::collections::{HashMap, HashSet};

/// Allowed persisted outcome tags for `State.search_log` entries (#162).
pub(crate) const OUTCOMES: &[&str] = &["useful_hub", "dead_end", "corrected"];

const EXPAND_STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "have", "are", "was", "not", "all", "but",
    "how", "what", "where", "when", "who", "why", "does", "into", "onto", "over", "under", "only",
    "some", "any", "each", "file", "files", "code", "find", "show", "get", "set",
];

pub(crate) fn is_valid_outcome(tag: &str) -> bool {
    OUTCOMES.contains(&tag)
}

/// Extract normalized query tokens (raw parts and Porter stems) from `query`.
fn query_terms(
    query: &str,
) -> (
    HashSet<String>,
    Vec<String>,
    HashSet<String>,
    HashSet<String>,
) {
    let mut exact_lower = HashSet::new();
    let mut stems = Vec::new();
    let mut raw_parts = HashSet::new();
    let mut variants = HashSet::new();

    for word in query.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
        if word.is_empty() {
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if lower.len() >= 2 {
            exact_lower.insert(lower.clone());
        }
        for v in name_variants::variants(word) {
            variants.insert(v.to_ascii_lowercase());
        }
        let parts = split_identifier(word);
        if parts.len() >= 2 {
            let joined = parts.concat();
            if joined.len() >= 6 {
                variants.insert(joined);
            }
            variants.insert(parts.join("_"));
        }
        for part in parts {
            if part.len() < 3
                || part.chars().all(|ch| ch.is_ascii_digit())
                || EXPAND_STOP_WORDS.contains(&part.as_str())
            {
                continue;
            }
            raw_parts.insert(part.clone());
            let stemmed = stem(&part);
            if stemmed.len() >= 2 && !stems.contains(&stemmed) {
                stems.push(stemmed);
            }
        }
    }

    for ident in py_query_identifiers(query) {
        exact_lower.insert(ident.to_ascii_lowercase());
        for v in name_variants::variants(&ident) {
            variants.insert(v.to_ascii_lowercase());
        }
    }

    (exact_lower, stems, raw_parts, variants)
}

/// Expand `query` strictly against verified symbol definitions already present
/// in `state` (`snapshot.json`). Returns up to `max_terms` verified symbol
/// names, ordered by match strength and specificity, or an empty vector when
/// no indexed symbol matches.
pub(super) fn expand_query(
    state: &State,
    query: &str,
    path_ok: impl Fn(&str) -> bool,
    max_terms: usize,
) -> Vec<String> {
    if max_terms == 0 {
        return Vec::new();
    }
    let (exact_lower, query_stems, query_parts, query_variants) = query_terms(query);
    if query_stems.is_empty() && query_variants.is_empty() {
        return Vec::new();
    }

    // Gather verified definition symbols from snapshot.json + dynamic table,
    // counting distinct defining files per symbol for specificity ranking.
    let mut symbol_files: HashMap<&str, HashSet<&str>> = HashMap::new();
    for sym in &state.symbols {
        if sym.role != "definition" || sym.kind == "field" || sym.name.len() < 3 {
            continue;
        }
        if !path_ok(&sym.path) {
            continue;
        }
        symbol_files
            .entry(sym.name.as_str())
            .or_default()
            .insert(sym.path.as_str());
    }
    for sym in &state.dynamic {
        if sym.role != "definition" || sym.name.len() < 3 {
            continue;
        }
        if !path_ok(&sym.path) {
            continue;
        }
        symbol_files
            .entry(sym.name.as_str())
            .or_default()
            .insert(sym.path.as_str());
    }

    // Score each verified symbol strictly by identifier-part / stem / variant
    // overlap with the query. No external synonyms are ever synthesized.
    type ScoreKey = (u8, usize, usize, usize, usize);
    let mut scored: Vec<(ScoreKey, &str)> = Vec::new();
    for (name, files) in symbol_files {
        let lower = name.to_ascii_lowercase();
        if exact_lower.contains(&lower) {
            continue;
        }
        let parts = split_identifier(name);
        if parts.is_empty() {
            continue;
        }
        let sym_parts: Vec<String> = parts
            .into_iter()
            .filter(|part| part.len() >= 2 && !EXPAND_STOP_WORDS.contains(&part.as_str()))
            .collect();
        if sym_parts.is_empty() {
            continue;
        }
        let sym_stems: HashSet<String> = sym_parts
            .iter()
            .filter(|part| part.len() >= 3)
            .map(|part| stem(part))
            .collect();
        let sym_joined = sym_parts.concat();
        let sym_snake = sym_parts.join("_");
        let sym_variants = name_variants::variants(name);

        let variant_hit = query_variants.contains(&lower)
            || query_variants.contains(&sym_joined)
            || query_variants.contains(&sym_snake)
            || sym_parts.iter().any(|part| query_variants.contains(part))
            || sym_variants
                .iter()
                .any(|v| exact_lower.contains(&v.to_ascii_lowercase()));

        let matched_stems = query_stems
            .iter()
            .filter(|qs| sym_stems.contains(qs.as_str()))
            .count();
        let exact_part_hits = query_parts
            .iter()
            .filter(|qp| sym_parts.iter().any(|sp| sp == *qp))
            .count();

        if !variant_hit && matched_stems == 0 {
            continue;
        }
        // For multi-term queries, avoid expanding into overly long unrelated
        // symbols that share only a single generic piece.
        if !variant_hit && query_stems.len() >= 2 && matched_stems == 1 && sym_parts.len() > 3 {
            continue;
        }
        let coverage = (matched_stems * 1000) / sym_parts.len().max(1);
        let specificity = usize::MAX - files.len().min(usize::MAX - 1);
        scored.push((
            (
                u8::from(variant_hit),
                matched_stems,
                exact_part_hits,
                coverage,
                specificity,
            ),
            name,
        ));
    }

    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
    scored
        .into_iter()
        .take(max_terms)
        .map(|(_, name)| name.to_string())
        .collect()
}

/// Matching prior tagged search outcomes (`useful_hub`, `dead_end`, `corrected`)
/// across `state.search_log` so subsequent scouts see prior verdicts and skip
/// exhausted trails (#162).
pub(super) fn prior_outcomes(
    state: &State,
    query: &str,
    current_session: Option<&str>,
) -> Vec<(bool, Value)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let (_, q_stems_vec, _, _) = query_terms(trimmed);
    let q_stems: HashSet<String> = q_stems_vec.into_iter().collect();

    let mut matched: Vec<(u8, u8, f64, bool, Value)> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    // Walk newest-first so the latest verdict for a (session, pattern) wins.
    for (sess, row) in state.search_log.iter().rev() {
        let Some(outcome) = row.outcome.as_deref() else {
            continue;
        };
        let exact = row.pattern.trim().eq_ignore_ascii_case(trimmed);
        let overlap = if exact {
            true
        } else if !q_stems.is_empty() {
            let (_, r_stems_vec, _, _) = query_terms(&row.pattern);
            let r_stems: HashSet<String> = r_stems_vec.into_iter().collect();
            let inter = q_stems.intersection(&r_stems).count();
            let union = q_stems.union(&r_stems).count();
            union > 0 && inter * 2 >= union
        } else {
            false
        };
        if !overlap {
            continue;
        }
        let key = (sess.clone(), row.pattern.trim().to_ascii_lowercase());
        if !seen.insert(key) {
            continue;
        }
        let same_session = current_session.is_some_and(|cur| cur == sess);
        let mut fields = vec![
            ("session_id".to_string(), Value::string(sess)),
            ("pattern".to_string(), Value::string(&row.pattern)),
            ("tool".to_string(), Value::string(&row.tool)),
            ("outcome".to_string(), Value::string(outcome)),
            (
                "files_with_matches".to_string(),
                Value::Int(row.files_with_matches),
            ),
            ("searched_at".to_string(), Value::Float(row.at)),
        ];
        if let Some(note) = row.outcome_note.as_deref().filter(|text| !text.is_empty()) {
            fields.push(("note".to_string(), Value::string(note)));
        }
        let is_exact_dead_end = exact && outcome == "dead_end";
        matched.push((
            u8::from(exact),
            u8::from(same_session),
            row.at,
            is_exact_dead_end,
            Value::Object(fields),
        ));
    }

    matched.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| right.2.total_cmp(&left.2))
    });
    matched
        .into_iter()
        .take(5)
        .map(|(_, _, _, dead, value)| (dead, value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{SearchRow, Symbol};

    fn def(name: &str, path: &str) -> Symbol {
        Symbol {
            name: name.to_string(),
            kind: "function".to_string(),
            role: "definition".to_string(),
            line: 1,
            container: None,
            chunk_id: format!("{path}:0"),
            path: path.to_string(),
            chunk_index: 0,
            item_kind: None,
            cfg_test: false,
            cfg_gates: Vec::new(),
        }
    }

    #[test]
    fn expands_only_to_verified_snapshot_symbols() {
        let mut state = State::default();
        state.symbols.push(def("verify_auth_token", "src/auth.rs"));
        state.symbols.push(def("TokenCache", "src/cache.rs"));
        state.symbols.push(def("StrPosition", "src/sql.rs"));
        state.symbols.push(def("strposition_sql", "src/gen.rs"));
        state.symbols.push(def("unrelated_helper", "src/misc.rs"));

        let expanded = expand_query(&state, "verify token auth", |_| true, 5);
        assert_eq!(
            expanded.first().map(String::as_str),
            Some("verify_auth_token")
        );
        assert!(expanded.contains(&"TokenCache".to_string()));
        assert!(!expanded.contains(&"unrelated_helper".to_string()));

        // Cross-case variant expansion builds on name_variants.
        let camel_to_snake = expand_query(&state, "StrPosition", |_| true, 5);
        assert!(
            camel_to_snake.contains(&"strposition_sql".to_string()),
            "{camel_to_snake:?}"
        );
        let snake_to_camel = expand_query(&state, "str_position", |_| true, 5);
        assert!(
            snake_to_camel.contains(&"StrPosition".to_string()),
            "{snake_to_camel:?}"
        );

        // Zero-match honesty: never hallucinate synonyms for absent concepts.
        let none = expand_query(&state, "kubernetes helm chart", |_| true, 5);
        assert!(none.is_empty(), "{none:?}");

        // Respects path_prefix filter.
        let scoped = expand_query(&state, "verify token", |p| p.starts_with("src/cache"), 5);
        assert_eq!(scoped, vec!["TokenCache".to_string()]);
    }

    #[test]
    fn prior_outcomes_surface_dead_ends_across_scouts() {
        let mut state = State::default();
        state.search_log.push((
            "scout-1".to_string(),
            SearchRow {
                pattern: "legacy_oauth_flow".to_string(),
                tool: "agent_grep".to_string(),
                files_checked: 10,
                files_with_matches: 0,
                at: 100.0,
                outcome: Some("dead_end".to_string()),
                outcome_note: Some("removed in v2; auth lives in jwt.rs".to_string()),
            },
        ));
        let hits = prior_outcomes(&state, "legacy_oauth_flow", Some("scout-2"));
        assert_eq!(hits.len(), 1);
        assert!(hits[0].0, "exact dead_end flagged");
        let rendered = crate::json::to_string(&hits[0].1);
        assert!(rendered.contains("\"outcome\":\"dead_end\""), "{rendered}");
        assert!(rendered.contains("jwt.rs"), "{rendered}");
    }
}
