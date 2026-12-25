//! End-to-end verification tests for Rust-native symbol precision
//! (definitions vs trait/inherent impls, comment/string immunity,
//! `#[cfg(test)]` & platform `#[cfg(...)]` gates), warm query latency,
//! and Idea 1.6 `diff-constants`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};
use stele_context::json::{self, Value};

const BINARY: &str = env!("CARGO_BIN_EXE_stele-context");

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "stele-v29-rust-{tag}-{}-{}-{}",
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
    fn start(cwd: &Path) -> Self {
        let mut child = Command::new(BINARY)
            .current_dir(cwd)
            .arg("serve-mcp")
            .env("STELE_MCP_MODE", "lite")
            .env_remove("STELE_TOOLS")
            .env_remove("STELE_DISABLE")
            .env_remove("STELE_CONTEXT_STORAGE_DIR")
            .env_remove("STELE_WORKTREE_ROOT")
            .env_remove("STELE_FIRST_INDEX_WAIT_SECONDS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn serve-mcp");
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
        (json::parse(body).unwrap_or(Value::Null), is_err)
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
fn p2_rust_native_precision_and_warm_query_speed() {
    let repo = TempDir::new("rust-precision");
    init_git(&repo.0);
    repo.write(
        "src/widget.rs",
        r##"// pub fn ghost_comment_fn() {}
/* pub struct GhostBlockStruct; */
pub const GHOST_STR: &str = "pub fn ghost_string_fn() {}";
pub const RAW_GHOST: &str = r#"pub enum GhostRawEnum { A }"#;

pub trait Renderable {
    fn render(&self) -> u32;
}

pub struct Widget {
    pub width: u32,
}

impl Widget {
    pub fn draw(&self) -> u32 {
        self.width
    }
}

impl Renderable for Widget {
    fn render(&self) -> u32 {
        self.draw()
    }
}

#[cfg(windows)]
pub fn platform_dispatch(w: &Widget) -> u32 {
    w.draw()
}

#[cfg(not(windows))]
pub fn platform_dispatch(w: &Widget) -> u32 {
    w.render()
}

#[cfg(target_os = "linux")]
pub fn linux_helper(w: &Widget) -> u32 {
    w.draw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_widget_draw() {
        let w = Widget { width: 42 };
        assert_eq!(w.draw(), 42);
    }
}
"##,
    );
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let mut srv = Mcp::start(&repo.0);
    let (_, idx_err) = srv.call("index", r#"{"paths":["src"]}"#);
    assert!(!idx_err);

    for ghost in [
        "ghost_comment_fn",
        "GhostBlockStruct",
        "ghost_string_fn",
        "GhostRawEnum",
    ] {
        let (def, _) = srv.call("find_definition", &format!(r#"{{"symbol":"{ghost}"}}"#));
        assert_eq!(
            ifield(&def, "count"),
            0,
            "ghost {ghost} leaked into defs: {def:?}"
        );
    }

    let (w_def, _) = srv.call("find_definition", r#"{"symbol":"Widget"}"#);
    assert_eq!(ifield(&w_def, "count"), 1, "{w_def:?}");
    assert_eq!(
        sfield(&arr(&w_def, "definitions")[0], "item_kind"),
        "struct"
    );

    let (w_trait_impls, _) = srv.call(
        "find_references",
        r#"{"symbol":"Widget","kind_filter":"trait_impl","verbose":true}"#,
    );
    assert!(
        arr(&w_trait_impls, "references")
            .iter()
            .any(|r| sfield(r, "kind") == "trait_impl"
                && sfield(r, "impl_target") == "Renderable for Widget"),
        "{w_trait_impls:?}"
    );

    let (w_inh_impls, _) = srv.call(
        "find_references",
        r#"{"symbol":"Widget","kind_filter":"inherent_impl","verbose":true}"#,
    );
    assert!(
        arr(&w_inh_impls, "references")
            .iter()
            .any(|r| sfield(r, "kind") == "inherent_impl"),
        "{w_inh_impls:?}"
    );

    let (draw_all, _) = srv.call("find_references", r#"{"symbol":"draw","verbose":true}"#);
    assert!(
        arr(&draw_all, "references")
            .iter()
            .any(|r| get(r, "cfg_test") == Some(&Value::Bool(true))),
        "expected cfg_test:true on test caller: {draw_all:?}"
    );
    let (draw_prod, _) = srv.call(
        "find_references",
        r#"{"symbol":"draw","include_tests":false,"verbose":true}"#,
    );
    assert!(
        arr(&draw_prod, "references")
            .iter()
            .all(|r| get(r, "cfg_test") != Some(&Value::Bool(true))),
        "include_tests:false must exclude cfg_test rows: {draw_prod:?}"
    );
    assert!(ifield(&draw_prod, "filtered_test_rows") >= 1);

    let (win_defs, _) = srv.call(
        "find_definition",
        r#"{"symbol":"platform_dispatch","cfg_gate":"windows"}"#,
    );
    assert_eq!(ifield(&win_defs, "count"), 1, "{win_defs:?}");
    let (non_win_defs, _) = srv.call(
        "find_definition",
        r#"{"symbol":"platform_dispatch","cfg_gate":"not(windows)"}"#,
    );
    assert_eq!(ifield(&non_win_defs, "count"), 1, "{non_win_defs:?}");
    assert_ne!(
        ifield(&arr(&win_defs, "definitions")[0], "line_number"),
        ifield(&arr(&non_win_defs, "definitions")[0], "line_number")
    );
    let (unix_defs, _) = srv.call(
        "find_definition",
        r#"{"symbol":"linux_helper","cfg_gate":"unix"}"#,
    );
    assert_eq!(ifield(&unix_defs, "count"), 1, "{unix_defs:?}");

    let start = Instant::now();
    for _ in 0..20 {
        let (r, err) = srv.call("find_definition", r#"{"symbol":"Widget"}"#);
        assert!(!err && ifield(&r, "count") == 1);
    }
    let avg_ms = start.elapsed().as_millis() / 20;
    assert!(
        avg_ms < 200,
        "warm query avg was {avg_ms} ms (target <200 ms)"
    );
}

#[test]
fn idea16_cli_diff_constants_detects_match_and_drift() {
    let dir = TempDir::new("diff-const");
    dir.write(
        "ref.h",
        "#define MAX_FRAME 4096\n#define ERR_TIMEOUT 0x04\nenum Mode { MODE_FAST = 0, MODE_SAFE = 1 };\n",
    );
    dir.write(
        "match.rs",
        "pub const MAX_FRAME: usize = 4_096;\npub const ERR_TIMEOUT: u8 = 4;\npub enum Mode { ModeFast = 0, ModeSafe = 1 }\n",
    );
    dir.write(
        "drift.rs",
        "pub const MAX_FRAME: usize = 4_095;\npub enum Mode { ModeFast = 0, ModeSafe = 1 }\n",
    );

    let ref_s = dir.0.join("ref.h").display().to_string();
    let match_s = dir.0.join("match.rs").display().to_string();
    let drift_s = dir.0.join("drift.rs").display().to_string();

    let (code_ok, val_ok, raw_ok) = cli(
        &dir.0,
        &[
            "diff-constants",
            "--ref",
            &ref_s,
            "--target",
            &match_s,
            "--json",
        ],
    );
    assert_eq!(code_ok, 0, "{raw_ok}");
    assert_eq!(sfield(&val_ok, "status"), "match");
    assert_eq!(ifield(&val_ok, "matched_count"), 4);

    let (code_bad, val_bad, raw_bad) = cli(
        &dir.0,
        &[
            "diff-constants",
            "--ref",
            &ref_s,
            "--target",
            &drift_s,
            "--json",
        ],
    );
    assert_ne!(code_bad, 0, "drift must exit non-zero: {raw_bad}");
    assert_eq!(sfield(&val_bad, "status"), "drift");
    assert_eq!(arr(&val_bad, "value_mismatches").len(), 1);
    assert_eq!(arr(&val_bad, "missing_in_target").len(), 1);
}

#[test]
fn char_literals_and_multichunk_rebuild_symbols_preserve_cfg_and_constants() {
    // 1. `diff-constants` with `'"'` and `'\''` char literals preceding constants.
    let dir = TempDir::new("char-const");
    dir.write(
        "ref.h",
        "static const char Q = '\"';\nstatic const char S = '\\'';\n#define AFTER_QUOTES 77\n",
    );
    dir.write(
        "target.rs",
        "pub const Q: char = '\"';\npub const S: char = '\\'';\npub fn quotes() -> u8 { b'\"' }\npub const AFTER_QUOTES: u32 = 77;\n",
    );
    let ref_s = dir.0.join("ref.h").display().to_string();
    let tgt_s = dir.0.join("target.rs").display().to_string();
    let (code, val, raw) = cli(
        &dir.0,
        &[
            "diff-constants",
            "--ref",
            &ref_s,
            "--target",
            &tgt_s,
            "--json",
        ],
    );
    assert_eq!(code, 0, "char literals corrupted diff-constants: {raw}");
    assert_eq!(sfield(&val, "status"), "match");
    assert_eq!(ifield(&val, "matched_count"), 3);

    // 2. Multi-chunk Rust file: `rebuild_symbols` preserves file-level `#[cfg(test)]` & `#[cfg(windows)]`.
    let repo = TempDir::new("multichunk-rebuild");
    init_git(&repo.0);
    repo.write(
        ".stele-context.toml",
        "chunk_size = 80\nmax_chunk_size = 160\n",
    );
    let mut big = String::from(
        "pub fn top_quotes() -> (char, char) { ('\"', '\\'') }\n#[cfg(windows)]\npub mod win_scope {\n",
    );
    for i in 0..30 {
        big.push_str(&format!(
            "pub fn win_pad_{i:02}(alpha_{i}: u32) -> u32 {{ alpha_{i}.wrapping_add({i} * 17 + 3) }}\n"
        ));
    }
    big.push_str("pub fn deep_win_fn() -> u32 { 42 }\n}\n#[cfg(test)]\nmod deep_tests {\n");
    for i in 0..30 {
        big.push_str(&format!(
            "fn test_pad_{i:02}(beta_{i}: u32) -> u32 {{ beta_{i}.wrapping_mul({i} + 5) }}\n"
        ));
    }
    big.push_str("pub fn deep_test_fn() -> u32 { 99 }\n}\n");
    repo.write("src/big.rs", &big);
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);

    let (idx_c, idx_v, idx_r) = cli(&repo.0, &["index", "src"]);
    assert_eq!(idx_c, 0, "{idx_r}");
    let chunk_count = ifield(get(&idx_v, "result").expect("result"), "total_chunks");
    assert!(
        chunk_count >= 3,
        "expected multi-chunk Rust file, got {chunk_count}: {idx_r}"
    );
    let mut eng =
        stele_context::engine::Engine::open_at(repo.0.clone(), repo.0.join(".stele-context"))
            .unwrap();
    eng.rebuild_symbols().unwrap();
    drop(eng);

    let mut srv = Mcp::start(&repo.0);
    let (win_def, win_err) = srv.call(
        "find_definition",
        r#"{"symbol":"deep_win_fn","cfg_gate":"windows"}"#,
    );
    assert!(!win_err, "{win_def:?}");
    assert_eq!(
        ifield(&win_def, "count"),
        1,
        "rebuild_symbols lost windows gate on later chunk: {win_def:?}"
    );
    let (test_excl, excl_err) = srv.call(
        "find_definition",
        r#"{"symbol":"deep_test_fn","include_tests":false}"#,
    );
    assert!(!excl_err, "{test_excl:?}");
    assert_eq!(
        ifield(&test_excl, "count"),
        0,
        "rebuild_symbols lost cfg_test on later chunk: {test_excl:?}"
    );
    let (test_incl, incl_err) = srv.call(
        "find_definition",
        r#"{"symbol":"deep_test_fn","include_tests":true}"#,
    );
    assert!(!incl_err, "{test_incl:?}");
    assert_eq!(ifield(&test_incl, "count"), 1, "{test_incl:?}");
    assert_eq!(
        get(&arr(&test_incl, "definitions")[0], "cfg_test"),
        Some(&Value::Bool(true)),
        "expected cfg_test:true after rebuild_symbols: {test_incl:?}"
    );
}
