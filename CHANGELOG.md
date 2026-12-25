## [Unreleased] - 2026-12-26

### Added
- **Warm Pre-Warmer & 5-State Readiness (`src/warm.rs`, `src/readiness.rs`):** Added fast incremental `--warm` / `warm` with detached `--background`, bounded `--wait-ms`, `--force` corrupt-store repair, and unambiguous 5-state `health` (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) in `ready --json`.
- **Rust Precision & `diff-constants` (`src/symbols/rust_precision.rs`, `src/symbols/rust_cfg.rs`, `src/diff_constants*.rs`):** Added `#[cfg(...)]` / `#[cfg(test)]` / trait-impl / inherent-impl symbol tracking (with char-literal and multi-chunk `rebuild_symbols` precision) and 1-to-1 Rust & C/C++ `diff-constants --ref <path> --target <path> --json`.
- **Embedded `Velum v0.3.6` subset (`src/velum/`, 7 files, `stamp=6cc39c62...`):** Verified verbatim via `velum embed-check src/velum` and `tests/velum_copy.rs`.

### Security & Hardening (QA Passes #1/#2, Combined Suites #1/#2, Meta-Reviews #1/#2)
- **Pre-Truncation Secret Redaction & Sentinel Fencing (`src/mcp/redact*.rs`, `src/mcp/fence.rs`, `src/engine/`):** Redacts high-confidence secrets (Unicode 15.1.0 `CleanView` invisible-char spans, PEM, AWS/GitHub/OpenAI/Anthropic/Bearer, `\\u0040`/`\\u003a` URL creds) on full chunk/excerpt text *before* 400-char `content_preview` truncation; defangs `<tool_output>`, `<stored-data>`, `<system>`, `<instructions>`, and `<untrusted_source>`.
- **MCP Framing & Root/Git Hardening (`src/mcp/roots.rs`, `src/root.rs`, `src/git_autocrlf.rs`):** Enforces strict `project_root` validation (`$HOME`, system roots, drive-relative paths refused), extracts top-level primitive `"id"` on oversized `>4 MiB` MCP lines (`-32600`), rejects non-primitive `id` with `-32600` + `"id": null`, pins trusted OS `git` with case-insensitive `GIT_*` scrubbing and pure-Rust local-first Windows `core.autocrlf` (BOM, bare booleans, main-worktree `worktreeConfig`), and keeps all new/modified test files `<500` executable LOC (`277` tests).

## [2.9.0] - 2026-12-18

### Added

- **Zero-setup first lookup for managed/opted-in stores:** When `STELE_CONTEXT_STORAGE_DIR`, `--storage-dir`, or `.stele-context.toml` is present, the first lookup builds the index automatically — inline when it completes within `STELE_FIRST_INDEX_WAIT_SECONDS`, or as a background index job answering `started: about <time>; ask again with <tool>` (`status: "building"`, `isError: true`, never an empty result). Repositories that have not opted in preserve zero-file read startup (`status: "not_indexed"`).
- **Automatic rebuild of pre-2.6 stores:** An index written before Stele 2.6 (missing `store/summary.json` or `indexed_head`) is refreshed and upgraded automatically on the next lookup, whether or not the project is a git repository.
- **Behind-HEAD reporting (`behind_commits`, `analysed_at`):** `ready --json` and `index_behind` answers now include `behind_commits` and UTC `analysed_at`, and lookups inside a git worktree refresh the main checkout's index before applying the worktree overlay.
- **Embedded Velum `crypto.rs` subset:** Replaced the local SHA-256 implementation in `src/hash.rs` with the verbatim embedded Velum `src/velum/crypto.rs` module, guarded by `tests/velum_copy.rs`.

### Fixed

- **`impact_radius` `direction="both"`:** Computes the union of the `dependents` and `dependencies` walks (taking the minimum hop distance per chunk) instead of an undirected traversal that could turn around at a dependency and reach unrelated siblings.
- **Tool description and readiness alignment:** Aligned the `index` tool description, `initialize` instructions, `doctor` guidance, and `ready --json` summary so all agree on when the first lookup builds the index versus when explicit opt-in is required.

### Removed

- **Legacy 1.x Python / SQLite remnants:** Removed `src/pyver.rs` and the `python` key from `doctor`, `legacy_sqlite_present` from `doctor`, the `migrate` CLI command and its `"1.5"` help text, `src/engine/migrate.rs` and `src/store/sqlite.rs` (automatic/manual 1.5 SQLite migration), and the PyPI / legacy migration notes in `docs/architecture.md`. Extended `tests/no_python_reference.rs` to guard against their reintroduction. (Migration from a 1.5 SQLite database is no longer supported; re-index with `stele-context index`.)

## [2.8.0] - 2026-12-14

### Added

- **Vocabulary-grounded query expansion (`#161`):** `query` (`src/engine/vocab.rs`) expands natural-language and split-identifier terms strictly against verified symbol definitions already present in `snapshot.json` (`expanded_terms`), respecting `path_prefix`. Ungrounded queries never fabricate synonyms and return plain zero-matches.
- **Persisted search trail outcomes (`#162`):** `get_search_history` accepts optional `pattern`, `outcome` (`useful_hub`, `dead_end`, `corrected`), and `note` to tag `State.search_log` rows in `snapshot.json`, and `query` surfaces matching `prior_outcomes` (and `trail_warning` for exact `dead_end` trails) so subsequent scouts skip exhausted paths. CLI adds `search-history` (`--session-id`, `--pattern`, `--outcome`, `--note`) and `session-reads`.
- **Bidirectional `impact_radius`:** `impact_radius` honors `direction` (`"dependents"`, `"dependencies"`, or `"both"`, plus `--direction` on CLI) across `edge.source -> edge.target` and rejects invalid directions cleanly.
- **Real `coupling(mode="co_consumers")`:** Projects symbol `edges` (`consumer -> target`) onto shared downstream consumers with `shared_consumers`, `shared_consumer_count`, `jaccard`, and `exclude_symbols` filtering.
- **`GEMINI.md` tool-group fallback:** `src/mcp/groups.rs` falls back to `GEMINI.md` when `AGENTS.md` is absent, re-resolves both files live on every request (`notifications/tools/list_changed`), and labels warnings/refusals with the active filename.

### Fixed

- **Zero-pollution startup & `.git/info/exclude` (`#153`):** `serve-mcp` and read-only CLI commands no longer open or create `.stele-context/store/lock` or `.git/stele-context/coordination.json` on an untouched git repository without `.stele-context.toml`. Lookups return `status: "not_indexed"` until explicit `index` (or opt-in), and creating a repo-local `.stele-context/` store idempotently registers `.stele-context/` in `.git/info/exclude`.
- **Persisted `get_session_read_files`:** `get_context` with `session_id` now persists `Session.reads` and `Session.read_meta` into `snapshot.json`, so `get_session_read_files` survives server restarts.
- **Strict 128-dim vector validation:** `bulk_store_embeddings`, `store_embedding`, and HNSW insert/search validate `VECTOR_DIM == 128` and finiteness so dimension mismatches fail cleanly instead of silently mis-scoring.
- **Read-only Git lock hygiene:** Every read-only `git` subprocess across `src/` passes `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` so read commands never contend on `.git/index.lock`.
- **Documentation parity (`#190`):** Refreshed `README.md` tool counts (`26/44/62`) and live `tools/list` byte sizes (`10,290/14,580/19,181`), retired legacy 1.x Python/SQLite notes in `docs/architecture.md`, and added automated Rust doc-parity tests.

## [2.7.0] - 2026-12-11

From an audit on Windows of whether Stele answers from a stale index without saying so (2026-12-11). With the installed 2.6.1, a commit or an uncommitted edit left `find_definition` answering `count: 0` with "Not defined or used in the 12 indexed files", which a weaker model reads as "this symbol does not exist"; only `ready` and `doctor` said `stale`. Indexing a folder on Windows never dropped its deleted or renamed files, and inside a git worktree `ready`, `doctor` and the CLI gave the wrong advice.

### Fixed

- **A lookup never answers from an index that is behind the project in silence.** Before `find_definition`, `find_references`, `impact_radius`, `coupling`, `search`, `search_text`, `agent_grep`, `query` or `map` answers (MCP and CLI; not in a worktree, whose overlay already re-checks every file), Stele compares the index with git's HEAD (read from `.git`; git is not run) and each indexed file's size and mtime (one listing per folder that holds indexed files; no file is opened). When HEAD moved since the index was built, either way (commit, checkout, rebase, branch switch), the folders the index covers are indexed again incrementally (unchanged files skipped, gone ones dropped, new ones added); after uncommitted edits, the edited and deleted files and the folders with new files of an indexed kind. The reply carries `index_refreshed`: "The index was behind HEAD (built at 4885a5da, HEAD is c52b0047); refreshed it in 140 ms (4 files indexed, 1 removed)." or "2 files changed, deleted or added on disk since the index; refreshed it in 38 ms (1 file indexed, 1 removed)." A refresh that does not finish within the lookup's wait (`STELE_FIRST_INDEX_WAIT_SECONDS`, 10 s) saves what it did and goes on as an index job; the lookup answers `isError` with `status: "building"`, the `job_id`, `index_behind` and `refreshed_so_far`, never from the old index. A refresh that fails leaves the answer from the old index with `index_behind` first in the reply (`warning`, `indexed_head`, `indexed_ago`, `head`, `commits_ahead_of_index` and `commits_only_in_index` from `git rev-list` when git is there, `files_changed`, `fix`), and a "not found" `guidance` starts with the same warning. The MCP server sees a commit made in the middle of a session at the next lookup.
- **`ready --json` and `doctor` no longer say `stale`.** An index behind HEAD is `ready: true`, `state: "ready"`, `fix: null`, and the summary says where it is: `"1019 documents, 23544 symbols, indexed 3 h ago at commit 4885a5da; HEAD is now c52b0047: the next lookup refreshes it."` The keys of the line are unchanged, so an older Mem-Harness reads it as before.
- **Windows: indexing a folder left its deleted and renamed files in the index.** Stored paths use `\` on Windows and the drop compared them with `"src/"`, so `index src` after `git rm src/b.rs` kept `src\b.rs`, `find_definition beta` still answered from it, and `ready` said ready. Both sides are now compared with `/`. The CLI's unchanged fast path also treated a folder whose file was deleted as unchanged on every platform; it now drops it. Found the same mistake in `query`'s automatic `path_prefix` for large projects (the common prefix of the newest files was cut at `/` only, so on Windows it was always empty); it now cuts at either separator.
- **Advice inside a git worktree.** With the current directory in a linked worktree that has no index of its own, `ready` said `missing`, MCP `doctor` said `empty`, and CLI lookups failed `not_indexed` and created an empty `.stele-context/` there, although MCP lookups answered correctly from the main index plus the overlay. Now `ready` reports the main checkout's index (`"Worktree: lookups answer from the main checkout's index (1019 documents, 23544 symbols) plus the files that differ here, re-checked on every call."`), MCP `doctor` reports that index and adds `worktree` and `worktree_note`, CLI `doctor` adds `worktree` and reads the main store, and CLI read commands answer from the main index plus the overlay, as `--worktree` does, creating nothing in the worktree.
- Indexing one file (or a folder that is not all the index covers) no longer records the commit the index is built at: that made a moved HEAD look current after `get_context` indexed one file.

### Changed

- The `index` tool description says lookups refresh the index themselves; the `initialize` instructions say a lookup on an index behind HEAD or the files on disk refreshes it first. `SCHEMA_VERSION` is 2.7.0 (new reply fields).
- **A CLI lookup checks the index beside the store load.** Reading HEAD and listing the indexed folders runs on a second thread over the snapshot's document rows while the main thread parses the store; nothing is answered before both are done, and the look sees exactly what the check in a server sees. The MCP server has its store loaded already, so an MCP lookup pays the check in full before it answers (see Measured).
- **Loading a store does less.** Strings are moved out of the parsed JSON instead of copied (documents, chunks, symbols, edges), and the JSON parser copies each run between escapes as a slice of the input (one exact allocation for a string without escapes, no second UTF-8 check). A one-shot CLI command no longer frees its engine one allocation at a time just before the process exits; the store lock is released by the exit, as before. Every command that loads the store gains from the first two.

### Measured

- The freshness check alone on a current index, as first built (Windows 11, release build, generated Rust projects of 50 files per folder): about 6 ms on 1,000 indexed files and 55 ms on 10,000, plus 1 to 4 ms to read HEAD. The first design, one `fs::metadata` per file, cost 230 ms and 2.2 to 3.2 s on the same trees (Windows opens each file), so the check lists each folder once instead.
- For comparison, 2.6.1 on the 1,000-file tree: `index crates` with nothing changed 1.0 s, a CLI `find-definition` 0.33 s, cold index 35 s (10,000 files: 6 min).
- End to end, the CLI `find-definition` on 1,020 generated Rust files in 20 crates (Windows 11, release builds, a fresh git repository each, interleaved between the versions, medians; other builds were running on the machine, so single runs spread widely: minimum and maximum in brackets). Current index, 60 runs each: 2.6.1 61 ms (53 to 136), 2.7.0 52 ms (44 to 151); the first 2.7.0 build, with the check before the load and the old load, took 64 ms (54 to 184). 14 runs each: one commit touching 3 files: 2.6.1 69 ms (53 to 109) and answers from the old index; 2.7.0 336 ms (257 to 2,031) and answers from the refreshed one; 2.6.1 reaches the same answer only with `index crates` first: 446 ms in all (338 to 792). One uncommitted edit of 1 file: 2.6.1 60 ms (55 to 172), stale; 2.7.0 276 ms (187 to 1,424), refreshed; 2.6.1 with `index crates` first 386 ms (330 to 1,521). So a CLI lookup on a current index is no slower than 2.6.1's (the check runs beside the load, and the load is cheaper), and a refresh costs what the changed files cost plus about 200 ms to load and save the 1,000-file store.
- An MCP lookup pays the check in full: on the same 1,020-file tree, `find_definition` in a running server took 3.2 ms against 0.6 ms in 2.6.1 (100 interleaved calls in each server, medians; the first 2.7.0 build 3.85 ms), so about 2.6 ms per 1,000 indexed files on Windows.
- The benchmark gate (16 interleaved runs on one Linux runner; its fixture is 73 files in 14 folders): `search-keyword` medians, 2.6.1 against 2.7.0: with the check before the load 1.9 against 2.0 ms (p 0.000, failed; the check's own cost there, about 0.1 ms); with the check beside the load 1.6 against 1.7 ms (failed); with the loading changes above 2.4 against 2.2 ms (pass). Runners differ in speed from run to run, so compare within a pair. `index-warm` and `detect` pass in all three.

### Upgrading

Nothing to do. Stores written by 2.6 are read as they are; one written before 2.6 records no commit, so the first lookup indexes its folders again once and records HEAD. A harness that showed `stale` with an `index` fix now sees `ready` with a summary that says the next lookup refreshes it; the CLI `ready --json` line keeps its keys. Replies gain `index_refreshed` (after a refresh) or `index_behind` (first key, only when a refresh failed or is still running); nothing is removed.

## [2.6.1] - 2026-11-29

Owner decision: Stele 2.x is the Rust binary, and the old Python 1.x implementation is no longer used anywhere in this repository, not even as a test reference. The 1.x Python package still on PyPI is frozen, unsupported and not part of this repository. No feature of the binary changes; Python as a language Stele indexes is untouched.

### Removed

- **CI no longer installs Python.** The `rust.yml` step that installed `stele-context[mcp]==1.5.2` and PyMuPDF from PyPI is gone, and so is the "Same corpus versus Python 1.5.2" step.
- **`stele-bench versus`** (timed the binary against a running 1.5.2) and its Python locator (`src/bin/stele-bench/python.rs`, `versus.rs`).
- **Tests that started Python:** `tests/mcp_parity.rs` (every MCP and CLI call compared with a running 1.5.2 server, and the fifth verification round's items), `src/engine/parity_test.rs` (migration of a database written by 1.5.2; the CLI and tool suites on a one-file project), `src/oracle.rs`, and the unit tests that compared with Python: the semantic fingerprint, query identifier extraction, argument binding of every tool, `doctor.python` against a started interpreter, reading a SQLite table written by Python's `sqlite3`, and zlib bytes against Python's `zlib` (the Rust compress/inflate round trip stays).
- **1.x release documents:** `release/pypi-1.5.3/NOTICE.md`, `docs/release-automation.md`, `docs/grok-build-release-capabilities-request.md`, and the 1.x half of `docs/release-2.0.md`. No document points at the deleted `python-legacy` branch any more (old entries below keep their wording).

### What still guards behaviour

- The recorded goldens stay as fixed fixtures and are checked by `cargo test` without Python: chunks and symbols against `parity/goldens/fixtures.json`, media indexing against `parity/goldens/media.json`, and the rich 13.9.4 / flask 3.1.0 round trips when `scripts/fetch_corpora.sh` has filled `parity/.cache`.
- Speed: the B1 fixed speed floor (`stele-bench floor --check-floor` against the recorded medians in `bench/baseline/summary.json`, on Linux, macOS and Windows) and `benchmark-gate` (each pull request against its base, 16 interleaved runs). A release still must not get slower.
- **New: `tests/no_python_reference.rs`** fails if a workflow, `src/` (the benchmark tool included), `tests/` or `scripts/` installs or starts a Python interpreter or uses the 1.x package, or if any file but this changelog names the deleted branch.

### Changed

- `SECURITY.md`: 1.5.x is not supported. `STABILITY.md` no longer lists the 1.x Python classes. `llms.txt` said 2.3.0; it says 2.6.1.

## [2.6.0] - 2026-11-29

From a field report of two days on a 400,000-line Rust workspace behind Mem-Harness, with up to sixty agents: the index there was empty, `find_definition` answered with zero definitions, and twelve agents read that as "the symbol does not exist". [MIGRATION.md](MIGRATION.md) lists each change against 1.5.2. Also in this release: friction from an A/B run on a 4k-line Python project (agents with and without the tools, 2026-11-21), and from one renaming a class across sqlglot (2026-11-22).

### Added

- **An empty index never answers like a real one, and builds itself.** The first lookup (`find_definition`, `find_references`, `impact_radius`, `coupling`, `search`, `search_text`, `agent_grep`, `query`, `map`) on an index with no documents starts indexing the project's source folders in the background: the top-level folders that hold a file git tracks with a programming-language extension, read from `.git/index` (the whole project without git). It waits up to 10 s (`STELE_FIRST_INDEX_WAIT_SECONDS`); a small project is indexed by then and the lookup answers, with `index_built` saying so. Otherwise the reply is an error (`isError: true`) with `status: "building"`, the `job_id` and the call that waits for it. While a build runs, every tool that reads the store answers that way at once instead of waiting on the store. A lookup about a path the index does not cover (`document_path`, `path_prefix`, `map path`) says so and gives the `index` call for that path; `get_context` on a file not yet indexed indexes it and answers. On a CLI lookup against an empty store the command fails (`not_indexed`) with the `stele-context index` command to run. "Not found" now only means "indexed, and not there", and its `guidance` says where it looked ("Not defined or used in the 1019 indexed files under crates, games, tools").
- **Indexing is a job.** The MCP `index` call runs on its own thread with its own handle on the store, and blocks until it ends by default (the host moves a long call to the background and tells the agent when it returns). `waitSeconds` returns early with `job_id`; the new tool `job_status {job_id, waitSeconds}` waits until the job ends (cap 6 hours) or, with `waitSeconds: 0`, reads its progress at once. Every reply carries `status` (`running`, `completed`, `failed`, `cancelled`, `not_found`), a one-line `summary` and `progress` (files done, total, seconds), beside the usual index result. A job has a time limit (`STELE_JOB_LIMIT_SECONDS`, default 6 hours); at the limit, or when the server shuts down, it stops after the current file and saves what it indexed, so the next `index` skips those files. With a `progressToken` the server sends `notifications/progress` once a second. `index` no longer requires `paths`: the default is the source folders above.
- **`stele-context ready [--json]`.** One line, exit 0 whatever the state: `{"tool":"stele","version":"2.6.0","ready":false,"state":"empty","summary":"0 documents indexed; the first lookup starts indexing crates, games, tools.","fix":"stele_index paths=[\"crates\",\"games\",\"tools\"]"}`. States: `missing`, `empty`, `building` (an index job's heartbeat, `store/job.json`, is fresh), `stale` (git HEAD moved since the index was built), `ready` (counts and age), `damaged`. It reads `store/summary.json`, a small file written at every save, never the snapshot: 31 ms on a 112 MB store.
- **`map path=<file>`: a file's outline.** Every definition in the file with `start` and `end` lines (and `in` for a member), so an agent reads only the lines it needs instead of a whole 3,000-line file.
- **`STELE_WORKTREE_ROOT`** sets the worktree once for the server's session; read tools answer for it without `worktree_root` on each call (a call's own `worktree_root` still wins).
- **`readOnlyHint`** annotations in `tools/list` on every tool that changes nothing outside Stele's own index.
- **`named_in.variants`: the dispatch spellings of a CamelCase name.** sqlglot finds a generator method by `f"{node.key}_sql"` (the lowercased class name) and spells SQL names from the class name, so renaming `StrPosition` must also change `def strposition_sql` and `"STR_POSITION"`; `named_in` had nothing for it. For a name of two or more CamelCase words, `find_references` and `impact_radius` now scan every indexed file (code, strings and comments) for the lowercase joined form (`strposition`), snake_case (`str_position`) and UPPER_SNAKE (`STR_POSITION`), as a whole word or one `_`-separated part of an identifier (`strposition_sql`, `build_locate_strposition`). Each hit gives `path`, `line`, the `variant` it matched (`also` for more forms on the line) and `defines` when the line defines an identifier holding it. Definitions come first, then the first line of each form not yet shown, then one line per file; 20 lines are listed (`omitted`, `by_variant`; `full=true` or CLI `--limit 0` lists all on `find_references`). Forms under 6 characters and lowercase forms that are common words (`timestamp`, `update`) are not scanned. On sqlglot, `StrPosition` gives 65 lines in 23 files, led by `dialect.py:1608`, `generators/duckdb.py:2814` and `generators/tableau.py:43` (`defines: strposition_sql`) and `tests/dialects/test_dialect.py:2675` (`STR_POSITION`); 2.5 gave none. An `unreferenced` symbol with variant lines gets a `note` that a dispatch by a built name may reach it.

### Changed

- **`doctor` is short by default**: `state`, `summary`, `fix` (as `ready` gives them), the index age and the four questions to ask Stele, in about 600 bytes. `full=true` is the whole 2.5 report.
- **Hints fit the session.** Every hint, piece of advice and ready-made next call (doctor's next steps and ritual, Tier-2 advice, the guidance of an empty lookup, `query`'s next steps, error hints, the `initialize` instructions) names only tools the session has: none switched off by `STELE_TOOLS`, `STELE_DISABLE` or the AGENTS.md block, none outside the `STELE_MCP_MODE` catalogue (lite has no `rebuild_symbols`). Under `MEM_HARNESS=1` the `mcp_config` block and `recommended_mcp_mode` are left out, and with `MEM_HARNESS_TOOL_PREFIX` tools are named as the agent sees them (`stele_index`). A test walks every hint against each disabled group.
- Tool descriptions lead with the question an agent asks: "Where is X defined?", "Who uses X? Is X dead?", "What breaks if X changes?", "What is in this file?", "Is the index ready?". Lite `tools/list` is 10,307 bytes (2.5: 9,948) with `job_status` and the annotations.
- The store records the git commit it was indexed at (`indexed_head`) for `ready`'s stale check.

### Fixed

- **`doctor`'s duplicated key and "0 seconds ago".** `index_health` carried `seconds_since_last_index` twice, and an index never built showed `0.0` beside `latest_indexed_at: null`. One key now, `null` when nothing was indexed.
- **`get_relevant_kv` scored 0** on a store read back from disk (another process had written it): the snapshot does not keep a chunk's hex signature. It is made again from the chunk's text.
- The store-busy hint spoke of SQLite; the store is JSON files.

- **Python uses that are not calls.** `find_references` read Python through 1.5.2's `ast` walk, which records a name load and a called attribute only: `exp.StrPosition(..)` was a reference, but not `exp.StrPosition` as a dict key (`TRANSFORMS = {exp.StrPosition: ...}`), an annotation (`-> exp.StrPosition`), the head of a chain (`exp.StrPosition.from_arg_list`) or a tuple element, and a chunk that is not a valid module (cut inside a dict) kept only its definitions and imports. On sqlglot, `find_references StrPosition` listed 9 of the 40 code lines `grep -w` finds, in 7 of 27 files; it now lists all 40 in all 27 (the same for `strposition_sql`, `from_arg_list` and `TRANSFORMS`). Each Python chunk that holds the name is read again at query time, and its rows replace the stored ones for that chunk: every attribute name (kind `attribute`), a module or class level assignment target, every name of a chunk that is not a valid module, and each name of a parenthesized `from m import (..)` on its own line, with its scope (a use inside the symbol's own class is a `self_reference`). Not counted: the defined name of a `def` or `class`, parameters, `as` targets, keyword-argument names, import module paths, a function's local assignment targets, strings and comments. The index keeps 1.5.2's rows: storing these uses (40k more rows on sqlglot, a 20% bigger store) made every command that loads the store slower, keyword search by about 3% on the benchmark gate. Edges, and so `impact_radius` and `coupling`, are unchanged.

- **`worktree_root` on a project below the server's directory.** The server ran in a parent folder that is not a git checkout, and `find_references {"symbol": "IndexSchema", "worktree_root": "<that folder>/ABTest-MiniSQL-WithTools"}` answered "is a git checkout but this project (...) is not. Run the server in that checkout instead." The agent spent a retry. A path inside the server's own directory (a checkout below it, or any folder in it) now answers from the main index, which already holds those files (`overlay_files: 0`). A linked worktree of the server's own repository, including one inside the main checkout (`.claude/worktrees/<name>`), still gets its overlay. A git checkout outside a non-git server directory gets one line that names the checkout to start the server in.
- **`find_references` counts.** `total` counted the definitions with the references (`TableAccess`: one use, `total: 2`). It now counts the references only. Two uses on one line are one row (`Join(..), Join(..)` gave two identical rows). A use inside the symbol's own definition (a recursive call, a class built in its own method, `Vec<Tree>` inside `struct Tree`) is listed under `self_references` and is not a reference: a symbol that only names itself is `unreferenced`, with a `self_note`. Python uses the parser's scopes; Rust, JS/TS, JVM, Go, C, C#, Swift and PHP use the definition's braces (a span that cannot be told leaves every row a reference). With more than one definition of the name nothing moves, since a use inside one may reach another.
- **Generated files in the index.** `wikifier init` puts its dashboard (`index.html`, about 11k tokens) and state files in the project root, and a project-wide `index` picked them up. A directory walk now skips Wikifier's files in a directory that holds Wikifier state (`file_health.json`, `map_paths.txt` or `.wikifier_staging/wk_cache`): `file_health.json`, `file_health.md`, `library.md`, `pending_updates.md`, `map_paths.txt`, `monitored_paths.txt`, `exclude_patterns.txt`, `journal/`, `Logged_issues/`, and `index.html` when its title names Wikifier. A file or directory named explicitly is still indexed.
- **Gitignore below and above the walked directory.** Only the walked directory's own `.gitignore` applied, so `index src` in a repository skipped none of the root `.gitignore`'s rules, and a project indexed from a parent folder kept its `__pycache__` and `*.db`. A walk now applies every `.gitignore` below it to its own subtree and, inside a git checkout, those of the directories above it up to the checkout root; a deeper file's match wins. `respect_gitignore = false` still turns all of it off.

## [2.5.0] - 2026-11-15

What the compiler cannot see, from an M5 review of a large Rust workspace. [MIGRATION.md](MIGRATION.md) lists each change against 1.5.2.

### Added

- **Struct fields are symbols.** The named fields of Rust structs, unions and enum variants are definitions of kind `field`, with their owner (`Index`, `Shape::Circle`). `.name` not followed by `(` is a `field_access` reference, and a field named in a struct literal or pattern (`Index { tasks: x }`, `Index { tasks, .. }`) is a `struct_field` reference. `find_references tasks` answered `not_found` before; on a large Rust workspace, "find every place a reference is added or dropped" on four fields took five greps. Now each row has `owner` where the line names the type (`self.tasks` inside `impl Index`, `Index { tasks }`, `Self { tasks }`) or `name_only: true`, and `write: true` when the line assigns the field, borrows it `&mut` or calls a mutating std method on it (`push`, `insert`, `remove`, `retain`, `clear` ...). Owned rows come first, grouped by owner; `fields` counts rows per owner and name-only rows, and says which types a name-only row may belong to. `owner=T` (CLI `--owner T`) keeps one type. Field and mention rows of a field name are capped at 50 (`fields.omitted`; `full=true` or CLI `--limit 0` lists all), so `id` answers in 77 KB on a large Rust workspace instead of 1,020 KB.
- **`named_in`** on `find_references` and `impact_radius`: the files of other languages (Python scripts, Markdown, TOML, JSON) and the Rust string literals that name the symbol as a word (or its kebab-case form, `--all-languages`), as a count per file and the first three lines. On a large Rust workspace, `find_references model_export` (a module, and a tool that `scripts/export_check.py` calls by string) lists 14 files and 38 lines: the script's 12, `docs/design/EXPORT.md`'s 8, the tool tables in `authority.rs`, `tools.rs` and `toolkits.rs`; 2.4 listed the two code paths only. Skipped, with the reason, for names under 4 characters and for one plain word (`tasks`, `Index`); `named_in=true` scans anyway, `named_in=false` leaves it out. The verdict does not change; an `unreferenced` symbol that `named_in` finds gets a `note` that a script or a dispatch by string may reach it.

### Changed

- Tool descriptions and the `initialize` instructions say what `find_references` covers (fields, `named_in`) and what it does not (type inference across receivers; fields a macro generates). Lite `tools/list` is 9,982 bytes (2.4: 9,732).
- More Rust symbol rows: on a large Rust workspace (1,772 files) 302k instead of 248k (14.5k field definitions, 40k field uses), 309k edges instead of 305k, and a fresh snapshot of 126 MB instead of 115 MB. Indexing `crates/app/src` takes about 10% longer (fastest of five interleaved runs on a busy machine: 11.8 s against 10.7 s). A store written with older rules re-extracts its Rust chunks the first time it is opened in full.
- A field use links an edge only to a field defined once, and other references never link to a field. `search` and `query` do not put a chunk first for defining a field.
- Rust tokens borrow the text they were read from instead of allocating a string each.
- Tests use a unique temporary folder per call: the process id, a per-process counter and the time. Two tests in one process no longer share a folder inside one Windows clock tick.

## [2.4.0] - 2026-11-11

Fixes from M5 lanes on a large Rust workspace, where Stele "mostly lost to grep". [MIGRATION.md](MIGRATION.md) lists each change against 1.5.2.

### Added

- **`worktree_root`** on the read tools (`search`, `agent_grep`, `search_text`, `query`, `find_definition`, `find_references`, `impact_radius`, `coupling`, `get_context`, `map`, `stale_chunks`, `get_search_history`, `get_session_read_files`; HTTP too), and `--worktree PATH` on the CLI read commands. The answer is the one an index of that git worktree would give: the main index plus an in-memory overlay of the files that differ there (new and changed files re-indexed, deleted ones dropped). Every call re-checks the tree by size and mtime, then the content hash, so answers are as current as grep; nothing is written to the main index. Replies add `worktree` and `overlay_files`. The overlay's file stamps are kept in `<storage>/overlays/<hash>/overlay.json` so a new process does not hash the tree again; overlays of removed worktrees are pruned. A path that does not exist, is relative, or is not a checkout of the same project (git common dir) gets a one-line error that says what to pass. A server started inside a linked worktree that has no index of its own answers the read tools for that worktree from the main checkout's index. A fresh `git worktree add` gives every file a new mtime, so the first call reads both checkouts' git indexes (versions 2-4, no `git` process): a file whose stamp matches its worktree index entry, naming the same blob as main's entry for a main file still as the base indexed it, is unchanged without being read. Racily clean entries, a split index or no git fall back to reading and hashing on up to 8 threads. On a large Rust workspace (1,576 indexed files, one server for main) the first call on a fresh worktree takes 0.7-0.9 s (1,575 files proven by the git indexes; only the edited files are read and re-indexed) and later calls 0.1 s; reading every file instead took 20-37 s on a fresh checkout. `overlay.json` records what the last sync did (`last_sync`).
- `macro_rules!` definitions are symbols (kind `macro`), and `name!(..)` invocations are references, so `find_definition` and `find_references` work for macros.

### Fixed

- **False "unreferenced".** Rust calls were not references at all: `find_references human_took_controls` on a large Rust workspace answered `unreferenced` although `game_frame` calls it four times. Calls (`name(..)`, `name::<T>(..)`), method and associated calls (`.name(..)`, `Type::name(..)`) and macro invocations are now recorded, and for a Rust symbol every other code line that names it (comments and strings skipped) is a reference row with its `kind`. On a sample of 20 functions and macros from a large Rust workspace, `find_references` found 29 of the 208 lines `grep -w` finds; it now finds 185, and the other 23 name the symbol only inside a string. False `unreferenced` or `not_found` verdicts went from 12 to 0.
- Rust definitions 1.5.2's line patterns missed: `pub(crate)` / `pub(super)` items, `const fn`, `unsafe fn`, `extern "C" fn`, `union`, `type` aliases, `mod`, `const` and `static` items. `find_definition game_rolled_back` (a `pub(crate) fn`) found nothing before.
- **`search` ranks the definition first.** The chunks that define a name the query spells out come first (`source: "definition"`, `defines` lists the names; the one defining most of them, a type or trait before a function, at most 3), and rows leave out their `edges` block unless `include_edges=true`. "Game trait use_assets" on a large Rust workspace now answers `crates/app/src/game.rs` first in 7.0 KB; 2.3 ranked three test files first, never listed `game.rs`, and answered in 39.6 KB with 496 edge entries. `query` gets the same ranking. `definitions_first=false` gives the old order.
- The `bulk_store_summaries` input schema had `"type": "object of chunk_id to string"`; the Anthropic API rejected it and Claude Code left the tool out. It is now an object of strings (`bulk_store_embeddings`: an object of number arrays), and a test checks every schema type.

### Changed

- Tool descriptions and a second `initialize` instructions line say when Stele beats grep (where a symbol is defined, every use with a dead-code verdict, what a change breaks) and when grep is the better tool. Lite `tools/list` is 9,732 bytes (2.3: 8,623).
- More Rust symbol rows: on a large Rust workspace, 212k instead of 129k (64k method calls), 239k edges instead of 158k; a fresh snapshot is 96 MB instead of 70 MB. A store written with older rules re-extracts its Rust chunks the first time it is opened in full (6.5 s once on a large Rust workspace). A method or associated call links an edge only when its name is defined once.
- Edge building is faster: the module-path matching and test-file pass no longer rebuild strings per document; on a large Rust workspace's 212k symbols it takes 0.45 s (0.82 s with the same rows before the change).

## [2.3.0] - 2026-11-05

Symbol accuracy fixes from a live test of a large Rust workspace (B5, B6). [MIGRATION.md](MIGRATION.md) lists them against 1.5.2.

### Fixed

- Symbol line numbers are file lines. They were counted from the top of the chunk, as in 1.5.2: `crc32` at line 37 of its file was reported at line 1, and a trait at line 128 at line 70. Each chunk now records where its lines sit in the file, so merged chunks map correctly too. The compact `find_definition` signature is the definition's own line, not the chunk's first line that names the symbol. A store from before 2.3 is converted the first time it is opened in full; on a large Rust workspace (1,411 files) that one open took 3.4 s.
- Rust references follow grouped and nested `use` imports, `crate::a::B` and `module::item` paths, and type names in code (`dyn Trait`). On a large Rust workspace, `find_references` found 21 of 21 `.rs` files for `WorldWrite` (14 before), 7 of 7 for `crc32` (4), 17 of 17 for `hash_str` (6) and 21 of 21 for `GameWorld` (5; the 22nd mentions it only in comments and a string). Every reported line names the symbol.
- `find_references` keeps to the languages the symbol is defined in: a Rust `crc32` no longer lists 9 Python `zlib.crc32` calls. `other_language_references` counts what was left out; `all_languages=true` (CLI `--all-languages`) lists everything.
- `find_references` rows show the line that names the symbol instead of the first 200 characters of the chunk; `full=true` gives the 1.5.2 row. With the better recall, `WorldWrite` answers in 9.9 KB (56 rows in 21 files); 2.2 listed 15 rows in 6.2 KB.

### Changed

- More symbol rows for Rust: on a large Rust workspace, 111k instead of 71k, and the snapshot is 59 MB instead of 43 MB. A cold index of a large Rust workspace takes 16.0 s instead of 15.0 s, and a CLI `find-references` 0.43 s instead of 0.29 s (most of it is loading the snapshot). Through MCP, `find_definition` takes 0.5-0.7 ms and `find_references` 1.4-2.7 ms (2.2: 0.4-0.7 and 0.7-1.3 ms).

## [2.2.0] - 2026-11-05

Fixes for what slowed agents down or cost them tokens in a two-agent run on this repository. [MIGRATION.md](MIGRATION.md) lists each change against 1.5.2.

### Fixed

- Two agents' MCP servers, and the CLI, can share a project. A server holds the store only during a tool call and reloads it when another process wrote it. 2.1 held it for the server's whole life, so a second server's first tool call (or `stele-context stats`) waited until the first server exited.
- An agent is never blocked by its own `index`. Index-time locks yield to an explicit `acquire` by any agent, are never written over an explicit lock, and show `"auto": true` in `status`.
- Every tool in every mode has a real `inputSchema` (types, `required`, allowed values) and a one-line description, generated from the argument table the server binds calls with. Lite listed no arguments, and standard and full listed wrong ones for some tools (`find_definition` showed `path` and `query`, not `symbol`).
- `map` applies `max_documents` and `max_annotation_chars`; `history` applies `limit` and `document_path`.

### Changed

- Compact results by default for the tools that ran past 10 KB. On this repository (202 files): `find_definition` 60.7 KB to 0.5 KB, `search` 101.2 KB to 8.4 KB, `search_text` 21.9 KB to 8.6 KB, `agent_grep` 29.4 KB to 7.2 KB, `map` 25.3 KB to 6.7 KB, a re-`index` 15.2 KB to 0.1 KB, `detect_changes` 6.0 KB to 0.2 KB, `history` 12.2 KB to 0.3 KB, `get_notifications` 30.1 KB to 2.9 KB. `full=true` (or the 1.5.2 argument value) returns the 1.5.2 result. `get_context` still returns the text it was asked for. The CLI is unchanged.
- Speed: indexing this repository through MCP went from 3.4 s to 1.3 s on Windows. The coordination file is read and written once per index, not once per file, and chunk signatures count trigrams and words by sorting instead of hashing (same values, about 3x faster).
- Each MCP message is written with one write, and the store-open thread pages in the tool list and a reply buffer while the client is on `initialize`, so the larger list does not slow the first `tools/list`.
- The benchmark gate times a reply from the moment its line arrives, before the bench's own JSON parser reads it, and its reader touches its buffer first; reply sizes are still reported.

## [2.1.0] - 2026-11-05

Closes the gaps against the PyPI 1.5.2 package. [MIGRATION.md](MIGRATION.md) lists what still differs and why.

### Fixed

- Standard and full MCP tools do the work (`prune_history`, `rollback`, `prune_chunks`, `list_sessions`, `rebuild_symbols`, `stale_chunks`, `get_dynamic_symbols`, `list_agents`, `get_notifications`, `environment_check`, `clean_bytecache`, `bulk_store_embeddings`, `bulk_store_chunk_agent_notes`, `get_chunk_history`, `batch`, and the 18 old singleton names).
- `migrate` copies a 1.5 SQLite store into the native store without modifying it.
- `.stele-context.toml` keys are applied, including top-level keys in a file without a `[stele-context]` table.
- A folder with no `.git` or `.stele-context.toml` has no project root, as in 1.5.2: absolute paths, `project_root` null, no new-file scan. The working directory is resolved (`Path.cwd().resolve()`).
- Tool arguments are accepted and rejected exactly as by the 1.5.2 functions; a rejected call gets an error that names the field and the arguments to retry with, and `isError: true`.
- Search matches 1.5.2: BM25 over non-empty chunks, `symbol_boost` rows, the proximity nudge, `path_prefix` ranking, `compact` / `max_result_tokens` / `return_response_meta`. `query` takes all of its 1.5.2 arguments.
- `agent_grep` counts every occurrence and collapses repeated excerpts (`also_in`); `search_text` walks chunks in 1.5.2's order and finds overlapping hits; `document_path` is normalized.
- Dynamic symbols appear in `find_references` and in `symbol_rows`; `register_dynamic_symbols` honours `role`.
- Tier 2 counts summaries, embeddings and `llm_embed` vectors; empty embedding vectors are rejected; `llm_embed` takes exactly 32 fingerprint values; memory chunks keep 1.5.2's fields and are reported by `detect_changes`.
- `doctor` `map_preview.total_tokens` is the project total; `index.max_level`, `index.avg_connections`, `search_quality.hnsw_span`, `insert_count` and `kv_cache_size_bytes` come from a real graph and KV files, computed the 1.5.2 way. `doctor.python` is read from the host interpreter's files; no Python is started.
- `get_search_history` returns 1.5.2's rows and keeps them across processes.
- Index locks without git are kept in the store; walked files come back in 1.5.2's path order (case-insensitive on Windows); CLI `annotate` requires `--type` and `--content`; the CLI applies 1.5.2's flags on `search`, `query`, `impact-radius`, `coupling`, `agent-grep`.
- Speed: release builds use fat LTO and one codegen unit (a 2.4 MB binary instead of 3.8 MB, faster process start); the MCP server opens the store on the first tool call; the graph uses heaps and is updated in place on Tier-2 writes, and its numbers are cached across processes.

### Added

- MCP tool groups (the IronAdamant suite convention): `core`, `index`, `search`, `symbols`, `embeddings`, `notes`, `locks`, `messages`, `kv`. An agent picks them per project with `stele:` lines in the `agent-tools` block of the project's AGENTS.md; `STELE_TOOLS` / `STELE_DISABLE` override per key and combine with `STELE_MCP_MODE`. Hidden tools leave `tools/list` and return a one-line `isError` naming the switch. AGENTS.md is re-checked (size and mtime) on every request, and `notifications/tools/list_changed` is sent when the list changes (`tools.listChanged: true`). A bad env value exits 2 with one stderr line; a bad AGENTS.md line is a warning in the `initialize` instructions and `doctor`. With nothing set, `tools/list` is byte-identical. See README "Tool groups" and "Choosing groups".
- `initialize` returns `instructions`: one line with the groups that are on and how to change them.
- [MIGRATION.md](MIGRATION.md): 1.5.x Python (PyPI, `python-legacy`) to 2.x Rust.
- `tests/mcp_parity.rs` (replaces `scripts/mcp_parity.py`) and `stele-bench versus` (replaces `scripts/versus_152.py`), both in Rust. Python stays only as the 1.5.2 reference in tests.

## [Unreleased]

### Changed

- `main` is the Rust 2.0 crate only. The Python 1.x package, its tests, and `publish.yml` are on the `python-legacy` branch. PyPI 1.5.x is unchanged. v2 tags still publish Rust binaries and do not upload a wheel.

## [1.5.3] - 2026-11-04

1.5.3 points at the Rust 2.0.0 binaries. No Python feature changes.

`pip install stele-context` stays on this 1.5 line. The supported release is the Rust binary at https://github.com/IronAdamant/stele-context/releases/tag/v2.0.0 (`scripts/install.sh`, `scripts/install.ps1`, or the release assets). The `stele-context` command from this sdist prints that URL on startup.

## [1.5.2] - 2026-11-03

### Fixed
- **MCP 2.x**: a fresh `pip install stele-context[mcp]` of 1.5.1 resolved `mcp` 2.3.0 and the stdio server crashed with `'Server' object has no attribute 'list_tools'`. The server now speaks both the mcp 1.x decorator API and the mcp 2.x `on_*` handler API. Checked on mcp 1.30.0 and mcp 2.3.0 with `initialize`, `tools/list`, and `tools/call`.
- **Non-git indexes**: folders without `.git` all stored their index in `~/.stele-context/`. A `.stele-context.toml` file, which may be empty, now marks a project root. Walking up from the working directory, the nearest `.git` or marker wins. With neither, the global fallback is unchanged.
- **PDF indexing**: PDF files are read as raw bytes. Decoding them as text and passing the string to PyMuPDF made `fitz.open` treat that string as a filesystem path and crash. A string is opened as a path only when it is an existing file.
- **C# symbols**: `.cs` files use a C# extractor. Method declarations are definitions. Calls such as `return Compute(a)`, `await SaveAsync(x)`, and `throw new InvalidOperationException(...)` are references.
- **Windows CI**: close SQLite storage before tempdir cleanup in `run_eval_suite` (WinError 32 on `stele_context.db`).

### Added
- **Swift symbols**: `.swift` files yield definitions for `class`, `struct`, `enum`, `protocol`, `extension`, `func`, and `actor`, so `find_definition` resolves names such as `ViewController`. Optional tree-sitter chunking maps `.swift` through `tree-sitter-swift` (`EXT_TO_GRAMMAR` / `DEFINITION_TYPES`). That package is in the `tree-sitter` and `all` extras.

### Changed
- The `mcp` and `all` extras require `mcp>=1.0.0,<3`. mcp 1.x and 2.x are in range. mcp 3 is not.
- Package author metadata is Aron Amos (aron.amos@ironadamant.com).
- LICENSE copyright line is `Copyright (c) 2026 Aron Amos`. The license remains MIT.

## [1.5.1] - 2026-08-01

### Changed
- Audit remediation: MCP schemas, query applied_defaults, CLI composite tools, docs honesty

### Added
- **Audit remediation (long-term):** `query` returns `applied_defaults`; optional `search_mode` / `compact` / `max_result_tokens` on `query`; full-mode MCP tool schemas for stdio discovery; thin CLI `query` / `find-definition` / `find-references` / `impact-radius` / `coupling`.
- Design-ceiling stamps in STABILITY + philosophy (dynamic synthetic edges, polymorphic lattice, name-homonym coupling as accepted limits).

### Changed
- CLI `detect --scan-new` defaults **true** (BooleanOptionalAction; `--no-scan-new` to disable); `detect_changes` `session_id` defaults to `"default"`.
- MCP `map` compact default **true**; agent docs document HTTP vs stdio dual envelopes and session_id/auto-index matrices.

## [1.5.0] - 2026-07-09

### Added
- **`stele-context init`** — first-run setup: gitignore-aware index, MCP lite config snippet, doctor `next_steps`, and recommended agent ritual.
- **Doctor guidance** — `doctor_snapshot` now includes `next_steps`, `recommended_mcp_mode` (lite), `recommended_ritual`, `mcp_config`, `token_savings` (avoided re-read estimate), and `enrichment_preview`.
- **`enrichment_plan`** — engine + CLI (`enrichment-plan`) + MCP tool listing hot chunks missing Tier-2 summaries by token mass.
- **`list_chunk_metadata`** — lightweight chunk listing (ids, paths, tokens, tier2 flags, optional short preview) for doctor/enrichment without loading full content.
- **`query` `suggested_next`** — sparse/empty composite retrieval returns actionable follow-ups (`agent_grep`, `detect_changes`, symbols).
- **JS/TS symbol golden fixtures** — alias (`const X = Y`), destructured `module.exports`, `export { A as B }`, and `exports.Name =` patterns covered by regression tests.
- **Search quality eval as product** — `benchmarks/eval_search_quality.py` supports `--search-mode`, `--tier2`, `--tier2-delta`, `--json`, and a recall gate; CI runs keyword + Tier-2 delta; tests in `tests/test_eval_search_quality.py`.

### Changed
- Next-stage agent path: init, lite default, Tier-2 loop, HNSW invalidation, search eval.
- **MCP default mode is `lite`** (was `standard`). Set `STELE_MCP_MODE=standard` or `full` for broader surfaces. Lite includes `enrichment_plan`, `bulk_store_summaries`, **`get_search_history`**, and **`get_session_read_files`** so the documented agent ritual works on the default surface.
- **Tier-2 invalidation** — `store_chunk` clears `semantic_summary` / `agent_signature` when `content_hash` changes; **`persist_chunks` / `sync_chunk_vector`** refresh HNSW so stale agent embeddings cannot keep ranking.
- Doctor and `enrichment_plan` use **metadata-only** chunk queries (not full content for every row).

### Fixed
- Eval path mapping on macOS (`/var` vs `/private/var`) so corpus recall metrics resolve correctly.
- HNSW/DB consistency after Tier-2 clear on content change (vector replaced with Tier-1).

## [1.4.4] - 2026-06-11

### Added
- **Stale editable-metadata detection** — new `check_stale_editable_metadata` (surfaced via `doctor` as `stale_editable_metadata`) flags an editable install of the project whose recorded dist version differs from `[project] version` in pyproject.toml. Code imports live, but pip and `importlib.metadata` report the install-time version until `pip install -e .` is re-run.

### Fixed
- **`check_stale_egg_info` is now anchored on pyproject.toml and catches orphaned egg-infos.** Previously an egg-info whose distribution was not installed was silently skipped, and one matching an equally-stale installed record passed the version comparison — both real-world outcomes of a package rename (a leftover `stele.egg-info` provided a phantom `stele 0.7.0` distribution to every Python process run from the project directory and was never flagged). Egg-infos are now also compared against `[project] name`/`version`: a name mismatch is flagged as `orphaned_name`, and a version that matches the installed record but not pyproject.toml is flagged as `stale_vs_project`. Behavior without a readable pyproject.toml is unchanged. Issues now carry a `reason` field.

## [1.4.3] - 2026-06-11

### Added
- **Stale egg-info detection** — `check_environment` (surfaced via `doctor`) now flags `*.egg-info` directories in the project root whose PKG-INFO version differs from the installed distribution. A stale egg-info silently shadows `importlib.metadata` for any Python process started in the project directory, making tools report old versions and metadata.

### Fixed
- **`.gitignore` filtering now works in plain folders without a git repo.** Previously the matcher only loaded from a detected project root (a `.git` directory), so indexing a non-git folder silently skipped `.gitignore` filtering. `expand_paths` now falls back to a matcher anchored at each indexed directory's own `.gitignore` when no project root exists. `respect_gitignore = false` disables both paths.

## [1.4.2] - 2026-06-11

### Changed
- README rewritten around the v1.4.x feature set: measured token-savings numbers (~60-token diffs for 1-line edits), a "Zero Dependencies, By Design" supply-chain section, expanded FAQ, corrected test/LOC counts, and a troubleshooting entry for legacy-cache `diff_exact: false`. Docs-only release so the PyPI project page shows the current README.

## [1.4.1] - 2026-06-11

### Fixed
- **`diff_since_cache` reconstruction is now offset-aware and usually hash-exact.** Cached text is rebuilt by padding to each chunk's `start_pos`/`end_pos` (chunkers strip content but offsets span the raw region), with multiple hash-validated candidates and a least-churn fallback for legacy rows. A one-line edit in a multi-chunk file now diffs as exactly +1/-1 with `diff_exact: true` instead of phantom blank-line edits at old chunk boundaries.
- `CodeChunker`: final chunk and line-fallback chunks now set `end_pos` from the raw region length (consistent with mid-chunks), so stripped trailing whitespace — including the file's final newline — is recoverable from offsets. New chunk IDs apply only when a file is re-chunked; legacy rows degrade gracefully to best-effort diffs.
- `merge_similar_chunks` joins with the true inter-content distance from offsets (`"\n" * gap`) instead of a hardcoded `"\n\n"`, keeping merged chunks reconstruction-faithful.

## [1.4.0] - 2026-06-11

### Added
- **Diff-since-cache** — `get_context` now returns `diff_since_cache` on changed files: a token-bounded unified diff between the cached version and what's on disk (pure stdlib `difflib`). Includes `diff_exact` (hash-verified reconstruction fidelity), `added_lines`/`removed_lines`, `diff_tokens`, and a `read_diff`/`reread_file` recommendation so agents read only the delta instead of re-reading whole files. New params: `include_diff` (default true), `max_diff_tokens` (default 2000). New module `context_diff.py`.
- **.gitignore-aware indexing** — directory expansion now skips files matched by the project root's `.gitignore` (supports negation, dir-only, anchored, `**` patterns; pure stdlib). Explicitly listed files always win. Config: `respect_gitignore` (default true) in `.stele-context.toml` or `Stele(respect_gitignore=False)`. New module `gitignore.py`.
- **Bounded history auto-pruning** — `change_history` is auto-pruned to `max_history_entries` (default 1000, 0 = unlimited) and `operation_log` (telemetry, previously unbounded) to 10x that after index/detect_changes operations. New `StorageBackend.prune_operation_log()`; engine `prune_history` now also compacts telemetry and reports `operation_log_pruned`.
- **Doctor growth alerts** — `get_db_health_snapshot()` (surfaced via `doctor`) now reports `table_rows` for change_history/chunk_history/operation_log/sessions and `growth_alerts` for oversized databases or unbounded history tables.

### Changed
- **Python 3.10+ required** — Python 3.9 is EOL; `requires-python` bumped, CI matrix now 3.10–3.14.
- `slots=True` on the hot `Chunk`, `IndexNode`, and `Symbol` dataclasses — meaningful memory reduction for large indexes.
- Dropped the third-party `tomli` fallback in `config.py` — stdlib `tomllib` on 3.11+, builtin minimal parser on 3.10. Zero-dep posture unchanged.
- Added explicit `[tool.ruff]` (target py310, pyupgrade + bugbear) and `[tool.mypy]` configs; fixed all resulting findings (deprecated `typing.Callable` imports, duplicate set members, unused loop variables, quoted annotations).

### Fixed
- Removed triplicated 1.3.3 entry in this changelog (release-script duplication).
- `.gitignore` now covers `.stele-context/` (the project's own index) and agent-run artifacts (findings/, journal/, etc.).

## [1.3.3] - 2026-05-15

### Changed
- Formalize Grok Build release automation (scripts/release.py + stele-context release command + improved PyPI workflow). Going forward, all releases will use this tooling to ensure consistent build, testing, tagging, and PyPI updates.

## [1.3.2] - 2026-05-15

### Fixed / Hardened — MCP Storm Resilience (Grok Build iteration)

- **Dynamic symbols are now fully live-visible** — `register_dynamic_symbols` (218 runtime symbols across 8 domains in the Phase 15 storm) immediately appear in `find_references`, `find_definition`, `impact_radius(symbol=...)`, and `coupling`. `runtime:{agent_id}:*` chunk_ids are now properly enriched with `"dynamic": true` and explicit `[dynamic/runtime symbol]` previews. Closes the "symbol_graph_not_live_updated" gap (0 hits for 37 symbols).
- **`llm_embed` + adversarial fingerprint hardening** — 115 oscillating/near -1.0 32-dim fingerprints from SteleBulkDynamicAnnotationStorm.js no longer produce NaN/inf vectors or corrupt the HNSW index. All values are now clamped to `[-1.0, 1.0]` with safe fallback; invalid inputs are sanitized. Eliminates "Connection closed" / server restarts during bulk Tier-2 storms.
- **Bulk operations now resilient at 100–600+ items** — `bulk_store_embeddings`, `bulk_store_summaries`, `bulk_store_chunk_agent_notes`, `bulk_annotate` (620 annotations), and `document_lock` (28 contended acquires with force + TTL) use per-item try/except + partial success reporting. Large batches no longer timeout, partial-fail the whole operation, or drop the MCP transport.
- **`document_lock` conflicts + reap fixed under overlap** — `conflicts` action and `reap_expired_locks` now correctly surface and clean contended/expired locks even with region-overlapping claims and 5+ concurrent agents. `annotations` search/update on chunk targets and `prune_chunks`/`rollback`/`remove` on 30 storm documents no longer produce orphan-chunk errors or server crashes.
- **`impact_radius` summary mode + `map` safety** — `summary_mode=true` (with `top_n_files` and `significance_threshold`) now reliably produces bounded output instead of 193k+ char dumps. `map` with `path_prefix` on high-churn directories (mcp-stress storm) no longer crashes the server.
- **MCP server stability** — Stronger exception boundaries in `mcp_stdio.py` / `mcp_server.py` + tool dispatch prevent transport drops during exhaustive 42-tool campaigns (ExhaustiveMCPToolExerciser + CrossMCPConsensusSelfHealingOrchestrator + 200+ file refactoring waves in RecipeLab_alt Phase 16).

**All 42 MCP tools** (index, search*, agent_grep, find_*, impact_radius, coupling, annotations (6 actions), document_lock (7 actions), llm_embed, bulk_*, register/remove_dynamic_symbols, prune_*, etc.) are now production-hardened for long-running autonomous multi-agent refactoring and stress loads.

This release closes the definitive reproduction case from `MCP_Findings/stele-context_open.md` (renamed `_closed`).

**This iteration was handled by Grok Build.**

## [1.3.1] - 2026-04-29

### Fixed
- **`get_context` AttributeError** — `StorageBackend` was missing the `get_recent_search_for_file` delegation, causing `get_context` to raise `'StorageBackend' object has no attribute 'get_recent_search_for_file'` over the MCP boundary. Added the forwarding method to `storage_delegates.py`.
- **`history` payload overflow when filtered by `document_path`** — the `limit` parameter capped row count but each row's `summary` JSON contained the full batch (e.g. all 31 files in an indexing session), making `history limit=5` return 60 KB+ payloads. When `document_path` is set, the response is now compacted to only the matching entry per category, with full counts preserved under `summary.totals`.
- **`detect_changes` unbounded response** — first scan after a large index returned 1,700+ lines and overflowed the MCP token cap. Added a `limit` parameter (default 200) that bounds the response per category (`unchanged`/`modified`/`new`/`removed`/`conflicts`); when a category exceeds the cap, `totals.truncated: true` is set with original counts. Full results are still persisted via `record_change` — only the response is bounded.
- **`coupling` generic-symbol pollution** — common names like `current`, `history`, `acquire`, `release`, `snapshot` produced 50+ false-positive coupled files because every shared symbol contributed equally to `semantic_score`. Per-symbol weight is now `1 / (1 + log2(file_count))` so a name defined in 1 file scores 1.0 while a name defined in 32 files scores ~0.17. Uniqueness counts are batch-fetched via the new `SymbolStorage.get_definition_file_counts(names)`.
- **`query` (composite search) ignored `path_prefix` for symbol_graph and text_match branches** — semantic search filtered by prefix but identifier lookups and grep results leaked unrelated files. All three sources now respect `path_prefix` consistently.
- **Doctor advice silent between 5% and 80% Tier-2 coverage** — `search_quality.advice` only fired below 5% (critical). Now emits a target-threshold warning between 5–80% suggesting `llm_embed` / summary population, distinct from the critical message.

## [1.3.0] - 2026-04-17

### Changed
- **⚠️ `search` default mode flipped from `hybrid` to `keyword`.** Behavior change for any caller that did not pass an explicit `search_mode`. BM25-only ranking is now the default for `Stele.search()`, the `search` CLI command, and the `search` MCP tool. Hybrid (HNSW+BM25) remains available via `search_mode="hybrid"` or `--search-mode hybrid`, but is only useful when Tier-2 agent-supplied summaries are populated — otherwise statistical signatures mis-rank. Aligns with the documented guidance that semantic search is a refinement layer, not a retrieval layer.
- **Docs** — CLAUDE.md no longer instructs agents to prefer Stele MCP tools over native Grep/Glob/Read. Stele's tools complement native tools; agents choose the right tool for the job.
- **`engine.py` split into 5 mixins.** The `Stele` facade now inherits from `_IndexMixin`, `_InfoMixin`, `_SearchMixin`, `_SymbolMixin`, `_LockMixin` (in `engine_<domain>_mixin.py`). engine.py shrank from 1450 → 463 LOC. Zero behavior change; all public method signatures preserved; zero new dependencies. Matches the existing delegate/mixin pattern used by `StorageDelegatesMixin`. Designed to reduce per-session context load for LLM maintainers.
- **MCP tool definition files renamed for clarity.** `mcp_tool_defs.py` → `mcp_tools_primary.py`; `mcp_tool_defs_ext.py` → `mcp_tools_symbols.py`. Inclusion criterion is now documented: symbol-graph tools live in `mcp_tools_symbols.py`, everything else in `mcp_tools_primary.py`. Internal variable `_TOOL_DEFINITIONS_CORE` → `_TOOL_DEFINITIONS_PRIMARY`; `TOOL_DEFINITIONS_EXT` → `TOOL_DEFINITIONS_SYMBOLS`. Public `TOOL_DEFINITIONS` export unchanged.
- **CLAUDE.md slimmed to invariants and workflow.** Historical design bullets (140+) moved to `docs/architecture.md#design-decisions-log`. CLAUDE.md now fits in ~150 lines: architecture diagram, load-bearing invariants, SQLite tables, module boundaries, agent workflow.
- **Version source of truth restored.** `stele_context/__init__.__version__` was stuck at `1.0.9` while `pyproject.toml` had advanced to `1.2.0`. Both now agree on `1.3.0`.

### Fixed
- **`Chunk._compute_semantic_signature` returns Python floats.** The normalized branch was returning `np.float32` values because `x / norm` preserves the numpy type. Fixes `test_returns_list_of_128_floats` and prevents downstream JSON-serialization surprises.

### Moved
- `_read_and_hash` moved from `engine.py` module scope to `engine_utils.py` as `read_and_hash`. Needed for both `engine.py` and the new mixin modules without creating import cycles.

## [1.2.0] - 2026-04-15

### Added
- **Doctor DB health & search quality** — `doctor_snapshot` now includes `db_health` (WAL size, busy ratio, recommended action) and `search_quality` (Tier-2 coverage, HNSW span, advice).
- **Search result provenance** — `search` results now include `source` (`hnsw`, `bm25`, `symbol_boost`) and `tier2_present` so callers can see why each result ranked where it did.
- **`file_dependencies` fallback graph** — New table stores file-level import dependencies extracted from symbols. `impact_radius` now unions the symbol-edge graph with `file_dependencies` when the symbol graph is sparse, eliminating zero-result false negatives for heavily-imported modules.
- **Barrel-module expansion** — `extract_file_dependencies` detects re-exported symbols and creates synthetic barrel edges, enabling `impact_radius` to trace one hop through intermediate index files.
- **Time-decayed staleness** — `propagate_staleness` now stores `stale_since` timestamps. `stale_chunks` accepts `max_age_seconds` (default `None`) to ignore ancient transitive staleness.
- **`query` smart defaults** — `query` now auto-enables `working_tree` when `session_id` is provided and the git working tree is dirty. On projects with >500 files, it auto-restricts `path_prefix` to the most recently modified 25% unless the query contains global-scope keywords.
- **Operation telemetry (`operation_log`)** — Zero-dependency observability table tracks every tool invocation (success, error type, duration). Wrapped via `build_tool_map` so both HTTP and stdio MCP servers log automatically.
- **Self-healing error hints** — MCP servers now append an actionable `hint` field to error responses for known failure patterns (SQLite busy, empty impact radius, low HNSW signal).

### Changed
- **MCP Standard mode reduced to ~32 tools** — Moved `get_chunk_history`, `list_sessions`, `environment_check`, `clean_bytecache`, `prune_history`, `get_dynamic_symbols`, and `get_notifications` to Full-mode only. `query` is now the explicitly recommended universal starting point.

## [1.1.1] - 2026-04-15

### Added
- **`WriterQueue` single-writer queue** — New zero-dependency `stele_context/storage_writer.py` serializes all SQLite write operations through a single daemon thread, eliminating "unable to open database file" errors under heavy concurrent load.
- **`sqlite_retry` decorator** — `connection_pool.py` now provides a zero-dependency retry decorator with exponential backoff for SQLite busy/locked errors.
- **`impact_radius(..., direction=...)`** — New `direction` parameter supporting `dependents` (default, incoming edges), `dependencies` (outgoing edges), and `both`. Also adds hybrid seeding for `document_path` mode: when the symbol edge graph is sparse for base classes, raw symbol references are used as a fallback so high fan-in files no longer report zero affected chunks.
- **`coupling(..., mode="co_consumers")`** — New `co_consumers` mode that detects files co-imported or co-referenced by the same consumers as the target file, catching tight coupling invisible to shared-outgoing-edge analysis.
- **`working_tree` auto-indexing** — `agent_grep`, `search_text`, `search`, and `query` now accept `working_tree=True` to auto-index modified and untracked files from the git working tree before searching.
- **`stale_chunks` guidance** — When many files are stale at the default threshold, the response now includes guidance suggesting `threshold=0.5` or `0.64` for active codebases.

### Changed
- **Storage write paths refactored** — `storage.py` and `storage_delegates.py` now route all mutations through the single-writer queue. Reads continue to use the existing connection pool/context manager, preserving SQLite WAL concurrent-reader behavior.
- **WAL auto-checkpoint tuning** — `PRAGMA wal_autocheckpoint=1000` added to writer and schema connections to reduce WAL growth under write-heavy workloads.

### Fixed
- **AttributeError in storage refactor** — Restored the `_write()` helper on `StorageBackend` to bridge legacy write-method calls to the new `WriterQueue`, fixing test regressions introduced during the partial refactor.
- **SQLite stability** — Increased connection timeout to 30 seconds in `ConnectionPool` and fallback `sqlite3.connect()` calls to reduce "unable to open database file" errors under concurrent load.
- **`agent_grep` database error handling** — Catches SQLite errors gracefully and returns actionable guidance to run `rebuild_symbols` or `detect_changes`.
- **`query()` text match integration** — Fixed broken `agent_grep` result parsing that was looking for non-existent `results` and `chunk_id` keys. Errors from sub-searches are now surfaced in `errors` instead of being silently swallowed.

## [1.1.0] - 2026-04-14

### Added
- **`query`** — Composite retrieval tool that merges semantic search, symbol graph lookups, and text grep into a single deduplicated result list with source provenance.
- **`batch`** — Multi-operation tool that executes a sequence of engine methods in one round-trip.
- **`bulk_store_embeddings`** — Batch API for storing raw embedding vectors across multiple chunks at once. Useful for large dynamic symbol meshes and Tier-2 semantic enrichment workflows.
- **`impact_radius(..., symbol=...)`** — Analyze blast radius by symbol name, enabling impact analysis for dynamic/runtime symbols that have no on-disk file (e.g. plugin hooks registered via `register_dynamic_symbols`).
- **`coupling` dynamic symbol fallback** — When a document_path has no indexed chunks, `coupling` now falls back to dynamic symbols registered for that path, allowing coupling analysis for synthetic/runtime documents.
- **Symbol `container` scoping** — The `Symbol` dataclass now carries a `container` field (e.g. `ClassName` or `ClassName.methodName`) populated by the Python AST and JS/TS regex extractors. `resolve_symbols` uses this to prefer definitions that share the reference's container, eliminating false coupling between unrelated files that happen to define the same generic name.
- **Test-to-source linking** — The symbol graph now creates `test_of` edges automatically. Test files are linked to source files via filename convention (`test_X.py` → `X.py`, `X_test.py` → `X.py`) and import-to-path analysis, making `impact_radius` and `coupling` aware of test coverage.
- **Incremental edge rebuilds (restored)** — `rebuild_edges(affected_chunk_ids=...)` is safe again. It tracks which symbol names changed in affected chunks and re-resolves edges for *all* chunks referencing those names, preserving edges from unchanged files that point into modified files. Large codebase indexing no longer forces a full O(N) rebuild on every update.
- **JS bare function call extraction** — `extract_javascript` now captures bare function calls (`validatePositiveInt(value)`) and `new ClassName()` constructor calls, enabling `find_references` to link test files and internal call sites that were previously invisible.
- **Impact radius significance thresholding** — `impact_radius(..., significance_threshold=0.1)` filters out edges driven by common stdlib/generic symbols (`push`, `has`, `addEdge`, `addNode`, etc.), preventing massive over-estimation of blast radius for new files. Optional `exclude_symbols=[...]` lets callers suppress specific symbols.
- **Coupling significance thresholding** — `coupling(..., significance_threshold=0.1)` applies the same common-symbol discounting. Results now include a `semantic_score` that penalises generic shared symbols, sorting by meaning instead of raw edge count.
- **Shadow-aware definitions** — `find_definition` now annotates multiple definitions of the same symbol in a single file with `definition_index`, `shadowed: true`, and `shadow_count`, making block-scope shadowed symbols visible.
- **Extended `_NOISE_REFS`** — Added `now`, `from`, `addNode`, `addEdge`, `removeNode`, `removeEdge`, `getNode`, `getEdge`, `hasNode`, `hasEdge`, `setNode`, `setEdge`, `updateNode`, `updateEdge`, `findNode`, `findEdge`, `queryNode`, `queryEdge` to the noise set, reducing false coupling and impact from commonly-shared generic method names.

### Changed
- **Simplified MCP surface** — Consolidated tool families to reduce LLM cognitive load:
  - `document_lock` replaces 7 separate locking tools (`acquire_document_lock`, `release_document_lock`, `refresh_document_lock`, `get_document_lock_status`, `release_agent_locks`, `get_conflicts`, `reap_expired_locks`).
  - `annotations` replaces 6 separate annotation tools (`annotate`, `get_annotations`, `delete_annotation`, `update_annotation`, `search_annotations`, `bulk_annotate`).
  - Singleton enrichment tools removed from MCP: `store_semantic_summary`, `store_embedding`, `store_chunk_agent_notes` (bulk variants and `llm_embed` remain).
  - Orientation tools removed from MCP: `stats`, `project_brief` (`doctor` and `map` remain; Python API unchanged).
  - Standard mode now registers **42 tools** (down from 56).
- **MCP Lite mode** — Set `STELE_MCP_MODE=lite` to expose only ~15 high-leverage tools for simpler agents.
- **MCP Full mode** — Set `STELE_MCP_MODE=full` to restore all deprecated singleton tools for backward compatibility.

### Fixed
- **MCP `agent_id` injection** — The MCP bridge no longer injects `agent_id` into tools that do not accept it (e.g. `llm_embed`, `store_embedding`, `bulk_store_embeddings`). Fixes `TypeError: got an unexpected keyword argument 'agent_id'` when calling embedding tools through the MCP server.
- **Regex quote corruption** — Fixed a `SyntaxError` in `symbol_patterns.py` caused by unescaped double quotes inside `r"..."` raw-string regex character classes.
- `find_references` for `const Alias = Class` patterns no longer returns `not_found` — the alias now creates an edge to the original definition.
- `coupling` for barrel modules using `module.exports = { ...require('./x') }` now shows connected files instead of returning empty results.
- `coupling` no longer reports dozens of false-positive connections through Node.js stdlib imports and ubiquitous method names like `getStats`.
- `find_references` now surfaces test-file and internal JS call-site references that were missed because bare function calls and `new ClassName()` were not extracted.

## [1.0.9] - 2026-03-31

### Added
- **`get_context` recently_searched tracking** — When `session_id` is provided, `get_context` now returns `recently_searched` (bool) and `search_pattern` (str) on unchanged and new entries, indicating if the file was found via `agent_grep`/`search_text` in this session. Enables agents to know "I already grep'd this file for the exact line I need."

## [1.0.8] - 2026-03-31

### Added
- **Grep-first indexing** — `agent_grep` and `search_text` with `session_id` now auto-index files that had matches and record search history. `get_search_history(session_id)` returns what you grep'd; `get_context` with `session_id` records fully-read files. New tools: `get_search_history`, `get_session_read_files`. MCP tool count: **55** (was 53).

### Fixed
- **`indexing.py` / `change_detection.py`** — `rebuild_edges` was called with `affected_chunk_ids=...` (incremental), silently dropping edges from unchanged files that referenced newly indexed/modified files. Temporarily changed to full rebuild (`affected_chunk_ids=None`) — O(30K symbols, <1 s). `index_documents` now also calls `propagate_staleness` after indexing, so `stale_chunks()` correctly flags dependents. Manual `rebuild_graph` no longer needed after `stele index`.

## [1.0.7] - 2026-03-27

### Fixed
- **Tests** — `test_integration_js_impact_from_html` normalizes `document_path` with `Path(...).as_posix()` so assertions match stored paths on **Windows** (`public\page.html` vs `public/page.html`).

## [1.0.6] - 2026-03-27

### Fixed
- **`index_store._save_compressed_json`** — On **Windows** (no `fcntl`), concurrent index saves now use **`msvcrt.locking`** on the sidecar lock file and **retries** for **`os.replace`** on `PermissionError` (WinError 5), matching Unix cross-process safety. Fixes `test_concurrent_saves_no_corruption` on `windows-latest` CI.

## [1.0.5] - 2026-03-27

### Added
- **Hybrid search** — BM25-only fallback when **max raw HNSW cosine** is below a fixed weak-signal threshold (~0.70), in addition to existing disagreement / flat-HNSW / clear-winner fallbacks (still **zero core deps**).
- **`Stele.search(..., path_prefix=)`** / **`get_map(..., path_prefix=)`** — optional **project-relative path prefix** to scope results when one storage index spans multiple trees (MCP + engine; CLI **`--path-prefix`** on **`search`** and **`map`**).
- **`Stele.impact_radius(..., summary_mode=, top_n_files=)`** — bounded **summary** payload: **`depth_distribution`**, top-**N** impacted files by chunk count, **`files_total`** (MCP + engine).

### Changed
- **`cli_metadata.cmd_map`** — passes **`max_annotation_chars`** through to **`get_map`**.

### Documentation
- README, AGENTS.md, STABILITY.md, CLAUDE.md, `docs/agent-workflow.md`, findings note, COMPLETE_PROJECT_DOCUMENTATION, LLM_Development — parity with 1.0.5 APIs and **reasonable stopping place** for zero-dep core scope (see STABILITY.md).

## [1.0.4] - 2026-03-27

### Added
- **`AGENTS.md`**, **[`docs/philosophy.md`](docs/philosophy.md)**, **[`docs/agent-workflow.md`](docs/agent-workflow.md)** — agent-oriented design, session vs project index, Tier 2 bootstrap, tool choice
- **`stele_context/agent_response.py`** — token-bounded `search`/`map`/`stats` helpers, `project_brief` builder, chunk content trimming
- **`Stele.doctor_snapshot()`** / MCP+CLI **`doctor`** — one-screen health: version, Python, storage, counts, `index_health`, `environment_check`, compact map preview
- **`Stele.get_project_brief()`** / MCP+CLI **`project-brief`** — largest files by tokens, extension histogram, totals
- **`Stele.search(...)`** — `max_result_tokens`, `compact`, `return_response_meta` for bounded agent context
- **`Stele.get_map` / `get_stats`** — `compact` and map limits (`max_documents`, `max_annotation_chars`)
- **`Stele.get_context`** — `include_trust`, `max_chunk_content_tokens`; **trust** hints (mtime vs index, staleness); **`agent_notes`** on chunks (JSON or text)
- **SQLite `chunks.agent_notes`** — `store_chunk_agent_notes`, `bulk_store_chunk_agent_notes` (MCP + engine)
- **CLI**: `doctor`, `project-brief`, `search --compact|--max-result-tokens|--meta`, `stats --compact`, `map --compact|--max-documents`
- **MCP tools** — `doctor`, `project_brief`, chunk-notes tools; extended schemas for `search`, `map`, `stats`, `get_context`
- **Tests** — `tests/test_agent_response.py`

### Documentation
- README, COMPLETE_PROJECT_DOCUMENTATION, wiki, CLAUDE.md aligned with agent UX and current tool/registry counts

## [1.0.3] - 2026-03-27

### Added
- **`index_health` module** (`index_health.py`) — `compute_index_health_snapshot()` for `map`/`stats`: `alerts`, `symbol_graph_status`, `chunk_store_status`, `seconds_since_last_index`, `storage_dir`; actionable hints for empty index, missing symbols with chunks present, and index older than ~7 days
- **`Stele.search(..., search_mode=)`** — `hybrid` (default) or `keyword` (BM25-only, no HNSW); CLI `--search-mode`
- **`map` / `get_stats`** — `index_health`, **`project_root`** (detected repo root or `null`)
- **CI** — `search-regression` job: `pip install -e .` + pytest only, runs `pytest -m search_regression`
- **Tests** — `test_index_health.py`, `test_search_regression.py`, `@pytest.mark.search_regression`

### Changed
- **Hybrid search** — Stronger BM25 weight for natural-language queries, flat-HNSW detection, proximity terms from words ≥4 chars; default `search_alpha` **0.42**; rank-disagreement threshold **0.5**
- **`find_references` / `find_definition`** — `symbol_index` + `guidance` when there are no hits (empty graph vs missing symbol)
- **MCP tool descriptions** — Search positioned as secondary to `agent_grep` / `search_text` / symbol tools; `detect_changes` documents `scan_new` default
- **`pyproject.toml` version** — Synced with `__version__` (was 1.0.1 vs 1.0.2)

### Fixed
- Documentation and packaging version alignment for PyPI sdist/wheel metadata

## [1.0.1] - 2026-03-22

### Fixed
- **text.py**: Initialize `metadata` before paragraph loop to prevent potential `UnboundLocalError` on empty input
- **image.py**: Guard `_color_histogram()` against division-by-zero when histogram length < bins (`step = max(1, ...)`)
- **protocols.py**: Fix `propagate_staleness` return type (`None` → `int`) to match actual implementation in `symbol_graph.py`
- **mcp_stdio.py**: Remove duplicate `main = run` assignment
- **mcp_server.py**: Join `_heartbeat_thread` in `stop()` for clean daemon shutdown
- **lock_ops.py**: Save/restore `row_factory` in all four functions to prevent state leakage through connection pool
- **storage_schema.py**: Reset `row_factory = None` in fallback (non-pooled) connection path for consistency
- **test_worktree_safety.py**: Fix `test_resolve_absolute_passthrough` for Windows — use native `C:\` path on `os.name == "nt"`
- **change_notifications.py**: Keep `Optional[str]` in `Callable` type alias (PEP 604 `str | None` in runtime type aliases fails on Python 3.9)

### Changed
- **indexing.py**: Narrow `except Exception` to `(OSError, UnicodeDecodeError, ValueError)` in per-document processing
- **search_engine.py**: Narrow `except Exception` to specific types in index rebuild (`TypeError, ValueError, KeyError, struct.error`) and file read (`OSError, UnicodeDecodeError, ValueError`)
- **change_detection.py**: Narrow `except Exception` to `(OSError, UnicodeDecodeError, ValueError)` in file read path
- **symbol_graph.py**: Complete generic type annotations (`set[str]`, `dict[str, list[dict[str, Any]]]`)
- **audio.py / video.py**: Move `os` and `tempfile` imports to module level (were re-imported inside methods)
- **tool_registry.py**: Extract `get_modality_flags()` helper to deduplicate modality flag construction from both MCP servers
- **mcp_server.py / mcp_stdio.py**: Use shared `get_modality_flags()` instead of inline flag dicts
- **text.py**: Remove stale comment claiming methods were inlined

### Added
- **tests/conftest.py**: Shared pytest fixtures (`stele_engine`, `stele_engine_with_file`, `stele_engine_with_data`) replacing duplicated helper functions across test files
- **test_metadata.py, test_cli.py, test_concurrency.py**: Migrated to shared conftest fixtures

## [1.0.0] - 2026-03-22

### Changed
- **Production/Stable release** — classifier updated to "5 - Production/Stable"
- **API frozen** — all public methods on `Stele`, `Chunk`, `StorageBackend`, `SessionManager` are stable per STABILITY.md

### Removed
- **`Stele.save_state()` alias** — use `Stele.save_kv_state()` (the canonical name since 0.10.0)

### Summary
Local context cache for LLM agents. 100% offline, zero required dependencies.
49 source files, ~13,000 LOC. 739 tests across 28 test files. CI green on Python
3.9-3.13 across Linux, macOS, and Windows. 42 MCP tools exposed via HTTP and
stdio servers. Pure-Python HNSW + BM25 hybrid search. Multi-agent coordination
with document locks, optimistic versioning, and cross-worktree shared state.

## [0.11.0] - 2026-03-22

### Changed
- **Development Status: Beta** — classifier updated from "3 - Alpha" to "4 - Beta" in pyproject.toml
- **Version bump** to 0.11.0 to mark the Beta milestone

### Added
- **STABILITY.md** — API stability guarantees, public vs internal method documentation, deprecation policy, and typing protocol reference
- **`__all__` exports** on `engine.py`, `storage.py`, `session.py`, `chunkers/base.py` — defines the public API boundary for each module

## [0.10.6] - 2026-03-22

### Added
- **SECURITY.md**: Vulnerability reporting process, scope definitions, security design principles
- **Windows/macOS CI**: New `test-platform` job runs tests on `macos-latest` and `windows-latest` with Python 3.12
- **Typing protocols**: `protocols.py` defines `StorageProto`, `VectorIndexProto`, `SymbolManagerProto`, `CoordinationProto` for type-safe delegation boundaries (TYPE_CHECKING-only, no runtime overhead)
- **WAL checkpoint on close**: `StorageBackend.close()` runs `PRAGMA wal_checkpoint(TRUNCATE)` to prevent unbounded WAL growth
- **Media chunker tests**: `test_media_chunkers.py` covers extensions, HAS_* flags, and modality detection (works without optional deps)
- **Signature cache test**: Verifies unchanged content re-uses cached semantic signatures during re-indexing
- **Git tags**: Created tags v0.9.0 through v0.10.5 for all previously untagged releases

## [0.10.5] - 2026-03-22

### Fixed
- **CI failure on Python 3.9**: `str | None` type union in `change_notifications.py` module-level alias failed at import time on Python <3.10 — replaced with `Optional[str]`
- **Missing `main` alias in `mcp_stdio.py`**: `main = run` was never committed, causing `AttributeError` in tests and breaking the `stele-context-mcp` entry point
- **Stale test comment**: "Must contain all 15 tools" updated to 42 in `test_mcp_server.py`
- **`tempfile.mkdtemp()` leaks in `test_symbols.py`**: 6 test classes created temp directories without cleanup — added `teardown_method` with `shutil.rmtree`

### Added
- **New test files**: `test_stemmer.py` (Porter stemmer), `test_cli.py` (CLI commands), `test_search_engine.py` (search ranking), `test_connection_pool.py` (connection pool + search_text edge cases)
- **Python 3.13 in CI matrix**: Added 3.13 to test workflow (matches pyproject.toml classifiers)
- **`fail-fast: false`** in CI: All Python versions now run to completion even if one fails

### Changed
- **CONTRIBUTING.md**: Fixed Black/isort references to ruff (matches actual CI tooling)
- **CI actions**: Updated test matrix to include Python 3.13

## [0.10.3] - 2026-03-21

### Fixed
- Position tracking bug in `CodeChunker._boundaries_to_chunks()`
- Unbounded SQL query in `metadata_storage.get_change_history()` with document_path filter
- agent_id injection inconsistency between stdio and HTTP servers
- Added lock tools to `WRITE_TOOLS` for proper auto agent_id injection
- Synced pyproject.toml version with __init__.py

### Removed
- 35 redundant `conn.commit()` calls across storage modules
- Unnecessary `isinstance(d, dict)` check in change_detection.py
- Production `assert` in image.py

### Added
- `Chunk` to `stele_context/__init__.py` exports

## [0.10.4] - 2026-03-22

### Removed
- Dead functions `_replace_suffix()` and `stem_tokens()` from stemmer.py
- 15+ redundant `conn.commit()` calls in coordination modules
- Redundant `is not None` checks, unreachable guards, stale tracking variables
- Duplicate `clear_chunk_edges()` call in `storage.remove_document()`

### Changed
- Inlined `mcp_handlers.py` logic into `mcp_server.py` (handlers reduced to re-export shim)
- Simplified `coordination._record_conflict()` from 35 lines to 12
- Moved `logging.basicConfig()` from module-level to `MCPServer.start()`
- Updated branding to "Stele Context" in `__init__.py`

### Fixed
- Missing `"type": "object"` on `kv_data` schema in `mcp_tool_defs.py`

## [0.9.0] - 2026-03-21

### Added
- **`.stele-context.toml` configuration** — Project-level config file loaded from `<project_root>/.stele-context.toml`. Supports `storage_dir`, `chunk_size`, `max_chunk_size`, `merge_threshold`, `change_threshold`, `search_alpha`, `skip_dirs` under a `[stele-context]` section. Uses stdlib `tomllib` (Python 3.11+) with a minimal fallback parser for 3.9-3.10. Explicit constructor params override config values.
- **Tree-sitter code chunking** — `CodeChunker` now uses tree-sitter AST parsing for JavaScript, TypeScript, Java, C, C++, Go, Rust, Ruby, and PHP when installed (`pip install stele-context[tree-sitter]`). Falls back to regex patterns if tree-sitter is not available. Grammar packages are lazy-loaded and cached.
- **Chunk history query tools** — `get_chunk_history(chunk_id=, document_path=, limit=)` method on engine, exposed as MCP tools on both HTTP (28 tools total) and stdio (30 tools total) servers. Queries the `chunk_history` table for chunk version history.
- **Performance benchmarks** — `benchmarks/` directory with `bench_chunking.py`, `bench_storage.py`, `bench_search.py`, and `run_all.py` runner. Zero external dependencies, standalone-runnable, `--quick` mode for CI.
- **`[tree-sitter]` optional dependency group** — `pip install stele-context[tree-sitter]` installs tree-sitter + 9 language grammar packages.
- **`tests/test_config.py`** (18 tests) — TOML parser, config loading, config merging, engine integration.
- **`tests/test_chunk_history.py`** (8 tests) — Storage and engine chunk history queries.
- **`tests/test_tree_sitter.py`** (13 tests) — Tree-sitter chunking for JS, TS, Go, Rust, Java, C, plus large files and edge cases.
- **CODE_OF_CONDUCT.md** — Contributor Covenant v2.0.
- **README.md overhaul** — Mermaid architecture diagram, comparison table vs alternatives, FAQ section, troubleshooting guide, updated tool counts and benchmark results.
- **CI coverage enforcement** — `--cov-fail-under=80` added to test workflow.
- **Agent-supplied semantic embeddings** — Two-tier signature system. `store_semantic_summary(chunk_id, summary)` accepts agent's natural language description, computes 128-dim signature from it, updates HNSW index. `store_embedding(chunk_id, vector)` stores raw vectors. HNSW prefers agent signatures for search, falls back to statistical. Zero new dependencies — the calling LLM agent IS the embedding model. ~9% search quality improvement on semantic match benchmarks.
- **`tests/test_agent_embeddings.py`** (12 tests) — Storage, engine, and index rebuild tests for agent-supplied embeddings.

### Changed
- **MCP tools**: HTTP 30 (was 27), stdio 32 (was 29)
- **Engine constructor** — Now accepts `Optional[int]`/`Optional[float]` for numeric params (was fixed defaults), enabling config file values to slot in between.
- **Python AST chunking** — Refactored to share `_boundaries_to_chunks()` with tree-sitter path.
- **`chunks` table** — New columns: `semantic_summary TEXT`, `agent_signature BLOB` (auto-migrated).
- **HNSW index rebuild** — Uses `agent_signature` when available, falls back to `semantic_signature`.
- **412 tests** (was 355), 1 skipped (MCP SDK not installed)

## [0.8.0] - 2026-03-16

### Added
- **Multi-agent support** — Multiple LLM agents can safely share one Stele Context instance (via HTTP) or use separate MCP stdio processes without data corruption or semantic conflicts.
- **Read-write lock** (`rwlock.py`) — `RWLock` protects all engine public methods. Read operations (search, get_context, get_stats, etc.) allow concurrent access. Write operations (index_documents, detect_changes, annotate, etc.) get exclusive access. Zero external dependencies (stdlib `threading` only).
- **Threaded HTTP server** — `ThreadedHTTPServer(ThreadingMixIn, HTTPServer)` handles each request in a new thread. Safe because RWLock protects engine state.
- **Agent-aware sessions** — `sessions` table gains `agent_id TEXT` column (added via migration). `create_session(id, agent_id=)`, `list_sessions(agent_id=)` for multi-agent tracking. All existing APIs backward-compatible (agent_id defaults to None).
- **Per-document ownership** — `acquire_document_lock(path, agent_id, ttl=300)` gives exclusive write access. Other agents can read but writes are rejected with `PermissionError`. Locks auto-expire after TTL. `force=True` steals lock and logs a conflict. `release_agent_locks(agent_id)` for bulk cleanup.
- **Optimistic locking** — `doc_version INTEGER` on documents table, auto-incremented on each write. `index_documents(expected_versions={path: N})` rejects files whose version changed since the caller last read them. Prevents silent overwrites between agents.
- **Conflict log** — `document_conflicts` table records ownership violations, version conflicts, and lock steals with full audit trail. `get_conflicts(document_path=, agent_id=, limit=)` MCP tool for querying history.
- **`document_lock_storage.py`** (~270 LOC) — `DocumentLockStorage` delegate following the same pattern as `SessionStorage`, `MetadataStorage`, `SymbolStorage`. Owns lock columns on `documents` and the `document_conflicts` table.
- **5 new MCP tools** — `acquire_document_lock`, `release_document_lock`, `get_document_lock_status`, `release_agent_locks`, `get_conflicts` (both HTTP and stdio).
- **`list_sessions` tool** — New MCP tool (HTTP + stdio) to query sessions, optionally filtered by agent_id.
- **`agent_id` parameter** — Added to `index_documents()`, `detect_changes_and_update()`, `save_kv_state()`, and `remove_document()` for ownership checking.
- **`expected_versions` parameter** — Added to `index_documents()` for optimistic locking.
- **Cross-process file locking** — `index_store.py` uses `fcntl.flock()` on `.lock` sidecar files to prevent index corruption when multiple MCP stdio processes share `~/.stele-context/`. LOCK_EX for writes, LOCK_SH for reads. No-op fallback on Windows.
- **BM25 double-checked locking** — `_ensure_bm25()` uses a separate `threading.Lock` so concurrent readers don't race during lazy initialization.
- **`tests/test_concurrency.py`** (12 tests) — RWLock semantics, concurrent searches, write-blocks-read, BM25 lazy-init thread safety, agent_id roundtrip, backward compat, cross-process file locking.
- **`tests/test_conflicts.py`** (31 tests) — Per-document ownership (acquire, release, expiry, force-steal, ownership blocking), optimistic locking (version increment, stale rejection, CAS), conflict resolution (logging, filtering, pruning), backward compatibility, concurrent races.

### Changed
- **MCP tools**: HTTP 21 (was 15), stdio 29 (was 23)
- **`store_document()`** uses `INSERT ... ON CONFLICT DO UPDATE` instead of `INSERT OR REPLACE` to preserve `locked_by`/`doc_version` columns
- **Version**: 0.7.0 → 0.8.0

### Fixed
- **Deadlock in `detect_changes_and_update`** — `_detect_changes_unlocked()` called `self.remove_document()` which tried to re-acquire the non-reentrant write lock. Now inlines the removal logic.

### Tests
- **286 tests passing** (was 243), 1 skipped (MCP SDK not installed)

## [0.7.0] - 2026-03-16

### Added
- **Symbol graph** — Cross-file reference tracking with `find_references`, `find_definition`, `impact_radius`, and `rebuild_symbols` MCP tools. Extracts definitions and references from 12 language families (Python via AST, JS/TS/HTML/CSS/Java/Go/Rust/C/Ruby/PHP via regex). Zero new dependencies.
- **Cross-language linking** — HTML `class="btn"` → CSS `.btn {}`, JS `querySelector('.btn')` → CSS `.btn {}`, HTML `onclick="fn()"` → JS `function fn()`, JS `getElementById('app')` → HTML `id="app"`.
- **Directory indexing** — `index_documents()` now accepts directories. Recursively walks with `Path.rglob()`, filters by supported extensions, skips `.git`, `node_modules`, `__pycache__`, `.venv`, hidden dirs.
- **Configurable skip-dirs** — `Stele(skip_dirs={"vendor", "generated"})` to add project-specific directories to skip during directory indexing. Merges with defaults.
- **Staleness propagation** — When `detect_changes_and_update()` finds modified files, propagates staleness scores through symbol edges to dependents. Score = `0.8^depth` (direct dep = 0.8, transitive = 0.64). New `stale_chunks(threshold)` MCP tool.
- **Search with edges** — `search()` results now include `edges.depends_on` and `edges.depended_on_by` for each chunk, showing symbol connections without extra round-trips.
- **Module path resolution** — `from pkg.utils import helper` now prefers `helper` defined in `pkg/utils.py` over an unrelated `helper` in another file. Reduces false edges in multi-project indexes.
- **Symbol re-extraction on change** — `detect_changes_and_update()` re-extracts symbols and rebuilds edges for modified documents, keeping the graph in sync.
- **`stele_context/symbols.py`** (~530 LOC) — `SymbolExtractor` class, `resolve_symbols()` with module path hints, `_module_matches_path()` helper.
- **`stele_context/symbol_storage.py`** (~200 LOC) — `SymbolStorage` delegate; `symbols` and `symbol_edges` SQLite tables with indexed queries.
- **`tests/test_symbols.py`** (63 tests) — Symbol extraction, cross-language resolution, storage, engine integration, directory indexing, staleness, search-with-edges, skip-dirs, module path resolution.
- `staleness_score REAL DEFAULT 0.0` column on chunks table (added via migration).
- **Noise filter** — `_NOISE_REFS` frozenset (~60 entries) filters Python builtins, dunder methods, JS globals, and ambiguous method names (get, set, push, etc.) from symbol resolution. Reduces false edges by ~14% without losing real cross-file connections.
- **Better JS/TS extraction** — Destructured require (`const { a, b } = require('pkg')`), class method definitions (`methodName() {` inside class bodies), control-flow guard (if/for/while not detected as methods).
- **Symbol-boosted search** — `search()` extracts identifier-like tokens from queries and matches them against symbol definition names, surfacing chunks that define matching symbols even when HNSW+BM25 missed them.
- **Incremental edge rebuild** — `_rebuild_edges()` now accepts `affected_chunk_ids` to scope DB operations. Only edges involving indexed/modified chunks are cleared and re-created; unrelated edges preserved.

### Changed
- **MCP tools**: 23 total (was 18) — added `find_references`, `find_definition`, `impact_radius`, `rebuild_symbols`, `stale_chunks`
- **`storage.py`**: Delegates symbol operations to `SymbolStorage`; cleanup in `delete_chunks`/`remove_document`/`clear_all`; symbol stats in `get_storage_stats()`
- **Version**: 0.6.0 → 0.7.0

### Tests
- **229 tests passing** (was 152), 1 skipped (MCP SDK not installed)

## [0.6.0] - 2026-03-15

### Added
- **Hybrid search (BM25 + HNSW)** — `search()` widens HNSW to 3x candidates and re-ranks with BM25 keyword scores. Blend controlled by `search_alpha` (default 0.7). BM25 index lazily initialized on first search, persisted alongside HNSW.
- **`stele_context/bm25.py`** — Pure-Python Okapi BM25 keyword index with zero dependencies. Includes `to_dict()`/`from_dict()` for persistence.
- **BM25 persistence** — BM25 index serialized to `indices/bm25_index.json.zlib` with same staleness detection as HNSW. Loaded from disk on first search instead of rebuilding from SQLite.
- **Search alpha auto-tuning** — `_compute_search_alpha()` detects code-like queries (identifiers, brackets, keywords) and lowers alpha to weight keyword matching more heavily.
- **Per-modality thresholds** — `MODALITY_THRESHOLDS` dict: code uses merge=0.85 (preserves AST boundaries) and change=0.80 (tolerates incremental edits); text and PDF keep existing defaults
- **AST-boundary merge guard** — Code chunks starting with `def`, `class`, `function`, etc. are never merged with the preceding chunk, regardless of similarity
- **Adaptive ef_search** — HNSW search width auto-scales based on index size: 10 for <100 nodes, ef_search for <1K, 2x for <10K, 4x for 10K+
- **BPE merge-aware token estimation** — `estimate_tokens()` now applies space-word and punctuation-pair merge corrections, achieving ~95% accuracy vs actual BPE (was ~85-90%)
- **Binary file handling** — `index_documents()` and `detect_changes_and_update()` now read binary modalities (image, audio, video) as bytes instead of forcing UTF-8 text decode
- **Signature cache for incremental indexing** — On re-index, unchanged chunks reuse cached semantic signatures instead of recomputing
- **`estimate_tokens()` function** — Exported from `chunkers/base.py` as the single source of truth for token estimation
- **Document removal** — `remove` MCP tool and CLI command to unindex a document and clean up all its chunks, annotations, and index entries
- **Stale chunk cleanup** — Re-indexing and change detection now automatically delete old chunks that no longer exist in the new chunking
- `delete_chunks()` and `remove_document()` storage methods
- Schema migration for `version` column on older databases

### Changed
- **Single-pass merge** — `_merge_similar_chunks()` replaced O(n^2) `while changed` loop with single left-to-right pass
- **HNSW distance metric** — Replaced Euclidean distance with `1 - dot_product` for normalized vectors (avoids per-comparison sqrt)
- **HNSW remove() repairs graph** — Removing a node now reconnects orphaned neighbours to maintain graph connectivity
- **Vector storage deduplicated** — Removed redundant `chunk_vectors` dict from `VectorIndex`; vectors live only in HNSW nodes (~40% index memory reduction)
- **Token estimation consistency** — Replaced all `len(text) // 4` shortcuts with `estimate_tokens()` BPE-corrected tokenizer

### Fixed
- **Binary files read as UTF-8** — Image/audio/video files no longer forced through `read_text(errors="replace")`; now properly read as bytes
- **Schema migration gap** — Databases created before v0.4.0 lacked the `version` column on chunks table, causing index errors

## [0.5.5] - 2026-03-14

### Added
- **Annotation system** — `annotate`, `get_annotations`, `delete_annotation`, `update_annotation` MCP tools for attaching metadata to documents and chunks
- **Update annotations** — `update_annotation` MCP tool and CLI command to modify content/tags of existing annotations
- **Annotation search** — `search_annotations` MCP tool for substring search across annotation content
- **Bulk annotate** — `bulk_annotate` MCP tool to annotate multiple targets in one call
- **Project map** — `map` MCP tool and CLI command for project overview with chunk counts, tokens, and annotations
- **Change history** — `history` MCP tool and CLI command for change detection audit trail
- **History pruning** — `prune_history` MCP tool to clean up old entries by age or max count
- **`detect_changes` reason param** — optional `reason` string stored in change history
- **CLI commands** — `annotate`, `get-annotations`, `delete-annotation`, `update-annotation`, `map`, `history`
- New `annotations` and `change_history` SQLite tables
- `MetadataStorage` delegate class following `SessionStorage` pattern
- `cli_metadata.py` — CLI handler functions for metadata commands
- 33 new tests; total: 135

## [0.5.4] - 2026-03-13

### Fixed
- **MCP server crash on startup** — `Server.run()` in MCP SDK v1.26+ requires `InitializationOptions` with server name, version, and capabilities. Added proper initialization.
- **MCP tools not discoverable by clients** — `ServerCapabilities` was `tools=None, resources=None`, so clients like Claude Code never requested tool listings. Now advertises `ToolsCapability()` and `ResourcesCapability()`.
- **CLI `--version` stale** — was hardcoded `"0.5.0"`, now uses `__version__` dynamically
- **`engine.py` version hardcoded** — `get_stats()` now uses `__version__` via lazy import
- **Sliding window infinite loop risk** — overlap could equal chunk size causing zero forward progress; now caps overlap to ensure at least 1 sentence advance
- **Last chunk missing metadata** — `_chunk_by_paragraphs` final chunk now includes adaptive density/size metadata
- **Version tests fragile** — 3 test files now use `__version__` instead of hardcoded strings

### Removed
- **Dead `IndexNode` methods** — `distance()` and `cosine_similarity()` never called; `HNSWIndex` has its own
- **Dead `core.py` re-exports** — `np`, `HAS_NUMPY`, `_cosine_similarity` imported but nothing used them from core
- **Redundant engine imports** — module-level conditional imports for optional chunkers; now lazy-imported in `_init_chunkers()`
- **Unused `numpy` import** in `video.py`
- **Unused `HAS_NUMPY` import** in `base.py` (normalization simplified)
- **Empty `conftest.py`** — contained only a docstring with no fixtures

### Changed
- **`get_document_chunks` delegates** to `search_chunks()` instead of duplicating the SQL query
- **Regex patterns deduplicated** in `code.py` — js/jsx/mjs/cjs, ts/tsx, sh/bash/zsh share patterns
- **Signature normalization simplified** — removed HAS_NUMPY branch; list comprehension works for both paths
- **`compute_chunk_ids_hash` optimized** — uses `SELECT chunk_id` instead of `SELECT *` (avoids fetching content + BLOBs)

### Tests
- All 102 tests passing, 1 skipped (MCP SDK not installed)

## [0.5.3] - 2026-03-13

### Changed
- **Better token estimation** — replaced `len(content) // 4` heuristic with regex-based tokenizer that splits on camelCase, snake_case, punctuation, and numbers. Within ~10-15% of actual BPE token counts.
- **Enhanced semantic signatures** — added word bigrams (dims 80-95), positional features (dims 104-115: first-line keywords, indentation depth/variance, content density, lexical diversity, average word length, punctuation/numeric density). Signatures now use all 128 dimensions.
- **HNSW vector performance** — vectors stored as `array.array('f')` instead of `List[float]` for better memory layout and cache locality. Vector norms cached on `IndexNode` to avoid redundant sqrt computations during search. Query norm pre-computed once per search call.

### Tests
- All 102 tests passing, 1 skipped (MCP SDK not installed)

## [0.5.2] - 2026-03-13

### Added
- **Persistent HNSW index serialization** — index saved to `~/.stele-context/indices/hnsw_index.json.zlib` after indexing or change detection. Loaded on startup if fresh (chunk IDs hash matches), otherwise rebuilt from SQLite. Eliminates redundant O(n) rebuild on every startup.
- **`to_dict()`/`from_dict()` on `HNSWIndex` and `VectorIndex`** — serialization methods for round-tripping the full graph structure
- **`index_store.py` module** — `save_index()`, `load_index()`, `load_if_fresh()`, `compute_chunk_ids_hash()` functions for persistent index management
- **14 new tests** in `test_index_store.py` — round-trip serialization, staleness detection, corrupt file handling, search-after-reload integration

## [0.5.1] - 2026-03-13

### Fixed
- **`detect_changes_and_update` now persists updated chunks** — previously re-chunked content was computed but never stored, leaving stale data in SQLite
- **`store_chunk` preserves `access_count`** — INSERT OR REPLACE was resetting access_count to 0; now uses UPDATE for existing chunks
- **`prune_chunks` updates `total_tokens`** — sessions table now reflects actual token count after pruning
- **Binary semantic signatures padded to 128-dim** — hash-based signatures for binary content were 64-dim, causing dimension mismatch with text signatures
- **Consistent `results["new"]` types** — `detect_changes_and_update` now always returns dicts (was mixing strings and dicts)
- **`store_kv_state` consistent compression** — msgspec fallback path now applies zlib compression like the JSON path
- **`get_session()` hoisted out of per-chunk loop** — was called N times per unchanged document instead of once

### Removed
- **Pickle fallback** in session_storage.py — removed insecure pickle deserialization; only JSON+zlib and msgspec JSON are supported
- **Unused imports** across 12 source and test files (~20 imports removed)
- **All 4 unused conftest.py fixtures** — sample file fixtures that were never referenced by any test
- **Unused `current_start` variable** in code.py regex chunker

### Changed
- **Engine delegates session ops to SessionManager** — `save_kv_state`, `rollback`, `prune_chunks`, `get_relevant_kv` now delegate to `SessionManager` instead of duplicating logic
- **`storage.py` uses `sig_to_bytes()` from numpy_compat** — replaces duplicated numpy/struct conversion code
- **Raw SQL replaced with StorageBackend API** — `_rebuild_index`, `detect_changes_and_update`, and `mcp_stdio.read_resource` now use proper storage methods
- **`_extract_words` simplified** — one-liner with Counter comprehension
- **`_estimate_token_count` collapsed** — merged identical str/bytes branches

### Tests
- All 88 tests passing, 1 skipped (MCP SDK not installed)

## [0.5.0] - 2026-03-13

### Added
- **New engine module** (`engine.py`): Main Stele class now routes documents through modality-specific chunkers and wires in the HNSW vector index
- **Semantic search API** (`search(query, top_k)`): Returns chunk content + metadata ranked by HNSW similarity
- **Context cache API** (`get_context(document_paths)`): Returns cached chunk content for unchanged files, flags changed/new docs
- **Real MCP server** (`mcp_stdio.py`): JSON-RPC over stdio, compatible with Claude Desktop and MCP clients
- **`serve-mcp` CLI command**: Start stdio MCP server
- **`search` CLI command**: `stele search "query" --top-k 10`
- **SessionManager** (`session.py`): High-level session operations with HNSW-accelerated retrieval
- **SessionStorage** (`session_storage.py`): Extracted session operations from storage.py
- **numpy_compat module** (`chunkers/numpy_compat.py`): Shared numpy fallback + `cosine_similarity()` helper
- **Chunk content storage**: SQLite `chunks` table now has `content TEXT` column; chunk text retrievable without re-reading files
- **`get_chunk_content()`** and **`search_chunks()`** methods on StorageBackend
- **`save_state`/`load_state` aliases** on Stele (clearer naming alongside existing `save_kv_state`)
- **MCP SDK optional dependency**: `pip install stele-context[mcp]`
- **`stele-context-mcp` entry point**: Direct entry point for MCP stdio server
- **4 new test files**: `test_engine.py`, `test_session.py`, `test_mcp_stdio.py`, `test_storage_migration.py`

### Changed
- **Chunker routing in engine**: `index_documents()` now routes through CodeChunker for `.py`/`.js` etc., TextChunker for `.txt`/`.md`, instead of reimplementing paragraph splitting inline
- **HNSW index wired in**: Vector index populated on startup from SQLite, used for `search()`, `get_relevant_kv()`, and change detection
- **Unified Chunk class**: Single `Chunk` from `chunkers.base` with rich 128-dim semantic signatures (trigrams, word frequencies, structural features) — replaces the two incompatible Chunk classes
- **core.py is now a shim**: Re-exports `Stele` from `engine` and `Chunk` from `chunkers.base` for backward compat
- **JSON replaces pickle**: Session storage uses `json.dumps()` + `zlib.compress()` instead of pickle (security improvement for agent-facing tools)
- **Storage migration**: `_migrate_database()` adds `content` column via `ALTER TABLE ADD COLUMN` (preserves existing data)
- **Terminology**: Docstrings and module descriptions reframed as "context cache" not "KV-cache tensors"
- **Version**: 0.4.1 -> 0.5.0
- **Description**: "Local context cache for LLM agents with semantic chunking and vector search"
- **Keywords**: `kv-cache` -> `context-cache`, `vector-search`, `semantic-search`
- **HTTP MCP server**: Added `search` and `get_context` tools to HTTP API
- **CLI stats**: Now shows vector index statistics

### Security
- **Pickle removed**: KV-cache serialization uses JSON+zlib. Legacy pickle files still loadable during migration via restricted unpickler.

### Tests
- **88 tests passing** (was 49), 1 skipped (MCP SDK not installed)
- New test coverage: engine routing, HNSW integration, search API, content storage, schema migration, JSON serialization, session manager

## [0.4.1] - 2026-03-13

### Fixed
- **Optional dependency detection** - `HAS_IMAGE_CHUNKER`, `HAS_PDF_CHUNKER`, `HAS_AUDIO_CHUNKER`, `HAS_VIDEO_CHUNKER` flags now correctly check whether the underlying library (Pillow, pymupdf, librosa, opencv) is installed, not just whether the chunker module imported. Previously, `Stele()` would crash with `ImportError` when optional deps were missing.
- **msgspec guard in storage** - `store_kv_state()` and `load_kv_state()` now check `HAS_MSGSPEC` before calling `msgspec` methods. Previously crashed with `AttributeError` when msgspec was not installed.
- **Test version assertion** - `test_get_stats` expected version `"0.1.0"` instead of `"0.4.0"`.
- **README line count** - Updated codebase size from ~2,000 to ~4,800 lines.

### Removed
- **Dead chunk subclasses** - Removed `TextChunk`, `PDFChunk`, `ImageChunk`, `AudioChunk`, `VideoChunk` classes (never imported or instantiated anywhere).
- **Unused methods** - Removed `Stele.get_chunker()` and `BaseChunker.read_file()` (defined but never called).
- **Unused imports** - Removed `import io` from video.py, unused `Optional`, `Counter`, `Tuple` type imports across chunker modules.

### Changed
- **Deduplicated paragraph chunking** - Merged `TextChunker._chunk_paragraphs()` and `_chunk_adaptive()` (90%+ identical) into a single `_chunk_by_paragraphs(adaptive)` method.
- **Extracted cosine similarity helper** - Duplicated cosine similarity computation in `detect_changes_and_update()` and `get_relevant_kv()` extracted to shared `_cosine_similarity()` function.

## [0.4.0] - 2026-03-12

### Added
- **Vector index** (HNSW) for fast approximate nearest neighbor search
  - Pure Python implementation with zero dependencies
  - O(log n) similarity search instead of O(n) scan
  - Configurable M, ef_construction, ef_search parameters
- **VectorIndex** high-level wrapper for chunk-specific functionality
- **Enhanced semantic signatures** with better feature extraction
  - TF-IDF weighting for term importance
  - Structural features (code density, comment ratio, etc.)
  - Normalized unit vectors for consistent similarity
- **Compression for KV-cache files** using zlib (stdlib)
  - 50-80% space savings on typical KV data
  - Transparent compression/decompression
  - Configurable compression level
- **Chunk versioning and history**
  - Track changes to chunks over time
  - Rollback to any previous version
  - Version metadata (timestamp, content hash)
- **Smarter chunking**
  - Adaptive chunk sizing based on content density
  - Sliding window option for overlapping chunks
  - Code-aware chunking with AST parsing for Python
- **Dataclass refactoring**
  - Consistent use of dataclasses throughout
  - Type hints for all public APIs
  - Immutable where appropriate

### Changed
- Storage backend now supports compression
- Chunk metadata includes version information
- Similarity search uses vector index for performance
- Semantic signatures are more discriminative

### Performance
- Similarity search: O(n) → O(log n) with HNSW index
- Storage: 50-80% reduction with compression
- Chunking: Adaptive sizing reduces chunk count by 20-30%

## [0.3.0] - 2026-03-12

### Added
- **Multi-modal support** with modular chunker architecture
- **ImageChunker**: Image indexing with perceptual hashing and color histograms (requires Pillow)
- **PDFChunker**: PDF text extraction by page with metadata (requires pymupdf)
- **AudioChunker**: Audio segmentation with MFCC and spectral features (requires librosa)
- **VideoChunker**: Video keyframe extraction with frame hashing (requires opencv-python)
- **CodeChunker**: Code-aware chunking with AST parsing for Python and regex for other languages
- **TextChunker**: Refactored text chunker with enhanced semantic signatures
- **BaseChunker**: Abstract base class for all chunkers
- New MCP tools: `detect_modality()` and `get_supported_formats()`
- Optional dependency extras: `[image]`, `[pdf]`, `[audio]`, `[video]`, `[all]`
- Lazy imports for optional dependencies (graceful fallback if not installed)

### Changed
- Core Stele Context class now initializes and manages multiple chunkers
- `index_documents()` automatically selects appropriate chunker based on file type
- `detect_modality()` method to identify file type
- README updated with multi-modal documentation and supported formats

### Security
- All optional dependencies are 100% offline (no network access)
- Zero required dependencies maintained for core functionality

## [0.2.0] - 2026-03-12

### Added
- Comprehensive test suite (14 passing tests)
- GitHub Actions CI/CD (test on Python 3.9-3.12)
- GitHub Actions publish workflow (PyPI)
- Issue templates (bug report, feature request, question)
- Pull request template
- CONTRIBUTING.md with detailed guidelines
- CHANGELOG.md
- pytest.ini configuration
- V0.2 roadmap and release checklist

### Changed
- Made msgspec and numpy optional dependencies (zero required dependencies)
- Added `[performance]` extra for optional msgspec/numpy
- Added mypy and ruff to dev dependencies
- README updated with security section and badges

## [0.1.0] - 2026-03-12

### Added
- Initial release of Stele Context
- Dynamic semantic chunking with intelligent merging
- Hybrid indexing (SHA-256 hashes + semantic signatures)
- Change detection with lazy double-check
- Persistent KV-cache storage (SQLite + filesystem)
- Session management with full rollback support
- Automatic pruning of low-relevance chunks
- Built-in MCP server (localhost:9876)
- CLI interface with commands: serve, index, detect, stats, clear
- Pure-Python fallbacks for numpy and msgspec
- Comprehensive documentation and examples

### Features
- **Chunking**: Splits documents into ~256-token chunks, merges similar chunks up to 4096 tokens
- **Indexing**: SHA-256 content hashes + 128-dimensional semantic signatures
- **Change Detection**: Three-tier detection (hash → semantic similarity → reprocess)
- **KV Persistence**: SQLite metadata + filesystem blob storage
- **Sessions**: Independent sessions with rollback to any previous turn
- **Pruning**: Remove low-relevance chunks to stay under token limits
- **MCP Server**: HTTP/JSON server with 6 discoverable tools
- **CLI**: Full command-line interface for all operations

### Technical Details
- 100% offline and local-only operation
- Minimal dependencies: msgspec (optional), numpy (optional)
- CPU-only, runs on standard laptop hardware
- Type hints throughout
- Comprehensive error handling
- Well-documented with extensive comments

### Supported Operations
- `index_documents(paths)` - Index documents with semantic chunking
- `detect_changes_and_update(session_id)` - Detect changes and update KV-cache
- `get_relevant_kv(session_id, query)` - Get KV for relevant chunks
- `save_kv_state(session_id, kv_data)` - Save KV state for rollback
- `rollback(session_id, target_turn)` - Rollback to previous turn
- `prune_chunks(session_id, max_tokens)` - Prune low-relevance chunks

### Storage
- Location: `~/.stele-context/` (configurable)
- Database: SQLite with WAL mode
- KV-cache: Serialized tensors in session directories
- Metadata: Chunks, documents, sessions, session-chunks

### Performance
- Instant KV restoration for unchanged documents (100% token savings)
- Lazy double-check for minor edits (90%+ token savings)
- Selective reprocessing for significant changes
- O(n) chunk similarity search (will be improved in v0.2.0)

### Known Limitations
- No vector index (O(n) similarity search)
- Paragraph-based chunking only (no code-aware splitting)
- No compression for KV-cache files
- No chunk versioning/history
- Basic semantic signatures (TF-style features)

---

## Version History

| Version | Date | Description |
|---------|------|-------------|
| 1.0.3 | 2026-03-27 | Index health + alerts, search `keyword` mode, hybrid tuning, symbol diagnostics, CI search-regression |
| 0.8.0 | 2026-03-16 | Multi-agent support: RWLock, threaded HTTP, document ownership, optimistic locking, conflict resolution |
| 0.7.0 | 2026-03-16 | Symbol graph, cross-file references, directory indexing, staleness detection, search-with-edges |
| 0.6.0 | 2026-03-15 | Hybrid search, BPE tokens, adaptive HNSW, per-modality thresholds, binary handling |
| 0.5.4 | 2026-03-13 | Codebase audit: bug fixes, dead code removal, deduplication, dynamic versioning |
| 0.5.3 | 2026-03-13 | Better signatures (bigrams, positional features), regex tokenizer, HNSW performance (array.array, cached norms) |
| 0.5.2 | 2026-03-13 | Persistent HNSW index serialization — skip rebuild on startup |
| 0.5.1 | 2026-03-13 | Codebase audit: bug fixes, dead code removal, deduplication, engine delegates to SessionManager |
| 0.5.0 | 2026-03-13 | Context cache overhaul: unified chunks, HNSW wired in, search API, real MCP, JSON storage |
| 0.4.1 | 2026-03-13 | Bug fixes, dead code removal, code simplification |
| 0.4.0 | 2026-03-12 | Vector index, compression, adaptive chunking |
| 0.3.0 | 2026-03-12 | Multi-modal support |
| 0.2.0 | 2026-03-12 | Test suite, CI/CD, optional dependencies |
| 0.1.0 | 2026-03-12 | Initial release |

---

## Upgrade Guide

### From 0.0.x to 0.1.0

This is the initial release, no upgrade needed.

---

## Deprecation Policy

- Features will be deprecated for at least one minor version before removal
- Deprecation warnings will be added to affected functions
- Migration guides will be provided for breaking changes

---

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for information on how to contribute to Stele Context.

---

## License

Stele Context is released under the MIT License. See [LICENSE](LICENSE) for details.
