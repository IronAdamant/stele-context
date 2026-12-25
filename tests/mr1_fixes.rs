//! Meta-Adversarial Review #1 regression tests for stele-context (MR1-5, MR1-7, MR1-28).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use stele_context::json::{self, Value, MAX_JSON_DEPTH};

const STELE: &str = env!("CARGO_BIN_EXE_stele-context");
const STELE_MCP: &str = env!("CARGO_BIN_EXE_stele-context-mcp");

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("stele-mr1-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::write(root.join("gitconfig"), "").unwrap();
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn init_repo(&self) -> PathBuf {
        let repo = self.repo();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args([
                    "-c",
                    "user.name=Stele MR1",
                    "-c",
                    "user.email=mr1@example.com",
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
        };
        git(&["init", "-q", "-b", "main"]);
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/lib.rs"), "pub fn anchor() -> i32 { 1 }\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);
        repo
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, val)| val),
        _ => None,
    }
}

fn error_code(v: &Value) -> Option<i64> {
    match field(v, "error").and_then(|e| field(e, "code")) {
        Some(Value::Int(code)) => Some(*code),
        _ => None,
    }
}

fn mcp_exchange(cwd: &Path, chunks: &[&[u8]]) -> (std::process::Output, Vec<Value>) {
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
        for chunk in chunks {
            stdin.write_all(chunk).unwrap();
        }
    }
    let out = child.wait_with_output().expect("wait stele-context-mcp");
    let lines = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap_or_else(|e| panic!("bad JSON reply '{l}': {e:?}")))
        .collect();
    (out, lines)
}

#[test]
fn mr1_5_json_depth_limit_blocks_stack_overflow_in_parser_and_mcp() {
    let deep_arr = "[".repeat(20_000);
    let err_arr = json::parse(&deep_arr).unwrap_err();
    assert!(
        err_arr.message.contains("depth"),
        "expected depth error, got: {err_arr:?}"
    );

    let deep_obj = "{\"a\":".repeat(20_000);
    let err_obj = json::parse(&deep_obj).unwrap_err();
    assert!(
        err_obj.message.contains("depth"),
        "expected depth error, got: {err_obj:?}"
    );

    let ok_128 = format!(
        "{}{}",
        "[".repeat(MAX_JSON_DEPTH),
        "]".repeat(MAX_JSON_DEPTH)
    );
    assert!(json::parse(&ok_128).is_ok(), "depth 128 must succeed");

    let fail_129 = format!(
        "{}{}",
        "[".repeat(MAX_JSON_DEPTH + 1),
        "]".repeat(MAX_JSON_DEPTH + 1)
    );
    assert!(json::parse(&fail_129).is_err(), "depth 129 must fail");

    let fx = Scratch::new("mr1-5-mcp");
    let deep_arr_line = format!("{deep_arr}\n");
    let deep_obj_line = format!("{deep_obj}\n");
    let ping = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n";
    let (out, replies) = mcp_exchange(
        &fx.root,
        &[
            deep_arr_line.as_bytes(),
            deep_obj_line.as_bytes(),
            ping.as_bytes(),
        ],
    );
    assert!(
        out.status.success(),
        "MCP server crashed on deep JSON: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(replies.len(), 3, "replies={replies:?}");
    assert_eq!(error_code(&replies[0]), Some(-32700));
    assert_eq!(error_code(&replies[1]), Some(-32700));
    assert_eq!(field(&replies[2], "id"), Some(&Value::Int(7)));
    assert!(field(&replies[2], "result").is_some());
}

#[test]
fn mr1_7_mcp_enforces_line_cap_and_rejects_non_object_json_with_32600() {
    let fx = Scratch::new("mr1-7");
    let huge_with_nl = format!("{}\n", "x".repeat(5 * 1024 * 1024));
    let ping = "{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"ping\"}\n";
    let (out, replies) = mcp_exchange(
        &fx.root,
        &[
            huge_with_nl.as_bytes(),
            b"[1,2,3]\n",
            b"42\n",
            b"\"hello\"\n",
            b"null\n",
            ping.as_bytes(),
        ],
    );
    assert!(
        out.status.success(),
        "MCP crashed on oversized/non-object input: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(replies.len(), 6, "replies={replies:?}");
    for (idx, reply) in replies.iter().enumerate().take(5) {
        assert_eq!(
            error_code(reply),
            Some(-32600),
            "reply[{idx}] must be -32600: {reply:?}"
        );
    }
    assert_eq!(field(&replies[5], "id"), Some(&Value::Int(10)));
    assert!(field(&replies[5], "result").is_some());

    // Also test oversized input without trailing newline (EOF drain without OOM).
    let huge_no_nl = vec![b'a'; 5 * 1024 * 1024];
    let (eof_out, eof_replies) = mcp_exchange(&fx.root, &[&huge_no_nl]);
    assert!(eof_out.status.success());
    assert_eq!(eof_replies.len(), 1, "eof_replies={eof_replies:?}");
    assert_eq!(error_code(&eof_replies[0]), Some(-32600));
}

#[test]
fn mr1_28_warm_background_and_max_wait_ms_run_cleanly() {
    let fx = Scratch::new("mr1-28");
    let repo = fx.init_repo();
    let repo_str = repo.to_string_lossy().into_owned();

    // Huge --wait-ms must clamp cleanly without Instant overflow panic.
    let wait_out = Command::new(STELE)
        .args([
            "warm",
            "--project-root",
            &repo_str,
            "--wait-ms",
            "18446744073709551615",
        ])
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .env("GIT_CONFIG_GLOBAL", fx.root.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(&fx.root)
        .stdin(Stdio::null())
        .output()
        .expect("run stele warm --wait-ms u64::MAX");
    assert!(
        wait_out.status.success(),
        "warm --wait-ms u64::MAX failed: {} {}",
        String::from_utf8_lossy(&wait_out.stdout),
        String::from_utf8_lossy(&wait_out.stderr)
    );

    // Background warm returns cleanly without ConPTY errors; wait for job completion before Drop.
    let fx_bg = Scratch::new("mr1-28-bg");
    let bg_repo = fx_bg.init_repo();
    let bg_repo_str = bg_repo.to_string_lossy().into_owned();
    let started = Instant::now();
    let bg_out = Command::new(STELE)
        .args(["warm", "--project-root", &bg_repo_str, "--background"])
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .env("GIT_CONFIG_GLOBAL", fx_bg.root.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(&fx_bg.root)
        .stdin(Stdio::null())
        .output()
        .expect("run stele warm --background");
    assert!(
        bg_out.status.success(),
        "warm --background failed: {} {}",
        String::from_utf8_lossy(&bg_out.stdout),
        String::from_utf8_lossy(&bg_out.stderr)
    );
    let stderr = String::from_utf8_lossy(&bg_out.stderr);
    assert!(
        !stderr.contains("0x800700e8"),
        "unexpected ConPTY error in stderr: {stderr}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "warm --background unexpectedly blocked"
    );

    // Wait for background warm worker to finish populating snapshot and release store before drop.
    let deadline = Instant::now() + Duration::from_secs(15);
    let snap = bg_repo.join(".stele-context/store/snapshot.json");
    let job = bg_repo.join(".stele-context/store/job.json");
    while Instant::now() < deadline {
        if snap.is_file() && !job.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
}
