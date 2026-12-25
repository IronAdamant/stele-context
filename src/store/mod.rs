//! Native snapshot plus an append-only journal.
//!
//! The snapshot is the readable state. The journal records each successful
//! mutation. A crash while writing the temp snapshot leaves the previous
//! snapshot in place.

mod zlib;

pub(crate) use zlib::compress;

use crate::json::{self, Value};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Document {
    pub path: String,
    pub mtime_ns: i64,
    pub size: u64,
    pub sha256: String,
    pub doc_version: u64,
    pub chunk_count: u32,
    /// Unix seconds when this document was last indexed. Not the file mtime.
    pub indexed_at: f64,
}

#[derive(Clone, Debug)]
pub struct Chunk {
    pub id: String,
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub content: String,
    pub sha256: String,
    pub signature: String,
    pub tokens: usize,
    pub modality: String,
    pub language: Option<String>,
    pub summary: Option<String>,
    pub notes: Option<String>,
    pub version: u64,
    pub staleness: f64,
    pub stale_since: Option<i64>,
    /// Caller-supplied vector. Empty means none. Any positive length is kept.
    pub embedding: Vec<f32>,
    /// Where the chunk's lines are in the file (`chunk::lines`). Empty for
    /// a chunk with no file text (memory, media) or from a store before 2.3.
    pub line_map: Vec<(u32, u32)>,
}

impl Chunk {
    /// 1.5.2 Tier 2: the chunk has an `agent_signature`. A summary, a stored
    /// embedding, and `llm_embed` all write one.
    pub fn has_tier2(&self) -> bool {
        self.summary.is_some() || !self.embedding.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub role: String,
    pub line: u32,
    pub container: Option<String>,
    pub chunk_id: String,
    pub path: String,
    pub chunk_index: usize,
    /// Optional Rust-native item discriminator (`fn`, `struct`, `enum`, `trait`,
    /// `type`, `const`, `static`, `trait_impl`, `inherent_impl`, `field`, etc.).
    pub item_kind: Option<String>,
    /// True when the symbol lives under `#[cfg(test)]` / `#[test]`.
    pub cfg_test: bool,
    /// Active platform/feature `#[cfg(...)]` gates (e.g. `windows`, `not(windows)`).
    pub cfg_gates: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub id: String,
    pub path: String,
    pub body: String,
    pub tags: Vec<String>,
    pub target_type: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct Lock {
    pub path: String,
    pub agent: String,
    pub until: i64,
    /// Written by `index` for the server's agent, not asked for by anyone.
    /// It yields to any explicit `acquire` and never replaces an explicit
    /// lock.
    pub auto: bool,
}

#[derive(Clone, Debug)]
pub struct Conflict {
    pub path: String,
    pub holder: String,
    pub requester: String,
    pub at: i64,
    pub kind: String,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub kind: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub searches: Vec<String>,
    pub reads: Vec<String>,
    /// Persisted `(document_path, chunk_ids, read_at)` entries backing
    /// `get_session_read_files` across restarts (2.8 Bonus #9).
    pub read_meta: Vec<(String, Vec<String>, f64)>,
    pub kv: Vec<(String, String)>,
    pub created_at: i64,
    pub updated_at: i64,
    pub turn: i64,
    pub tokens: i64,
    pub agent: String,
    pub attached: Vec<(String, i64, f64)>,
    /// JSON payload saved with each chunk, keyed by chunk id and turn.
    pub kv_state: Vec<(String, i64, String)>,
}

#[derive(Clone, Debug)]
pub struct SearchRow {
    pub pattern: String,
    pub tool: String,
    pub files_checked: i64,
    pub files_with_matches: i64,
    /// Seconds since the epoch, fractional (1.5.2 `searched_at`).
    pub at: f64,
    /// Optional persisted outcome tag (`useful_hub`, `dead_end`, `corrected`).
    pub outcome: Option<String>,
    /// Optional concise note attached to the outcome tag.
    pub outcome_note: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ChunkHist {
    pub chunk_id: String,
    pub version: u64,
    pub hash: String,
    pub at: i64,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct ChangeRow {
    pub at: i64,
    pub session: String,
    pub summary: String,
    pub reason: String,
}

impl ChangeRow {
    pub(crate) fn to_line(&self) -> String {
        crate::json::to_string(&self.to_json())
    }

    fn to_json(&self) -> Value {
        Value::object(vec![
            ("at", Value::Int(self.at)),
            ("session", Value::string(&self.session)),
            ("summary", Value::string(&self.summary)),
            ("reason", Value::string(&self.reason)),
        ])
    }

    pub(crate) fn load_file(storage: &Path) -> Vec<ChangeRow> {
        let text =
            fs::read_to_string(storage.join("store").join("changes.jsonl")).unwrap_or_default();
        text.lines()
            .filter_map(|line| json::parse(line).ok())
            .map(|value| ChangeRow::from_json(&value))
            .collect()
    }

    fn from_json(value: &Value) -> ChangeRow {
        ChangeRow {
            at: int_field(value, "at"),
            session: string_field(value, "session"),
            summary: string_field(value, "summary"),
            reason: string_field(value, "reason"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Dynamic {
    pub name: String,
    pub kind: String,
    pub role: String,
    pub path: String,
    pub agent: String,
    pub line: u32,
    pub chunk_id: String,
    /// Stable id assigned at registration. Listing does not renumber it.
    pub id: i64,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub documents: Vec<Document>,
    pub chunks: Vec<Chunk>,
    pub symbols: Vec<Symbol>,
    pub annotations: Vec<Annotation>,
    pub locks: Vec<Lock>,
    pub conflicts: Vec<Conflict>,
    pub edges: Vec<Edge>,
    pub sessions: Vec<Session>,
    pub dynamic: Vec<Dynamic>,
    pub chunk_history: Vec<ChunkHist>,
    pub change_log: Vec<ChangeRow>,
    pub next_annotation: i64,
    pub seq: u64,
    /// HNSW inserts. Grows on every vector add and does not shrink on remove.
    pub inserts: u64,
    /// Next symbol id. SQLite row ids keep climbing after a rebuild.
    pub next_symbol_id: i64,
    /// Parallel to `chunks`. Not part of the JSON snapshot; `signatures.bin`.
    pub sigs: Vec<[f32; 128]>,
    /// agent_grep / search_text runs per session id (1.5.2
    /// `session_searches`). Recording one does not create a session.
    pub search_log: Vec<(String, SearchRow)>,
    /// Documents-only load: the snapshot may hold a `memory:` chunk, which
    /// has no document row. Not serialised.
    pub memory_hint: bool,
    /// Symbol lines count from the top of the file (2.3). A store written
    /// before 2.3 counts them from the top of the chunk, as 1.5.2 does;
    /// opening it converts them once.
    pub symbol_lines: bool,
    /// The version of the symbol rules the stored rows were extracted with
    /// (`symbols::RULES`). 0 is 2.3 and earlier.
    pub symbol_rules: i64,
    /// The git commit the project was at when `index` last changed the
    /// store (2.6), empty when unknown. `ready` compares it with HEAD.
    pub indexed_head: String,
}

pub struct Store {
    dir: PathBuf,
    pub state: State,
    /// Exclusive while held. A one-shot CLI holds it until it exits; a
    /// server holds it for one tool call at a time (`unlock` / `relock`),
    /// so a second agent's server and the CLI are not shut out. `None` for
    /// in-memory / ephemeral stores, which create zero files on disk (#153).
    lock: Option<File>,
    locked: bool,
    /// mtime and size of `snapshot.json` as this process last read or
    /// wrote it. A different stamp under the lock means another process
    /// wrote the store.
    stamp: Option<(Option<std::time::SystemTime>, u64)>,
    /// Bumped whenever `state` is replaced or saved, so a worktree overlay
    /// built from this store knows when to rebuild (2.4).
    generation: u64,
    /// A worktree overlay's store (2.4) or a read-only uninitialized store
    /// (2.8 #153): held in memory only. `save` writes nothing and no lock or
    /// directory is created on disk.
    ephemeral: bool,
    /// Set when `snapshot.json` exists on disk but failed JSON validation/parsing.
    corrupt: Option<String>,
}

impl Store {
    /// True when a native snapshot already exists under `storage`.
    /// Never creates any file or directory (#153).
    pub fn exists_on_disk(storage: &Path) -> bool {
        storage.join("store").join("snapshot.json").is_file()
    }

    /// True when this store is purely in-memory and must not touch disk.
    pub fn is_ephemeral(&self) -> bool {
        self.ephemeral
    }

    /// Error description if `snapshot.json` on disk was corrupt or truncated.
    pub fn corrupt_error(&self) -> Option<&str> {
        self.corrupt.as_deref()
    }

    /// Explicitly clear the corrupt-store latch before a forced rebuild (`--force` / `clear`).
    pub fn clear_corrupt(&mut self) {
        self.corrupt = None;
    }

    /// Validates that `snapshot.json` (when present) parses cleanly as a JSON object
    /// containing a `documents` array so truncated or corrupt snapshots are never
    /// misreported as `READY` or `READY_EMPTY`.
    pub fn validate_snapshot_file(snapshot: &Path) -> Result<(), String> {
        if !snapshot.is_file() {
            return Ok(());
        }
        let text = fs::read_to_string(snapshot)
            .map_err(|err| format!("unreadable snapshot.json: {err}"))?;
        let value =
            json::parse(&text).map_err(|err| format!("snapshot.json did not parse: {err:?}"))?;
        match field_of(&value, "documents") {
            Some(Value::Array(_)) => Ok(()),
            _ => Err("snapshot.json is missing a valid documents array".to_string()),
        }
    }

    /// True when `summary.json` (written since Stele 2.6) is on disk.
    pub fn has_summary(&self) -> bool {
        self.dir.join(SUMMARY_FILE).is_file()
    }

    pub fn open(storage: &Path) -> Result<Store, String> {
        Self::open_beside(storage, |_| None::<()>).map(|(store, _)| store)
    }

    /// `open`, with `beside` run on its own thread over the snapshot's
    /// text while this one parses it (2.7: a CLI lookup checks the files
    /// against the index's documents meanwhile; see `engine::fresh`).
    /// `None` from it, or a thread that could not start or panicked,
    /// gives `None`; the caller then does the work itself.
    pub fn open_beside<T: Send>(
        storage: &Path,
        beside: impl FnOnce(&str) -> Option<T> + Send,
    ) -> Result<(Store, Option<T>), String> {
        let dir = storage.join("store");
        fs::create_dir_all(&dir).map_err(|err| format!("create store: {err}"))?;
        let lock_path = dir.join("lock");
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| format!("open lock: {err}"))?;
        lock.lock().map_err(|err| format!("lock store: {err}"))?;
        let stamp = snapshot_stamp(&dir);
        let snapshot_path = dir.join("snapshot.json");
        let (state, seen, corrupt) = if snapshot_path.is_file() {
            match fs::read_to_string(&snapshot_path) {
                Ok(text) => std::thread::scope(|scope| {
                    let side = std::thread::Builder::new().spawn_scoped(scope, || beside(&text));
                    let (state, corrupt) = match parse_snapshot(&text) {
                        Some(st) => (st, None),
                        None => (
                            State::default(),
                            Some("snapshot.json is corrupt or truncated".to_string()),
                        ),
                    };
                    let seen = side.ok().and_then(|side| side.join().ok().flatten());
                    (state, seen, corrupt)
                }),
                Err(err) => (
                    State::default(),
                    None,
                    Some(format!("snapshot.json unreadable: {err}")),
                ),
            }
        } else {
            (State::default(), None, None)
        };
        Ok((
            Store {
                dir,
                state,
                lock: Some(lock),
                locked: true,
                stamp,
                generation: 0,
                ephemeral: false,
                corrupt,
            },
            seen,
        ))
    }

    /// An in-memory store holding `state` without creating any directories or
    /// lockfiles on disk (#153).
    pub fn ephemeral(storage: &Path, state: State) -> Result<Store, String> {
        Ok(Store {
            dir: storage.join("store"),
            state,
            lock: None,
            locked: false,
            stamp: None,
            generation: 0,
            ephemeral: true,
            corrupt: None,
        })
    }

    /// An empty read-only in-memory store for un-opted-in repos (#153).
    pub fn memory(storage: &Path) -> Store {
        Store {
            dir: storage.join("store"),
            state: State::default(),
            lock: None,
            locked: false,
            stamp: None,
            generation: 0,
            ephemeral: true,
            corrupt: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Let other processes use the store until `relock`.
    pub fn unlock(&mut self) {
        if self.ephemeral {
            return;
        }
        if self.locked {
            if let Some(lock) = &self.lock {
                let _ = lock.unlock();
            }
            self.locked = false;
        }
    }

    /// Take the store back. True when another process wrote the snapshot
    /// since this one last read or wrote it.
    pub fn relock(&mut self) -> Result<bool, String> {
        if self.ephemeral {
            return Ok(false);
        }
        if !self.locked {
            if let Some(lock) = &self.lock {
                lock.lock().map_err(|err| format!("lock store: {err}"))?;
            }
            self.locked = true;
        }
        Ok(snapshot_stamp(&self.dir) != self.stamp)
    }

    /// Document rows only. `detect` uses this while mtime and size still match,
    /// so it does not parse chunk bodies or the signature file.
    pub fn open_documents(storage: &Path) -> Result<Store, String> {
        let dir = storage.join("store");
        fs::create_dir_all(&dir).map_err(|err| format!("create store: {err}"))?;
        let lock_path = dir.join("lock");
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| format!("open lock: {err}"))?;
        lock.lock().map_err(|err| format!("lock store: {err}"))?;
        let stamp = snapshot_stamp(&dir);
        let snapshot_path = dir.join("snapshot.json");
        let (state, corrupt) = if snapshot_path.is_file() {
            match Self::validate_snapshot_file(&snapshot_path) {
                Ok(()) => (
                    load_documents_only(&snapshot_path)
                        .unwrap_or_else(|| load_snapshot(&snapshot_path).unwrap_or_default()),
                    None,
                ),
                Err(err) => (State::default(), Some(err)),
            }
        } else {
            (State::default(), None)
        };
        Ok(Store {
            dir,
            state,
            lock: Some(lock),
            locked: true,
            stamp,
            generation: 0,
            ephemeral: false,
            corrupt,
        })
    }

    pub fn reload_full(&mut self) -> Result<(), String> {
        if self.ephemeral {
            return Ok(());
        }
        self.generation += 1;
        self.stamp = snapshot_stamp(&self.dir);
        let snapshot_path = self.dir.join("snapshot.json");
        if snapshot_path.is_file() {
            match load_snapshot(&snapshot_path) {
                Some(state) => {
                    self.state = state;
                    self.corrupt = None;
                }
                None => {
                    self.state = State::default();
                    self.corrupt = Some("snapshot.json is corrupt or truncated".to_string());
                }
            }
        } else {
            self.state = State::default();
            self.corrupt = None;
        }
        Ok(())
    }

    /// Keyword search does not read signatures. Load the side file on the
    /// first hybrid query or save, and keep a hex signature if the file is absent.
    pub fn signature_rows(&self) -> Vec<[f32; 128]> {
        let loaded = read_sigs(&self.dir.join("signatures.bin"), self.state.chunks.len());
        if loaded.len() == self.state.chunks.len() {
            loaded
        } else {
            self.state
                .chunks
                .iter()
                .map(|chunk| decode_hex_sig(&chunk.signature))
                .collect()
        }
    }

    pub fn ensure_sigs(&mut self) {
        if self.state.sigs.len() == self.state.chunks.len() {
            return;
        }
        let loaded = read_sigs(&self.dir.join("signatures.bin"), self.state.chunks.len());
        if loaded.len() == self.state.chunks.len() {
            self.state.sigs = loaded;
            return;
        }
        self.state.sigs = self
            .state
            .chunks
            .iter()
            .map(|chunk| decode_hex_sig(&chunk.signature))
            .collect();
    }

    pub fn save(&mut self, op: &str, detail: &Value) -> Result<(), String> {
        if let Some(err) = &self.corrupt {
            return Err(format!(
                "refusing to overwrite corrupt store ({err}); run `stele-context warm --force` or `stele-context index --force` to rebuild"
            ));
        }
        self.state.seq = self.state.seq.saturating_add(1);
        if self.ephemeral {
            return Ok(());
        }
        self.generation += 1;
        self.ensure_sigs();
        write_sigs(&self.dir.join("signatures.bin"), &self.state)?;
        let body = json::to_vec(&self.state.to_json());
        let tmp = self.dir.join("snapshot.json.tmp");
        let final_path = self.dir.join("snapshot.json");
        {
            let mut file = File::create(&tmp).map_err(|err| format!("write snapshot: {err}"))?;
            file.write_all(&body)
                .map_err(|err| format!("write snapshot: {err}"))?;
            // rename replaces the previous snapshot. The index is rebuilt
            // from the source files, so this write is not fsynced.
        }
        fs::rename(&tmp, &final_path).map_err(|err| format!("rename snapshot: {err}"))?;
        self.corrupt = None;
        self.stamp = snapshot_stamp(&self.dir);
        // 2.6: the counters `ready` reads instead of parsing the snapshot.
        let _ = fs::write(
            self.dir.join(SUMMARY_FILE),
            json::to_string(&self.state.summary()),
        );
        let mut line = json::to_string(&Value::object(vec![
            ("seq", Value::Int(self.state.seq as i64)),
            ("op", Value::string(op)),
            ("detail", detail.clone()),
        ]));
        line.push('\n');
        let mut journal = File::options()
            .create(true)
            .append(true)
            .open(self.dir.join("journal.jsonl"))
            .map_err(|err| format!("journal: {err}"))?;
        journal
            .write_all(line.as_bytes())
            .map_err(|err| format!("journal: {err}"))?;
        Ok(())
    }

    pub fn history(&self) -> Result<Vec<Value>, String> {
        let path = self.dir.join("journal.jsonl");
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let file = File::open(path).map_err(|err| format!("history: {err}"))?;
        let mut rows = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(|err| format!("history: {err}"))?;
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(value) = json::parse(&line) {
                rows.push(value);
            }
        }
        Ok(rows)
    }
}

/// The small file beside the snapshot that `ready` reads (2.6).
pub const SUMMARY_FILE: &str = "summary.json";

impl State {
    /// Counts, the newest index time, the commit the index was built at
    /// and the top-level folders it covers: what `ready` needs, in a file
    /// small enough to read on every call.
    pub fn summary(&self) -> Value {
        let latest = self
            .documents
            .iter()
            .map(|doc| doc.indexed_at)
            .fold(0.0, f64::max);
        let mut roots: Vec<String> = Vec::new();
        for doc in &self.documents {
            let path = doc.path.replace('\\', "/");
            let top = match path.split_once('/') {
                Some((head, _)) => head.to_string(),
                None => path.clone(),
            };
            if !roots.contains(&top) {
                roots.push(top);
            }
        }
        roots.sort();
        Value::object(vec![
            ("documents", Value::Int(self.documents.len() as i64)),
            ("chunks", Value::Int(self.chunks.len() as i64)),
            (
                "symbols",
                Value::Int((self.symbols.len() + self.dynamic.len()) as i64),
            ),
            ("edges", Value::Int(self.edges.len() as i64)),
            (
                "indexed_at",
                if latest > 0.0 {
                    Value::Float(latest)
                } else {
                    Value::Null
                },
            ),
            (
                "indexed_head",
                if self.indexed_head.is_empty() {
                    Value::Null
                } else {
                    Value::string(&self.indexed_head)
                },
            ),
            (
                "roots",
                Value::Array(roots.into_iter().take(40).map(Value::String).collect()),
            ),
        ])
    }

    fn to_json(&self) -> Value {
        Value::object(vec![
            ("version", Value::Int(1)),
            ("seq", Value::Int(self.seq as i64)),
            (
                "documents",
                Value::Array(self.documents.iter().map(Document::to_json).collect()),
            ),
            (
                "chunks",
                Value::Array(self.chunks.iter().map(Chunk::to_json).collect()),
            ),
            (
                "symbols",
                Value::Array(self.symbols.iter().map(Symbol::to_json).collect()),
            ),
            (
                "annotations",
                Value::Array(self.annotations.iter().map(Annotation::to_json).collect()),
            ),
            (
                "locks",
                Value::Array(self.locks.iter().map(Lock::to_json).collect()),
            ),
            (
                "conflicts",
                Value::Array(self.conflicts.iter().map(Conflict::to_json).collect()),
            ),
            (
                "edges",
                Value::Array(self.edges.iter().map(Edge::to_json).collect()),
            ),
            (
                "sessions",
                Value::Array(self.sessions.iter().map(Session::to_json).collect()),
            ),
            (
                "dynamic",
                Value::Array(self.dynamic.iter().map(Dynamic::to_json).collect()),
            ),
            (
                "change_log",
                Value::Array(self.change_log.iter().map(ChangeRow::to_json).collect()),
            ),
            ("next_annotation", Value::Int(self.next_annotation)),
            ("inserts", Value::Int(self.inserts as i64)),
            ("next_symbol_id", Value::Int(self.next_symbol_id)),
            (
                "symbol_lines",
                Value::string(if self.symbol_lines { "file" } else { "chunk" }),
            ),
            ("symbol_rules", Value::Int(self.symbol_rules)),
            ("indexed_head", Value::string(&self.indexed_head)),
            (
                "chunk_history",
                Value::Array(self.chunk_history.iter().map(ChunkHist::to_json).collect()),
            ),
            (
                "search_log",
                Value::Array(
                    self.search_log
                        .iter()
                        .map(|(session, row)| {
                            let mut fields = vec![
                                ("session_id", Value::string(session)),
                                ("pattern", Value::string(&row.pattern)),
                                ("tool", Value::string(&row.tool)),
                                ("files_checked", Value::Int(row.files_checked)),
                                ("files_with_matches", Value::Int(row.files_with_matches)),
                                ("searched_at", Value::Float(row.at)),
                            ];
                            if let Some(outcome) = &row.outcome {
                                fields.push(("outcome", Value::string(outcome)));
                            }
                            if let Some(note) = &row.outcome_note {
                                fields.push(("outcome_note", Value::string(note)));
                            }
                            Value::object(fields)
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

fn snapshot_stamp(dir: &Path) -> Option<(Option<std::time::SystemTime>, u64)> {
    let meta = fs::metadata(dir.join("snapshot.json")).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

fn load_snapshot(path: &Path) -> Option<State> {
    parse_snapshot(&fs::read_to_string(path).ok()?)
}

fn parse_snapshot(text: &str) -> Option<State> {
    let mut value = json::parse(text).ok()?;
    Some(State::from_json(&mut value))
}

/// The document rows of a snapshot's text, without parsing the rest.
pub(crate) fn documents_in(text: &str) -> Option<Vec<Document>> {
    match json::parse(documents_array(text)?).ok()? {
        crate::json::Value::Array(mut rows) => {
            Some(rows.iter_mut().map(Document::from_json).collect())
        }
        _ => None,
    }
}

fn load_documents_only(path: &Path) -> Option<State> {
    let text = fs::read_to_string(path).ok()?;
    let state = State {
        documents: documents_in(&text)?,
        memory_hint: text.contains("\"memory:"),
        ..State::default()
    };
    Some(state)
}

/// The top-level `documents` array. It is written before chunk bodies, so the
/// first match is the key rather than a string inside a chunk.
fn documents_array(text: &str) -> Option<&str> {
    let key = "\"documents\":";
    let start = text.find(key)? + key.len();
    let bytes = text.as_bytes();
    let mut index = start;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if bytes.get(index) != Some(&b'[') {
        return None;
    }
    let begin = index;
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'[' {
            depth += 1;
        } else if byte == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(&text[begin..=index]);
            }
        }
        index += 1;
    }
    None
}

fn write_sigs(path: &Path, state: &State) -> Result<(), String> {
    let mut bytes = Vec::with_capacity(state.chunks.len() * 128 * 4);
    for (index, chunk) in state.chunks.iter().enumerate() {
        let values = if state.sigs.len() == state.chunks.len() {
            state.sigs[index]
        } else {
            decode_hex_sig(&chunk.signature)
        };
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    fs::write(path, bytes).map_err(|err| format!("signatures: {err}"))
}

fn read_sigs(path: &Path, count: usize) -> Vec<[f32; 128]> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    if bytes.len() < count * 128 * 4 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let mut sig = [0f32; 128];
        let start = index * 128 * 4;
        for (lane, slot) in sig.iter_mut().enumerate() {
            let offset = start + lane * 4;
            let mut buf = [0u8; 4];
            buf.copy_from_slice(&bytes[offset..offset + 4]);
            *slot = f32::from_le_bytes(buf);
        }
        out.push(sig);
    }
    out
}

pub(crate) fn decode_hex_sig(hex: &str) -> [f32; 128] {
    let mut out = [0f32; 128];
    let bytes = hex.as_bytes();
    for (lane, out_lane) in out.iter_mut().enumerate() {
        let start = lane * 8;
        if start + 8 > bytes.len() {
            break;
        }
        let mut le = [0u8; 4];
        for (slot, pair) in le.iter_mut().enumerate() {
            let offset = start + slot * 2;
            *pair = (nibble(bytes[offset]) << 4) | nibble(bytes[offset + 1]);
        }
        *out_lane = f32::from_le_bytes(le);
    }
    out
}

fn nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

impl State {
    /// Strings are moved out of `value` (2.7): the parse already holds
    /// every one, so a load allocates and frees each string once.
    fn from_json(value: &mut Value) -> State {
        State {
            seq: int_field(value, "seq") as u64,
            documents: array_mut(value, "documents")
                .map(Document::from_json)
                .collect(),
            chunks: array_mut(value, "chunks").map(Chunk::from_json).collect(),
            symbols: array_mut(value, "symbols").map(Symbol::from_json).collect(),
            annotations: array(value, "annotations")
                .map(Annotation::from_json)
                .collect(),
            locks: array(value, "locks").map(Lock::from_json).collect(),
            conflicts: array(value, "conflicts").map(Conflict::from_json).collect(),
            edges: array_mut(value, "edges").map(Edge::from_json).collect(),
            sessions: array(value, "sessions").map(Session::from_json).collect(),
            dynamic: array(value, "dynamic").map(Dynamic::from_json).collect(),
            chunk_history: array(value, "chunk_history")
                .map(ChunkHist::from_json)
                .collect(),
            change_log: array(value, "change_log")
                .map(ChangeRow::from_json)
                .collect(),
            next_annotation: int_field(value, "next_annotation"),
            inserts: int_field(value, "inserts") as u64,
            next_symbol_id: int_field(value, "next_symbol_id"),
            sigs: Vec::new(),
            search_log: array(value, "search_log")
                .map(|item| {
                    let outcome = string_field(item, "outcome");
                    let outcome_note = string_field(item, "outcome_note");
                    (
                        string_field(item, "session_id"),
                        SearchRow {
                            pattern: string_field(item, "pattern"),
                            tool: string_field(item, "tool"),
                            files_checked: int_field(item, "files_checked"),
                            files_with_matches: int_field(item, "files_with_matches"),
                            at: match field(item, "searched_at") {
                                Some(Value::Float(at)) => *at,
                                Some(Value::Int(at)) => *at as f64,
                                _ => 0.0,
                            },
                            outcome: (!outcome.is_empty()).then_some(outcome),
                            outcome_note: (!outcome_note.is_empty()).then_some(outcome_note),
                        },
                    )
                })
                .collect(),
            memory_hint: false,
            symbol_lines: matches!(field(value, "symbol_lines"), Some(Value::String(text)) if text == "file"),
            symbol_rules: match field(value, "symbol_rules") {
                Some(Value::Int(number)) => *number,
                _ => 0,
            },
            indexed_head: string_field(value, "indexed_head"),
        }
    }
}

impl Document {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("path", Value::string(&self.path)),
            ("mtime_ns", Value::Int(self.mtime_ns)),
            ("size", Value::Int(self.size as i64)),
            ("sha256", Value::string(&self.sha256)),
            ("doc_version", Value::Int(self.doc_version as i64)),
            ("chunk_count", Value::Int(self.chunk_count as i64)),
            ("indexed_at", Value::Float(self.indexed_at)),
        ])
    }
    fn from_json(value: &mut Value) -> Document {
        Document {
            path: take_string(value, "path"),
            mtime_ns: int_field(value, "mtime_ns"),
            size: int_field(value, "size") as u64,
            sha256: take_string(value, "sha256"),
            doc_version: int_field(value, "doc_version") as u64,
            chunk_count: int_field(value, "chunk_count") as u32,
            indexed_at: float_field(value, "indexed_at"),
        }
    }
}

impl Chunk {
    fn to_json(&self) -> Value {
        let mut pairs = vec![
            ("id", Value::string(&self.id)),
            ("path", Value::string(&self.path)),
            ("start", Value::Int(self.start as i64)),
            ("end", Value::Int(self.end as i64)),
            ("content", Value::string(&self.content)),
            ("sha256", Value::string(&self.sha256)),
            ("tokens", Value::Int(self.tokens as i64)),
            ("modality", Value::string(&self.modality)),
            ("language", opt_string(&self.language)),
            ("summary", opt_string(&self.summary)),
            ("notes", opt_string(&self.notes)),
            (
                "embedding",
                Value::Array(
                    self.embedding
                        .iter()
                        .map(|lane| Value::Float(*lane as f64))
                        .collect(),
                ),
            ),
        ];
        if !self.line_map.is_empty() {
            pairs.push((
                "line_map",
                Value::Array(
                    self.line_map
                        .iter()
                        .map(|(chunk_at, file_at)| {
                            Value::Array(vec![
                                Value::Int(*chunk_at as i64),
                                Value::Int(*file_at as i64),
                            ])
                        })
                        .collect(),
                ),
            ));
        }
        Value::object(pairs)
    }
    fn from_json(value: &mut Value) -> Chunk {
        Chunk {
            id: take_string(value, "id"),
            path: take_string(value, "path"),
            start: int_field(value, "start") as usize,
            end: int_field(value, "end") as usize,
            content: take_string(value, "content"),
            sha256: take_string(value, "sha256"),
            signature: take_string(value, "signature"),
            tokens: int_field(value, "tokens") as usize,
            modality: take_string(value, "modality"),
            language: take_opt_string(value, "language"),
            summary: take_opt_string(value, "summary"),
            notes: take_opt_string(value, "notes"),
            version: match int_field(value, "version") {
                0 => 1,
                number => number as u64,
            },
            staleness: float_field(value, "staleness"),
            stale_since: opt_int_field(value, "stale_since"),
            embedding: match field(value, "embedding") {
                Some(Value::Array(rows)) => rows
                    .iter()
                    .map(|item| match item {
                        Value::Float(number) => *number as f32,
                        Value::Int(number) => *number as f32,
                        _ => 0.0,
                    })
                    .collect(),
                _ => Vec::new(),
            },
            line_map: match field(value, "line_map") {
                Some(Value::Array(rows)) => rows
                    .iter()
                    .filter_map(|row| match row {
                        Value::Array(pair) if pair.len() == 2 => match (&pair[0], &pair[1]) {
                            (Value::Int(chunk_at), Value::Int(file_at)) => {
                                Some((*chunk_at as u32, *file_at as u32))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
}

impl Symbol {
    fn to_json(&self) -> Value {
        let mut pairs = vec![
            ("name", Value::string(&self.name)),
            ("kind", Value::string(&self.kind)),
            ("role", Value::string(&self.role)),
            ("line", Value::Int(self.line as i64)),
            ("container", opt_string(&self.container)),
            ("chunk_id", Value::string(&self.chunk_id)),
            ("path", Value::string(&self.path)),
            ("chunk_index", Value::Int(self.chunk_index as i64)),
        ];
        if let Some(ik) = &self.item_kind {
            pairs.push(("item_kind", Value::string(ik)));
        }
        if self.cfg_test {
            pairs.push(("cfg_test", Value::Bool(true)));
        }
        if !self.cfg_gates.is_empty() {
            pairs.push((
                "cfg_gates",
                Value::Array(self.cfg_gates.iter().cloned().map(Value::String).collect()),
            ));
        }
        Value::object(pairs)
    }
    fn from_json(value: &mut Value) -> Symbol {
        let cfg_test = matches!(field(value, "cfg_test"), Some(Value::Bool(true)));
        let cfg_gates = strings(value, "cfg_gates");
        Symbol {
            name: take_string(value, "name"),
            kind: take_string(value, "kind"),
            role: take_string(value, "role"),
            line: int_field(value, "line") as u32,
            container: take_opt_string(value, "container"),
            chunk_id: take_string(value, "chunk_id"),
            path: take_string(value, "path"),
            chunk_index: int_field(value, "chunk_index") as usize,
            item_kind: take_opt_string(value, "item_kind"),
            cfg_test,
            cfg_gates,
        }
    }
}

impl Annotation {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("id", Value::string(&self.id)),
            ("path", Value::string(&self.path)),
            ("body", Value::string(&self.body)),
            (
                "tags",
                Value::Array(self.tags.iter().cloned().map(Value::String).collect()),
            ),
            ("target_type", Value::string(&self.target_type)),
            ("created_at", Value::Int(self.created_at)),
            ("updated_at", Value::Int(self.updated_at)),
        ])
    }
    fn from_json(value: &Value) -> Annotation {
        Annotation {
            id: string_field(value, "id"),
            path: string_field(value, "path"),
            body: string_field(value, "body"),
            tags: array(value, "tags")
                .filter_map(|item| match item {
                    Value::String(text) => Some(text.clone()),
                    _ => None,
                })
                .collect(),
            target_type: string_field(value, "target_type"),
            created_at: int_field(value, "created_at"),
            updated_at: int_field(value, "updated_at"),
        }
    }
}

impl Conflict {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("path", Value::string(&self.path)),
            ("holder", Value::string(&self.holder)),
            ("requester", Value::string(&self.requester)),
            ("at", Value::Int(self.at)),
            ("kind", Value::string(&self.kind)),
        ])
    }
    fn from_json(value: &Value) -> Conflict {
        Conflict {
            path: string_field(value, "path"),
            holder: string_field(value, "holder"),
            requester: string_field(value, "requester"),
            at: int_field(value, "at"),
            kind: {
                let kind = string_field(value, "kind");
                if kind.is_empty() {
                    "lock_stolen".to_string()
                } else {
                    kind
                }
            },
        }
    }
}

impl Lock {
    fn to_json(&self) -> Value {
        let mut pairs = vec![
            ("path", Value::string(&self.path)),
            ("agent", Value::string(&self.agent)),
            ("until", Value::Int(self.until)),
        ];
        if self.auto {
            pairs.push(("auto", Value::Bool(true)));
        }
        Value::object(pairs)
    }
    fn from_json(value: &Value) -> Lock {
        Lock {
            path: string_field(value, "path"),
            agent: string_field(value, "agent"),
            until: int_field(value, "until"),
            auto: matches!(field(value, "auto"), Some(Value::Bool(true))),
        }
    }
}

impl Edge {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("source", Value::string(&self.source)),
            ("target", Value::string(&self.target)),
            ("kind", Value::string(&self.kind)),
            ("name", Value::string(&self.name)),
        ])
    }
    fn from_json(value: &mut Value) -> Edge {
        Edge {
            source: take_string(value, "source"),
            target: take_string(value, "target"),
            kind: take_string(value, "kind"),
            name: take_string(value, "name"),
        }
    }
}

impl Session {
    fn to_json(&self) -> Value {
        let mut fields = vec![
            ("id", Value::string(&self.id)),
            (
                "searches",
                Value::Array(self.searches.iter().cloned().map(Value::String).collect()),
            ),
            (
                "reads",
                Value::Array(self.reads.iter().cloned().map(Value::String).collect()),
            ),
            (
                "kv",
                Value::Array(
                    self.kv
                        .iter()
                        .map(|(key, value)| {
                            Value::object(vec![
                                ("k", Value::string(key)),
                                ("v", Value::string(value)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("created_at", Value::Int(self.created_at)),
            ("updated_at", Value::Int(self.updated_at)),
            ("turn", Value::Int(self.turn)),
            ("tokens", Value::Int(self.tokens)),
            ("agent", Value::string(&self.agent)),
            (
                "kv_state",
                Value::Array(
                    self.kv_state
                        .iter()
                        .map(|(chunk_id, turn, data)| {
                            Value::object(vec![
                                ("chunk_id", Value::string(chunk_id)),
                                ("turn", Value::Int(*turn)),
                                ("data", Value::string(data)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        if !self.read_meta.is_empty() {
            fields.push((
                "read_meta",
                Value::Array(
                    self.read_meta
                        .iter()
                        .map(|(path, chunk_ids, read_at)| {
                            Value::object(vec![
                                ("document_path", Value::string(path)),
                                (
                                    "chunk_ids",
                                    Value::Array(
                                        chunk_ids.iter().cloned().map(Value::String).collect(),
                                    ),
                                ),
                                ("read_at", Value::Float(*read_at)),
                            ])
                        })
                        .collect(),
                ),
            ));
        }
        Value::object(fields)
    }
    fn from_json(value: &Value) -> Session {
        let kv_state: Vec<(String, i64, String)> = array(value, "kv_state")
            .map(|item| {
                (
                    string_field(item, "chunk_id"),
                    int_field(item, "turn"),
                    string_field(item, "data"),
                )
            })
            .collect();
        let attached = kv_state
            .iter()
            .map(|(chunk_id, turn, _)| (chunk_id.clone(), *turn, 1.0))
            .collect();
        let read_meta = array(value, "read_meta")
            .map(|item| {
                (
                    string_field(item, "document_path"),
                    strings(item, "chunk_ids"),
                    float_field(item, "read_at"),
                )
            })
            .filter(|(path, _, _)| !path.is_empty())
            .collect();
        Session {
            id: string_field(value, "id"),
            searches: strings(value, "searches"),
            reads: strings(value, "reads"),
            read_meta,
            kv: array(value, "kv")
                .map(|item| (string_field(item, "k"), string_field(item, "v")))
                .collect(),
            created_at: int_field(value, "created_at"),
            updated_at: int_field(value, "updated_at"),
            turn: int_field(value, "turn"),
            tokens: int_field(value, "tokens"),
            agent: string_field(value, "agent"),
            attached,
            kv_state,
        }
    }
}

impl Dynamic {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("name", Value::string(&self.name)),
            ("kind", Value::string(&self.kind)),
            ("role", Value::string(&self.role)),
            ("path", Value::string(&self.path)),
            ("agent", Value::string(&self.agent)),
            ("line", Value::Int(self.line as i64)),
            ("chunk_id", Value::string(&self.chunk_id)),
            ("id", Value::Int(self.id)),
        ])
    }
    fn from_json(value: &Value) -> Dynamic {
        Dynamic {
            name: string_field(value, "name"),
            kind: string_field(value, "kind"),
            role: {
                let role = string_field(value, "role");
                if role.is_empty() {
                    "definition".to_string()
                } else {
                    role
                }
            },
            path: string_field(value, "path"),
            agent: string_field(value, "agent"),
            line: int_field(value, "line") as u32,
            chunk_id: string_field(value, "chunk_id"),
            id: int_field(value, "id"),
        }
    }
}

impl ChunkHist {
    fn to_json(&self) -> Value {
        Value::object(vec![
            ("chunk_id", Value::string(&self.chunk_id)),
            ("version", Value::Int(self.version as i64)),
            ("hash", Value::string(&self.hash)),
            ("at", Value::Int(self.at)),
            ("path", Value::string(&self.path)),
        ])
    }
    fn from_json(value: &Value) -> ChunkHist {
        ChunkHist {
            chunk_id: string_field(value, "chunk_id"),
            version: int_field(value, "version") as u64,
            hash: string_field(value, "hash"),
            at: int_field(value, "at"),
            path: string_field(value, "path"),
        }
    }
}

pub(crate) fn float_field(value: &Value, key: &str) -> f64 {
    match field(value, key) {
        Some(Value::Float(number)) => *number,
        Some(Value::Int(number)) => *number as f64,
        _ => 0.0,
    }
}

fn opt_int_field(value: &Value, key: &str) -> Option<i64> {
    match field(value, key) {
        Some(Value::Int(number)) => Some(*number),
        Some(Value::Float(number)) => Some(*number as i64),
        _ => None,
    }
}

fn opt_string(value: &Option<String>) -> Value {
    match value {
        Some(text) => Value::string(text),
        None => Value::Null,
    }
}

fn array<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    let items = match value {
        Value::Object(pairs) => pairs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, item)| {
                if let Value::Array(items) = item {
                    Some(items)
                } else {
                    None
                }
            }),
        _ => None,
    };
    items.into_iter().flatten()
}

fn array_mut<'a>(value: &'a mut Value, key: &str) -> impl Iterator<Item = &'a mut Value> {
    let items = match field_mut(value, key) {
        Some(Value::Array(items)) => Some(items),
        _ => None,
    };
    items.into_iter().flatten()
}

/// `string_field`, moving the string out of `value` (a load drops the
/// parsed value next).
fn take_string(value: &mut Value, key: &str) -> String {
    match field_mut(value, key) {
        Some(Value::String(text)) => std::mem::take(text),
        _ => String::new(),
    }
}

/// `opt_string_field`, moving the string out of `value`.
fn take_opt_string(value: &mut Value, key: &str) -> Option<String> {
    match field_mut(value, key) {
        Some(Value::String(text)) => Some(std::mem::take(text)),
        _ => None,
    }
}

fn field_mut<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    let Value::Object(pairs) = value else {
        return None;
    };
    pairs
        .iter_mut()
        .find(|(name, _)| name == key)
        .map(|(_, item)| item)
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    array(value, key)
        .filter_map(|item| match item {
            Value::String(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

pub fn string_field(value: &Value, key: &str) -> String {
    match field(value, key) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

pub fn int_field(value: &Value, key: &str) -> i64 {
    match field(value, key) {
        Some(Value::Int(number)) => *number,
        _ => 0,
    }
}

/// One field of a JSON object.
pub fn field_of<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    field(value, key)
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
