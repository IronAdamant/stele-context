//! Combined Suite #1 regressions for `stele-context`:
//! - `C1-RT-12`: High-confidence secret redaction across MCP read tools.
//! - `C1-RT-4`: Hardened `git_readonly()` env scrubbing, `core.fsmonitor=false`,
//!   and trusted OS `git` binary resolution (never `.cmd`/`.bat` from `PATH`).

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use stele_context::json::{self, Value};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_stele-context-mcp");
const CLI_BIN: &str = env!("CARGO_BIN_EXE_stele-context");

fn temp_repo(tag: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "stele-c1-{tag}-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("create temp repo");
    let init = stele_context::root::git_readonly()
        .args(["init", "-q"])
        .current_dir(&dir)
        .output()
        .expect("git init");
    assert!(init.status.success(), "git init failed");
    dir
}

fn mcp_session(cwd: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(MCP_BIN)
        .current_dir(cwd)
        .env_remove("STELE_CONTEXT_STORAGE_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stele-context-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut send = |req: String| -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        json::parse(line.trim_end()).expect("valid json-rpc reply")
    };
    send(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"c1-test","version":"0"}}}"#.into());
    let out = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            let reply = send(format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#,
                i + 1
            ));
            match reply {
                Value::Object(pairs) => pairs
                    .into_iter()
                    .find(|(k, _)| k == "result")
                    .map(|(_, v)| v)
                    .expect("result field"),
                other => panic!("unexpected rpc reply: {other:?}"),
            }
        })
        .collect();
    drop(stdin);
    let _ = child.wait();
    out
}

fn result_text(result: &Value) -> String {
    let Value::Object(pairs) = result else {
        panic!("expected object result");
    };
    let is_err = pairs
        .iter()
        .find(|(k, _)| k == "isError")
        .is_some_and(|(_, v)| matches!(v, Value::Bool(true)));
    assert!(!is_err, "unexpected isError: {}", json::to_string(result));
    let Some((_, Value::Array(items))) = pairs.iter().find(|(k, _)| k == "content") else {
        panic!("missing content");
    };
    let Value::Object(first) = &items[0] else {
        panic!("expected content item object");
    };
    match first.iter().find(|(k, _)| k == "text") {
        Some((_, Value::String(text))) => text.clone(),
        other => panic!("missing text: {other:?}"),
    }
}

#[test]
fn c1_rt_12_mcp_read_tools_redact_high_confidence_secrets() {
    let dir = temp_repo("rt12");
    let gh = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let pat = format!(
        "{}_{}",
        "github_pat", "11AAAAAA00000000000000_BBBBBBBBBBBBBBBBBBBB"
    );
    let oai_proj = format!("{}-{}", "sk-proj", "AbCdEf1234567890_GhIjKlMnOpQrStUvWx");
    let oai_leg = format!("{}-{}", "sk", "1234567890abcdef1234567890abcdef");
    let aws = format!("{}{}", "AKIA", "9X8W7V6U5T4S3R2Q");
    let bearer_tok = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.SecretPayloadToken12345";
    let url_pass = "SuperSecretPass99";
    let pem_body = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gt";
    let pem = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{pem_body}\n-----END OPENSSH PRIVATE KEY-----"
    );

    let source = format!(
        r#"//! Secret redaction fixture.
pub fn secret_config_bundle() -> (&'static str, &'static str) {{
    let gh = "{gh}";
    let pat = "{pat}";
    let oai = "{oai_proj}";
    let leg = "{oai_leg}";
    let aws = "{aws}";
    let auth = "Authorization: Bearer {bearer_tok}";
    let endpoint = "https://admin:{url_pass}@internal.example.com/api";
    let key = "{pem}";
    let safe_url = "https://docs.example.com/guide";
    let safe_id = "disk-1234567890abcdef1234";
    (safe_url, safe_id)
}}

pub fn caller_of_secrets() -> &'static str {{
    let _ = secret_config_bundle();
    "ok"
}}
"#
    );
    fs::write(dir.join("src/lib.rs"), &source).expect("write fixture");

    let replies = mcp_session(
        &dir,
        &[
            ("index", r#"{"paths":["src"]}"#),
            (
                "search",
                r#"{"query":"secret_config_bundle","compact":false,"verbose":true}"#,
            ),
            ("search", r#"{"query":"secret_config_bundle"}"#),
            ("search_text", r#"{"pattern":"secret_config_bundle"}"#),
            ("agent_grep", r#"{"pattern":"secret_config_bundle"}"#),
            (
                "query",
                r#"{"query":"secret_config_bundle","compact":false,"verbose":true}"#,
            ),
            ("get_context", r#"{"document_paths":["src/lib.rs"]}"#),
            (
                "find_definition",
                r#"{"symbol":"secret_config_bundle","full":true}"#,
            ),
            (
                "find_references",
                r#"{"symbol":"secret_config_bundle","full":true}"#,
            ),
        ],
    );

    let secrets = [
        gh.as_str(),
        pat.as_str(),
        oai_proj.as_str(),
        oai_leg.as_str(),
        aws.as_str(),
        bearer_tok,
        url_pass,
        pem_body,
    ];

    for (idx, reply) in replies.iter().enumerate().skip(1) {
        let raw = result_text(reply);
        let inner = raw
            .strip_prefix("<stored-data>\n")
            .and_then(|s| s.strip_suffix("\n</stored-data>"))
            .unwrap_or_else(|| panic!("call {idx} missing stored-data fence: {raw}"));
        let _parsed = json::parse(inner)
            .unwrap_or_else(|e| panic!("call {idx} produced invalid json ({e:?}): {inner}"));
        for leak in secrets {
            assert!(
                !raw.contains(leak),
                "call {idx} leaked raw secret '{leak}': {raw}"
            );
        }
    }

    // Full search and get_context must include redaction markers and keep non-secret code intact.
    let full_search = result_text(&replies[1]);
    let full_ctx = result_text(&replies[6]);
    for text in [&full_search, &full_ctx] {
        for marker in [
            "[REDACTED:github_token]",
            "[REDACTED:openai_key]",
            "[REDACTED:aws_access_key]",
            "Bearer [REDACTED:bearer_token]",
            "https://[REDACTED:url_credentials]@internal.example.com/api",
            "[REDACTED:pem_private_key]",
        ] {
            assert!(text.contains(marker), "missing {marker} in: {text}");
        }
        assert!(text.contains("https://docs.example.com/guide"), "{text}");
        assert!(text.contains("disk-1234567890abcdef1234"), "{text}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn c1_rt_4_git_readonly_scrubs_git_env_and_blocks_fsmonitor_and_path_shims() {
    let dir = temp_repo("rt4");
    fs::write(dir.join("src/lib.rs"), "pub fn ping() -> u32 { 1 }\n").unwrap();

    let poison_dir = dir.join("poison_bin");
    fs::create_dir_all(&poison_dir).unwrap();
    let shim_canary = dir.join("shim_pwned.txt");
    let fsmon_canary = dir.join("fsmonitor_pwned.txt");

    #[cfg(windows)]
    {
        let shim = format!(
            "@echo SHIM_HIT > \"{}\"\r\n@exit /b 0\r\n",
            shim_canary.display()
        );
        fs::write(poison_dir.join("git.cmd"), &shim).unwrap();
        fs::write(poison_dir.join("git.bat"), &shim).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim_path = poison_dir.join("git");
        let shim = format!("#!/bin/sh\necho SHIM_HIT > \"{}\"\n", shim_canary.display());
        fs::write(&shim_path, shim).unwrap();
        let mut perms = fs::metadata(&shim_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&shim_path, perms).unwrap();
    }

    let fsmon_cmd = if cfg!(windows) {
        format!("cmd /c echo FSMON_HIT > \"{}\"", fsmon_canary.display())
    } else {
        format!("sh -c 'echo FSMON_HIT > \"{}\"'", fsmon_canary.display())
    };
    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    let poisoned_path = format!(
        "{}{sep}{}",
        poison_dir.display(),
        orig_path.to_string_lossy()
    );

    // Invoke `stele-context` CLI with poisoned PATH + GIT_CONFIG_COUNT/core.fsmonitor + GIT_DIR.
    let index_out = Command::new(CLI_BIN)
        .args(["index", "src"])
        .current_dir(&dir)
        .env("PATH", &poisoned_path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", &fsmon_cmd)
        .env(
            "git_config_parameters",
            format!("'core.fsmonitor={fsmon_cmd}'"),
        )
        .env("GIT_DIR", dir.join("bogus_git"))
        .output()
        .expect("run stele-context index");
    assert!(
        index_out.status.success(),
        "index failed: {}",
        String::from_utf8_lossy(&index_out.stderr)
    );

    let search_out = Command::new(CLI_BIN)
        .args(["search", "ping", "--working-tree"])
        .current_dir(&dir)
        .env("PATH", &poisoned_path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_0", &fsmon_cmd)
        .env("git_config_count", "1")
        .env("GIT_DIR", dir.join("bogus_git"))
        .output()
        .expect("run stele-context search --working-tree");
    assert!(
        search_out.status.success(),
        "search --working-tree failed: {}",
        String::from_utf8_lossy(&search_out.stderr)
    );

    assert!(
        !shim_canary.exists(),
        "C1-RT-4 FAILED: PATH git shim executed!"
    );
    assert!(
        !fsmon_canary.exists(),
        "C1-RT-4 FAILED: GIT_CONFIG_COUNT core.fsmonitor executed!"
    );

    // Directly verify `git_readonly()` resolves a real absolute executable (never `.cmd`/`.bat`).
    let cmd = stele_context::root::git_readonly();
    let prog = PathBuf::from(cmd.get_program());
    assert!(
        prog.is_absolute(),
        "git_readonly must resolve absolute trusted binary, got {}",
        prog.display()
    );
    let ext = prog
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(
        ext != "cmd" && ext != "bat",
        "git_readonly must never select .cmd/.bat shim: {}",
        prog.display()
    );

    let _ = fs::remove_dir_all(&dir);
}
