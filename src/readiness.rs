//! Is the index ready? (2.6, the suite's contract C1.)
//!
//! `stele-context ready --json` prints one line,
//! `{"tool":"stele","version":..,"ready":..,"state":..,"summary":..,"fix":..}`,
//! and exits 0 whatever the state (non-zero only when it cannot tell). It
//! reads small files only, never the snapshot body, so it answers at once on
//! a large project:
//!
//! - `store/job.json`, an index job's heartbeat: `building` while fresh;
//! - `store/summary.json`, written at every save: counts, the newest index
//!   time, the commit the index was built at, the folders it covers;
//! - `.git/HEAD` and the ref it names: `stale` when HEAD moved since.
//!
//! The MCP `doctor` gives the same state, summary and fix.

use crate::engine::progress;
use crate::json::{self, Value};
use crate::mcp::hints::Hints;
use std::fs;
use std::path::Path;

pub struct Ready {
    pub state: String,
    pub summary: String,
    pub fix: Option<String>,
}

impl Ready {
    pub fn ready(&self) -> bool {
        self.state == "ready"
    }

    pub fn to_json(&self) -> Value {
        Value::object(vec![
            ("tool", Value::string("stele")),
            ("version", Value::string(crate::VERSION)),
            ("ready", Value::Bool(self.ready())),
            ("state", Value::string(&self.state)),
            ("summary", Value::string(&self.summary)),
            (
                "fix",
                self.fix.clone().map(Value::String).unwrap_or(Value::Null),
            ),
        ])
    }
}

/// What the store holds, from summary.json or a loaded engine.
struct Counts {
    documents: i64,
    symbols: i64,
    indexed_at: Option<f64>,
    head: Option<String>,
    roots: Vec<String>,
}

impl Counts {
    fn from_summary(value: &Value) -> Counts {
        let int = |key: &str| crate::store::int_field(value, key);
        Counts {
            documents: int("documents"),
            symbols: int("symbols"),
            indexed_at: match crate::store::field_of(value, "indexed_at") {
                Some(Value::Float(at)) => Some(*at),
                Some(Value::Int(at)) => Some(*at as f64),
                _ => None,
            },
            head: match crate::store::field_of(value, "indexed_head") {
                Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                _ => None,
            },
            roots: match crate::store::field_of(value, "roots") {
                Some(Value::Array(rows)) => rows
                    .iter()
                    .filter_map(|row| match row {
                        Value::String(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
}

/// "42 s", "5 min", "3 h", "2 d".
fn ago(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    match secs {
        0..=89 => format!("{secs} s"),
        90..=5399 => format!("{} min", secs / 60),
        5400..=172_799 => format!("{} h", secs / 3600),
        _ => format!("{} d", secs / 86_400),
    }
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(8)]
}

/// The state of the store under `storage` for the project at `project`.
pub fn of_storage(storage: &Path, project: &Path, hints: &Hints) -> Ready {
    let now = progress::now_secs();
    if let Some(ready) = building(storage, hints, now) {
        return ready;
    }
    let store = storage.join("store");
    if let Ok(cause) = fs::read_to_string(store.join("migrate-error.txt")) {
        return Ready {
            state: "damaged".to_string(),
            summary: clip(&format!(
                "copying the 1.5 SQLite store failed: {}",
                cause.trim()
            )),
            fix: Some(hints.index_call(&progress::source_folders(project))),
        };
    }
    let snapshot = store.join("snapshot.json");
    if !snapshot.is_file() {
        return Ready {
            state: "missing".to_string(),
            summary: "No index yet; the first lookup starts building it, or run the fix."
                .to_string(),
            fix: Some(hints.index_call(&progress::source_folders(project))),
        };
    }
    let counts = match fs::read_to_string(store.join(crate::store::SUMMARY_FILE))
        .ok()
        .and_then(|text| json::parse(&text).ok())
    {
        Some(value) => Counts::from_summary(&value),
        None => match head_documents(&snapshot) {
            // A store written before 2.6 has no summary.json: the snapshot's
            // first bytes tell empty from not.
            Some(0) => Counts::from_summary(&Value::Null),
            Some(_) => return Ready {
                state: "ready".to_string(),
                summary:
                    "Index present (written before Stele 2.6; counts appear after the next index)."
                        .to_string(),
                fix: None,
            },
            None => {
                return Ready {
                    state: "damaged".to_string(),
                    summary: "snapshot.json does not start like a Stele store".to_string(),
                    fix: Some(hints.index_call(&progress::source_folders(project))),
                }
            }
        },
    };
    judge(&counts, project, hints, now)
}

/// The state of the store a server's engine holds.
pub fn of_engine(engine: &crate::engine::Engine, hints: &Hints) -> Ready {
    let now = progress::now_secs();
    if let Some(ready) = building(&engine.storage, hints, now) {
        return ready;
    }
    judge(
        &Counts::from_summary(&engine.summary()),
        &engine.project_dir(),
        hints,
        now,
    )
}

fn building(storage: &Path, hints: &Hints, now: f64) -> Option<Ready> {
    let beat = progress::read_heartbeat(storage, now)?;
    let counted = if beat.total > 0 {
        format!("{}/{} files", beat.done, beat.total)
    } else {
        "listing files".to_string()
    };
    Some(Ready {
        state: "building".to_string(),
        summary: format!(
            "Index job {} running: {counted}, started {} ago.",
            beat.job_id,
            ago(now - beat.started_at)
        ),
        fix: Some(format!(
            "{} job_id=\"{}\"",
            hints.name("job_status"),
            beat.job_id
        )),
    })
}

fn judge(counts: &Counts, project: &Path, hints: &Hints, now: f64) -> Ready {
    if counts.documents == 0 {
        let folders = progress::source_folders(project);
        let what = if folders == ["."] {
            "the whole project".to_string()
        } else {
            folders.join(", ")
        };
        return Ready {
            state: "empty".to_string(),
            summary: clip(&format!(
                "0 documents indexed; the first lookup starts indexing {what}."
            )),
            fix: Some(hints.index_call(&folders)),
        };
    }
    let when = counts
        .indexed_at
        .map(|at| format!(", indexed {} ago", ago(now - at)))
        .unwrap_or_default();
    let facts = format!(
        "{} documents, {} symbols{when}",
        counts.documents, counts.symbols
    );
    let current = crate::engine::gitindex::head_commit(project);
    if let (Some(built), Some(head)) = (&counts.head, &current) {
        if built != head {
            return Ready {
                state: "stale".to_string(),
                summary: clip(&format!(
                    "{facts} at commit {}; HEAD is now {}.",
                    short(built),
                    short(head)
                )),
                fix: Some(hints.index_call(&counts.roots)),
            };
        }
    }
    Ready {
        state: "ready".to_string(),
        summary: clip(&format!("{facts}.")),
        fix: None,
    }
}

/// At most 160 characters.
fn clip(text: &str) -> String {
    if text.chars().count() <= 160 {
        return text.to_string();
    }
    let mut out: String = text.chars().take(157).collect();
    out.push_str("...");
    out
}

/// The number of document rows a snapshot starts with, read from its first
/// bytes (`{"version":1,"seq":N,"documents":[...`): 0 for `[]`, 1 for "some".
fn head_documents(snapshot: &Path) -> Option<i64> {
    use std::io::Read;
    let mut head = vec![0u8; 256];
    let read = fs::File::open(snapshot).ok()?.read(&mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..read]);
    let at = text.find("\"documents\":")?;
    let rest = text[at + "\"documents\":".len()..].trim_start();
    if rest.starts_with("[]") {
        Some(0)
    } else if rest.starts_with('[') {
        Some(1)
    } else {
        None
    }
}

/// `stele-context ready [--json]`.
pub fn cli(storage_flag: Option<&Path>, as_json: bool) -> crate::contract::Response {
    use crate::contract::Response;
    let fail = |message: String| {
        let mut response = Response::text(1, &message);
        response.code = 1;
        response
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => crate::root::resolved(&cwd),
        Err(err) => return fail(format!("ready: current directory: {err}")),
    };
    let root = crate::root::detect_project_root(&cwd);
    let config = crate::config::Config::load_at(root.as_deref());
    let storage = match crate::root::resolve_storage_dir(storage_flag, &config, root.as_deref()) {
        Ok(path) => path,
        Err(message) => return fail(format!("ready: {message}")),
    };
    let project = root.unwrap_or(cwd);
    let hints = Hints::current(&project);
    let ready = of_storage(&storage, &project, &hints);
    if as_json {
        Response::text(0, &json::to_string(&ready.to_json()))
    } else {
        let fix = ready
            .fix
            .as_deref()
            .map(|fix| format!("\nfix: {fix}"))
            .unwrap_or_default();
        Response::text(0, &format!("{}: {}{fix}", ready.state, ready.summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::groups::Selection;

    fn hints(prefix: Option<&str>) -> Hints {
        Hints::with(
            prefix,
            prefix.is_some(),
            Selection::parse(None, None).unwrap(),
            "lite",
        )
    }

    #[test]
    fn missing_empty_ready_and_stale() {
        let root = crate::test_dir("readiness-states");
        let storage = root.join(".store");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".stele-context.toml"), "#\n").unwrap();
        fs::write(root.join("src/a.rs"), "pub fn a() {}\n").unwrap();
        let plain = hints(None);
        let missing = of_storage(&storage, &root, &plain);
        assert_eq!(missing.state, "missing");
        assert_eq!(missing.fix.as_deref(), Some("index paths=[\".\"]"));
        // Under the harness the fix names the tool as the agent sees it.
        let harnessed = of_storage(&storage, &root, &hints(Some("stele_")));
        assert_eq!(harnessed.fix.as_deref(), Some("stele_index paths=[\".\"]"));
        {
            let mut engine = crate::engine::Engine::open_at(root.clone(), storage.clone()).unwrap();
            engine.index(&["src".to_string()], false).unwrap();
        }
        let ready = of_storage(&storage, &root, &plain);
        assert_eq!(ready.state, "ready", "{}", ready.summary);
        assert!(
            ready.summary.starts_with("1 documents"),
            "{}",
            ready.summary
        );
        assert!(ready.fix.is_none());
        // HEAD moved since the index: stale.
        let summary = storage.join("store").join(crate::store::SUMMARY_FILE);
        let text = fs::read_to_string(&summary).unwrap();
        fs::write(
            &summary,
            text.replace("\"indexed_head\":null", "\"indexed_head\":\"aaaaaaaaaaaa\""),
        )
        .unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/HEAD"), "bbbbbbbbbbbbbbbb\n").unwrap();
        let stale = of_storage(&storage, &root, &plain);
        assert_eq!(stale.state, "stale", "{}", stale.summary);
        assert!(stale.summary.contains("aaaaaaaa"), "{}", stale.summary);
        assert_eq!(stale.fix.as_deref(), Some("index paths=[\"src\"]"));
        let line = json::to_string(&stale.to_json());
        assert!(line.starts_with("{\"tool\":\"stele\""), "{line}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fresh_heartbeat_reads_as_building() {
        let root = crate::test_dir("readiness-building");
        let storage = root.join(".store");
        fs::create_dir_all(storage.join("store")).unwrap();
        let job = progress::Progress::new(
            "index-1-1",
            &["crates".to_string()],
            std::time::Duration::from_secs(60),
            Some(&storage),
        );
        job.set_total(1017);
        let ready = of_storage(&storage, &root, &hints(Some("stele_")));
        assert_eq!(ready.state, "building");
        assert!(ready.summary.contains("0/1017 files"), "{}", ready.summary);
        assert_eq!(
            ready.fix.as_deref(),
            Some("stele_job_status job_id=\"index-1-1\"")
        );
        job.finish();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_old_store_without_summary_is_read_from_its_first_bytes() {
        let root = crate::test_dir("readiness-old");
        let storage = root.join(".store");
        fs::create_dir_all(storage.join("store")).unwrap();
        fs::write(
            storage.join("store/snapshot.json"),
            "{\"version\":1,\"seq\":3,\"documents\":[],\"chunks\":[]}",
        )
        .unwrap();
        assert_eq!(of_storage(&storage, &root, &hints(None)).state, "empty");
        fs::write(
            storage.join("store/snapshot.json"),
            "{\"version\":1,\"seq\":3,\"documents\":[{\"path\":\"a\"}]}",
        )
        .unwrap();
        assert_eq!(of_storage(&storage, &root, &hints(None)).state, "ready");
        let _ = fs::remove_dir_all(&root);
    }
}
