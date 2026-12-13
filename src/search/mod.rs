//! Keyword and hybrid retrieval.
//!
//! The vector leg is an exact cosine over the stored f32 signatures. At the
//! 1.5.1 corpus size that is faster and stable; `hnsw_search` only cuts the
//! already-exact scores to the candidate width.

mod bm25;
mod bm25_cache;
mod hnsw;
mod stem;

pub use hnsw::Hnsw;

use crate::chunk::signature;
pub use bm25::Bm25;
pub(crate) use bm25_cache::{load as load_bm25, save as save_bm25};
pub(crate) use stem::{split_identifier, stem};

/// Fixed dimensionality of Stele's signature and HNSW vector space (2.8 Bonus #8).
pub const VECTOR_DIM: usize = 128;

const ALPHA: f64 = 0.42;
const EXACT_LIMIT: usize = 4096;
const TIER2_BOOST: f64 = 1.3;

/// Validate a caller-supplied f64 embedding vector against [`VECTOR_DIM`].
pub fn validate_vector_f64(values: &[f64]) -> Result<(), String> {
    if values.is_empty() {
        return Err("invalid vector".to_string());
    }
    if values.len() != VECTOR_DIM {
        return Err(format!(
            "invalid vector dimension {} (expected {VECTOR_DIM})",
            values.len()
        ));
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err("invalid vector (non-finite value)".to_string());
    }
    Ok(())
}

/// Validate an f32 vector against [`VECTOR_DIM`].
pub fn validate_vector_f32(values: &[f32]) -> Result<(), String> {
    if values.is_empty() {
        return Err("invalid vector".to_string());
    }
    if values.len() != VECTOR_DIM {
        return Err(format!(
            "invalid vector dimension {} (expected {VECTOR_DIM})",
            values.len()
        ));
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err("invalid vector (non-finite value)".to_string());
    }
    Ok(())
}

/// Checked cosine similarity: fails cleanly on empty, non-finite, or
/// mismatched-dimension vectors rather than silently truncating or zero-padding.
pub fn cosine_checked(left: &[f64], right: &[f32]) -> Result<f64, String> {
    if left.is_empty() || right.is_empty() {
        return Err("empty vector".to_string());
    }
    if left.len() != right.len() {
        return Err(format!(
            "vector dimension mismatch: query has {} dims, stored vector has {} dims",
            left.len(),
            right.len()
        ));
    }
    let mut dot = 0.0f64;
    let mut ln = 0.0f64;
    let mut rn = 0.0f64;
    for (&a, &b) in left.iter().zip(right.iter()) {
        let b = f64::from(b);
        if !a.is_finite() || !b.is_finite() {
            return Err("non-finite vector component".to_string());
        }
        dot += a * b;
        ln += a * a;
        rn += b * b;
    }
    if ln > 0.0 && rn > 0.0 {
        Ok(dot / (ln.sqrt() * rn.sqrt()))
    } else {
        Ok(0.0)
    }
}

/// Hybrid search with an explicit caller-supplied query vector, validating
/// dimension compatibility across all stored vectors before scoring.
pub fn hybrid_with_query_vector<'a>(
    index: &Bm25,
    docs: &[VectorDoc<'a>],
    query: &str,
    query_vector: &[f32],
    top_k: usize,
    rank_limit: usize,
    base_alpha: f64,
) -> Result<Vec<Scored>, String> {
    validate_vector_f32(query_vector)?;
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let query_f64: Vec<f64> = query_vector.iter().map(|&v| f64::from(v)).collect();
    let mut vector: Vec<(String, f64)> = Vec::with_capacity(docs.len());
    for doc in docs {
        let score = cosine_checked(&query_f64, doc.values)?;
        vector.push((doc.id.to_string(), score));
    }
    Ok(finish_hybrid(
        index, docs, query, vector, top_k, rank_limit, base_alpha,
    ))
}

#[derive(Clone)]
pub struct Scored {
    pub id: String,
    pub score: f64,
    pub source: &'static str,
}

pub fn keyword(index: &Bm25, query: &str, top_k: usize) -> Vec<Scored> {
    index
        .search(query, top_k.max(1) * 2)
        .into_iter()
        .take(top_k)
        .map(|(id, score)| Scored {
            id,
            score,
            source: "bm25",
        })
        .collect()
}

pub struct VectorDoc<'a> {
    pub id: &'a str,
    pub values: &'a [f32],
    pub tier2: bool,
}

pub fn hybrid<'a>(index: &Bm25, docs: &[VectorDoc<'a>], query: &str, top_k: usize) -> Vec<Scored> {
    hybrid_alpha(index, docs, query, top_k, ALPHA)
}

pub fn hybrid_alpha<'a>(
    index: &Bm25,
    docs: &[VectorDoc<'a>],
    query: &str,
    top_k: usize,
    base_alpha: f64,
) -> Vec<Scored> {
    hybrid_ranked(index, docs, query, top_k, top_k, base_alpha)
}

/// 1.5.2 hybrid ranking: `top_k * 3` vector candidates and `top_k * 2` BM25
/// candidates, cut to `rank_limit` (larger than `top_k` with a path prefix).
pub fn hybrid_ranked<'a>(
    index: &Bm25,
    docs: &[VectorDoc<'a>],
    query: &str,
    top_k: usize,
    rank_limit: usize,
    base_alpha: f64,
) -> Vec<Scored> {
    if top_k == 0 {
        return Vec::new();
    }
    let query_sig = signature(query);
    let vector: Vec<(String, f64)> = docs
        .iter()
        .map(|doc| (doc.id.to_string(), cosine_f32(&query_sig, doc.values)))
        .collect();
    finish_hybrid(index, docs, query, vector, top_k, rank_limit, base_alpha)
}

fn finish_hybrid<'a>(
    index: &Bm25,
    docs: &[VectorDoc<'a>],
    query: &str,
    mut vector: Vec<(String, f64)>,
    top_k: usize,
    rank_limit: usize,
    base_alpha: f64,
) -> Vec<Scored> {
    if docs.len() > EXACT_LIMIT {
        vector = hnsw_search(&vector, top_k * 3);
    } else {
        vector.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        vector.truncate(top_k * 3);
    }
    let bm = index.search(query, top_k.max(1) * 2);
    let mut ids: Vec<String> = Vec::new();
    for (id, _) in vector.iter().chain(bm.iter()) {
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.clone());
        }
    }
    if ids.is_empty() {
        return Vec::new();
    }
    let hnsw: Vec<(String, f64)> = vector;
    let hnsw_span = span(&hnsw);
    let max_raw = hnsw.iter().map(|(_, score)| *score).fold(0.0, f64::max);
    let bm_map: Vec<(String, f64)> = ids
        .iter()
        .map(|id| (id.clone(), index.score(query, id)))
        .collect();
    let max_bm = bm_map.iter().map(|(_, score)| *score).fold(0.0, f64::max);
    let alpha = search_alpha(query, base_alpha);
    let disagreement = rank_disagreement(&hnsw, &bm_map, 5);
    let flat = hnsw_span < 0.035 && hnsw.len() >= 4;
    let low = max_raw < 0.70;
    let clear = clear_winner(&hnsw, &bm_map);
    let fallback = (disagreement >= 0.5 || clear || flat || low) && max_bm > 0.0;
    let mut combined: Vec<Scored> = ids
        .into_iter()
        .map(|id| {
            let vec_score = if fallback {
                0.0
            } else {
                let mut score = minmax(&hnsw, &id);
                if docs.iter().any(|doc| doc.id == id && doc.tier2) {
                    score *= TIER2_BOOST;
                }
                score
            };
            let kw = if max_bm > 0.0 {
                bm_map
                    .iter()
                    .find(|(cand, _)| cand == &id)
                    .map(|(_, score)| score / max_bm)
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            let score = if fallback {
                kw
            } else {
                alpha * vec_score + (1.0 - alpha) * kw
            };
            Scored {
                id,
                score,
                source: if fallback { "bm25" } else { "hnsw" },
            }
        })
        .collect();
    combined.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.id.cmp(&b.id))
    });
    combined.truncate(rank_limit);
    combined
}

/// Greedy navigable scan used only above [`EXACT_LIMIT`].
pub fn hnsw_search(scored: &[(String, f64)], k: usize) -> Vec<(String, f64)> {
    let mut ordered = scored.to_vec();
    ordered.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    ordered.truncate(k.max(1));
    ordered
}

fn cosine_f32(left: &[f64; VECTOR_DIM], right: &[f32]) -> f64 {
    if right.len() != VECTOR_DIM {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut ln = 0.0f64;
    let mut rn = 0.0f64;
    for (value, &other) in left.iter().zip(right.iter()) {
        let other = f64::from(other);
        if !other.is_finite() {
            return 0.0;
        }
        dot += value * other;
        ln += value * value;
        rn += other * other;
    }
    if ln > 0.0 && rn > 0.0 {
        dot / (ln.sqrt() * rn.sqrt())
    } else {
        0.0
    }
}

fn span(scores: &[(String, f64)]) -> f64 {
    if scores.is_empty() {
        return 0.0;
    }
    let max = scores
        .iter()
        .map(|(_, score)| *score)
        .fold(f64::MIN, f64::max);
    let min = scores
        .iter()
        .map(|(_, score)| *score)
        .fold(f64::MAX, f64::min);
    max - min
}

fn minmax(scores: &[(String, f64)], id: &str) -> f64 {
    let Some((_, value)) = scores.iter().find(|(cand, _)| cand == id) else {
        return 0.0;
    };
    if scores.is_empty() {
        return 0.0;
    }
    let max = scores
        .iter()
        .map(|(_, score)| *score)
        .fold(f64::MIN, f64::max);
    let min = scores
        .iter()
        .map(|(_, score)| *score)
        .fold(f64::MAX, f64::min);
    if max > min {
        (value - min) / (max - min)
    } else {
        1.0
    }
}

fn rank_disagreement(hnsw: &[(String, f64)], bm: &[(String, f64)], top_k: usize) -> f64 {
    if hnsw.is_empty() || bm.is_empty() {
        return 0.0;
    }
    let mut left = hnsw.to_vec();
    let mut right = bm.to_vec();
    left.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    right.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    left.truncate(top_k);
    right.truncate(top_k);
    let overlap = left
        .iter()
        .filter(|(id, _)| right.iter().any(|(other, _)| other == id))
        .count();
    1.0 - overlap as f64 / left.len().max(1) as f64
}

fn clear_winner(hnsw: &[(String, f64)], bm: &[(String, f64)]) -> bool {
    if hnsw.len() < 2 {
        return false;
    }
    let mut scores: Vec<f64> = hnsw.iter().map(|(_, score)| *score).collect();
    scores.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let top = scores[0];
    let rest = if scores.len() > 3 {
        scores[3]
    } else {
        *scores.last().unwrap()
    };
    if top - rest <= 0.15 {
        return false;
    }
    let winner = hnsw
        .iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(id, _)| id.as_str())
        .unwrap_or("");
    let mut ranked = bm.to_vec();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    !ranked.iter().take(5).any(|(id, _)| id == winner)
}

fn search_alpha(query: &str, base: f64) -> f64 {
    let mut signals = 0;
    if query.contains('_') {
        signals += 1;
    }
    if has_camel(query) {
        signals += 1;
    }
    if query.chars().any(|ch| "{}[]();".contains(ch)) {
        signals += 1;
    }
    if has_keyword(query) {
        signals += 1;
    }
    if query.contains('.') && !query.ends_with('.') {
        signals += 1;
    }
    if signals >= 3 {
        (base - 0.3).max(0.3)
    } else if signals >= 1 {
        (base - 0.15).max(0.3)
    } else {
        (base - 0.40).max(0.08)
    }
}

fn has_camel(query: &str) -> bool {
    let chars: Vec<char> = query.chars().collect();
    chars.windows(3).any(|window| {
        window[0].is_ascii_uppercase()
            && window[1].is_ascii_lowercase()
            && window[2].is_ascii_uppercase()
    })
}

fn has_keyword(query: &str) -> bool {
    query
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .any(|word| {
            matches!(
                word,
                "def" | "class" | "function" | "import" | "const" | "let" | "var" | "fn" | "pub"
            )
        })
}

pub fn text_matches(pattern: &str, text: &str) -> Result<Vec<(usize, usize)>, String> {
    if pattern.is_empty() {
        return Ok(Vec::new());
    }
    let regex = crate::pyre::Regex::compile_linear(pattern)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    Ok(regex
        .find_iter(text)
        .into_iter()
        .map(|hit| (hit.start, hit.end))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_dimension_and_finiteness_are_validated() {
        assert!(validate_vector_f64(&[]).is_err());
        let short = validate_vector_f64(&[1.0; 3]).unwrap_err();
        assert!(
            short.contains("dimension 3") && short.contains("128"),
            "{short}"
        );
        let long = validate_vector_f64(&[1.0; 384]).unwrap_err();
        assert!(
            long.contains("dimension 384") && long.contains("128"),
            "{long}"
        );
        let mut bad = vec![0.0; VECTOR_DIM];
        bad[0] = f64::NAN;
        assert!(validate_vector_f64(&bad)
            .unwrap_err()
            .contains("non-finite"));
        assert!(validate_vector_f64(&[0.5; VECTOR_DIM]).is_ok());

        // cosine_checked rejects mismatched dimensions instead of silently truncating.
        assert!(cosine_checked(&[1.0; 128], &[1.0; 64]).is_err());
        assert!((cosine_checked(&[1.0; 128], &[1.0; 128]).unwrap() - 1.0).abs() < 1e-6);

        // cosine_f32 refuses mismatched legacy vectors instead of mis-scoring.
        assert_eq!(cosine_f32(&[1.0; 128], &[1.0; 3]), 0.0);
        assert_eq!(cosine_f32(&[1.0; 128], &[1.0; 384]), 0.0);

        // hybrid_with_query_vector fails cleanly on dimension mismatch.
        let mut bm = Bm25::new();
        bm.add("c1", "alpha beta");
        let wrong_doc = [VectorDoc {
            id: "c1",
            values: &[1.0; 64],
            tier2: true,
        }];
        assert!(
            hybrid_with_query_vector(&bm, &wrong_doc, "alpha", &[1.0; 128], 5, 5, 0.42).is_err()
        );
        let right_doc = [VectorDoc {
            id: "c1",
            values: &[1.0; 128],
            tier2: true,
        }];
        let hits =
            hybrid_with_query_vector(&bm, &right_doc, "alpha", &[1.0; 128], 5, 5, 0.42).unwrap();
        assert_eq!(hits.len(), 1);
    }
}
