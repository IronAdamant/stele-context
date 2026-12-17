# Stele Context

**A fast, private, local memory for AI coding assistants.**

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89+-orange.svg)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-zero-green.svg)](https://github.com/IronAdamant/stele-context)
[![CI](https://github.com/IronAdamant/stele-context/actions/workflows/rust.yml/badge.svg)](https://github.com/IronAdamant/stele-context/actions/workflows/rust.yml)

---

## Why Stele Context Exists (Plain-English Overview)

### The problem
Every time you start a new session with an AI coding assistant (like Claude Code, Cursor, or another MCP client), it starts with a blank slate. To answer a simple question — *"Where is login handled?"* or *"What breaks if we change this billing rule?"* — the AI burns time and context budget re-reading folders of files over and over, repeating searches that already failed yesterday, or missing files that a teammate edited ten minutes ago.

### How Stele Context fixes it
Stele Context reads your project once and keeps a compact, up-to-date map of it right on your computer. When an AI assistant needs to look something up, it asks Stele instead of scanning the entire codebase from scratch:

- **Instant answers without re-reading everything:** The AI can jump straight to where something is defined, see every place in the project that relies on it, and inspect only the changed lines when a file has been edited.
- **Always current with your latest work:** Whenever a file changes or a teammate commits new code, Stele automatically refreshes its local index before answering — so the AI never gives confident answers based on yesterday's code.
- **Shared memory across sessions and parallel assistants:** Handoff notes, file reservations, read history, and past search trails (including which leads were useful and which were dead ends) stay on disk. Tomorrow's session or a second AI assistant picks up right where the first left off.
- **100% private and offline:** Everything runs locally as a single self-contained program with zero third-party packages, zero cloud accounts, and zero background network calls. It never bundles or calls an AI model of its own.

### Everyday examples

1. **Checking blast radius before an edit:** Before changing how invoices are taxed, your AI assistant asks Stele what depends on that logic. Instead of doing noisy text searches that hit comments and unrelated files, it gets the exact code paths, plus any scripts or docs that reference the same name.
2. **Preventing wasted repeat work:** An assistant investigates a bug on Monday, discovers a dead-end search path, and records a brief handoff note. On Tuesday, a fresh session sees the warning automatically and skips the dead end instead of burning another 15 minutes retracing old steps.
3. **Keeping multi-branch work clean:** When two assistants work on separate branches of the same project at once, Stele reuses the main project index and overlays only the handful of files that differ on each branch — keeping answers fast and accurate without clobbering shared files.
4. **Zero clutter on repositories you just want to inspect:** Opening Stele on an untouched repository to look around leaves zero extra folders or lockfiles behind until you explicitly ask it to index the project.

### Key benefits
- **Lower token spend & faster answers:** Targeted lookups replace full-folder reads and repetitive grep loops.
- **Higher accuracy:** Distinguishes real code definitions and references from plain comments, and refuses to answer from an empty or silently outdated index.
- **Safe supply chain:** Built as a single Rust executable using only the standard library — zero external crates to audit or break.
- **Seamless team handoffs:** Preserves what was read, searched, and annotated between sessions.

*Looking to understand the architecture, MCP tool catalog, or CLI commands? Read the [Technical Reference](#technical-reference) below. Are you an AI coding agent working in or with this repository? Start with [AGENTS.md](AGENTS.md).*

---

## Technical Reference

Stele Context (`v2.8.0`) is the **local code index, hybrid retrieval, symbol graph, and cross-session context cache** in the IronAdamant suite. It ships as a single static Rust binary (`stele-context` and `stele-context-mcp`) built with **zero third-party dependencies** (`[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` are all empty; `Cargo.lock` contains strictly 1 package), **zero network calls**, and **no bundled embedding model** (optional Tier-2 summaries and 128-dim vectors are supplied by the calling agent).

> **For AI coding agents:** See [AGENTS.md](AGENTS.md) for the single-file operational contract, module map, invariants, schemas, and commands.

### Architecture at a glance

1. **Walk (`src/walk.rs`, `src/gitignore.rs`, `src/root.rs`).** Resolves the project root from the nearest `.git` or `.stele-context.toml` (falling back to `~/.stele-context/` with absolute paths). Respects `.gitignore`, skips dot-directories/build/vendor folders and Wikifier state files (`file_health.*`, `library.md`, `pending_updates.md`, `journal/`, `index.html`). All read-only `git` subprocesses pass `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0`.
2. **Chunk (`src/chunk/`).** Splits code at definition boundaries and prose into token-budgeted passages, merging similar neighbors. Reads PDFs page-by-page and extracts metadata chunks for images, audio, and video (std-only `src/media/`).
3. **Index (`src/engine/`, `src/symbols/`, `src/lang/`, `src/syntax/`, `src/search/`).** Builds 128-dim signatures, BM25 postings (`bm25.bin`), optional HNSW vector index (`src/search/hnsw.rs`), lossless per-language syntax scans, and cross-file symbol definitions/references/edges across Python, JS/TS, Go, Rust, Java, C#, Swift, and more.
4. **Store (`src/store/`).** Native JSON + compact binary caches under `<project>/.stele-context/store/` (`snapshot.json`, `signatures.bin`, `bm25.bin`, `summary.json`, `job.json`). Cross-worktree locks live in `<git-common-dir>/stele-context/coordination.json`.
5. **Serve (`src/mcp/`, `src/http_serve.rs`, `src/cli.rs`).** `serve-mcp` speaks newline-delimited JSON-RPC on stdio; `serve` exposes lite tools over local HTTP; CLI prints JSON by default (`--human` for readable text).

`.stele-context.toml` keys (`chunk_size`, `max_chunk_size`, `skip_dirs`, `respect_gitignore`, `storage_dir`, ...) are listed in [MIGRATION.md](MIGRATION.md#configuration-keys).

### Install

```bash
curl -fsSL https://raw.githubusercontent.com/IronAdamant/stele-context/v2.8.0/scripts/install.sh | sh
```

On Windows run `scripts/install.ps1`, or download `stele-context-<target>` from [GitHub Releases](https://github.com/IronAdamant/stele-context/releases). From source (Rust 1.89+):

```bash
cargo build --release --locked
```

This produces `target/release/stele-context` and `target/release/stele-context-mcp`.

### Connect an MCP client

**Claude Code:**

```bash
claude mcp add stele-context -- stele-context serve-mcp
```

**JSON settings (Cursor, Claude Desktop, Windsurf, Cline, etc.):**

```json
{
  "mcpServers": {
    "stele-context": {
      "command": "stele-context",
      "args": ["serve-mcp"],
      "env": { "STELE_MCP_MODE": "lite" }
    }
  }
}
```

Other clients use the same command. `lite` (the default) exposes 26 tools; `standard` adds sessions, history and bulk embeddings (44); `full` adds the 1.x singleton names (62). Every mode lists each tool with a one-line description and its arguments (types, required ones, allowed values): `tools/list` is 10,387 bytes in lite, 14,677 bytes in standard and 19,278 bytes in full (1.5.2: 26.3, 33.3 and 37.7 KB). Results that can run long come back compact (a definition is its signature and a short preview, `index` reports counts); `full=true` on those tools returns everything, see [MIGRATION.md](MIGRATION.md#deliberate-differences).

## Tool groups

Every MCP tool is in one group. `core` is always on; the others can be switched off so an agent that also runs another IronAdamant tool sees each feature once. Groups only shape the MCP tool list. The CLI is not affected.

| Group | Tools (lite, then the extra ones in standard/full) | Overlaps with |
|---|---|---|
| `core` | doctor, map, get_context, detect_modality, get_supported_formats; environment_check, clean_bytecache, batch, stats, project_brief | always on |
| `index` | index, job_status, remove, detect_changes; history, prune_history, get_chunk_history, stale_chunks | |
| `search` | search, search_text, agent_grep, query, get_search_history, get_session_read_files | |
| `symbols` | find_definition, find_references, impact_radius, coupling, register_dynamic_symbols, remove_dynamic_symbols; rebuild_symbols, get_dynamic_symbols | |
| `embeddings` | llm_embed, bulk_store_summaries, enrichment_plan; bulk_store_embeddings, store_semantic_summary, store_embedding | |
| `notes` | annotations; bulk_store_chunk_agent_notes, annotate, get_annotations, update_annotation, delete_annotation, search_annotations, bulk_annotate, store_chunk_agent_notes | Trammel notes, Wikifier notes |
| `locks` | document_lock; list_agents, acquire_document_lock, refresh_document_lock, release_document_lock, get_document_lock_status, release_agent_locks, get_conflicts, reap_expired_locks | Chisel locks, Trammel claims, CoordinationHub leases |
| `messages` | get_notifications (standard/full) | CoordinationHub messages |
| `kv` | save_kv_state, get_relevant_kv, rollback, prune_chunks, list_sessions (standard/full) | |

The agent picks the groups for a project in its `AGENTS.md` (or `GEMINI.md` fallback when `AGENTS.md` is absent; see [Choosing groups](#choosing-groups)). An operator can override that in the client's `env` block:

```json
"env": { "STELE_DISABLE": "locks,notes" }
```

- `STELE_TOOLS`: comma-separated groups and/or tool names to keep (plus `core`); `all` keeps everything.
- `STELE_DISABLE`: groups and/or tool names to hide, applied after `STELE_TOOLS`.
- Case and spaces are ignored and a blank value counts as unset. They combine with `STELE_MCP_MODE`, which still picks lite, standard or full.
- An unknown name, or `core` or a core tool in `STELE_DISABLE`, stops the server with one line on stderr and exit code 2, so the client shows it as failed.
- A hidden tool is absent from `tools/list`; calling it anyway returns `isError` with the line to change, e.g. `tool "document_lock" is disabled (group "locks") by STELE_DISABLE; remove "locks" from it to enable`.
- `initialize` instructions (and `doctor`, when anything is hidden) carry one line with the groups that are on and off.

`tools/list` size with everything on, then with `locks`, `notes`, `messages`, or `locks,notes,messages` off: lite 10,387 / 9,949 / 9,828 / 10,387 / 9,390 bytes (no `messages` in lite); standard 14,677 / 14,025 / 13,898 / 14,364 / 12,933 bytes; full 19,278 / 16,889 / 16,553 / 18,965 / 13,851 bytes.

## Choosing groups

An agent sets Stele's groups for a project with `stele:` lines in the first `agent-tools` fenced block of the project's `AGENTS.md` (or `GEMINI.md` fallback when `AGENTS.md` is absent, resolved in the project root: the directory with `.git` or `.stele-context.toml`, else the server's working directory):

````markdown
```agent-tools
# one agent works here; CoordinationHub owns leases
stele: disable locks, notes
```
````

Turn a group off when something else does its job:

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

### What's new in v2.8.0 (Section 2 Evolution)

- **Zero-pollution startup & `.git/info/exclude` (`#153`):** Starting `serve-mcp` and running read-only calls (`doctor`, `find_definition`, `query`, `stats`, `detect_changes`, `get_search_history`, `document_lock status`, etc.) on an untouched git repository without `.stele-context.toml` or a set storage folder (`STELE_CONTEXT_STORAGE_DIR` / `--storage-dir`) creates zero `.stele-context/` files or lockfiles (lookups return `status: "not_indexed"` until explicit `index` or opt-in). Creating a repo-local `.stele-context/` store idempotently registers `.stele-context/` in `.git/info/exclude`.
- **Read-only Git lock hygiene:** Every read-only `git` subprocess across `src/` routes through `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` (`src/root.rs`), preventing `.git/index.lock` contention during parallel agent runs.
- **Vocabulary-grounded query expansion (`#161`):** `query` (`src/engine/vocab.rs`) expands natural-language and split-identifier queries strictly against verified symbol identifiers already present in `snapshot.json` (`expanded_terms`, honoring `path_prefix`). Ungrounded queries never fabricate synonyms and return plain zero-matches.
- **Persisted search trail outcomes (`#162`):** `get_search_history` accepts optional `pattern`, `outcome` (`useful_hub`, `dead_end`, `corrected`), and `note` to tag `State.search_log` rows in `snapshot.json`; `query` surfaces `prior_outcomes` and `trail_warning` so later scouts skip exhausted trails. CLI adds `search-history` and `session-reads`.
- **Persisted session read provenance:** `get_context` with `session_id` persists `Session.reads` and `Session.read_meta` in `snapshot.json`, so `get_session_read_files` survives server restarts.
- **Graph & vector accuracy:** `impact_radius` honors `direction` (`dependents`, `dependencies`, `both`; CLI `--direction`, failing closed on invalid values); `coupling(mode="co_consumers")` projects real shared downstream consumers over symbol edges (`shared_consumers`, `shared_consumer_count`, `jaccard`, `exclude_symbols`); `bulk_store_embeddings`, `store_embedding`, and HNSW enforce 128-dim finite vectors.
- **`GEMINI.md` tool-group fallback:** `src/mcp/groups.rs` falls back to `GEMINI.md` when `AGENTS.md` is absent and live-reloads changes via `notifications/tools/list_changed`.

### Core operational guarantees (2.5–2.7)

- **Never answers from an empty index (`2.6`):** When the project has `.stele-context.toml` or a set storage folder (`STELE_CONTEXT_STORAGE_DIR` / `--storage-dir`), the first lookup indexes source folders and waits up to 10 s (`STELE_FIRST_INDEX_WAIT_SECONDS`), or returns `isError` with `status: "building"`, `job_id`, and a `job_status` call to wait once (do not poll). `stele-context ready --json` reports `state` (`missing`, `empty`, `building`, `ready`, `damaged`), `behind_commits`, and `analysed_at` in milliseconds from `store/summary.json` and `store/job.json`.
- **Never answers from a stale index in silence (`2.7`):** Before answering, read lookups compare `.git/HEAD` and indexed folders' mtime/size (one folder listing per folder, ~6 ms per 1,000 files on Windows) and refresh incrementally (`index_refreshed`), or fall back to a background job / explicit `index_behind` warning if refresh cannot complete.
- **Fields and `named_in` (`2.5`):** `find_references` tracks Rust struct/enum fields (`field_access`, `struct_field`, `write: true`, `owner`), excludes `self_references` from `total`, and surfaces cross-language/doc/string mentions (`named_in` and CamelCase `named_in.variants`) on `find_references` and `impact_radius`.
- **Git worktrees (`2.4`):** Pass `worktree_root` (CLI `--worktree` or env `STELE_WORKTREE_ROOT`) to query the main index plus an in-memory overlay of files that differ in that worktree without mutating main's store.
- **Mem-Harness integration:** Under `MEM_HARNESS=1`, hints prefix tools with `MEM_HARNESS_TOOL_PREFIX`, omit standalone config advice, and never mention disabled tools.

### Quickstart (MCP & CLI)

**MCP session:**

```text
doctor                                    -> ready or not, and the fix
index {}                                  -> source folders; blocks until done
query {"query": "how is auth checked", "session_id": "s1"}
find_references {"symbol": "check_token"}
get_context {"document_paths": ["src/auth.py"], "session_id": "s1"}
annotations {"action": "create", "target": "src/auth.py", "target_type": "document",
             "content": "token refresh is racy; see issue 12", "tags": ["handoff"]}
```

**CLI (JSON output by default; add `--human` for text):**

```bash
stele-context ready --json
stele-context index .
stele-context query "how is auth checked"
stele-context find-references check_token
stele-context impact-radius check_token --direction both
stele-context search-history --session-id s1 --pattern "auth" --outcome useful_hub
stele-context detect
```

### When to use Stele instead of grep

| Question | Stele | Why it beats grep |
|---|---|---|
| Where is `X` defined? | `find_definition` | Definition rows only (`fn`, `struct`, `trait`, `macro_rules!`, `const`, `pub(crate) fn`, ...) with signature line |
| Who uses `X`? Is it dead? | `find_references` | Definition first, then code uses (comments/strings skipped), plus `referenced` / `unreferenced` verdict |
| Where is field `x` read or written? | `find_references` | Rust struct/enum fields (`field_access`, `struct_field`, `write: true`, `owner`) |
| Which scripts and docs name `X`? | `find_references`, `impact_radius` | `named_in`: other-language scripts, Markdown, TOML, and string literals the compiler never sees |
| What breaks if `X` changes? | `impact_radius` | Follows symbol graph (`dependents` / `dependencies` / `both`) across files, plus `named_in` |
| Where is the `Game` trait? | `search` | Chunk defining the queried names ranks first |
| What is in this 3,000-line file? | `map path=<file>` | Every definition with `start` and `end` lines so you read only needed slices |

### Coming from the Python 1.5 package

2.x is this Rust binary: same tools, same results, faster. The 1.x Python package still on PyPI is frozen, unsupported, and not part of this repository; do not install it. A 1.5 `stele_context.db` is copied into the native store on first open and left unmodified. [MIGRATION.md](MIGRATION.md) lists every difference.

### Benchmarks

Recorded on Linux 6.12.94+ x86_64, 4 vCPU, rustc 1.99.1, release build, 5 runs, rich 13.9.4 (496 documents after image indexing). The floor column is the fixed speed floor in `bench/baseline/summary.json` (recorded once, 4 Nov 2026, from 1.5.1, never re-measured). Every Rust median is strictly below its floor. CI enforces startup via `stele-bench floor --group b1 --check-floor` and PR latency via `stele-bench gate`.

| Command | Rust median | Rust min-max | Peak RSS | Floor median |
|---|---:|---:|---:|---:|
| `cli --version (startup)` | 1.8 ms | 1.7-2.5 | 10.5 MB | 79.4 ms |
| `cli --help` | 1.7 ms | 1.7-1.8 | 10.6 MB | 75.7 ms |
| `cli index . (cold, empty store)` | 8849.8 ms | 8823.0-8860.3 | 82.8 MB | 10656.1 ms |
| `cli index . (warm, nothing changed)` | 72.6 ms | 71.7-75.8 | 69.6 MB | 197.8 ms |
| `cli detect (nothing changed)` | 66.7 ms | 66.4-66.9 | 69.7 MB | 167.9 ms |
| `cli stats` | 62.7 ms | 62.7-62.8 | 69.6 MB | 162.5 ms |
| `cli doctor` | 50.6 ms | 50.5-51.2 | 52.0 MB | 189.7 ms |
| `cli map --json` | 97.5 ms | 97.2-97.7 | 69.6 MB | 163.3 ms |
| `cli project-brief --json` | 61.4 ms | 61.2-62.2 | 69.7 MB | 165.5 ms |
| `cli search hybrid --json` | 72.2 ms | 72.1-72.3 | 69.6 MB | 169.0 ms |
| `cli search keyword --json` | 71.9 ms | 71.5-72.3 | 69.6 MB | 161.2 ms |
| `cli search-text --json` | 62.5 ms | 62.0-62.9 | 69.6 MB | 141.9 ms |
| `cli agent-grep --json` | 63.9 ms | 63.7-93.6 | 69.7 MB | 228.3 ms |
| `cli query --json` | 73.3 ms | 72.9-74.0 | 69.7 MB | 193.5 ms |
| `cli find-definition --json` | 61.8 ms | 61.5-62.2 | 69.6 MB | 141.4 ms |
| `cli find-references --json` | 63.7 ms | 63.3-64.0 | 69.7 MB | 166.2 ms |
| `cli impact-radius --json` | 66.9 ms | 66.7-67.4 | 69.7 MB | 179.6 ms |
| `cli coupling --json` | 63.4 ms | 63.0-63.5 | 69.7 MB | 185.3 ms |
| `cli enrichment-plan --json` | 62.4 ms | 62.0-68.9 | 69.7 MB | 137.7 ms |
| `cli history --json` | 61.7 ms | 61.2-61.9 | 69.7 MB | 135.1 ms |

### Build, test & verification

```bash
cargo fmt --check
cargo test --locked                                         # Rust only; includes doc parity & zero-deps guards
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
./target/release/stele-bench floor --binary ./target/release/stele-context --group b1 --runs 10 --check-floor
```

`[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` stay empty (`cargo_manifest_and_lock_are_std_only`). Nothing in the repository installs or starts Python (`tests/no_python_reference.rs`).

### Further documentation

- **[AGENTS.md](AGENTS.md)** — Single-file agent guide (architecture map, hard invariants, Section 2 schemas, MCP/CLI contracts, gotchas)
- [docs/architecture.md](docs/architecture.md) — Rust 2.x native store, search, symbol graph, and MCP internals
- [docs/agent-workflow.md](docs/agent-workflow.md) & [docs/philosophy.md](docs/philosophy.md) — Tier 1 vs Tier 2 and agent workflows
- [MIGRATION.md](MIGRATION.md), [CHANGELOG.md](CHANGELOG.md), [CONTRIBUTING.md](CONTRIBUTING.md), [STABILITY.md](STABILITY.md)

### License

MIT. See [LICENSE](LICENSE).
