//! Snapshot parsing and diagnostic metrics backing `crate::doctor`.

use crate::json::{self, Value};
use std::fs;
use std::path::Path;

pub(crate) struct ParsedStore {
    pub documents: i64,
    pub chunks: i64,
    pub symbols: i64,
    pub tokens: i64,
    pub tier2: i64,
    pub latest: f64,
    pub error: Option<String>,
    pub paths: Vec<String>,
    /// Chunk ids with their agent vectors (empty when none), in store order.
    pub vectors: Vec<(String, Vec<f32>)>,
}

pub(crate) fn read_snapshot(path: &Path) -> ParsedStore {
    let empty = ParsedStore {
        documents: 0,
        chunks: 0,
        symbols: 0,
        tokens: 0,
        tier2: 0,
        latest: 0.0,
        error: None,
        paths: Vec::new(),
        vectors: Vec::new(),
    };
    if !path.is_file() {
        return empty;
    }
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            return ParsedStore {
                error: Some(format!("snapshot.json unreadable: {err}")),
                ..empty
            };
        }
    };
    let value = match json::parse(&text) {
        Ok(value) => value,
        Err(err) => {
            return ParsedStore {
                error: Some(format!("snapshot.json did not parse: {err:?}")),
                ..empty
            };
        }
    };
    let documents = array_len(&value, "documents");
    let mut symbols = array_len(&value, "symbols");
    let chunk_rows = match field(&value, "chunks") {
        Some(Value::Array(rows)) => rows.as_slice(),
        _ => &[],
    };
    let mut tokens = 0i64;
    let mut tier2 = 0i64;
    let mut vectors = Vec::with_capacity(chunk_rows.len());
    for chunk in chunk_rows {
        let lanes: Vec<f32> = match field(chunk, "embedding") {
            Some(Value::Array(rows)) => rows
                .iter()
                .map(|lane| match lane {
                    Value::Float(number) => *number as f32,
                    Value::Int(number) => *number as f32,
                    _ => 0.0,
                })
                .collect(),
            _ => Vec::new(),
        };
        let id = match field(chunk, "id") {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        vectors.push((id, lanes));
        tokens += int_field(chunk, "tokens");
        let summary = field(chunk, "summary").is_some_and(|item| !matches!(item, Value::Null));
        let embedding = field(chunk, "embedding").is_some_and(|item| {
            matches!(item, Value::Array(rows) if !rows.is_empty())
                || matches!(item, Value::String(text) if !text.is_empty())
        });
        if summary || embedding {
            tier2 += 1;
        }
    }
    let mut paths = Vec::new();
    let mut latest = 0.0f64;
    if let Some(Value::Array(rows)) = field(&value, "documents") {
        for document in rows {
            if let Some(Value::String(path)) = field(document, "path") {
                paths.push(path.clone());
            }
            latest = latest.max(float_field(document, "indexed_at"));
        }
    }
    if let Some(Value::Array(rows)) = field(&value, "dynamic") {
        symbols += rows.len();
    }
    ParsedStore {
        documents: documents as i64,
        chunks: chunk_rows.len() as i64,
        symbols: symbols as i64,
        tokens,
        tier2,
        latest,
        error: None,
        paths,
        vectors,
    }
}

impl ParsedStore {
    pub(crate) fn index_health(&self, storage: &Path, opted_in: bool) -> Value {
        let symbol_graph_status = if self.symbols > 0 {
            "ready"
        } else if self.chunks > 0 {
            "empty_with_chunks"
        } else {
            "empty"
        };
        let chunk_store_status = if self.chunks > 0 {
            "ready"
        } else if self.documents > 0 {
            "empty_with_documents"
        } else {
            "empty"
        };
        let mut alerts = Vec::new();
        if let Some(error) = &self.error {
            alerts.push(error.clone());
        }
        if self.documents == 0 && self.error.is_none() {
            alerts.push(if opted_in {
                "No documents indexed yet; the first lookup builds the index (or run index)."
                    .to_string()
            } else {
                "No documents indexed; run index on project paths before search or symbols."
                    .to_string()
            });
        }
        if self.chunks > 0 && self.symbols == 0 {
            alerts.push(
                "Chunk store has data but the symbol graph is empty; index source files then run rebuild_symbols."
                    .to_string(),
            );
        }
        Value::object(vec![
            ("documents", Value::Int(self.documents)),
            ("chunks", Value::Int(self.chunks)),
            ("symbol_rows", Value::Int(self.symbols)),
            ("symbols_ready", Value::Bool(self.symbols > 0)),
            (
                "latest_indexed_at",
                if self.latest > 0.0 {
                    Value::Float(self.latest)
                } else {
                    Value::Null
                },
            ),
            ("storage_dir", Value::string(storage.display().to_string())),
            ("symbol_graph_status", Value::string(symbol_graph_status)),
            ("chunk_store_status", Value::string(chunk_store_status)),
            (
                "alerts",
                Value::Array(alerts.into_iter().map(Value::string).collect()),
            ),
        ])
    }

    pub(crate) fn db_health(&self, storage: &Path) -> Value {
        let store = storage.join("store");
        let snapshot = file_len(&store.join("snapshot.json"));
        let journal = file_len(&store.join("journal.jsonl"));
        let sigs = file_len(&store.join("signatures.bin"));
        let mut alerts = Vec::new();
        if let Some(error) = &self.error {
            alerts.push(Value::string(error));
        }
        Value::object(vec![
            (
                "table_rows",
                Value::object(vec![
                    ("documents", Value::Int(self.documents)),
                    ("chunks", Value::Int(self.chunks)),
                    ("symbols", Value::Int(self.symbols)),
                ]),
            ),
            ("growth_alerts", Value::Array(alerts)),
            ("journal_mode", Value::Null),
            ("synchronous", Value::Null),
            ("page_count", Value::Null),
            ("page_size", Value::Null),
            (
                "database_size_bytes",
                Value::Int((snapshot + journal + sigs) as i64),
            ),
            ("wal_size_bytes", Value::Int(0)),
            ("wal_autocheckpoint", Value::Null),
            ("busy_timeout_ms", Value::Null),
            ("recent_operations_1h", Value::Int(0)),
            ("recent_failures_1h", Value::Int(0)),
            ("busy_ratio", Value::Float(0.0)),
            (
                "recommended_action",
                Value::string(if self.error.is_some() {
                    "repair snapshot.json"
                } else {
                    "idle"
                }),
            ),
        ])
    }

    pub(crate) fn search_quality(&self, storage: &Path) -> Value {
        let coverage = if self.chunks == 0 {
            0.0
        } else {
            (self.tier2 as f64 / self.chunks as f64) * 100.0
        };
        let advice = if coverage < 5.0 {
            Some(
                "Tier-2 coverage is critically low. Most semantic searches will fall back to BM25.",
            )
        } else {
            None
        };
        Value::object(vec![
            ("total_chunks", Value::Int(self.chunks)),
            ("tier2_chunks", Value::Int(self.tier2)),
            ("tier2_coverage_percent", Value::Float(coverage)),
            ("hnsw_span", Value::Float(hnsw_span(storage, &self.vectors))),
            ("advice", advice.map(Value::string).unwrap_or(Value::Null)),
        ])
    }

    pub(crate) fn map_preview(&self) -> Value {
        let shown: Vec<Value> = self
            .paths
            .iter()
            .take(8)
            .map(|path| Value::object(vec![("path", Value::string(path))]))
            .collect();
        Value::object(vec![
            ("document_count", Value::Int(self.documents)),
            ("documents", Value::Array(shown)),
        ])
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn hnsw_span(storage: &Path, vectors: &[(String, Vec<f32>)]) -> f64 {
    let fingerprint = crate::engine::graph_fingerprint_of(
        vectors
            .iter()
            .map(|(id, lanes)| (id.as_str(), lanes.as_slice())),
    );
    let cache = storage.join("store").join("hnsw_stats.json");
    if vectors.len() >= crate::engine::GRAPH_CACHE_MIN {
        if let Some((_, _, span)) = crate::engine::read_graph_stats(&cache, &fingerprint) {
            return span;
        }
    }
    let count = vectors.len();
    let bytes = std::fs::read(storage.join("store").join("signatures.bin")).unwrap_or_default();
    if count == 0 {
        return 0.0;
    }
    let mut graph = crate::search::Hnsw::new();
    for (index, (id, lanes)) in vectors.iter().enumerate() {
        let vector = if lanes.len() == crate::search::VECTOR_DIM {
            lanes.clone()
        } else if bytes.len() >= (index + 1) * 128 * 4 {
            let start = index * 128 * 4;
            (0..128)
                .map(|lane| {
                    let offset = start + lane * 4;
                    let mut buf = [0u8; 4];
                    buf.copy_from_slice(&bytes[offset..offset + 4]);
                    f32::from_le_bytes(buf)
                })
                .collect()
        } else {
            vec![0.0; 128]
        };
        graph.insert(id, vector);
    }
    graph.probe_span()
}

fn array_len(value: &Value, key: &str) -> usize {
    match field(value, key) {
        Some(Value::Array(rows)) => rows.len(),
        _ => 0,
    }
}

fn int_field(value: &Value, key: &str) -> i64 {
    match field(value, key) {
        Some(Value::Int(number)) => *number,
        _ => 0,
    }
}

fn float_field(value: &Value, key: &str) -> f64 {
    match field(value, key) {
        Some(Value::Float(number)) => *number,
        Some(Value::Int(number)) => *number as f64,
        _ => 0.0,
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(pairs) = value else {
        return None;
    };
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, item)| item)
}
