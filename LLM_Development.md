# LLM Development Log

Chronological record of development activity on Stele Context, maintained for LLM agent context.

**Currency:** This file is a **historical journal**. For current product truth use [AGENTS.md](AGENTS.md), [CHANGELOG.md](CHANGELOG.md), and [STABILITY.md](STABILITY.md). Do not treat frozen test counts in older entries as live CI truth.

## 2026-12-25 - Meta-Review #2 fixes (`MR2-L-5`, `MR2-S-15`, `MR2-S-17`)

- **`MR2-L-5` (`src/mcp/redact.rs`, `src/engine/{query,ops,references,python_mentions,mod}.rs`, `src/mcp/compact.rs`):** Added `redact_preview` and applied `redact_secrets` on FULL chunk/content/excerpt/annotation/reference-line text BEFORE preview slicing (400/300/200/120/100 chars) and before `text_search` match extraction so secrets straddling preview boundaries never leak half-truncated.
- **`MR2-S-15` (`src/git_autocrlf.rs`):** Stripped leading UTF-8 BOM (`\u{FEFF}`), supported bare boolean `autocrlf` / `worktreeConfig` keys, and checked main-worktree `<git_dir>/config.worktree` when `extensions.worktreeConfig = true`.
- **`MR2-S-17` (`tests/qa_pass1_fixes.rs`, `tests/mr2_regressions.rs`):** Compacted `tests/qa_pass1_fixes.rs` strictly `<500` exec LOC (0 test loss) and added `tests/mr2_regressions.rs`.

## 2026-12-25 - Velum v0.3.4 embedded subset sync

- **Velum v0.3.4 embedded subset (`src/velum/`, `tests/velum_copy.rs`):** Synced verbatim `compact.rs` (`f921bdfe...`, `C1-E2E-1` recursive/proportional compaction), `crypto.rs`, `health.rs`, `json.rs`, `json_parse.rs`, and `root.rs` (`c9138164...`, `C1-RT-14`/`C1-CB-2` unconditional Windows drive-relative and OS system-root refusal) from verified `Velum v0.3.4` (`9d050961...`), bumped `LastWriteTime` on all 6 copied `.rs` files, updated pinned hashes in `tests/velum_copy.rs`, and verified `velum embed-check src/velum` (`release=0.3.4 kind=subset files=7 stamp=6cc39c62a17f1eaa05ed6e6eaf7080139ef9aaa8aac95efdc2105d068d6ac953`), `fmt`, `clippy -D warnings`, `cargo test --locked -j 2 -- --test-threads=4` (**269/269 PASS**), release build, and `cargo install --path . --locked --force -j 2` SHA-256 parity (`stele-context.exe` `5EFA505A...`, `stele-context-mcp.exe` `032C665E...`, `stele-bench.exe` `D4F020EC...`).

## 2026-12-25 - Velum v0.3.3 embedded subset sync

- **Velum v0.3.3 embedded subset (`src/velum/`, `tests/velum_copy.rs`):** Synced verbatim `compact.rs`, `crypto.rs`, `health.rs`, `json.rs`, `json_parse.rs`, and `root.rs` (`efe3c0ed...`, exposing `pub fn is_windows_device_path`) from verified `Velum v0.3.3` (`3e027c8e...`), bumped mtimes on all 6 copied `.rs` files, updated pinned hash in `tests/velum_copy.rs`, and verified `velum embed-check src/velum` (`release=0.3.3 kind=subset files=7 stamp=ccdf547a9e65e4b3e4983b1d588e2d4c55f8b5333a3661626d508b0163925c08`).

## 2026-12-25 - Pass #2 Adversarial QA hardening (`SC-P2-1`..`SC-P2-13`)

- **`SC-P2-1` [P0] (`src/media/inflate.rs`):** Bounds-checked `DIST_BASE`/`DIST_EXTRA`/`LEN_BASE`/`LEN_EXTRA`/`lengths.get_mut` and enforced hard `MAX_INFLATE_BYTES = 16 MiB` inside `stored()` and `huffman_block()` to stop OOB panics (`exit 101`) and PDF zlib decompression bombs.
- **`SC-P2-2` [P0] (`src/config.rs`, `src/pyre/{mod,eval}.rs`, `src/symbols/rust_cfg.rs`, `src/diff_constants_eval.rs`):** Threaded recursion depth caps (`64`–`128`) across config TOML arrays, `pyre` regex parser/evaluator (split `eval.rs` with iterative non-repeat concat), `#[cfg(...)]` predicate extraction, and `diff-constants` expression evaluation, eliminating all 4 stack overflows (`0xC00000FD`).
- **`SC-P2-3` [P0] (`src/root.rs`, `src/root_guards.rs`, `src/engine/{mod,query}.rs`):** Confined `.stele-context.toml` `storage_dir` strictly inside `project_root` (blocking outside/absolute paths, traversal, `.git`/`.sigillum`, trailing dots/spaces, DOS devices, ADS, and symlinks/junctions across every path segment) and strictly validated `save_kv_state` `session_id` / `chunk_id` filename tokens.
- **`SC-P2-4` [P0] (`src/engine/ops.rs`):** Hardened `stale_pycache` and `clean_bytecache` to reject symlinks/NTFS junctions, enforce canonical root containment, track visited directories, and cap recursion depth at `64`.
- **`SC-P2-5` [P0] (`src/search/bm25_cache.rs`, `src/engine/gitindex.rs`):** Validated header counts against remaining bytes, capped pre-allocations at `65_536`, and used checked offset/varint math to eliminate OOM aborts (`0xC0000409`) on corrupt `bm25.bin` and `.git/index`.
- **`SC-P2-6` [P1] (`src/mcp/fence.rs`, `src/mcp/mod.rs`, `src/mcp/groups.rs`):** Added JSON-safe `<stored-data>` fencing and prompt-sentinel defanging (`<system>`, `<instructions>`, `<untrusted_source`, invisible-char splits) across repo-sourced MCP read tools, and sanitized/capped `AGENTS.md`/`GEMINI.md` warning tokens in `initialize.instructions` and `doctor` (leaving `src/velum/` cleanly pinned at `0.3.2`).
- **`SC-P2-7` [P1] (`src/warm.rs`, `src/doctor.rs`, `src/doctor_store.rs`, `src/store/mod.rs`, `src/cli.rs`, `src/engine/{mod,fresh}.rs`, `src/mcp/mod.rs`):** Returned exit `1` on `ready` and `doctor` (`ok: false`, `corrupt_store`) for corrupt snapshots, guarded `Store::save` against overwriting corrupt stores, and failed closed on CLI/MCP read/query/warm/index commands unless explicit `--force` (`warm --force` / `index --force`).
- **`SC-P2-8` [P1] (`src/readiness.rs`):** Replaced byte slicing in `readiness::short` with UTF-8 char-boundary-safe `char_indices().nth(8)`.
- **`SC-P2-9` [P1] (`src/engine/overlay.rs`, `src/root_guards.rs`, `src/walk.rs`):** Validated `worktree_root` via `velum::root::validate_root_path` and rejected non-git outside directories; blocked NTFS-normalized `.git`/`.sigillum` segments in `validate_path_within_root` and `SKIP_DIRS`.
- **`SC-P2-10` [P1] (`src/http_serve.rs`):** Wired `groups::Surface` (`STELE_TOOLS`/`STELE_DISABLE`/`AGENTS.md`) into HTTP `/call` (`403 Forbidden`) and `/tools`, validated `Content-Length` with checked arithmetic and `2 MiB` ceiling (`413`/`400`), and removed `Access-Control-Allow-Origin: *`.
- **`SC-P2-11` [P1] (`src/cli.rs`):** Added `dispatch_mcp_args` for `stele-context-mcp` (`--help`/`-h` -> 0, `--version`/`-V` -> 0, unknown args -> 2) so it never blocks on stdin.
- **`SC-P2-12` [P2] (`src/diff_constants.rs`, `src/diff_constants_c.rs`, `src/diff_constants_eval.rs`, `src/diff_constants_scan.rs`):** Stripped C++ raw strings `R"d(...)d"`, supported case-insensitive `LLU`/`LU` suffixes, C logical NOT `!0 == 1`, `u128::MAX` literals (`NormalizedValue::UInt`), Rust `as <int>` char-literal casts, and literal-aware enum comma splitting.
- **`SC-P2-13` [P2] (`src/json.rs`, `src/json_py.rs`, `src/root.rs`, `src/engine/query.rs`):** Decoded RFC 8259 UTF-16 surrogate pairs in `json.rs`, stripped inherited `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`/`GIT_COMMON_DIR`/`GIT_OBJECT_DIRECTORY`/`GIT_ALTERNATE_OBJECT_DIRECTORIES` in `git_readonly()`, and used saturating arithmetic for `agent-grep --context-lines`.

## 2026-12-25 - Meta-Adversarial Review #1 hardening (`MR1-5`, `MR1-7`, `MR1-28`) & Velum v0.3.2 sync

- **Velum v0.3.2 embedded subset (`src/velum/root.rs`, `tests/velum_copy.rs`):** Synced verbatim `root.rs` (`81e11deb...`) from `Velum v0.3.2` (canonical/CWD filesystem-root checks + `CONIN$`/`CONOUT$`/`CLOCK$` device refusal), verified by `velum embed-check src/velum` (`release=0.3.2 kind=subset`).

- **`MR1-5` (`src/json.rs`):** Enforced `MAX_JSON_DEPTH = 128` in `Parser::array` / `Parser::object` to eliminate stack overflow on deeply nested JSON (`"[".repeat(20_000)` / `"{".repeat(20_000)`).
- **`MR1-7` (`src/mcp/roots.rs`, `src/mcp/mod.rs`):** Replaced unbounded `read_until` with bounded `read_bounded_line` (`MAX_MCP_LINE_BYTES = 4 MiB`, draining overflow safely in constant memory and emitting JSON-RPC `-32600`), and emitted `-32600` on non-object JSON/batches (`[1,2,3]`, `42`) instead of silently dropping them.
- **`MR1-28` (`src/warm.rs`, `src/root.rs`, `src/engine/progress.rs`, `tests/mr1_fixes.rs`):** Used Windows `CREATE_NO_WINDOW` (`0x0800_0000`) alone (dropping mutually exclusive `DETACHED_PROCESS`) + `Stdio::null()` on detached warm workers and `CREATE_NO_WINDOW` on `git_readonly()`, plus bounded `wait_ms` clamping and `checked_add` on `Progress` deadlines.

## 2026-12-25 - Velum v0.3.1 embedded subset sync

- **Velum v0.3.1 embedded subset (`src/velum/`, `tests/velum_copy.rs`):** Synced verbatim `compact.rs`, `crypto.rs`, `health.rs`, `json.rs`, `json_parse.rs`, and `root.rs` from `Velum v0.3.1` (notably unconditional `\\?\CON` / Windows reserved device refusal in `root.rs`); updated pinned `root.rs` hash in `tests/velum_copy.rs` and verified by `velum embed-check src/velum` (`release=0.3.1 kind=subset`).

## 2026-12-25 - 2.9.0 evolution: Velum v0.3.0 subset, P0 Bugs 1-4, Rust-native precision, warm query cache, and `diff-constants`

- **Velum v0.3.0 embedded subset (`src/velum/`, `tests/velum_copy.rs`):** Synced verbatim `compact.rs`, `crypto.rs`, `health.rs`, `json.rs`, `json_parse.rs`, and `root.rs` from `Velum v0.3.0`; verified by `velum embed-check src/velum` (`release=0.3.0 kind=subset`).
- **P0 Bug 1 — Dynamic git-root & `$HOME` refusal (`src/root.rs`, `src/mcp/roots.rs`, `src/mcp/mod.rs`, `src/cli.rs`):** Added per-call `project_root` & `allow_home_root` across MCP tools and CLI commands (`--project-root`, `--allow-home-root`), backed by `velum::root` (hard-refusing `$HOME` and filesystem roots unless explicitly overridden) and a dynamic multi-repo `RootPool` caching warm `Engine` instances per canonical git root.
- **P0 Bug 2 — Fast async `--warm`, bounded `wait_ms`, and non-error `"indexing"` (`src/warm.rs`, `src/mcp/mod.rs`, `src/mcp/roots.rs`):** Added CLI `warm` / `--warm` (with `--background` detached launch and bounded `--wait-ms`), defaulted MCP lookup wait budget to `5000 ms` with per-call `wait_ms`, and replaced `isError: true` cold-start `"building"` errors with structured non-error JSON (`status: "indexing"`, `health: "INDEXING"`, `job_id`, `progress`).
- **P0 Bugs 3 & 4 — Compact default (`<= 3.5 KB`) & honest 5-state health (`src/mcp/compact.rs`, `src/mcp/roots.rs`, `src/readiness.rs`, `src/doctor.rs`):** Enforced compact-by-default MCP payloads via `velum::compact::shape_json_object` with opt-in `verbose: true` / `full: true`, and emitted canonical 5-state `health` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) alongside existing fields in `ready --json` and `doctor`.
- **P2 Rust-native precision & warm query cache (`src/symbols/rust_precision.rs`, `src/engine/query_cache.rs`, `src/store/mod.rs`, `src/engine/{mod,query,references}.rs`):** Stripped comments/strings before base Rust extraction so comments/literals never leak as symbols; distinguished real definitions (`fn`, `struct`, `enum`, `trait`, `type`, `const`, `static`) vs `trait_impl` (`impl Trait for Type`) vs `inherent_impl` (`impl Type`); propagated file-level `#[cfg(test)]` (`cfg_test: true`) and platform `#[cfg(...)]` gates (`cfg_gates: [...]`) across chunk boundaries with `include_tests`, `cfg_gate`, and `kind_filter` query filters; added generation-keyed `QueryCache` (`O(1)` symbol/chunk/edge lookups) so warm queries avoid snapshot re-parsing and run well under `<200 ms`.
- **Idea 1.6 constant bijection (`src/diff_constants.rs`, `src/cli.rs`):** Added `stele-context diff-constants --ref <path> --target <path> --json` comparing Rust and C/C++ constants/macros/enums with expression evaluation and failing closed (exit 1) on drift.

## 2026-11-15 - public docs and the npm launcher

- Removed an unannounced project name from the changelog, docs, comments and test fixtures. Example paths are generic. Version history and measured numbers stay.
- README `tools/list` sizes match the current lite, standard and full responses (9,982, 13,982 and 18,367 bytes with everything on).
- `npm/stele-context/package.json` is `private`. No workflow publishes it. Install stays GitHub release binaries and `pip install stele-context` for 1.5.x.

## 2026-12-14 - 2.8.0: grounded query expansion, graph/vector fixes, zero-pollution startup, doc parity

- `src/engine/vocab.rs` & `src/store/mod.rs`: vocabulary-grounded query expansion strictly over verified `snapshot.json` symbols (`expanded_terms`, zero hallucinated synonyms) and persisted `SearchRow.outcome` (`useful_hub` / `dead_end` / `corrected`) + `outcome_note` exposed via `get_search_history` and surfaced on `query` (`prior_outcomes`, `trail_warning`).
- `src/engine/query.rs` & `src/mcp/mod.rs`: `impact_radius` honors `direction` (`dependents` / `dependencies` / `both`); `coupling(mode="co_consumers")` projects real shared downstream consumers over `edges` with `exclude_symbols` support; `get_context` persists `Session.reads` + `Session.read_meta` backing `get_session_read_files` across restarts.
- `src/search/mod.rs`, `src/search/hnsw.rs`, `src/engine/ops.rs`: strict 128-dim finite vector validation (`VECTOR_DIM = 128`) on `bulk_store_embeddings`, `store_embedding`, and HNSW insert/search.
- `src/mcp/mod.rs`, `src/cli.rs`, `src/store/mod.rs`, `src/locks.rs`, `src/root.rs`: deferred on-disk store open on untouched repos (`serve-mcp` + read calls create zero `.stele-context/` or `.git/stele-context/` files/dirs until explicit write/opt-in), idempotent `.git/info/exclude` registration (`ensure_git_exclude`), and `--no-optional-locks` + `GIT_OPTIONAL_LOCKS=0` via `git_readonly()` on all read-only git calls.
- `src/mcp/groups.rs`: dynamic `AGENTS.md` -> `GEMINI.md` fallback with accurate file labels and live `refresh()` support.
- `README.md` & `docs/architecture.md`: updated live tool counts (`26/44/62`) and `tools/list` byte sizes (`10,290/14,580/19,181`), retired legacy 1.x Python/SQLite notes in `docs/architecture.md`, and added doc-parity + git-lock hygiene tests.
- Adversarial hardening (`2.8.0`): synced `npm/stele-context/package.json` (`2.8.0`) with automated `Cargo.toml`/`npm`/`server.json` manifest parity check (`tests/doc_and_hygiene_parity.rs`), guarded CLI `detect` and MCP `detect_changes` on unindexed repos to return a read-only unindexed report (`indexed: false`) creating zero `.stele-context/` or `.git/stele-context/` files and leaving `.git/info/exclude` untouched, and failed closed (`EXIT_USAGE` / `EXIT_ERROR`, `"ok": false`) on invalid CLI `impact-radius --direction` values and error-only graph replies.

## 2026-12-11 - 2.7.0: no stale answer in silence

- `src/engine/fresh.rs`: `Engine::drift` (HEAD against `indexed_head`; one `read_dir` per folder with indexed files, compared by size and mtime, new files of an indexed kind) and `Engine::refresh` (the indexed roots after a HEAD move, else the changed files and the folders with new ones; a `Progress` with the lookup's wait as its time limit). New files a walk leaves out (ignored) are remembered in `Engine::not_indexed` for the process.
- `src/mcp/mod.rs`: `prepare_lookup` returns `Prepared` (`index_built`, `index_refreshed`, `index_behind`); `refresh_before_lookup` starts an index job for an unfinished refresh and answers "building" with `index_behind`. `src/cli.rs` refreshes before `LOOKUP_COMMANDS` and uses `overlay::auto_worktree` for read commands in a worktree.
- `src/readiness.rs`: no `stale` state; `of_worktree` for a linked worktree. `doctor` (MCP short, CLI report) reads the main index in a worktree.
- `drop_unseen` and `index_if_unchanged` compare folder prefixes with `/` on both sides (`folder_prefixes`, `under_any`); `index` records `indexed_head` only when its paths cover every indexed root (`covers_roots`).

## 2026-11-29 - 2.6.1: no Python anywhere

- Owner decision: the 1.x Python package is not used as a reference any more. CI no longer installs `stele-context==1.5.2` or PyMuPDF; `stele-bench versus`, `tests/mcp_parity.rs`, `src/engine/parity_test.rs`, `src/oracle.rs` and the unit tests that started Python are gone.
- The recorded goldens (`parity/goldens/fixtures.json`, `media.json`) and the fixed speed floor (`bench/baseline/summary.json`) stay; no Python runs to check them.
- `tests/no_python_reference.rs` fails if Python or the 1.x package comes back.

## 2026-11-29 - 2.6.0: an empty index, jobs, ready

- `src/mcp/jobs.rs`: one index job at a time, a thread with its own `Engine` on the same storage. The server's engine releases the store while it waits (`Jobs::wait`), and takes it back only after the job ended: taking it while the job holds it waits for the whole build. `busy_answer` answers "building" for every store tool while a job (or another process's fresh heartbeat) runs, before the store is touched.
- `src/engine/progress.rs`: the counter and stop flag `Engine::index` ticks per file; a stopped index skips `drop_unseen` and saves what it did. `store/job.json` is the heartbeat (once a second; fresh for 30 s). `source_folders` reads `.git/index` with `gitindex`.
- `store/summary.json` is written at every `Store::save` (counts, newest `indexed_at`, `indexed_head`, top-level roots); `src/readiness.rs` reads it, `job.json` and `.git/HEAD` for `ready` and the short `doctor`.
- `src/mcp/hints.rs`: `Hints::current` (env, the server's live groups or, in the CLI, the env lists and AGENTS.md) names tools with `MEM_HARNESS_TOOL_PREFIX` and says whether the session offers one. Every hint goes through it; `session_tests::every_hint_names_only_tools_the_session_has` walks them against each disabled group.
- `get_relevant_kv` rebuilt a chunk's signature from its text when the hex field is empty (a store read back from disk never has it).

## 2026-11-15 - 2.5.0: fields and named_in

- Rust struct, union and enum-variant fields are definitions (kind `field`, `container` the owner). `.name` not called is `field_access`; a field in a struct literal or pattern is `struct_field`. `symbols::RULES` is 2, so a 2.4 store re-extracts its Rust chunks once.
- `find_references` code moved to `src/engine/references.rs`. For a field name, it rebuilds each Rust file from its chunks and reads it with `symbols::rust_uses`, which finds the enclosing `impl` for `self.name` and the type of `T { name }`. Otherwise only the chunks that hold the name are read, as in 2.4.
- `named_in` scans every chunk of another language, and Rust string literals (`rust_refs::strings_only`). Plain words and names under 4 characters are skipped.
- Edges: field uses resolve only against fields defined once; other references never resolve to a field. `search` and `query` skip field definitions when they rank defining chunks.
- Rust tokens borrow the stripped text instead of owning a `String` each.

## 2026-11-05 - verify-4 parity gaps

- Empty chunks stay out of BM25. Index times are the stored index time. Map prefixes follow `Path`. Annotation tags are OR. Blank PDF pages keep their labels. Dynamic symbol ids stay put and are findable. Embeddings accept any positive length. Detect classifies restored and reprocessed chunks. `insert_count` follows the HNSW counter. Doctor does not spawn Python.

## 2026-11-04 - main is the Rust crate

- Removed the Python package, Python tests, parity and bench runners, and the PyPI workflow from `main`.
- The 1.x tree was kept on a separate branch at the time; that branch was deleted on 2026-11-29.
- Rust tests still read `parity/fixtures` and `parity/goldens`. The D13 gate and the B1 floor run as `stele-bench`.

## 2026-11-04 - Real media fixture and symbol edges

- `parity/generate_media.py` writes a PNG, JPEG, GIF, WAV, MP3, MP4, and PDF that the decoders accept. Python 1.5.2 with the extras and Rust both index that directory as 7/7/0. Python 1.5.1 raises `FileNotFoundError` on the PDF because it decodes the file as text.
- Symbol edges follow Python's resolver with `container` dropped. On rich the multiset is 4939 on both sides. `impact_radius` and `coupling` file sets match. `find_references` does not read edges.

## 2026-11-04 - Re-verification fixes on 491bd8a

- The git coordination file is the lock holder for every worktree. A force steal is visible from the worktree that lost it. Two-worktree test covers steal, status, conflict log, and release.
- Multiline call symbols use the first line of the call expression. Text and code symbol lines on rich match Python, still 32687 symbols.
- `GET /tools` returns Python's lite `name` / `description` / `parameters` objects. `GET /health` storage has the same 20 fields. `stats` is not a lite tool.
- `parity/fixtures/media` plus `parity/goldens/media.json` lock the media corpus at 7 documents, 7 chunks, 0 symbols. The earlier 2 symbols were `def hello(name)` in an uncommitted `sample.py`.
- `doctor` parses `snapshot.json` and reports index health, db health, and search quality. Median 48.4 ms against the Python floor of 189.7 ms.

## 2026-11-04 - Rust 2.0 parity with Python 1.5.2 on rich

- Python extractor and chunker now match rich 13.9.4 with Pillow installed: 496 documents, 1118 chunks, 32687 symbols. Text and code chunk boundaries match, including Devanagari marks and `JSONHighlighter` splits. Keyword and hybrid top-10 overlap is 10/10 on the 25 audit queries.
- Std-only image, audio, video, and PDF indexing (Flate and literal/hex text). `serve` speaks GET /health, GET /tools, POST /call. Document locks share a JSON coordination file under the git common dir and log force-steals.
- BM25 postings are cached in `store/bm25.bin`. The 5-run floor check on this 4 vCPU host passed; keyword median 66.9 ms versus the Python 1.5.1 floor of 161.2 ms.

## 2026-11-03 - Rust 2.0.0 phases 3 through 9

- Text and code chunkers match the 1.5.2 fixture goldens, including rebuilt paragraph ends and f32 signatures.
- Native store is `store/snapshot.json` plus `store/journal.jsonl`. Index skips unchanged files by mtime and size. `migrate` copies a 1.5 SQLite file and reads the copy; the original database is not opened for write.
- Keyword search is BM25 with the Porter stemmer. Hybrid search blends that with exact cosine. User-facing regex rejects lookaround and backreferences.
- Non-Python symbol extractors match the fixture goldens. The shared scanner round-trips rich and flask.
- MCP stdio speaks 2026-07-28, 2025-11-25, and 2025-06-18. Lite 25, standard 43, full 61. Removed names return `tool_removed`.
- Release workflow, install scripts, npm launcher, and the unapplied 1.5.3 PyPI notice are in the tree. Tags and secrets are in `docs/release-2.0.md`. Nothing was tagged or published.

## 2026-11-03 - Rust 2.0.0 phase 2 parsing core

- Shared tree plus Python and JSON grammars. Every cached rich and flask file round-trips. Broken and random bytes do not panic.
- Python fixture symbols match the 1.5.2 golden (tree-sitter off). 1,000 random edits reparse equal to a full parse, and an interior edit reuses the surrounding functions.
- Chunk-id and signature bit equality stays in phase 3.

## 2026-11-03 - Rust 2.0.0 phase 1 skeleton

- Std-only crate `stele-context` 2.0.0: JSON, contract envelopes, TOML subset, project root, gitignore walk, SHA-256, MD5, `doctor`, `--version`.
- `[dependencies]` is empty. `stele-context-mcp` exits with `not_in_this_build` until the stdio server exists.
- Release B1 on this 4 vCPU Linux host: `--version` median 1.65 ms, `--help` median 1.69 ms, both under the 1.5.1 floor (79.4 ms and 75.7 ms).

## 2026-11-03 - Rust 2.0.0 phase 0 parity harness

- Added `parity/` (fixture goldens, extension inventory, CLI smoke, rich 13.9.4 and flask 3.1.0 capture hashes) and the recorded Python 1.5.1 floor.
- Reference capture is stele-context 1.5.2 with tree-sitter off and numpy blocked. rich capture counts match the recorded sample: 475 files, 1097 chunks, 32687 symbols.
- Python sources are unchanged. No tag, no merge, no publish.

## 2026-11-03 - D13 benchmark gate

- `.github/workflows/benchmark-gate.yml` job `benchmark-gate` compares a pull request with its base on one runner: 16 interleaved runs of CLI startup, MCP initialize, tools/list, cold and warm index, detect, and keyword search.
- A benchmark fails only when both checks agree: non-overlapping 95% median intervals and one-sided Mann-Whitney p < 0.05. tools/list size is reported. The Python-baseline floor helper stays for Rust measurements.

## 2026-11-03 - v1.5.2 patch release prep

- Version is 1.5.2 in `pyproject.toml`, `stele_context/__init__.py`, and the COMPLETE_PROJECT_DOCUMENTATION header. No tag and no PyPI publish.
- `mcp` and `all` extras are `mcp>=1.0.0,<3`. Stdio smoke (`scripts/mcp_stdio_smoke.py`) speaks `initialize`, `tools/list`, and `tools/call` to the installed `stele-context-mcp` on mcp 1.30.0 and on unpinned mcp 2.x.

## 2026-11-03 - PDF bytes, C# symbols, MCP 2

- PDF indexing reads bytes so PyMuPDF is not given a decoded string as a path.
- C# symbol extraction is a dedicated regex extractor. Calls are references.
- MCP stdio supports mcp 1.x decorators and mcp 2.x `on_*` handlers. No `mcp<2` pin.
- Dart was not added. PyPI `tree-sitter-dart` 0.1.0 is published by an individual (efrenbl/tree-sitter-dart), not the tree-sitter organization or the Dart project. `tree-sitter-language-pack` is a third-party bundle, not a Dart parser from those publishers.
- LICENSE copyright line is `Copyright (c) 2026 Aron Amos`. MIT terms are unchanged.

## 2026-11-03 - Non-git project roots and Swift symbols

- `detect_project_root` treats `.stele-context.toml` (including an empty file) as a root marker. Nearest `.git` or marker wins walking up from the working directory. Neither marker still returns None, so storage stays `~/.stele-context/`.
- Swift regex extractor in `symbol_swift.py` (`class`, `struct`, `enum`, `protocol`, `extension`, `func`, `actor`). `tree-sitter-swift>=0.7.4` is in the `tree-sitter` and `all` extras; `EXT_TO_GRAMMAR` / `DEFINITION_TYPES` use the grammar's real node types (`class_declaration` covers struct, enum, extension, and actor). Dart stays out: only an unofficial grammar exists.
- Tests: `tests/test_project_root_marker.py`, `tests/test_swift_symbols.py`.

## 2026-08-01 - Remaining audit full remediation

- Closed residual audit matrix (docs honesty, full-mode MCP schemas, query `applied_defaults` + search knobs, CLI composite tools, scan_new/detect session defaults, design-ceiling WONTFIX stamps). Plan: `plan/remaining-audit-full-remediation.md`.

## 2026-07-09 - v1.5.0 productization (summary)

- MCP **lite** default; `stele-context init`; doctor `next_steps` / enrichment_preview / token_savings; `enrichment_plan`; query `suggested_next`; Tier-2 invalidation on content_hash; search quality eval as product. See CHANGELOG [1.5.0].

## 2026-04-29 - RecipeLab review _open findings — 6 fixes

Findings from `RecipeLab_alt/MCP_Findings/stele-context_open.md` (now `_closed`).

- **`storage_delegates.py`**: Added `get_recent_search_for_file` forwarding to `_session_storage`. Fixes `get_context` AttributeError observed over the MCP boundary.
- **`metadata_storage.py`**: When `document_path` filter is set, `get_change_history` now compacts each row's `summary` to only entries matching that path, with full counts preserved under `summary.totals`. Prevents `history limit=5` from returning 60 KB+ when each batch summary lists 30+ files. New helper `_compact_summary_for_document`.
- **`change_detection.py` + `engine_index_mixin.py` + `mcp_tools_primary.py`**: Added `limit` parameter (default 200) to `detect_changes`. Categories larger than `limit` are truncated in the response with `totals.truncated=true` and original counts; full results still persist via `record_change`. Schema documents the new param.
- **`symbol_storage.py`**: New `get_definition_file_counts(names: list[str]) -> dict[str, int]` — batch SQL `COUNT(DISTINCT document_path)` grouped by name. Forwarded via `storage_delegates.py`. Used by coupling.
- **`symbol_graph.py`**: Added `_weighted_semantic_score(unique_syms, def_counts)`. Per-symbol weight is `1 / (1 + log2(max(1, file_count)))`. Both `coupling` (depends_on/incoming) and `_coupling_co_consumers` now pre-fetch counts once and use the weighted score. Common names (`current`, `history`, `acquire`, `release`, `snapshot`) get downweighted instead of treated equal to unique class names.
- **`engine.py`**: Composite `query` method now applies `path_prefix` to symbol_graph results (`find_references` returns) and to text_match results (`agent_grep` matches), matching the existing semantic_search behavior. Defined a local `_matches_prefix(doc_path)` helper.
- **`search_engine.py`**: `get_search_quality_snapshot` now emits a target-threshold advice message when Tier-2 coverage is between 5% and 80%, distinct from the critical-level message below 5%.
- **Tests**: 891 pass (+1 skipped, mcp SDK optional). ruff clean. mypy errors are pre-existing optional-dep imports unrelated to the change.
- **Findings**: `MCP_Findings/stele-context_open.md` → `MCP_Findings/stele-context_open_closed.md`.

## 2026-04-10 - JS symbol extraction improvements (Review Eleven findings)

- **`symbol_patterns.py`**: Added const alias tracking — `const Alias = Class` now emits RHS as variable reference. Added content pre-pass for destructured `module.exports = { X, Y, Alias: Original, ...require('./path') }` — parses simple re-exports, aliased re-exports, and spread requires.
- **`symbols.py`**: Expanded `_NOISE_REFS` with Node.js stdlib module names (`path`, `fs`, `crypto`, `os`, `http`, `url`, `util`, `stream`, `events`, `buffer`, `net`, `tls`, `dns`, `zlib`, `assert`, `process`, `child_process`) and common generic method names (`getStats`, `constructor`, `toJSON`, `toObject`, `initialize`, `configure`, `validate`, `handle`, `emit`, `on`, `off`, `once`, `listen`, `send`, `receive`, `create`, `destroy`, `reset`, `connect`, `disconnect`, `dispatch`, `notify`, `render`, `setup`, `teardown`).
- **`tests/test_symbols.py`**: Added 10 new tests — const alias RHS reference, alias self-reference prevention, destructured module.exports (simple/aliased/spread/multiline), noise refs for stdlib and generic methods, edge filtering.
- **Findings**: `findings/stele-context.md` → `findings/stele-context_closed.md`.

## 2026-03-31 - v1.0.8 Grep-first indexing + symbol graph fix

- **`storage_schema.py`**: Added `session_searches` and `session_file_reads` tables for search + read provenance tracking.
- **`session_storage.py`**: New methods `record_search`, `get_search_history`, `record_file_read`, `get_session_read_files`.
- **`storage_delegates.py`**: Forward the 4 new methods from StorageBackend.
- **`agent_grep.py`**: `session_id` param + auto-index hook; returns `files_with_matches`.
- **`engine.py`**: `get_context` records file reads via `session_id`; `agent_grep` + `search_text` auto-index files with matches (outside write lock); new `get_search_history`, `get_session_read_files`.
- **`tool_registry.py`**: Added `get_search_history`, `get_session_read_files`.
- **`mcp_tool_defs.py`**: Added schemas for new tools + `session_id` on `agent_grep`/`get_context`/`search_text`.
- **`docs/agent-workflow.md`**: Grep-first section added; CLAUDE.md agent workflow rewritten.
- **Bug fix**: `indexing.py`/`change_detection.py` — `rebuild_edges(affected_chunk_ids=...)` was dropping cross-file edges; changed to full rebuild. `index_documents` now calls `propagate_staleness`.
- **PyPI**: Updated to v1.0.8.

## 2026-03-27 - v1.0.7 Windows test path normalization

- **`test_symbols`**: `test_integration_js_impact_from_html` uses `Path.as_posix()` for `document_path` sets (Windows CI).

## 2026-03-27 - v1.0.6 Windows index save locking

- **`index_store`**: `msvcrt.locking` + `os.replace` retries when `fcntl` unavailable — fixes concurrent save test on Windows CI.

## 2026-03-27 - v1.0.5 RecipeLab findings parity (zero-dep)

- **search_engine / engine**: weak raw HNSW cosine → BM25 fallback; **`path_prefix`** on **`search`** and **`get_map`**; CLI **`--path-prefix`**.
- **symbol_graph / engine**: **`impact_radius(..., summary_mode=, top_n_files=)`** — depth distribution + bounded file list.
- **Docs**: CHANGELOG, README, AGENTS.md, STABILITY.md, CLAUDE.md, `docs/agent-workflow.md`, COMPLETE_PROJECT_DOCUMENTATION, findings `stele-context.md` closure note — **reasonable stopping place** for stdlib core scope.
- **Release**: PyPI via GitHub Actions on tag **v1.0.5**.

## 2026-03-27 - v1.0.4 Agent orientation and bounded retrieval

- **`AGENTS.md`**, **`docs/philosophy.md`**, **`docs/agent-workflow.md`** — parity docs for LLM-first workflows (session vs index, Tier 2 bootstrap, trust).
- **`agent_response.py`**, **`doctor`**, **`project_brief`**, compact **`search`**/**`map`**/**`stats`**, **`get_context`** trust + **`chunks.agent_notes`**; MCP tool count **55** (was 53 in 1.0.4); CLI **`doctor`**, **`project-brief`**.
- **CHANGELOG [1.0.4]**, README, COMPLETE_PROJECT_DOCUMENTATION, wiki `spec-project.md`, CLAUDE.md updated for release parity.

## 2026-03-27 - v1.0.3 Agent UX and index diagnostics

- **index_health** module, `map`/`stats` alerts and `project_root`; hybrid search tuning; `search_mode=keyword`; symbol `guidance`; CI `search-regression` job; `pyproject.toml` version synced with `__version__` for PyPI.

## 2026-03-22 - v1.0.1 Codebase Cleanup

### Bug fixes
- Fixed potential `UnboundLocalError` in `TextChunker._chunk_by_paragraphs()` for empty input
- Fixed division-by-zero guard in `ImageChunker._color_histogram()` when bins > histogram length
- Fixed `SymbolManagerProto.propagate_staleness` return type mismatch (`None` → `int`)
- Removed duplicate `main = run` in `mcp_stdio.py`
- Added `_heartbeat_thread.join()` in `MCPServer.stop()` for clean shutdown
- Fixed `row_factory` state leakage in all four `lock_ops.py` functions (save/restore pattern)
- Reset `row_factory` in non-pooled connection path in `storage_schema.py`
- Fixed `test_resolve_absolute_passthrough` for Windows — use `C:\` path on `nt`
- Kept `Optional[str]` in `change_notifications.py` `Callable` type alias — PEP 604 `str | None` in runtime type aliases (outside function annotations) is not supported on Python 3.9

### Code quality
- Narrowed broad `except Exception` to specific exception types in `indexing.py`, `search_engine.py`, and `change_detection.py`
- Created `tests/conftest.py` with shared fixtures (`stele_engine`, `stele_engine_with_file`, `stele_engine_with_data`)
- Migrated `test_metadata.py`, `test_cli.py`, `test_concurrency.py` to use shared conftest fixtures
- Completed generic type annotations in `symbol_graph.py`
- Moved `os`/`tempfile` imports to module level in `audio.py` and `video.py`
- Extracted `get_modality_flags()` helper in `tool_registry.py`, used by both MCP servers
- Removed stale comment in `text.py`

## 2026-03-22 - v1.0.0 Stable Release

### Breaking changes
- Removed `Stele.save_state()` alias (use `save_kv_state()`)

### Status
- Classifier: "Development Status :: 5 - Production/Stable"
- 49 source files, ~13,000 LOC implementation
- 739 tests across 28 test files
- CI: Python 3.9-3.13, Linux/macOS/Windows
- Zero required dependencies

## 2026-03-22 - v0.11.0 Beta Release

### Status upgrade
- Changed pyproject.toml classifier from "3 - Alpha" to "4 - Beta"
- Bumped version to 0.11.0 to mark the milestone

### API surface definition
- Added `__all__` to `engine.py` (`["Stele"]`), `storage.py` (`["StorageBackend"]`), `session.py` (`["SessionManager"]`), `chunkers/base.py` (`["Chunk", "BaseChunker", "estimate_tokens"]`)
- Created STABILITY.md with full API stability guarantees, public vs internal method catalog, deprecation policy, and deprecation schedule

## 2026-03-22 - v0.10.6 1.0 Readiness Items

### Infrastructure
- Added SECURITY.md with vulnerability reporting process and security design documentation
- Added Windows and macOS CI runners (`test-platform` job with Python 3.12)
- Created git tags for all untagged versions: v0.9.0, v0.9.1, v0.9.2, v0.9.3, v0.10.0–v0.10.5
- Updated CHANGELOG.md through v0.10.6

### Type safety
- Created `protocols.py` with structural Protocol types for delegation boundaries: `StorageProto`, `VectorIndexProto`, `SymbolManagerProto`, `CoordinationProto`
- Protocols are `TYPE_CHECKING`-only — delegation functions keep `Any` at runtime to avoid import cycles, but IDEs/developers can reference protocols for the exact expected interface

### Bug fixes
- Added `PRAGMA wal_checkpoint(TRUNCATE)` to `StorageBackend.close()` — prevents unbounded WAL file growth for long-running servers

### New tests (739 total, was 708)
- `test_media_chunkers.py`: Media chunker extensions, HAS_* flags, modality detection routing (30 tests)
- Signature cache test appended to `test_engine.py`: verifies unchanged content re-uses cached signatures during re-indexing

## 2026-03-22 - v0.10.5 CI Fix + Test Coverage Expansion

### CI fixes
- Fixed Python 3.9 import failure: `str | None` in module-level type alias `GetWorktreeFn` in `change_notifications.py` — replaced with `Optional[str]` (PEP 604 union syntax not available at runtime on Python <3.10)
- Fixed missing `main = run` alias in `mcp_stdio.py` — was never committed, causing `AttributeError` in CI tests and broken `stele-context-mcp` entry point
- Added `fail-fast: false` to CI matrix so all Python versions run even if one fails
- Added Python 3.13 to CI test matrix (was in pyproject.toml classifiers but not tested)

### New test files (129 new tests, total 708)
- `test_stemmer.py`: Porter stemmer `stem()` and `split_identifier()` with known test vectors
- `test_cli.py`: CLI argument parsing, all subcommands, JSON output mode, error cases
- `test_search_engine.py`: `compute_search_alpha()`, `extract_query_identifiers()`, `_text_signature()`, `init_chunkers()`
- `test_connection_pool.py`: Thread-local connection reuse, cross-thread isolation, `connect()` context manager commit/rollback, `search_text()` edge cases (invalid regex, empty pattern)

### Test fixes
- Fixed `tempfile.mkdtemp()` leaks in `test_symbols.py` — added `teardown_method` with `shutil.rmtree` to all 6 test classes
- Fixed CONTRIBUTING.md: replaced Black/isort references with ruff (matches actual CI tooling)

### Documentation
- Updated CHANGELOG.md to cover versions 0.10.3 through 0.10.5 (was stale at 0.9.0)
- Updated COMPLETE_PROJECT_DOCUMENTATION.md with new test file entries

## 2026-03-22 - v0.10.4 Comprehensive Codebase Cleanup

### Dead code removed
- Removed `_replace_suffix()` from `stemmer.py` (defined but never called)
- Removed `stem_tokens()` from `stemmer.py` (defined but never imported/called)
- Removed redundant `changed` tracking variable from `storage_schema.migrate_database()`
- Removed duplicate `clear_chunk_edges()` call in `storage.remove_document()` (already handled by `delete_chunks()`)
- Removed unreachable `if not lines` guard in `text_chunker._calculate_density()` (`str.split()` never returns empty list)
- Removed unnecessary `hasattr(node, "end_lineno")` guard in `code_chunker.py` (Python 3.9+ guarantees the attribute)

### Redundant code eliminated
- Removed 15+ redundant `conn.commit()` calls inside `with connect() as conn:` / `with self._connect() as conn:` context manager blocks across coordination.py, agent_registry.py, change_notifications.py, storage_schema.py (context manager auto-commits on success)
- Removed 4 redundant `is not None` checks in `search_engine.init_chunkers()` (`HAS_*_CHUNKER` flags already imply non-None)
- Removed unnecessary `content: Any` / `file_content: Any` forward-declarations that were immediately assigned on the next line (indexing.py, change_detection.py)
- Inlined two thin one-line wrapper methods (`_chunk_paragraphs`, `_chunk_adaptive`) in `text_chunker.py` — callers now call `_chunk_by_paragraphs()` directly
- Consolidated duplicate `from stele_context.storage_schema import ...` lines in `storage.py` into single import

### Code simplification
- Simplified `coordination._record_conflict()`: collapsed the `conn_or_none` pattern (only ever called with None) into a direct `with self._connect() as conn:` block, removing 20+ lines of boilerplate
- Merged two separate `child.relative_to(p).parts` iterations in `indexing.expand_paths()` into a single pass
- Inlined `mcp_handlers.py` logic into `mcp_server.py` (module was 56 lines, mcp_server was 262 — combined 300, well under 500 LOC limit). `mcp_handlers.py` reduced to backward-compat re-export shim
- Moved deferred `import re` in `storage.search_text()` to module-level (was re-importing on every call)

### Bug fixes
- Added missing `"type": "object"` to `kv_data` property in `mcp_tool_defs.py` `save_kv_state` schema (was the only property without a type)
- Fixed stale comment in `test_mcp_server.py` ("Must contain all 15 tools" updated to 42)
- Moved `logging.basicConfig()` from module-level import side-effect in `mcp_server.py` to `MCPServer.start()` (prevents global logger reconfiguration on any import of the module)

### Modernization
- Added `from __future__ import annotations` to `cli_metadata.py` (was the only module missing it)
- Updated `__author__` from "Stele Contributors" to "Stele Context Contributors" to match pyproject.toml
- Updated `__init__.py` module docstring to "Stele Context" (rebranding was incomplete)

### Version
- Bumped to 0.10.4 in pyproject.toml and __init__.py
- Updated COMPLETE_PROJECT_DOCUMENTATION.md test count to 579

## 2026-03-21 - v0.10.3 Codebase Audit & Cleanup

### Bug fixes
- Fixed position tracking bug in `CodeChunker._boundaries_to_chunks()`: `end_pos` used stripped length but `current_start` advanced by unstripped length, causing misaligned chunk positions
- Fixed unbounded SQL query in `metadata_storage.get_change_history()` when filtering by `document_path` — added `LIMIT` to prevent loading entire table
- Fixed agent_id injection inconsistency: `mcp_stdio.py` injected unconditionally while `mcp_handlers.py` checked for truthy `server_agent_id` — now both match
- Added lock-related tools to `WRITE_TOOLS` (`acquire_document_lock`, `release_document_lock`, `refresh_document_lock`, `release_agent_locks`) for proper auto agent_id injection
- Synced `pyproject.toml` version with `__init__.py` (was stuck at 0.10.0)

### Dead code removed
- Removed 35 redundant `conn.commit()` calls inside `connect()` context manager blocks (storage.py: 12, symbol_storage.py: 8, session_storage.py: 5, metadata_storage.py: 5, document_lock_storage.py: 5) — context manager auto-commits
- Removed unnecessary `isinstance(d, dict)` check in `change_detection.py` (all entries guaranteed to be dicts)
- Removed production `assert` in `image.py` (replaced with type annotation)

### Improvements
- Added `Chunk` to `stele_context/__init__.py` exports — key public type was missing from package root

### Documentation
- Updated README MCP tools section: accurate 42-tool count for both servers, complete tool listing
- Updated README architecture diagram tool counts (30/32 → 42/42)
- Updated COMPLETE_PROJECT_DOCUMENTATION.md with `Chunk` export
- Total: 573 pass, 1 skipped

## 2026-03-21 - v0.10.2 Lock Deduplication & Storage Improvements

### Refactoring
- Extracted `lock_ops.py` (shared lock primitives): `refresh_lock`, `record_conflict`, `query_conflicts`, `release_agent_locks`, `reap_expired_locks`, `hydrate_conflicts`
- Both `DocumentLockStorage` and `CoordinationBackend` now delegate to `lock_ops` for shared operations
- `delete` parameter controls UPDATE-NULL (documents table) vs DELETE (shared_locks table)
- `storage_delegates.py`: compressed from 309 to 140 lines — removed redundant docstrings, kept full type signatures for mypy/IDE safety
- `metadata_storage.get_change_history()`: added SQL `LIKE` pre-filter when filtering by `document_path` — avoids loading entire change_history table into memory. Python filter still handles exact structural matching.

### Impact
- Eliminated ~120 lines of duplicated lock SQL between document_lock_storage.py and coordination.py
- Future bug fixes to lock refresh/conflict/reap only need to happen in lock_ops.py
- Change history queries with document_path filter now O(matches) instead of O(total)
- Total: 573 pass, 1 skipped

## 2026-03-21 - v0.10.1 Codebase Cleanup

### Bug fixes
- Fixed MCP stdio server not registering `detect_modality`/`get_supported_formats` tools (modality_flags not passed to `build_tool_map`)
- Fixed `get_chunk()` in storage.py: SELECT now before UPDATE (was incrementing access_count on nonexistent chunks)
- Fixed lock file resource leak in `index_store.py`: write path now uses `with` statement, read path uses nested try/finally for guaranteed cleanup

### Dead code removed
- Removed `load_index()` wrapper from `index_store.py` (was only used by `load_if_fresh()`, inlined to direct `_load_compressed_json` call)
- Updated test_index_store.py to use `_load_compressed_json` directly

### Code quality improvements
- Extracted `_hydrate_conflicts()` shared helper in `document_lock_storage.py`, used by both `DocumentLockStorage` and `CoordinationBackend` (eliminated duplicate JSON hydration)
- Fixed tuple indexing inconsistency in `DocumentLockStorage`: `refresh_lock()` and `release_lock()` now use `sqlite3.Row` named access instead of `row[0]`/`row[1]`
- Simplified `get_lock_stats()` by inlining single-use row variables
- Extracted `_print_detect_section()` helper in `cli.py` to deduplicate 4 near-identical printing blocks in `cmd_detect()`
- Added error handling to `cmd_clear()` for filesystem operations
- Defined `DEFAULT_MCP_PORT` and `HEARTBEAT_INTERVAL` constants in `mcp_server.py`, reused by `cli.py`
- Added `idx_chunks_staleness` index on `chunks(staleness_score)` during migration for fast stale-chunk queries

### Documentation
- Updated README test badge: 412 → 573
- Updated CLAUDE.md with new design decisions
- Updated COMPLETE_PROJECT_DOCUMENTATION.md file table
- Total: 573 pass, 1 skipped (MCP SDK)

## 2026-03-21 - v0.9.0 Release & CI Fixes

### Features added
- Config system (`.stele-context.toml`) with minimal TOML parser for Python 3.9-3.10
- Tree-sitter code chunking for 9 languages (JS/TS, Java, C/C++, Go, Rust, Ruby, PHP)
- Chunk history query tools (`get_chunk_history`)
- Agent-supplied semantic embeddings (`store_semantic_summary`, `store_embedding`)
- Performance benchmarks (`benchmarks/` directory)

### CI/CD
- Fixed all ruff lint errors (unused imports, ambiguous variables, formatting)
- Fixed all mypy type errors (Optional return types, null guards, parameter types)
- Added coverage config excluding CLI and optional media chunkers
- Published to PyPI as `stele-context` (name `stele` was taken)
- Added PyPI badge and install instructions to README

### Refactoring (500 LOC limit compliance)
- `engine.py` (1735 -> 594): extracted `indexing.py`, `search_engine.py`, `change_detection.py`, `engine_utils.py`
- `storage.py` (1040 -> 524): extracted `storage_delegates.py`, `storage_schema.py`
- `mcp_stdio.py` (969 -> 384): extracted `mcp_tool_defs.py`, `mcp_tool_defs_ext.py`
- `mcp_server.py` (842 -> 257): extracted `mcp_handlers.py`, `mcp_schemas.py`
- `symbols.py` (885 -> 427): extracted `symbol_patterns.py`
- `coordination.py` (695 -> 569): extracted `agent_registry.py`
- `chunkers/code.py` (613 -> 471): extracted `chunkers/code_patterns.py`

### Tests added
- `test_base_chunker.py` (64 tests) - Chunk dataclass, BaseChunker ABC, estimate_tokens
- `test_env_checks.py` (32 tests) - Stale pycache detection, editable installs
- `test_numpy_compat.py` (29 tests) - Signature encoding, cosine similarity
- `test_symbol_storage.py` (32 tests) - Symbol and edge CRUD operations
- Total: 412 -> 569 tests

### Documentation
- Created `COMPLETE_PROJECT_DOCUMENTATION.md` (file table)
- Created `LLM_Development.md` (this file)
- Created `wiki-local/` directory with spec, glossary, index

## 2026-03-19 - v0.8.0 Worktree Safety

### Features
- Per-worktree storage isolation
- Project-root detection (`.git` file/dir walking)
- Path normalization (absolute -> project-relative)
- Auto-lock acquisition when `agent_id` is set
- Cross-worktree coordination (`coordination.py`)
- Agent registry with heartbeat
- Change notifications
- Document conflict logging

## 2026-03-16 - Project Rename

- Renamed from ChunkForge to Stele Context
- Updated all references, package name, CLI commands

## Earlier Development

See `CHANGELOG.md` for full version history (v0.6.0 through v0.7.0).
