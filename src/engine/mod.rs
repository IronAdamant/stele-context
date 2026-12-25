//! Index, detect, and the commands that read the native store.
//! Public methods take a project-relative path and honor mtime+size.

mod fingerprint;
pub(crate) mod fresh;
pub(crate) mod gitindex;
mod name_variants;
mod ops;
pub mod overlay;
mod own_body;
pub(crate) mod progress;
mod python_mentions;
mod query;
mod query_cache;
mod references;
mod vocab;

pub use query::DefOptions;
pub use references::{RefOptions, FIELD_ROWS};

use crate::chunk::{self, Produced};
use crate::config;
use crate::hash::{hex, sha256};
use crate::json::Value;
use crate::root::{detect_project_root, resolve_storage_dir};
use crate::search::Bm25;
use crate::store::{Chunk, Document, Store, Symbol};
use crate::symbols;
use crate::walk;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Engine {
    pub cwd: PathBuf,
    pub storage: PathBuf,
    store: Store,
    bm25: Bm25,
    bm25_ready: bool,
    /// Chunks the in-process keyword index does not hold. 1.5.2 updates its
    /// BM25 incrementally and `llm_embed` does not add a memory chunk to it,
    /// so a memory chunk created after the index was built stays out of
    /// keyword search until the index is built again from the store.
    bm25_excluded: HashSet<String>,
    hnsw: std::cell::RefCell<crate::search::Hnsw>,
    hnsw_ready: std::cell::Cell<bool>,
    /// The graph numbers for the current store, once known.
    graph_cache: std::cell::Cell<Option<(i64, f64, f64)>>,
    /// Warm O(1) lookup tables keyed by `store.generation()` so repeated queries
    /// against an unchanged index never linearly rescan symbols/chunks/edges.
    query_cache: std::cell::RefCell<query_cache::QueryCache>,
    chunk_size: usize,
    max_chunk_size: usize,
    respect_gitignore: bool,
    skip_dirs: Vec<String>,
    merge_threshold: f64,
    change_threshold: f64,
    search_alpha: f64,
    max_history_entries: i64,
    /// Detect can answer from document mtime and size. Chunk bodies stay
    /// unloaded until a file actually differs.
    documents_only: bool,
    /// A `.git` or `.stele-context.toml` marker was found. Without one,
    /// 1.5.2 has no project root: document paths are absolute and
    /// `project_root` is null.
    rooted: bool,
    /// `project_root` as 1.5.2 prints it (`Path.cwd().resolve()`).
    root_text: std::cell::OnceCell<String>,
    server_agent: String,
    file_reads: Vec<(String, String, Vec<String>, f64)>,
    operations: u64,
    failures: u64,
    /// A worktree overlay (2.4): an in-memory copy of the base index with
    /// the worktree's changed files re-indexed. It writes no locks and
    /// sends no change notes; the base index and other agents never see it.
    overlay: bool,
    /// An index job's counter and stop flag (2.6): `index` ticks it per
    /// file and stops early when it says so.
    progress: Option<std::sync::Arc<progress::Progress>>,
    /// New files a refresh offered to `index` that its walk left out
    /// (ignored): not offered again by this process (2.7, `fresh`).
    not_indexed: std::cell::RefCell<HashSet<String>>,
    /// True when this project opted in to auto-building on first lookup
    /// (on-disk store, `.stele-context.toml`, `--storage-dir`, or
    /// `STELE_CONTEXT_STORAGE_DIR`).
    opted_in: bool,
}

impl Engine {
    /// Reload the on-disk snapshot and invalidate derived in-memory caches so a
    /// failed save never leaves unsaved mutations visible to later calls.
    pub(crate) fn rollback_to_disk(&mut self) {
        if self.store.reload_full().is_ok() {
            self.bm25 = Bm25::new();
            self.bm25_ready = false;
            self.bm25_excluded.clear();
            self.hnsw_ready.set(false);
            self.graph_cache.set(None);
            self.query_cache.borrow_mut().clear();
        }
    }

    /// Run the next `index` calls as this job.
    pub(crate) fn attach_progress(&mut self, progress: std::sync::Arc<progress::Progress>) {
        self.progress = Some(progress);
    }

    pub fn document_count(&self) -> usize {
        self.store.state.documents.len()
    }

    /// True when this engine is backed by an in-memory ephemeral store and
    /// must not create files, locks, or coordination state on disk (#153).
    pub fn is_ephemeral(&self) -> bool {
        self.store.is_ephemeral()
    }

    /// The project root this engine indexes (its marker directory), else
    /// its working directory.
    pub fn project_dir(&self) -> PathBuf {
        detect_project_root(&self.cwd).unwrap_or_else(|| self.cwd.clone())
    }

    /// True when some indexed document lies under `rel` (a file or folder,
    /// relative to the project, `/` or `\` separated). `.` and empty are
    /// the whole index.
    pub fn covers(&self, rel: &str) -> bool {
        let want = rel.replace('\\', "/");
        let want = want.trim_start_matches("./").trim_end_matches('/');
        if want.is_empty() || want == "." {
            return !self.store.state.documents.is_empty();
        }
        self.store.state.documents.iter().any(|doc| {
            let path = doc.path.replace('\\', "/");
            path == want || path.starts_with(&format!("{want}/"))
        })
    }

    /// True when an index of `paths` walks every top-level folder and file
    /// the index holds (or the index is empty), so the commit it is built
    /// at can be recorded (2.7).
    fn covers_roots(&self, paths: &[String]) -> bool {
        if self.store.state.documents.is_empty() || whole_project(paths) || !self.rooted {
            return true;
        }
        let named: Vec<String> = paths
            .iter()
            .map(|path| {
                rel_of(&self.cwd, &self.cwd.join(path))
                    .replace('\\', "/")
                    .trim_end_matches('/')
                    .to_string()
            })
            .collect();
        self.indexed_roots()
            .iter()
            .all(|root| named.iter().any(|path| path == root || path.is_empty()))
    }

    /// The folder arguments among `paths`, as `/`-separated document-path
    /// prefixes (`.` and files left out). Stored paths use the platform's
    /// separator, so callers compare with `/` on both sides.
    fn folder_prefixes(&self, paths: &[String]) -> Vec<String> {
        paths
            .iter()
            .filter_map(|path| {
                let abs = self.cwd.join(path);
                abs.is_dir().then(|| {
                    // The key `collect` gives the folder's files, cut there.
                    let key = if self.rooted {
                        rel_of(&self.cwd, &abs)
                    } else {
                        absolute_text(&self.cwd, path)
                    };
                    key.replace('\\', "/").trim_end_matches('/').to_string()
                })
            })
            .filter(|prefix| prefix != "." && !prefix.is_empty())
            .collect()
    }

    /// The top-level folders the index holds documents under.
    pub fn indexed_roots(&self) -> Vec<String> {
        match crate::store::field_of(&self.store.state.summary(), "roots") {
            Some(Value::Array(rows)) => rows
                .iter()
                .filter_map(|row| match row {
                    Value::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    pub fn open(storage_flag: Option<&Path>) -> Result<Engine, String> {
        let cwd = std::env::current_dir().map_err(|err| format!("cwd: {err}"))?;
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        let storage = resolve_storage_dir(storage_flag, &loaded, root.as_deref())?;
        Self::finish(cwd, storage, loaded, false, root, false).map(|(engine, _)| engine)
    }

    pub fn open_from(cwd: PathBuf, storage_flag: Option<&Path>) -> Result<Engine, String> {
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        let storage = resolve_storage_dir(storage_flag, &loaded, root.as_deref())?;
        Self::finish(cwd, storage, loaded, false, root, false).map(|(engine, _)| engine)
    }

    /// `open_from` for a CLI lookup (2.7), with how the index differs from
    /// the project (`drift`). The look at HEAD and the indexed folders runs
    /// on a second thread while this one parses the store, so it adds
    /// little to the lookup's time; the answer is still built only after
    /// both are done.
    pub(crate) fn open_lookup(
        cwd: PathBuf,
        storage_flag: Option<&Path>,
    ) -> Result<(Engine, fresh::Drift), String> {
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        let storage = resolve_storage_dir(storage_flag, &loaded, root.as_deref())?;
        let (engine, disk) = Self::finish(cwd, storage, loaded, false, root, true)?;
        let drift = match disk {
            Some(disk) => engine.drift_from(disk),
            None => engine.drift(),
        };
        Ok((engine, drift))
    }

    /// Open for `detect`. Document rows are enough while every indexed file
    /// still matches mtime and size.
    pub fn open_detect(cwd: PathBuf, storage_flag: Option<&Path>) -> Result<Engine, String> {
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        let storage = resolve_storage_dir(storage_flag, &loaded, root.as_deref())?;
        Self::finish(cwd, storage, loaded, true, root, false).map(|(engine, _)| engine)
    }

    pub fn open_at(cwd: PathBuf, storage: PathBuf) -> Result<Engine, String> {
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        Self::finish(cwd, storage, loaded, false, root, false).map(|(engine, _)| engine)
    }

    /// True when an on-disk native store (`snapshot.json`) already exists for
    /// `cwd` / `storage_flag`. Creates zero files (#153).
    pub fn has_store(cwd: &Path, storage_flag: Option<&Path>) -> bool {
        let root = detect_project_root(cwd);
        let loaded = config::load(root.as_deref());
        resolve_storage_dir(storage_flag, &loaded, root.as_deref())
            .is_ok_and(|storage| Store::exists_on_disk(&storage))
    }

    /// True when this project already has a store on disk, an explicit
    /// `.stele-context.toml` opt-in marker (#153), or a store location given
    /// from outside: `--storage-dir`, or `STELE_CONTEXT_STORAGE_DIR` (a
    /// harness that runs Stele for the project sets it). Then the first
    /// lookup builds the index. Creates zero files.
    pub fn is_opted_in(cwd: &Path, storage_flag: Option<&Path>) -> bool {
        Self::is_opted_in_with(
            cwd,
            storage_flag,
            std::env::var_os("STELE_CONTEXT_STORAGE_DIR").as_deref(),
        )
    }

    /// `is_opted_in` with the environment's storage folder passed in.
    pub fn is_opted_in_with(
        cwd: &Path,
        storage_flag: Option<&Path>,
        storage_env: Option<&std::ffi::OsStr>,
    ) -> bool {
        if storage_flag.is_some() || storage_env.is_some_and(|dir| !dir.is_empty()) {
            return true;
        }
        if Self::has_store(cwd, storage_flag) {
            return true;
        }
        detect_project_root(cwd).is_some_and(|root| root.join(".stele-context.toml").is_file())
    }

    /// Resolve the storage path for `cwd` without touching the filesystem.
    pub fn storage_path_for(cwd: &Path, storage_flag: Option<&Path>) -> Result<PathBuf, String> {
        let root = detect_project_root(cwd);
        let loaded = config::load(root.as_deref());
        resolve_storage_dir(storage_flag, &loaded, root.as_deref())
    }

    /// Open a read-only in-memory engine backed by an empty [`Store::memory`],
    /// creating zero files or directories on disk (#153).
    pub fn open_memory(cwd: PathBuf, storage_flag: Option<&Path>) -> Result<Engine, String> {
        let root = detect_project_root(&cwd);
        let loaded = config::load(root.as_deref());
        let storage = resolve_storage_dir(storage_flag, &loaded, root.as_deref())?;
        let rooted = root.is_some();
        let cwd = if rooted {
            cwd
        } else {
            crate::root::resolved(&cwd)
        };
        let opted_in = Self::is_opted_in(&cwd, storage_flag);
        Ok(Engine {
            cwd,
            storage: storage.clone(),
            store: Store::memory(&storage),
            bm25: Bm25::new(),
            bm25_ready: true,
            bm25_excluded: HashSet::new(),
            hnsw: std::cell::RefCell::new(crate::search::Hnsw::new()),
            hnsw_ready: std::cell::Cell::new(true),
            graph_cache: std::cell::Cell::new(None),
            query_cache: std::cell::RefCell::new(query_cache::QueryCache::new()),
            chunk_size: loaded.chunk_size.unwrap_or(256).max(1) as usize,
            max_chunk_size: loaded.max_chunk_size.unwrap_or(4096).max(1) as usize,
            respect_gitignore: loaded.respect_gitignore.unwrap_or(true),
            skip_dirs: loaded.skip_dirs.clone().unwrap_or_default(),
            merge_threshold: loaded.merge_threshold.unwrap_or(0.7),
            change_threshold: loaded.change_threshold.unwrap_or(0.85),
            search_alpha: loaded.search_alpha.unwrap_or(0.42),
            max_history_entries: loaded.max_history_entries.unwrap_or(1000),
            documents_only: false,
            rooted,
            root_text: std::cell::OnceCell::new(),
            server_agent: String::new(),
            file_reads: Vec::new(),
            operations: 0,
            failures: 0,
            overlay: false,
            progress: None,
            not_indexed: std::cell::RefCell::new(HashSet::new()),
            opted_in,
        })
    }

    /// `look`: also look at HEAD and the indexed folders while the store
    /// loads (`fresh::look`); `Some` only when that ran over the documents
    /// the engine holds.
    fn finish(
        cwd: PathBuf,
        storage: PathBuf,
        loaded: config::Config,
        documents_only: bool,
        root: Option<PathBuf>,
        look: bool,
    ) -> Result<(Engine, Option<fresh::Disk>), String> {
        let rooted = root.is_some();
        // Without a root, document paths are absolute, so they need 1.5.2's
        // resolved form now. With one, only project_root's text does, and
        // that is resolved when it is first printed.
        let cwd = if rooted {
            cwd
        } else {
            crate::root::resolved(&cwd)
        };
        let (store, disk) = if documents_only {
            (Store::open_documents(&storage)?, None)
        } else if look {
            // `project_dir()` of the engine being opened.
            let project = root.unwrap_or_else(|| cwd.clone());
            let at = &cwd;
            Store::open_beside(&storage, |text| {
                let docs = crate::store::documents_in(text)?;
                let none = HashSet::new();
                (!docs.is_empty())
                    .then(|| (docs.len(), fresh::look(&project, at, rooted, &docs, &none)))
            })?
        } else {
            (Store::open(&storage)?, None)
        };
        Ok(Engine {
            cwd,
            storage,
            store,
            bm25: Bm25::new(),
            bm25_ready: false,
            bm25_excluded: HashSet::new(),
            hnsw: std::cell::RefCell::new(crate::search::Hnsw::new()),
            hnsw_ready: std::cell::Cell::new(false),
            graph_cache: std::cell::Cell::new(None),
            query_cache: std::cell::RefCell::new(query_cache::QueryCache::new()),
            chunk_size: loaded.chunk_size.unwrap_or(256).max(1) as usize,
            max_chunk_size: loaded.max_chunk_size.unwrap_or(4096).max(1) as usize,
            respect_gitignore: loaded.respect_gitignore.unwrap_or(true),
            skip_dirs: loaded.skip_dirs.clone().unwrap_or_default(),
            merge_threshold: loaded.merge_threshold.unwrap_or(0.7),
            change_threshold: loaded.change_threshold.unwrap_or(0.85),
            search_alpha: loaded.search_alpha.unwrap_or(0.42),
            max_history_entries: loaded.max_history_entries.unwrap_or(1000),
            documents_only,
            rooted,
            root_text: std::cell::OnceCell::new(),
            server_agent: String::new(),
            file_reads: Vec::new(),
            operations: 0,
            failures: 0,
            overlay: false,
            progress: None,
            not_indexed: std::cell::RefCell::new(HashSet::new()),
            opted_in: true,
        })
        .map(|mut engine| {
            if !engine.documents_only {
                // 1.5.2 reloads the graph with insert_count = len(nodes).
                engine.store.state.inserts = engine.store.state.chunks.len() as u64;
                engine.file_lines_once();
            }
            // Only a look over the documents the engine holds counts (a
            // snapshot whose whole parse failed loads empty).
            let disk = disk
                .filter(|(looked, _)| *looked == engine.store.state.documents.len())
                .map(|(_, disk)| disk);
            (engine, disk)
        })
    }

    /// A store from before 2.3 counts symbol lines from the top of each
    /// chunk. Convert it once: map the chunks of every file that is still
    /// as indexed (size and mtime) onto that file and extract its symbols
    /// again with file lines and the 2.3 references. Files that changed get
    /// both when they are re-indexed.
    fn file_lines_once(&mut self) {
        self.file_lines_pass();
        self.symbol_rules_once();
    }

    /// A store extracted with older symbol rules (`symbols::RULES`) gets its
    /// Rust chunks extracted again from the stored text and line maps; the
    /// other languages' rules did not change. Runs once per store.
    fn symbol_rules_once(&mut self) {
        if self.store.state.symbol_rules >= symbols::RULES {
            return;
        }
        self.store.state.symbol_rules = symbols::RULES;
        if self.store.state.symbols.is_empty() {
            return;
        }
        // The extension commit_piece hands to the extractor.
        let rust = |path: &str, language: Option<&str>| {
            language
                .unwrap_or_else(|| extension_of(path))
                .eq_ignore_ascii_case("rs")
        };
        let mut fresh: Vec<Symbol> = Vec::new();
        let mut touched: HashSet<String> = HashSet::new();
        let mut positions: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for sym in &self.store.state.symbols {
            positions.insert(sym.chunk_id.clone(), sym.chunk_index);
        }
        type RustChunk = (String, String, String, Vec<(u32, u32)>);
        let chunks: Vec<RustChunk> = self
            .store
            .state
            .chunks
            .iter()
            .filter(|chunk| rust(&chunk.path, chunk.language.as_deref()))
            .map(|chunk| {
                (
                    chunk.id.clone(),
                    chunk.path.clone(),
                    chunk.content.clone(),
                    chunk.line_map.clone(),
                )
            })
            .collect();
        let mut file_meta_cache: std::collections::HashMap<
            String,
            crate::symbols::rust_precision::RustFileAnalysis,
        > = std::collections::HashMap::new();
        for (id, path, content, line_map) in chunks {
            let position = positions.get(&id).copied().unwrap_or(0);
            let analysis = file_meta_cache.entry(path.clone()).or_insert_with(|| {
                let abs = self.cwd.join(&path);
                fs::read_to_string(&abs)
                    .map(|src| crate::symbols::rust_precision::analyze_file(&src))
                    .unwrap_or_default()
            });
            for hit in symbols::extract_all("rs", &content) {
                let _id = self.take_symbol_id();
                let abs_line = chunk::lines::absolute(&line_map, hit.line);
                let line_meta = analysis.at(abs_line);
                let mut cfg_gates = hit.cfg_gates;
                for g in line_meta.cfg_gates {
                    if !cfg_gates.contains(&g) {
                        cfg_gates.push(g);
                    }
                }
                fresh.push(Symbol {
                    name: hit.name,
                    kind: hit.kind,
                    role: hit.role,
                    line: abs_line,
                    container: hit.container,
                    chunk_id: id.clone(),
                    path: path.clone(),
                    chunk_index: position,
                    item_kind: hit.item_kind,
                    cfg_test: hit.cfg_test || line_meta.cfg_test,
                    cfg_gates,
                });
            }
            touched.insert(id);
        }
        if touched.is_empty() {
            return;
        }
        self.store
            .state
            .symbols
            .retain(|sym| !touched.contains(&sym.chunk_id));
        self.store.state.symbols.extend(fresh);
        self.store.state.edges = symbols::build_edges(&self.store.state.symbols);
        self.query_cache.borrow_mut().clear();
        let _ = self.store.save(
            "symbol_rules",
            &Value::object(vec![
                ("rules", Value::Int(symbols::RULES)),
                ("chunks", Value::Int(touched.len() as i64)),
            ]),
        );
    }

    fn file_lines_pass(&mut self) {
        if self.store.state.symbol_lines {
            return;
        }
        self.store.state.symbol_lines = true;
        if self.store.state.symbols.is_empty() {
            return;
        }
        let documents: Vec<(String, u64, i64)> = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| (doc.path.clone(), doc.size, doc.mtime_ns))
            .collect();
        let mut by_path: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();
        for (at, chunk) in self.store.state.chunks.iter().enumerate() {
            by_path.entry(chunk.path.clone()).or_default().push(at);
        }
        let mut converted: HashSet<String> = HashSet::new();
        let mut fresh: Vec<Symbol> = Vec::new();
        for (path, size, mtime) in documents {
            if crate::media::is_media(extension_of(&path)) {
                continue;
            }
            let abs = self.cwd.join(&path);
            let Ok(meta) = fs::metadata(&abs) else {
                continue;
            };
            if meta.len() != size || mtime_ns(&meta) != mtime {
                continue;
            }
            let Ok(bytes) = fs::read(&abs) else {
                continue;
            };
            let text = chunk::read_python_text(&bytes);
            let file_lines: Vec<&str> = text.split('\n').collect();
            let mut order = by_path.remove(&path).unwrap_or_default();
            order.sort_by_key(|at| self.store.state.chunks[*at].start);
            // Map each chunk onto the file, then extract its symbols again:
            // file lines, plus the references 2.3 finds that 1.5.2 does not.
            let rust_analysis = extension_of(&path)
                .eq_ignore_ascii_case("rs")
                .then(|| crate::symbols::rust_precision::analyze_file(&text));
            let mut cursor = 0usize;
            for (position, at) in order.iter().enumerate() {
                let chunk = &mut self.store.state.chunks[*at];
                chunk.line_map = chunk::lines::line_map(&file_lines, &chunk.content, &mut cursor);
                let chunk = chunk.clone();
                let ext = chunk
                    .language
                    .clone()
                    .unwrap_or_else(|| extension_of(&chunk.path).to_string());
                for hit in symbols::extract_all(&ext, &chunk.content) {
                    let _id = self.take_symbol_id();
                    let abs_line = chunk::lines::absolute(&chunk.line_map, hit.line);
                    let (cfg_test, cfg_gates) = if let Some(analysis) = &rust_analysis {
                        let m = analysis.at(abs_line);
                        let mut gates = hit.cfg_gates;
                        for g in m.cfg_gates {
                            if !gates.contains(&g) {
                                gates.push(g);
                            }
                        }
                        (hit.cfg_test || m.cfg_test, gates)
                    } else {
                        (hit.cfg_test, hit.cfg_gates)
                    };
                    fresh.push(Symbol {
                        name: hit.name,
                        kind: hit.kind,
                        role: hit.role,
                        line: abs_line,
                        container: hit.container,
                        chunk_id: chunk.id.clone(),
                        path: path.clone(),
                        chunk_index: position,
                        item_kind: hit.item_kind,
                        cfg_test,
                        cfg_gates,
                    });
                }
            }
            converted.insert(path);
        }
        if converted.is_empty() {
            return;
        }
        self.store
            .state
            .symbols
            .retain(|sym| !converted.contains(&sym.path));
        self.store.state.symbols.extend(fresh);
        self.store.state.edges = symbols::build_edges(&self.store.state.symbols);
        self.query_cache.borrow_mut().clear();
        let _ = self.store.save(
            "symbol_lines",
            &Value::object(vec![("documents", Value::Int(converted.len() as i64))]),
        );
    }

    /// MCP stdio registers this id, the same way 1.5.2 registers
    /// `stele-context-mcp-<pid>`, and index takes its document locks.
    pub(crate) fn server_agent(&self) -> &str {
        &self.server_agent
    }

    /// Between tool calls a server lets go of the store, so another agent's
    /// server or the CLI can use it.
    pub fn release_store(&mut self) {
        self.store.unlock();
    }

    /// Take the store back for a tool call. When another process wrote it
    /// meanwhile, reload it and drop what was derived from the old state.
    pub fn reacquire_store(&mut self) -> Result<(), String> {
        if !self.store.relock()? {
            return Ok(());
        }
        self.store.reload_full()?;
        self.documents_only = false;
        self.file_lines_once();
        self.bm25 = Bm25::new();
        self.bm25_ready = false;
        self.bm25_excluded.clear();
        self.hnsw_ready.set(false);
        self.graph_cache.set(None);
        self.query_cache.borrow_mut().clear();
        Ok(())
    }

    pub fn remember_server_agent(&mut self, id: &str) {
        self.server_agent = id.to_string();
    }

    pub fn register_server_agent(&self) {
        if self.server_agent.is_empty() || self.store.is_ephemeral() {
            return;
        }
        let root = self
            .root_text
            .get_or_init(|| crate::root::resolved(&self.cwd).display().to_string())
            .clone();
        crate::locks::register_agent(&self.cwd, &self.server_agent, &root);
    }

    pub fn set_server_agent(&mut self, id: &str) {
        self.remember_server_agent(id);
        self.register_server_agent();
    }

    pub fn index(&mut self, paths: &[String], force: bool) -> Result<Value, String> {
        if let Some(err) = self.store.corrupt_error() {
            if !force {
                return Err(format!(
                    "corrupt store ({err}); refusing to overwrite without --force (run `stele-context index --force` or `stele-context warm --force`)"
                ));
            }
            self.store.clear_corrupt();
        }
        // 2.6: the commit the index is built at, for `ready`'s stale check.
        let head = if self.overlay {
            None
        } else {
            gitindex::head_commit(&self.project_dir())
        };
        let head_moved = head
            .as_deref()
            .is_some_and(|head| head != self.store.state.indexed_head);
        let covers_all = self.covers_roots(paths);
        if self.documents_only && !force && !self.store.state.documents.is_empty() {
            if !head_moved {
                if let Some(result) = self.index_if_unchanged(paths)? {
                    return Ok(result);
                }
            }
            self.store.reload_full()?;
            self.documents_only = false;
            self.file_lines_once();
        }
        let files = collect(
            &self.cwd,
            paths,
            self.respect_gitignore,
            &self.skip_dirs,
            self.rooted,
        )?;
        let mut indexed_rows = Vec::new();
        let mut skipped_rows = Vec::new();
        let mut seen = Vec::new();
        let mut fresh = Vec::new();
        let mut total_chunks = 0i64;
        let mut total_tokens = 0i64;
        let known: std::collections::HashMap<String, (u64, i64, i64)> = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| {
                (
                    doc.path.clone(),
                    (doc.size, doc.mtime_ns, doc.chunk_count as i64),
                )
            })
            .collect();
        let progress = self.progress.clone();
        if let Some(progress) = &progress {
            progress.set_total(files.len());
        }
        let mut stopped: Option<String> = None;
        for (rel, abs) in &files {
            if let Some(progress) = &progress {
                if progress.should_stop() {
                    stopped = progress.stopped();
                    break;
                }
                progress.tick();
            }
            seen.push(rel.clone());
            let meta = fs::metadata(abs).map_err(|err| format!("{rel}: {err}"))?;
            if !force {
                if let Some((size, mtime, count)) = known.get(rel) {
                    if *size == meta.len() && *mtime == mtime_ns(&meta) {
                        let count = *count;
                        skipped_rows.push(Value::object(vec![
                            ("path", Value::string(rel)),
                            ("reason", Value::string("Unchanged")),
                            ("chunk_count", Value::Int(count)),
                        ]));
                        continue;
                    }
                }
            }
            let (chunk_count, tokens, modality) = self.reindex_file(rel, abs, &meta)?;
            total_chunks += chunk_count;
            total_tokens += tokens;
            fresh.push(rel.clone());
            indexed_rows.push(Value::object(vec![
                ("path", Value::string(rel)),
                ("chunk_count", Value::Int(chunk_count)),
                ("total_tokens", Value::Int(tokens)),
                ("modality", Value::string(modality)),
            ]));
        }
        let before = self.store.state.documents.len();
        // A job stopped early has not seen every file: nothing is dropped.
        if stopped.is_none() {
            self.drop_unseen(paths, &seen);
        }
        let removed = before as i64 - self.store.state.documents.len() as i64;
        // 2.7: the commit is recorded only by a run that covered every
        // folder the index holds; indexing one file after a commit does not
        // make the rest current. When a forced rebuild (e.g. pre-2.6 upgrade)
        // stops early on a time budget, skip saving so `summary.json` is not
        // written prematurely before the background forced job finishes.
        if let Some(head) = head.as_ref().filter(|_| stopped.is_none() && covers_all) {
            self.store.state.indexed_head = head.clone();
        }
        let should_save = (!indexed_rows.is_empty() && !(force && stopped.is_some()))
            || removed > 0
            || ((force || head_moved) && stopped.is_none());
        if should_save {
            self.rebuild_bm25();
            if !self.overlay && !self.store.is_ephemeral() {
                crate::root::ensure_git_exclude(&self.project_dir(), &self.storage);
            }
            // 1.5.2 locks what the server indexed for its agent. With no git
            // directory there is no shared coordination file, so the locks
            // live in this store, where `stats` counts them.
            if !self.server_agent.is_empty()
                && !fresh.is_empty()
                && crate::locks::coordination_dir(&self.cwd).is_none()
            {
                crate::locks::hold_auto(
                    &mut self.store.state.locks,
                    &fresh,
                    &self.server_agent,
                    now_secs(),
                );
            }
            if let Err(err) = self.store.save(
                "index",
                &Value::object(vec![
                    ("indexed", Value::Int(indexed_rows.len() as i64)),
                    ("skipped", Value::Int(skipped_rows.len() as i64)),
                    ("removed", Value::Int(removed.max(0))),
                ]),
            ) {
                self.rollback_to_disk();
                return Err(err);
            }
            if self.max_history_entries > 0
                && self.store.state.change_log.len() > self.max_history_entries as usize
            {
                let _ = self.prune_history(None, Some(self.max_history_entries));
            }
            if !self.overlay && !self.store.is_ephemeral() {
                crate::locks::note_indexed(&self.cwd, &fresh, &self.server_agent);
            }
            if !self.server_agent.is_empty() && !self.overlay && !self.store.is_ephemeral() {
                crate::locks::hold_shared(&self.cwd, &fresh, &self.server_agent, now_secs());
            }
        }
        let mut out = vec![
            ("indexed", Value::Array(indexed_rows)),
            ("skipped", Value::Array(skipped_rows)),
            ("errors", Value::Array(Vec::new())),
            ("conflicts", Value::Array(Vec::new())),
            ("total_chunks", Value::Int(total_chunks)),
            ("total_tokens", Value::Int(total_tokens)),
        ];
        if let Some(reason) = stopped {
            out.push(("stopped", Value::string(reason)));
            out.push((
                "files_not_reached",
                Value::Int((files.len() - seen.len()) as i64),
            ));
        }
        Ok(Value::object(out))
    }

    pub fn detect(&mut self, scan_new: bool) -> Result<Value, String> {
        self.detect_with(scan_new, None, 200, "")
    }

    pub fn detect_with(
        &mut self,
        scan_new: bool,
        only: Option<&[String]>,
        limit: usize,
        agent: &str,
    ) -> Result<Value, String> {
        // 2.8 (#153): on an unindexed/ephemeral store (no snapshot on disk yet),
        // answer read-only without touching `.stele-context/`, `changes.jsonl`,
        // `.git/info/exclude`, or `.git/stele-context/coordination.json`.
        if self.store.is_ephemeral() && !self.overlay {
            let mut new_rows = Vec::new();
            if scan_new && self.rooted {
                let files = collect(
                    &self.cwd,
                    &[".".to_string()],
                    self.respect_gitignore,
                    &self.skip_dirs,
                    self.rooted,
                )?;
                let wanted: Option<HashSet<String>> =
                    only.filter(|paths| !paths.is_empty()).map(|paths| {
                        paths
                            .iter()
                            .map(|path| {
                                path.replace('\\', "/").trim_start_matches("./").to_string()
                            })
                            .collect()
                    });
                for (rel, _) in &files {
                    if let Some(wanted) = &wanted {
                        let norm = rel.replace('\\', "/");
                        if !wanted.contains(&norm) {
                            continue;
                        }
                    }
                    new_rows.push(Value::object(vec![
                        ("path", Value::string(rel)),
                        ("reason", Value::string("New file (scan)")),
                    ]));
                }
            }
            let mut result = Value::object(vec![
                ("unchanged", Value::Array(Vec::new())),
                ("modified", Value::Array(Vec::new())),
                ("new", Value::Array(new_rows)),
                ("removed", Value::Array(Vec::new())),
                ("conflicts", Value::Array(Vec::new())),
                ("kv_restored", Value::Int(0)),
                ("kv_reprocessed", Value::Int(0)),
                ("indexed", Value::Bool(false)),
            ]);
            if limit > 0 {
                truncate_detect(&mut result, limit);
            }
            return Ok(result);
        }
        let agent = if agent.is_empty() {
            self.server_agent.clone()
        } else {
            agent.to_string()
        };
        if let Some(session) = self
            .store
            .state
            .sessions
            .iter_mut()
            .find(|session| session.id == "default")
        {
            if !agent.is_empty() {
                session.agent = agent.clone();
            }
        } else {
            self.store.state.sessions.push(crate::store::Session {
                id: "default".to_string(),
                searches: Vec::new(),
                reads: Vec::new(),
                read_meta: Vec::new(),
                kv: Vec::new(),
                created_at: now_us(),
                updated_at: now_us(),
                turn: 0,
                tokens: 0,
                agent: agent.clone(),
                attached: Vec::new(),
                kv_state: Vec::new(),
            });
        }
        let files = collect(
            &self.cwd,
            &[".".to_string()],
            self.respect_gitignore,
            &self.skip_dirs,
            self.rooted,
        )?;
        let mut unchanged = Vec::new();
        let mut modified = Vec::new();
        let mut new_rows = Vec::new();
        let mut removed = Vec::new();
        let mut kv_restored = 0i64;
        let mut kv_reprocessed = 0i64;
        if only.is_none() {
            // 1.5.2 checks every path that has chunks. A `memory:` chunk has
            // no file, so it is removed; that is not the aligned fast path.
            let mut aligned = !self.store.state.memory_hint && self.memory_paths().is_empty();
            unchanged.reserve(self.store.state.documents.len());
            for doc in &self.store.state.documents {
                let abs = self.cwd.join(&doc.path);
                let Ok(meta) = fs::metadata(&abs) else {
                    aligned = false;
                    break;
                };
                if doc.size == meta.len() && doc.mtime_ns == mtime_ns(&meta) {
                    unchanged.push(doc.path.clone());
                } else {
                    aligned = false;
                    break;
                }
            }
            if aligned {
                // 1.5.2 scans for new files only under a project root.
                if scan_new && self.rooted {
                    let have: std::collections::HashSet<&str> = self
                        .store
                        .state
                        .documents
                        .iter()
                        .map(|doc| doc.path.as_str())
                        .collect();
                    for (rel, _) in &files {
                        if !have.contains(rel.as_str()) {
                            new_rows.push(Value::object(vec![
                                ("path", Value::string(rel)),
                                ("reason", Value::string("New file (scan)")),
                            ]));
                        }
                    }
                }
                let mut result = Value::object(vec![
                    ("unchanged", strings(&unchanged)),
                    ("modified", Value::Array(Vec::new())),
                    ("new", Value::Array(new_rows)),
                    ("removed", Value::Array(Vec::new())),
                    ("conflicts", Value::Array(Vec::new())),
                    ("kv_restored", Value::Int(0)),
                    ("kv_reprocessed", Value::Int(0)),
                ]);
                if limit > 0 {
                    truncate_detect(&mut result, limit);
                }
                self.remember_change(&result);
                return Ok(result);
            }
            if self.documents_only {
                self.store.reload_full()?;
                self.documents_only = false;
                self.file_lines_once();
                self.hnsw_ready.set(false);
                self.graph_cache.set(None);
            }
            unchanged.clear();
        }
        let docs: std::collections::HashMap<String, (u64, i64)> = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| (doc.path.clone(), (doc.size, doc.mtime_ns)))
            .collect();
        let mut indexed: Vec<String> = if let Some(only) = only {
            if only.is_empty() {
                docs.keys().cloned().collect()
            } else {
                only.to_vec()
            }
        } else {
            docs.keys().cloned().collect()
        };
        let memory: HashSet<String> = if only.is_none_or(|only| only.is_empty()) {
            self.memory_paths().into_iter().collect()
        } else {
            HashSet::new()
        };
        indexed.extend(memory.iter().cloned());
        if scan_new && self.rooted {
            for (rel, _) in &files {
                if !docs.contains_key(rel) {
                    new_rows.push(Value::object(vec![
                        ("path", Value::string(rel)),
                        ("reason", Value::string("New file (scan)")),
                    ]));
                }
            }
        }
        for rel in &indexed {
            let abs = self.cwd.join(rel);
            if !abs.is_file() {
                removed.push(rel.clone());
                // 1.5.2 `remove_document` finds no document row for a memory
                // chunk and deletes nothing, so the chunk stays and the next
                // detect lists it again.
                if !memory.contains(rel) {
                    // The document row goes, and with it the lock 1.5.2
                    // keeps on that row.
                    self.store.state.locks.retain(|lock| &lock.path != rel);
                    self.drop_path(rel);
                }
                continue;
            }
            let meta = fs::metadata(&abs).map_err(|err| format!("{rel}: {err}"))?;
            let unchanged_fast = docs
                .get(rel.as_str())
                .is_some_and(|(size, mtime)| *size == meta.len() && *mtime == mtime_ns(&meta));
            if unchanged_fast {
                unchanged.push(rel.clone());
                continue;
            }
            let bytes = fs::read(&abs).map_err(|err| format!("{rel}: {err}"))?;
            let media = crate::media::is_media(crate::chunk::extension_of(rel));
            let sha = if media {
                hex(&sha256(&bytes))
            } else {
                hex(&sha256(chunk::read_python_text(&bytes).as_bytes()))
            };
            let old = self
                .store
                .state
                .documents
                .iter()
                .find(|doc| &doc.path == rel)
                .map(|doc| doc.sha256.clone())
                .unwrap_or_default();
            if old == sha {
                unchanged.push(rel.clone());
                continue;
            }
            let old_short: String = old.chars().take(16).collect();
            let new_short: String = sha.chars().take(16).collect();
            modified.push(Value::object(vec![
                ("path", Value::string(rel)),
                ("old_hash", Value::string(old_short)),
                ("new_hash", Value::string(new_short)),
            ]));
            let produced = chunk::chunk_bytes(
                rel,
                &bytes,
                self.chunk_size,
                self.max_chunk_size,
                self.merge_threshold,
            );
            let old_chunks: Vec<(usize, usize, String, String)> = self
                .store
                .state
                .chunks
                .iter()
                .filter(|chunk| chunk.path == *rel)
                .map(|chunk| {
                    (
                        chunk.start,
                        chunk.end,
                        chunk.sha256.clone(),
                        chunk.content.clone(),
                    )
                })
                .collect();
            let all_sigs: Vec<[f64; 128]> = self
                .store
                .state
                .chunks
                .iter()
                .map(|chunk| chunk::signature(&chunk.content))
                .collect();
            let (restored, reprocessed) =
                classify_kv(&old_chunks, &all_sigs, &produced, self.change_threshold);
            kv_restored += restored;
            kv_reprocessed += reprocessed;
            self.reindex_file(rel, &abs, &meta)?;
        }
        if !modified.is_empty() && !self.overlay && !self.store.is_ephemeral() {
            let paths: Vec<String> = modified
                .iter()
                .map(|row| crate::store::string_field(row, "path"))
                .filter(|path| !path.is_empty())
                .collect();
            crate::locks::note_change(&self.cwd, &paths, &agent, "modified");
        }
        if !removed.is_empty() && !self.overlay && !self.store.is_ephemeral() {
            crate::locks::note_change(&self.cwd, &removed, &agent, "removed");
        }
        // A memory chunk is reported but stays stored, so it alone changes
        // nothing that needs rebuilding or saving.
        let dropped = removed.iter().any(|path| !memory.contains(path));
        if dropped || !modified.is_empty() {
            self.rebuild_bm25();
            self.store.save("detect", &Value::object(vec![]))?;
        }
        let mut result = Value::object(vec![
            ("unchanged", strings(&unchanged)),
            ("modified", Value::Array(modified)),
            ("new", Value::Array(new_rows)),
            ("removed", strings(&removed)),
            ("conflicts", Value::Array(Vec::new())),
            ("kv_restored", Value::Int(kv_restored)),
            ("kv_reprocessed", Value::Int(kv_reprocessed)),
        ]);
        if limit > 0 {
            truncate_detect(&mut result, limit);
        }
        self.remember_change(&result);
        Ok(result)
    }

    pub fn remove(&mut self, path: &str) -> Result<Value, String> {
        let rel = self.doc_path(path);
        let known = self.store.state.documents.iter().any(|doc| doc.path == rel);
        if !known {
            return Ok(Value::object(vec![("removed", Value::Bool(false))]));
        }
        let chunk_ids: Vec<String> = self
            .store
            .state
            .chunks
            .iter()
            .filter(|chunk| chunk.path == rel)
            .map(|chunk| chunk.id.clone())
            .collect();
        let annotations_removed = self
            .store
            .state
            .annotations
            .iter()
            .filter(|note| note.path == rel)
            .count();
        let chunks_removed = chunk_ids.len() as i64;
        self.store.state.locks.retain(|lock| lock.path != rel);
        self.drop_path(&rel);
        self.rebuild_bm25();
        if !self.overlay && !self.store.is_ephemeral() {
            crate::locks::note_change(
                &self.cwd,
                std::slice::from_ref(&rel),
                &self.server_agent,
                "removed",
            );
        }
        self.store.save(
            "remove",
            &Value::object(vec![("path", Value::string(&rel))]),
        )?;
        Ok(Value::object(vec![
            ("removed", Value::Bool(true)),
            (
                "chunk_ids",
                Value::Array(chunk_ids.into_iter().map(Value::String).collect()),
            ),
            ("chunks_removed", Value::Int(chunks_removed)),
            (
                "annotations_removed",
                Value::Int(annotations_removed as i64),
            ),
        ]))
    }

    pub fn stats(&self) -> Value {
        let mut storage = self.storage_report();
        if let Value::Object(pairs) = &mut storage {
            if let Some((_, item)) = pairs.iter_mut().find(|(key, _)| key == "history_count") {
                *item = Value::Int(self.store.state.change_log.len() as i64);
            }
        }
        let chunks = self.store.state.chunks.len() as i64;
        let symbols = (self.store.state.symbols.len() + self.store.state.dynamic.len()) as i64;
        let ready = symbols > 0;
        Value::object(vec![
            ("version", Value::string(crate::VERSION)),
            ("storage", storage),
            (
                "index",
                Value::object(vec![
                    ("node_count", Value::Int(chunks)),
                    ("max_level", Value::Int(self.graph_stats().0)),
                    ("avg_connections", Value::Float(self.graph_stats().1)),
                    ("insert_count", Value::Int(self.store.state.inserts as i64)),
                    ("chunk_count", Value::Int(chunks)),
                ]),
            ),
            (
                "config",
                Value::object(vec![
                    ("chunk_size", Value::Int(self.chunk_size as i64)),
                    ("max_chunk_size", Value::Int(self.max_chunk_size as i64)),
                    ("merge_threshold", Value::Float(self.merge_threshold)),
                    ("change_threshold", Value::Float(self.change_threshold)),
                    ("search_alpha", Value::Float(self.search_alpha)),
                ]),
            ),
            ("index_health", self.index_health(chunks, symbols, ready)),
            ("project_root", self.project_root_value()),
        ])
    }

    fn index_health(&self, chunks: i64, symbols: i64, ready: bool) -> Value {
        Value::object(vec![
            (
                "documents",
                Value::Int(self.store.state.documents.len() as i64),
            ),
            ("chunks", Value::Int(chunks)),
            ("symbol_rows", Value::Int(symbols)),
            ("symbols_ready", Value::Bool(ready)),
            ("latest_indexed_at", self.indexed_stamp()),
            (
                "storage_dir",
                Value::string(self.storage.display().to_string()),
            ),
            (
                "symbol_graph_status",
                Value::string(if ready { "ready" } else { "empty" }),
            ),
            ("chunk_store_status", Value::string("ready")),
            (
                "seconds_since_last_index",
                // 2.6: null on an index never built (not "0 seconds ago").
                self.seconds_since_last_index()
                    .map(Value::Float)
                    .unwrap_or(Value::Null),
            ),
            ("alerts", Value::Array(Vec::new())),
        ])
    }

    /// Storage block of Python `get_stats()["storage"]`, for `GET /health`.
    pub fn storage_report(&self) -> Value {
        let state = &self.store.state;
        let tokens: i64 = state.chunks.iter().map(|chunk| chunk.tokens as i64).sum();
        let definitions = state.dynamic.len() as i64
            + state
                .symbols
                .iter()
                .filter(|symbol| symbol.role == "definition")
                .count() as i64;
        let references = state
            .symbols
            .iter()
            .filter(|symbol| symbol.role == "reference")
            .count() as i64;
        let now = now_secs();
        let expired = state.locks.iter().filter(|lock| lock.until <= now).count() as i64;
        let mut agents = Vec::new();
        for lock in &state.locks {
            if !agents.iter().any(|agent| agent == &lock.agent) {
                agents.push(lock.agent.clone());
            }
        }
        let last_conflict = state.conflicts.iter().map(|row| row.at).max();
        let kv_bytes = kv_cache_bytes(&self.storage);
        let store_dir = self.storage.join("store");
        let database_size = file_len(&store_dir.join("snapshot.json"))
            + file_len(&store_dir.join("journal.jsonl"))
            + file_len(&store_dir.join("signatures.bin"))
            + file_len(&store_dir.join("bm25.bin"));
        Value::object(vec![
            ("chunk_count", Value::Int(state.chunks.len() as i64)),
            ("document_count", Value::Int(state.documents.len() as i64)),
            ("session_count", Value::Int(state.sessions.len() as i64)),
            ("total_tokens", Value::Int(tokens)),
            (
                "version_count",
                Value::Int(state.chunk_history.len() as i64),
            ),
            (
                "annotation_count",
                Value::Int(state.annotations.len() as i64),
            ),
            (
                "history_count",
                Value::Int(journal_lines(&store_dir.join("journal.jsonl")) as i64),
            ),
            ("kv_cache_size_bytes", Value::Int(kv_bytes as i64)),
            ("database_size_bytes", Value::Int(database_size as i64)),
            (
                "storage_dir",
                Value::string(self.storage.display().to_string()),
            ),
            (
                "symbol_count",
                Value::Int((state.symbols.len() + state.dynamic.len()) as i64),
            ),
            ("definition_count", Value::Int(definitions)),
            ("reference_count", Value::Int(references)),
            ("edge_count", Value::Int(state.edges.len() as i64)),
            (
                "runtime_symbol_count",
                Value::Int(state.dynamic.len() as i64),
            ),
            ("locked_documents", Value::Int(state.locks.len() as i64)),
            ("expired_locks", Value::Int(expired)),
            ("active_lock_agents", Value::Int(agents.len() as i64)),
            ("total_conflicts", Value::Int(state.conflicts.len() as i64)),
            (
                "last_conflict_at",
                last_conflict.map(Value::Int).unwrap_or(Value::Null),
            ),
        ])
    }

    pub fn map(&self) -> Value {
        self.map_with(None, None, None)
    }

    pub fn map_with(
        &self,
        prefix: Option<&str>,
        max_documents: Option<usize>,
        max_ann_chars: Option<usize>,
    ) -> Value {
        let mut docs: Vec<Value> = self
            .store
            .state
            .documents
            .iter()
            .filter(|doc| self.under_prefix(prefix, &doc.path))
            .map(|doc| {
                let chunks: Vec<_> = self
                    .store
                    .state
                    .chunks
                    .iter()
                    .filter(|chunk| chunk.path == doc.path)
                    .collect();
                let tokens: i64 = chunks.iter().map(|chunk| chunk.tokens as i64).sum();
                let notes: Vec<Value> = self
                    .store
                    .state
                    .annotations
                    .iter()
                    .filter(|note| note.path == doc.path && note.target_type == "document")
                    .map(|note| {
                        Value::object(vec![
                            ("id", Value::Int(note.id.parse::<i64>().unwrap_or(0))),
                            (
                                "content",
                                Value::string(trim_ann(&note.body, max_ann_chars)),
                            ),
                            (
                                "tags",
                                Value::Array(
                                    note.tags.iter().cloned().map(Value::String).collect(),
                                ),
                            ),
                        ])
                    })
                    .collect();
                Value::object(vec![
                    ("path", Value::string(&doc.path)),
                    ("chunk_count", Value::Int(chunks.len() as i64)),
                    ("total_tokens", Value::Int(tokens)),
                    ("indexed_at", Value::Float(doc.indexed_at)),
                    ("annotations", Value::Array(notes)),
                ])
            })
            .collect();
        docs.sort_by(|left, right| {
            crate::store::int_field(right, "total_tokens")
                .cmp(&crate::store::int_field(left, "total_tokens"))
                .then(
                    crate::store::string_field(left, "path")
                        .cmp(&crate::store::string_field(right, "path")),
                )
        });
        let total_before_cap = docs.len();
        // 1.5.2 sums every matching document before the compact cap.
        let total_tokens: i64 = docs
            .iter()
            .map(|doc| crate::store::int_field(doc, "total_tokens"))
            .sum();
        if let Some(max) = max_documents {
            if docs.len() > max {
                docs.truncate(max);
            }
        }
        let shown = docs.len() as i64;
        let total = total_before_cap as i64;
        let chunks = self.store.state.chunks.len() as i64;
        // 1.5.2 counts the symbols table, which holds dynamic symbols too.
        let symbols = (self.store.state.symbols.len() + self.store.state.dynamic.len()) as i64;
        let mut out = Value::object(vec![
            ("documents", Value::Array(docs)),
            ("total_documents", Value::Int(total)),
            ("total_tokens", Value::Int(total_tokens)),
            (
                "index_health",
                self.index_health(chunks, symbols, symbols > 0),
            ),
            ("compact", Value::Bool(true)),
            ("project_root", self.project_root_value()),
        ]);
        if max_documents.is_some() {
            if let Value::Object(pairs) = &mut out {
                pairs.push(("documents_omitted".to_string(), Value::Int(total - shown)));
            }
        }
        out
    }

    pub fn project_brief(&self) -> Value {
        let mut files: Vec<(i64, String, i64, f64)> = Vec::new();
        for doc in &self.store.state.documents {
            let chunks: Vec<_> = self
                .store
                .state
                .chunks
                .iter()
                .filter(|chunk| chunk.path == doc.path)
                .collect();
            let tokens = chunks.iter().map(|chunk| chunk.tokens as i64).sum();
            files.push((
                tokens,
                doc.path.clone(),
                chunks.len() as i64,
                doc.indexed_at,
            ));
        }
        files.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
        let largest: Vec<Value> = files
            .into_iter()
            .take(40)
            .map(|(tokens, path, count, indexed_at)| {
                Value::object(vec![
                    ("path", Value::string(path)),
                    ("chunk_count", Value::Int(count)),
                    ("total_tokens", Value::Int(tokens)),
                    ("indexed_at", Value::Float(indexed_at)),
                ])
            })
            .collect();
        let mut extensions: Vec<(String, i64)> = Vec::new();
        for doc in &self.store.state.documents {
            let ext = Path::new(&doc.path)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| format!(".{ext}"))
                .unwrap_or_default();
            if let Some(slot) = extensions.iter_mut().find(|(name, _)| name == &ext) {
                slot.1 += 1;
            } else {
                extensions.push((ext, 1));
            }
        }
        extensions.sort_by(|left, right| left.0.cmp(&right.0));
        let tokens: i64 = self
            .store
            .state
            .chunks
            .iter()
            .map(|chunk| chunk.tokens as i64)
            .sum();
        let chunks = self.store.state.chunks.len() as i64;
        let symbols = (self.store.state.symbols.len() + self.store.state.dynamic.len()) as i64;
        Value::object(vec![
            (
                "purpose",
                Value::string("One-screen orientation for LLM agents; use before deep search."),
            ),
            (
                "totals",
                Value::object(vec![
                    (
                        "documents",
                        Value::Int(self.store.state.documents.len() as i64),
                    ),
                    ("chunks", Value::Int(chunks)),
                    ("total_tokens", Value::Int(tokens)),
                ]),
            ),
            (
                "extensions",
                Value::Object(
                    extensions
                        .into_iter()
                        .map(|(ext, count)| (ext, Value::Int(count)))
                        .collect(),
                ),
            ),
            ("largest_files_by_tokens", Value::Array(largest)),
            (
                "index_health",
                self.index_health(chunks, symbols, symbols > 0),
            ),
            ("project_root", self.project_root_value()),
        ])
    }

    pub fn enrichment_plan(&self) -> Value {
        self.enrichment_plan_with(15, 20)
    }

    pub fn enrichment_plan_with(&self, top_n: usize, min_tokens: i64) -> Value {
        let mut missing: Vec<Value> = Vec::new();
        let mut tier2_tokens = 0i64;
        let mut total_tokens = 0i64;
        for chunk in &self.store.state.chunks {
            let tokens = chunk.tokens as i64;
            total_tokens += tokens;
            if chunk.has_tier2() {
                tier2_tokens += tokens;
                continue;
            }
            if tokens < min_tokens {
                continue;
            }
            let preview = crate::mcp::redact::redact_preview(&chunk.content, 120, "");
            missing.push(Value::object(vec![
                ("chunk_id", Value::string(&chunk.id)),
                ("document_path", Value::string(&chunk.path)),
                ("token_count", Value::Int(tokens)),
                ("preview", Value::string(preview)),
            ]));
        }
        missing.sort_by(|left, right| {
            crate::store::int_field(right, "token_count")
                .cmp(&crate::store::int_field(left, "token_count"))
                .then(
                    crate::store::string_field(left, "document_path")
                        .cmp(&crate::store::string_field(right, "document_path")),
                )
        });
        let uncovered: i64 = missing
            .iter()
            .map(|row| crate::store::int_field(row, "token_count"))
            .sum();
        let total_missing = missing.len() as i64;
        let selected: Vec<Value> = missing.into_iter().take(top_n).collect();
        let pct = if total_tokens == 0 {
            0.0
        } else {
            (tier2_tokens as f64 / total_tokens as f64) * 100.0
        };
        let pct = (pct * 100.0).round() / 100.0;
        Value::object(vec![
            ("top_n", Value::Int(top_n as i64)),
            ("candidates", Value::Array(selected)),
            ("candidates_total", Value::Int(total_missing)),
            ("uncovered_tokens", Value::Int(uncovered)),
            ("tier2_token_coverage_percent", Value::Float(pct)),
            ("total_tokens", Value::Int(total_tokens)),
            (
                "how_to_enrich",
                Value::string(
                    "Call bulk_store_summaries with {chunk_id: short purpose/exports summary} for the candidates below. Prefer hot paths agents already read.",
                ),
            ),
        ])
    }

    fn remember_change(&mut self, result: &crate::json::Value) {
        let row = crate::store::ChangeRow {
            at: now_us(),
            session: "default".to_string(),
            summary: crate::json::to_string(result),
            reason: String::new(),
        };
        self.store.state.change_log.push(row.clone());
        if self.store.is_ephemeral() {
            return;
        }
        let path = self.storage.join("store").join("changes.jsonl");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            use std::io::Write;
            let _ = writeln!(file, "{}", crate::store::ChangeRow::to_line(&row));
        }
    }

    pub fn note_operation(&mut self) {
        self.operations += 1;
    }

    pub fn note_failure(&mut self) {
        self.failures += 1;
    }

    /// The 1.5.2 `doctor_snapshot` object. There is no SQLite file, so the
    /// pragma fields are null. Byte sizes and the operation counters are
    /// measured. `recommended_action` uses the 1.5.2 busy-ratio bands.
    pub fn doctor_snapshot(&self) -> Value {
        let documents = self.store.state.documents.len() as i64;
        let chunks = self.store.state.chunks.len() as i64;
        let symbols = (self.store.state.symbols.len() + self.store.state.dynamic.len()) as i64;
        let tokens: i64 = self
            .store
            .state
            .chunks
            .iter()
            .map(|chunk| chunk.tokens as i64)
            .sum();
        let tier2_chunks = self
            .store
            .state
            .chunks
            .iter()
            .filter(|chunk| chunk.has_tier2())
            .count() as i64;
        let chunk_pct = if chunks == 0 {
            0.0
        } else {
            (tier2_chunks as f64 / chunks as f64) * 100.0
        };
        let chunk_pct = (chunk_pct * 100.0).round() / 100.0;
        // 2.6: advice names only the tools this session has, as the agent
        // sees them (MEM_HARNESS_TOOL_PREFIX).
        let hints = crate::mcp::hints::Hints::current(&self.project_dir());
        let tier2 = hints.offers("bulk_store_summaries") && hints.offers("enrichment_plan");
        let advice = if !tier2 || chunks == 0 {
            Value::Null
        } else if chunk_pct < 5.0 {
            Value::string(format!(
                "Tier-2 coverage is {chunk_pct:.1}%: semantic search falls back to keyword (BM25) ranking. {} lists the chunks worth a summary; store summaries with {}.",
                hints.name("enrichment_plan"),
                hints.name("bulk_store_summaries")
            ))
        } else if chunk_pct < 80.0 {
            Value::string(format!(
                "Tier-2 coverage is {chunk_pct:.1}%, below the 80% target for sharp semantic search. Summarize the rest with {}.",
                hints.name("bulk_store_summaries")
            ))
        } else {
            Value::Null
        };
        let ready = symbols > 0;
        let health = self.index_health(chunks, symbols, ready);
        let avg = if documents == 0 {
            0.0
        } else {
            (tokens as f64 / documents as f64 * 10.0).round() / 10.0
        };
        let ritual = ritual_line(&hints);
        let mut steps = Vec::new();
        if documents == 0 {
            let paths = progress::source_folders(&self.project_dir());
            let detail = if self.opted_in || !self.store.is_ephemeral() {
                format!(
                    "Nothing is indexed yet. Run {} (or make a lookup to build it automatically).",
                    hints.index_call(&paths)
                )
            } else {
                format!(
                    "Nothing is indexed yet. Run {} (or add .stele-context.toml so the first lookup builds it).",
                    hints.index_call(&paths)
                )
            };
            steps.push(Value::object(vec![
                ("action", Value::string(hints.name("index"))),
                ("detail", Value::string(detail)),
            ]));
        }
        if hints.offers("query") {
            steps.push(Value::object(vec![
                ("action", Value::string(hints.name("query"))),
                (
                    "detail",
                    Value::string(format!(
                        "Start broad questions with {} (pass session_id for auto working_tree).",
                        hints.name("query")
                    )),
                ),
            ]));
        }
        if tier2
            && documents > 0
            && (chunk_pct < 5.0
                || crate::store::int_field(&self.enrichment_plan(), "candidates_total") > 0)
        {
            steps.push(Value::object(vec![
                ("action", Value::string("enrich_tier2")),
                (
                    "detail",
                    Value::string(format!(
                        "Tier-2 coverage is {chunk_pct:.1}% (target 20% or more on hot paths). Use {}, then {} on its top candidates.",
                        hints.name("enrichment_plan"),
                        hints.name("bulk_store_summaries")
                    )),
                ),
            ]));
        }
        steps.push(Value::object(vec![
            ("action", Value::string("ritual")),
            ("detail", Value::string(&ritual)),
        ]));
        let preview = self.map_with(None, Some(8), Some(120));
        let ready_state = if self.store.is_ephemeral() && !self.overlay {
            crate::readiness::of_storage_with(
                &self.storage,
                &self.project_dir(),
                &hints,
                self.opted_in,
            )
        } else {
            crate::readiness::of_engine(self, &hints)
        };
        let mut out = Value::object(vec![
            ("stele_version", Value::string(crate::VERSION)),
            ("health", Value::string(ready_state.health().as_str())),
            (
                "project_root",
                self.project_root_value(),
            ),
            (
                "storage_dir",
                Value::string(self.storage.display().to_string()),
            ),
            ("document_count", Value::Int(documents)),
            ("chunk_count", Value::Int(chunks)),
            ("index_health", health),
            (
                "db_health",
                Value::object(vec![
                    (
                        "table_rows",
                        Value::object(vec![
                            (
                                "change_history",
                                Value::Int(self.store.state.change_log.len() as i64),
                            ),
                            (
                                "chunk_history",
                                Value::Int(self.store.state.chunk_history.len() as i64),
                            ),
                            ("operation_log", Value::Int(self.operations as i64)),
                            (
                                "sessions",
                                Value::Int(self.store.state.sessions.len() as i64),
                            ),
                        ]),
                    ),
                    ("growth_alerts", Value::Array(Vec::new())),
                    ("journal_mode", Value::Null),
                    ("synchronous", Value::Null),
                    ("page_count", Value::Null),
                    ("page_size", Value::Null),
                    ("database_size_bytes", Value::Int(store_bytes(&self.storage))),
                    ("wal_size_bytes", Value::Int(0)),
                    ("wal_autocheckpoint", Value::Null),
                    ("busy_timeout_ms", Value::Null),
                    (
                        "recent_operations_1h",
                        Value::Int(self.operations as i64),
                    ),
                    ("recent_failures_1h", Value::Int(self.failures as i64)),
                    (
                        "busy_ratio",
                        Value::Float(busy_ratio(self.failures, self.operations)),
                    ),
                    (
                        "recommended_action",
                        Value::string(busy_action(self.failures, self.operations)),
                    ),
                ]),
            ),
            (
                "search_quality",
                Value::object(vec![
                    ("total_chunks", Value::Int(chunks)),
                    ("tier2_chunks", Value::Int(tier2_chunks)),
                    ("tier2_coverage_percent", Value::Float(chunk_pct)),
                    ("hnsw_span", Value::Float(self.hnsw_span())),
                    ("advice", advice),
                ]),
            ),
            ("environment", self.environment_check()),
            ("map_preview", preview),
            ("recommended_ritual", Value::string(&ritual)),
            ("next_steps", Value::Array(steps)),
            (
                "token_savings",
                Value::object(vec![
                    ("indexed_tokens", Value::Int(tokens)),
                    ("document_count", Value::Int(documents)),
                    ("chunk_count", Value::Int(chunks)),
                    ("avg_tokens_per_document", Value::Float(avg)),
                    ("avoided_reread_tokens_if_cache_hit", Value::Int(tokens)),
                    (
                        "note",
                        Value::string(format!(
                            "If the agent reuses the index instead of re-reading every file, up to ~{tokens} tokens of full-file re-read can be avoided (use {} for deltas).",
                            hints.name("get_context")
                        )),
                    ),
                ]),
            ),
        ]);
        if let Value::Object(pairs) = &mut out {
            if tier2 {
                pairs.push((
                    "enrichment_preview".to_string(),
                    enrichment_preview(&self.enrichment_plan()),
                ));
            }
            // A standalone setup's advice; behind the harness it is noise.
            if !hints.harnessed() {
                pairs.push(("recommended_mcp_mode".to_string(), Value::string("lite")));
                pairs.push((
                    "mcp_config".to_string(),
                    Value::string(
                        "{\n  \"mcpServers\": {\n    \"stele-context\": {\n      \"command\": \"stele-context\",\n      \"args\": [\"serve-mcp\"],\n      \"env\": {\n        \"STELE_MCP_MODE\": \"lite\"\n      }\n    }\n  }\n}",
                    ),
                ));
            }
        }
        out
    }

    /// A file's outline (2.6, `map path=<file>`): every definition in it
    /// with its line range, so an agent reads only the lines it needs. A
    /// range runs to the line before the next definition at the same or a
    /// shallower indent, less the blank, comment and attribute lines that
    /// lead into that next definition.
    pub fn outline(&self, path: &str) -> Result<Value, String> {
        const ROWS: usize = 400;
        let want = path.replace('\\', "/");
        let want = want.trim_start_matches("./");
        let Some(doc) = self
            .store
            .state
            .documents
            .iter()
            .find(|doc| doc.path.replace('\\', "/") == want)
        else {
            return Err(format!(
                "{path} is not an indexed file. map without path lists the indexed files; index paths=[\"{want}\"] adds it."
            ));
        };
        let abs = self.cwd.join(&doc.path);
        let stale = fs::metadata(&abs)
            .map(|meta| meta.len() != doc.size || mtime_ns(&meta) != doc.mtime_ns)
            .unwrap_or(true);
        let bytes = fs::read(&abs).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<&str> = text.split('\n').collect();
        if lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        let total = lines.len() as u32;
        let mut defs: Vec<&Symbol> = self
            .store
            .state
            .symbols
            .iter()
            .filter(|sym| {
                sym.path == doc.path
                    && sym.role == "definition"
                    && sym.kind != "field"
                    && sym.kind != "variable"
                    && sym.line > 0
            })
            .collect();
        defs.sort_by(|left, right| left.line.cmp(&right.line).then(left.name.cmp(&right.name)));
        defs.dedup_by(|right, left| right.line == left.line && right.name == left.name);
        let indent = |line: u32| -> usize {
            let text = lines.get(line as usize - 1).copied().unwrap_or("");
            text.chars()
                .take_while(|ch| ch.is_whitespace())
                .map(|ch| if ch == '\t' { 4 } else { 1 })
                .sum()
        };
        let text_of = |line: u32| lines.get(line as usize - 1).copied().unwrap_or("").trim();
        // A definition ends at the first later line, at its own indent or
        // less, that is not part of its head: a closing bracket there is its
        // last line (unless the head goes on: `) -> T {`, `):`), anything
        // else starts the next item, so the definition ends at the last
        // non-blank line before it.
        let end_of = |start: u32| -> u32 {
            let depth = indent(start);
            let mut last = start;
            for line in start + 1..=total {
                let text = text_of(line);
                if text.is_empty() {
                    continue;
                }
                if indent(line) > depth {
                    last = line;
                    continue;
                }
                let closer = text.starts_with(['}', ')', ']']) || text == "end";
                let goes_on = text.ends_with(['{', '(', '[', ':', ',']) || text.ends_with("=>");
                if closer && goes_on {
                    last = line;
                    continue;
                }
                if text.starts_with("where") || text == "{" {
                    last = line;
                    continue;
                }
                return if closer { line } else { last };
            }
            last
        };
        let mut rows = Vec::new();
        for def in &defs {
            let end = end_of(def.line);
            let mut row = vec![
                ("name", Value::string(&def.name)),
                ("kind", Value::string(&def.kind)),
                ("start", Value::Int(def.line as i64)),
                ("end", Value::Int(end as i64)),
            ];
            if let Some(container) = def.container.as_ref().filter(|text| !text.is_empty()) {
                row.push(("in", Value::string(container)));
            }
            rows.push(Value::object(row));
        }
        let count = rows.len();
        rows.truncate(ROWS);
        let mut out = vec![
            ("path", Value::string(&doc.path)),
            ("lines", Value::Int(total as i64)),
            ("count", Value::Int(count as i64)),
            ("symbols", Value::Array(rows)),
        ];
        if count > ROWS {
            out.push(("omitted", Value::Int((count - ROWS) as i64)));
        }
        if stale {
            out.push((
                "stale",
                Value::string(
                    "the file changed since it was indexed; index it again for exact lines",
                ),
            ));
        }
        Ok(Value::object(out))
    }

    /// Error message if `snapshot.json` existed on disk but failed to parse.
    pub fn corrupt_error(&self) -> Option<&str> {
        self.store.corrupt_error()
    }

    /// The document, chunk and symbol counts with the newest index time,
    /// the commit and the folders, as `ready` reads them from summary.json.
    pub fn summary(&self) -> Value {
        self.store.state.summary()
    }

    /// The short doctor (2.6, the MCP default): state, one line of facts,
    /// the call that fixes it, and the three lookups to start with.
    pub(crate) fn doctor_brief(&self) -> Value {
        let hints = crate::mcp::hints::Hints::current(&self.project_dir());
        let ready = if self.store.is_ephemeral() && !self.overlay {
            crate::readiness::of_storage_with(
                &self.storage,
                &self.project_dir(),
                &hints,
                self.opted_in,
            )
        } else {
            crate::readiness::of_engine(self, &hints)
        };
        let mut pairs = vec![
            ("version".to_string(), Value::string(crate::VERSION)),
            ("state".to_string(), Value::string(&ready.state)),
            ("health".to_string(), Value::string(ready.health().as_str())),
            ("summary".to_string(), Value::string(&ready.summary)),
            (
                "fix".to_string(),
                ready.fix.clone().map(Value::String).unwrap_or(Value::Null),
            ),
            (
                "seconds_since_last_index".to_string(),
                self.seconds_since_last_index()
                    .map(|secs| Value::Int(secs as i64))
                    .unwrap_or(Value::Null),
            ),
        ];
        let mut ask = Vec::new();
        for (tool, question) in [
            ("find_definition", "Where is X defined?"),
            ("find_references", "Who uses X? Is X dead?"),
            ("impact_radius", "What breaks if X changes?"),
            ("map", "What is in this file? (path=<file>)"),
        ] {
            if hints.offers(tool) {
                ask.push(Value::string(format!("{question} {}", hints.name(tool))));
            }
        }
        pairs.push(("ask".to_string(), Value::Array(ask)));
        pairs.push((
            "more".to_string(),
            Value::string(format!(
                "{} full=true: storage, Tier-2 coverage, map preview",
                hints.name("doctor")
            )),
        ));
        Value::Object(pairs)
    }

    pub fn history(&self) -> Result<Value, String> {
        self.history_with(usize::MAX, None)
    }

    /// 1.5.2 `get_history(limit, document_path)`: newest first, at most
    /// `limit` rows. With a path, only runs that name it, each summary cut
    /// down to that file's entries plus `totals`.
    pub fn history_with(&self, limit: usize, document_path: Option<&str>) -> Result<Value, String> {
        let Value::Array(rows) = self.history_rows()? else {
            return Ok(Value::Array(Vec::new()));
        };
        let wanted = document_path.map(|path| self.doc_path(path));
        let mut out = Vec::new();
        for row in rows {
            if out.len() >= limit {
                break;
            }
            match &wanted {
                None => out.push(row),
                Some(path) => {
                    if let Some(row) = history_for(row, path) {
                        out.push(row);
                    }
                }
            }
        }
        Ok(Value::Array(out))
    }

    fn history_rows(&self) -> Result<Value, String> {
        let logged = if self.store.state.change_log.is_empty() {
            crate::store::ChangeRow::load_file(&self.storage)
        } else {
            self.store.state.change_log.clone()
        };
        let mut rows: Vec<Value> = logged
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let summary =
                    crate::json::parse(&row.summary).unwrap_or(Value::string(&row.summary));
                Value::object(vec![
                    ("id", Value::Int(index as i64 + 1)),
                    (
                        "reason",
                        if row.reason.is_empty() {
                            Value::Null
                        } else {
                            Value::string(&row.reason)
                        },
                    ),
                    ("session_id", Value::string(&row.session)),
                    ("summary", summary),
                    ("timestamp", Value::Float(session_time(row.at))),
                ])
            })
            .collect();
        rows.reverse();
        Ok(Value::Array(rows))
    }

    pub fn clear(&mut self) -> Result<Value, String> {
        self.store.clear_corrupt();
        self.store.state = crate::store::State::default();
        self.bm25 = Bm25::new();
        self.bm25_ready = true;
        self.query_cache.borrow_mut().clear();
        self.store.save("clear", &Value::object(vec![]))?;
        Ok(Value::object(vec![("cleared", Value::Bool(true))]))
    }

    /// `Ok(Some)` when every indexed file still matches mtime and size.
    /// The caller has not loaded chunk bodies, so a miss must reload first.
    fn index_if_unchanged(&self, paths: &[String]) -> Result<Option<Value>, String> {
        let files = collect(
            &self.cwd,
            paths,
            self.respect_gitignore,
            &self.skip_dirs,
            self.rooted,
        )?;
        let known: std::collections::HashMap<&str, (u64, i64, i64)> = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| {
                (
                    doc.path.as_str(),
                    (doc.size, doc.mtime_ns, doc.chunk_count as i64),
                )
            })
            .collect();
        let mut skipped_rows = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (rel, abs) in &files {
            seen.insert(rel.as_str());
            let Some((size, mtime, count)) = known.get(rel.as_str()).copied() else {
                return Ok(None);
            };
            let meta = fs::metadata(abs).map_err(|err| format!("{rel}: {err}"))?;
            if size != meta.len() || mtime != mtime_ns(&meta) {
                return Ok(None);
            }
            skipped_rows.push(Value::object(vec![
                ("path", Value::string(rel)),
                ("reason", Value::string("Unchanged")),
                ("chunk_count", Value::Int(count)),
            ]));
        }
        // A file gone from a folder being indexed must be dropped: that is
        // not "unchanged" (2.7).
        let whole = whole_project(paths);
        let prefixes = self.folder_prefixes(paths);
        if self.store.state.documents.iter().any(|doc| {
            !seen.contains(doc.path.as_str()) && (whole || under_any(&prefixes, &doc.path))
        }) {
            return Ok(None);
        }
        Ok(Some(Value::object(vec![
            ("indexed", Value::Array(Vec::new())),
            ("skipped", Value::Array(skipped_rows)),
            ("errors", Value::Array(Vec::new())),
            ("conflicts", Value::Array(Vec::new())),
            ("total_chunks", Value::Int(0)),
            ("total_tokens", Value::Int(0)),
        ])))
    }

    fn reindex_file(
        &mut self,
        rel: &str,
        abs: &Path,
        meta: &fs::Metadata,
    ) -> Result<(i64, i64, String), String> {
        let bytes = fs::read(abs).map_err(|err| format!("{rel}: {err}"))?;
        let media = crate::media::is_media(crate::chunk::extension_of(rel));
        let text = if media {
            String::new()
        } else {
            chunk::read_python_text(&bytes)
        };
        let sha = if media {
            hex(&sha256(&bytes))
        } else {
            hex(&sha256(text.as_bytes()))
        };
        let version = self
            .store
            .state
            .documents
            .iter()
            .find(|doc| doc.path == rel)
            .map(|doc| doc.doc_version)
            .unwrap_or(0)
            + 1;
        self.drop_path(rel);
        let produced = chunk::chunk_bytes(
            rel,
            &bytes,
            self.chunk_size,
            self.max_chunk_size,
            self.merge_threshold,
        );
        // Symbol lines count from the top of the file (2.3).
        let file_lines: Vec<&str> = if media {
            Vec::new()
        } else {
            text.split('\n').collect()
        };
        let rust_analysis = (!media && extension_of(rel).eq_ignore_ascii_case("rs"))
            .then(|| crate::symbols::rust_precision::analyze_file(&text));
        let mut cursor = 0usize;
        for piece in &produced {
            let map = if media {
                Vec::new()
            } else {
                chunk::lines::line_map(&file_lines, &piece.content, &mut cursor)
            };
            self.commit_piece_with_meta(rel, piece, map, rust_analysis.as_ref());
        }
        self.store.state.documents.push(Document {
            path: rel.to_string(),
            mtime_ns: mtime_ns(meta),
            size: meta.len(),
            sha256: sha,
            doc_version: version,
            chunk_count: produced.len() as u32,
            indexed_at: now_f64(),
        });
        let mine: Vec<_> = self
            .store
            .state
            .chunks
            .iter()
            .filter(|chunk| chunk.path == rel)
            .collect();
        let tokens = mine.iter().map(|chunk| chunk.tokens as i64).sum();
        let modality = mine
            .first()
            .map(|chunk| chunk.modality.clone())
            .unwrap_or_else(|| "code".to_string());
        Ok((mine.len() as i64, tokens, modality))
    }

    fn drop_unseen(&mut self, paths: &[String], seen: &[String]) {
        let whole = whole_project(paths);
        // Stored paths use the platform's separator (`\` on Windows), so
        // both sides are compared with `/` (2.7: on Windows nothing under a
        // folder argument was ever dropped).
        let prefixes = self.folder_prefixes(paths);
        let seen: HashSet<&str> = seen.iter().map(String::as_str).collect();
        let drop_doc = |path: &str| {
            if seen.contains(path) {
                return false;
            }
            whole || under_any(&prefixes, path)
        };
        self.store
            .state
            .documents
            .retain(|doc| !drop_doc(&doc.path));
        self.store
            .state
            .chunks
            .retain(|chunk| !drop_doc(&chunk.path));
        self.store.state.symbols.retain(|sym| !drop_doc(&sym.path));
    }

    /// 1.5.2 `_normalize_path`: a project-relative path under a root, the
    /// absolute path without one.
    pub(crate) fn doc_path(&self, input: &str) -> String {
        if self.rooted {
            let path = Path::new(input);
            if path.is_absolute() {
                rel_of(&self.cwd, path)
            } else {
                normalize(input)
            }
        } else {
            absolute_text(&self.cwd, input)
        }
    }

    pub(crate) fn project_root_value(&self) -> Value {
        if self.rooted {
            Value::string(
                self.root_text
                    .get_or_init(|| crate::root::resolved(&self.cwd).display().to_string()),
            )
        } else {
            Value::Null
        }
    }

    pub(crate) fn under_prefix(&self, prefix: Option<&str>, path: &str) -> bool {
        path_under_root(&self.cwd, self.rooted, prefix, path)
    }

    /// Chunk paths with no document row: `llm_embed` memory chunks.
    fn memory_paths(&self) -> Vec<String> {
        let state = &self.store.state;
        if state.chunks.is_empty() {
            return Vec::new();
        }
        let known: std::collections::HashSet<&str> = state
            .documents
            .iter()
            .map(|doc| doc.path.as_str())
            .collect();
        let mut paths: Vec<String> = state
            .chunks
            .iter()
            .filter(|chunk| !known.contains(chunk.path.as_str()))
            .map(|chunk| chunk.path.clone())
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }

    fn drop_path(&mut self, rel: &str) {
        self.store.state.documents.retain(|doc| doc.path != rel);
        self.store.state.chunks.retain(|chunk| chunk.path != rel);
        self.store.state.symbols.retain(|sym| sym.path != rel);
        self.hnsw_ready.set(false);
        self.graph_cache.set(None);
        self.query_cache.borrow_mut().clear();
    }

    fn rebuild_bm25(&mut self) {
        let fingerprint = bm25_fingerprint(&self.store.state.chunks);
        let path = self.storage.join("store").join("bm25.bin");
        let Engine {
            store,
            bm25,
            bm25_ready,
            bm25_excluded,
            ..
        } = self;
        store.state.edges = crate::symbols::build_edges(&store.state.symbols);
        *bm25 = Bm25::new();
        if !bm25_excluded.is_empty() {
            let live: HashSet<&str> = store
                .state
                .chunks
                .iter()
                .map(|chunk| chunk.id.as_str())
                .collect();
            bm25_excluded.retain(|id| live.contains(id.as_str()));
        }
        for chunk in &store.state.chunks {
            if bm25_excluded.contains(&chunk.id) {
                continue;
            }
            // Image, audio, and video bytes are not keyword text. PDF text is.
            if matches!(chunk.modality.as_str(), "image" | "audio" | "video") {
                continue;
            }
            // 1.5.2 skips a chunk whose content is empty. Whitespace still counts.
            if chunk.content.is_empty() {
                continue;
            }
            bm25.add(&chunk.id, &chunk.content);
        }
        *bm25_ready = true;
        if !store.is_ephemeral() {
            let _ = crate::search::save_bm25(bm25, &path, fingerprint);
        }
    }

    fn ensure_bm25(&mut self) {
        if self.bm25_ready {
            return;
        }
        let fingerprint = bm25_fingerprint(&self.store.state.chunks);
        let path = self.storage.join("store").join("bm25.bin");
        if let Some(index) = crate::search::load_bm25(&path, fingerprint) {
            // A saved index can leave out memory chunks (see bm25_excluded).
            self.bm25_excluded = self
                .store
                .state
                .chunks
                .iter()
                .filter(|chunk| chunk.path.starts_with("memory:") && !index.contains(&chunk.id))
                .map(|chunk| chunk.id.clone())
                .collect();
            self.bm25 = index;
            self.bm25_ready = true;
            return;
        }
        self.bm25_excluded.clear();
        self.rebuild_bm25();
    }
}

/// 1.5.2 `_summary_mentions_document` and `_compact_summary_for_document`.
fn history_for(row: Value, path: &str) -> Option<Value> {
    let Value::Object(mut pairs) = row else {
        return None;
    };
    let slot = pairs.iter().position(|(key, _)| key == "summary")?;
    let Value::Object(summary) = &pairs[slot].1 else {
        return None;
    };
    let names = |entry: &Value| match entry {
        Value::String(text) => text == path,
        Value::Object(_) => crate::store::string_field(entry, "path") == path,
        _ => false,
    };
    let mut kept = Vec::new();
    let mut totals = Vec::new();
    let mut mentioned = false;
    for key in ["unchanged", "removed", "modified", "new"] {
        let Some((_, Value::Array(entries))) = summary.iter().find(|(name, _)| name == key) else {
            continue;
        };
        totals.push((key.to_string(), Value::Int(entries.len() as i64)));
        let matched: Vec<Value> = entries
            .iter()
            .filter(|entry| names(entry))
            .cloned()
            .collect();
        if !matched.is_empty() {
            mentioned = true;
            kept.push((key.to_string(), Value::Array(matched)));
        }
    }
    if !mentioned {
        return None;
    }
    for (key, value) in summary {
        if !["unchanged", "removed", "modified", "new", "totals"].contains(&key.as_str()) {
            kept.push((key.clone(), value.clone()));
        }
    }
    kept.push(("totals".to_string(), Value::Object(totals)));
    pairs[slot].1 = Value::Object(kept);
    Some(Value::Object(pairs))
}

fn busy_ratio(failures: u64, operations: u64) -> f64 {
    if operations == 0 {
        return 0.0;
    }
    let ratio = failures as f64 / operations as f64;
    (ratio * 10_000.0).round() / 10_000.0
}

fn busy_action(failures: u64, operations: u64) -> &'static str {
    let ratio = if operations == 0 {
        0.0
    } else {
        failures as f64 / operations as f64
    };
    if ratio < 0.01 {
        "idle"
    } else if ratio < 0.1 {
        "vacuum"
    } else {
        "rebuild_symbols"
    }
}

/// 1.5.2 `_normalize_path(prefix)` then `_doc_matches_path_prefix`. Rooted,
/// `""` and `./` resolve to `.`, which matches no stored relative path.
/// Without a root the prefix becomes absolute, like the stored paths.
pub(crate) fn path_under_root(cwd: &Path, rooted: bool, prefix: Option<&str>, path: &str) -> bool {
    let Some(prefix) = prefix else {
        return true;
    };
    let prefix = if rooted {
        normalize_prefix(cwd, prefix)
    } else {
        absolute_text(cwd, prefix)
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string()
    };
    if prefix == "." {
        return false;
    }
    let path = path.replace('\\', "/");
    path == prefix || path.starts_with(&format!("{prefix}/"))
}

fn normalize_prefix(cwd: &Path, prefix: &str) -> String {
    let joined = if Path::new(prefix).is_absolute() {
        PathBuf::from(prefix)
    } else {
        cwd.join(prefix)
    };
    let mut cleaned = PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    match cleaned.strip_prefix(cwd) {
        Ok(rel) => {
            let text = rel.to_string_lossy().replace('\\', "/");
            if text.is_empty() {
                ".".into()
            } else {
                text
            }
        }
        Err(_) => {
            let res_cwd = crate::root::resolved(cwd);
            let res_cleaned = crate::root::resolved(&cleaned);
            match res_cleaned.strip_prefix(&res_cwd) {
                Ok(rel) => {
                    let text = rel.to_string_lossy().replace('\\', "/");
                    if text.is_empty() {
                        ".".into()
                    } else {
                        text
                    }
                }
                Err(_) => prefix.replace('\\', "/"),
            }
        }
    }
}

fn trim_ann(text: &str, max_chars: Option<usize>) -> String {
    match max_chars {
        Some(max) => crate::mcp::redact::redact_preview(text, max, "…"),
        None => crate::mcp::redact::redact_secrets(text),
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn journal_lines(path: &Path) -> usize {
    let Ok(text) = fs::read_to_string(path) else {
        return 0;
    };
    text.lines().filter(|line| !line.is_empty()).count()
}

fn bm25_fingerprint(chunks: &[Chunk]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for chunk in chunks {
        for byte in chunk.id.bytes().chain(chunk.sha256.bytes()) {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
    }
    hash ^ chunks.len() as u64
}

fn truncate_detect(value: &mut Value, limit: usize) {
    let Value::Object(pairs) = value else {
        return;
    };
    let keys = ["unchanged", "modified", "new", "removed", "conflicts"];
    let mut totals = Vec::new();
    let mut truncated = false;
    for key in keys {
        let len = pairs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, item)| match item {
                Value::Array(rows) => Some(rows.len()),
                _ => None,
            })
            .unwrap_or(0);
        totals.push((key, len));
        if len > limit {
            truncated = true;
        }
    }
    if !truncated {
        return;
    }
    for (key, _) in &totals {
        if let Some((_, Value::Array(rows))) = pairs.iter_mut().find(|(name, _)| name == *key) {
            rows.truncate(limit);
        }
    }
    let mut total_pairs = Vec::new();
    for (key, len) in totals {
        total_pairs.push((key.to_string(), Value::Int(len as i64)));
    }
    total_pairs.push(("truncated".to_string(), Value::Bool(true)));
    total_pairs.push(("limit".to_string(), Value::Int(limit as i64)));
    pairs.push(("totals".to_string(), Value::Object(total_pairs)));
}

fn collect(
    cwd: &Path,
    paths: &[String],
    respect_gitignore: bool,
    extra_skip: &[String],
    rooted: bool,
) -> Result<Vec<(String, PathBuf)>, String> {
    let canon_cwd = crate::root::resolved(cwd);
    let inputs: Vec<PathBuf> = if paths.is_empty() {
        vec![cwd.to_path_buf()]
    } else {
        let mut validated = Vec::with_capacity(paths.len());
        for path in paths {
            validated.push(crate::root::validate_path_within_root(cwd, path)?);
        }
        validated
    };
    let mut out = Vec::new();
    for input in inputs {
        if crate::root::is_symlink_or_junction(&input, None)
            && crate::root::canonical_within_root(&canon_cwd, &input).is_none()
        {
            return Err(format!(
                "path '{}' escapes project root '{}' via symlink or junction",
                input.display(),
                cwd.display()
            ));
        }
        if input.is_file() {
            if crate::root::canonical_within_root(&canon_cwd, &input).is_none() {
                return Err(format!(
                    "path '{}' escapes project root '{}'",
                    input.display(),
                    cwd.display()
                ));
            }
            let key = if rooted {
                rel_of(cwd, &input)
            } else {
                absolute_text(cwd, &input.to_string_lossy())
            };
            out.push((key, input));
            continue;
        }
        if input.is_dir() {
            for rel in walk::expand(std::slice::from_ref(&input), respect_gitignore, extra_skip)
                .map_err(|err| err.to_string())?
            {
                let abs = input.join(&rel);
                if crate::root::canonical_within_root(&canon_cwd, &abs).is_none() {
                    continue;
                }
                let key = if rooted {
                    rel_of(cwd, &abs)
                } else {
                    absolute_text(cwd, &abs.to_string_lossy())
                };
                out.push((key, abs));
            }
        }
    }
    // Input order, each directory in 1.5.2 path order; a file named twice
    // is indexed once.
    let mut seen = HashSet::new();
    out.retain(|(rel, _)| seen.insert(rel.clone()));
    Ok(out)
}

/// The `sha256` a document row stores for these file bytes: of the bytes
/// for media, of the decoded text otherwise.
pub(crate) fn content_sha(rel: &str, bytes: &[u8]) -> String {
    if crate::media::is_media(crate::chunk::extension_of(rel)) {
        hex(&sha256(bytes))
    } else {
        hex(&sha256(chunk::read_python_text(bytes).as_bytes()))
    }
}

pub(crate) fn rel_of(cwd: &Path, path: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(cwd) {
        return crate::walk::native_sep(&rel.to_string_lossy());
    }
    let res_cwd = crate::root::resolved(cwd);
    let res_path = crate::root::resolved(path);
    if let Ok(rel) = res_path.strip_prefix(&res_cwd) {
        return crate::walk::native_sep(&rel.to_string_lossy());
    }
    crate::walk::native_sep(&path.to_string_lossy())
}

/// `str(Path(text).resolve())` for a path that may not exist: joined to
/// `cwd` and cleaned of `.` and `..`, in the platform's separators.
pub(crate) fn absolute_text(cwd: &Path, text: &str) -> String {
    let joined = if Path::new(text).is_absolute() {
        PathBuf::from(text)
    } else {
        cwd.join(text)
    };
    let mut cleaned = PathBuf::new();
    for part in joined.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    crate::walk::native_sep(&crate::root::resolved(&cleaned).to_string_lossy())
}

fn normalize(path: &str) -> String {
    crate::walk::native_sep(path)
}

/// `paths` names the whole project: none, `.` or `./`.
fn whole_project(paths: &[String]) -> bool {
    paths.is_empty() || paths.iter().any(|path| path == "." || path == "./")
}

/// The stored document path `path` (either separator) is one of the
/// `/`-separated `prefixes` or lies under one.
fn under_any(prefixes: &[String], path: &str) -> bool {
    let path = path.replace('\\', "/");
    prefixes
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")))
}

fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0)
}

fn store_bytes(storage: &std::path::Path) -> i64 {
    let store = storage.join("store");
    [
        "snapshot.json",
        "journal.jsonl",
        "signatures.bin",
        "bm25.bin",
    ]
    .iter()
    .map(|name| {
        std::fs::metadata(store.join(name))
            .map(|meta| meta.len())
            .unwrap_or(0)
    })
    .sum::<u64>() as i64
}

fn kv_cache_bytes(storage: &Path) -> u64 {
    let root = storage.join("kv_cache");
    if crate::root::is_symlink_or_junction(&root, None) {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let ft = entry.file_type().ok();
            if crate::root::is_symlink_or_junction(&path, ft.as_ref()) {
                continue;
            }
            if ft.is_some_and(|t| t.is_dir()) {
                stack.push(path);
            } else if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

pub(crate) fn write_kv_file(
    storage: &Path,
    session: &str,
    chunk_id: &str,
    turn: i64,
    json_bytes: &[u8],
) -> Result<(), String> {
    crate::root::validate_safe_filename_token(session, "session_id")?;
    crate::root::validate_safe_filename_token(chunk_id, "chunk_id")?;
    let base = storage.join("kv_cache");
    if crate::root::is_symlink_or_junction(&base, None) {
        return Err("kv_cache cannot be a symlink or junction".to_string());
    }
    let dir = base.join(session);
    if crate::root::is_symlink_or_junction(&dir, None) {
        return Err("kv_cache session dir cannot be a symlink or junction".to_string());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("create kv_cache dir: {e}"))?;
    let canon_base = crate::root::resolved(&base);
    if crate::root::canonical_within_root(&canon_base, &dir).is_none() {
        return Err("kv_cache session path escapes storage directory".to_string());
    }
    let path = dir.join(format!("{chunk_id}_turn{turn}.kv"));
    if crate::root::is_symlink_or_junction(&path, None) {
        return Err("kv_cache file cannot be a symlink".to_string());
    }
    std::fs::write(path, crate::store::compress(json_bytes))
        .map_err(|e| format!("write kv file: {e}"))
}

fn plan_field<'a>(plan: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(pairs) = plan else {
        return None;
    };
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, item)| item)
}

/// doctor's ritual: the session's own tools in the order an agent uses them.
fn ritual_line(hints: &crate::mcp::hints::Hints) -> String {
    [
        ("doctor", ""),
        ("query", " (session_id)"),
        ("find_definition", ""),
        ("find_references", ""),
        ("agent_grep", ""),
        ("get_context", " (trust/diff)"),
        ("detect_changes", " after edits"),
    ]
    .iter()
    .filter(|(tool, _)| hints.offers(tool))
    .map(|(tool, note)| format!("{}{note}", hints.name(tool)))
    .collect::<Vec<_>>()
    .join(" -> ")
}

fn enrichment_preview(plan: &Value) -> Value {
    let candidates = match plan_field(plan, "candidates") {
        Some(Value::Array(rows)) => rows.iter().take(8).cloned().collect(),
        _ => Vec::new(),
    };
    let pct = match plan_field(plan, "tier2_token_coverage_percent") {
        Some(Value::Float(number)) => *number,
        Some(Value::Int(number)) => *number as f64,
        _ => 0.0,
    };
    Value::object(vec![
        (
            "candidates_total",
            Value::Int(crate::store::int_field(plan, "candidates_total")),
        ),
        (
            "uncovered_tokens",
            Value::Int(crate::store::int_field(plan, "uncovered_tokens")),
        ),
        ("tier2_token_coverage_percent", Value::Float(pct)),
        (
            "how_to_enrich",
            Value::string(crate::store::string_field(plan, "how_to_enrich")),
        ),
        ("top_candidates", Value::Array(candidates)),
    ])
}

fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().cloned().map(Value::String).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_then_search_matches_a_fixture_symbol() {
        let root = crate::test_dir("index");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("sample.py"), "def classify(n):\n    return n\n").unwrap();
        let store = root.join("store-dir");
        let mut engine = Engine::open_at(root.clone(), store).unwrap();
        let first = engine.index(&[".".to_string()], false).unwrap();
        assert!(crate::json::to_string(&first).contains("sample.py"));
        let second = engine.index(&[".".to_string()], false).unwrap();
        let skipped = match &second {
            Value::Object(pairs) => pairs.iter().find(|(key, _)| key == "skipped"),
            _ => None,
        };
        let skipped_n = match skipped.map(|(_, value)| value) {
            Some(Value::Array(rows)) => rows.len(),
            _ => 0,
        };
        assert_eq!(skipped_n, 1);
        let defs = engine.find_definition("classify");
        let rendered = crate::json::to_string(&defs);
        assert!(rendered.contains("classify"), "{rendered}");
        let found = engine.search("classify", "keyword", 5);
        assert!(crate::json::to_string(&found).contains("classify"));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn index_and_remove_deduplicate_symlinked_and_canonical_paths() {
        let base = crate::test_dir("symlink-dedup");
        let _ = fs::remove_dir_all(&base);
        let real = base.join("real");
        fs::create_dir_all(real.join(".git")).unwrap();
        fs::create_dir_all(real.join("src")).unwrap();
        fs::write(real.join("src/lib.rs"), "pub fn greet() -> i32 { 1 }\n").unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let canonical_root = crate::root::resolved(&real);
        let store = base.join("store");
        let mut engine = Engine::open_at(canonical_root.clone(), store).unwrap();

        let via_link = link.join("src/lib.rs").to_string_lossy().into_owned();
        let via_real = canonical_root
            .join("src/lib.rs")
            .to_string_lossy()
            .into_owned();
        engine
            .index(std::slice::from_ref(&via_link), false)
            .unwrap();
        engine
            .index(std::slice::from_ref(&via_real), false)
            .unwrap();
        assert_eq!(engine.store.state.documents.len(), 1);
        assert_eq!(engine.store.state.documents[0].path, "src/lib.rs");

        let removed = engine.remove(&via_real).unwrap();
        assert!(
            crate::json::to_string(&removed).contains("\"removed\":true"),
            "{removed:?}"
        );
        assert!(engine.store.state.documents.is_empty());

        // Also verify unrooted projects deduplicate symlink vs canonical paths.
        let unrooted_real = base.join("unrooted-real");
        fs::create_dir_all(unrooted_real.join("src")).unwrap();
        fs::write(unrooted_real.join("src/a.rs"), "pub fn a() -> i32 { 2 }\n").unwrap();
        let unrooted_link = base.join("unrooted-link");
        std::os::unix::fs::symlink(&unrooted_real, &unrooted_link).unwrap();
        let mut unrooted = Engine::open_at(
            crate::root::resolved(&unrooted_real),
            base.join("unrooted-store"),
        )
        .unwrap();
        let u_link = unrooted_link
            .join("src/a.rs")
            .to_string_lossy()
            .into_owned();
        let u_real = crate::root::resolved(&unrooted_real)
            .join("src/a.rs")
            .to_string_lossy()
            .into_owned();
        unrooted.index(&[u_link], false).unwrap();
        unrooted
            .index(std::slice::from_ref(&u_real), false)
            .unwrap();
        assert_eq!(unrooted.store.state.documents.len(), 1);
        let u_removed = unrooted.remove(&u_real).unwrap();
        assert!(
            crate::json::to_string(&u_removed).contains("\"removed\":true"),
            "{u_removed:?}"
        );
        let _ = fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod media_fixture;

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros() as i64)
        .unwrap_or(0)
}

pub fn session_time(value: i64) -> f64 {
    if value > 1_000_000_000_000 {
        value as f64 / 1_000_000.0
    } else {
        value as f64
    }
}

// The piece signature must be computed from the chunk text, not from a
// moved value. `store_piece` above is replaced by the helper in this impl
// once the borrow is split. See `commit_piece`.
impl Engine {
    fn note_vector_replace(&mut self) {
        // remove + add. The first node in an empty index is not counted.
        if self.store.state.chunks.len() > 1 {
            self.store.state.inserts += 1;
        }
    }

    fn ensure_hnsw(&self) {
        if self.hnsw_ready.get() {
            return;
        }
        let mut graph = crate::search::Hnsw::new();
        let rows = self.store.signature_rows();
        for (index, chunk) in self.store.state.chunks.iter().enumerate() {
            let vector = if chunk.embedding.len() == crate::search::VECTOR_DIM {
                chunk.embedding.clone()
            } else if let Some(summary) = chunk.summary.as_deref() {
                crate::chunk::signature(summary)
                    .iter()
                    .map(|value| *value as f32)
                    .collect()
            } else {
                rows.get(index).cloned().unwrap_or([0.0; 128]).to_vec()
            };
            graph.insert(&chunk.id, vector);
        }
        *self.hnsw.borrow_mut() = graph;
        self.hnsw_ready.set(true);
    }

    /// `(max_level, avg_connections, hnsw_span)` of the graph. 1.5.2 keeps
    /// its graph on disk and reloads it; 2.0 keeps these three numbers in
    /// `store/hnsw_stats.json` under a fingerprint of the chunk ids and
    /// agent vectors, so a new process does not rebuild the graph to report
    /// them. A changed store rebuilds once and rewrites the file.
    fn graph_stats(&self) -> (i64, f64, f64) {
        if let Some(stats) = self.graph_cache.get() {
            return stats;
        }
        // A small graph builds faster than a file round trip, so only a
        // store with enough chunks to matter reads or writes the cache.
        let cached = self.store.state.chunks.len() >= GRAPH_CACHE_MIN;
        let fingerprint = if cached {
            self.graph_fingerprint()
        } else {
            String::new()
        };
        let path = self.storage.join("store").join("hnsw_stats.json");
        if cached && !self.hnsw_ready.get() {
            if let Some(stats) = read_graph_stats(&path, &fingerprint) {
                self.graph_cache.set(Some(stats));
                return stats;
            }
        }
        self.ensure_hnsw();
        let graph = self.hnsw.borrow();
        let stats = (
            graph.max_level(),
            graph.avg_connections(),
            graph.probe_span(),
        );
        drop(graph);
        if cached && !self.store.is_ephemeral() {
            let body = crate::json::to_string(&Value::object(vec![
                ("fingerprint", Value::string(&fingerprint)),
                ("max_level", Value::Int(stats.0)),
                ("avg_connections", Value::Float(stats.1)),
                ("hnsw_span", Value::Float(stats.2)),
            ]));
            let _ = fs::write(&path, body);
        }
        self.graph_cache.set(Some(stats));
        stats
    }

    fn graph_fingerprint(&self) -> String {
        graph_fingerprint_of(
            self.store
                .state
                .chunks
                .iter()
                .map(|chunk| (chunk.id.as_str(), chunk.embedding.as_slice())),
        )
    }

    /// Keep a built graph current after one chunk's vector changes, the
    /// way 1.5.2 calls remove_chunk then add_chunk.
    pub(crate) fn graph_replace(&self, chunk_id: &str) {
        self.graph_cache.set(None);
        if !self.hnsw_ready.get() {
            return;
        }
        let Some(index) = self
            .store
            .state
            .chunks
            .iter()
            .position(|chunk| chunk.id == chunk_id)
        else {
            return;
        };
        let chunk = &self.store.state.chunks[index];
        let vector = if chunk.embedding.len() == crate::search::VECTOR_DIM {
            chunk.embedding.clone()
        } else {
            self.store
                .signature_rows()
                .get(index)
                .copied()
                .unwrap_or([0.0; 128])
                .to_vec()
        };
        {
            let mut graph = self.hnsw.borrow_mut();
            graph.remove(chunk_id);
            graph.insert(chunk_id, vector);
        }
        // Keep the saved numbers current, so the next process (another
        // agent's server) reuses them instead of rebuilding.
        if self.store.state.chunks.len() >= GRAPH_CACHE_MIN {
            let _ = self.graph_stats();
        }
    }

    fn hnsw_span(&self) -> f64 {
        self.graph_stats().2
    }

    fn take_symbol_id(&mut self) -> i64 {
        if self.store.state.next_symbol_id <= 0 {
            let from_dynamic = self
                .store
                .state
                .dynamic
                .iter()
                .map(|sym| sym.id)
                .max()
                .unwrap_or(0);
            self.store.state.next_symbol_id =
                from_dynamic.max(self.store.state.symbols.len() as i64) + 1;
        }
        let id = self.store.state.next_symbol_id;
        self.store.state.next_symbol_id += 1;
        id
    }

    fn indexed_stamp(&self) -> Value {
        let latest = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| doc.indexed_at)
            .fold(0.0, f64::max);
        if latest <= 0.0 {
            Value::Null
        } else {
            Value::Float(latest)
        }
    }

    fn seconds_since_last_index(&self) -> Option<f64> {
        let Value::Float(latest) = self.indexed_stamp() else {
            return None;
        };
        Some((now_f64() - latest).max(0.0))
    }

    pub fn store_dynamic_remove(&mut self, name: &str) {
        self.store.state.dynamic.retain(|sym| sym.name != name);
    }

    pub fn commit_piece(&mut self, rel: &str, piece: &Produced, line_map: Vec<(u32, u32)>) {
        self.commit_piece_with_meta(rel, piece, line_map, None);
    }

    fn commit_piece_with_meta(
        &mut self,
        rel: &str,
        piece: &Produced,
        line_map: Vec<(u32, u32)>,
        rust_analysis: Option<&crate::symbols::rust_precision::RustFileAnalysis>,
    ) {
        // Every symbol already in the store counts file lines here: a
        // non-empty store went through `file_lines_once` when it was loaded
        // in full, and an empty one has none. Say so, or the next open of a
        // store first written here would convert these lines a second time.
        self.store.state.symbol_lines = true;
        // The same holds for the symbol rules (`symbol_rules_once`).
        self.store.state.symbol_rules = symbols::RULES;
        let digest = chunk::content_sha256(&piece.content);
        let id = chunk::chunk_id(rel, piece.start, piece.end, &digest);
        let ext = piece
            .language
            .clone()
            .unwrap_or_else(|| extension_of(rel).to_string());
        for hit in symbols::extract_all(&ext, &piece.content) {
            let _id = self.take_symbol_id();
            let abs_line = chunk::lines::absolute(&line_map, hit.line);
            let (cfg_test, cfg_gates) = if let Some(analysis) = rust_analysis {
                let m = analysis.at(abs_line);
                let mut gates = hit.cfg_gates;
                for g in m.cfg_gates {
                    if !gates.contains(&g) {
                        gates.push(g);
                    }
                }
                (hit.cfg_test || m.cfg_test, gates)
            } else {
                (hit.cfg_test, hit.cfg_gates)
            };
            self.store.state.symbols.push(Symbol {
                name: hit.name,
                kind: hit.kind,
                role: hit.role,
                line: abs_line,
                container: hit.container,
                chunk_id: id.clone(),
                path: rel.to_string(),
                chunk_index: piece.index,
                item_kind: hit.item_kind,
                cfg_test,
                cfg_gates,
            });
        }
        self.hnsw_ready.set(false);
        self.graph_cache.set(None);
        self.query_cache.borrow_mut().clear();
        self.store.state.chunks.push(Chunk {
            id,
            path: rel.to_string(),
            start: piece.start,
            end: piece.end,
            content: piece.content.clone(),
            sha256: digest,
            signature: chunk::signature_f32_hex(&piece.content),
            tokens: chunk::estimate_tokens(&piece.content),
            modality: piece.modality.clone(),
            language: piece.language.clone(),
            summary: None,
            notes: None,
            version: 1,
            staleness: 0.0,
            stale_since: None,
            embedding: Vec::new(),
            line_map,
        });
        // 1.5.2 HNSW increments only after the first node. The first insert
        // returns before the counter moves. Replacing an existing id does not
        // count either; commit_piece always adds a new id.
        if self.store.state.chunks.len() > 1 {
            self.store.state.inserts += 1;
        }
    }
}

fn classify_kv(
    old: &[(usize, usize, String, String)],
    all_sigs: &[[f64; 128]],
    produced: &[crate::chunk::Produced],
    change_threshold: f64,
) -> (i64, i64) {
    let mut restored = 0i64;
    let mut reprocessed = 0i64;
    for piece in produced {
        let limit = match piece.modality.as_str() {
            "code" => 0.80,
            "text" | "pdf" => 0.85,
            _ => change_threshold,
        };
        let digest = chunk::content_sha256(&piece.content);
        if let Some((_, _, hash, content)) = old
            .iter()
            .find(|(start, end, _, _)| *start == piece.start && *end == piece.end)
        {
            if hash == &digest {
                restored += 1;
            } else {
                let sim = cosine(
                    &chunk::signature(content),
                    &chunk::signature(&piece.content),
                );
                if sim >= limit {
                    restored += 1;
                } else {
                    reprocessed += 1;
                }
            }
            continue;
        }
        let new_sig = chunk::signature(&piece.content);
        let best = all_sigs
            .iter()
            .map(|sig| cosine(sig, &new_sig))
            .fold(0.0, f64::max);
        if !all_sigs.is_empty() && best >= limit {
            restored += 1;
        } else {
            reprocessed += 1;
        }
    }
    (restored, reprocessed)
}

fn cosine(left: &[f64; 128], right: &[f64; 128]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

fn extension_of(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, ext)| ext)
        .unwrap_or("")
}

/// Chunk count from which the graph numbers are cached on disk.
pub(crate) const GRAPH_CACHE_MIN: usize = 256;

/// FNV-1a over each chunk id and its agent vector, plus the chunk count.
pub(crate) fn graph_fingerprint_of<'a>(rows: impl Iterator<Item = (&'a str, &'a [f32])>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut count = 0usize;
    let mut eat = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for (id, embedding) in rows {
        count += 1;
        eat(id.as_bytes());
        eat(&[0xff]);
        for lane in embedding {
            eat(&lane.to_bits().to_le_bytes());
        }
        eat(&[0xfe]);
    }
    format!("{hash:016x}-{count}")
}

pub(crate) fn read_graph_stats(path: &Path, fingerprint: &str) -> Option<(i64, f64, f64)> {
    let text = fs::read_to_string(path).ok()?;
    let value = crate::json::parse(&text).ok()?;
    if crate::store::string_field(&value, "fingerprint") != fingerprint {
        return None;
    }
    let float = |key: &str| match plan_field(&value, key) {
        Some(Value::Float(number)) => Some(*number),
        Some(Value::Int(number)) => Some(*number as f64),
        _ => None,
    };
    Some((
        crate::store::int_field(&value, "max_level"),
        float("avg_connections")?,
        float("hnsw_span")?,
    ))
}
