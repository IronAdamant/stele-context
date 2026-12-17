//! Stele 2.x is the Rust binary only. The old Python 1.x package is frozen on
//! PyPI and is not part of this repository: no workflow, test, benchmark or
//! script may install it, locate or start a Python interpreter, or compare
//! against it, and no file may point at the deleted 1.x branch.
//!
//! Python as a language Stele indexes is a feature and is untouched: the
//! parser fixtures under `parity/fixtures/` are not walked, and test files
//! such as `tests/python_attribute_refs.rs` only feed Python source to the
//! Rust indexer, so they pass this check as they are.
//!
//! The banned words are assembled with `concat!` so this file does not name
//! them literally.

use std::fs;
use std::path::{Path, PathBuf};

/// Each needle is a sign of the old implementation or of a started
/// interpreter. Matched case-insensitively, anywhere on a line.
const BANNED: &[&str] = &[
    concat!("pip", " install"),
    concat!("sys", ".executable"),
    concat!("STELE_PARITY_", "PYTHON"),
    concat!("find_", "oracle"),
    concat!("oracle", "::"),
    concat!("stele-context", "=="),
    concat!("stele-context", "[mcp]"),
    concat!("stele_context", ".cli"),
    concat!("import ", "stele_context"),
    concat!("from ", "stele_context"),
    concat!("-m ", "stele_context"),
    concat!("python3", " -"),
    concat!("python", " -m"),
    concat!("python", " -c"),
    concat!("legacy_sqlite", "_present"),
    concat!("py", "ver"),
    concat!("stele_context", ".db"),
    concat!("\"migrate\"", " =>"),
    concat!("Copy a 1.5 ", "SQLite"),
];

/// Directories that run code: CI, the benchmark tool, tests, scripts and the
/// crate itself.
const CODE_ROOTS: &[&str] = &[".github/workflows", "src", "tests", "scripts"];

/// Old changelog entries are history and keep their wording.
const BRANCH_EXEMPT: &[&str] = &["CHANGELOG.md"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            // Store folders, the build tree, the fetched corpora and the
            // indexing fixtures are not this repository's code.
            let skip = (name.starts_with('.') && name != ".github")
                || name == "target"
                || name == "fixtures";
            if !skip {
                walk(&path, out);
            }
        } else {
            out.push(path);
        }
    }
}

fn text_files(dir: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    walk(dir, &mut files);
    let base = root();
    files
        .into_iter()
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            let rel = path
                .strip_prefix(&base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            Some((rel, text))
        })
        .collect()
}

/// A line that starts a Python interpreter: a `Command::new` naming python,
/// or a shell line whose command word is python.
fn starts_python(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let spawn = concat!("command", "::new(");
    if lower.contains(spawn) && (lower.contains("python") || lower.contains("\"py\"")) {
        return true;
    }
    let trimmed = lower.trim_start_matches(['-', ' ', '\t', '|', '&', '(', '$']);
    ["python ", "python3 ", "py "]
        .iter()
        .any(|word| trimmed.starts_with(word))
}

fn offences(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (rel, text) in files {
        for (index, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            let banned = BANNED
                .iter()
                .find(|needle| lower.contains(&needle.to_ascii_lowercase()));
            if let Some(needle) = banned {
                found.push(format!("{rel}:{}: {needle}: {}", index + 1, line.trim()));
            } else if starts_python(line) {
                found.push(format!(
                    "{rel}:{}: starts Python: {}",
                    index + 1,
                    line.trim()
                ));
            }
        }
    }
    found
}

#[test]
fn no_workflow_test_bench_or_script_runs_the_old_python_package() {
    let mut files = Vec::new();
    for dir in CODE_ROOTS {
        files.extend(text_files(&root().join(dir)));
    }
    assert!(
        files.iter().any(|(rel, _)| rel.ends_with("rust.yml")),
        "the walk found no workflows; is CARGO_MANIFEST_DIR the repository root?"
    );
    assert!(
        files
            .iter()
            .any(|(rel, _)| rel.starts_with("src/bin/stele-bench/")),
        "the walk found no stele-bench sources"
    );
    let found = offences(&files);
    assert!(
        found.is_empty(),
        "Stele 2.x is Rust only; remove these uses of the old Python package or a Python interpreter:\n{}",
        found.join("\n")
    );
}

#[test]
fn no_file_points_at_the_deleted_python_legacy_branch() {
    let branch = concat!("python", "-legacy");
    let found: Vec<String> = text_files(&root())
        .into_iter()
        .filter(|(rel, _)| !BRANCH_EXEMPT.contains(&rel.as_str()))
        .flat_map(|(rel, text)| {
            text.lines()
                .enumerate()
                .filter(|(_, line)| line.contains(branch))
                .map(|(index, _)| format!("{rel}:{}", index + 1))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        found.is_empty(),
        "the {branch} branch was deleted; Stele 2.x is the Rust binary and the 1.x PyPI package is frozen and unsupported. Reword:\n{}",
        found.join("\n")
    );
}

#[test]
fn no_legacy_files_docs_help_or_doctor_keys() {
    let base = root();
    for removed in [
        concat!("src/py", "ver.rs"),
        concat!("src/engine/mig", "rate.rs"),
        concat!("src/store/sql", "ite.rs"),
    ] {
        assert!(
            !base.join(removed).exists(),
            "legacy file {removed} must stay removed"
        );
    }
    let arch =
        fs::read_to_string(base.join("docs/architecture.md")).expect("read docs/architecture.md");
    let lower = arch.to_ascii_lowercase();
    assert!(
        !lower.contains(concat!("py", "pi")),
        "docs/architecture.md must not mention the old package index"
    );
    assert!(
        !lower.contains(concat!("1.5 ", "migration")),
        "docs/architecture.md must not describe legacy migration"
    );

    let bin = env!("CARGO_BIN_EXE_stele-context");
    let help = std::process::Command::new(bin)
        .arg("--help")
        .output()
        .expect("run stele-context --help");
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(
        !help_text.contains(concat!("  mig", "rate ")),
        "CLI help must not list legacy migrate command:\n{help_text}"
    );
    assert!(
        !help_text.contains("1.5"),
        "CLI help must not mention 1.5:\n{help_text}"
    );

    let store = std::env::temp_dir().join(format!("stele-nolegacy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&store);
    let doc = std::process::Command::new(bin)
        .args(["doctor", "--storage-dir"])
        .arg(&store)
        .output()
        .expect("run stele-context doctor");
    let doc_text = String::from_utf8_lossy(&doc.stdout);
    assert!(
        !doc_text.contains("\"python\""),
        "CLI doctor must not emit a python key:\n{doc_text}"
    );
    assert!(
        !doc_text.contains(concat!("\"legacy_sqlite", "_present\"")),
        "CLI doctor must not emit legacy sqlite key:\n{doc_text}"
    );

    let engine = stele_context::engine::Engine::open_memory(base.clone(), Some(&store))
        .expect("open memory engine");
    let mcp_doc = stele_context::json::to_string(&engine.doctor_snapshot());
    assert!(
        !mcp_doc.contains("\"python\""),
        "MCP doctor must not emit a python key:\n{mcp_doc}"
    );
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn the_check_catches_what_it_is_for() {
    let samples = [
        concat!("python3", " -m pi", "p install x"),
        concat!("        let out = Command", "::new(\"python3\")"),
        "  python script.py",
        concat!("from ", "stele_context", ".engine import Stele"),
        concat!("(\"legacy_sqlite", "_present\", Value::Bool(false))"),
        concat!("pub mod py", "ver;"),
        concat!("let db = storage.join(\"stele_context", ".db\");"),
        concat!("\"migrate\"", " => engine.go(),"),
        concat!("  Copy a 1.5 ", "SQLite store"),
    ];
    for sample in samples {
        let files = vec![("sample".to_string(), sample.to_string())];
        assert_eq!(offences(&files).len(), 1, "{sample}");
    }
    let allowed = [
        "fn every_use_of_a_python_class_is_a_reference() {",
        "        \"py\" | \"pyw\" | \"pyx\" | \"pyi\" => \"python\",",
    ];
    for sample in allowed {
        let files = vec![("sample".to_string(), sample.to_string())];
        assert!(offences(&files).is_empty(), "{sample}");
    }
}
