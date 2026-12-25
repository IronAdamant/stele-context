//! Pass 2 regression tests: pre-2.6 timeout background handoff, full rollback
//! on failed store save (behind-HEAD + uncommitted edits), and CLI doctor
//! opt-in agreement.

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
            "stele-p2-{tag}-{}-{}-{}",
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
    assert!(out.status.success(), "{:?}", args);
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
        let mut child = cmd.spawn().expect("spawn");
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

    fn call(&mut self, name: &str, args: &str) -> (Value, bool) {
        let resp = self.req(
            "tools/call",
            &format!(r#"{{"name":"{name}","arguments":{args}}}"#),
        );
        let result = get(&resp, "result").unwrap();
        let err = matches!(get(result, "isError"), Some(Value::Bool(true)));
        let text = match get(result, "content") {
            Some(Value::Array(items)) => items
                .first()
                .and_then(|i| get(i, "text"))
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
        (json::parse(body).unwrap_or(Value::Null), err)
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

fn cli_json(cwd: &Path, args: &[&str]) -> Value {
    let out = Command::new(BINARY)
        .current_dir(cwd)
        .args(args)
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", args);
    json::parse(&String::from_utf8_lossy(&out.stdout)).unwrap()
}

fn strip_symbols(snap: &str) -> String {
    let key = "\"symbols\":[";
    let start = snap.find(key).unwrap() + key.len();
    let (mut depth, mut in_str, mut esc, mut end) = (1usize, false, false, start);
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
fn pre_2_6_timeout_handoff_runs_forced_background_job_and_populates_symbols() {
    let repo = TempDir::new("pre26-bg");
    let store = TempDir::new("pre26-bg-store");
    init_git(&repo.0);
    for i in 0..12 {
        repo.write(
            &format!("src/f{i}.rs"),
            &format!("pub fn pre26_fn_{i}() -> u32 {{ {i} }}\n"),
        );
    }
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let store_s = store.0.display().to_string();
    cli_json(&repo.0, &["index", "src", "--storage-dir", &store_s]);

    let summary = store.0.join("store/summary.json");
    fs::remove_file(&summary).unwrap();
    let snap = store.0.join("store/snapshot.json");
    fs::write(&snap, strip_symbols(&fs::read_to_string(&snap).unwrap())).unwrap();

    let mut srv = Mcp::start(
        &repo.0,
        &[
            ("STELE_CONTEXT_STORAGE_DIR", &store_s),
            ("STELE_FIRST_INDEX_WAIT_SECONDS", "0"),
        ],
    );
    let (r1, err1) = srv.call("find_definition", r#"{"symbol":"pre26_fn_7"}"#);
    assert!(!err1, "{}", json::to_string(&r1));
    assert_eq!(
        sfield(&r1, "status"),
        "indexing",
        "{}",
        json::to_string(&r1)
    );
    assert_eq!(
        sfield(&r1, "health"),
        "INDEXING",
        "{}",
        json::to_string(&r1)
    );
    let job_id = sfield(&r1, "job_id");
    let (done, done_err) = srv.call(
        "job_status",
        &format!(r#"{{"job_id":"{job_id}","waitSeconds":60}}"#),
    );
    assert!(!done_err, "{}", json::to_string(&done));
    assert!(summary.is_file(), "summary.json must exist after job ends");

    let (r2, err2) = srv.call("find_definition", r#"{"symbol":"pre26_fn_7"}"#);
    assert!(!err2, "{}", json::to_string(&r2));
    assert_eq!(ifield(&r2, "count"), 1, "{}", json::to_string(&r2));
}

#[test]
fn failed_save_rolls_back_behind_head_and_uncommitted_mutations() {
    let repo = TempDir::new("rollback");
    let store = TempDir::new("rollback-store");
    init_git(&repo.0);
    repo.write("src/a.rs", "pub fn old_sym() -> u32 { 1 }\n");
    repo.write("src/gone.rs", "pub fn gone_sym() -> u32 { 2 }\n");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "c1"]);

    let store_s = store.0.display().to_string();
    cli_json(&repo.0, &["index", "src", "--storage-dir", &store_s]);
    let orig_ready = cli_json(&repo.0, &["ready", "--json", "--storage-dir", &store_s]);
    let orig_at = sfield(&orig_ready, "analysed_at");
    assert!(orig_at.starts_with("20"), "{orig_at}");

    // (a) Uncommitted edit (HEAD unchanged) with snapshot.json.tmp blocked.
    std::thread::sleep(Duration::from_millis(1100));
    repo.write(
        "src/a.rs",
        "pub fn old_sym() -> u32 { 1 }\npub fn edited_sym() -> u32 { 3 }\n",
    );
    let blocker = store.0.join("store/snapshot.json.tmp");
    fs::create_dir_all(&blocker).unwrap();

    let mut srv = Mcp::start(&repo.0, &[("STELE_CONTEXT_STORAGE_DIR", &store_s)]);
    for call in 1..=2 {
        let (r, err) = srv.call("find_definition", r#"{"symbol":"edited_sym"}"#);
        assert!(!err, "uncommitted call {call}: {}", json::to_string(&r));
        assert!(
            get(&r, "index_behind").is_some(),
            "uncommitted call {call} dropped index_behind: {}",
            json::to_string(&r)
        );
        assert_eq!(ifield(&r, "count"), 0, "unsaved edited_sym leaked");
        assert_eq!(sfield(&r, "analysed_at"), orig_at, "analysed_at mutated");
    }

    // (b) Commit adding new_sym and deleting gone_sym, still blocked.
    fs::remove_file(repo.0.join("src/gone.rs")).unwrap();
    repo.write("src/new.rs", "pub fn new_sym() -> u32 { 4 }\n");
    git(&repo.0, &["add", "-A"]);
    git(&repo.0, &["commit", "-q", "-m", "c2"]);

    let (r_new, _) = srv.call("find_definition", r#"{"symbol":"new_sym"}"#);
    assert_eq!(ifield(&r_new, "behind_commits"), 1);
    assert_eq!(ifield(&r_new, "count"), 0, "unsaved new_sym leaked");
    assert_eq!(sfield(&r_new, "analysed_at"), orig_at);

    let (r_gone, _) = srv.call("find_definition", r#"{"symbol":"gone_sym"}"#);
    assert_eq!(ifield(&r_gone, "behind_commits"), 1);
    assert_eq!(ifield(&r_gone, "count"), 1, "gone_sym dropped from memory");
    assert_eq!(sfield(&r_gone, "analysed_at"), orig_at);

    let _ = fs::remove_dir_all(&blocker);
}

#[test]
fn cli_doctor_storage_dir_agrees_with_ready_and_auto_build() {
    let repo = TempDir::new("doc-flag");
    let store = TempDir::new("doc-flag-store");
    init_git(&repo.0);
    repo.write("src/lib.rs", "pub fn doc_flag_sym() -> u32 { 1 }\n");
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let store_s = store.0.display().to_string();
    let doc = cli_json(&repo.0, &["doctor", "--storage-dir", &store_s]);
    let text = json::to_string(&doc);
    assert!(text.contains("the first lookup builds it"), "{text}");
    assert!(text.contains("the first lookup builds the index"), "{text}");
}
