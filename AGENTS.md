# Stele Context: agent guide

Stele is a **local, persistent index** of your project: chunks, hybrid search (HNSW + BM25), symbol graph, and optional **Tier 2** semantics **you** supply (summaries or vectors). It does **not** bundle an embedding model.

The product is the Rust 2.x binary. The 1.x Python package still on PyPI is frozen, unsupported and not part of this repository.

## Read first

- [docs/philosophy.md](docs/philosophy.md) — why zero core deps, Tier 1 vs Tier 2, cross-session use.
- [docs/agent-workflow.md](docs/agent-workflow.md) — index → enrich → retrieve, tool choice, Tier 2 bootstrap.

## Session vs project truth

- **Index + `.stele-context/`** = durable **project** memory (survives chats).
- **Sessions** = optional **thread-local** working sets (attached chunks, KV). Do not rely on sessions alone for facts that must survive the next session — **index and re-use the project cache**.

## Orientation (start here)

1. **`doctor`**: state (`ready`, `empty`, `building`, `missing`, `damaged`), a one-line summary and the fix, in a few lines (2.6). An index behind HEAD is `ready` and says the next lookup refreshes it (2.7). In a worktree it reports the main index the lookups use, with `worktree`. `doctor full=true` is the whole report: storage, `index_health`, `db_health`, `search_quality`, `next_steps`, `token_savings`, `enrichment_preview`, env issues, compact map preview.
2. **`map`** — use `compact=true` for bounded token use.
3. **`query`** — **universal entry point** for broad questions. It auto-enables `working_tree` when you pass `session_id` on a dirty repo, and auto-restricts `path_prefix` on large projects unless you ask globally.

Cold-start ritual (all on **MCP lite** by default):  
`doctor` → `query` (`session_id`) → `agent_grep` / `find_*` → `get_context` → `get_search_history` / `get_session_read_files` as needed.

## Retrieval discipline

- **When Stele beats grep (2.4).** `find_definition` for "where is X defined" (definition rows only, `macro_rules!` and `pub(crate) fn` included); `find_references` for "who uses X" / "is X dead" (definition first, every code line that names X, a verdict); `impact_radius` for what a change breaks; `search` puts the defining chunk first. Grep for text in strings or comments.
- **Fields and named_in (2.5).** `find_references` covers Rust struct and enum-variant fields: the definition (kind `field`, `owner`), reads and writes (`field_access`, `struct_field`, `write: true`), grouped by the type where the line names it (`self.x` in `impl T`, `T { x }`); other receivers are `name_only` (no type inference; macro-generated fields are not seen). `owner=T` keeps one type; field and mention rows cap at 50 (`full=true` for all). `find_references` and `impact_radius` add `named_in`: other-language files (scripts, docs) and string literals that name the symbol, which the compiler never sees. Skipped for short or plain-word names (`named_in=true` scans anyway).
- **Worktrees (2.4).** In a git worktree, pass `worktree_root=<absolute path>` to read tools (CLI `--worktree`): main index plus an overlay of the files that differ, re-checked every call. Replies add `worktree` and `overlay_files`.
- **Never a stale answer in silence (2.7).** Every lookup compares the index with git's HEAD and each indexed file's size and mtime first. After a commit, checkout or edit it re-indexes what changed before it answers and says so in `index_refreshed`; a refresh longer than 10 s answers `status: "building"` with a `job_id` and `index_behind`. A reply with `index_behind` first came from an index that could not be refreshed: do not read its "not found" as proof; run its `fix`. No manual re-index after commits is needed.
- **Empty index, jobs, outline (2.6).** An empty index is never answered from: the first lookup starts indexing the source folders and answers within 10 s, or returns `isError` with `status: "building"` and a `job_id`; call `job_status job_id=...` once (it waits until the job ends), then ask again. A path outside the index is reported with the `index` call that adds it. `index` blocks until done by default; `waitSeconds` returns early with a `job_id`. `map path=<file>` lists that file's definitions with `start`/`end` lines: read those lines, not the whole file. `STELE_WORKTREE_ROOT` sets the worktree once for a session. Behind Mem-Harness, hints carry `MEM_HARNESS_TOOL_PREFIX` and never name a switched-off tool.

- **Start with `query`** for any broad natural-language question; it merges semantic search, symbol graph, and text grep into one result list.
- **Compact by default (2.2).** Tools that can run long answer briefly: `find_definition` gives the `signature` line and a short `preview` (pass `full=true` for the chunk text), `search` returns previews (`compact=false` for text), `index` reports counts, `map` lists the 50 largest documents. Ask for more only when you need it.
- **Symbols** (`find_definition`, `find_references`) for identifiers and imports. Line numbers are file lines (2.3). `find_references` stays in the language the symbol is defined in; pass `all_languages=true` for every language. Rust references include grouped `use` imports, `crate::a::B` paths and type names. `find_definition` annotates shadowed symbols with `definition_index`, `shadowed`, and `shadow_count`.
- **Locks.** `index` marks the files it touched with an index-time lock (`"auto": true` in `status`). It never blocks `document_lock acquire`, yours or another agent's; an explicit lock does block other agents until it is released or expires.
- **`agent_grep` / `search_text`** for exhaustive or regex proof. Both accept **`session_id`** — they auto-index files with matches and record search history, so **`get_search_history`** tells you what you already searched. Both also accept **`working_tree=true`** to auto-index modified/untracked files before searching.
- **`search`** for exploration; use **`compact`**, **`max_result_tokens**`, or **`return_response_meta`** to cap context. Also supports **`working_tree=true`**. Results now include **`source`** (`hnsw`, `bm25`, `symbol_boost`) and **`tier2_present`** so you can see why a result ranked where it did.
- **`query`** supports **`working_tree=true`**, vocabulary-grounded symbol expansion against verified identifiers in `snapshot.json` (`expanded_terms`, zero hallucinated synonyms), prior search outcome surfacing (`prior_outcomes` / `trail_warning`), sub-search error reporting in `errors`, and smart defaults (auto `working_tree`, auto `path_prefix` on large projects). Tag search trails via `get_search_history` (`outcome`: `useful_hub` / `dead_end` / `corrected`, optional `note`) so later scouts skip exhausted trails.
- **`impact_radius`** / **`coupling`** — `impact_radius` honors `direction` (`dependents`, `dependencies`, `both`) across symbol edges and accepts `symbol`, `document_path`, or `chunk_id`. `coupling` supports `mode="edges"` and `mode="co_consumers"` (real shared downstream consumer projection over symbol edges, plus `exclude_symbols`).
- **`get_context`** returns **trust** hints (mtime vs index, staleness) and optional **`agent_notes`** per chunk. Pass **`session_id`** to persist read provenance in `snapshot.json` (`Session.reads`) so **`get_session_read_files`** survives server restarts.
- **Zero-pollution startup (2.8):** `serve-mcp` and read-only lookups on an untouched git repo without `.stele-context.toml` create zero `.stele-context/` files or lockfiles until explicit `index` (or opt-in), and auto-register `.stele-context/` in `.git/info/exclude`. All read-only `git` calls pass `--no-optional-locks`.

## Tier 2 and chunk notes

- **Tier 2 (lite):** `index` with `summaries`, **`bulk_store_summaries`**, **`llm_embed`**, **`enrichment_plan`** — improves hybrid search.
- **Tier 2 (standard/full only):** `bulk_store_embeddings` — not on default lite MCP mode; set `STELE_MCP_MODE=standard` (or use the CLI).
- **Chunk notes (standard/full only):** `bulk_store_chunk_agent_notes` — JSON or text tied to a `chunk_id` (facts, invariants). Shown in `get_context`; not a substitute for summaries for search vectors.

## Trust

If **`trust.cache_aligned_with_disk`** is false or **`staleness_hint`** is true, treat cached text as potentially stale and prefer **`detect_changes`** + re-index for files you edit.

## Working tree

Use **`working_tree=true`** on `agent_grep`, `search_text`, `search`, and `query` to automatically index modified and untracked files from the git working tree before searching. This closes the gap between your editor and the index without a separate `index` call.

## Staleness calibration

`stale_chunks` defaults to `threshold=0.3`. On active codebases this can produce hundreds of warnings. Use **`threshold=0.5`** for direct-dependency changes only, or **`threshold=0.64`** for transitive changes. You can also pass **`max_age_seconds=86400`** to ignore ancient transitive staleness.

**MCP mode note:** `stale_chunks` is **not** on default **lite** mode — use `STELE_MCP_MODE=standard` (or full), or call the CLI. Lite still covers day-to-day ritual via `doctor` / `detect_changes` / `get_context` trust hints.

## Scope (zero-dep core)

The **stdlib-only** engine is in a **reasonable stopping place** for hybrid retrieval, symbol tools, and agent-oriented bounds: further gains on "semantic" quality without a bundled model are diminishing; optional **Tier 2** (your summaries/embeddings) remains the supported path for higher intent alignment. **`path_prefix`** on **`map`** / **`search`** reduces cross-tree noise; **`impact_radius(..., summary_mode=true, significance_threshold=0.1)`** keeps blast-radius output small and noise-free. See **STABILITY.md** and [CHANGELOG](CHANGELOG.md) for latest.

## MCP Modes

- **Lite** (**default**, recommended): high-leverage tools (`doctor`, `query`, `agent_grep`, symbols, cache, `enrichment_plan`, `bulk_store_summaries`, session provenance, …) plus modality utils when enabled. Prefer qualitative “high-leverage subset” over hard-coded tool counts.
- **Standard** (`STELE_MCP_MODE=standard`): broader surface with history, batch, sessions, `stale_chunks`, `bulk_store_embeddings`, chunk notes, …
- **Full** (`STELE_MCP_MODE=full`): restores deprecated singleton tool **names** for backward compatibility (prefer unified `annotations` / `document_lock` / bulk Tier-2 tools).

Cold-start ritual: `doctor` → `query` (with `session_id`) → `agent_grep` / `find_*` → `get_context`. First-run CLI: `stele-context init .`.

## Choosing groups

An agent sets Stele's groups for a project with `stele:` lines in the first `agent-tools` fenced block of the project's `AGENTS.md` (or `GEMINI.md` fallback when `AGENTS.md` is absent, resolved in the project root: the directory with `.git` or `.stele-context.toml`, else the server's working directory):

````markdown
```agent-tools
# one agent works here; CoordinationHub owns leases
stele: disable locks, notes
```
````

Groups: `core` (always on: doctor, map, get_context, ...), `index`, `search`, `symbols`, `embeddings`, `notes`, `locks`, `messages`, `kv`. The README's [Tool groups](README.md#tool-groups) table lists every tool. Turn a group off when something else does its job:

| Group | Turn it off when | Line |
|---|---|---|
| `locks` | one agent works on the project, or CoordinationHub, Trammel or Chisel coordinates the agents | `stele: disable locks` |
| `notes` | Trammel or Wikifier keeps the notes and handoffs | `stele: disable notes` |
| `messages` | CoordinationHub carries agent messages (standard/full only) | `stele: disable messages` |
| `embeddings` | no agent writes Tier-2 summaries or vectors; keyword search is enough | `stele: disable embeddings` |
| `kv` | you never save or restore session state (standard/full only) | `stele: disable kv` |
| `symbols` | the project has no code (docs, data) | `stele: disable symbols` |
| `index`, `search` | keep on: they are the cache and the lookups | |

To keep only a few groups instead, list them: `stele: tools search, symbols` (`core` stays on). Lists take commas or spaces, and `#` starts a comment. Stele reads only its own lines, so other tools' lines can share the block.

Stele checks `AGENTS.md` (and `GEMINI.md` fallback) size and mtime on every request. When an edit changes the tool list it sends `notifications/tools/list_changed` and the client refetches the list; no restart. A line with an unknown name, or one that tries to switch off `core`, is ignored and reported as a warning in the `initialize` instructions and `doctor`. An env var beats the matching line: `STELE_TOOLS` replaces `stele: tools`, `STELE_DISABLE` replaces `stele: disable`.

## CLI ↔ MCP name map

| CLI | MCP / engine |
|-----|----------------|
| `detect` (`--scan-new` default **true**) | `detect_changes` (`scan_new` default true; `session_id` default `"default"`) |
| `search-text` | `search_text` |
| `agent-grep` | `agent_grep` |
| `query` | `query` |
| `find-definition` / `find-references` | `find_definition` / `find_references` |
| `impact-radius` / `coupling` | `impact_radius` / `coupling` |
| `enrichment-plan` | `enrichment_plan` |
| `serve-mcp` | MCP stdio server |

## `session_id` meanings (do not conflate)

| Use | Tools | Effect |
|-----|-------|--------|
| Search history + grep auto-index | `agent_grep`, `search_text`, `query` (grep branch) | `record_search`; may index match files |
| Read tracking | `get_context` | Records fully-read files for `get_session_read_files` |
| Working-tree / locks agent_id | `working_tree=true`, index writes | Passed as `agent_id` for index/lock attribution |

## Auto-index surfaces

| Trigger | When | What indexes |
|---------|------|----------------|
| `session_id` on `agent_grep` / `search_text` | After search | Documents with matches |
| `working_tree=true` | Before search | Git modified + untracked |
| `query` + `session_id` + dirty tree | Before search (auto) | Same as working_tree; see `applied_defaults` in response |
| `detect_changes` / `index` | Explicit | Paths / scan_new new files |

## HTTP vs stdio envelopes

HTTP returns `{"success", "result"}` or `{"error"}`. Stdio MCP returns the **bare** tool result. Both are intentional; do not unify silently.

## Rust crate

`[dependencies]` stays empty. Release steps, tag names, and secrets are in [docs/release-2.0.md](docs/release-2.0.md).

```bash
cargo test
cargo build --release
bash scripts/fetch_corpora.sh
./target/release/stele-bench floor \
  --binary target/release/stele-context --group b1 --runs 10 --check-floor
```

`stele-context` prints JSON by default (`--human` for text). `--version` prints `stele-context 2.8.0`. `stele-context serve-mcp` speaks newline JSON-RPC. Lite lists 26 tools, standard 44, full 62. `stele-context ready --json` prints one line: is the index ready, and the fix (2.6). Full mode runs the 18 old singleton names by routing them to the current tools.

Fixture goldens live in `parity/goldens/`. `cargo test` checks chunks and symbols against `fixtures.json`. `bash scripts/fetch_corpora.sh` fills `parity/.cache` so the rich 13.9.4 and flask 3.1.0 round-trip tests run. No test, benchmark or CI step installs or starts Python; `tests/no_python_reference.rs` fails if one does. Speed has two gates: the B1 fixed speed floor (`bench/baseline/summary.json`, recorded once and never re-measured) on every OS, and `benchmark-gate`, which fails a pull request that is slower than its base. `bench/rust-b1.json` is a recorded Rust run.

### Adding a language

1. Add the extension to `src/walk.rs` (`CODE_EXTENSIONS` or `TEXT_EXTENSIONS`) and to `src/chunk/patterns.rs` if chunk boundaries are not the JavaScript pattern.
2. Teach `src/symbols/` to emit names, kinds, roles, lines, and containers in the shape the existing extractors use. Add a fixture under `parity/fixtures/` and its expected rows to `parity/goldens/fixtures.json` on purpose, with the reason in the CHANGELOG.
3. The shared scanner in `src/lang/scan.rs` already round-trips other extensions. A dedicated grammar replaces that scanner only when it still renders the original bytes, including the corpus cache.
4. Re-run `cargo test`.
