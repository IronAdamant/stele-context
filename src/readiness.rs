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
    /// Commits HEAD has that the index was not built from (0: current;
    /// None: unknown, no commit recorded, or not a git checkout).
    pub behind_commits: Option<i64>,
    /// When the index was last written, UTC (`2026-12-17T18:40:00Z`).
    pub analysed_at: Option<String>,
}

impl Ready {
    fn plain(state: &str, summary: String, fix: Option<String>) -> Ready {
        Ready {
            state: state.to_string(),
            summary,
            fix,
            behind_commits: None,
            analysed_at: None,
        }
    }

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
            (
                "behind_commits",
                self.behind_commits.map(Value::Int).unwrap_or(Value::Null),
            ),
            (
                "analysed_at",
                self.analysed_at
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            ),
        ])
    }
}

/// Seconds since 1970 as UTC, `2026-12-17T18:40:05Z`.
pub(crate) fn iso_utc(secs: f64) -> String {
    let secs = secs.max(0.0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// What the store holds, from summary.json or a loaded engine.
struct Counts {
    documents: i64,
    symbols: i64,
    indexed_at: Option<f64>,
    head: Option<String>,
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
        }
    }
}

/// "42 s", "5 min", "3 h", "2 d".
pub(crate) fn ago(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    match secs {
        0..=89 => format!("{secs} s"),
        90..=5399 => format!("{} min", secs / 60),
        5400..=172_799 => format!("{} h", secs / 3600),
        _ => format!("{} d", secs / 86_400),
    }
}

pub(crate) fn short(commit: &str) -> &str {
    &commit[..commit.len().min(8)]
}

/// The state of the store under `storage` for the project at `project`.
pub fn of_storage(storage: &Path, project: &Path, hints: &Hints) -> Ready {
    let opted_in = crate::engine::Engine::is_opted_in(project, None);
    of_storage_with(storage, project, hints, opted_in)
}

/// `of_storage` with explicit opt-in status (matching `Engine::is_opted_in`
/// when `--storage-dir` or `STELE_CONTEXT_STORAGE_DIR` is supplied).
pub fn of_storage_with(storage: &Path, project: &Path, hints: &Hints, opted_in: bool) -> Ready {
    let now = progress::now_secs();
    if let Some(ready) = building(storage, hints, now) {
        return ready;
    }
    let store = storage.join("store");
    let snapshot = store.join("snapshot.json");
    if !snapshot.is_file() {
        let summary = if opted_in {
            "No index yet; the first lookup builds it (or run the fix)."
        } else {
            "No index yet; run the fix (or add .stele-context.toml, and the first lookup builds it)."
        };
        return Ready::plain(
            "missing",
            summary.to_string(),
            Some(hints.index_call(&progress::source_folders(project))),
        );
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
            Some(_) => {
                // It records no commit, so how far behind it is cannot be
                // told; the next lookup indexes its folders again (unchanged
                // files skipped) and records HEAD.
                let written = fs::metadata(&snapshot)
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|at| at.as_secs_f64());
                let when = written
                    .map(|at| format!(", written {} ago", ago(now - at)))
                    .unwrap_or_default();
                return Ready {
                    analysed_at: written.map(iso_utc),
                    ..Ready::plain(
                        "ready",
                        clip(&format!(
                            "Index in the format before Stele 2.6{when}, no commit recorded: the next lookup brings it up to date."
                        )),
                        None,
                    )
                };
            }
            None => {
                return Ready::plain(
                    "damaged",
                    "snapshot.json does not start like a Stele store".to_string(),
                    Some(hints.index_call(&progress::source_folders(project))),
                )
            }
        },
    };
    judge(&counts, project, hints, now)
}

/// The state of a linked worktree whose lookups answer from the main
/// checkout's index at `main` plus an overlay of the files that differ in
/// the worktree, re-checked on every call (2.7).
pub fn of_worktree(main: &Path, hints: &Hints) -> Ready {
    let root = crate::root::detect_project_root(main).unwrap_or_else(|| main.to_path_buf());
    let config = crate::config::Config::load_at(Some(&root));
    let Ok(storage) = crate::root::resolve_storage_dir(None, &config, Some(&root)) else {
        return of_storage(&main.join(".stele-context"), &root, hints);
    };
    let base = of_storage(&storage, &root, hints);
    if !base.ready() {
        return Ready {
            summary: clip(&format!("Main checkout's index: {}", base.summary)),
            ..base
        };
    }
    let counts = fs::read_to_string(storage.join("store").join(crate::store::SUMMARY_FILE))
        .ok()
        .and_then(|text| json::parse(&text).ok())
        .map(|value| Counts::from_summary(&value));
    let facts = counts
        .map(|counts| format!("{} documents, {} symbols", counts.documents, counts.symbols))
        .unwrap_or_else(|| "present".to_string());
    // A lookup here first brings the main checkout's index up to date
    // (2.9), so its age and lag are the ones that matter.
    let lag = match base.behind_commits {
        Some(n) if n > 0 => format!(" Main's is {n} commits behind; the next lookup refreshes it."),
        _ => String::new(),
    };
    Ready {
        summary: clip(&format!(
            "Worktree: lookups answer from the main checkout's index ({facts}) plus the files that differ here.{lag}"
        )),
        ..base
    }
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
    Some(Ready::plain(
        "building",
        format!(
            "Index job {} running: {counted}, started {} ago.",
            beat.job_id,
            ago(now - beat.started_at)
        ),
        Some(format!(
            "{} job_id=\"{}\"",
            hints.name("job_status"),
            beat.job_id
        )),
    ))
}

fn judge(counts: &Counts, project: &Path, hints: &Hints, now: f64) -> Ready {
    if counts.documents == 0 {
        let folders = progress::source_folders(project);
        let what = if folders == ["."] {
            "the whole project".to_string()
        } else {
            folders.join(", ")
        };
        return Ready::plain(
            "empty",
            clip(&format!(
                "0 documents indexed; the first lookup starts indexing {what}."
            )),
            Some(hints.index_call(&folders)),
        );
    }
    let when = counts
        .indexed_at
        .map(|at| format!(", indexed {} ago", ago(now - at)))
        .unwrap_or_default();
    let facts = format!(
        "{} documents, {} symbols{when}",
        counts.documents, counts.symbols
    );
    let analysed_at = counts.indexed_at.map(iso_utc);
    // 2.7: an index behind HEAD is ready. Every lookup compares the index
    // with HEAD and the files on disk and refreshes it before it answers,
    // so nothing has to be done by hand (`engine::fresh`).
    let current = crate::engine::gitindex::head_commit(project);
    let mut behind_commits = None;
    if let Some(head) = &current {
        let behind = match &counts.head {
            Some(built) if built != head => {
                behind_commits = crate::engine::fresh::commits_between(project, built, head)
                    .map(|(_, ahead)| ahead as i64);
                let count = behind_commits
                    .map(|n| format!(" ({n} commit{} behind)", if n == 1 { "" } else { "s" }))
                    .unwrap_or_default();
                Some(format!(
                    " at commit {}; HEAD is now {}{count}",
                    short(built),
                    short(head)
                ))
            }
            None => Some(format!("; no commit recorded, HEAD is {}", short(head))),
            Some(_) => {
                behind_commits = Some(0);
                None
            }
        };
        if let Some(behind) = behind {
            return Ready {
                behind_commits,
                analysed_at,
                ..Ready::plain(
                    "ready",
                    clip(&format!("{facts}{behind}: the next lookup refreshes it.")),
                    None,
                )
            };
        }
    }
    Ready {
        behind_commits,
        analysed_at,
        ..Ready::plain("ready", clip(&format!("{facts}.")), None)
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
    let hints = Hints::current(root.as_deref().unwrap_or(&cwd));
    // 2.7: a linked git worktree without an index of its own is answered
    // from the main checkout's index plus an overlay of the worktree.
    let opted_in = crate::engine::Engine::is_opted_in(&cwd, storage_flag);
    let ready = match crate::engine::overlay::auto_worktree(&cwd, storage_flag) {
        Some((main, _)) => of_worktree(&main, &hints),
        None => of_storage_with(&storage, &root.unwrap_or(cwd), &hints, opted_in),
    };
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
    fn missing_empty_ready_and_behind() {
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
        // HEAD moved since the index: still ready (2.7; 2.6 said "stale"
        // with a fix), because the next lookup refreshes it first. The
        // summary says where the index and HEAD are.
        let summary = storage.join("store").join(crate::store::SUMMARY_FILE);
        let text = fs::read_to_string(&summary).unwrap();
        fs::write(
            &summary,
            text.replace("\"indexed_head\":null", "\"indexed_head\":\"aaaaaaaaaaaa\""),
        )
        .unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/HEAD"), "bbbbbbbbbbbbbbbb\n").unwrap();
        let behind = of_storage(&storage, &root, &plain);
        assert_eq!(behind.state, "ready", "{}", behind.summary);
        assert!(
            behind.summary.ends_with(
                " at commit aaaaaaaa; HEAD is now bbbbbbbb: the next lookup refreshes it."
            ),
            "{}",
            behind.summary
        );
        assert!(behind.fix.is_none());
        let line = json::to_string(&behind.to_json());
        assert!(
            line.starts_with("{\"tool\":\"stele\",\"version\":"),
            "{line}"
        );
        assert!(
            line.contains("\"ready\":true,\"state\":\"ready\",\"summary\":"),
            "{line}"
        );
        assert!(line.contains("\"fix\":null"), "{line}");
        assert!(line.contains("\"behind_commits\":null"), "{line}");
        assert!(line.contains("\"analysed_at\":\"20"), "{line}");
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

    /// S3 (2.7): `ready` in a linked worktree with no index of its own
    /// reports the main checkout's index its lookups use (2.6 said
    /// "missing"), and reading it creates nothing in the worktree.
    #[test]
    fn a_worktree_reports_the_main_index() {
        let root = crate::test_dir("readiness-worktree");
        let main = root.join("main");
        let tree = root.join("wt");
        let gitdir = main.join(".git").join("worktrees").join("wt");
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        fs::create_dir_all(main.join("src")).unwrap();
        fs::write(main.join("src/a.rs"), "pub fn a() {}\n").unwrap();
        fs::create_dir_all(tree.join("src")).unwrap();
        fs::write(tree.join("src/a.rs"), "pub fn a() {}\n").unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        {
            let mut engine =
                crate::engine::Engine::open_at(main.clone(), main.join(".stele-context")).unwrap();
            engine.index(&["src".to_string()], false).unwrap();
        }
        let (found, _) = crate::engine::overlay::auto_worktree(&tree, None).unwrap();
        let ready = of_worktree(&found, &hints(None));
        assert_eq!(ready.state, "ready", "{}", ready.summary);
        assert!(
            ready.summary.starts_with(
                "Worktree: lookups answer from the main checkout's index (1 documents"
            ),
            "{}",
            ready.summary
        );
        assert!(ready.fix.is_none());
        assert!(!tree.join(".stele-context").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
