//! Integration tests for zero-setup first lookup, pre-2.6 index auto-rebuild,
//! behind-HEAD freshness, and git worktree overlay accuracy.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use stele_context::json::{self, Value};

const BINARY: &str = env!("CARGO_BIN_EXE_stele-context");

struct TempDir {
    dir: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "stele-r6-{tag}-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        TempDir { dir }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_repo(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "gc.auto", "0"]);
    git(dir, &["config", "maintenance.auto", "false"]);
}

struct McpServer {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl McpServer {
    fn start(cwd: &Path, env: &[(&str, &str)]) -> McpServer {
        let mut cmd = Command::new(BINARY);
        cmd.current_dir(cwd)
            .arg("serve-mcp")
            .env("STELE_MCP_MODE", "lite")
            .env_remove("STELE_TOOLS")
            .env_remove("STELE_DISABLE")
            .env_remove("STELE_CONTEXT_STORAGE_DIR")
            .env_remove("STELE_WORKTREE_ROOT")
            .env_remove("STELE_FIRST_INDEX_WAIT_SECONDS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn serve-mcp");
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
        let line =
            format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#);
        writeln!(self.stdin, "{line}").expect("write mcp");
        self.stdin.flush().expect("flush mcp");
        loop {
            let raw = self
                .lines
                .recv_timeout(Duration::from_secs(30))
                .expect("mcp response timeout");
            let parsed = json::parse(&raw).expect("parse mcp json");
            if get(&parsed, "id") == Some(&Value::Int(id as i64)) {
                return parsed;
            }
        }
    }

    fn call(&mut self, name: &str, args: &str) -> (Value, bool) {
        let resp = self.request(
            "tools/call",
            &format!(r#"{{"name":"{name}","arguments":{args}}}"#),
        );
        let result = get(&resp, "result").expect("result field");
        let is_error = matches!(get(result, "isError"), Some(Value::Bool(true)));
        let text = match get(result, "content") {
            Some(Value::Array(items)) => items
                .first()
                .and_then(|item| get(item, "text"))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.as_str()),
                    _ => None,
                })
                .unwrap_or(""),
            _ => "",
        };
        let body = text
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or(text);
        (json::parse(body).unwrap_or(Value::Null), is_error)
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

fn str_field(value: &Value, key: &str) -> String {
    match get(value, key) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn int_field(value: &Value, key: &str) -> i64 {
    match get(value, key) {
        Some(Value::Int(n)) => *n,
        _ => -1,
    }
}

fn cli_json(cwd: &Path, args: &[&str]) -> Value {
    let out = Command::new(BINARY)
        .current_dir(cwd)
        .args(args)
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .output()
        .expect("run cli");
    assert!(
        out.status.success(),
        "cli {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stdout)
    );
    json::parse(&String::from_utf8_lossy(&out.stdout)).expect("parse cli json")
}

#[test]
fn first_lookup_with_storage_env_builds_index_inline_without_opt_in_file() {
    let repo = TempDir::new("env-inline");
    let store = TempDir::new("env-inline-store");
    init_git_repo(&repo.dir);
    repo.write("src/lib.rs", "pub fn alpha_entry() -> u32 {\n    42\n}\n");
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "init"]);

    let store_str = store.dir.display().to_string();
    let mut srv = McpServer::start(&repo.dir, &[("STELE_CONTEXT_STORAGE_DIR", &store_str)]);
    let (reply, err) = srv.call("find_definition", r#"{"symbol":"alpha_entry"}"#);
    assert!(!err, "{}", json::to_string(&reply));
    assert_eq!(int_field(&reply, "count"), 1, "{}", json::to_string(&reply));
    assert!(
        str_field(&reply, "index_built").contains("built it on first use"),
        "{}",
        json::to_string(&reply)
    );
    assert!(store.dir.join("store/snapshot.json").is_file());
    assert!(!repo.dir.join(".stele-context").exists());
}

#[test]
fn first_lookup_background_job_uses_shape4_message() {
    let repo = TempDir::new("env-bg");
    let store = TempDir::new("env-bg-store");
    init_git_repo(&repo.dir);
    repo.write("src/lib.rs", "pub fn alpha_bg() -> u32 { 1 }\n");
    for i in 0..400 {
        repo.write(
            &format!("src/gen/m{i}.rs"),
            &format!("pub fn sym_{i}() -> u32 {{ {i} }}\n"),
        );
    }
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "init"]);

    let store_str = store.dir.display().to_string();
    let mut srv = McpServer::start(
        &repo.dir,
        &[
            ("STELE_CONTEXT_STORAGE_DIR", &store_str),
            ("STELE_FIRST_INDEX_WAIT_SECONDS", "0"),
        ],
    );
    let (reply, err) = srv.call("find_definition", r#"{"symbol":"alpha_bg"}"#);
    assert!(
        !err,
        "cold-start indexing must never return MCP isError, got: {}",
        json::to_string(&reply)
    );
    assert_eq!(
        str_field(&reply, "status"),
        "indexing",
        "{}",
        json::to_string(&reply)
    );
    assert_eq!(
        str_field(&reply, "health"),
        "INDEXING",
        "{}",
        json::to_string(&reply)
    );
    let msg = str_field(&reply, "message");
    assert!(
        msg.starts_with("started: about ") && msg.contains("; ask again with find_definition"),
        "{msg}"
    );
    assert!(!str_field(&reply, "progress").is_empty());
    let job_id = str_field(&reply, "job_id");
    let (done, done_err) = srv.call(
        "job_status",
        &format!(r#"{{"job_id":"{job_id}","waitSeconds":60}}"#),
    );
    assert!(!done_err, "{}", json::to_string(&done));
    let (again, again_err) = srv.call("find_definition", r#"{"symbol":"alpha_bg"}"#);
    assert!(!again_err, "{}", json::to_string(&again));
    assert_eq!(int_field(&again, "count"), 1, "{}", json::to_string(&again));
}

#[test]
fn cli_first_lookup_auto_builds_and_storage_flag_agrees_with_ready_and_doctor() {
    let repo = TempDir::new("cli-auto");
    let store = TempDir::new("cli-auto-store");
    init_git_repo(&repo.dir);
    repo.write("src/lib.rs", "pub fn cli_auto_sym() -> u32 { 11 }\n");
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "init"]);

    let store_str = store.dir.display().to_string();
    // --storage-dir (no env, no toml): ready --json agrees first lookup builds it.
    let ready_val = cli_json(&repo.dir, &["ready", "--json", "--storage-dir", &store_str]);
    assert!(
        str_field(&ready_val, "summary").contains("the first lookup builds it"),
        "{}",
        json::to_string(&ready_val)
    );
    // CLI find-definition with --storage-dir auto-builds inline and returns the symbol.
    let out = cli_json(
        &repo.dir,
        &[
            "find-definition",
            "cli_auto_sym",
            "--storage-dir",
            &store_str,
        ],
    );
    let res = get(&out, "result").expect("result");
    assert_eq!(int_field(res, "count"), 1, "{}", json::to_string(res));
    assert!(
        str_field(res, "index_built").contains("built it on first use"),
        "{}",
        json::to_string(res)
    );
    assert!(!repo.dir.join(".stele-context").exists());
}

fn strip_symbols_array(snap: &str) -> String {
    let key = "\"symbols\":[";
    let start = snap.find(key).expect("symbols array") + key.len();
    let mut depth = 1usize;
    let mut in_str = false;
    let mut esc = false;
    let mut end = start;
    for (off, ch) in snap[start..].char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = start + off;
                    break;
                }
            }
            _ => {}
        }
    }
    format!("{}{}", &snap[..start], &snap[end..])
}

#[test]
fn pre_2_6_store_auto_rebuilds_on_first_lookup() {
    let repo = TempDir::new("pre26");
    let store = TempDir::new("pre26-store");
    init_git_repo(&repo.dir);
    repo.write("src/lib.rs", "pub fn legacy_format_sym() -> u32 { 7 }\n");
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "init"]);

    let store_str = store.dir.display().to_string();
    cli_json(&repo.dir, &["index", "src", "--storage-dir", &store_str]);

    // Simulate a pre-2.6 store with matching indexed_head (not empty) and
    // empty symbols while file mtime/size on disk are unchanged: only
    // Drift::old_format + force=true will re-extract symbols and write summary.json.
    let summary_path = store.dir.join("store/summary.json");
    fs::remove_file(&summary_path).expect("remove summary.json");
    let snap_path = store.dir.join("store/snapshot.json");
    let snap = fs::read_to_string(&snap_path).expect("read snapshot");
    fs::write(&snap_path, strip_symbols_array(&snap)).expect("write pre-2.6 snapshot");

    let before_json = cli_json(&repo.dir, &["ready", "--json", "--storage-dir", &store_str]);
    assert!(
        str_field(&before_json, "summary").contains("before Stele 2.6"),
        "{}",
        json::to_string(&before_json)
    );

    let mut srv = McpServer::start(&repo.dir, &[("STELE_CONTEXT_STORAGE_DIR", &store_str)]);
    let (reply, err) = srv.call("find_definition", r#"{"symbol":"legacy_format_sym"}"#);
    assert!(!err, "{}", json::to_string(&reply));
    assert_eq!(int_field(&reply, "count"), 1, "{}", json::to_string(&reply));
    assert!(!str_field(&reply, "index_refreshed").is_empty());
    assert!(summary_path.is_file(), "summary.json must be recreated");

    let after_json = cli_json(&repo.dir, &["ready", "--json", "--storage-dir", &store_str]);
    assert_eq!(int_field(&after_json, "behind_commits"), 0);
    assert!(str_field(&after_json, "analysed_at").starts_with("20"));
}

#[test]
fn failed_behind_head_refresh_keeps_reporting_behind_across_calls() {
    let repo = TempDir::new("failed-save");
    let store = TempDir::new("failed-save-store");
    init_git_repo(&repo.dir);
    repo.write("src/lib.rs", "pub fn old_sym() -> u32 { 1 }\n");
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "c1"]);

    let store_str = store.dir.display().to_string();
    cli_json(&repo.dir, &["index", "src", "--storage-dir", &store_str]);

    // Advance HEAD by 1 commit, then block snapshot.json.tmp with a directory
    // so Store::save fails on refresh.
    repo.write("src/new.rs", "pub fn new_sym() -> u32 { 2 }\n");
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-q", "-m", "c2"]);
    let blocker = store.dir.join("store/snapshot.json.tmp");
    fs::create_dir_all(&blocker).expect("create blocker dir");

    let mut srv = McpServer::start(&repo.dir, &[("STELE_CONTEXT_STORAGE_DIR", &store_str)]);
    for attempt in 1..=2 {
        let (reply, err) = srv.call("find_definition", r#"{"symbol":"old_sym"}"#);
        assert!(!err, "call {attempt}: {}", json::to_string(&reply));
        assert!(
            get(&reply, "index_behind").is_some(),
            "call {attempt} missing index_behind: {}",
            json::to_string(&reply)
        );
        assert_eq!(
            int_field(&reply, "behind_commits"),
            1,
            "call {attempt}: {}",
            json::to_string(&reply)
        );
        assert!(
            str_field(&reply, "analysed_at").starts_with("20"),
            "call {attempt}: {}",
            json::to_string(&reply)
        );
    }
    let _ = fs::remove_dir_all(&blocker);
}

#[test]
fn worktree_overlay_tracks_branch_added_deleted_symbols_and_behind_head() {
    let base = TempDir::new("wt-overlay");
    let main_dir = base.dir.join("main");
    let wt_dir = base.dir.join("feat-wt");
    fs::create_dir_all(&main_dir).unwrap();
    init_git_repo(&main_dir);
    fs::create_dir_all(main_dir.join("src")).unwrap();
    fs::write(
        main_dir.join("src/lib.rs"),
        "pub fn kept_sym() -> u32 { 1 }\n\npub fn deleted_on_branch() -> u32 { 2 }\n",
    )
    .unwrap();
    git(&main_dir, &["add", "."]);
    git(&main_dir, &["commit", "-q", "-m", "initial"]);

    let idx = Command::new(BINARY)
        .current_dir(&main_dir)
        .args(["index", "src"])
        .output()
        .expect("index main");
    assert!(idx.status.success());

    let wt_str = wt_dir.display().to_string();
    git(&main_dir, &["worktree", "add", "-q", "-b", "feat", &wt_str]);

    // On the branch: delete deleted_on_branch and add branch_only_sym.
    fs::write(
        wt_dir.join("src/lib.rs"),
        "pub fn kept_sym() -> u32 { 1 }\n",
    )
    .unwrap();
    fs::write(
        wt_dir.join("src/branch_only.rs"),
        "pub fn branch_only_sym() -> u32 { crate::kept_sym() }\n",
    )
    .unwrap();

    let wt_json = json::to_string(&Value::string(&wt_str));
    let mut srv = McpServer::start(&main_dir, &[]);

    let (added, err) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"branch_only_sym","worktree_root":{wt_json}}}"#),
    );
    assert!(!err, "{}", json::to_string(&added));
    assert_eq!(int_field(&added, "count"), 1, "{}", json::to_string(&added));

    let (deleted, err) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"deleted_on_branch","worktree_root":{wt_json}}}"#),
    );
    assert!(!err, "{}", json::to_string(&deleted));
    assert_eq!(
        int_field(&deleted, "count"),
        0,
        "{}",
        json::to_string(&deleted)
    );

    // Main checkout still sees deleted_on_branch and not branch_only_sym.
    let (main_has, err) = srv.call("find_definition", r#"{"symbol":"deleted_on_branch"}"#);
    assert!(!err);
    assert_eq!(int_field(&main_has, "count"), 1);
    let (main_no, err) = srv.call("find_definition", r#"{"symbol":"branch_only_sym"}"#);
    assert!(!err);
    assert_eq!(int_field(&main_no, "count"), 0);

    // Advance main by 1 commit: ready --json reports behind_commits == 1,
    // and a worktree lookup refreshes main's index while keeping the overlay accurate.
    fs::write(
        main_dir.join("src/main_new.rs"),
        "pub fn added_on_main() -> u32 { 9 }\n",
    )
    .unwrap();
    git(&main_dir, &["add", "."]);
    git(&main_dir, &["commit", "-q", "-m", "main ahead"]);

    let ready_out = Command::new(BINARY)
        .current_dir(&main_dir)
        .args(["ready", "--json"])
        .output()
        .expect("ready behind");
    let ready_val = json::parse(&String::from_utf8_lossy(&ready_out.stdout)).expect("parse ready");
    assert_eq!(
        int_field(&ready_val, "behind_commits"),
        1,
        "{}",
        json::to_string(&ready_val)
    );
    assert!(
        str_field(&ready_val, "analysed_at").starts_with("20"),
        "{}",
        json::to_string(&ready_val)
    );

    let (wt_after, err) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"branch_only_sym","worktree_root":{wt_json}}}"#),
    );
    assert!(!err, "{}", json::to_string(&wt_after));
    assert_eq!(
        int_field(&wt_after, "count"),
        1,
        "{}",
        json::to_string(&wt_after)
    );
    assert!(
        str_field(&wt_after, "index_refreshed").starts_with("Main checkout's index:"),
        "{}",
        json::to_string(&wt_after)
    );
}
