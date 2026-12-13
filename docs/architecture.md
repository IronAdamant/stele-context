# Technical Architecture

Stele Context 2.x is a single, zero-dependency Rust binary in `src/` (std-only; `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` are empty). The 1.x Python package still on PyPI is frozen, unsupported, and not part of this repository. For getting started, see [README.md](../README.md); for module paths, see [COMPLETE_PROJECT_DOCUMENTATION.md](../COMPLETE_PROJECT_DOCUMENTATION.md).

## System Overview

```mermaid
graph TB
    subgraph API["API Layer (src/)"]
        CLI["CLI (src/cli.rs)<br/>stele-context index / query / ready / doctor / serve"]
        HTTP["Local HTTP (src/http_serve.rs)<br/>GET /health, GET /tools, POST /call"]
        MCP["MCP stdio (src/mcp/)<br/>JSON-RPC, tool groups, index jobs"]
    end

    subgraph Engine["Engine (src/engine/)"]
        CFG["Config (src/config.rs)<br/>.stele-context.toml"]
        FRESH["Freshness (src/engine/fresh.rs)<br/>HEAD + folder-listing drift check"]
        VOCAB["Vocab Expansion (src/engine/vocab.rs)<br/>snapshot-grounded terms & outcomes"]
        SEARCH["Search (src/search/)<br/>BM25 + 128-dim HNSW"]
        SYM["Symbol Graph (src/symbols/)<br/>extractors, refs, edges, coupling"]
        OVL["Worktree Overlay (src/engine/overlay.rs)<br/>in-memory diff overlay"]
        LOCK["Locks (src/locks.rs)<br/>local + cross-worktree coordination"]
    end

    subgraph Chunkers["Chunkers & Media (src/chunk/, src/media/)"]
        TXT["Text & Code Chunkers<br/>syntax scanner + language extractors"]
        MEDIA["Std-only Media<br/>PDF text streams; image/audio/video metadata"]
    end

    subgraph Storage["Native Store (src/store/)"]
        SNAP["snapshot.json<br/>documents, chunks, symbols, edges, sessions, search_log"]
        SIGS["signatures.bin + bm25.bin<br/>128-dim f32 signatures & BM25 postings cache"]
        META["summary.json + journal.jsonl + lock<br/>fast readiness counters, mutation log, OS file lock"]
        COORD["coordination.json<br/>shared cross-worktree locks & agent registry"]
    end

    CLI --> Engine
    HTTP --> Engine
    MCP --> Engine
    Engine --> Chunkers
    Engine --> Storage
```

## Storage Layout (Native Rust 2.x Store)

```text
<project_root>/.stele-context/          # Created lazily on explicit write/opt-in (#153)
├── store/
│   ├── snapshot.json                   # Atomic-renamed state: docs, chunks, symbols, edges, sessions, annotations, search_log
│   ├── signatures.bin                  # Packed 128-dim f32 semantic signatures
│   ├── bm25.bin                        # Cached BM25 postings index
│   ├── summary.json                    # Small readiness counters (counts, indexed_at, indexed_head, roots)
│   ├── journal.jsonl                   # Append-only mutation log
│   ├── changes.jsonl                   # Change-history stream
│   ├── job.json                        # Active index-job heartbeat (present while building)
│   └── lock                            # OS exclusive lockfile (std::fs::File::lock)
└── overlays/<hash>/overlay.json        # Per-worktree overlay manifest (stored in main checkout only)

<git-common-dir>/stele-context/         # Created only on write/lock coordination
└── coordination.json                   # Cross-worktree agent registry, shared locks, conflicts, notifications
```

- **Zero-pollution startup (`#153`, 2.8):** Starting `serve-mcp` or running read-only commands on an untouched git repository without `.stele-context.toml` does not open or create `.stele-context/store/lock` or `.git/stele-context/coordination.json`. Lookups return an explicit `not_indexed` response until the caller opts in via `index` (or `.stele-context.toml`).
- **Automatic `.git/info/exclude` registration (2.8):** When Stele creates a repo-local `.stele-context/` store inside a git checkout, `src/root.rs::ensure_git_exclude` idempotently appends `.stele-context/` to `<git-common-dir>/info/exclude` so the local cache never dirties `git status`.
- **Legacy 1.5 migration (read-only):** If a pre-existing 1.5 `stele_context.db` is present and no `snapshot.json` exists yet, `src/store/sqlite.rs` and `src/engine/migrate.rs` read the SQLite pages directly in pure Rust, copy records into `snapshot.json`, and leave the original database untouched.
- **Read-only Git hygiene (2.8):** Every read-only `git` subprocess in `src/` runs via `src/root.rs::git_readonly()` (or explicit flags) with `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` so read operations never race with concurrent git commands on `.git/index.lock`.

## How Search Works

**Default mode is keyword (`search_mode="keyword"`, BM25-only).** Use `search_mode="hybrid"` when Tier-2 agent-supplied summaries or 128-dim embeddings are populated (`src/search/`).

1. **Keyword search (`src/search/bm25.rs`, `src/search/stem.rs`):** Okapi BM25 with identifier splitting (`camelCase`, `snake_case`) and Porter stemming. Postings are cached in `store/bm25.bin` (`src/search/bm25_cache.rs`) and rebuilt incrementally on re-index.
2. **Vector search (`src/search/hnsw.rs`, `src/search/mod.rs`):** Every chunk receives a 128-dimensional L2-normalized Tier-1 statistical signature (`VECTOR_DIM = 128`: character trigrams, word unigrams/bigrams, structural and positional features). Optional Tier-2 summaries (`bulk_store_summaries`, `store_semantic_summary`) or 128-dim vectors (`bulk_store_embeddings`, `store_embedding`) override the Tier-1 signature with a `1.3x` Tier-2 boost.
3. **Strict 128-dim vector validation (2.8):** `validate_vector_f64` / `validate_vector_f32` and `Hnsw::try_insert` / `Hnsw::try_search` reject non-128-dim or non-finite (`NaN`/`Inf`) vectors cleanly instead of silently mis-scoring.
4. **Hybrid blending:** Combines normalized BM25 and cosine scores with `search_alpha` (default `0.42`), automatically falling back to keyword-only ranking when vector scores are flat, weak (`max cosine < 0.70`), or disagree strongly with BM25.
5. **Vocabulary-grounded query expansion (`src/engine/vocab.rs`, 2.8):** `query` expands natural-language and split-identifier terms strictly against verified symbol definitions already stored in `snapshot.json` (`state.symbols` and `state.dynamic`, respecting `path_prefix`). Ungrounded terms never synthesize synonyms and return plain zero-matches.
6. **Persisted search outcomes (`src/store/mod.rs`, `src/engine/vocab.rs`, 2.8):** `SearchRow` entries in `State.search_log` can be tagged via `get_search_history` with `outcome` (`useful_hub`, `dead_end`, `corrected`) and an optional `note`. Tags persist in `snapshot.json` across restarts and surface in `query` replies as `prior_outcomes` (and `trail_warning` when an identical trail was marked `dead_end`) so subsequent scouts skip exhausted paths.

## Symbol Graph and Graph Queries

`src/symbols/`, `src/lang/`, `src/syntax/`, `src/engine/references.rs`, and `src/engine/query.rs` maintain cross-file symbol definitions, references, and directed edges (`source -> target`, where `source` references a symbol defined in `target`):

- **Languages:** Lossless Rust scanners (`src/syntax/`, `src/lang/python.rs`, `src/lang/python_symbols.rs`, `src/symbols/rust_refs.rs`) plus language extractors for Python, Rust, JS/TS, Go, Java, C/C++, C#, Ruby, PHP, Swift, Shell, HTML/CSS, and SQL.
- **`find_definition` & `find_references`:** Return file-relative line numbers, language-scoped matches (`all_languages=true` to widen), `verdict` (`referenced`, `unreferenced`, `external`, `not_found`), `self_references`, Rust struct/enum `field` ownership (`owner`, `write: true`), `named_in` cross-language/string hits, and CamelCase `named_in.variants` (`src/engine/name_variants.rs`).
- **`impact_radius` (2.8 bidirectional):** Traverses symbol edges with configurable `direction`:
  - `"dependents"` (default): reverse edges (`edge.target == id -> edge.source`) to find callers/consumers impacted by editing the target.
  - `"dependencies"`: forward edges (`edge.source == id -> edge.target`) to inspect what the target relies on.
  - `"both"`: union of dependents and dependencies.
- **`coupling` (2.8 real `co_consumers`):**
  - `mode="edges"` (default): direct incoming/outgoing symbol edges between files (`depends_on`, `depended_on_by`, `bidirectional`) with IDF-weighted scores and `exclude_symbols` noise filtering.
  - `mode="co_consumers"`: projects `edges` (`consumer -> target`) onto shared downstream consumers, ranking co-consumed files by shared-consumer count and Jaccard similarity (`direction: "co_consumed"`).
- **`stale_chunks`:** Propagates staleness through symbol edges with exponential decay (`0.8^depth`).

## Chunking, Change Detection, and Freshness

- **Chunking (`src/chunk/`):** Splits code at definition boundaries and prose into token-bounded passages near `chunk_size` (default `256`, max `4096`), with AST-boundary merge guards and per-modality thresholds (code merge `0.85` / change `0.80`; text merge `0.70` / change `0.85`). Media files (`src/media/`) extract uncompressed/Flate PDF text streams and metadata chunks for images, audio, and video without external libraries.
- **Fast change detection:** Checks `(mtime_ns, size)` before opening files, then SHA-256 content hash, then semantic signature similarity to preserve unchanged chunks and cached KV/annotations.
- **Pre-lookup freshness (`src/engine/fresh.rs`, 2.7):** Before lookups outside a worktree overlay, Stele compares `.git/HEAD` against `indexed_head` and lists each folder holding indexed files once (avoiding per-file `stat` overhead on Windows). Drifted files are incrementally refreshed before answering (`index_refreshed`), or handed off to a background index job if the refresh exceeds `STELE_FIRST_INDEX_WAIT_SECONDS` (`10 s`).
- **Worktree overlays (`src/engine/overlay.rs`, 2.4/2.7):** Linked git worktrees without their own index answer reads from the main checkout's store plus an in-memory overlay of files that differ in the worktree (proven via `.git/index` blob hashes first, then hashed in parallel), writing zero files into the worktree.

## Concurrency, Sessions, and Multi-Agent Safety

- **Process locking:** `Store` acquires an exclusive OS lock on `.stele-context/store/lock` (`File::lock`). The MCP server holds the lock only for the duration of a single tool call (`reacquire_store` / `release_store`) and reloads `snapshot.json` if another process bumped its `(mtime, size)` stamp.
- **Index jobs (`src/mcp/jobs.rs`, 2.6):** `index` runs on a dedicated worker thread with heartbeat updates in `store/job.json`; while a job holds the store, other store-reading tools immediately return `status: "building"` with the `job_id` instead of blocking.
- **Document locks & coordination (`src/locks.rs`):** Per-document TTL locks and force-steal conflict logs live in `snapshot.json` and, inside git repositories, mirror into `<git-common-dir>/stele-context/coordination.json`. Read-only `status` and `conflicts` queries read without creating `coordination.json`. Auto-locks recorded by `index` (`auto: true`) never block explicit `acquire` calls.
- **Persisted session reads (2.8):** `get_context` with `session_id` records `(path, chunk_ids, read_at)` into `Session.reads` and `Session.read_meta` in `snapshot.json`, backing `get_session_read_files` across process restarts.

## MCP Server, Tool Groups, and HTTP Transport

- **Unified catalog (`src/mcp/catalog.rs`, `src/mcp/signature.rs`):** Single Rust definition table generating the committed `tools_lite.json` (26 tools), `tools_standard.json` (44 tools), and `tools_full.json` (62 tools) schemas and argument bindings.
- **Tool groups (`src/mcp/groups.rs`):** Every tool belongs to one of 9 groups (`core`, `index`, `search`, `symbols`, `embeddings`, `notes`, `locks`, `messages`, `kv`). `STELE_TOOLS` / `STELE_DISABLE` override per-key lines in the first `agent-tools` fenced block of the project's `AGENTS.md`, falling back to `GEMINI.md` when `AGENTS.md` is absent (2.8). File changes trigger `notifications/tools/list_changed` live without restarting the server.
- **Transports:** `stele-context serve-mcp` (and the `stele-context-mcp` binary) serves newline-delimited JSON-RPC 2.0 on stdio; `stele-context serve` (`src/http_serve.rs`) serves local HTTP (`GET /health`, `GET /tools`, `POST /call`).
- **Performance guardrails (`src/bin/stele-bench/`):** CI enforces the fixed B1 speed floor (`bench/baseline/summary.json`) on Linux, macOS, and Windows and the D13 PR regression gate (`stele-bench gate`, 16 interleaved runs).
