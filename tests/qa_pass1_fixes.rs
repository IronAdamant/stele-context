//! Pass #1 Adversarial QA regression suite for stele-context (defects S1-S6).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use stele_context::json::{self, Value};

const STELE: &str = env!("CARGO_BIN_EXE_stele-context");
const STELE_MCP: &str = env!("CARGO_BIN_EXE_stele-context-mcp");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("stele-qa1-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::write(root.join("gitconfig"), "").unwrap();
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.repo().join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Stele QA",
                "-c",
                "user.email=qa@example.com",
                "-c",
                "core.autocrlf=false",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn init_repo(&self, lib_rs: &str) -> PathBuf {
        let repo = self.repo();
        self.git_in(&repo, &["init", "-q", "-b", "main"]);
        self.write("src/lib.rs", lib_rs);
        self.git_in(&repo, &["add", "-A"]);
        self.git_in(&repo, &["commit", "-q", "-m", "init"]);
        repo
    }

    fn stele_in(&self, cwd: &Path, args: &[&str]) -> std::process::Output {
        Command::new(STELE)
            .args(args)
            .env_remove("STELE_CONTEXT_STORAGE_DIR")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
            .expect("run stele-context")
    }

    fn stele_json(&self, cwd: &Path, args: &[&str]) -> (bool, Value) {
        let out = self.stele_in(cwd, args);
        let val = json::parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
        (out.status.success(), val)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(windows)]
        for sub in [("src", "escape_junc"), ("src", "loop_back")] {
            let p = self.repo().join(sub.0).join(sub.1);
            if p.exists() || fs::symlink_metadata(&p).is_ok() {
                let _ = Command::new("cmd").args(["/C", "rmdir"]).arg(&p).status();
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn create_dir_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, val)| val),
        _ => None,
    }
}

fn as_str(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s.as_str()),
        _ => None,
    }
}

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn mcp_tool_req(id: i64, name: &str, args: Vec<(&str, Value)>) -> String {
    json::to_string(&Value::object(vec![
        ("jsonrpc", Value::string("2.0")),
        ("id", Value::Int(id)),
        ("method", Value::string("tools/call")),
        (
            "params",
            Value::object(vec![
                ("name", Value::string(name)),
                ("arguments", Value::object(args)),
            ]),
        ),
    ])) + "\n"
}

fn mcp_text(resp: &Value) -> &str {
    let raw = field(resp, "result")
        .and_then(|r| field(r, "content"))
        .and_then(|c| match c {
            Value::Array(a) => a.first(),
            _ => None,
        })
        .and_then(|i| field(i, "text"))
        .and_then(as_str)
        .unwrap_or("");
    raw.strip_prefix("<stored-data>\n")
        .and_then(|s| s.strip_suffix("\n</stored-data>"))
        .unwrap_or(raw)
}

fn mcp_is_err(resp: &Value) -> bool {
    field(resp, "result")
        .and_then(|r| field(r, "isError"))
        .and_then(as_bool)
        .unwrap_or(false)
}

fn mcp_call_lines(cwd: &Path, payloads: &[&[u8]]) -> (std::process::Output, Vec<Value>) {
    let mut child = Command::new(STELE_MCP)
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stele-context-mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for p in payloads {
            stdin.write_all(p).unwrap();
        }
    }
    let out = child.wait_with_output().expect("wait stele-context-mcp");
    let parsed = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap_or_else(|e| panic!("bad JSON '{l}': {e:?}")))
        .collect();
    (out, parsed)
}

#[test]
fn s1_blocks_path_traversal_and_junction_escape_in_cli_and_mcp() {
    let fx = Fixture::new("s1-escape");
    let repo = fx.init_repo("pub fn safe_inside_fn() -> i32 { 1 }\n");

    fs::write(
        fx.root.join("top_secret.rs"),
        "pub fn secret_sibling_fn() { let _ = \"TOP_SECRET_EXFIL\"; }\n",
    )
    .unwrap();
    let outside = fx.root.join("outside_dir");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("leak.rs"),
        "pub fn leaked_via_junction() -> i32 { 99 }\n",
    )
    .unwrap();
    assert!(create_dir_link(
        &repo.join("src").join("escape_junc"),
        &outside
    ));
    assert!(create_dir_link(
        &repo.join("src").join("loop_back"),
        &repo.join("src")
    ));

    assert!(fx.stele_in(&repo, &["--warm"]).status.success());
    assert!(!fx
        .stele_in(&repo, &["index", "src/escape_junc"])
        .status
        .success());
    assert!(!fx
        .stele_in(&repo, &["index", "../top_secret.rs"])
        .status
        .success());

    assert!(fx.stele_in(&repo, &["index", "src"]).status.success());
    let (_, leak_val) = fx.stele_json(&repo, &["find-definition", "leaked_via_junction"]);
    assert_eq!(
        field(&leak_val, "result")
            .and_then(|r| field(r, "count"))
            .and_then(as_i64),
        Some(0),
        "junction file leaked into index: {leak_val:?}"
    );

    let repo_str = repo.to_string_lossy().into_owned();
    let req1 = mcp_tool_req(
        1,
        "get_context",
        vec![
            ("project_root", Value::string(&repo_str)),
            (
                "document_paths",
                Value::Array(vec![Value::string("../top_secret.rs")]),
            ),
        ],
    );
    let req2 = mcp_tool_req(
        2,
        "get_context",
        vec![
            ("project_root", Value::string(&repo_str)),
            (
                "document_paths",
                Value::Array(vec![Value::string("src/escape_junc/leak.rs")]),
            ),
        ],
    );
    let (mcp_out, replies) = mcp_call_lines(&fx.root, &[req1.as_bytes(), req2.as_bytes()]);
    assert!(mcp_out.status.success());
    assert_eq!(replies.len(), 2);
    for r in &replies {
        assert!(mcp_is_err(r), "traversal get_context must error: {r:?}");
        let raw = json::to_string(r);
        assert!(
            !raw.contains("TOP_SECRET_EXFIL") && !raw.contains("leaked_via_junction"),
            "plaintext leaked out of repo: {raw}"
        );
    }
}

#[test]
fn s2_rust_lexer_char_pair_craw_and_line_continuation_precision() {
    let fx = Fixture::new("s2-lexer");
    let src = concat!(
        "pub fn char_pair_test() -> (char, char) {\n",
        "    let pair = ('\\'','\"');\n",
        "    let fake_raw = r###\"pub fn fake_in_raw_str() {}\"###;\n",
        "    let fake_craw = cr###\"hello \" pub fn fake_after_inner_quote_in_craw() {} \"###;\n",
        "    let lc = \"hello \\\nworld \\\nagain\";\n",
        "    let _ = (fake_raw, fake_craw, lc);\n    pair\n}\n\n",
        "pub fn after_char_pair_real_fn() -> u32 { 1 }\n\n",
        "#[cfg(windows)]\npub fn win_after_lc() -> u32 { 2 }\n",
    );
    let repo = fx.init_repo(src);
    assert!(fx.stele_in(&repo, &["--warm"]).status.success());

    let count_of = |args: &[&str]| -> i64 {
        let (ok, val) = fx.stele_json(&repo, args);
        assert!(ok);
        field(&val, "result")
            .and_then(|r| field(r, "count"))
            .and_then(as_i64)
            .unwrap_or(-1)
    };
    assert_eq!(count_of(&["find-definition", "fake_in_raw_str"]), 0);
    assert_eq!(
        count_of(&["find-definition", "fake_after_inner_quote_in_craw"]),
        0
    );
    assert_eq!(count_of(&["find-definition", "after_char_pair_real_fn"]), 1);
    assert_eq!(
        count_of(&["find-definition", "win_after_lc", "--cfg-gate", "windows"]),
        1
    );
}

#[test]
fn s3_diff_constants_blocks_device_paths_and_handles_semicolon_raw_str_div_octal() {
    let fx = Fixture::new("s3-diff");
    let ref_h = fx.root.join("ref.h");
    let target_rs = fx.root.join("target.rs");
    fs::write(&ref_h, "#define SEMI \";\"\n#define HALF (1024 / 2)\n#define OCT 010\nenum Code { CODE_OK = 1 };\n").unwrap();
    fs::write(&target_rs, concat!(
        "pub const SEMI: &str = \";\";\npub const HALF: usize = 512;\npub const OCT: u32 = 8;\n",
        "pub const DOC: &str = r#\"\nenum FakeEnum { FakeVar = 1 }\n\"#;\npub enum Code { CodeOk = 1 }\n",
    )).unwrap();

    let target_s = target_rs.to_string_lossy().into_owned();
    let start = Instant::now();
    for dev in [r"\\?\CON", r"\\.\CON", "CON", "NUL"] {
        let out = fx.stele_in(
            &fx.root,
            &[
                "diff-constants",
                "--ref",
                dev,
                "--target",
                &target_s,
                "--json",
            ],
        );
        assert!(!out.status.success(), "device path {dev} must be rejected");
    }
    assert!(start.elapsed().as_secs() < 5, "device path guard hung");

    let (_, report) = fx.stele_json(
        &fx.root,
        &[
            "diff-constants",
            "--ref",
            &ref_h.to_string_lossy(),
            "--target",
            &target_s,
            "--json",
        ],
    );
    assert_eq!(field(&report, "matched_count").and_then(as_i64), Some(4));
    assert_eq!(
        field(&report, "value_mismatches").and_then(|v| match v {
            Value::Array(a) => Some(a.len()),
            _ => None,
        }),
        Some(0),
        "false drift in report: {report:?}"
    );
    let extras = match field(&report, "extra_in_target") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|e| field(e, "name").and_then(as_str))
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    assert!(!extras.contains(&"FakeVar"), "raw string leaked FakeVar");
    assert_eq!(extras, vec!["DOC"]);
}

#[test]
fn s4_corrupt_snapshot_reported_as_error_everywhere_and_healed_by_warm() {
    let fx = Fixture::new("s4-corrupt");
    let repo = fx.init_repo("pub fn heal_me_symbol() -> i32 { 7 }\n");
    assert!(fx.stele_in(&repo, &["--warm"]).status.success());

    let store_dir = repo.join(".stele-context").join("store");
    fs::write(
        store_dir.join("snapshot.json"),
        r#"{"version":1,"seq":1,"documents":[{"path":"src/lib.rs""#,
    )
    .unwrap();

    // 1. ready --json WITH summary.json intact -> ERROR / ready=false.
    let (_, r1) = fx.stele_json(&repo, &["ready", "--json"]);
    assert_eq!(field(&r1, "health").and_then(as_str), Some("ERROR"));
    assert_eq!(field(&r1, "ready").and_then(as_bool), Some(false));

    // 2. CLI doctor AND MCP doctor BOTH report ERROR.
    let (_, cli_doc) = fx.stele_json(&repo, &["doctor"]);
    assert_eq!(
        field(&cli_doc, "result")
            .and_then(|r| field(r, "health"))
            .and_then(as_str),
        Some("ERROR")
    );
    let repo_str = repo.to_string_lossy().into_owned();
    let doc_req = mcp_tool_req(
        1,
        "doctor",
        vec![("project_root", Value::string(&repo_str))],
    );
    let (_, doc_resp) = mcp_call_lines(&fx.root, &[doc_req.as_bytes()]);
    let mcp_doc = json::parse(mcp_text(&doc_resp[0])).unwrap();
    assert_eq!(field(&mcp_doc, "health").and_then(as_str), Some("ERROR"));

    // 3. ready --json AFTER deleting summary.json -> still ERROR / ready=false.
    let _ = fs::remove_file(store_dir.join("summary.json"));
    let (_, r2) = fx.stele_json(&repo, &["ready", "--json"]);
    assert_eq!(field(&r2, "health").and_then(as_str), Some("ERROR"));
    assert_eq!(field(&r2, "ready").and_then(as_bool), Some(false));

    // 4. --warm without --force fails closed without wiping corrupt snapshot;
    //    --warm --force heals into READY with real documents & symbols restored.
    assert!(
        !fx.stele_in(&repo, &["--warm"]).status.success(),
        "warm without --force must refuse overwriting corrupt snapshot"
    );
    let (heal_ok, heal_val) = fx.stele_json(&repo, &["--warm", "--force"]);
    assert!(heal_ok);
    assert_eq!(
        field(&heal_val, "result")
            .and_then(|r| field(r, "health"))
            .and_then(as_str),
        Some("READY")
    );
    let (_, find) = fx.stele_json(&repo, &["find-definition", "heal_me_symbol"]);
    assert_eq!(
        field(&find, "result")
            .and_then(|r| field(r, "count"))
            .and_then(as_i64),
        Some(1)
    );
}

#[test]
fn s5_and_s6_dynamic_mcp_worktree_routing_and_invalid_utf8_survival() {
    let fx = Fixture::new("s5-s6");
    let repo = fx.init_repo("pub fn main_only_fn() -> i32 { 1 }\n");
    assert!(fx.stele_in(&repo, &["--warm"]).status.success());

    let wt = fx.root.join("linked_wt");
    let wt_str = wt.to_string_lossy().into_owned();
    fx.git_in(&repo, &["worktree", "add", "-q", "-b", "wt-feat", &wt_str]);
    fs::write(
        wt.join("src").join("wt_only.rs"),
        "pub fn wt_only_fn() -> i32 { 42 }\n",
    )
    .unwrap();

    let start_cwd = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| fx.root.clone());

    let doc_req = mcp_tool_req(1, "doctor", vec![("project_root", Value::string(&wt_str))]);
    let def_req = mcp_tool_req(
        2,
        "find_definition",
        vec![
            ("project_root", Value::string(&wt_str)),
            ("symbol", Value::string("wt_only_fn")),
        ],
    );
    let ping_req = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n";

    let (out, replies) = mcp_call_lines(
        &start_cwd,
        &[
            b"\xff\xfe\xfd\n",
            doc_req.as_bytes(),
            def_req.as_bytes(),
            ping_req.as_bytes(),
        ],
    );
    assert!(out.status.success(), "stele-context-mcp exited non-zero");
    assert_eq!(replies.len(), 4, "expected 4 JSON-RPC replies: {replies:?}");

    // S6: invalid UTF-8 -> -32700 parse error.
    assert_eq!(
        field(&replies[0], "error")
            .and_then(|e| field(e, "code"))
            .and_then(as_i64),
        Some(-32700)
    );

    // S5: worktree doctor reports READY without creating .stele-context in worktree.
    let doc_json = json::parse(mcp_text(&replies[1])).unwrap();
    assert_eq!(field(&doc_json, "health").and_then(as_str), Some("READY"));
    assert!(!wt.join(".stele-context").exists());

    // S5: worktree find_definition finds wt_only_fn cleanly.
    assert!(
        !mcp_is_err(&replies[2]),
        "find_definition errored: {:?}",
        replies[2]
    );
    let def_json = json::parse(mcp_text(&replies[2])).unwrap();
    assert_eq!(field(&def_json, "count").and_then(as_i64), Some(1));
    assert!(mcp_text(&replies[2]).contains("wt_only_fn"));

    // S6: subsequent ping succeeded.
    assert_eq!(field(&replies[3], "id").and_then(as_i64), Some(3));
    assert!(field(&replies[3], "result").is_some());
}
