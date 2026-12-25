//! Hand-written argument parser. JSON is the default for commands.
//! `--version` and `--help` stay single-purpose text, matching the bench.

use crate::contract::{ErrorBody, Response, EXIT_ERROR, EXIT_USAGE};
use crate::doctor;
use crate::engine::Engine;
use crate::json::Value;
use crate::VERSION;
use std::env;
use std::ffi::OsString;
use std::path::PathBuf;

pub fn run() -> i32 {
    let args: Vec<String> = env::args_os().skip(1).map(lossy).collect();
    // The process exits once the reply is written (`main`).
    dispatch_as(&args, true).emit()
}

pub fn dispatch_in(cwd: PathBuf, args: &[String]) -> Response {
    match parse(args) {
        Ok(mut parsed) => {
            parsed.cwd = Some(cwd);
            parsed.run()
        }
        Err(message) => Response::failure(
            "",
            EXIT_USAGE,
            ErrorBody::new("usage", message, "run stele-context --help"),
        ),
    }
}

pub fn dispatch(args: &[String]) -> Response {
    dispatch_as(args, false)
}

fn dispatch_as(args: &[String], exiting: bool) -> Response {
    if invoked_as_mcp() {
        return dispatch_mcp_args(args);
    }
    match parse(args) {
        Ok(mut parsed) => {
            parsed.exiting = exiting;
            parsed.run()
        }
        Err(message) => Response::failure(
            "",
            EXIT_USAGE,
            ErrorBody::new("usage", message, "run stele-context --help"),
        ),
    }
}

/// Handle CLI arguments when invoked as `stele-context-mcp` so `--help`,
/// `--version`, and unknown flags exit cleanly without blocking on stdin.
pub fn dispatch_mcp_args(args: &[String]) -> Response {
    match args {
        [] => crate::mcp::serve(),
        [flag] if flag == "--help" || flag == "-h" => Response::text(
            0,
            &format!(
                "stele-context-mcp {VERSION} - MCP stdio server for stele-context\nUsage: stele-context-mcp [--storage-dir PATH] [--help | --version]"
            ),
        ),
        [flag] if flag == "--version" || flag == "-V" => {
            Response::text(0, &format!("stele-context-mcp {VERSION}"))
        }
        [flag, dir] if flag == "--storage-dir" && !dir.trim().is_empty() => {
            crate::mcp::serve_with(Some(std::path::Path::new(dir)))
        }
        _ => Response::failure(
            "stele-context-mcp",
            EXIT_USAGE,
            ErrorBody::new(
                "usage",
                format!(
                    "unexpected argument(s) for stele-context-mcp: {}",
                    args.join(" ")
                ),
                "run stele-context-mcp --help",
            ),
        ),
    }
}

struct Parsed {
    help: bool,
    version: bool,
    human: bool,
    /// `--json` (JSON is already the default; `ready` prints text without it).
    json: bool,
    storage: Option<PathBuf>,
    command: Option<String>,
    positionals: Vec<String>,
    search_mode: String,
    symbol: Option<String>,
    session: Option<String>,
    action: Option<String>,
    top_k: usize,
    force: bool,
    scan_new: bool,
    port: u16,
    host: String,
    regex: bool,
    working_tree: bool,
    confirm: bool,
    compact: Option<bool>,
    path_prefix: Option<String>,
    document: Option<String>,
    limit: Option<usize>,
    depth: Option<usize>,
    significance: Option<f64>,
    mode: Option<String>,
    direction: Option<String>,
    outcome: Option<String>,
    pattern: Option<String>,
    summary_mode: bool,
    all_languages: bool,
    /// 2.5 find-references `--owner TYPE` and `--named-in` / `--no-named-in`.
    owner: Option<String>,
    named_in: Option<bool>,
    chunk_id: Option<String>,
    top_n: Option<usize>,
    min_tokens: Option<usize>,
    max_tokens: Option<i64>,
    max_result_tokens: Option<i64>,
    context_lines: Option<i64>,
    meta: bool,
    group_by: Option<String>,
    no_index: bool,
    tags: Vec<String>,
    ann_type: Option<String>,
    note_body: Option<String>,
    cwd: Option<PathBuf>,
    /// 2.4 `--worktree PATH`: answer a read command for that git worktree.
    worktree: Option<String>,
    /// Field Review Bug 1: per-call `--project-root PATH` & `--allow-home-root`.
    project_root: Option<PathBuf>,
    allow_home_root: bool,
    /// Field Review Bug 2: `--warm`, `--background`, `--wait-ms N`.
    warm: bool,
    background: bool,
    wait_ms: Option<u64>,
    /// Field Review Bug 3: `--verbose` opt-in full payload.
    verbose: bool,
    /// Idea 1.6 `diff-constants --ref PATH --target PATH`.
    ref_path: Option<PathBuf>,
    target_path: Option<PathBuf>,
    /// Rust-native precision filters.
    include_tests: Option<bool>,
    cfg_gate: Option<String>,
    kind_filter: Option<String>,
    /// The process exits right after this reply (`run`, not `dispatch`):
    /// the engine's memory is left to the exit instead of being freed one
    /// allocation at a time first (2.7). The store lock goes with the
    /// process, as before.
    exiting: bool,
}

impl Parsed {
    fn run(self) -> Response {
        if self.version {
            return Response::text(0, &format!("stele-context {VERSION}"));
        }
        if self.help && self.command.is_none() {
            return Response::text(0, &help_text());
        }
        // Top-level `stele-context --warm` alias for `stele-context warm`.
        let effective_command = if self.command.is_none() && self.warm {
            Some("warm".to_string())
        } else {
            self.command.clone()
        };
        let Some(command) = effective_command else {
            return Response::text(0, &help_text());
        };
        if self.help {
            return Response::text(0, &help_text());
        }
        if command == "diff-constants" {
            return crate::diff_constants::cli(
                self.ref_path.as_deref(),
                self.target_path.as_deref(),
                self.human,
            );
        }
        if command == "warm" || (command == "index" && self.warm) {
            let base_cwd = match self.cwd.clone() {
                Some(path) => path,
                None => match env::current_dir() {
                    Ok(path) => path,
                    Err(err) => {
                        return Response::failure(
                            "warm",
                            EXIT_ERROR,
                            ErrorBody::new("storage", format!("cwd: {err}"), "pass --project-root"),
                        );
                    }
                },
            };
            return crate::warm::run(crate::warm::WarmOptions {
                cwd: &base_cwd,
                project_root: self.project_root.as_deref(),
                allow_home_root: self.allow_home_root,
                storage_flag: self.storage.as_deref(),
                background: self.background,
                wait_ms: self.wait_ms,
                force: self.force,
                human: self.human,
            });
        }
        if command == "doctor" {
            return doctor::report_with(
                self.storage.as_deref(),
                self.project_root.as_deref(),
                self.allow_home_root,
                self.human,
            );
        }
        if command == "ready" {
            return crate::readiness::cli_with(
                self.storage.as_deref(),
                self.project_root.as_deref(),
                self.allow_home_root,
                self.json,
            );
        }
        if command == "serve-mcp" {
            return crate::mcp::serve_with(self.storage.as_deref());
        }
        if command == "impact-radius" {
            if let Some(dir) = self.direction.as_deref() {
                if !dir.is_empty() && !matches!(dir, "dependents" | "dependencies" | "both") {
                    return Response::failure(
                        "impact-radius",
                        EXIT_USAGE,
                        ErrorBody::new(
                            "usage",
                            format!(
                                "invalid direction '{dir}'; expected 'dependents', 'dependencies', or 'both'"
                            ),
                            "pass --direction dependents, dependencies, or both",
                        ),
                    );
                }
            }
        }
        let base_cwd = match self.cwd.clone() {
            Some(path) => path,
            None => match env::current_dir() {
                Ok(path) => path,
                Err(err) => {
                    return Response::failure(
                        &command,
                        EXIT_ERROR,
                        ErrorBody::new("storage", format!("cwd: {err}"), "pass --storage-dir"),
                    );
                }
            },
        };
        // Field Review P0 Bug 1: validate active target directory (`--project-root`
        // or CWD), hard-refusing `$HOME` / filesystem root unless `--allow-home-root`.
        let cwd = if self.project_root.is_some() {
            match crate::root::resolve_project_root(
                self.project_root.as_deref(),
                &base_cwd,
                self.allow_home_root,
            ) {
                Ok(root) => root,
                Err(message) => {
                    return Response::failure(
                        &command,
                        EXIT_ERROR,
                        ErrorBody::new(
                            "refused_root",
                            message,
                            "pass --project-root <git-repo> or --allow-home-root",
                        ),
                    );
                }
            }
        } else {
            if let Err(message) =
                crate::velum::root::validate_root_path(&base_cwd, self.allow_home_root)
            {
                return Response::failure(
                    &command,
                    EXIT_ERROR,
                    ErrorBody::new(
                        "refused_root",
                        message.to_string(),
                        "pass --project-root <git-repo> or --allow-home-root",
                    ),
                );
            }
            base_cwd
        };
        // 2.7: in a linked git worktree with no index of its own, a read
        // command answers from the main checkout's index plus an overlay of
        // this worktree, as the MCP server does (it used to fail
        // `not_indexed` and leave an empty `.stele-context/` here).
        let auto_tree = if self.worktree.is_none() && WORKTREE_COMMANDS.contains(&command.as_str())
        {
            crate::engine::overlay::auto_worktree(&cwd, self.storage.as_deref())
        } else {
            None
        };
        // 2.8 (#153): avoid creating `.stele-context/store/lock` when a
        // read-only CLI command or lookup runs on a repo with no store yet.
        let lookup = LOOKUP_COMMANDS.contains(&command.as_str());
        if auto_tree.is_none() && self.worktree.is_none() && command == "init" {
            return match init_marker(&cwd) {
                Ok(value) => {
                    if self.human {
                        Response::text(0, &crate::json::to_string(&value))
                    } else {
                        Response::success(&command, value)
                    }
                }
                Err(message) => Response::failure(
                    &command,
                    EXIT_ERROR,
                    ErrorBody::new("command_failed", message, "see the message"),
                ),
            };
        }
        let store_on_disk = Engine::has_store(&cwd, self.storage.as_deref());
        let opted_in = store_on_disk || Engine::is_opted_in(&cwd, self.storage.as_deref());
        if auto_tree.is_none() && !opted_in && lookup {
            let project = crate::root::detect_project_root(&cwd).unwrap_or_else(|| cwd.clone());
            let storage = Engine::storage_path_for(&cwd, self.storage.as_deref())
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| project.join(".stele-context").display().to_string());
            let folders = crate::engine::progress::source_folders(&project);
            return Response::failure(
                &command,
                EXIT_ERROR,
                ErrorBody::new(
                    "not_indexed",
                    format!(
                        "Nothing is indexed yet (store {storage}), so {command} cannot answer."
                    ),
                    format!("stele-context index {}", folders.join(" ")),
                ),
            );
        }
        let readonly_cli = match command.as_str() {
            "stats" | "project-brief" | "enrichment-plan" | "history" | "session-reads"
            | "get-context" | "get-annotations" | "detect" => true,
            "search-history" => self.outcome.is_none(),
            "annotations" => matches!(self.action.as_deref().unwrap_or("get"), "get" | "search"),
            "document-lock" => {
                matches!(
                    self.action.as_deref().unwrap_or("status"),
                    "status" | "conflicts"
                )
            }
            "clear" => !self.confirm,
            _ => false,
        };
        // 2.7: a lookup on the main index checks it against HEAD and the
        // files on disk while the store loads (`Engine::open_lookup`).
        let mut checked = None;
        let opened = if let Some((main, _)) = &auto_tree {
            Engine::open_from(main.clone(), None)
        } else if !store_on_disk && readonly_cli {
            Engine::open_memory(cwd, self.storage.as_deref())
        } else if command == "detect" || command == "index" {
            Engine::open_detect(cwd, self.storage.as_deref())
        } else if lookup && self.worktree.is_none() {
            Engine::open_lookup(cwd, self.storage.as_deref()).map(|(engine, drift)| {
                checked = Some(drift);
                engine
            })
        } else {
            Engine::open_from(cwd, self.storage.as_deref())
        };
        let worktree = self.worktree.clone().or_else(|| {
            auto_tree
                .as_ref()
                .map(|(_, tree)| tree.display().to_string())
        });
        let mut engine = match opened {
            Ok(engine) => engine,
            Err(message) => {
                return Response::failure(
                    &command,
                    EXIT_ERROR,
                    ErrorBody::new("storage", message, "pass --storage-dir or set HOME"),
                );
            }
        };
        // Fail closed on corrupt/truncated snapshot.json for every read/query
        // command unless the caller explicitly forces a rebuild (`index --force`
        // or `clear --confirm`). Never silently return 0 docs or overwrite!
        if let Some(err) = engine.corrupt_error() {
            let allow_repair =
                (command == "index" && self.force) || (command == "clear" && self.confirm);
            if !allow_repair {
                return Response::failure(
                    &command,
                    EXIT_ERROR,
                    ErrorBody::new(
                        "corrupt_store",
                        format!("corrupt store: {err}"),
                        "run `stele-context warm --force` or `stele-context index --force` to rebuild",
                    ),
                );
            }
        }
        if !store_on_disk && !readonly_cli && auto_tree.is_none() {
            crate::root::ensure_git_exclude(&engine.project_dir(), &engine.storage);
        }
        // 2.6/2.9: a lookup on an opted-in empty index builds it automatically
        // instead of failing `not_indexed`; if nothing is found to index, fail
        // loudly instead of answering "nothing found".
        let mut built_note: Option<String> = None;
        if LOOKUP_COMMANDS.contains(&command.as_str()) && engine.document_count() == 0 {
            let folders = crate::engine::progress::source_folders(&engine.project_dir());
            if opted_in {
                match engine.index(&folders, false) {
                    Ok(_) if engine.document_count() > 0 => {
                        built_note = Some(format!(
                            "The index was empty; built it on first use ({} documents under {}).",
                            engine.document_count(),
                            folders.join(", ")
                        ));
                    }
                    Ok(_) => {
                        return Response::failure(
                            &command,
                            EXIT_ERROR,
                            ErrorBody::new(
                                "not_indexed",
                                format!(
                                    "The index is empty and building it found nothing to index under {} (store {}).",
                                    folders.join(", "),
                                    engine.storage.display()
                                ),
                                format!("stele-context index {}", folders.join(" ")),
                            ),
                        );
                    }
                    Err(message) => {
                        return Response::failure(
                            &command,
                            EXIT_ERROR,
                            ErrorBody::new(
                                "command_failed",
                                format!("Auto-building the index failed: {message}"),
                                format!("stele-context index {}", folders.join(" ")),
                            ),
                        );
                    }
                }
            } else {
                return Response::failure(
                    &command,
                    EXIT_ERROR,
                    ErrorBody::new(
                        "not_indexed",
                        format!(
                            "Nothing is indexed yet (store {}), so {command} cannot answer.",
                            engine.storage.display()
                        ),
                        format!("stele-context index {}", folders.join(" ")),
                    ),
                );
            }
        }
        if command == "serve" {
            return match crate::http_serve::listen(engine, &self.host, self.port) {
                Ok(()) => Response::success(
                    "serve",
                    Value::object(vec![("listening", Value::Bool(true))]),
                ),
                Err(message) => Response::failure(
                    "serve",
                    EXIT_ERROR,
                    ErrorBody::new("command_failed", message, "pass --port"),
                ),
            };
        }
        if self.command.as_deref() == Some("search-text") && self.path_prefix.is_some() {
            return Response::failure(
                "search-text",
                EXIT_USAGE,
                ErrorBody::new(
                    "usage",
                    "unrecognized arguments: --path-prefix",
                    "search-text has no --path-prefix; pass --document",
                ),
            );
        }
        if self.command.as_deref() == Some("annotate")
            && (self.ann_type.is_none() || self.note_body.is_none())
        {
            // 1.5.2's argparse requires both flags (exit 2). The content is
            // not taken from a second positional.
            return Response::failure(
                "annotate",
                EXIT_USAGE,
                ErrorBody::new(
                    "usage",
                    "annotate needs --type (document or chunk) and --content",
                    "stele-context annotate TARGET --type document --content \"note\" [--tags a b]",
                ),
            );
        }
        // 2.7: a lookup on the main index first brings it up to date with
        // HEAD and the files on disk (`engine::fresh`); 2.9: so does one in
        // a worktree, before the overlay re-checks the worktree's files.
        let prepared = if lookup {
            let drift = checked.unwrap_or_else(|| engine.drift());
            engine.refresh_for(drift, |paths| {
                format!("stele-context index {}", paths.join(" "))
            })
        } else {
            None
        };
        let result = match worktree.as_deref() {
            Some(tree) if WORKTREE_COMMANDS.contains(&command.as_str()) => {
                let mut overlays = crate::engine::overlay::Overlays::new();
                overlays
                    .run(&mut engine, tree, |tree_engine| self.execute(tree_engine))
                    .and_then(|(value, ran)| {
                        value.map(|value| crate::engine::overlay::annotate(value, &ran))
                    })
            }
            Some(_) => Err(format!(
                "--worktree works with the read commands ({}), not {command}",
                WORKTREE_COMMANDS.join(", ")
            )),
            None => self.execute(&mut engine),
        };
        let result = result.map(|mut value| {
            if let Some(before) = prepared {
                before.apply(&mut value);
            }
            if let Some(note) = built_note {
                if let Value::Object(pairs) = &mut value {
                    pairs.push(("index_built".to_string(), Value::string(note)));
                }
            }
            value
        });
        let response = match result {
            Ok(value) => {
                if self.human {
                    Response::text(0, &crate::json::to_string(&value))
                } else {
                    Response::success(&command, value)
                }
            }
            Err(message) => Response::failure(
                &command,
                EXIT_ERROR,
                ErrorBody::new("command_failed", message, "see the message"),
            ),
        };
        if self.exiting {
            std::mem::forget(engine);
        }
        response
    }

    fn execute(&self, engine: &mut Engine) -> Result<Value, String> {
        let positional = self.positionals.first().map(String::as_str).unwrap_or("");
        match self.command.as_deref().unwrap_or("") {
            "index" => engine.index(&self.positionals, self.force),
            "remove" => engine.remove(positional),
            "detect" => engine.detect_with(
                self.scan_new,
                None,
                self.limit.unwrap_or(200),
                self.session.as_deref().unwrap_or(""),
            ),
            "stats" => {
                let value = engine.stats();
                if self.compact == Some(true) {
                    let storage = object_field(&value, "storage");
                    let index = object_field(&value, "index");
                    let config = object_field(&value, "config");
                    return Ok(crate::json::Value::object(vec![
                        (
                            "version",
                            field_clone(&value, "version").unwrap_or(crate::json::Value::Null),
                        ),
                        (
                            "project_root",
                            field_clone(&value, "project_root").unwrap_or(crate::json::Value::Null),
                        ),
                        ("compact", crate::json::Value::Bool(true)),
                        (
                            "storage",
                            crate::json::Value::object(vec![
                                (
                                    "storage_dir",
                                    field_clone(&storage, "storage_dir")
                                        .unwrap_or(crate::json::Value::Null),
                                ),
                                (
                                    "document_count",
                                    field_clone(&storage, "document_count")
                                        .unwrap_or(crate::json::Value::Int(0)),
                                ),
                                (
                                    "chunk_count",
                                    field_clone(&storage, "chunk_count")
                                        .unwrap_or(crate::json::Value::Int(0)),
                                ),
                                (
                                    "total_tokens",
                                    field_clone(&storage, "total_tokens")
                                        .unwrap_or(crate::json::Value::Int(0)),
                                ),
                            ]),
                        ),
                        (
                            "index",
                            crate::json::Value::object(vec![
                                (
                                    "chunk_count",
                                    field_clone(&index, "chunk_count")
                                        .unwrap_or(crate::json::Value::Int(0)),
                                ),
                                (
                                    "node_count",
                                    field_clone(&index, "node_count")
                                        .unwrap_or(crate::json::Value::Int(0)),
                                ),
                            ]),
                        ),
                        (
                            "config",
                            crate::json::Value::object(vec![
                                (
                                    "chunk_size",
                                    field_clone(&config, "chunk_size")
                                        .unwrap_or(crate::json::Value::Null),
                                ),
                                (
                                    "search_alpha",
                                    field_clone(&config, "search_alpha")
                                        .unwrap_or(crate::json::Value::Null),
                                ),
                            ]),
                        ),
                        (
                            "index_health",
                            field_clone(&value, "index_health").unwrap_or(crate::json::Value::Null),
                        ),
                    ]));
                }
                Ok(value)
            }
            "map" => Ok(engine.map_with(self.path_prefix.as_deref(), None, None)),
            "project-brief" => Ok(engine.project_brief()),
            "enrichment-plan" => Ok(engine.enrichment_plan_with(
                self.top_n.unwrap_or(15),
                self.min_tokens.unwrap_or(20) as i64,
            )),
            "history" => engine.history(),
            "clear" => {
                if !self.confirm {
                    return Ok(Value::object(vec![
                        ("cancelled", Value::Bool(true)),
                        ("reason", Value::string("pass --confirm to clear the store")),
                    ]));
                }
                engine.clear()
            }
            "search" => {
                // 1.5.2 `cmd_search`: --compact, --max-result-tokens or
                // --meta return {results, meta}.
                if self.working_tree {
                    engine.index_working_tree();
                }
                let compact = self.compact == Some(true);
                let want_meta = self.meta || compact || self.max_result_tokens.is_some();
                Ok(engine.search_full(
                    positional,
                    &self.search_mode,
                    self.top_k,
                    self.path_prefix.as_deref(),
                    compact,
                    self.max_result_tokens,
                    want_meta,
                ))
            }
            "search-text" => engine.text_search(
                positional,
                self.regex,
                self.document.as_deref(),
                self.limit.unwrap_or(50),
                self.session.as_deref(),
                self.working_tree,
            ),
            "agent-grep" => engine.grep_full(
                positional,
                self.regex,
                self.document.as_deref(),
                true,
                true,
                self.group_by.as_deref().unwrap_or("file"),
                self.max_tokens.unwrap_or(4000),
                true,
                self.context_lines.unwrap_or(0),
                self.session.as_deref(),
                self.working_tree,
            ),
            "query" => engine.query_full(
                positional,
                self.top_k,
                self.path_prefix.as_deref(),
                self.working_tree,
                self.session.as_deref(),
                &self.search_mode,
                self.compact.unwrap_or(true),
                self.max_result_tokens,
            ),
            "find-definition" => Ok(engine.find_definition_with(
                positional,
                &crate::engine::DefOptions {
                    include_tests: self.include_tests,
                    cfg_gate: self.cfg_gate.clone(),
                    kind_filter: self.kind_filter.clone(),
                },
            )),
            "find-references" => Ok(engine.find_references_with(
                positional,
                &crate::engine::RefOptions {
                    all_languages: self.all_languages,
                    owner: self.owner.clone(),
                    field_limit: self.limit,
                    named_in: self.named_in,
                    include_tests: self.include_tests,
                    cfg_gate: self.cfg_gate.clone(),
                    kind_filter: self.kind_filter.clone(),
                },
            )),
            "impact-radius" => {
                let value = engine.impact_radius_filtered(
                    self.symbol.as_deref().unwrap_or(positional),
                    self.document.as_deref(),
                    self.chunk_id.as_deref(),
                    self.depth.unwrap_or(2),
                    self.summary_mode,
                    self.named_in,
                    self.direction.as_deref().unwrap_or("dependents"),
                    self.include_tests,
                    self.cfg_gate.as_deref(),
                );
                if let Some(message) = error_only_message(&value) {
                    Err(message)
                } else {
                    Ok(value)
                }
            }
            "coupling" => {
                let value = engine.coupling_mode(
                    positional,
                    self.mode.as_deref().unwrap_or("edges"),
                    self.significance.unwrap_or(0.0),
                );
                if let Some(message) = error_only_message(&value) {
                    Err(message)
                } else {
                    Ok(value)
                }
            }
            "search-history" => {
                let sid = self.session.as_deref().unwrap_or("default");
                if let Some(outcome) = self.outcome.as_deref() {
                    engine.tag_search_outcome(
                        sid,
                        self.pattern
                            .as_deref()
                            .or((!positional.is_empty()).then_some(positional)),
                        outcome,
                        self.note_body.as_deref(),
                    )
                } else {
                    Ok(engine.search_history(sid))
                }
            }
            "session-reads" => Ok(engine.read_files(self.session.as_deref().unwrap_or("default"))),
            "get-context" => engine.get_context(positional, self.session.as_deref()),
            "init" => init_marker(&engine.cwd),
            "annotate" => {
                let target_type = self.ann_type.as_deref().unwrap_or("document");
                let body = self.note_body.clone().unwrap_or_default();
                engine.annotations_tagged("create", positional, &body, &self.tags, target_type)
            }
            "delete-annotation" => engine.annotations("delete", positional, ""),
            "update-annotation" => engine.annotations_tagged(
                "update",
                positional,
                self.note_body.as_deref().unwrap_or(""),
                &self.tags,
                "",
            ),
            "annotations" | "get-annotations" => {
                let target = if self.command.as_deref() == Some("get-annotations") {
                    self.document
                        .clone()
                        .unwrap_or_else(|| positional.to_string())
                } else {
                    positional.to_string()
                };
                engine.annotations_tagged(
                    if self.command.as_deref() == Some("get-annotations") {
                        "get"
                    } else {
                        self.action.as_deref().unwrap_or("get")
                    },
                    &target,
                    self.positionals.get(1).map(String::as_str).unwrap_or(""),
                    &self.tags,
                    self.ann_type.as_deref().unwrap_or(""),
                )
            }
            "document-lock" => engine.document_lock(
                self.action.as_deref().unwrap_or("status"),
                positional,
                self.session.as_deref().unwrap_or("default"),
                self.force,
            ),
            other => Err(format!("unknown command '{other}'")),
        }
    }
}

/// Commands that read the index and mean nothing on an empty one; they
/// refresh an index that is behind before they answer (2.7).
const LOOKUP_COMMANDS: &[&str] = &[
    "search",
    "search-text",
    "agent-grep",
    "query",
    "find-definition",
    "find-references",
    "impact-radius",
    "coupling",
    "map",
];

/// The commands `--worktree` applies to (the MCP read tools).
const WORKTREE_COMMANDS: &[&str] = &[
    "search",
    "search-text",
    "agent-grep",
    "query",
    "find-definition",
    "find-references",
    "impact-radius",
    "coupling",
    "get-context",
    "map",
];

fn init_marker(cwd: &std::path::Path) -> Result<Value, String> {
    let path = cwd.join(".stele-context.toml");
    if !path.exists() {
        std::fs::write(&path, "# stele-context 2.0\n").map_err(|err| err.to_string())?;
    }
    Ok(Value::object(vec![(
        "path",
        Value::string(path.display().to_string()),
    )]))
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut parsed = Parsed {
        help: false,
        version: false,
        human: false,
        json: false,
        storage: None,
        command: None,
        positionals: Vec::new(),
        search_mode: "keyword".to_string(),
        symbol: None,
        session: None,
        action: None,
        top_k: 10,
        force: false,
        scan_new: true,
        port: 9876,
        host: "127.0.0.1".to_string(),
        regex: false,
        working_tree: false,
        confirm: false,
        compact: None,
        path_prefix: None,
        document: None,
        limit: None,
        depth: None,
        significance: None,
        mode: None,
        direction: None,
        outcome: None,
        pattern: None,
        summary_mode: false,
        all_languages: false,
        owner: None,
        named_in: None,
        chunk_id: None,
        top_n: None,
        min_tokens: None,
        max_tokens: None,
        max_result_tokens: None,
        context_lines: None,
        meta: false,
        group_by: None,
        no_index: false,
        tags: Vec::new(),
        ann_type: None,
        note_body: None,
        worktree: None,
        project_root: None,
        allow_home_root: false,
        warm: false,
        background: false,
        wait_ms: None,
        verbose: false,
        ref_path: None,
        target_path: None,
        include_tests: None,
        cfg_gate: None,
        kind_filter: None,
        cwd: None,
        exiting: false,
    };
    let mut index = 0usize;
    let mut command_seen = false;
    while index < args.len() {
        let arg = &args[index];
        if let Some(value) = arg.strip_prefix("--storage-dir=") {
            parsed.storage = Some(PathBuf::from(value));
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--project-root=") {
            parsed.project_root = Some(PathBuf::from(value));
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--ref=") {
            parsed.ref_path = Some(PathBuf::from(value));
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--target=") {
            parsed.target_path = Some(PathBuf::from(value));
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--wait-ms=") {
            parsed.wait_ms = Some(
                value
                    .parse()
                    .map_err(|_| "--wait-ms needs an integer".to_string())?,
            );
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--cfg-gate=") {
            parsed.cfg_gate = Some(value.to_string());
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--kind=") {
            parsed.kind_filter = Some(value.to_string());
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--search-mode=") {
            parsed.search_mode = value.to_string();
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--direction=") {
            parsed.direction = Some(value.to_string());
            index += 1;
            continue;
        }
        if arg == "--" {
            parsed.positionals.extend(args[index + 1..].iter().cloned());
            break;
        }
        if arg.starts_with('-') && parsed.command.is_none() && !command_seen {
            match arg.as_str() {
                "--version" => parsed.version = true,
                "--help" | "-h" => parsed.help = true,
                "--human" => parsed.human = true,
                "--json" => parsed.json = true,
                "--warm" => parsed.warm = true,
                "--force" | "--force-reindex" => parsed.force = true,
                "--background" | "--detach" => parsed.background = true,
                "--allow-home-root" => parsed.allow_home_root = true,
                "--verbose" => {
                    parsed.verbose = true;
                    parsed.compact = Some(false);
                }
                "--project-root" => {
                    parsed.project_root = Some(PathBuf::from(take_value(args, &mut index)?))
                }
                "--wait-ms" => {
                    parsed.wait_ms = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--wait-ms needs an integer".to_string())?,
                    );
                }
                "--storage-dir" => {
                    parsed.storage = Some(PathBuf::from(take_value(args, &mut index)?))
                }
                other => return Err(format!("unknown flag '{other}'")),
            }
            index += 1;
            continue;
        }
        if !command_seen && !arg.starts_with('-') {
            parsed.command = Some(arg.clone());
            command_seen = true;
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            match arg.as_str() {
                "--help" | "-h" => parsed.help = true,
                "--human" => parsed.human = true,
                "--json" => parsed.json = true,
                "--warm" => parsed.warm = true,
                "--force" | "--force-reindex" => parsed.force = true,
                "--background" | "--detach" => parsed.background = true,
                "--allow-home-root" => parsed.allow_home_root = true,
                "--verbose" => {
                    parsed.verbose = true;
                    parsed.compact = Some(false);
                }
                "--no-tests" | "--exclude-tests" => parsed.include_tests = Some(false),
                "--include-tests" => parsed.include_tests = Some(true),
                "--cfg-gate" => parsed.cfg_gate = Some(take_value(args, &mut index)?),
                "--kind" | "--kind-filter" => {
                    parsed.kind_filter = Some(take_value(args, &mut index)?)
                }
                "--project-root" => {
                    parsed.project_root = Some(PathBuf::from(take_value(args, &mut index)?))
                }
                "--wait-ms" => {
                    parsed.wait_ms = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--wait-ms needs an integer".to_string())?,
                    );
                }
                "--ref" => parsed.ref_path = Some(PathBuf::from(take_value(args, &mut index)?)),
                "--target" if parsed.command.as_deref() == Some("diff-constants") => {
                    parsed.target_path = Some(PathBuf::from(take_value(args, &mut index)?))
                }
                "--summary-mode" => parsed.summary_mode = true,
                "--all-languages" => parsed.all_languages = true,
                "--named-in" => parsed.named_in = Some(true),
                "--no-named-in" => parsed.named_in = Some(false),
                "--owner" => parsed.owner = Some(take_value(args, &mut index)?),
                "--no-summary-mode" => parsed.summary_mode = false,
                "--regex" => parsed.regex = true,
                "--working-tree" => parsed.working_tree = true,
                "--confirm" => parsed.confirm = true,
                "--compact" => parsed.compact = Some(true),
                "--no-compact" => parsed.compact = Some(false),
                "--meta" => parsed.meta = true,
                "--no-classify" => {}
                "--no-scope" => {}
                "--no-dedup" => {}
                "--no-index" => parsed.no_index = true,
                "--blocking" => {}
                "--no-scan-new" => parsed.scan_new = false,
                "--scan-new" => parsed.scan_new = true,
                "--storage-dir" => {
                    parsed.storage = Some(PathBuf::from(take_value(args, &mut index)?))
                }
                "--search-mode" => parsed.search_mode = take_value(args, &mut index)?,
                "--symbol" => parsed.symbol = Some(take_value(args, &mut index)?),
                "--session-id" => parsed.session = Some(take_value(args, &mut index)?),
                "--action" => parsed.action = Some(take_value(args, &mut index)?),
                "--top-k" => {
                    parsed.top_k = take_value(args, &mut index)?
                        .parse()
                        .map_err(|_| "--top-k needs an integer".to_string())?;
                }
                "--port" => {
                    parsed.port = take_value(args, &mut index)?
                        .parse()
                        .map_err(|_| "--port needs an integer".to_string())?;
                }
                "--host" => parsed.host = take_value(args, &mut index)?,
                "--worktree" => parsed.worktree = Some(take_value(args, &mut index)?),
                "--path-prefix" => parsed.path_prefix = Some(take_value(args, &mut index)?),
                "--document" | "--document-path" | "--target" => {
                    parsed.document = Some(take_value(args, &mut index)?)
                }
                "--limit" => {
                    parsed.limit = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--limit needs an integer".to_string())?,
                    );
                }
                "--depth" => {
                    parsed.depth = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--depth needs an integer".to_string())?,
                    );
                }
                "--significance-threshold" => {
                    parsed.significance = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--significance-threshold needs a number".to_string())?,
                    );
                }
                "--mode" | "--group-by" | "--type" => {
                    let value = take_value(args, &mut index)?;
                    if arg == "--group-by" {
                        parsed.group_by = Some(value);
                    } else if arg == "--mode" {
                        parsed.mode = Some(value);
                    } else {
                        parsed.ann_type = Some(value);
                    }
                }
                "--direction" => parsed.direction = Some(take_value(args, &mut index)?),
                "--outcome" => parsed.outcome = Some(take_value(args, &mut index)?),
                "--pattern" => parsed.pattern = Some(take_value(args, &mut index)?),
                "--note" => parsed.note_body = Some(take_value(args, &mut index)?),
                "--chunk-id" => parsed.chunk_id = Some(take_value(args, &mut index)?),
                "--top-n" => {
                    parsed.top_n = Some(
                        take_value(args, &mut index)?
                            .parse()
                            .map_err(|_| "--top-n needs an integer".to_string())?,
                    );
                }
                "--min-tokens"
                | "--max-tokens"
                | "--max-result-tokens"
                | "--context-lines"
                | "--max-documents" => {
                    let value: i64 = take_value(args, &mut index)?
                        .parse()
                        .map_err(|_| format!("{arg} needs an integer"))?;
                    if arg == "--max-tokens" {
                        parsed.max_tokens = Some(value);
                    }
                    if arg == "--max-result-tokens" {
                        parsed.max_result_tokens = Some(value);
                    }
                    if arg == "--context-lines" {
                        parsed.context_lines = Some(value);
                    }
                    if arg == "--min-tokens" {
                        parsed.min_tokens = Some(value as usize);
                    }
                }
                "--content" | "--tags" | "--session" => {
                    let value = take_value(args, &mut index)?;
                    if arg == "--session" {
                        parsed.session = Some(value);
                    } else if arg == "--tags" {
                        parsed.tags.push(value);
                        while args
                            .get(index + 1)
                            .is_some_and(|next| !next.starts_with('-'))
                        {
                            index += 1;
                            parsed.tags.push(args[index].clone());
                        }
                    } else {
                        parsed.note_body = Some(value);
                    }
                }
                other => return Err(format!("unknown flag '{other}'")),
            }
            index += 1;
            continue;
        }
        parsed.positionals.push(arg.clone());
        index += 1;
    }
    if parsed.command.as_deref() == Some("index") && parsed.positionals.is_empty() {
        parsed.positionals.push(".".to_string());
    }
    Ok(parsed)
}

fn field_clone(value: &crate::json::Value, key: &str) -> Option<crate::json::Value> {
    let crate::json::Value::Object(pairs) = value else {
        return None;
    };
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, item)| item.clone())
}

fn object_field(value: &crate::json::Value, key: &str) -> crate::json::Value {
    field_clone(value, key).unwrap_or(crate::json::Value::object(vec![]))
}

/// Match MCP's `only_error`: an object carrying only `error` (and optional
/// `hint`) represents a command failure and must return non-zero + `"ok":false`.
fn error_only_message(value: &Value) -> Option<String> {
    let Value::Object(pairs) = value else {
        return None;
    };
    if !pairs.iter().all(|(key, _)| key == "error" || key == "hint") {
        return None;
    }
    pairs.iter().find_map(|(key, item)| {
        if key == "error" {
            Some(match item {
                Value::String(text) => text.clone(),
                other => crate::json::to_string(other),
            })
        } else {
            None
        }
    })
}

fn take_value(args: &[String], index: &mut usize) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{} needs a value", args[*index - 1]))
}

fn help_text() -> String {
    format!(
        "\
stele-context {VERSION}

Local context cache for AI coding agents.

Usage:
  stele-context [--storage-dir DIR] [--human] <command>

Commands:
  doctor              Health, storage, and index status
  ready [--json]      Is the index ready: one line (state, health, summary, fix)
  warm [--background] Fast incremental index warm (also `stele-context --warm`)
  diff-constants      Compare Rust/C/C++ constants/enums (--ref PATH --target PATH)
  index [PATH...]     Chunk and store files. Unchanged files are skipped
  remove PATH         Drop one document from the store
  detect              Compare mtime and size. New files are listed
  stats               Document, chunk, and symbol counts
  map                 One row per indexed file
  project-brief       Document, chunk, and symbol counts (alias of stats)
  search QUERY        Keyword search. --search-mode hybrid blends cosine
  search-text PATTERN Linear-time search. Lookaround is rejected
  agent-grep PATTERN  The same search, recorded when --session-id is set
  query TEXT          Search, definitions, and text search
  find-definition NAME
  find-references NAME
  annotations         create, get, delete, update, search, bulk_create
  annotate TARGET     --type document|chunk --content TEXT [--tags TAG]
  delete-annotation ID
  update-annotation ID [--content TEXT] [--tags TAG]
  get-annotations     --target PATH [--type document|chunk] [--tags TAG]
  impact-radius       --symbol NAME
  coupling PATH
  enrichment-plan     Chunks that still need a summary
  history             Journal of store mutations
  init                Write .stele-context.toml
  serve               GET /tools, GET /health, POST /call on --port (9876)
  serve-mcp           Speak MCP on stdin

JSON is the default on commands. --human prints text.
--version prints the version line and exits. --help prints this text.
Flags: --storage-dir --json --regex --working-tree --confirm --path-prefix
--limit --document --document-path --session --session-id --depth
--significance-threshold --mode --group-by --summary-mode --all-languages --top-n --top-k
--min-tokens --max-tokens --max-result-tokens --context-lines --compact
--no-compact --no-classify --no-scope --no-dedup --no-index --scan-new
--no-scan-new --force --search-mode --symbol --port --host --blocking
--chunk-id --max-documents --tags --content --type --meta
--worktree PATH (read commands: answer for that git worktree of the project)
--owner TYPE (find-references: one type's field rows; --limit caps field rows, 0 = all)
--named-in / --no-named-in (find-references, impact-radius: force or skip named_in)
"
    )
}

fn invoked_as_mcp() -> bool {
    env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .is_some_and(|name| name == "stele-context-mcp")
}

fn lossy(arg: OsString) -> String {
    arg.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn version_line_is_twenty_bytes() {
        let response = dispatch(&["--version".to_string()]);
        assert_eq!(response.code, 0);
        assert_eq!(response.stdout, b"stele-context 2.9.0\n");
        assert_eq!(response.stdout.len(), 20);
    }

    #[test]
    fn doctor_json_is_honest() {
        let response = dispatch(&["doctor".to_string()]);
        assert_eq!(response.code, 0);
        let text = std::str::from_utf8(&response.stdout).unwrap();
        let value = json::parse(text.trim_end()).unwrap();
        let rendered = json::to_string(&value);
        assert!(rendered.contains("\"ok\":true"));
        assert!(rendered.contains("\"version\":\"2.9.0\""));
        assert!(rendered.contains("\"implementation\":\"rust\""));
        assert!(rendered.contains("No 2.0 store yet") || rendered.contains("native store"));
    }

    #[test]
    fn unknown_command_is_not_ok() {
        let response = dispatch(&["nope".to_string()]);
        assert_eq!(response.code, 1);
        let text = std::str::from_utf8(&response.stdout).unwrap();
        assert!(text.contains("\"ok\":false"));
        assert!(text.contains("unknown command"));
    }

    fn write(path: &std::path::Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn run_in(cwd: &std::path::Path, args: &[&str]) -> crate::json::Value {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let response = dispatch_in(cwd.to_path_buf(), &args);
        let text = std::str::from_utf8(&response.stdout).unwrap();
        json::parse(text.trim_end()).unwrap()
    }

    /// S1 (2.7): a CLI lookup after a commit answers from HEAD's files and
    /// says it refreshed the index; 2.6 answered "not defined" in silence.
    #[test]
    fn a_lookup_after_a_commit_refreshes_the_index() {
        let root = crate::test_dir("cli-refresh");
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(
            &root.join(".git/refs/heads/main"),
            &format!("{}\n", "1".repeat(40)),
        );
        write(&root.join("src/a.rs"), "pub fn alpha() {}\n");
        let indexed = run_in(&root, &["index", "src"]);
        assert!(json::to_string(&indexed).contains("\"ok\":true"));
        write(&root.join("src/b.rs"), "pub fn gamma() {}\n");
        write(
            &root.join(".git/refs/heads/main"),
            &format!("{}\n", "2".repeat(40)),
        );
        let found = run_in(&root, &["find-definition", "gamma"]);
        let result = crate::store::field_of(&found, "result").cloned().unwrap();
        assert_eq!(
            crate::store::int_field(&result, "count"),
            1,
            "{}",
            json::to_string(&found)
        );
        assert!(crate::store::string_field(&result, "index_refreshed")
            .starts_with("The index was behind HEAD (built at 11111111, HEAD is 22222222)"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// S1 (2.7): uncommitted edits, deletions and new files made between
    /// two CLI lookups are seen by the second (the check runs beside the
    /// store load, `Engine::open_lookup`), and a current index adds nothing.
    #[test]
    fn edits_between_two_lookups_are_seen_by_the_second() {
        let root = crate::test_dir("cli-edits");
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(
            &root.join(".git/refs/heads/main"),
            &format!("{}\n", "1".repeat(40)),
        );
        write(&root.join("src/a.rs"), "pub fn alpha() {}\n");
        write(&root.join("src/b.rs"), "pub fn beta() {}\n");
        run_in(&root, &["index", "src"]);
        let result =
            |found: &crate::json::Value| crate::store::field_of(found, "result").cloned().unwrap();
        let first = result(&run_in(&root, &["find-definition", "alpha"]));
        assert_eq!(crate::store::int_field(&first, "count"), 1);
        assert!(crate::store::field_of(&first, "index_refreshed").is_none());
        write(
            &root.join("src/a.rs"),
            "pub fn alpha() {}\npub fn new_helper() {}\n",
        );
        std::fs::remove_file(root.join("src/b.rs")).unwrap();
        write(&root.join("src/c.rs"), "pub fn gamma() {}\n");
        let second = result(&run_in(&root, &["find-definition", "new_helper"]));
        assert_eq!(crate::store::int_field(&second, "count"), 1);
        assert!(
            crate::store::string_field(&second, "index_refreshed").starts_with(
                "3 files changed, deleted or added on disk since the index; refreshed it in "
            )
        );
        let third = result(&run_in(&root, &["find-definition", "gamma"]));
        assert_eq!(crate::store::int_field(&third, "count"), 1);
        assert!(crate::store::field_of(&third, "index_refreshed").is_none());
        let gone = result(&run_in(&root, &["find-definition", "beta"]));
        assert_eq!(crate::store::int_field(&gone, "count"), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// S3 (2.7): in a linked worktree with no index of its own, a CLI read
    /// command answers from the main index plus the worktree's files (2.6
    /// failed `not_indexed` and left an empty `.stele-context/` there).
    #[test]
    fn a_read_command_in_a_worktree_uses_the_main_index() {
        let root = crate::test_dir("cli-worktree");
        let main = root.join("main");
        let tree = root.join("wt");
        let gitdir = main.join(".git").join("worktrees").join("wt");
        write(&main.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(&gitdir.join("commondir"), "../..\n");
        write(&main.join("src/a.rs"), "pub fn alpha() {}\n");
        write(&tree.join("src/a.rs"), "pub fn alpha() {}\n");
        write(&tree.join("src/b.rs"), "pub fn only_in_tree() {}\n");
        write(
            &tree.join(".git"),
            &format!("gitdir: {}\n", gitdir.display()),
        );
        run_in(&main, &["index", "src"]);
        let found = run_in(&tree, &["find-definition", "only_in_tree"]);
        let rendered = json::to_string(&found);
        assert!(rendered.contains("\"ok\":true"), "{rendered}");
        let result = crate::store::field_of(&found, "result").cloned().unwrap();
        assert_eq!(crate::store::int_field(&result, "count"), 1, "{rendered}");
        assert_eq!(
            crate::store::int_field(&result, "overlay_files"),
            1,
            "{rendered}"
        );
        assert!(!tree.join(".stele-context").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn help_mentions_doctor() {
        let response = dispatch(&["--help".to_string()]);
        assert_eq!(response.code, 0);
        let text = std::str::from_utf8(&response.stdout).unwrap();
        assert!(text.contains("doctor"));
        assert!(text.contains("index"));
    }
}
