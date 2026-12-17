# Stele Context: Agent Guide (`v2.8.0`)

Single-file reference for AI coding agents working **in** or **with** `stele-context`.

## Purpose & single-owner role in the IronAdamant suite

Stele Context is the suite's **local, persistent code index, hybrid retrieval engine (BM25 + HNSW), cross-file symbol graph, and cross-session read/search cache**. It ships as a single std-only Rust binary (`stele-context`, `stele-context-mcp`) with zero third-party crates, zero network access, and **no bundled embedding model** (optional Tier-2 summaries and 128-dim vectors are supplied by the calling agent).

- **Owns:** Code chunking, BM25/regex/hybrid search, symbol definitions/references/edges, bidirectional impact radius, co-consumer coupling, cached file retrieval (`get_context`), session read provenance, persisted search trail outcomes, and optional annotations/locks/KV.
- **Does NOT own:** Test impact selection or risk tiers (Chisel), per-file wiki health & dependency journals (Wikifier), multi-file step plans / sandboxed verification / failure capsules (Trammel), or cross-agent leases/messages when CoordinationHub is active.
- The product is the Rust 2.x binary (`--version` prints `stele-context 2.8.0`). The 1.x Python package on PyPI is frozen, unsupported, and not part of this repository.

## Module & file architecture map

| Path | Responsibility |
|---|---|
| `src/lib.rs`, `src/main.rs`, `src/bin/stele-context-mcp.rs` | Crate wiring; CLI (`stele-context`) and stdio MCP (`stele-context-mcp`) binaries |
| `src/cli.rs`, `src/doctor.rs` | CLI parsing/dispatch (`--human` for text; JSON by default), `ready --json`, `doctor` |
| `src/root.rs`, `src/walk.rs`, `src/gitignore.rs`, `src/config.rs` | Project root detection (`.git` / `.stele-context.toml`), `.git/info/exclude` registration, `git_readonly()` (`--no-optional-locks` + `GIT_OPTIONAL_LOCKS=0`), file walking |
| `src/engine/mod.rs`, `ops.rs`, `query.rs`, `vocab.rs` | Indexing, detection, hybrid `query`, vocabulary-grounded expansion (`vocab.rs`), search trail outcomes, bidirectional `impact_radius`, `coupling(mode="co_consumers")` |
| `src/engine/fresh.rs`, `overlay.rs`, `gitindex.rs`, `references.rs`, `migrate.rs` | Automatic HEAD + folder mtime/size freshness check, worktree in-memory overlay, `.git/index` reader, reference lookup & `named_in`, 1.5 SQLite migration |
| `src/chunk/` | Definition-aware chunking, neighbor merging, 128-dim deterministic signatures |
| `src/search/` | BM25 (`bm25.rs`, `bm25_cache.rs`), stemmer (`stem.rs`), HNSW (`hnsw.rs`, strict 128-dim finite validation) |
| `src/store/` | Native JSON + binary caches under `.stele-context/store/` (`snapshot.json`, `signatures.bin`, `bm25.bin`, `summary.json`, `job.json`), std-only zlib (`zlib.rs`) |
| `src/symbols/`, `src/lang/`, `src/syntax/` | Per-language extractors, Rust field/reference resolution (`rust_refs.rs`), cross-file edges (`edges.rs`), lossless scanners, incremental reparse |
| `src/media/` | Std-only PDF/image/audio/video metadata extractors |
| `src/mcp/` | Newline JSON-RPC stdio server (`mod.rs`), embedded catalogs (`tools_lite.json` 26, `tools_standard.json` 44, `tools_full.json` 62 in `catalog.rs`), `AGENTS.md`/`GEMINI.md` tool groups (`groups.rs`) |
| `src/locks.rs`, `src/http_serve.rs` | Cross-worktree advisory locks (`<git-common-dir>/stele-context/coordination.json`), local HTTP server |
| `src/bin/stele-bench/` | B1 fixed speed floor (`bench/baseline/summary.json`) and PR benchmark gate (not shipped in release) |
| `tests/doc_and_hygiene_parity.rs`, `tests/section2_evolution.rs`, `tests/no_python_reference.rs`, `tests/tool_groups.rs` | Automated regression guards for zero-deps, git lock hygiene, `#190` doc parity, Section 2 features, Python prohibition, and `agent-tools` switching |
| `parity/fixtures/`, `parity/goldens/` | Multi-language chunk/symbol/media golden fixtures checked by `cargo test` |

Additional reference docs: [docs/architecture.md](docs/architecture.md), [docs/philosophy.md](docs/philosophy.md), [docs/agent-workflow.md](docs/agent-workflow.md), [COMPLETE_PROJECT_DOCUMENTATION.md](COMPLETE_PROJECT_DOCUMENTATION.md).

## Hard invariants (never violate)

1. **Zero third-party crates:** `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` stay strictly empty. `Cargo.lock` must contain strictly 1 package (`stele-context`). Enforced by `cargo_manifest_and_lock_are_std_only`.
2. **Rust-only repository:** No workflow, test, benchmark, or script may install or spawn Python or reference deleted 1.x branches (`tests/no_python_reference.rs`). Python as an *indexed source language* stays supported.
3. **Zero-pollution read startup (`#153`):** Starting `serve-mcp` and running read-only lookups (`doctor`, `find_definition`, `query`, `stats`, `detect_changes`, `get_search_history`, `document_lock status`, etc.) on an untouched git repo without `.stele-context.toml` or an explicit storage directory (`STELE_CONTEXT_STORAGE_DIR` / `--storage-dir`) MUST create zero `.stele-context/` files, lockfiles, or `.git/stele-context/coordination.json`. Lookups answer `status: "not_indexed"` until explicit `index` or opt-in. Creating a repo-local store idempotently registers `.stele-context/` in `.git/info/exclude`.
4. **Read-only Git lock hygiene:** Every production `Command::new("git")` in `src/` MUST pass `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` (use `root::git_readonly()`). Enforced by `tests/doc_and_hygiene_parity.rs`.
5. **Doc & manifest parity (`#190`):** Enforced by `tests/doc_and_hygiene_parity.rs`:
   - `README.md` MUST match live `tools_lite.json` (`26`), `tools_standard.json` (`44`), and `tools_full.json` (`62`) counts and live `tools/list` byte sizes (`10,387` / `14,677` / `19,278`).
   - Every tool in `tools_full.json` MUST appear between `## Tool groups` and `## Choosing groups` in `README.md`.
   - `Cargo.toml`, `Cargo.lock`, `npm/stele-context/package.json`, and `server.json` MUST agree on the exact crate version (`2.8.0`).
   - `docs/architecture.md` MUST document the Rust 2.x native store and never mention retired 1.x Python/SQLite internals.
6. **JSON native store & mtime+size fast path:** Index state is JSON (`snapshot.json`) plus rebuildable caches (`signatures.bin`, `bm25.bin`). Unchanged files skip full reads via size+mtime.

## Section 2 (`v2.8.0`) features & schemas

- **Vocabulary-grounded query expansion (`#161`, `src/engine/vocab.rs`):** `query` expands natural-language / split-identifier terms strictly against verified symbol definitions in `snapshot.json`, returning `expanded_terms` and honoring `path_prefix`. Ungrounded queries never hallucinate synonyms and return plain zero-matches.
- **Persisted search trail outcomes (`#162`):** `get_search_history` accepts optional `pattern`, `outcome` (`"useful_hub"` | `"dead_end"` | `"corrected"`), and `note` to tag `State.search_log` rows in `snapshot.json`. `query` surfaces matching `prior_outcomes` and `trail_warning` (for exact `dead_end` trails). CLI equivalents: `stele-context search-history` and `stele-context session-reads`.
- **Persisted session read provenance:** `get_context` with `session_id` writes `Session.reads` and `Session.read_meta` to `snapshot.json` so `get_session_read_files` survives server restarts.
- **Bidirectional `impact_radius`:** Honors `direction` (`"dependents"`, `"dependencies"`, or `"both"`; CLI `--direction`) across `edge.source -> edge.target` and fails closed on invalid values. Accepts `symbol`, `document_path`, or `chunk_id`.
- **Real `coupling(mode="co_consumers")`:** Projects symbol `edges` (`consumer -> target`) onto shared downstream consumers with `shared_consumers`, `shared_consumer_count`, `jaccard`, and `exclude_symbols` filtering (alongside `mode="edges"`).
- **Strict 128-dim vector validation:** `bulk_store_embeddings`, `store_embedding`, and HNSW insert/search reject non-128-dim or non-finite (`NaN`/`Inf`) vectors cleanly.
- **`GEMINI.md` tool-group fallback:** `src/mcp/groups.rs` reads the first `agent-tools` block in `AGENTS.md`, falling back to `GEMINI.md` when `AGENTS.md` is absent; live-reloads mtime/size on every request (`notifications/tools/list_changed`).

## Operational contract (using Stele as an agent)

### Session vs project truth & orientation

- **Index + `.stele-context/`** = durable project memory across chats.
- **Sessions** = optional thread-local working sets (`Session.reads`, search history, KV).
- **Cold-start ritual (MCP lite default):** `doctor` → `query` (with `session_id`) → `agent_grep` / `find_definition` / `find_references` → `get_context` (`session_id`) → `get_search_history` / `get_session_read_files`.
- **`doctor`**: short summary (`state`: `ready`, `empty`, `building`, `missing`, `damaged`, plus `fix`); pass `full=true` for full health, search quality, token savings, and map preview.
- **`map`**: pass `compact=true` for bounded output, or `map path=<file>` for a single file's definitions with `start`/`end` lines.

### Retrieval discipline

- **Empty index & jobs (`2.6`):** Never answers from an empty index. First lookup on an opted-in empty store starts indexing source folders (waits up to `STELE_FIRST_INDEX_WAIT_SECONDS`, default 10 s), else returns `isError` with `status: "building"` and `job_id`. Call `job_status {job_id}` once (it blocks until done; do not poll). `index` blocks by default (`waitSeconds` returns early; `STELE_JOB_LIMIT_SECONDS` defaults to 6 hours).
- **Automatic freshness (`2.7`):** Read lookups check `.git/HEAD` and folder mtime/size first and refresh incrementally (`index_refreshed`). If a refresh exceeds the wait, it continues as a job (`status: "building"`, `index_behind`); if a refresh fails, `index_behind` appears first — do not treat "not found" as proof.
- **Worktrees (`2.4`):** Pass `worktree_root=<abs path>` (CLI `--worktree`, env `STELE_WORKTREE_ROOT`) on read tools to query main's index plus an in-memory diff overlay (`worktree`, `overlay_files`) without modifying main's store.
- **Compact by default (`2.2`):** `find_definition`, `search`, `index`, `map` return compact summaries; pass `full=true` (or `compact=false`) only when needed. `impact_radius(..., summary_mode=true, significance_threshold=0.1)` keeps blast radius bounded.
- **Symbols, fields & `named_in` (`2.3`–`2.5`):** Line numbers are file lines. `find_references` stays in the defining language (`all_languages=true` for all), covers Rust struct/enum fields (`field_access`, `struct_field`, `write: true`, `owner`; non-typed receivers are `name_only`), excludes `self_references` from `total`, and surfaces `named_in` + CamelCase `named_in.variants` for scripts/docs/strings. `find_definition` marks shadowed names with `definition_index`, `shadowed`, `shadow_count`.
- **Working tree & trust:** Pass `working_tree=true` on `query`, `search`, `search_text`, `agent_grep` to auto-index modified/untracked files before searching. Check `trust.cache_aligned_with_disk` / `staleness_hint` on `get_context`.
- **Tier 2 & chunk notes:** Lite exposes `bulk_store_summaries`, `llm_embed`, `enrichment_plan`; standard/full add `bulk_store_embeddings`, `bulk_store_chunk_agent_notes`, `stale_chunks` (prefer `threshold=0.5` for direct deps or `0.64` for transitive).
- **Locks:** `index` sets an auto lock (`"auto": true`) that never blocks `document_lock acquire`; explicit locks block other agents until release/expiry.

### MCP modes & choosing groups

- **Modes (`STELE_MCP_MODE`):** `lite` (default, 26 tools), `standard` (44 tools), `full` (62 tools, routing 18 legacy singleton names).
- **Groups:** `core` (always on), `index`, `search`, `symbols`, `embeddings`, `notes`, `locks`, `messages`, `kv`. See [README.md#tool-groups](README.md#tool-groups) for every tool.
- Configure per project in the first `agent-tools` block of `AGENTS.md` (or `GEMINI.md` fallback); env vars `STELE_TOOLS` / `STELE_DISABLE` override matching keys (env mistakes exit 2; file mistakes warn in `initialize`/`doctor` and are ignored):

````markdown
```agent-tools
# one agent works here; CoordinationHub owns leases
stele: disable locks, notes
```
````

| Group | Turn off when | Line |
|---|---|---|
| `locks` | Single agent, or CoordinationHub/Trammel/Chisel owns leases | `stele: disable locks` |
| `notes` | Trammel or Wikifier owns notes/handoffs | `stele: disable notes` |
| `messages` | CoordinationHub carries messages (standard/full) | `stele: disable messages` |
| `embeddings` | Keyword search only (no Tier-2 summaries/vectors) | `stele: disable embeddings` |
| `kv` | No session KV state needed (standard/full) | `stele: disable kv` |
| `symbols` | Non-code repo (docs/data only) | `stele: disable symbols` |

### CLI ↔ MCP map, `session_id` & envelopes

| CLI | MCP / engine |
|---|---|
| `detect` (`--scan-new` default true) | `detect_changes` |
| `search-text` / `agent-grep` / `query` | `search_text` / `agent_grep` / `query` |
| `find-definition` / `find-references` | `find_definition` / `find_references` |
| `impact-radius` / `coupling` | `impact_radius` / `coupling` |
| `search-history` / `session-reads` | `get_search_history` / `get_session_read_files` |
| `enrichment-plan` / `serve-mcp` / `ready --json` | `enrichment_plan` / MCP stdio / readiness check |

- **`session_id` roles (do not conflate):** search history + grep auto-index (`agent_grep`, `search_text`, `query`), read tracking (`get_context` → `get_session_read_files`), and working-tree/lock `agent_id`.
- **Envelopes:** HTTP `serve` returns `{"success", "result"}` or `{"error"}`. Stdio `serve-mcp` returns the bare tool result. Both are intentional; do not unify silently.
- **Mem-Harness (`MEM_HARNESS=1`):** Tool hints carry `MEM_HARNESS_TOOL_PREFIX`, omit standalone config advice, and never mention disabled tools.

## Build, lint, test & benchmark commands

```bash
cargo fmt --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
bash scripts/fetch_corpora.sh   # optional: populates parity/.cache for rich/flask round-trip tests
./target/release/stele-bench floor --binary ./target/release/stele-context --group b1 --runs 10 --check-floor
```

### Adding a language

1. Register the extension in `src/walk.rs` (`CODE_EXTENSIONS` / `TEXT_EXTENSIONS`) and chunk patterns in `src/chunk/patterns.rs` if needed.
2. Emit definitions/references/containers in `src/symbols/`, add a fixture under `parity/fixtures/`, and update `parity/goldens/fixtures.json` deliberately with a `CHANGELOG.md` note.
3. Custom grammars in `src/lang/` must losslessly round-trip original bytes.
4. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.

## Safety & gotcha notes

- Never put a bare top-level ```` ```agent-tools ```` block in this repo's `AGENTS.md` unless you intend to disable Stele tools inside this repo; wrap documentation examples inside 4-backtick ```` ```markdown ```` fences.
- Do not modify `bench/baseline/summary.json` (fixed historical speed floor) or reference deleted 1.x branches in docs.
- On Windows, stored paths normalize `/` vs `\` during folder drops and `path_prefix` slicing — preserve cross-platform separator handling when touching `src/walk.rs`, `src/engine/fresh.rs`, or `src/engine/query.rs`.
- Release process lives in [docs/release-2.0.md](docs/release-2.0.md); never tag or publish from a task branch.
