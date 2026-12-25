//! Environment report. Counts come from the native snapshot when it exists.

use crate::config::Config;
use crate::contract::{ErrorBody, Response, EXIT_ERROR};
use crate::doctor_store::read_snapshot;
use crate::json::Value;
use crate::root::{detect_project_root, resolve_storage_dir};
use crate::{SCHEMA_VERSION, VERSION};
use std::path::Path;

pub fn report(storage_flag: Option<&Path>, human: bool) -> Response {
    report_with(storage_flag, None, false, human)
}

pub fn report_with(
    storage_flag: Option<&Path>,
    project_root_flag: Option<&Path>,
    allow_home_root: bool,
    human: bool,
) -> Response {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(err) => {
            return Response::failure(
                "doctor",
                EXIT_ERROR,
                ErrorBody::new(
                    "cwd",
                    format!("current directory: {err}"),
                    "run from a real directory",
                ),
            );
        }
    };
    let cwd = match crate::root::resolve_project_root(project_root_flag, &cwd, allow_home_root) {
        Ok(path) => path,
        Err(message) => {
            return Response::failure(
                "doctor",
                EXIT_ERROR,
                ErrorBody::new(
                    "refused_root",
                    message,
                    "pass --project-root <git-repo> (or --allow-home-root)",
                ),
            );
        }
    };
    // 2.7: in a linked git worktree without an index of its own, lookups
    // answer from the main checkout's index plus an overlay: report that.
    let worktree = crate::engine::overlay::auto_worktree(&cwd, storage_flag);
    let project_root = match &worktree {
        Some((main, _)) => detect_project_root(main),
        None => detect_project_root(&cwd),
    };
    let config = Config::load_at(project_root.as_deref());
    let storage = match resolve_storage_dir(storage_flag, &config, project_root.as_deref()) {
        Ok(path) => path,
        Err(message) => {
            return Response::failure(
                "doctor",
                EXIT_ERROR,
                ErrorBody::new("storage_dir", message, "pass --storage-dir or set HOME"),
            );
        }
    };
    let snapshot_path = storage.join("store").join("snapshot.json");
    let native = snapshot_path.is_file();
    let opted_in = crate::engine::Engine::is_opted_in(&cwd, storage_flag);
    let parsed = read_snapshot(&snapshot_path);
    let mut steps: Vec<String> = Vec::new();
    if native && parsed.error.is_none() {
        steps.push("A native store is present. snapshot.json parsed.".to_string());
    } else if parsed.error.is_some() {
        steps.push(
            "snapshot.json did not parse. The native store was left untouched. Run `stele-context warm --force` or `stele-context index --force` to rebuild."
                .to_string(),
        );
    } else if opted_in {
        steps.push("No index yet; the first lookup builds it (or run index).".to_string());
    } else {
        steps.push("No index yet. Index a directory (or add .stele-context.toml) to create the native store.".to_string());
    }
    if let Some((_, tree)) = &worktree {
        steps.insert(
            0,
            format!(
                "This is the git worktree {}: lookups here answer from the main checkout's index below plus the files that differ in the worktree, re-checked on every call.",
                tree.display()
            ),
        );
    }
    steps.push(
        "Image, audio, and video chunks are metadata. PDF text is the uncompressed streams."
            .to_string(),
    );
    if human {
        let root = project_root
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "(none)".to_string());
        let text = format!(
            "stele-context {VERSION} (rust)\nproject root: {root}\nstorage: {}\nnative store: {}\n{}",
            storage.display(),
            if native { "yes" } else { "no" },
            steps.join("\n"),
        );
        let code = if parsed.error.is_some() {
            EXIT_ERROR
        } else {
            0
        };
        return Response::text(code, &text);
    }
    let health = if parsed.error.is_some() {
        crate::velum::health::HealthState::Error
    } else if crate::engine::progress::read_heartbeat(&storage, crate::engine::progress::now_secs())
        .is_some()
    {
        crate::velum::health::HealthState::Indexing
    } else if !native {
        crate::velum::health::HealthState::Unindexed
    } else if parsed.documents == 0 {
        crate::velum::health::HealthState::ReadyEmpty
    } else {
        crate::velum::health::HealthState::Ready
    };
    let mut result = Value::object(vec![
        ("version", Value::string(VERSION)),
        ("implementation", Value::string("rust")),
        ("health", Value::string(health.as_str())),
        (
            "project_root",
            match &project_root {
                Some(path) => Value::string(path.display().to_string()),
                None => Value::Null,
            },
        ),
        ("storage_dir", Value::string(storage.display().to_string())),
        ("config_loaded", Value::Bool(config.loaded)),
        ("native_store_present", Value::Bool(native)),
        ("stele_version", Value::string(VERSION)),
        ("document_count", Value::Int(parsed.documents)),
        ("chunk_count", Value::Int(parsed.chunks)),
        ("index_health", parsed.index_health(&storage, opted_in)),
        ("db_health", parsed.db_health(&storage)),
        ("search_quality", parsed.search_quality(&storage)),
        (
            "environment",
            Value::object(vec![
                ("issues", Value::Array(Vec::new())),
                ("total_issues", Value::Int(0)),
            ]),
        ),
        ("map_preview", parsed.map_preview()),
        ("recommended_mcp_mode", Value::string("lite")),
        (
            "token_savings",
            Value::object(vec![
                ("indexed_tokens", Value::Int(parsed.tokens)),
                ("document_count", Value::Int(parsed.documents)),
                ("chunk_count", Value::Int(parsed.chunks)),
            ]),
        ),
        (
            "next_steps",
            Value::Array(steps.into_iter().map(Value::string).collect()),
        ),
    ]);
    if let (Some((_, tree)), Value::Object(pairs)) = (&worktree, &mut result) {
        pairs.push((
            "worktree".to_string(),
            Value::string(tree.display().to_string()),
        ));
    }
    if let Some(err) = parsed.error {
        return Response::json(
            EXIT_ERROR,
            &Value::object(vec![
                ("ok", Value::Bool(false)),
                ("schema_version", Value::string(SCHEMA_VERSION)),
                ("command", Value::string("doctor")),
                (
                    "error",
                    Value::object(vec![
                        ("code", Value::string("corrupt_store")),
                        ("message", Value::string(err)),
                        (
                            "hint",
                            Value::string(
                                "run `stele-context warm --force` or `stele-context index --force` to rebuild",
                            ),
                        ),
                        ("retryable", Value::Bool(false)),
                    ]),
                ),
                ("result", result),
            ]),
        );
    }
    Response::success("doctor", result)
}

impl Config {
    pub fn load_at(root: Option<&Path>) -> Config {
        crate::config::load(root)
    }
}

#[cfg(test)]
mod tests {
    use super::report;
    use std::fs;

    #[test]
    fn doctor_parses_snapshot_json() {
        let dir = crate::test_dir("doctor");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("store")).unwrap();
        fs::write(
            dir.join("store/snapshot.json"),
            r#"{"documents":[{"path":"a.py"}],"chunks":[{"tokens":3}],"symbols":[{"role":"definition"}]}"#,
        )
        .unwrap();
        let ok = report(Some(&dir), false);
        assert_eq!(ok.code, 0);
        let text = String::from_utf8(ok.stdout).unwrap();
        assert!(text.contains("\"document_count\":1"), "{text}");
        assert!(text.contains("snapshot.json parsed"), "{text}");
        fs::write(dir.join("store/snapshot.json"), "not-json").unwrap();
        let bad = report(Some(&dir), false);
        assert_eq!(bad.code, 1);
        let text = String::from_utf8(bad.stdout).unwrap();
        assert!(text.contains("\"ok\":false"), "{text}");
        assert!(text.contains("did not parse"), "{text}");
        let _ = fs::remove_dir_all(&dir);
    }
}
