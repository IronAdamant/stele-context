//! What `tools/list` says about each tool: a one-line description and an
//! `inputSchema` built from the argument table in `signature.rs`, the same
//! table that accepts or rejects a call. The three documents the server
//! sends (`tools_lite.json`, `tools_standard.json`, `tools_full.json`) are
//! generated from here; a test keeps the committed files equal to it, so a
//! schema can never list an argument the server rejects or miss one it
//! takes.

/// One line per tool: what it is for and, where it matters, its default.
const DESCRIPTIONS: &[(&str, &str)] = &[
    ("index", "Build the index or add folders (default: source folders; unchanged skipped). Not needed when the project has .stele-context.toml or a set storage folder: the first lookup builds it, later ones refresh it. waitSeconds returns early with job_id."),
    ("job_status", "Wait for an index job (waitSeconds=0: progress now). Call once, do not poll."),
    ("remove", "Drop a file from the index."),
    ("detect_changes", "What changed since the last index? Lists and re-indexes modified, new and removed files."),
    ("search", "Where is the code that does X? Ranked chunks, the defining one first. For one known name use find_definition."),
    ("agent_grep", "Grep the index; each match with its enclosing fn/class, within max_tokens (default 1000)."),
    ("search_text", "Every indexed chunk with this text or regex (grep's recall). limit defaults to 20."),
    ("query", "A question in words: search, symbol lookups and grep merged. For one known name use find_definition / find_references."),
    ("find_references", "Who uses X? Is X dead? Definition, code lines naming X and verdict; Rust fields by owner; named_in: scripts and docs."),
    ("find_definition", "Where is X defined? Definition rows (path, line, signature). full=true adds text."),
    ("impact_radius", "What breaks if X changes? Dependents/dependencies across files via symbol graph."),
    ("coupling", "Files tied to this one (edges or co_consumers). Check before moving or splitting."),
    ("get_context", "Cached text of files, marked unchanged/changed/new, so unchanged files need no re-read."),
    ("doctor", "Is the index ready? State, counts and the fix in a few lines; full=true for the whole report."),
    ("map", "What is in this file? path=<file>: its symbols with line ranges, to read only what you need. No path: files by size."),
    ("document_lock", "Claim a file: acquire, refresh, release, release_all, status, conflicts, reap."),
    ("annotations", "Persistent file/chunk notes across sessions: create, get, update, delete, search."),
    ("register_dynamic_symbols", "Register runtime symbols (hooks, handlers) that have no definition in the source."),
    ("remove_dynamic_symbols", "Remove the runtime symbols an agent registered."),
    ("llm_embed", "Store your own text as a searchable memory chunk under chunk_id."),
    ("bulk_store_summaries", "Store one-line summaries for chunks (Tier 2); they improve hybrid search."),
    ("enrichment_plan", "Chunks worth summarizing next: the largest ones without a Tier-2 summary."),
    ("get_search_history", "Session searches and outcomes (tag useful_hub, dead_end, corrected)."),
    ("get_session_read_files", "Files already read with get_context in a session."),
    ("detect_modality", "File type of a path: code, text, pdf, image, audio or video."),
    ("get_supported_formats", "Supported file extensions by modality."),
    ("prune_history", "Delete old change-history entries by age or count."),
    ("history", "Indexing history: what each index or detect run changed."),
    ("get_relevant_kv", "Saved KV state of a session that matches a query."),
    ("save_kv_state", "Save per-chunk KV state for a session."),
    ("rollback", "Roll a session back to an earlier turn."),
    ("prune_chunks", "Drop a session's least relevant chunks to fit a token budget."),
    ("list_sessions", "Sessions in the store, optionally for one agent."),
    ("rebuild_symbols", "Rebuild the symbol graph from the stored chunks."),
    ("stale_chunks", "Chunks whose dependencies changed since they were indexed."),
    ("get_dynamic_symbols", "Registered runtime symbols, optionally for one agent."),
    ("list_agents", "Agents registered across worktrees, with heartbeat status."),
    ("get_notifications", "Files other agents changed since you last checked. limit defaults to 20."),
    ("environment_check", "Stale __pycache__, editable-install mismatches and other environment problems."),
    ("clean_bytecache", "Remove orphaned .pyc files from stale __pycache__ directories."),
    ("bulk_store_embeddings", "Store your own embedding vectors for chunks."),
    ("bulk_store_chunk_agent_notes", "Store agent notes on chunks."),
    ("get_chunk_history", "Version history of chunks across indexing runs."),
    ("batch", "Run several tool calls in one request: operations [{method, params}]."),
    ("stats", "Storage statistics (1.x name; doctor covers it)."),
    ("project_brief", "Largest files and extension counts (1.x name; doctor covers it)."),
    ("annotate", "Create one annotation (1.x name; annotations action=create)."),
    ("get_annotations", "Annotations of a target (1.x name; annotations action=get)."),
    ("delete_annotation", "Delete an annotation (1.x name; annotations action=delete)."),
    ("update_annotation", "Update an annotation (1.x name; annotations action=update)."),
    ("search_annotations", "Search annotations (1.x name; annotations action=search)."),
    ("bulk_annotate", "Create many annotations (1.x name; annotations action=bulk_create)."),
    ("acquire_document_lock", "Acquire a lock (1.x name; document_lock action=acquire)."),
    ("refresh_document_lock", "Refresh a lock (1.x name; document_lock action=refresh)."),
    ("release_document_lock", "Release a lock (1.x name; document_lock action=release)."),
    ("get_document_lock_status", "Lock status (1.x name; document_lock action=status)."),
    ("release_agent_locks", "Release an agent's locks (1.x name; document_lock action=release_all)."),
    ("get_conflicts", "Lock conflicts (1.x name; document_lock action=conflicts)."),
    ("reap_expired_locks", "Reap expired locks (1.x name; document_lock action=reap)."),
    ("store_semantic_summary", "Store one chunk summary (1.x name; bulk_store_summaries)."),
    ("store_embedding", "Store one chunk vector (1.x name; bulk_store_embeddings)."),
    ("store_chunk_agent_notes", "Store notes on one chunk (1.x name; bulk_store_chunk_agent_notes)."),
];

/// Closed value sets, as 1.5.2's schemas list them.
const ENUMS: &[(&str, &str, &[&str])] = &[
    (
        "agent_grep",
        "group_by",
        &["file", "scope", "classification"],
    ),
    (
        "annotations",
        "action",
        &["create", "get", "delete", "update", "search", "bulk_create"],
    ),
    ("annotations", "target_type", &["document", "chunk"]),
    ("annotate", "target_type", &["document", "chunk"]),
    ("get_annotations", "target_type", &["document", "chunk"]),
    ("coupling", "mode", &["edges", "co_consumers"]),
    (
        "document_lock",
        "action",
        &[
            "acquire",
            "release",
            "refresh",
            "status",
            "release_all",
            "reap",
            "conflicts",
        ],
    ),
    (
        "get_search_history",
        "outcome",
        &["useful_hub", "dead_end", "corrected"],
    ),
    (
        "impact_radius",
        "direction",
        &["dependents", "dependencies", "both"],
    ),
    ("query", "search_mode", &["hybrid", "keyword"]),
    ("search", "search_mode", &["hybrid", "keyword"]),
];

pub(crate) fn describe(tool: &str) -> &'static str {
    DESCRIPTIONS
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, text)| *text)
        .unwrap_or("")
}

fn enum_of(tool: &str, param: &str) -> Option<&'static [&'static str]> {
    ENUMS
        .iter()
        .find(|(name, key, _)| *name == tool && *key == param)
        .map(|(_, _, values)| *values)
}

/// JSON Schema for one argument type of the table.
fn schema_of(kind: &str) -> crate::json::Value {
    use crate::json::Value;
    let item = |name: &str| {
        Value::object(vec![
            ("type", Value::string("array")),
            ("items", Value::object(vec![("type", Value::string(name))])),
        ])
    };
    match kind {
        "list of strings" => item("string"),
        "list of objects" => item("object"),
        "list of numbers" => item("number"),
        "list" => Value::object(vec![("type", Value::string("array"))]),
        // 2.4: these kinds read well in an argument error but are not JSON
        // Schema types; the Anthropic API rejected the whole tool for them.
        "object of chunk_id to string" => Value::object(vec![
            ("type", Value::string("object")),
            (
                "additionalProperties",
                Value::object(vec![("type", Value::string("string"))]),
            ),
        ]),
        "object of chunk_id to number list" => Value::object(vec![
            ("type", Value::string("object")),
            ("additionalProperties", item("number")),
        ]),
        other => Value::object(vec![("type", Value::string(other))]),
    }
}

/// The `tools/list` entry of one tool.
pub(crate) fn entry(tool: &str) -> crate::json::Value {
    use crate::json::Value;
    let params = super::signature::params(tool).unwrap_or(&[]);
    let mut properties = Vec::new();
    let mut required = Vec::new();
    for (name, needed, kind) in params {
        let mut schema = schema_of(kind);
        if let (Some(values), Value::Object(pairs)) = (enum_of(tool, name), &mut schema) {
            pairs.push((
                "enum".to_string(),
                Value::Array(values.iter().map(|value| Value::string(*value)).collect()),
            ));
        }
        properties.push(((*name).to_string(), schema));
        // The server fills in its own agent_id for write tools.
        if *needed && !(*name == "agent_id" && super::signature::injects_agent(tool)) {
            required.push(Value::string(*name));
        }
    }
    // Advertise shared standalone conventions in inputSchema without duplicating
    // them across all 62 rows in `signature.rs`.
    for (extra_name, extra_kind) in [
        ("project_root", "string"),
        ("allow_home_root", "boolean"),
        ("verbose", "boolean"),
    ] {
        if !properties.iter().any(|(k, _)| k == extra_name) {
            properties.push((extra_name.to_string(), schema_of(extra_kind)));
        }
    }
    if super::LOOKUPS.contains(&tool) && !properties.iter().any(|(k, _)| k == "wait_ms") {
        properties.push(("wait_ms".to_string(), schema_of("integer")));
    }
    let mut schema = vec![
        ("type".to_string(), Value::string("object")),
        ("properties".to_string(), Value::Object(properties)),
    ];
    if !required.is_empty() {
        schema.push(("required".to_string(), Value::Array(required)));
    }
    let mut entry = vec![
        ("name", Value::string(tool)),
        ("description", Value::string(describe(tool))),
        ("inputSchema", Value::Object(schema)),
    ];
    if READ_ONLY.contains(&tool) {
        entry.push((
            "annotations",
            Value::object(vec![("readOnlyHint", Value::Bool(true))]),
        ));
    }
    Value::object(entry)
}

/// 2.6 (the suite's contract C4): tools that change nothing outside Stele's
/// own rebuildable index. A lookup may build or refresh that index (the
/// first lookup on an empty one, `get_context` on a file not yet in it);
/// it writes no notes, locks, sessions or files of the project. Tools
/// that do (index takes index-time locks, annotations, locks, KV, session
/// rollback, removing .pyc files) are not marked.
const READ_ONLY: &[&str] = &[
    "job_status",
    "search",
    "agent_grep",
    "search_text",
    "query",
    "find_references",
    "find_definition",
    "impact_radius",
    "coupling",
    "get_context",
    "doctor",
    "map",
    "enrichment_plan",
    "get_search_history",
    "get_session_read_files",
    "detect_modality",
    "get_supported_formats",
    "history",
    "get_relevant_kv",
    "list_sessions",
    "stale_chunks",
    "get_dynamic_symbols",
    "list_agents",
    "get_notifications",
    "environment_check",
    "get_chunk_history",
    "stats",
    "project_brief",
    "get_annotations",
    "search_annotations",
    "get_document_lock_status",
    "get_conflicts",
];

/// The `tools/list` result for these tools.
pub(crate) fn document(tools: &[&str]) -> String {
    use crate::json::Value;
    crate::json::to_string(&Value::object(vec![(
        "tools",
        Value::Array(tools.iter().map(|tool| entry(tool)).collect()),
    )]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> Vec<(&'static str, Vec<&'static str>, &'static str)> {
        vec![
            (
                "tools_lite.json",
                super::super::mode_names("lite"),
                include_str!("tools_lite.json"),
            ),
            (
                "tools_standard.json",
                super::super::mode_names("standard"),
                include_str!("tools_standard.json"),
            ),
            (
                "tools_full.json",
                super::super::mode_names("full"),
                include_str!("tools_full.json"),
            ),
        ]
    }

    /// `STELE_DUMP_TOOLS=1 cargo test catalog` rewrites the three files.
    #[test]
    fn committed_tool_lists_match_the_argument_table() {
        for (file, names, committed) in modes() {
            let generated = document(&names);
            if std::env::var("STELE_DUMP_TOOLS").is_ok() {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/mcp")
                    .join(file);
                std::fs::write(path, &generated).unwrap();
                continue;
            }
            assert_eq!(
                committed, generated,
                "{file} is stale: run STELE_DUMP_TOOLS=1 cargo test catalog"
            );
        }
    }

    #[test]
    fn every_tool_has_a_description_and_a_schema() {
        for name in super::super::mode_names("full") {
            assert!(!describe(name).is_empty(), "{name}");
            assert!(super::super::signature::params(name).is_some(), "{name}");
        }
        for (tool, param, _) in ENUMS {
            assert!(
                super::super::signature::params(tool)
                    .unwrap()
                    .iter()
                    .any(|(name, _, _)| name == param),
                "{tool}.{param}"
            );
        }
    }

    #[test]
    fn schemas_name_the_required_arguments() {
        let entry = crate::json::to_string(&entry("find_definition"));
        assert!(entry.contains(r#""required":["symbol"]"#), "{entry}");
        let lock = crate::json::to_string(&entry_of("document_lock"));
        assert!(
            lock.contains(r#""action":{"type":"string","enum":["acquire""#),
            "{lock}"
        );
        // index fills in agent_id itself, and since 2.6 paths defaults to
        // the project's source folders: nothing is required.
        let index = crate::json::to_string(&entry_of("index"));
        assert!(!index.contains(r#""required""#), "{index}");
    }

    /// Every `type` in every schema is a JSON Schema type. The Anthropic API
    /// refused `bulk_store_summaries` for `"type": "object of chunk_id to
    /// string"` ("schema/properties/summaries/type must be equal to one of
    /// the allowed values"), and Claude Code then left the tool out.
    #[test]
    fn every_schema_type_is_a_json_schema_type() {
        use crate::json::Value;
        fn visit(value: &Value, tool: &str, bad: &mut Vec<String>) {
            match value {
                Value::Object(pairs) => {
                    for (key, item) in pairs {
                        if key == "properties" {
                            // Keys here are argument names, not keywords.
                            if let Value::Object(params) = item {
                                params
                                    .iter()
                                    .for_each(|(_, schema)| visit(schema, tool, bad));
                            }
                        } else if key == "type" {
                            let ok = matches!(item, Value::String(text) if matches!(
                                text.as_str(),
                                "string" | "number" | "integer" | "boolean" | "object" | "array" | "null"
                            ));
                            if !ok {
                                bad.push(format!("{tool}: {}", crate::json::to_string(item)));
                            }
                        } else {
                            visit(item, tool, bad);
                        }
                    }
                }
                Value::Array(items) => items.iter().for_each(|item| visit(item, tool, bad)),
                _ => {}
            }
        }
        let mut bad = Vec::new();
        for name in super::super::mode_names("full") {
            let entry = entry(name);
            if let Value::Object(pairs) = &entry {
                if let Some((_, schema)) = pairs.iter().find(|(key, _)| key == "inputSchema") {
                    visit(schema, name, &mut bad);
                }
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
        let summaries = crate::json::to_string(&entry("bulk_store_summaries"));
        assert!(
            summaries.contains(
                r#""summaries":{"type":"object","additionalProperties":{"type":"string"}}"#
            ),
            "{summaries}"
        );
    }

    fn entry_of(tool: &str) -> crate::json::Value {
        entry(tool)
    }
}
