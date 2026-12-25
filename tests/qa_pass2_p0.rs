//! Pass #2 Adversarial QA P0 regression suite (`SC-P2-1`..`SC-P2-5`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use stele_context::json::{self, Value};

const STELE: &str = env!("CARGO_BIN_EXE_stele-context");
const STELE_MCP: &str = env!("CARGO_BIN_EXE_stele-context-mcp");

struct Scratch {
    root: PathBuf,
    junctions: Vec<PathBuf>,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("stele-p2-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::write(root.join("gitconfig"), "").unwrap();
        Self {
            root,
            junctions: Vec::new(),
        }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.repo().join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
    }

    fn git_in(&self, dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Stele P2",
                "-c",
                "user.email=p2@example.com",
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
    }

    fn init_repo(&self, lib_rs: &str) -> PathBuf {
        let repo = self.repo();
        self.git_in(&repo, &["init", "-q", "-b", "main"]);
        self.write("src/lib.rs", lib_rs);
        self.git_in(&repo, &["add", "-A"]);
        self.git_in(&repo, &["commit", "-q", "-m", "init"]);
        repo
    }

    fn link_dir(&mut self, link: PathBuf, target: &Path) -> bool {
        let ok = {
            #[cfg(windows)]
            {
                Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link)
                    .arg(target)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            }
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, &link).is_ok()
            }
        };
        if ok {
            self.junctions.push(link);
        }
        ok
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
}

impl Drop for Scratch {
    fn drop(&mut self) {
        #[cfg(windows)]
        for link in &self.junctions {
            if link.exists() || fs::symlink_metadata(link).is_ok() {
                let _ = Command::new("cmd").args(["/C", "rmdir"]).arg(link).status();
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, val)| val),
        _ => None,
    }
}

fn mcp_is_err(resp: &Value) -> bool {
    matches!(
        field(resp, "result").and_then(|r| field(r, "isError")),
        Some(Value::Bool(true))
    )
}

fn mcp_req(id: i64, name: &str, args: Vec<(&str, Value)>) -> String {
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

fn mcp_run(
    cwd: &Path,
    envs: &[(&str, &str)],
    lines: &[&[u8]],
) -> (std::process::Output, Vec<Value>) {
    let mut cmd = Command::new(STELE_MCP);
    cmd.env_remove("STELE_CONTEXT_STORAGE_DIR")
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn stele-context-mcp");
    {
        let stdin = child.stdin.as_mut().unwrap();
        for chunk in lines {
            stdin.write_all(chunk).unwrap();
        }
    }
    let out = child.wait_with_output().expect("wait stele-context-mcp");
    let replies = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| json::parse(l).unwrap_or_else(|e| panic!("bad JSON '{l}': {e:?}")))
        .collect();
    (out, replies)
}

/// Bit writer (LSB-first) for constructing adversarial deflate streams.
struct BitWriter {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_pos: 0,
        }
    }
    fn push_lsb(&mut self, val: u32, bits: u32) {
        for i in 0..bits {
            if self.bit_pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (val >> i) & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 1 << (self.bit_pos % 8);
            }
            self.bit_pos += 1;
        }
    }
    fn push_msb(&mut self, val: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.push_lsb((val >> i) & 1, 1);
        }
    }
}

#[test]
fn sc_p2_1_pdf_inflate_oob_and_bomb_return_none_without_panic() {
    // Fixed Huffman block: literal 'a' (code 0x30+97=0x91, 8 bits MSB),
    // length sym 257 (code 1, 7 bits MSB), invalid distance sym 30 (5 bits MSB = 30).
    let mut bw = BitWriter::new();
    bw.push_lsb(1, 1); // bfinal = 1
    bw.push_lsb(1, 2); // btype = 1 (fixed Huffman)
    bw.push_msb(0x30 + b'a' as u32, 8);
    bw.push_msb(1, 7); // symbol 257 -> length 3
    bw.push_msb(30, 5); // invalid distance symbol 30 (>= DIST_BASE.len())

    let make_pdf = |deflate: &[u8]| -> Vec<u8> {
        let mut zlib = vec![0x78, 0x9c];
        zlib.extend_from_slice(deflate);
        zlib.extend_from_slice(&[0, 0, 0, 0]);
        let mut pdf = b"%PDF-1.4\n1 0 obj\n<< /Filter /FlateDecode /Length ".to_vec();
        pdf.extend_from_slice(zlib.len().to_string().as_bytes());
        pdf.extend_from_slice(b" >>\nstream\n");
        pdf.extend_from_slice(&zlib);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
        pdf
    };

    let fx = Scratch::new("sc1");
    let repo = fx.init_repo("pub fn ok() {}\n");
    fs::write(repo.join("crash.pdf"), make_pdf(&bw.bytes)).unwrap();
    let out = fx.stele_in(&repo, &["index", "crash.pdf"]);
    assert!(
        out.status.success(),
        "crash.pdf panicked: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 20 MiB zlib decompression bomb embedded in bomb.pdf must terminate cleanly & stay capped.
    let mut bomb = BitWriter::new();
    bomb.push_lsb(1, 1);
    bomb.push_lsb(1, 2);
    bomb.push_msb(0x30 + b'A' as u32, 8);
    for _ in 0..82_000 {
        bomb.push_msb(0xC5, 8); // sym 285 -> length 258
        bomb.push_msb(0, 5); // dist sym 0 -> distance 1
    }
    bomb.push_msb(0, 7); // EOB 256
    fs::write(repo.join("bomb.pdf"), make_pdf(&bomb.bytes)).unwrap();
    let bomb_out = fx.stele_in(&repo, &["index", "bomb.pdf"]);
    assert!(
        bomb_out.status.success(),
        "bomb.pdf failed: {}",
        String::from_utf8_lossy(&bomb_out.stderr)
    );
}

#[test]
fn sc_p2_2_bounded_recursion_prevents_all_four_stack_overflows() {
    let fx = Scratch::new("sc2");
    let repo = fx.init_repo("pub fn normal_fn() -> i32 { 1 }\n");

    // (a) Deeply nested .stele-context.toml array -> clean fallback, no stack overflow.
    let deep_toml = format!("skip_dirs = {}{}\n", "[".repeat(20_000), "]".repeat(20_000));
    fs::write(repo.join(".stele-context.toml"), &deep_toml).unwrap();
    let r_cfg = fx.stele_in(&repo, &["ready", "--json"]);
    assert!(
        r_cfg.status.success(),
        "deep toml crashed: {:?}",
        r_cfg.status
    );
    let _ = fs::remove_file(repo.join(".stele-context.toml"));

    // (b) Deeply nested regex via MCP search_text -> clean error, no stack overflow.
    assert!(fx.stele_in(&repo, &["warm", "--json"]).status.success());
    let deep_re = format!("{}a{}", "(".repeat(20_000), ")".repeat(20_000));
    let req = mcp_req(
        1,
        "search_text",
        vec![
            ("pattern", Value::string(&deep_re)),
            ("regex", Value::Bool(true)),
        ],
    );
    let (mcp_out, replies) = mcp_run(&repo, &[], &[req.as_bytes()]);
    assert!(mcp_out.status.success(), "deep regex crashed MCP");
    assert_eq!(replies.len(), 1);
    assert!(mcp_is_err(&replies[0]), "deep regex should return error");

    // (c) Deeply nested #[cfg(all(...))] in deep.rs -> indexes cleanly.
    let deep_cfg = format!(
        "#[cfg({}windows{})]\npub fn deep_cfg_fn() {{}}\n",
        "all(".repeat(20_000),
        ")".repeat(20_000)
    );
    fs::write(repo.join("deep.rs"), &deep_cfg).unwrap();
    let r_deep = fx.stele_in(&repo, &["index", "deep.rs"]);
    assert!(
        r_deep.status.success(),
        "deep cfg crashed: {:?}",
        r_deep.status
    );

    // (d) Deeply nested unary `-` in diff-constants -> clean output, no stack overflow.
    let ref_h = fx.root.join("ref.h");
    let so_rs = fx.root.join("so.rs");
    fs::write(&ref_h, "#define X 1\n").unwrap();
    fs::write(
        &so_rs,
        format!("pub const X: i32 = {}1;\n", "-".repeat(20_000)),
    )
    .unwrap();
    let r_dc = fx.stele_in(
        &fx.root,
        &[
            "diff-constants",
            "--ref",
            &ref_h.to_string_lossy(),
            "--target",
            &so_rs.to_string_lossy(),
            "--json",
        ],
    );
    // Clean exit 0 or 1 (drift), NOT 0xC00000FD stack overflow.
    let code = r_dc.status.code().unwrap_or(-1);
    assert!(code == 0 || code == 1, "unexpected exit code: {code}");
}

#[test]
fn sc_p2_3_storage_dir_confined_and_kv_session_id_sanitized() {
    let mut fx = Scratch::new("sc3");
    let repo = fx.init_repo("pub fn kv_target() -> i32 { 7 }\n");
    let outside = fx.root.join("outside_store");
    fs::create_dir_all(&outside).unwrap();
    let junc = repo.join("junc_store");
    assert!(fx.link_dir(junc, &outside));

    let bad_dirs = [
        outside.to_string_lossy().replace('\\', "/"),
        ".sigillum".to_string(),
        ".git".to_string(),
        ".git.".to_string(),
        "CON".to_string(),
        "junc_store".to_string(),
        "../outside_store".to_string(),
        "bad_trail.".to_string(),
    ];
    for bad in &bad_dirs {
        fs::write(
            repo.join(".stele-context.toml"),
            format!("storage_dir = \"{bad}\"\n"),
        )
        .unwrap();
        let out = fx.stele_in(&repo, &["warm", "--json"]);
        assert!(
            !out.status.success(),
            "unsafe storage_dir '{bad}' must be rejected"
        );
    }
    assert!(!outside.join("store").exists(), "wrote outside repo!");
    assert!(!repo.join(".sigillum").exists(), "polluted .sigillum!");

    // Ancestor junction under --storage-dir into .sigillum must also fail before mkdir!
    fs::create_dir_all(repo.join(".sigillum")).unwrap();
    let junc_sig = repo.join("junc_sig");
    assert!(fx.link_dir(junc_sig.clone(), &repo.join(".sigillum")));
    let via_flag = junc_sig.join("newsub");
    let flag_out = fx.stele_in(
        &repo,
        &[
            "--storage-dir",
            &via_flag.to_string_lossy(),
            "warm",
            "--json",
        ],
    );
    assert!(
        !flag_out.status.success(),
        "--storage-dir ancestor junction into .sigillum must be refused"
    );
    assert!(
        !repo.join(".sigillum/newsub").exists(),
        "created directory inside .sigillum via ancestor junction!"
    );

    // Valid in-repo storage_dir works, then attack save_kv_state session_id.
    fs::write(repo.join(".stele-context.toml"), "# default\n").unwrap();
    assert!(fx.stele_in(&repo, &["warm", "--json"]).status.success());

    // Fetch a valid chunk_id from snapshot.json.
    let snap_raw = fs::read_to_string(repo.join(".stele-context/store/snapshot.json")).unwrap();
    let snap_val = json::parse(&snap_raw).unwrap();
    let chunk_id = match field(&snap_val, "chunks") {
        Some(Value::Array(rows)) => rows
            .first()
            .and_then(|c| field(c, "id"))
            .and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap(),
        _ => panic!("missing chunks"),
    };

    let kv_outside = fx.root.join("kv_pwn");
    fs::create_dir_all(&kv_outside).unwrap();
    let bad_abs = mcp_req(
        1,
        "save_kv_state",
        vec![
            ("session_id", Value::string(kv_outside.to_string_lossy())),
            (
                "kv_data",
                Value::object(vec![(
                    &chunk_id,
                    Value::object(vec![("pwn", Value::Bool(true))]),
                )]),
            ),
        ],
    );
    let bad_rel = mcp_req(
        2,
        "save_kv_state",
        vec![
            ("session_id", Value::string("../../kv_pwn")),
            (
                "kv_data",
                Value::object(vec![(
                    &chunk_id,
                    Value::object(vec![("pwn", Value::Bool(true))]),
                )]),
            ),
        ],
    );
    let good = mcp_req(
        3,
        "save_kv_state",
        vec![
            ("session_id", Value::string("safe_sess-1")),
            (
                "kv_data",
                Value::object(vec![(
                    &chunk_id,
                    Value::object(vec![("ok", Value::Bool(true))]),
                )]),
            ),
        ],
    );
    let (out, replies) = mcp_run(
        &repo,
        &[("STELE_MCP_MODE", "standard")],
        &[bad_abs.as_bytes(), bad_rel.as_bytes(), good.as_bytes()],
    );
    assert!(out.status.success());
    assert_eq!(replies.len(), 3);
    assert!(mcp_is_err(&replies[0]), "abs session_id must fail");
    assert!(mcp_is_err(&replies[1]), "traversal session_id must fail");
    assert!(!mcp_is_err(&replies[2]), "safe session_id must succeed");
    assert_eq!(
        fs::read_dir(&kv_outside).unwrap().count(),
        0,
        "KV escaped outside storage!"
    );
}

#[test]
fn sc_p2_4_clean_bytecache_skips_junctions_and_protects_outside() {
    let mut fx = Scratch::new("sc4");
    let repo = fx.init_repo("pub fn keep() {}\n");
    let outside = fx.root.join("outside_py");
    fs::create_dir_all(outside.join("__pycache__")).unwrap();
    let victim = outside.join("__pycache__/victim.pyc");
    fs::write(&victim, b"precious").unwrap();
    assert!(fx.link_dir(repo.join("ext_link"), &outside));

    // Also create a real in-repo __pycache__ to prove legitimate cleanup still works.
    let inside_pyc = repo.join("pkg/__pycache__/stale.pyc");
    fs::create_dir_all(inside_pyc.parent().unwrap()).unwrap();
    fs::write(&inside_pyc, b"stale").unwrap();

    assert!(fx.stele_in(&repo, &["warm", "--json"]).status.success());
    let req = mcp_req(1, "clean_bytecache", vec![]);
    let (out, replies) = mcp_run(&repo, &[("STELE_MCP_MODE", "standard")], &[req.as_bytes()]);
    assert!(out.status.success());
    assert_eq!(replies.len(), 1);
    assert!(
        victim.is_file(),
        "junction target outside repo was deleted!"
    );
    assert!(
        !inside_pyc.exists(),
        "in-repo stale pycache should be cleaned"
    );
}

#[test]
fn sc_p2_5_corrupt_bm25_bin_and_git_index_never_oom_abort() {
    let fx = Scratch::new("sc5");
    let repo = fx.init_repo("pub fn normal_fn() -> i32 { 42 }\n");
    assert!(fx.stele_in(&repo, &["warm", "--json"]).status.success());

    // (a) Patch bytes 40..44 (term_count) of bm25.bin to 0xFFFFFFFF.
    let bm25_path = repo.join(".stele-context/store/bm25.bin");
    let mut bytes = fs::read(&bm25_path).unwrap();
    assert!(bytes.len() >= 44);
    bytes[40..44].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    fs::write(&bm25_path, &bytes).unwrap();
    let search = fx.stele_in(&repo, &["search", "normal_fn"]);
    assert!(
        search.status.success(),
        "corrupt bm25.bin crashed search: {}",
        String::from_utf8_lossy(&search.stderr)
    );

    // (b) Write 32-byte corrupt .git/index with count=0xFFFFFFFF.
    let mut bad_idx = b"DIRC".to_vec();
    bad_idx.extend_from_slice(&2u32.to_be_bytes());
    bad_idx.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    bad_idx.extend_from_slice(&[0u8; 20]);
    fs::write(repo.join(".git/index"), &bad_idx).unwrap();
    let warm = fx.stele_in(&repo, &["warm", "--json"]);
    assert!(
        warm.status.success(),
        "corrupt .git/index crashed warm: {}",
        String::from_utf8_lossy(&warm.stderr)
    );
}
