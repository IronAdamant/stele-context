//! End-to-end verification tests for Field Review P0 Bugs 1–4:
//! - Bug 1: Dynamic `project_root` routing & `$HOME`/filesystem-root refusal
//! - Bug 2: Fast CLI `--warm` + MCP `wait_ms` + non-error `"indexing"` status
//! - Bugs 3 & 4: Compact default (`<= 4 KB`, `verbose: true`) + 5-state `health`

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use stele_context::json::{self, Value};

const BINARY: &str = env!("CARGO_BIN_EXE_stele-context");

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "stele-v29-p0-{tag}-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        Self(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, text).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "T")
        .env("GIT_AUTHOR_EMAIL", "t@e.com")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@e.com")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "T"]);
    git(dir, &["config", "user.email", "t@e.com"]);
    git(dir, &["config", "gc.auto", "0"]);
    git(dir, &["config", "maintenance.auto", "false"]);
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl Mcp {
    fn start(cwd: &Path, env: &[(&str, &str)]) -> Self {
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
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut srv = Self {
            child,
            stdin,
            lines,
            next: 0,
        };
        srv.req(
            "initialize",
            r#"{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}"#,
        );
        srv
    }

    fn req(&mut self, method: &str, params: &str) -> Value {
        self.next += 1;
        let id = self.next;
        writeln!(
            self.stdin,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        )
        .unwrap();
        self.stdin.flush().unwrap();
        loop {
            let raw = self.lines.recv_timeout(Duration::from_secs(30)).unwrap();
            let parsed = json::parse(&raw).unwrap();
            if get(&parsed, "id") == Some(&Value::Int(id as i64)) {
                return parsed;
            }
        }
    }

    fn call_raw(&mut self, name: &str, args: &str) -> (String, Value, bool) {
        let resp = self.req(
            "tools/call",
            &format!(r#"{{"name":"{name}","arguments":{args}}}"#),
        );
        let result = get(&resp, "result").expect("result");
        let is_err = matches!(get(result, "isError"), Some(Value::Bool(true)));
        let text = match get(result, "content") {
            Some(Value::Array(items)) => items
                .first()
                .and_then(|i| get(i, "text"))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => String::new(),
        };
        let body = text
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or(&text);
        let parsed = json::parse(body).unwrap_or(Value::Null);
        (text, parsed, is_err)
    }

    fn call(&mut self, name: &str, args: &str) -> (Value, bool) {
        let (_, val, err) = self.call_raw(name, args);
        (val, err)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => pairs.iter().find(|(key, _)| key == k).map(|(_, val)| val),
        _ => None,
    }
}

fn sfield(v: &Value, k: &str) -> String {
    match get(v, k) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn ifield(v: &Value, k: &str) -> i64 {
    match get(v, k) {
        Some(Value::Int(n)) => *n,
        _ => -1,
    }
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    match get(v, k) {
        Some(Value::Array(rows)) => rows.as_slice(),
        _ => &[],
    }
}

fn cli(cwd: &Path, args: &[&str]) -> (i32, Value, String) {
    let out = Command::new(BINARY)
        .current_dir(cwd)
        .args(args)
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .env_remove("STELE_TOOLS")
        .env_remove("STELE_DISABLE")
        .output()
        .expect("run cli");
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let val = json::parse(raw.trim()).unwrap_or(Value::Null);
    (out.status.code().unwrap_or(-1), val, raw)
}

#[test]
fn bug1_home_refusal_and_dynamic_multi_repo_routing() {
    let home = if cfg!(windows) {
        r"C:\Users\miko5"
    } else {
        "/home/miko5"
    };
    let fs_root = if cfg!(windows) { r"C:\" } else { "/" };
    let tmp = TempDir::new("bug1");
    let repo_a = TempDir::new("bug1-a");
    let repo_b = TempDir::new("bug1-b");
    init_git(&repo_a.0);
    init_git(&repo_b.0);
    repo_a.write("src/a.rs", "pub fn alpha_only() -> u32 { 1 }\n");
    repo_b.write("src/b.rs", "pub fn beta_only() -> u32 { 2 }\n");
    git(&repo_a.0, &["add", "."]);
    git(&repo_a.0, &["commit", "-q", "-m", "init a"]);
    git(&repo_b.0, &["add", "."]);
    git(&repo_b.0, &["commit", "-q", "-m", "init b"]);

    let (code_home, val_home, raw_home) = cli(&tmp.0, &["warm", "--project-root", home]);
    assert_ne!(code_home, 0, "{raw_home}");
    assert!(raw_home.contains("refusing home directory"), "{raw_home}");
    assert_eq!(get(&val_home, "ok"), Some(&Value::Bool(false)));

    let (code_fs, _, raw_fs) = cli(&tmp.0, &["ready", "--json", "--project-root", fs_root]);
    assert_ne!(code_fs, 0, "{raw_fs}");
    assert!(raw_fs.contains("\"health\":\"ERROR\""), "{raw_fs}");

    let mut srv = Mcp::start(&tmp.0, &[]);
    let home_json = json::to_string(&Value::string(home));
    let (refused, is_err) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"alpha_only","project_root":{home_json}}}"#),
    );
    assert!(is_err, "MCP must refuse $HOME: {refused:?}");
    assert_eq!(sfield(&refused, "status"), "refused_root");

    // Explicit blank or non-string `project_root` must fail closed (never fall back to CWD).
    for bad in [r#""""#, r#""   ""#, "123", "true", "[]"] {
        let (bad_resp, bad_err) = srv.call(
            "find_definition",
            &format!(r#"{{"symbol":"alpha_only","project_root":{bad}}}"#),
        );
        assert!(
            bad_err,
            "explicit invalid project_root={bad} must fail closed: {bad_resp:?}"
        );
    }

    let a_sub = json::to_string(&Value::string(repo_a.0.join("src").display().to_string()));
    let b_root = json::to_string(&Value::string(repo_b.0.display().to_string()));

    let (idx_a, err_a) = srv.call("index", &format!(r#"{{"project_root":{a_sub}}}"#));
    assert!(!err_a, "{idx_a:?}");
    let (idx_b, err_b) = srv.call("index", &format!(r#"{{"project_root":{b_root}}}"#));
    assert!(!err_b, "{idx_b:?}");

    let (def_a, err_da) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"alpha_only","project_root":{a_sub}}}"#),
    );
    assert!(!err_da, "{def_a:?}");
    assert_eq!(ifield(&def_a, "count"), 1);

    let (def_b, err_db) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"beta_only","project_root":{b_root}}}"#),
    );
    assert!(!err_db, "{def_b:?}");
    assert_eq!(ifield(&def_b, "count"), 1);

    let (miss_b, _) = srv.call(
        "find_definition",
        &format!(r#"{{"symbol":"alpha_only","project_root":{b_root}}}"#),
    );
    assert_eq!(ifield(&miss_b, "count"), 0);
}

#[test]
fn bug2_cli_warm_and_mcp_wait_ms_non_error_indexing() {
    let repo = TempDir::new("bug2");
    init_git(&repo.0);
    repo.write("src/lib.rs", "pub fn warm_target() -> u32 { 7 }\n");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let (code1, val1, raw1) = cli(&repo.0, &["--warm"]);
    assert_eq!(code1, 0, "{raw1}");
    let res1 = get(&val1, "result").expect("result");
    assert_eq!(sfield(res1, "status"), "ready");
    assert_eq!(sfield(res1, "health"), "READY");

    let (code2, val2, raw2) = cli(&repo.0, &["--warm"]);
    assert_eq!(code2, 0, "{raw2}");
    let res2 = get(&val2, "result").expect("result");
    assert_eq!(get(res2, "refreshed"), Some(&Value::Bool(false)));

    std::thread::sleep(Duration::from_millis(20));
    repo.write(
        "src/lib.rs",
        "pub fn warm_target() -> u32 { 7 }\npub fn warm_added() -> u32 { 8 }\n",
    );
    let (code3, val3, raw3) = cli(&repo.0, &["--warm"]);
    assert_eq!(code3, 0, "{raw3}");
    let res3 = get(&val3, "result").expect("result");
    assert_eq!(get(res3, "refreshed"), Some(&Value::Bool(true)));

    let big = TempDir::new("bug2-big");
    let big_store = TempDir::new("bug2-big-store");
    init_git(&big.0);
    for i in 0..350 {
        big.write(
            &format!("src/m{i}.rs"),
            &format!("pub fn f_{i}() -> u32 {{ {i} }}\n"),
        );
    }
    git(&big.0, &["add", "."]);
    git(&big.0, &["commit", "-q", "-m", "init"]);
    let store_s = big_store.0.display().to_string();
    let mut srv = Mcp::start(&big.0, &[("STELE_CONTEXT_STORAGE_DIR", &store_s)]);
    let (reply, is_err) = srv.call("find_definition", r#"{"symbol":"f_1","wait_ms":0}"#);
    assert!(
        !is_err,
        "cold-start indexing must NEVER be an MCP error: {reply:?}"
    );
    if sfield(&reply, "status") == "indexing" {
        assert_eq!(sfield(&reply, "health"), "INDEXING");
        assert!(!sfield(&reply, "job_id").is_empty());
        assert!(!sfield(&reply, "progress").is_empty());
    }
}

#[test]
fn bug3_and_bug4_compact_default_verbose_opt_in_and_five_state_health() {
    let repo = TempDir::new("bug34");
    init_git(&repo.0);
    repo.write("src/core.rs", "pub fn hot_symbol() -> u32 { 1 }\n");
    for i in 0..80 {
        repo.write(
            &format!("src/callers/caller_module_{i:03}.rs"),
            &format!(
                "pub fn invoke_hot_symbol_from_module_{i:03}() -> u32 {{ crate::core::hot_symbol() + {i} }}\n"
            ),
        );
    }
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let (c_un, v_un, r_un) = cli(&repo.0, &["ready", "--json"]);
    assert_eq!(c_un, 0, "{r_un}");
    assert_eq!(sfield(&v_un, "health"), "UNINDEXED", "{r_un}");
    assert_ne!(sfield(&v_un, "health"), "PASS");

    let (c_w, _, r_w) = cli(&repo.0, &["--warm"]);
    assert_eq!(c_w, 0, "{r_w}");
    let (c_rd, v_rd, r_rd) = cli(&repo.0, &["ready", "--json"]);
    assert_eq!(c_rd, 0, "{r_rd}");
    assert_eq!(sfield(&v_rd, "health"), "READY", "{r_rd}");

    let mut srv = Mcp::start(&repo.0, &[]);
    let (compact_raw, compact_val, err_c) =
        srv.call_raw("find_references", r#"{"symbol":"hot_symbol"}"#);
    assert!(!err_c, "{compact_raw}");
    assert!(
        compact_raw.len() <= 4096,
        "compact default must stay <= 4 KB, got {} bytes",
        compact_raw.len()
    );
    assert!(
        ifield(&compact_val, "truncated_count") > 0,
        "expected truncated_count on large result: {compact_raw}"
    );
    assert!(!sfield(&compact_val, "verbose_hint").is_empty());

    let (verbose_raw, verbose_val, err_v) = srv.call_raw(
        "find_references",
        r#"{"symbol":"hot_symbol","verbose":true}"#,
    );
    assert!(!err_v, "{verbose_raw}");
    assert!(
        verbose_raw.len() > compact_raw.len(),
        "verbose: true must return full payload ({} vs {})",
        verbose_raw.len(),
        compact_raw.len()
    );
    assert_eq!(arr(&verbose_val, "references").len(), 80);
}

#[test]
fn bug4_ready_envelope_is_consistent_across_all_five_states() {
    use stele_context::velum::health::{HealthState, ReadyEnvelope};
    use stele_context::velum::json::JsonValue;

    let root = TempDir::new("five-states");
    let store = root.0.join(".store");
    let store_s = store.display().to_string();
    root.write("src/a.rs", "pub fn a() {}\n");

    let check_cli = |expected: HealthState| {
        let (code, _, raw) = cli(&root.0, &["ready", "--json", "--storage-dir", &store_s]);
        let want_code = if expected == HealthState::Error { 1 } else { 0 };
        assert_eq!(code, want_code, "{raw}");
        let parsed = JsonValue::parse(raw.trim()).expect("valid velum json");
        let env = ReadyEnvelope::from_json(&parsed).expect("valid ReadyEnvelope");
        assert_eq!(env.health, expected, "{raw}");
        assert!(
            env.is_consistent(),
            "ReadyEnvelope inconsistent for {expected:?}: {raw}"
        );
    };

    // 1. UNINDEXED
    check_cli(HealthState::Unindexed);

    // 2. READY_EMPTY (snapshot with 0 documents)
    fs::create_dir_all(store.join("store")).unwrap();
    fs::write(
        store.join("store/snapshot.json"),
        r#"{"version":1,"seq":1,"documents":[],"chunks":[]}"#,
    )
    .unwrap();
    check_cli(HealthState::ReadyEmpty);

    // 3. ERROR (damaged snapshot)
    fs::write(store.join("store/snapshot.json"), "not json").unwrap();
    check_cli(HealthState::Error);

    // 4. READY (real indexed store)
    fs::remove_dir_all(&store).unwrap();
    let (idx_code, _, idx_raw) = cli(&root.0, &["--storage-dir", &store_s, "index", "src"]);
    assert_eq!(idx_code, 0, "{idx_raw}");
    check_cli(HealthState::Ready);

    // 5. INDEXING (live heartbeat)
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let job = format!(
        r#"{{"job_id":"index-consistency-1","pid":{},"paths":["src"],"started_at":{now},"updated_at":{now},"done":2,"total":10}}"#,
        std::process::id()
    );
    fs::write(store.join("store/job.json"), job).unwrap();
    check_cli(HealthState::Indexing);
}
