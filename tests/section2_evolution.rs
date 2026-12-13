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
        (json::parse(text).unwrap_or(Value::Null), is_error)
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
