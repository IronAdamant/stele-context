//! End-to-end verification tests for Stele Context v2.8.0 deliverables:
//! - 2.4.1 (#161/#162): vocabulary-grounded query expansion & persisted search outcomes
//! - Bonus #6: bidirectional `impact_radius` (`dependents` | `dependencies` | `both`)
//! - Bonus #7: real `coupling(mode="co_consumers")` projection over symbol edges
//! - Bonus #8: strict 128-dim finite vector validation on embeddings
//! - Bonus #9 (#153): zero-pollution `serve-mcp` on untouched git repos, `.git/info/exclude`
//!   registration on opt-in `index`, and persisted `Session.reads` across restarts

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use stele_context::engine::Engine;
use stele_context::json::{self, Value};

const BINARY: &str = env!("CARGO_BIN_EXE_stele-context");

struct TempRepo {
    dir: PathBuf,
}

impl TempRepo {
    fn new(tag: &str, init_git: bool) -> TempRepo {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "stele-v28-{tag}-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp repo");
        if init_git {
            let status = Command::new("git")
                .args(["init", "-q"])
                .current_dir(&dir)
                .status()
                .expect("git init");
            assert!(status.success(), "git init failed");
        }
        TempRepo { dir }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct McpServer {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl McpServer {
    fn start(cwd: &Path, mode: &str) -> McpServer {
        let mut child = Command::new(BINARY)
            .current_dir(cwd)
            .arg("serve-mcp")
            .env("STELE_MCP_MODE", mode)
            .env_remove("STELE_TOOLS")
            .env_remove("STELE_DISABLE")
            .env_remove("STELE_CONTEXT_STORAGE_DIR")
            .env_remove("STELE_WORKTREE_ROOT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn serve-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut srv = McpServer {
            child,
            stdin,
            lines,
            next: 0,
        };
        srv.request(
            "initialize",
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}"#,
        );
        srv
    }

    fn request(&mut self, method: &str, params: &str) -> Value {
        self.next += 1;
        let id = self.next;
        writeln!(
            self.stdin,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        )
        .unwrap();
        self.stdin.flush().unwrap();
        loop {
            let line = self
                .lines
                .recv_timeout(Duration::from_secs(60))
                .expect("json-rpc reply");
            if line.contains(&format!("\"id\":{id},")) {
                return json::parse(&line).expect("valid json-rpc response");
            }
        }
    }

    fn call(&mut self, tool: &str, arguments: &str) -> (Value, bool) {
        let resp = self.request(
            "tools/call",
            &format!(r#"{{"name":"{tool}","arguments":{arguments}}}"#),
        );
        let result = get(&resp, "result").expect("result field");
        let is_error = matches!(get(result, "isError"), Some(Value::Bool(true)));
        let text = get(result, "content")
            .map(as_array)
            .and_then(|items| items.first())
            .and_then(|item| get(item, "text"))
            .and_then(as_str)
            .unwrap_or("");
        let body = text
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or(text);
        (json::parse(body).unwrap_or(Value::Null), is_error)
    }

    fn ok_call(&mut self, tool: &str, arguments: &str) -> Value {
        let (val, err) = self.call(tool, arguments);
        assert!(!err, "{tool}({arguments}) failed: {val:?}");
        val
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn as_str(value: &Value) -> Option<&str> {
    match value {
        Value::String(s) => Some(s.as_str()),
        _ => None,
    }
}

fn as_array(value: &Value) -> &[Value] {
    match value {
        Value::Array(rows) => rows.as_slice(),
        _ => &[],
    }
}

fn field_str<'a>(value: &'a Value, key: &str) -> &'a str {
    get(value, key).and_then(as_str).unwrap_or("")
}

fn field_arr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    get(value, key).map(as_array).unwrap_or(&[])
}

/// #161 + #162: vocabulary-grounded query expansion against verified snapshot
/// symbols only, and persisted search outcomes (`useful_hub` / `dead_end`)
/// surfaced across server restarts so subsequent scouts skip exhausted trails.
#[test]
fn grounded_query_expansion_and_persisted_search_outcomes() {
    let repo = TempRepo::new("vocab-outcomes", true);
    repo.write(
        "src/retry.rs",
        "pub struct RetryBudget {\n    pub tokens: u32,\n}\n\npub fn token_bucket_refill(budget: &mut RetryBudget) {\n    budget.tokens += 1;\n}\n",
    );
    repo.write(
        "src/legacy.rs",
        "pub fn old_webhook_stub() -> bool {\n    false\n}\n",
    );

    {
        let mut srv = McpServer::start(&repo.dir, "lite");
        srv.ok_call("index", r#"{"paths":["src"]}"#);

        // #161: natural-language phrase expands strictly to verified symbols in snapshot.json.
        let q = srv.ok_call(
            "query",
            r#"{"query":"retry budget refill","session_id":"scout-1"}"#,
        );
        let expanded: Vec<&str> = field_arr(&q, "expanded_terms")
            .iter()
            .filter_map(as_str)
            .collect();
        assert!(
            expanded.contains(&"RetryBudget") || expanded.contains(&"token_bucket_refill"),
            "expected verified snapshot symbol expansion, got: {expanded:?}"
        );
        for term in &expanded {
            assert!(
                matches!(
                    *term,
                    "RetryBudget" | "token_bucket_refill" | "old_webhook_stub" | "tokens"
                ),
                "expanded term `{term}` must come strictly from snapshot.json symbols"
            );
        }

        // #161: ungrounded term produces zero hallucinated expansions and zero matches.
        let miss = srv.ok_call(
            "query",
            r#"{"query":"quantum_tachyon_flux","session_id":"scout-1"}"#,
        );
        assert!(field_arr(&miss, "expanded_terms").is_empty(), "{miss:?}");
        assert!(field_arr(&miss, "results").is_empty(), "{miss:?}");

        // #162: scout-1 investigates legacy stub, tags dead_end & useful_hub.
        srv.ok_call(
            "query",
            r#"{"query":"old_webhook_stub","session_id":"scout-1"}"#,
        );
        let dead = srv.ok_call(
            "get_search_history",
            r#"{"session_id":"scout-1","pattern":"old_webhook_stub","outcome":"dead_end","note":"returns false; real dispatch is in retry.rs"}"#,
        );
        assert_eq!(get(&dead, "updated"), Some(&Value::Bool(true)));

        let hub = srv.ok_call(
            "get_search_history",
            r#"{"session_id":"scout-1","pattern":"retry budget refill","outcome":"useful_hub","note":"core retry token bucket"}"#,
        );
        assert_eq!(get(&hub, "updated"), Some(&Value::Bool(true)));

        let (_, bad_err) = srv.call(
            "get_search_history",
            r#"{"session_id":"scout-1","pattern":"old_webhook_stub","outcome":"maybe"}"#,
        );
        assert!(bad_err, "invalid outcome should return error");
    }

    // Restart a fresh MCP server: tagged outcomes persist in snapshot.json and warn scout-2.
    let mut srv2 = McpServer::start(&repo.dir, "lite");
    let hist_json =
        json::to_string(&srv2.ok_call("get_search_history", r#"{"session_id":"scout-1"}"#));
    assert!(
        hist_json.contains("\"outcome\":\"dead_end\""),
        "{hist_json}"
    );
    assert!(
        hist_json.contains("\"outcome\":\"useful_hub\""),
        "{hist_json}"
    );
    assert!(
        hist_json.contains("returns false; real dispatch is in retry.rs"),
        "{hist_json}"
    );

    let q2 = srv2.ok_call(
        "query",
        r#"{"query":"old_webhook_stub","session_id":"scout-2"}"#,
    );
    assert!(!field_arr(&q2, "prior_outcomes").is_empty(), "{q2:?}");
    assert!(
        field_str(&q2, "trail_warning").contains("dead_end"),
        "expected trail_warning for dead_end trail, got: {q2:?}"
    );
}

/// Bonus #6: `impact_radius` honors `direction` (`dependents` | `dependencies` | `both`)
/// and rejects invalid direction values cleanly.
#[test]
fn impact_radius_honors_all_three_directions() {
    let repo = TempRepo::new("impact-dir", true);
    repo.write("src/leaf.rs", "pub fn core_leaf() -> u32 {\n    42\n}\n");
    repo.write(
        "src/mid.rs",
        "pub fn middle_step() -> u32 {\n    core_leaf()\n}\n",
    );
    repo.write(
        "src/top.rs",
        "pub fn top_caller() -> u32 {\n    middle_step()\n}\n",
    );
    repo.write(
        "src/sibling.rs",
        "pub fn sibling_user() -> u32 {\n    core_leaf()\n}\n",
    );

    let mut srv = McpServer::start(&repo.dir, "lite");
    srv.ok_call("index", r#"{"paths":["src"]}"#);

    let deps_up = srv.ok_call(
        "impact_radius",
        r#"{"symbol":"middle_step","direction":"dependents"}"#,
    );
    let up_text = json::to_string(&deps_up);
    assert_eq!(field_str(&deps_up, "direction"), "dependents");
    assert!(
        up_text.contains("top.rs") && !up_text.contains("leaf.rs"),
        "{up_text}"
    );

    let deps_down = srv.ok_call(
        "impact_radius",
        r#"{"symbol":"middle_step","direction":"dependencies"}"#,
    );
    let down_text = json::to_string(&deps_down);
    assert_eq!(field_str(&deps_down, "direction"), "dependencies");
    assert!(
        down_text.contains("leaf.rs") && !down_text.contains("top.rs"),
        "{down_text}"
    );

    let both = srv.ok_call(
        "impact_radius",
        r#"{"symbol":"middle_step","direction":"both"}"#,
    );
    let both_text = json::to_string(&both);
    assert_eq!(field_str(&both, "direction"), "both");
    assert!(
        both_text.contains("top.rs") && both_text.contains("leaf.rs"),
        "{both_text}"
    );
    // `both` is the union of the two walks: `sibling` uses the same leaf,
    // so a walk that turns around at the leaf reached it (2.8 did); it is
    // neither a dependent nor a dependency of middle_step.
    assert!(!both_text.contains("sibling.rs"), "{both_text}");
    assert_eq!(
        get(&both, "affected_files"),
        Some(&Value::Int(2)),
        "{both_text}"
    );

    let (invalid, err) = srv.call(
        "impact_radius",
        r#"{"symbol":"middle_step","direction":"sideways"}"#,
    );
    assert!(err, "invalid direction must error: {invalid:?}");
}

/// Bonus #7: `coupling(mode="co_consumers")` projects real shared downstream
/// consumers over symbol edges instead of returning an empty stub.
#[test]
fn coupling_co_consumers_projects_shared_downstream_consumers() {
    let repo = TempRepo::new("co-consumers", true);
    repo.write("src/shared_a.rs", "pub fn alpha_api() -> u32 {\n    1\n}\n");
    repo.write("src/shared_b.rs", "pub fn beta_api() -> u32 {\n    2\n}\n");
    repo.write(
        "src/consumer_1.rs",
        "pub fn run_one() -> u32 {\n    alpha_api() + beta_api()\n}\n",
    );
    repo.write(
        "src/consumer_2.rs",
        "pub fn run_two() -> u32 {\n    alpha_api() + beta_api()\n}\n",
    );
    repo.write("src/solo.rs", "pub fn solo_api() -> u32 {\n    9\n}\n");

    let mut srv = McpServer::start(&repo.dir, "lite");
    srv.ok_call("index", r#"{"paths":["src"]}"#);

    let res = srv.ok_call(
        "coupling",
        r#"{"document_path":"src/shared_a.rs","mode":"co_consumers"}"#,
    );
    let text = json::to_string(&res);
    assert_eq!(field_str(&res, "mode"), "co_consumers");
    assert_eq!(field_arr(&res, "consumers").len(), 2, "{text}");
    let rows = field_arr(&res, "coupled_files");
    assert_eq!(rows.len(), 1, "{text}");
    assert!(
        field_str(&rows[0], "path").ends_with("shared_b.rs"),
        "{text}"
    );
    assert_eq!(field_str(&rows[0], "direction"), "co_consumed");
    assert_eq!(get(&rows[0], "shared_consumer_count"), Some(&Value::Int(2)));
    assert_eq!(get(&rows[0], "jaccard"), Some(&Value::Float(1.0)));
    assert!(!text.contains("solo.rs"), "unconsumed file must not appear");

    // Excluding alpha_api removes shared_a's consumers cleanly.
    let filtered = srv.ok_call(
        "coupling",
        r#"{"document_path":"src/shared_a.rs","mode":"co_consumers","exclude_symbols":["alpha_api"]}"#,
    );
    assert!(field_arr(&filtered, "consumers").is_empty(), "{filtered:?}");
}

/// Bonus #8: `bulk_store_embeddings` and `store_embedding` strictly validate
/// 128-dim finite vectors so dimension mismatches fail cleanly.
#[test]
fn embeddings_reject_mismatched_dimensions_and_accept_128_dim() {
    let repo = TempRepo::new("vec-dim", true);
    repo.write(
        "src/math.rs",
        "pub fn compute_norm(x: f64) -> f64 {\n    x.abs()\n}\n",
    );

    let mut engine = Engine::open_at(repo.dir.clone(), repo.dir.join(".stele-context")).unwrap();
    engine.index(&["src".to_string()], false).unwrap();
    let ctx = engine.get_context("src/math.rs", None).unwrap();
    let chunk_id = field_str(
        &field_arr(&field_arr(&ctx, "unchanged")[0], "chunks")[0],
        "chunk_id",
    )
    .to_string();
    assert!(!chunk_id.is_empty());

    let bad = engine
        .bulk_embeddings(&[(chunk_id.clone(), vec![0.1; 64])])
        .unwrap();
    assert_eq!(get(&bad, "stored"), Some(&Value::Int(0)));
    assert!(json::to_string(&bad).contains("128"), "{bad:?}");

    let mut nan_vec = vec![0.1; 128];
    nan_vec[7] = f64::NAN;
    let bad_nan = engine
        .bulk_embeddings(&[(chunk_id.clone(), nan_vec)])
        .unwrap();
    assert_eq!(get(&bad_nan, "stored"), Some(&Value::Int(0)));

    let mut ok_vec = vec![0.0; 128];
    ok_vec[0] = 1.0;
    let stored = engine
        .bulk_embeddings(&[(chunk_id.clone(), ok_vec)])
        .unwrap();
    assert_eq!(get(&stored, "stored"), Some(&Value::Int(1)));

    // Full MCP mode: `store_embedding` also surfaces the real dimension error.
    drop(engine);
    let mut srv = McpServer::start(&repo.dir, "full");
    let (mcp_bad, _) = srv.call(
        "store_embedding",
        &format!(r#"{{"chunk_id":"{chunk_id}","vector":[1.0,2.0,3.0]}}"#),
    );
    assert_eq!(get(&mcp_bad, "stored"), Some(&Value::Bool(false)));
    assert!(field_str(&mcp_bad, "error").contains("128"), "{mcp_bad:?}");
}

/// Bonus #9 (#153): starting `serve-mcp` + read calls on an untouched temp git
/// repo creates ZERO `.stele-context/` or `.git/stele-context/` files/dirs;
/// explicit `index` opts in and adds `.stele-context/` to `.git/info/exclude`;
/// `get_session_read_files` persists across server restarts via `Session.reads`.
#[test]
fn serve_mcp_zero_pollution_git_exclude_and_persisted_session_reads() {
    let repo = TempRepo::new("issue153", true);
    repo.write(
        "src/lib.rs",
        "pub fn greet_world() -> &'static str {\n    \"hello\"\n}\n",
    );
    let exclude_path = repo.dir.join(".git").join("info").join("exclude");
    let exclude_before = fs::read_to_string(&exclude_path).ok();

    {
        let mut srv = McpServer::start(&repo.dir, "standard");
        let _ = srv.request("tools/list", "{}");
        assert_eq!(field_str(&srv.ok_call("doctor", "{}"), "state"), "missing");
        srv.ok_call("doctor", r#"{"full":true}"#);

        for (tool, args) in [
            ("find_definition", r#"{"symbol":"greet_world"}"#),
            ("query", r#"{"query":"greet_world"}"#),
        ] {
            let (reply, is_err) = srv.call(tool, args);
            assert!(is_err, "{tool} must fail on unindexed repo: {reply:?}");
            assert_eq!(field_str(&reply, "status"), "not_indexed");
        }

        for (tool, args) in [
            ("get_search_history", r#"{"session_id":"s1"}"#),
            ("get_session_read_files", r#"{"session_id":"s1"}"#),
            (
                "document_lock",
                r#"{"action":"status","document_path":"src/lib.rs"}"#,
            ),
            ("annotations", r#"{"action":"get","target":"src/lib.rs"}"#),
            ("list_agents", "{}"),
            ("get_notifications", "{}"),
        ] {
            srv.ok_call(tool, args);
        }
        let (job, job_err) = srv.call("job_status", r#"{"job_id":"index-none"}"#);
        assert!(job_err && field_str(&job, "status") == "not_found");

        assert!(
            !repo.dir.join(".stele-context").exists(),
            "no .stele-context/"
        );
        assert!(
            !repo.dir.join(".git").join("stele-context").exists(),
            "no .git/stele-context/"
        );
        assert_eq!(fs::read_to_string(&exclude_path).ok(), exclude_before);

        srv.ok_call("index", r#"{"paths":["src"]}"#);
        assert!(repo
            .dir
            .join(".stele-context/store/snapshot.json")
            .is_file());
        let exclude_after = fs::read_to_string(&exclude_path).expect("read .git/info/exclude");
        assert!(
            exclude_after.lines().any(|l| l.trim() == ".stele-context/"),
            "{exclude_after}"
        );

        srv.ok_call(
            "get_context",
            r#"{"document_paths":["src/lib.rs"],"session_id":"persist-s1"}"#,
        );
    }

    let mut srv2 = McpServer::start(&repo.dir, "lite");
    let reads = srv2.ok_call("get_session_read_files", r#"{"session_id":"persist-s1"}"#);
    assert!(json::to_string(&reads).contains("lib.rs"), "{reads:?}");
}

fn snapshot_tree(root: &Path) -> std::collections::BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(format!("{rel}/"));
                walk(base, &path, out);
            } else {
                out.insert(rel);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    walk(root, root, &mut out);
    out
}

fn run_cli(cwd: &Path, args: &[&str]) -> (std::process::ExitStatus, Value, String) {
    let output = Command::new(BINARY)
        .current_dir(cwd)
        .args(args)
        .env_remove("STELE_TOOLS")
        .env_remove("STELE_DISABLE")
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .env_remove("STELE_WORKTREE_ROOT")
        .output()
        .expect("run stele-context cli");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let parsed = json::parse(stdout.trim()).unwrap_or(Value::Null);
    (output.status, parsed, stdout)
}

/// Regression (#153): CLI `detect` and MCP `detect_changes` on an untouched,
/// un-opted-in git repo with no store create ZERO files or dirs (no
/// `.stele-context/`, no `changes.jsonl`, no `.git/stele-context/`, and no
/// edits to `.git/info/exclude`), while still working normally once indexed.
#[test]
fn detect_and_detect_changes_create_zero_files_on_untouched_git_repo() {
    let repo = TempRepo::new("detect-zero-pollution", true);
    repo.write("src/lib.rs", "pub fn alpha() -> u32 {\n    7\n}\n");
    // Commit src/lib.rs so git state mirrors a real untouched repository.
    for args in [
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
        &["add", "src/lib.rs"][..],
        &[
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "commit",
            "-q",
            "-m",
            "initial",
        ][..],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&repo.dir)
            .status()
            .expect("git setup");
        assert!(status.success(), "git {args:?} failed");
    }

    let exclude_path = repo.dir.join(".git").join("info").join("exclude");
    let exclude_before = fs::read_to_string(&exclude_path).ok();
    let tree_before = snapshot_tree(&repo.dir);

    // 1. CLI `detect` (default scan-new and --no-scan-new) must touch zero files.
    let (status, cli_val, cli_raw) = run_cli(&repo.dir, &["detect"]);
    assert!(status.success(), "CLI detect failed: {cli_raw}");
    assert_eq!(get(&cli_val, "ok"), Some(&Value::Bool(true)), "{cli_raw}");
    let cli_res = get(&cli_val, "result").expect("result field");
    assert_eq!(
        get(cli_res, "indexed"),
        Some(&Value::Bool(false)),
        "{cli_raw}"
    );
    assert!(
        json::to_string(cli_res).contains("lib.rs"),
        "expected unindexed src/lib.rs in new list: {cli_raw}"
    );
    assert!(field_arr(cli_res, "modified").is_empty(), "{cli_raw}");
    assert!(field_arr(cli_res, "removed").is_empty(), "{cli_raw}");

    let (status_noscan, noscan_val, noscan_raw) = run_cli(&repo.dir, &["detect", "--no-scan-new"]);
    assert!(status_noscan.success(), "{noscan_raw}");
    assert!(
        field_arr(get(&noscan_val, "result").unwrap(), "new").is_empty(),
        "{noscan_raw}"
    );

    assert_eq!(
        snapshot_tree(&repo.dir),
        tree_before,
        "CLI detect must create 0 files/dirs on untouched repo"
    );
    assert_eq!(
        fs::read_to_string(&exclude_path).ok(),
        exclude_before,
        "CLI detect must not edit .git/info/exclude"
    );

    // 2. MCP `detect_changes` (plain, document_paths+full, scan_new=false, and batch) must touch zero files.
    {
        let mut srv = McpServer::start(&repo.dir, "standard");
        let plain = srv.ok_call("detect_changes", "{}");
        assert_eq!(
            get(&plain, "indexed"),
            Some(&Value::Bool(false)),
            "{plain:?}"
        );
        assert!(json::to_string(&plain).contains("lib.rs"), "{plain:?}");

        let scoped = srv.ok_call(
            "detect_changes",
            r#"{"document_paths":["src/lib.rs"],"scan_new":true,"full":true}"#,
        );
        assert_eq!(
            get(&scoped, "indexed"),
            Some(&Value::Bool(false)),
            "{scoped:?}"
        );
        assert!(field_arr(&scoped, "modified").is_empty(), "{scoped:?}");
        assert!(json::to_string(&scoped).contains("lib.rs"), "{scoped:?}");

        let noscan = srv.ok_call("detect_changes", r#"{"scan_new":false}"#);
        assert_eq!(
            get(&noscan, "indexed"),
            Some(&Value::Bool(false)),
            "{noscan:?}"
        );
        assert!(field_arr(&noscan, "new").is_empty(), "{noscan:?}");

        let batched = srv.ok_call(
            "batch",
            r#"{"operations":[{"method":"detect_changes","params":{}},{"method":"detect_changes_and_update","params":{"scan_new":false}}]}"#,
        );
        assert!(
            json::to_string(&batched).contains("\"success\":true"),
            "{batched:?}"
        );
    }

    assert_eq!(
        snapshot_tree(&repo.dir),
        tree_before,
        "MCP detect_changes must create 0 files/dirs on untouched repo"
    );
    assert!(
        !repo.dir.join(".stele-context").exists(),
        "no .stele-context/ after detect / detect_changes"
    );
    assert!(
        !repo.dir.join(".git").join("stele-context").exists(),
        "no .git/stele-context/ after detect / detect_changes"
    );
    assert_eq!(
        fs::read_to_string(&exclude_path).ok(),
        exclude_before,
        "MCP detect_changes must not edit .git/info/exclude"
    );

    // 3. Once opted in via `index`, `detect` still detects and updates modified files normally.
    let (idx_status, _, idx_raw) = run_cli(&repo.dir, &["index", "src"]);
    assert!(idx_status.success(), "index failed: {idx_raw}");
    repo.write("src/lib.rs", "pub fn alpha() -> u32 {\n    99\n}\n");
    let (after_status, after_val, after_raw) = run_cli(&repo.dir, &["detect"]);
    assert!(after_status.success(), "{after_raw}");
    let after_res = get(&after_val, "result").expect("result");
    assert_eq!(
        field_arr(after_res, "modified").len(),
        1,
        "expected modified file after opt-in index: {after_raw}"
    );
}

/// Regression: CLI `impact-radius --direction <invalid>` must fail closed with
/// non-zero exit code and `"ok": false` (matching MCP `impact_radius` `isError: true`).
#[test]
fn cli_impact_radius_rejects_invalid_direction_with_nonzero_exit() {
    let repo = TempRepo::new("cli-impact-dir", true);
    repo.write("src/leaf.rs", "pub fn core_leaf() -> u32 {\n    42\n}\n");
    repo.write(
        "src/mid.rs",
        "pub fn middle_step() -> u32 {\n    core_leaf()\n}\n",
    );
    repo.write(
        "src/top.rs",
        "pub fn top_caller() -> u32 {\n    middle_step()\n}\n",
    );

    let (idx_status, _, idx_raw) = run_cli(&repo.dir, &["index", "src"]);
    assert!(idx_status.success(), "index failed: {idx_raw}");

    for args in [
        &[
            "impact-radius",
            "--symbol",
            "middle_step",
            "--direction",
            "bogus",
        ][..],
        &[
            "impact-radius",
            "--symbol",
            "middle_step",
            "--direction=sideways",
        ][..],
    ] {
        let (status, val, raw) = run_cli(&repo.dir, args);
        assert!(
            !status.success(),
            "CLI impact-radius with invalid direction must exit non-zero: {raw}"
        );
        assert_eq!(
            get(&val, "ok"),
            Some(&Value::Bool(false)),
            "CLI impact-radius with invalid direction must return ok:false: {raw}"
        );
        assert_eq!(field_str(&val, "command"), "impact-radius", "{raw}");
        assert!(
            raw.contains("invalid direction"),
            "expected invalid direction message: {raw}"
        );
    }

    // Valid directions continue to succeed with exit 0 and ok:true.
    let (dep_status, dep_val, dep_raw) = run_cli(
        &repo.dir,
        &[
            "impact-radius",
            "--symbol",
            "middle_step",
            "--direction",
            "dependencies",
        ],
    );
    assert!(dep_status.success(), "{dep_raw}");
    assert_eq!(get(&dep_val, "ok"), Some(&Value::Bool(true)), "{dep_raw}");
    assert!(
        dep_raw.contains("leaf.rs") && !dep_raw.contains("top.rs"),
        "{dep_raw}"
    );

    let (both_status, both_val, both_raw) = run_cli(
        &repo.dir,
        &[
            "impact-radius",
            "--symbol",
            "middle_step",
            "--direction",
            "both",
        ],
    );
    assert!(both_status.success(), "{both_raw}");
    assert_eq!(get(&both_val, "ok"), Some(&Value::Bool(true)), "{both_raw}");
    assert!(
        both_raw.contains("leaf.rs") && both_raw.contains("top.rs"),
        "{both_raw}"
    );
}
