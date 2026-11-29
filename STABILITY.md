# API Stability

Stele Context follows [Semantic Versioning](https://semver.org/).

On `main` the public surface is the `stele-context` CLI, the `stele-context-mcp` binary, and the MCP tool names. Commands and tool names do not change incompatibly inside 2.x. New optional flags and new tools may be added.

Stele 2.x is the Rust binary. The 1.x Python package still on PyPI is frozen, unsupported and not part of this repository. Its Python classes are not an API of 2.x.

## What "Stable" Means

- A CLI command, flag or MCP tool name does not change incompatibly within a major version.
- New optional flags, arguments and tools may be added.
- Reply keys are not removed, but new keys may be added.

## Deprecation Policy

Before removing or renaming a command, flag or MCP tool:
1. The old name is kept as an alias for at least one minor version.
2. The CHANGELOG documents the deprecation.

## Currently Deprecated

**MCP surface:** Mode **`full`** still exposes **legacy singleton tool names** (`stats`, `annotate`, per-lock tools, `store_semantic_summary`, …) for backward compatibility. Prefer unified tools on **lite/standard** (`doctor`/`map`, `annotations`, `document_lock`, `bulk_store_summaries`, …). They are MCP discovery aliases.

## Design ceilings (static analysis / product WONTFIX)

These are **accepted limits** of the zero-dep static name graph — not open bugs. Agents should not re-open them without a new design epic:

| Ceiling | Guidance |
|---------|----------|
| **No synthetic reference edges for dynamic-only symbols** | `register_dynamic_symbols` makes symbols visible; use `impact_radius(symbol=…)` / explicit edges. Follow-on: `plan/large-module-split-follow-on.md` is maintainability only — dynamic edges would be a separate epic if ever revisited. |
| **No polymorphic / type-context lattice** | Multi-definition disambiguation is name-based (+ same-file `definition_index` / `shadowed` / `shadow_count`). No runtime type resolution. |
| **Nested block-scope multi-defs** | Shadow fields cover multi-defs in a document; not a full nested scope lattice. |
| **Name-homonym coupling** | Coupling uses symbol names with noise filters; homonyms can still couple (static analysis limit). |

## Product scope (zero-dep core)

The binary has no third-party runtime dependencies and is in a **reasonable stopping place**: hybrid search includes weak-vector and multi-signal BM25 fallbacks with **keyword (`search_mode="keyword"`) as the default**; **`map`** / **`search`** support optional **`path_prefix`** scoping; **`impact_radius`** supports **`summary_mode`** for bounded outputs; agent ritual tools include **`query`**, **`doctor`**, and session provenance. Further improvements that do not change the "no bundled embedding model" story are expected to be **incremental** (heuristics, UX, docs) unless the project explicitly adopts new major features.
