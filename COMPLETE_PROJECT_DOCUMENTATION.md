# Stele Context - Complete Project Documentation

**Last updated:** 2026-12-25. **Release:** Rust crate 2.9.0 (Field Review P0 Bugs 1-4, Velum v0.3.4 subset, Rust-native precision, warm query cache, and `diff-constants`).

The product is the std-only Rust binary.

## Documentation

| Path | Purpose |
|------|---------|
| `README.md` | Install, MCP, and the benchmark table |
| `MIGRATION.md` | 1.5.x Python to 2.0 Rust: flags, store, MCP, media |
| `AGENTS.md` | How agents should use the tools |
| `CLAUDE.md` | Crate map and invariants |
| `CONTRIBUTING.md` | Rust setup and tests |
| `llms.txt` | Short product card |
| `CHANGELOG.md` | Release history, including 1.x |
| `STABILITY.md` | CLI and MCP stability |
| `docs/philosophy.md` | Why there are no crates, Tier 1 vs Tier 2 |
| `docs/architecture.md` | Rust 2.x architecture: native store, search, symbol graph, MCP |
| `docs/agent-workflow.md` | Index, enrich, retrieve |
| `docs/release-2.0.md` | How to cut a 2.x tag |

## Tree

| Path | Purpose |
|------|---------|
| `Cargo.toml`, `Cargo.lock` | Crate `stele-context` 2.9.0. Zero dependencies (pure `std`) |
| `src/` | Library, `stele-context`, `stele-context-mcp` |
| `src/warm.rs` | Fast incremental `--warm` / `warm` pre-warmer with `--background` detached spawn, bounded `--wait-ms`, `--force` corrupt-store repair, and `ready` CLI dispatch |
| `src/diff_constants.rs`, `src/diff_constants_c.rs`, `src/diff_constants_eval.rs`, `src/diff_constants_scan.rs` | Idea 1.6 `diff-constants --ref <path> --target <path> --json` 1-to-1 Rust & C/C++ constant/enum extraction (with C++ raw-string stripping, `u128::MAX`, char literals, logical `!`, bounded recursion) |
| `src/root.rs`, `src/root_guards.rs`, `src/git_autocrlf.rs` | Project root detection, trusted-OS `git_readonly()` / `git_readonly_in()` (`C1-RT-4` case-insensitive `GIT_*` scrubbing, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=NUL`/`/dev/null`, `-c core.fsmonitor=false`, `C2-E2E-1`/`MR2-S-15` pure-Rust Windows `core.autocrlf` lookup with UTF-8 BOM stripping, bare boolean keys, linked worktrees, and main-worktree `config.worktree` when `extensions.worktreeConfig = true`), path confinement (blocking `.git`/`.sigillum`, symlinks/junctions, DOS devices, ADS), `.stele-context.toml` `storage_dir` confinement, and KV filename token validation |
| `src/doctor.rs`, `src/doctor_store.rs` | Environment health report and snapshot parser (fails closed exit `1` on corrupt snapshot) |
| `src/json.rs`, `src/json_py.rs` | Std-only RFC 8259 JSON parser/writer (depth-capped, UTF-16 surrogate pairs) and Python `repr()` diagnostics |
| `src/pyre/mod.rs`, `src/pyre/eval.rs` | Depth- and fuel-bounded linear/backtracking regex parser and evaluator |
| `src/bin/stele-bench/` | B1 floor and D13 gate. Not shipped in the GitHub Release |
| `src/engine/` | Index, detect, freshness, search, query, warm O(1) `query_cache.rs`, vocab expansion (`vocab.rs`), overlays, locks |
| `src/chunk/`, `src/search/`, `src/store/` | Chunks, BM25, on-disk state (`Symbol` carries `item_kind`, `cfg_test`, `cfg_gates`) |
| `src/symbols/`, `src/lang/`, `src/syntax/` | Extractors, lossless scanners, and Rust-native precision (`rust_precision.rs`, `rust_cfg.rs`, `rust_impls.rs`) |
| `src/media/`, `src/mcp/`, `src/http_serve.rs` | Media (`inflate.rs` bounds- & 16 MiB bomb-capped), stdio MCP (`src/mcp/roots.rs` dynamic `RootPool`, `C2-CB-1` oversized-line primitive `id` recovery, `C2-CB-7` non-primitive `id` refusal, `src/mcp/fence.rs` JSON-safe `<stored-data>` & `<tool_output>` prompt-injection fencing, `src/mcp/redact.rs` + `src/mcp/redact_url.rs` `C1-RT-12`/`C2-RT-11`/`MR2-L-5` invisible-char `CleanView`, pre-truncation `redact_preview`, & `\u0040`/`\u003a` URL secret redaction, `$HOME` refusal, compact `<= 3.5 KB` shaper, non-error `indexing`), local HTTP (tool-group enforcement, checked `Content-Length`, no wildcard CORS) |
| `src/velum/` | Verbatim embedded Velum v0.3.4 subset (`compact.rs`, `crypto.rs`, `health.rs`, `json.rs`, `json_parse.rs`, `root.rs`; verified by `tests/velum_copy.rs` and `velum embed-check src/velum`) |
| `tests/field_review_p0.rs`, `tests/rust_precision_and_diff.rs`, `tests/qa_pass1_fixes.rs`, `tests/mr1_fixes.rs`, `tests/qa_pass2_p0.rs`, `tests/qa_pass2_p1_p2.rs`, `tests/c1_regressions.rs`, `tests/c2_regressions.rs`, `tests/mr2_regressions.rs` | End-to-end verification for P0 Bugs 1-4, Rust precision, warm query latency, `diff-constants`, Pass #1 QA (`S1-S6`), Meta-Review #1 (`MR1-5`, `MR1-7`, `MR1-28`), Pass #2 Adversarial QA (`SC-P2-1`..`SC-P2-13`), Combined Suite #1 (`C1-RT-12`, `C1-RT-4`), Combined Suite #2 (`C2-RT-10`, `C2-RT-11`, `C2-CB-1`, `C2-CB-7`, `C2-E2E-1`), and Meta-Review #2 (`MR2-L-5`, `MR2-S-15`) |
| `wiki-local/` | Local wiki (`index.md`, `spec-project.md`, `glossary.md`, `versions/v2.9.0-evolution.md`, `versions/v2.9.0-pass2-qa.md`, `versions/v2.9.0-velum-0.3.3.md`, `versions/v2.9.0-velum-0.3.4.md`) |
| `parity/fixtures/` | Small files in many languages, including media. Rust tests read them |
| `parity/goldens/` | `fixtures.json`, `media.json`, `corpora.json`, `extensions.json` |
| `parity/.cache/` | Gitignored rich and flask trees from `scripts/fetch_corpora.sh` |
| `bench/baseline/` | Fixed speed floor: recorded medians (`summary.json`, `raw.jsonl`) |
| `bench/rust-b1.json`, `bench/rust-rich.json` | Recorded Rust timings |
| `scripts/install.sh`, `scripts/install.ps1` | Install a release binary |
| `scripts/fetch_corpora.sh` | Download pinned corpora for tests |
| `npm/stele-context/` | Optional Node launcher. package.json is private. Not on npm, and no workflow publishes it |
| `server.json`, `.mcp.json` | MCP registry and a local client example |
| `.github/workflows/rust.yml` | Format, zero-deps, tests, B1 fixed speed floor. Linux, macOS, Windows. Nothing installs Python |
| `.github/workflows/benchmark-gate.yml` | D13 via `stele-bench gate` |
| `.github/workflows/release-rust.yml` | `v2.*` GitHub Release binaries |

No workflow publishes to PyPI. The 1.x Python package still on PyPI is frozen, unsupported and not built from this repository.
