//! Regression tests for:
//! - Cross-Cutting #1 (`Bonus #18`): every read-only `git` subprocess in `src/`
//!   passes `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` (or uses `git_readonly()`).
//! - Cross-Cutting #6 (`#190`): `README.md` tool counts, `tools/list` byte sizes,
//!   and tool-group table stay in lockstep with the live MCP catalog, and
//!   `docs/architecture.md` reflects the Rust 2.x native store rather than retired
//!   1.x Python/SQLite internals.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn walk_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Strip everything from the first `#[cfg(test)]` module onward so unit tests
/// that invoke `git init` / `git commit` on temp fixtures are not flagged as
/// production read-only git calls.
fn production_code(text: &str) -> &str {
    text.split("#[cfg(test)]").next().unwrap_or(text)
}

#[test]
fn all_production_git_subprocesses_disable_optional_locks() {
    let src_dir = repo_root().join("src");
    let mut files = Vec::new();
    walk_rs(&src_dir, &mut files);
    assert!(!files.is_empty(), "expected Rust sources under src/");

    let mut checked_sites = 0usize;
    let mut violations = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(repo_root())
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.ends_with("/tests.rs") || rel.ends_with("_tests.rs") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let code = production_code(&text);
        let lines: Vec<&str> = code.lines().collect();
        for (idx, line) in lines.iter().enumerate() {
            if line.contains("Command::new(\"git\")") {
                checked_sites += 1;
                let end = (idx + 8).min(lines.len());
                let window = lines[idx..end].join("\n");
                let has_flag = window.contains("--no-optional-locks");
                let has_env = window.contains("GIT_OPTIONAL_LOCKS");
                if !has_flag || !has_env {
                    violations.push(format!(
                        "{rel}:{}: Command::new(\"git\") missing --no-optional-locks and/or GIT_OPTIONAL_LOCKS=0",
                        idx + 1
                    ));
                }
            }
        }
    }
    assert!(
        checked_sites >= 1,
        "expected at least root::git_readonly() Command::new(\"git\") site"
    );
    assert!(
        violations.is_empty(),
        "Read-only git subprocesses must disable optional locks:\n{}",
        violations.join("\n")
    );
}

fn tool_names_from_json(raw: &str) -> Vec<String> {
    raw.split("\"name\":\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_string)
        .collect()
}

fn format_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[test]
fn readme_matches_live_mcp_catalog_counts_and_sizes() {
    let root = repo_root();
    let readme = fs::read_to_string(root.join("README.md")).expect("read README.md");
    let lite_raw = fs::read_to_string(root.join("src/mcp/tools_lite.json")).unwrap();
    let std_raw = fs::read_to_string(root.join("src/mcp/tools_standard.json")).unwrap();
    let full_raw = fs::read_to_string(root.join("src/mcp/tools_full.json")).unwrap();

    let lite = tool_names_from_json(&lite_raw);
    let standard = tool_names_from_json(&std_raw);
    let full = tool_names_from_json(&full_raw);

    assert_eq!(lite.len(), 26, "lite catalog count");
    assert_eq!(standard.len(), 44, "standard catalog count");
    assert_eq!(full.len(), 62, "full catalog count");

    // Live JSON-RPC `tools/list` reply wraps result with `{"jsonrpc":"2.0","id":2,"result":...}`.
    let envelope = "{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":}".len();
    let lite_bytes = format_thousands(lite_raw.len() + envelope);
    let std_bytes = format_thousands(std_raw.len() + envelope);
    let full_bytes = format_thousands(full_raw.len() + envelope);

    assert!(
        readme.contains(&format!("exposes {} tools", lite.len())),
        "README.md missing live lite tool count ({})",
        lite.len()
    );
    assert!(
        readme.contains(&format!("({})", standard.len())),
        "README.md missing live standard tool count ({})",
        standard.len()
    );
    assert!(
        readme.contains(&format!("({})", full.len())),
        "README.md missing live full tool count ({})",
        full.len()
    );
    assert!(
        !readme.contains("exposes 25 tools")
            && !readme.contains("(43)")
            && !readme.contains("(61)"),
        "README.md still contains stale 25/43/61 tool counts"
    );
    for (mode, bytes) in [
        ("lite", &lite_bytes),
        ("standard", &std_bytes),
        ("full", &full_bytes),
    ] {
        assert!(
            readme.contains(bytes),
            "README.md missing live {mode} tools/list byte size ({bytes})"
        );
    }

    // Every tool in the full catalog must appear in README.md's Tool groups section.
    let groups_start = readme
        .find("## Tool groups")
        .expect("README.md Tool groups section");
    let groups_end = readme[groups_start..]
        .find("## Choosing groups")
        .map(|off| groups_start + off)
        .unwrap_or(readme.len());
    let table = &readme[groups_start..groups_end];
    let missing: Vec<&str> = full
        .iter()
        .map(String::as_str)
        .filter(|name| !table.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "README.md Tool groups table is missing catalog tools: {missing:?}"
    );
}

#[test]
fn architecture_doc_describes_rust_native_store_without_retired_1x_internals() {
    let arch = fs::read_to_string(repo_root().join("docs/architecture.md"))
        .expect("read docs/architecture.md");

    for required in [
        "snapshot.json",
        "signatures.bin",
        "bm25.bin",
        "coordination.json",
        ".git/info/exclude",
        "--no-optional-locks",
        "GEMINI.md",
        "src/engine/vocab.rs",
    ] {
        assert!(
            arch.contains(required),
            "docs/architecture.md should document Rust 2.x component `{required}`"
        );
    }

    for retired in [
        "engine.py",
        "connection_pool.py",
        "rwlock.py",
        "tool_registry.py",
        "coordination.db",
        "Pillow",
        "pymupdf",
        "librosa",
        "opencv",
        "Python 3.10 floor",
        "ThreadedHTTPServer",
        "PRAGMA wal_checkpoint",
    ] {
        assert!(
            !arch.contains(retired),
            "docs/architecture.md still references retired 1.x artifact `{retired}`"
        );
    }
}

fn json_string_field<'a>(value: &'a stele_context::json::Value, key: &str) -> Option<&'a str> {
    let stele_context::json::Value::Object(pairs) = value else {
        return None;
    };
    pairs.iter().find_map(|(k, v)| {
        if k == key {
            match v {
                stele_context::json::Value::String(s) => Some(s.as_str()),
                _ => None,
            }
        } else {
            None
        }
    })
}

fn cargo_toml_package_version(text: &str) -> Option<String> {
    let mut in_package = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let val = rest.trim().trim_matches('"');
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

#[test]
fn manifest_versions_match_cargo_toml() {
    let root = repo_root();
    let cargo_raw = fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    let cargo_ver =
        cargo_toml_package_version(&cargo_raw).expect("version in Cargo.toml [package]");
    assert_eq!(
        cargo_ver,
        env!("CARGO_PKG_VERSION"),
        "Cargo.toml version must match CARGO_PKG_VERSION"
    );

    let npm_raw = fs::read_to_string(root.join("npm/stele-context/package.json"))
        .expect("read npm/stele-context/package.json");
    let npm_json = stele_context::json::parse(&npm_raw).expect("parse npm package.json");
    let npm_ver = json_string_field(&npm_json, "version")
        .expect("version field in npm/stele-context/package.json");
    assert_eq!(
        npm_ver, cargo_ver,
        "npm/stele-context/package.json version must match Cargo.toml"
    );

    let server_raw = fs::read_to_string(root.join("server.json")).expect("read server.json");
    let server_json = stele_context::json::parse(&server_raw).expect("parse server.json");
    let server_ver =
        json_string_field(&server_json, "version").expect("top-level version in server.json");
    assert_eq!(
        server_ver, cargo_ver,
        "server.json top-level version must match Cargo.toml"
    );
    if let stele_context::json::Value::Object(pairs) = &server_json {
        if let Some((_, stele_context::json::Value::Array(pkgs))) =
            pairs.iter().find(|(k, _)| k == "packages")
        {
            for (idx, pkg) in pkgs.iter().enumerate() {
                let pkg_ver = json_string_field(pkg, "version")
                    .expect("version field in server.json packages entry");
                assert_eq!(
                    pkg_ver, cargo_ver,
                    "server.json packages[{idx}].version must match Cargo.toml"
                );
            }
        }
    }
}
