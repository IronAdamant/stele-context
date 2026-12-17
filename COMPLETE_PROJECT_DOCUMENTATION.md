# Stele Context - Complete Project Documentation

**Last updated:** 2026-12-17. **Release:** Rust crate 2.8.0 (unreleased changes on branch).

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
| `Cargo.toml`, `Cargo.lock` | Crate `stele-context` 2.8.0. No dependencies |
| `src/` | Library, `stele-context`, `stele-context-mcp` |
| `src/bin/stele-bench/` | B1 floor and D13 gate. Not shipped in the GitHub Release |
| `src/engine/` | Index, detect, freshness, search, query, vocab expansion (`vocab.rs`), overlays, locks |
| `src/chunk/`, `src/search/`, `src/store/` | Chunks, BM25, on-disk state |
| `src/symbols/`, `src/lang/`, `src/syntax/` | Extractors and lossless scanners |
| `src/media/`, `src/mcp/`, `src/http_serve.rs` | Media, stdio MCP, local HTTP |
| `src/velum/` | Verbatim embedded Velum core subset (`crypto.rs`, verified by `tests/velum_copy.rs`) |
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
