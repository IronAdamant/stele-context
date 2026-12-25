//! Meta-Review #2 regression tests for `stele-context`:
//! - `MR2-L-5`: Secrets straddling preview/excerpt truncation boundaries
//!   (char ~390..410 for `search` compact=true, char ~190..210 for `stale_chunks`/
//!   `find_references`/`search_text`, char ~95..110 for compact reference lines,
//!   char ~115..130 for `enrichment_plan` and annotations) are redacted BEFORE
//!   slicing so ZERO partial secret fragments leak verbatim.
//! - `MR2-S-15`: `git_autocrlf` strips UTF-8 BOM (`\u{FEFF}`), honors bare
//!   boolean `autocrlf` under `[core]`, and checks main-worktree
//!   `<git_dir>/config.worktree` when `extensions.worktreeConfig = true`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use stele_context::json::{self, Value};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_stele-context-mcp");

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "stele-mr2-{tag}-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn init_repo(tag: &str) -> PathBuf {
    let dir = temp_dir(tag);
    fs::create_dir_all(dir.join("src")).unwrap();
    let out = stele_context::root::git_readonly_in(&dir)
        .args(["init", "-q"])
        .current_dir(&dir)
        .output()
        .expect("git init");
    assert!(out.status.success(), "git init failed");
    dir
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(pairs) = v else {
        return None;
    };
    pairs.iter().find(|(k, _)| k == key).map(|(_, val)| val)
}

fn result_text(reply: &Value) -> String {
    let result = field(reply, "result").expect("result field");
    let Some(Value::Array(items)) = field(result, "content") else {
        panic!("missing content: {reply:?}");
    };
    match field(&items[0], "text") {
        Some(Value::String(s)) => s.clone(),
        other => panic!("missing text: {other:?}"),
    }
}

fn mcp_session(cwd: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(MCP_BIN)
        .current_dir(cwd)
        .env("STELE_MCP_MODE", "standard")
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stele-context-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let owned: Vec<(String, String)> = calls
        .iter()
        .map(|(n, a)| ((*n).to_string(), (*a).to_string()))
        .collect();
    let writer = std::thread::spawn(move || {
        let init = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"mr2","version":"0"}}}"#;
        let _ = writeln!(stdin, "{init}");
        for (idx, (name, args)) in owned.iter().enumerate() {
            let id = idx + 1;
            let _ = writeln!(
                stdin,
                r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
            );
        }
        let _ = stdin.flush();
    });
    let mut replies = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = line.expect("read stdout");
        if line.trim().is_empty() {
            continue;
        }
        replies.push(json::parse(&line).unwrap_or_else(|e| panic!("bad json ({e:?}): {line}")));
    }
    let _ = writer.join();
    let status = child.wait().expect("wait mcp");
    assert!(status.success(), "mcp failed: {status:?}");
    replies
}

fn pad_to(prefix: &str, target_chars: usize) -> String {
    let cur = prefix.chars().count();
    let mut out = prefix.to_string();
    if cur < target_chars {
        out.push_str(&"x".repeat(target_chars - cur));
    }
    out
}

#[test]
fn mr2_l5_secrets_straddling_preview_boundaries_never_leak_truncated() {
    let dir = init_repo("l5-trunc");
    let url_secret = "https://admin:SuperSecretPass99@internal.example.com/api";
    let ghp_secret = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6");
    let aws_secret = format!("{}{}", "AKIA", "9X8W7V6U5T4S3R2Q");
    let oai_secret = format!("{}-{}", "sk-proj", "AbCdEf1234567890_GhIjKlMnOpQrSt");
    let pem_body = "MIIEpAIBAAKCAQEA0Z3VS5JJcds3xfnSECRETKEYDATA123456";
    let pem_secret = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{pem_body}\n-----END OPENSSH PRIVATE KEY-----"
    );

    // 1. Markdown docs with secrets straddling char 388..420 (400-char `search` preview).
    fs::write(
        dir.join("src/url_boundary.md"),
        format!(
            "{} {url_secret}\n",
            pad_to("# mr2_url_boundary_anchor ", 386)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/ghp_boundary.md"),
        format!(
            "{} {ghp_secret}\n",
            pad_to("# mr2_ghp_boundary_anchor ", 390)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/aws_boundary.md"),
        format!(
            "{} {aws_secret}\n",
            pad_to("# mr2_aws_boundary_anchor ", 390)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/oai_boundary.md"),
        format!(
            "{} {oai_secret}\n",
            pad_to("# mr2_oai_boundary_anchor ", 390)
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/pem_boundary.md"),
        format!(
            "{}\n{pem_secret}\n",
            pad_to("# mr2_pem_boundary_anchor ", 370)
        ),
    )
    .unwrap();

    // 2. Rust source with secrets straddling char ~95..110 (reference line cut) and ~190..210.
    let rs_pad = "a".repeat(165);
    let line_pad = "b".repeat(70);
    let rs_src = format!(
        "//! {rs_pad} {url_secret}\n\
         pub fn mr2_ref_target(_s: &str) {{}}\n\
         pub fn mr2_ref_caller() {{ let _{line_pad} = \"{url_secret}\"; mr2_ref_target(\"{ghp_secret}\"); }}\n"
    );
    fs::write(dir.join("src/boundary_refs.rs"), rs_src).unwrap();

    // Annotation straddling 120-char `map` / annotation preview.
    let ann_body = format!("{} {url_secret}", pad_to("note_boundary ", 106));
    let ann_args = format!(
        r#"{{"action":"add","target":"src/boundary_refs.rs","content":{}}}"#,
        json::to_string(&Value::string(&ann_body))
    );

    let replies = mcp_session(
        &dir,
        &[
            ("index", r#"{"paths":["src"]}"#),
            ("annotations", &ann_args),
            (
                "search",
                r#"{"query":"mr2_url_boundary_anchor","compact":true}"#,
            ),
            (
                "search",
                r#"{"query":"mr2_ghp_boundary_anchor","compact":true}"#,
            ),
            (
                "search",
                r#"{"query":"mr2_aws_boundary_anchor","compact":true}"#,
            ),
            (
                "search",
                r#"{"query":"mr2_oai_boundary_anchor","compact":true}"#,
            ),
            (
                "search",
                r#"{"query":"mr2_pem_boundary_anchor","compact":true}"#,
            ),
            ("search_text", r#"{"pattern":"mr2_ref_target"}"#),
            ("agent_grep", r#"{"pattern":"mr2_ref_caller"}"#),
            ("query", r#"{"query":"mr2_ref_target"}"#),
            ("find_references", r#"{"symbol":"mr2_ref_target"}"#),
            (
                "find_references",
                r#"{"symbol":"mr2_ref_target","full":true}"#,
            ),
            ("enrichment_plan", r#"{"top_n":20,"min_tokens":1}"#),
            ("map", r#"{"max_documents":20}"#),
            ("stale_chunks", r#"{"threshold":0.0}"#),
            ("search_text", r#"{"pattern":"SuperSecret"}"#),
            (
                "search_text",
                r#"{"pattern":"https://admin:[^@]+","regex":true}"#,
            ),
        ],
    );

    let forbidden = [
        "SuperSecret",
        "admin:Super",
        "ghp_A1b2",
        "A1b2C3d4",
        "AKIA9X8W",
        "9X8W7V6U",
        "sk-proj-AbCd",
        "AbCdEf1234",
        "MIIEpAIBAA",
        "SECRETKEYDATA",
    ];
    let probe_start = replies.len() - 2;
    for (idx, reply) in replies.iter().enumerate().take(probe_start).skip(3) {
        let raw = result_text(reply);
        let inner = raw
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or(&raw);
        assert!(
            json::parse(inner).is_ok(),
            "call {idx} returned invalid JSON: {inner}"
        );
        for leak in forbidden {
            assert!(
                !raw.contains(leak),
                "call {idx} leaked truncated secret fragment '{leak}': {raw}"
            );
        }
    }

    // Secret-substring and half-URL regex probes in `search_text` must return 0 matches.
    for (idx, reply) in replies.iter().enumerate().skip(probe_start) {
        let raw = result_text(reply);
        let inner = raw
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or(&raw);
        let parsed = json::parse(inner).expect("valid probe JSON");
        assert_eq!(
            field(&parsed, "match_count"),
            Some(&Value::Int(0)),
            "secret probe call {idx} must return 0 matches: {inner}"
        );
    }

    // Verify compact `search` still includes the redaction marker prefix (proof it matched & redacted before slicing at char 400).
    for (idx, marker) in [
        (3usize, "https://[REDA"),
        (4usize, "[REDACTED"),
        (5usize, "[REDACTED"),
        (6usize, "[REDACTED"),
        (7usize, "[REDACTED:pem_private_key]"),
    ] {
        let raw = result_text(&replies[idx]);
        assert!(raw.contains(marker), "call {idx} missing {marker}: {raw}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mr2_s15_git_autocrlf_handles_bom_bare_boolean_and_main_worktree_config() {
    let args_of = |dir: &Path| -> Vec<String> {
        stele_context::root::git_readonly_in(dir)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };

    // 1. UTF-8 BOM before `[core]\n\tautocrlf = false` must suppress `-c core.autocrlf=...`.
    let bom_repo = init_repo("s15-bom");
    fs::write(
        bom_repo.join(".git/config"),
        "\u{FEFF}[core]\n\tautocrlf = false\n",
    )
    .unwrap();
    let bom_args = args_of(&bom_repo);
    assert!(
        !bom_args.iter().any(|a| a.starts_with("core.autocrlf=")),
        "BOM-prefixed [core] autocrlf=false must suppress override: {bom_args:?}"
    );

    // 2. Bare boolean `autocrlf` (no `=`) under `[core]` must suppress override.
    let bare_repo = init_repo("s15-bare");
    fs::write(
        bare_repo.join(".git/config"),
        "\u{FEFF}[core]\n\tautocrlf\n",
    )
    .unwrap();
    let bare_args = args_of(&bare_repo);
    assert!(
        !bare_args.iter().any(|a| a.starts_with("core.autocrlf=")),
        "bare boolean [core] autocrlf must suppress override: {bare_args:?}"
    );

    // 3. Main-worktree `.git/config.worktree` respected when `extensions.worktreeConfig = true`.
    let wt_cfg_repo = init_repo("s15-wtcfg");
    fs::write(
        wt_cfg_repo.join(".git/config"),
        "\u{FEFF}[core]\n\trepositoryformatversion = 1\n[extensions]\n\tworktreeConfig = true\n",
    )
    .unwrap();
    fs::write(
        wt_cfg_repo.join(".git/config.worktree"),
        "\u{FEFF}[core]\n\tautocrlf = false\n",
    )
    .unwrap();
    let wt_args = args_of(&wt_cfg_repo);
    assert!(
        !wt_args.iter().any(|a| a.starts_with("core.autocrlf=")),
        "main-worktree config.worktree with extensions.worktreeConfig=true must suppress override: {wt_args:?}"
    );

    let _ = fs::remove_dir_all(&bom_repo);
    let _ = fs::remove_dir_all(&bare_repo);
    let _ = fs::remove_dir_all(&wt_cfg_repo);
}
