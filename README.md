# Stele Context

**A local, persistent code index for AI coding agents, served over MCP.** One static binary, no dependencies, no network.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89+-orange.svg)](https://www.rust-lang.org/)
[![Zero Dependencies](https://img.shields.io/badge/dependencies-zero-green.svg)](https://github.com/IronAdamant/stele-context)
[![CI](https://github.com/IronAdamant/stele-context/actions/workflows/rust.yml/badge.svg)](https://github.com/IronAdamant/stele-context/actions/workflows/rust.yml)

## What it is

Stele indexes a project once and keeps that index on disk. An agent (Claude Code, Cursor, any MCP client) then asks it for what it needs instead of re-reading the tree every session:

- **Search**: keyword (BM25) by default, exact text or regex, and a hybrid rank when an agent has stored summaries or vectors.
- **Symbols**: where a name is defined, who references it, what an edit would touch.
- **Change detection**: size and mtime first, SHA-256 when they differ; `get_context` returns a diff when a cached file changed.
- **Shared memory between agents and sessions**: annotations, document locks, notifications, search history, and summaries live in the project's `.stele-context/` store, so a second agent or tomorrow's session picks up where the first left off.

Everything runs offline. Stele does not bundle a model and never calls one; Tier-2 summaries and vectors are supplied by the agent.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/IronAdamant/stele-context/v2.8.0/scripts/install.sh | sh
```

On Windows run `scripts/install.ps1`, or download `stele-context-<target>` from the [releases](https://github.com/IronAdamant/stele-context/releases). From source: `cargo build --release` (Rust 1.89+). The binaries are `stele-context` and `stele-context-mcp`.

## Connect an MCP client

**Claude Code**:

```bash
claude mcp add stele-context -- stele-context serve-mcp
```

or in a settings file:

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

Other clients use the same command. `lite` (the default) exposes 26 tools; `standard` adds sessions, history and bulk embeddings (44); `full` adds the 1.x singleton names (62). Every mode lists each tool with a one-line description and its arguments (types, required ones, allowed values): `tools/list` is 10,290 bytes in lite, 14,580 bytes in standard and 19,181 bytes in full (1.5.2: 26.3, 33.3 and 37.7 KB). Results that can run long come back compact (a definition is its signature and a short preview, `index` reports counts); `full=true` on those tools returns everything, see [MIGRATION.md](MIGRATION.md#deliberate-differences).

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

The agent picks the groups for a project in its AGENTS.md (or GEMINI.md fallback when AGENTS.md is absent; see [Choosing groups](#choosing-groups)). An operator can override that in the client's `env` block:

```json
"env": { "STELE_DISABLE": "locks,notes" }
```

- `STELE_TOOLS`: comma-separated groups and/or tool names to keep (plus `core`); `all` keeps everything.
- `STELE_DISABLE`: groups and/or tool names to hide, applied after `STELE_TOOLS`.
- Case and spaces are ignored and a blank value counts as unset. They combine with `STELE_MCP_MODE`, which still picks lite, standard or full.
- An unknown name, or `core` or a core tool in `STELE_DISABLE`, stops the server with one line on stderr and exit code 2, so the client shows it as failed.
- A hidden tool is absent from `tools/list`; calling it anyway returns `isError` with the line to change, e.g. `tool "document_lock" is disabled (group "locks") by STELE_DISABLE; remove "locks" from it to enable`.
- `initialize` instructions (and `doctor`, when anything is hidden) carry one line with the groups that are on and off.

`tools/list` size in 2.8 with everything on, then with `locks`, `notes`, `messages`, or `locks,notes,messages` off: lite 10,290 / 9,852 / 9,731 / 10,290 / 9,293 bytes (no `messages` in lite); standard 14,580 / 13,928 / 13,801 / 14,267 / 12,836 bytes; full 19,181 / 16,792 / 16,456 / 18,868 / 13,754 bytes.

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

## An empty index, index jobs and `ready` (2.6)

Stele never answers a lookup from an empty index as if it were a real one. The first lookup on an index with no documents starts indexing the project's source folders (the top-level folders that hold a file git tracks with a programming-language extension; the whole project without git) and waits up to 10 seconds (`STELE_FIRST_INDEX_WAIT_SECONDS`). A small project is indexed by then and the lookup answers, with `index_built` saying so. On a large one the reply is an error:

```json
{"error": "The index is being built (job index-4120-1: 373/1019 files, 10 s), so find_definition cannot answer yet; an answer now would miss files.",
 "status": "building", "job_id": "index-4120-1",
 "next": "job_status job_id=\"index-4120-1\" waits until it ends (call it once); then call find_definition again."}
```

While a build runs, every tool that reads the store answers that way at once. A lookup about a path the index does not cover says so and gives the `index` call for it; `get_context` on a file not yet indexed indexes it first. "Not found" only means "indexed, and not there", and its `guidance` says which folders were searched.

`index` is a job too. It blocks until it ends by default and returns the index result with `job_id`, `status`, a one-line `summary` and `progress`. Pass `waitSeconds` to return early; `job_status {"job_id": ..., "waitSeconds": ...}` then waits until the job ends (or, with `waitSeconds: 0`, reads its progress at once). Call it once; do not poll. A job stops at its time limit (`STELE_JOB_LIMIT_SECONDS`, default 6 hours) or when the server shuts down, and saves what it indexed, so the next `index` skips those files. `paths` defaults to the source folders.

`stele-context ready --json` prints one line and exits 0, run with the project as the working directory and the server's environment:

```json
{"tool":"stele","version":"2.8.0","ready":false,"state":"building","summary":"Index job index-4120-1 running: 340/1019 files, started 10 s ago.","fix":"job_status job_id=\"index-4120-1\""}
```

`state` is `missing`, `empty`, `building`, `ready` or `damaged` (2.6 also had `stale`; see below). An index behind HEAD is `ready`, and its summary says where it is and that the next lookup refreshes it: `"1019 documents, 23544 symbols, indexed 3 h ago at commit 4885a5da; HEAD is now c52b0047: the next lookup refreshes it."` In a linked git worktree without an index of its own, `ready` and `doctor` report the main checkout's index, which the lookups there use. It reads two small files beside the store (`store/summary.json`, `store/job.json`), never the snapshot, so it answers in milliseconds. Without `--json` it prints the state, the summary and the fix as text. The MCP `doctor` gives the same state, summary and fix in a few lines; `doctor full=true` is the whole report.

## A lookup never answers from an index behind the project (2.7)

Before `find_definition`, `find_references`, `impact_radius`, `coupling`, `search`, `search_text`, `agent_grep`, `query` or `map` answers (MCP and CLI), Stele compares the index with the project: git's HEAD (read from `.git`, git is not run) with the commit the index was built at, and each indexed file's size and mtime with the ones it was indexed with (one listing per folder; no file is opened). When nothing differs the lookup answers at once. When something does, the index is brought up to date first and the reply says so:

```json
"index_refreshed": "The index was behind HEAD (built at 4885a5da, HEAD is c52b0047); refreshed it in 140 ms (4 files indexed, 1 removed)."
```

- After a commit, checkout, rebase or branch switch (HEAD moved either way): the folders the index covers, incrementally (files whose size and mtime match are skipped, gone ones dropped, new ones added).
- After uncommitted edits: the edited and deleted files, and the folders that hold new files of an indexed kind.
- A refresh that does not finish within the lookup's wait (`STELE_FIRST_INDEX_WAIT_SECONDS`, 10 s) goes on as an index job, and the lookup answers `status: "building"` with `job_id` and `index_behind` (below) instead of answering from the old index.
- A refresh that fails leaves the answer from the old index with `index_behind` first in the reply: `warning` (what is behind, why, and "do not take a missing result as proof"), `indexed_head`, `indexed_ago`, `head`, `commits_ahead_of_index` (from `git rev-list` when git is there), `files_changed` and `fix`. A "not found" `guidance` starts with the same warning.
- The MCP server is long-lived; a commit in the middle of a session is seen by the next lookup.
- In a worktree (`worktree_root`, `STELE_WORKTREE_ROOT`, or a server started in one) the overlay already re-checks every file on every call.
- Not seen until the next commit or `index`: a new, uncommitted file in a folder that holds no indexed file yet.

The check costs one read of `.git/HEAD` and one folder listing per folder with indexed files: about 6 ms on 1,000 indexed files and 55 ms on 10,000 (Windows 11, release build, measured on generated Rust projects). A `stat` per file instead cost 230 ms and 2.2 to 3.2 s there, because Windows opens each file. A CLI lookup does the check on a second thread while it loads the store, so on a current index it is no slower than 2.6.1's; an MCP lookup, whose store is already loaded, pays it before each answer (about 2.6 ms per 1,000 indexed files on Windows; see the 2.7.0 changelog).

Behind Mem-Harness (`MEM_HARNESS=1`), hints name tools with `MEM_HARNESS_TOOL_PREFIX` (`stele_index`), standalone advice (an `mcp_config` block) is left out, and no hint names a tool the session has switched off.

## Zero-pollution startup, grounded query expansion and graph accuracy (2.8)

- **Deferred store creation & `.git/info/exclude`:** Starting `serve-mcp` and running read-only calls (`doctor`, `find_definition`, `query`, `stats`, `get_search_history`, `document_lock status`, etc.) on an untouched git repository without `.stele-context.toml` creates zero `.stele-context/` files or lockfiles. Calling `index` (or an explicit write) opts in, creates the store, and registers `.stele-context/` in `.git/info/exclude`. All read-only `git` subprocesses pass `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0`.
- **Persisted session reads:** `get_context` with `session_id` persists `Session.reads` into `snapshot.json`, so `get_session_read_files` survives server restarts.
- **Vocabulary-grounded query expansion & persisted search outcomes:** `query` expands terms strictly against verified symbol identifiers already present in `snapshot.json` (never hallucinated synonyms; ungrounded terms stay plain zero-matches). `get_search_history` accepts `outcome` (`useful_hub`, `dead_end`, `corrected`) and `note` to tag trails in `snapshot.json`, and `query` surfaces `prior_outcomes` / `trail_warning` so subsequent scouts skip exhausted trails.
- **Graph & vector correctness:** `impact_radius` honors `direction` (`dependents`, `dependencies`, `both`); `coupling(mode="co_consumers")` projects real shared downstream consumers over symbol edges; `bulk_store_embeddings` and `store_embedding` enforce 128-dim finite vectors so mismatched dimensions fail cleanly instead of silently mis-scoring.

## A short session

```text
doctor                                    -> ready or not, and the fix
index {}                                  -> source folders; blocks until done
query {"query": "how is auth checked", "session_id": "s1"}
find_references {"symbol": "check_token"}
get_context {"document_paths": ["src/auth.py"], "session_id": "s1"}
annotations {"action": "create", "target": "src/auth.py", "target_type": "document",
             "content": "token refresh is racy; see issue 12", "tags": ["handoff"]}
```

A second agent, or the next session, starts with `doctor`, then `annotations {"action": "get", "tags": ["handoff"]}`, `get_search_history`, and `detect_changes`. The same commands exist on the CLI:

```bash
stele-context index .
stele-context query "how is auth checked"
stele-context find-references check_token
stele-context detect
```

CLI output is JSON (`--human` for text).

## When to use Stele instead of grep

| Question | Stele | Why it beats grep |
|---|---|---|
| Where is `X` defined? | `find_definition` | The definition rows only (fn, struct, trait, `macro_rules!`, const, `pub(crate) fn` ...) with the signature line, not every call site |
| Who uses `X`? Is it dead? | `find_references` | Definition first, then every code line that calls, method-calls, imports or names `X`, comments and strings skipped, and a `referenced` / `unreferenced` verdict |
| Where is field `x` read or written? | `find_references` | Rust struct and enum-variant fields are definitions (kind `field`, with `owner`). Each use is `field_access` (`.x`) or `struct_field` (`T { x }`), with `write: true` when the line assigns it, borrows it `&mut` or calls `push`, `insert`, `remove`, `retain` ... on it |
| Which scripts and docs name `X`? | `find_references`, `impact_radius` | `named_in`: files of other languages (Python scripts, Markdown, TOML) and string literals that name `X`, as a count per file and the first lines. The compiler never sees these |
| What breaks if `X` changes? | `impact_radius` | Follows the symbol graph across files, plus `named_in` |
| Where is the `Game` trait? | `search` | The chunk that defines the names in the query comes first |
| What is in this 3,000-line file? | `map path=<file>` | Every definition in it with `start` and `end` lines, so you read only the lines you need |

Use grep for other text in strings and comments, and for files outside the index.

### Fields and `named_in` (2.5)

```text
find_references {"symbol": "tasks"}                    -> definition, reads and writes, by owner
find_references {"symbol": "id", "owner": "Task"}      -> only Task's field rows
find_references {"symbol": "model_export"}             -> named_in: scripts/check_export.py:3, docs/tools.md:2
```

- A field use has an `owner` only where the line names the type: `self.x` inside `impl T`, and `T { x }` or `Self { x }` in a literal or pattern. Stele does not infer types, so `other.x` is `name_only: true`; `fields.note` lists the types it may belong to. Fields a macro generates are not seen.
- `total` counts the reference rows, one per line, not the definitions. A use inside the symbol's own definition (a recursive call, `Vec<Tree>` inside `struct Tree`) is under `self_references` and not counted; a symbol that only names itself is `unreferenced`, with a `self_note`. With more than one definition of the name, every use stays a reference.
- For a field name, field rows and plain word matches (a local of the same name) are capped at 50; `fields.omitted` counts the rest, and `total` and the verdict count them all. `owner=T` keeps one type; `full=true` (CLI `--limit 0`) lists every row.
- `named_in` matches the name as a word, and a snake_case name also in kebab-case (`--all-languages`). Lines already in the reply are left out. It is skipped, and says so, for names under 4 characters and for one plain word (`tasks`, `Index`); `named_in=true` scans anyway, `named_in=false` leaves it out. It never changes the verdict. An `unreferenced` symbol that `named_in` finds gets a `note`: a script or a dispatch by string may reach it.

## Git worktrees

When each agent works in its own worktree but the MCP server runs in the main checkout, pass `worktree_root` (the worktree's absolute path) to any read tool, or `--worktree PATH` on the CLI:

```text
find_references {"symbol": "game_frame", "worktree_root": "/repo/.claude/worktrees/lane-a"}
```

To set the worktree once for a session, start the server with `STELE_WORKTREE_ROOT=<absolute path>`; a call's own `worktree_root` still wins.

Stele answers from the main index plus an in-memory overlay of the files that differ in that worktree: new and changed files are re-indexed, deleted ones vanish. Every call re-checks the tree by size and mtime (then the two checkouts' git indexes, then the content hash), so the answer is as current as grep, and nothing is written to the main index. The first call on a fresh worktree of a 1,600-file project takes under a second; later calls about 0.1 s. Replies add `"worktree"` and `"overlay_files"` (files that differ from main). A server started inside a worktree that has no index of its own does this by itself.

A `worktree_root` inside the server's own directory (a server started in a parent folder, asked about a project below it) answers from the main index, which already holds those files. A git checkout outside a server directory that is not itself a git checkout has no main index to overlay; the error names the checkout to start the server in.

## How it works

1. **Walk.** The project root is the nearest directory with `.git` or `.stele-context.toml` (an empty file is enough). `.gitignore` files (the walked directory's, those below it, and inside a git checkout those above it up to the root), dot-directories and the usual build/vendor folders are skipped, and so are the state files Wikifier writes into a project (`file_health.*`, `library.md`, `pending_updates.md`, `journal/`, its `index.html` dashboard ...) unless named explicitly. With no marker, paths are stored as absolute paths and the store lives in `~/.stele-context/`.
2. **Chunk.** Code is split at definitions and text into passages near `chunk_size` tokens; similar neighbours merge. PDFs are read page by page. Images, audio and video become metadata chunks.
3. **Index.** Each chunk gets a 128-value signature, BM25 postings, and symbol rows (definitions and references for Python, JS/TS, Go, Rust, Java, C#, Swift and more), linked into a cross-file edge graph.
4. **Store.** Everything is JSON under `<project>/.stele-context/store/` (`snapshot.json`, `signatures.bin`, `bm25.bin`). Cross-worktree locks live in `<git-common-dir>/stele-context/coordination.json`.
5. **Serve.** `serve-mcp` speaks newline JSON-RPC on stdio; `serve` exposes the lite tools over local HTTP.

`.stele-context.toml` keys (`chunk_size`, `max_chunk_size`, `skip_dirs`, `respect_gitignore`, `storage_dir`, ...) are listed in [MIGRATION.md](MIGRATION.md#configuration-keys).

## Coming from the Python 1.5 package

2.x is this Rust binary: same tools, same results, faster. The 1.x Python package still on PyPI is frozen, unsupported and not part of this repository; do not install it. A 1.5 `stele_context.db` is copied into the native store on first open and left unmodified. [MIGRATION.md](MIGRATION.md) lists every difference.

## Benchmarks

Recorded on Linux 6.12.94+ x86_64, 4 vCPU, rustc 1.99.1, release build, 5 runs, rich 13.9.4 (496 documents after image indexing). The floor column is the fixed speed floor in `bench/baseline/summary.json`: medians recorded once (4 Nov 2026, 8 vCPU host, from the 1.5.1 package) and never re-measured. Every Rust median is strictly below its floor. CI re-checks startup on Linux, macOS and Windows with `stele-bench floor --group b1 --check-floor`, and `stele-bench gate` fails a pull request that is slower than its base.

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

## Development

```bash
cargo fmt --check
cargo test        # Rust only; no Python needed
cargo build --release
./target/release/stele-bench floor --binary ./target/release/stele-context --group b1 --runs 10 --check-floor
```

`[dependencies]`, `[dev-dependencies]` and `[build-dependencies]` stay empty; `cargo_manifest_and_lock_are_std_only` enforces it. Nothing in the repository installs or starts Python; `tests/no_python_reference.rs` keeps it that way. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE).
