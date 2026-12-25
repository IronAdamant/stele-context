//! In-memory warm lookup index for `Engine` (`QueryCache`).
//!
//! First-principles motivation:
//! - On a large Rust workspace (1M+ LOC, tens of thousands of chunks/symbols/edges),
//!   linear scans over `State.symbols`, `State.chunks`, and `State.edges` turn
//!   `find_definition`, `find_references`, and BFS `impact_radius` into O(V * E)
//!   or O(matches * chunks) operations.
//! - `QueryCache` lazily builds `HashMap` lookup tables once per `Store::generation()`
//!   so warm queries against an unchanged index execute in O(matches) without
//!   re-parsing `snapshot.json` or rescanning the full symbol/edge vectors.

use crate::store::State;
use crate::symbols::rust_precision::RustLineMeta;
use std::collections::HashMap;

/// Lazily maintained lookup tables valid for a single `Store::generation()`.
#[derive(Default)]
pub(crate) struct QueryCache {
    generation: u64,
    built: bool,
    symbols_by_name: HashMap<String, Vec<usize>>,
    chunks_by_id: HashMap<String, usize>,
    edges_by_source: HashMap<String, Vec<usize>>,
    edges_by_target: HashMap<String, Vec<usize>>,
    rust_file_meta: HashMap<String, Vec<RustLineMeta>>,
}

impl QueryCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Drop cached indexes (called on store reload/rollback/mutation).
    pub(crate) fn clear(&mut self) {
        self.built = false;
        self.symbols_by_name.clear();
        self.chunks_by_id.clear();
        self.edges_by_source.clear();
        self.edges_by_target.clear();
        self.rust_file_meta.clear();
    }

    /// Ensure the lookup tables match `generation` and `state`.
    pub(crate) fn ensure(&mut self, generation: u64, state: &State) {
        if self.built && self.generation == generation {
            return;
        }
        self.clear();
        self.generation = generation;
        self.chunks_by_id.reserve(state.chunks.len());
        for (idx, chunk) in state.chunks.iter().enumerate() {
            self.chunks_by_id.insert(chunk.id.clone(), idx);
        }
        self.symbols_by_name.reserve(state.symbols.len() / 2 + 1);
        for (idx, sym) in state.symbols.iter().enumerate() {
            self.symbols_by_name
                .entry(sym.name.clone())
                .or_default()
                .push(idx);
        }
        self.edges_by_source.reserve(state.edges.len() / 2 + 1);
        self.edges_by_target.reserve(state.edges.len() / 2 + 1);
        for (idx, edge) in state.edges.iter().enumerate() {
            self.edges_by_source
                .entry(edge.source.clone())
                .or_default()
                .push(idx);
            self.edges_by_target
                .entry(edge.target.clone())
                .or_default()
                .push(idx);
        }
        self.built = true;
    }

    /// Indices into `State.symbols` matching `name`.
    pub(crate) fn symbol_indices(&self, name: &str) -> &[usize] {
        self.symbols_by_name
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Index into `State.chunks` for `chunk_id`.
    pub(crate) fn chunk_index(&self, chunk_id: &str) -> Option<usize> {
        self.chunks_by_id.get(chunk_id).copied()
    }

    /// Indices into `State.edges` whose `source == chunk_id` (outgoing dependencies).
    pub(crate) fn outgoing_edges(&self, chunk_id: &str) -> &[usize] {
        self.edges_by_source
            .get(chunk_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Indices into `State.edges` whose `target == chunk_id` (incoming dependents).
    pub(crate) fn incoming_edges(&self, chunk_id: &str) -> &[usize] {
        self.edges_by_target
            .get(chunk_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Cached per-line `#[cfg(...)]` metadata for a Rust file path, computed on
    /// demand once per store generation.
    pub(crate) fn rust_meta_for(
        &mut self,
        path: &str,
        compute: impl FnOnce() -> Vec<RustLineMeta>,
    ) -> &[RustLineMeta] {
        if !self.rust_file_meta.contains_key(path) {
            let meta = compute();
            self.rust_file_meta.insert(path.to_string(), meta);
        }
        self.rust_file_meta
            .get(path)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
