//! 2.6: what an agent sees from an empty, building or partial index, and
//! hints that fit the session (contracts C2 to C6).

use super::*;
use crate::mcp::groups::Selection;
use crate::mcp::hints::{as_session, names_withheld, strings_of, Hints};
use std::path::PathBuf;

struct Project {
    root: PathBuf,
}

impl Project {
    fn new(tag: &str, files: usize) -> Project {
        let root = crate::test_dir(&format!("session-{tag}"));
        fs_write(&root.join(".stele-context.toml"), "# test\n");
        fs_write(
            &root.join("src/a.rs"),
            "pub fn alpha() -> u32 {\n    beta()\n}\n\npub fn beta() -> u32 {\n    1\n}\n",
        );
        fs_write(
            &root.join("docs/guide.md"),
            "# Guide\n\nalpha is the entry.\n",
        );
        for at in 0..files {
            fs_write(
                &root.join(format!("src/gen/f{at}.rs")),
                &format!("pub fn item_{at}() -> u32 {{\n    {at}\n}}\n"),
            );
        }
        Project { root }
    }

    fn engine(&self) -> Engine {
        Engine::open_at(self.root.clone(), self.root.join(".stele-context")).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fs_write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn call(name: &str, arguments: Value) -> Value {
    Value::object(vec![
        ("name", Value::string(name)),
        ("arguments", arguments),
    ])
}

/// The JSON text of a tools/call result and whether it is an error.
fn reply(result: &Value) -> (Value, bool) {
    let text = match field(result, "content") {
        Some(Value::Array(items)) => string_field(&items[0], "text"),
        _ => String::new(),
    };
    let body = text
        .strip_prefix("<stored-data>\n")
        .and_then(|s| s.strip_suffix("\n</stored-data>"))
        .unwrap_or(&text);
    let error = matches!(field(result, "isError"), Some(Value::Bool(true)));
    (json::parse(body).unwrap_or(Value::Null), error)
}

fn run(engine: &mut Engine, jobs: &mut jobs::Jobs, name: &str, arguments: Value) -> (Value, bool) {
    let mut overlays = crate::engine::overlay::Overlays::new();
    reply(&tools_call_in(
        Some(engine),
        &call(name, arguments),
        &mut overlays,
        None,
        jobs,
    ))
}

#[test]
fn first_lookup_on_an_empty_index_builds_it_and_answers() {
    let project = Project::new("first", 0);
    let mut engine = project.engine();
    let mut jobs = jobs::Jobs::new();
    let (value, error) = run(
        &mut engine,
        &mut jobs,
        "find_definition",
        Value::object(vec![("symbol", Value::string("alpha"))]),
    );
    assert!(!error, "{}", json::to_string(&value));
    assert_eq!(
        crate::store::int_field(&value, "count"),
        1,
        "{}",
        json::to_string(&value)
    );
    let note = string_field(&value, "index_built");
    assert!(
        note.starts_with("The index was empty; built it on first use"),
        "{note}"
    );
    // A name that is not there now says where it looked.
    let (missing, _) = run(
        &mut engine,
        &mut jobs,
        "find_references",
        Value::object(vec![("symbol", Value::string("gamma_missing"))]),
    );
    let guidance = string_field(&missing, "guidance");
    assert!(
        guidance.starts_with("Not defined or used in the"),
        "{guidance}"
    );
}

/// A first lookup whose build outlasts the wait answers at the end of the
/// wait, not at the end of the build (it must not take the store back while
/// the job holds it).
#[test]
fn a_first_lookup_returns_building_after_its_wait_not_after_the_build() {
    let project = Project::new("first-slow", 600);
    let mut engine = project.engine();
    let mut jobs = jobs::Jobs::new();
    jobs.first_wait = std::time::Duration::from_millis(0);
    let started = std::time::Instant::now();
    let (value, error) = run(
        &mut engine,
        &mut jobs,
        "find_definition",
        Value::object(vec![("symbol", Value::string("alpha"))]),
    );
    let took = started.elapsed();
    let state = string_field(&value, "status");
    if state == "indexing" {
        assert!(!error, "cold-start indexing must never be an MCP error");
        assert_eq!(string_field(&value, "health"), "INDEXING");
        assert!(string_field(&value, "job_id").starts_with("index-"));
        assert!(!string_field(&value, "progress").is_empty());
        // The build itself is still running: the answer did not wait for it.
        assert!(jobs.running().is_some(), "answered after {took:?}");
    } else {
        // A very fast machine finished 600 files inside the reply.
        assert_eq!(crate::store::int_field(&value, "count"), 1);
    }
    jobs.shutdown();
}

#[test]
fn a_lookup_during_a_build_is_a_non_error_indexing_object_naming_the_job() {
    let project = Project::new("building", 400);
    let mut engine = project.engine();
    engine.release_store();
    let mut jobs = jobs::Jobs::new();
    let id = jobs
        .start(&engine, &[".".to_string()], false, "", "index")
        .unwrap();
    if let Some(answer) = busy_answer("find_definition", &mut jobs, Some(&engine)) {
        let (value, error) = reply(&answer);
        assert!(!error, "in-progress indexing must never return isError");
        assert_eq!(string_field(&value, "status"), "indexing");
        assert_eq!(string_field(&value, "health"), "INDEXING");
        assert_eq!(string_field(&value, "job_id"), id);
        assert!(string_field(&value, "next").starts_with(&format!("job_status job_id=\"{id}\"")));
    }
    // Tools that never touch the store still answer.
    assert!(busy_answer("detect_modality", &mut jobs, Some(&engine)).is_none());
    jobs.shutdown();
}

#[test]
fn a_path_outside_the_index_is_said_so_and_get_context_indexes_it() {
    let project = Project::new("cover", 0);
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let mut jobs = jobs::Jobs::new();
    let (value, error) = run(
        &mut engine,
        &mut jobs,
        "search_text",
        Value::object(vec![
            ("pattern", Value::string("alpha")),
            ("document_path", Value::string("docs/guide.md")),
        ]),
    );
    assert!(error, "{}", json::to_string(&value));
    assert!(string_field(&value, "error")
        .starts_with("docs/guide.md is not in the index (it covers src)"));
    assert_eq!(
        string_field(&value, "fix"),
        "index paths=[\"docs/guide.md\"]"
    );
    let (context, error) = run(
        &mut engine,
        &mut jobs,
        "get_context",
        Value::object(vec![(
            "document_paths",
            Value::Array(vec![Value::string("docs/guide.md")]),
        )]),
    );
    assert!(!error);
    assert!(
        json::to_string(&context).contains("alpha is the entry"),
        "{}",
        json::to_string(&context)
    );
}

#[test]
fn index_blocks_by_default_and_job_status_finds_it() {
    let project = Project::new("index", 3);
    let mut engine = project.engine();
    engine.release_store();
    let mut jobs = jobs::Jobs::new();
    let mut out = io::stdout();
    let (value, error) = reply(&job_call(
        Some(&mut engine),
        "index",
        &call(
            "index",
            Value::object(vec![("paths", Value::Array(vec![Value::string("src")]))]),
        ),
        &mut jobs,
        &mut out,
    ));
    assert!(!error, "{}", json::to_string(&value));
    assert_eq!(string_field(&value, "status"), "completed");
    let id = string_field(&value, "job_id");
    assert!(string_field(&value, "summary").starts_with("Indexed 4 files"));
    let (again, _) = reply(&job_call(
        Some(&mut engine),
        "job_status",
        &call(
            "job_status",
            Value::object(vec![
                ("job_id", Value::string(&id)),
                ("waitSeconds", Value::Int(0)),
            ]),
        ),
        &mut jobs,
        &mut out,
    ));
    assert_eq!(string_field(&again, "status"), "completed");
    let (gone, error) = reply(&job_call(
        Some(&mut engine),
        "job_status",
        &call(
            "job_status",
            Value::object(vec![("job_id", Value::string("index-1-99"))]),
        ),
        &mut jobs,
        &mut out,
    ));
    assert!(error);
    assert_eq!(string_field(&gone, "status"), "not_found");
}

/// No object in a reply carries the same key twice.
fn no_duplicate_keys(value: &Value, path: &str) {
    match value {
        Value::Object(pairs) => {
            let mut seen = std::collections::HashSet::new();
            for (key, item) in pairs {
                assert!(seen.insert(key.clone()), "duplicate key {key} at {path}");
                no_duplicate_keys(item, &format!("{path}.{key}"));
            }
        }
        Value::Array(items) => items.iter().for_each(|item| no_duplicate_keys(item, path)),
        _ => {}
    }
}

#[test]
fn doctor_is_short_by_default_and_honest_on_an_index_never_built() {
    let project = Project::new("doctor", 0);
    let engine = project.engine();
    let full = engine.doctor_snapshot();
    no_duplicate_keys(&full, "doctor");
    let health = field(&full, "index_health").unwrap();
    assert_eq!(
        field(health, "seconds_since_last_index"),
        Some(&Value::Null)
    );
    assert_eq!(field(health, "latest_indexed_at"), Some(&Value::Null));
    let brief = engine.doctor_brief();
    no_duplicate_keys(&brief, "doctor_brief");
    assert_eq!(string_field(&brief, "state"), "empty");
    assert!(string_field(&brief, "fix").starts_with("index paths="));
    let text = json::to_string(&brief);
    assert!(text.len() < 700, "{} bytes: {text}", text.len());
}

#[test]
fn every_hint_names_only_tools_the_session_has() {
    let project = Project::new("hints", 0);
    let mut empty = project.engine();
    let indexed_project = Project::new("hints-indexed", 2);
    let mut indexed = indexed_project.engine();
    indexed.index(&["src".to_string()], false).unwrap();
    let cases: Vec<(Hints, &str)> = ["embeddings", "search", "symbols", "index", "notes, locks"]
        .into_iter()
        .map(|off| {
            (
                Hints::with(
                    None,
                    false,
                    Selection::parse(None, Some(off)).unwrap(),
                    "lite",
                ),
                off,
            )
        })
        .chain(std::iter::once((
            Hints::with(None, true, Selection::parse(None, None).unwrap(), "lite"),
            "nothing (lite mode, harness)",
        )))
        .collect();
    for (hints, off) in cases {
        let withheld = hints.withheld();
        let mut texts = Vec::new();
        as_session(hints.clone(), || {
            for engine in [&mut empty, &mut indexed] {
                strings_of(&engine.doctor_snapshot(), &mut texts);
                strings_of(&engine.doctor_brief(), &mut texts);
                strings_of(&engine.find_definition("gamma_missing"), &mut texts);
                strings_of(
                    &engine.find_references_with(
                        "gamma_missing",
                        &crate::engine::RefOptions::default(),
                    ),
                    &mut texts,
                );
                if let Ok(found) = dispatch(
                    engine,
                    "query",
                    &Value::object(vec![("query", Value::string("zzqx nothing matches"))]),
                ) {
                    strings_of(&found, &mut texts);
                }
                strings_of(
                    &crate::readiness::of_engine(engine, &hints).to_json(),
                    &mut texts,
                );
            }
            for tool in ["impact_radius", "coupling", "search", "find_references"] {
                texts.extend(healing_hint(tool, "0 affected"));
                texts.extend(healing_hint(tool, "busy"));
            }
            texts.push(usage(&hints));
        });
        if off == "nothing (lite mode, harness)" {
            assert!(
                !texts.iter().any(|text| text.contains("mcpServers")),
                "an mcp_config block behind the harness"
            );
        }
        let bad: Vec<String> = texts
            .iter()
            .flat_map(|text| names_withheld(text, &withheld))
            .collect();
        assert!(bad.is_empty(), "with {off} off: {bad:#?}");
    }
}

#[test]
fn hints_use_the_harness_prefix() {
    let hints = Hints::with(
        Some("stele_"),
        true,
        Selection::parse(None, None).unwrap(),
        "lite",
    );
    assert_eq!(
        hints.index_call(&["crates".to_string()]),
        "stele_index paths=[\"crates\"]"
    );
    let line = usage(&hints);
    assert!(
        line.contains("Where is X defined? stele_find_definition"),
        "{line}"
    );
    let off = Hints::with(
        None,
        false,
        Selection::parse(None, Some("index")).unwrap(),
        "lite",
    );
    assert_eq!(
        off.index_call(&["src".to_string()]),
        "stele-context index src"
    );
}

#[test]
fn read_tools_are_marked_read_only() {
    let listed = include_str!("tools_lite.json");
    let value = json::parse(listed).unwrap();
    let Some(Value::Array(tools)) = field(&value, "tools") else {
        panic!("no tools");
    };
    let marked = |name: &str| {
        tools
            .iter()
            .find(|tool| string_field(tool, "name") == name)
            .map(|tool| json::to_string(tool).contains("\"readOnlyHint\":true"))
            .unwrap()
    };
    for name in [
        "find_definition",
        "find_references",
        "search_text",
        "map",
        "doctor",
        "job_status",
    ] {
        assert!(marked(name), "{name}");
    }
    for name in [
        "index",
        "document_lock",
        "annotations",
        "remove",
        "bulk_store_summaries",
    ] {
        assert!(!marked(name), "{name}");
    }
}

#[test]
fn map_with_a_path_is_the_file_outline() {
    let project = Project::new("outline", 0);
    fs_write(
        &project.root.join("src/big.rs"),
        "/// One.\npub fn one() -> u32 {\n    1\n}\n\n/// Two.\n#[inline]\npub fn two() -> u32 {\n    2\n}\n\npub struct Holder {\n    pub x: u32,\n}\n\nimpl Holder {\n    pub fn get(&self) -> u32 {\n        self.x\n    }\n}\n",
    );
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let outline = engine.outline("src/big.rs").unwrap();
    let rows = match field(&outline, "symbols") {
        Some(Value::Array(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    let range = |name: &str| {
        rows.iter()
            .find(|row| string_field(row, "name") == name)
            .map(|row| {
                (
                    crate::store::int_field(row, "start"),
                    crate::store::int_field(row, "end"),
                )
            })
    };
    assert_eq!(range("one"), Some((2, 4)), "{}", json::to_string(&outline));
    assert_eq!(range("two"), Some((8, 10)), "{}", json::to_string(&outline));
    assert_eq!(
        range("get"),
        Some((17, 19)),
        "{}",
        json::to_string(&outline)
    );
    assert_eq!(crate::store::int_field(&outline, "lines"), 20);
    assert!(engine.outline("src/none.rs").is_err());
}

/// 2.7 (S1): a project with a `.git` whose HEAD names a commit (git is not
/// run); `commit` moves the branch.
fn with_git(project: &Project) {
    fs_write(&project.root.join(".git/HEAD"), "ref: refs/heads/main\n");
    fs_write(
        &project.root.join(".git/refs/heads/main"),
        &format!("{}\n", "a".repeat(40)),
    );
}

fn commit(project: &Project, digit: char) {
    fs_write(
        &project.root.join(".git/refs/heads/main"),
        &format!("{}\n", digit.to_string().repeat(40)),
    );
}

fn find(engine: &mut Engine, jobs: &mut jobs::Jobs, name: &str) -> (Value, bool) {
    run(
        engine,
        jobs,
        "find_definition",
        Value::object(vec![("symbol", Value::string(name))]),
    )
}

/// S1: the server is long-lived; a commit made in the middle of a session
/// is seen by the next lookup, which refreshes the index and says so. A
/// lookup on a current index adds nothing.
#[test]
fn a_commit_mid_session_is_refreshed_by_the_next_lookup() {
    let project = Project::new("mid-commit", 0);
    with_git(&project);
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let mut jobs = jobs::Jobs::new();
    let (before, _) = find(&mut engine, &mut jobs, "gamma");
    assert_eq!(crate::store::int_field(&before, "count"), 0);
    assert!(field(&before, "index_refreshed").is_none());
    fs_write(&project.root.join("src/c.rs"), "pub fn gamma() {}\n");
    commit(&project, 'b');
    let (after, error) = find(&mut engine, &mut jobs, "gamma");
    assert!(!error, "{}", json::to_string(&after));
    assert_eq!(
        crate::store::int_field(&after, "count"),
        1,
        "{}",
        json::to_string(&after)
    );
    let note = string_field(&after, "index_refreshed");
    assert!(
        note.starts_with(
            "The index was behind HEAD (built at aaaaaaaa, HEAD is bbbbbbbb); refreshed it in "
        ),
        "{note}"
    );
    // Current again: the next lookup adds nothing.
    let (again, _) = find(&mut engine, &mut jobs, "gamma");
    assert!(field(&again, "index_refreshed").is_none());
    // doctor no longer calls a moved HEAD stale (it was refreshed anyway).
    let (doctor, _) = run(&mut engine, &mut jobs, "doctor", Value::object(vec![]));
    assert_eq!(string_field(&doctor, "state"), "ready");
}

/// S1: an edit that is not committed is re-indexed before the answer, and a
/// new file in an indexed folder is found.
#[test]
fn uncommitted_edits_and_new_files_are_refreshed() {
    let project = Project::new("edits", 0);
    with_git(&project);
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let mut jobs = jobs::Jobs::new();
    fs_write(
        &project.root.join("src/a.rs"),
        "pub fn alpha() -> u32 {\n    beta()\n}\n\npub fn beta() -> u32 {\n    1\n}\n\npub fn edited_in() {}\n",
    );
    fs_write(&project.root.join("src/new.rs"), "pub fn brand_new() {}\n");
    let (value, error) = find(&mut engine, &mut jobs, "edited_in");
    assert!(!error);
    assert_eq!(
        crate::store::int_field(&value, "count"),
        1,
        "{}",
        json::to_string(&value)
    );
    assert!(
        string_field(&value, "index_refreshed")
            .starts_with("2 files changed, deleted or added on disk since"),
        "{}",
        json::to_string(&value)
    );
    let (fresh, _) = find(&mut engine, &mut jobs, "brand_new");
    assert_eq!(
        crate::store::int_field(&fresh, "count"),
        1,
        "{}",
        json::to_string(&fresh)
    );
}

/// S1: a refresh that does not finish within the lookup's wait goes on as
/// an index job; the lookup answers "building" with what the index was
/// built from and where HEAD is, never a stale "not found".
#[test]
fn a_refresh_longer_than_the_wait_answers_building_with_the_facts() {
    let project = Project::new("slow-refresh", 0);
    with_git(&project);
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let mut jobs = jobs::Jobs::new();
    jobs.first_wait = std::time::Duration::ZERO;
    fs_write(&project.root.join("src/c.rs"), "pub fn gamma() {}\n");
    commit(&project, 'c');
    let (value, error) = find(&mut engine, &mut jobs, "gamma");
    assert!(!error, "{}", json::to_string(&value));
    assert_eq!(string_field(&value, "status"), "indexing");
    assert_eq!(string_field(&value, "health"), "INDEXING");
    let behind = field(&value, "index_behind")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(string_field(&behind, "indexed_head"), "aaaaaaaa");
    assert_eq!(string_field(&behind, "head"), "cccccccc");
    assert_eq!(string_field(&behind, "fix"), "index paths=[\"src\"]");
    let id = string_field(&value, "job_id");
    engine.release_store();
    jobs.wait(&id, std::time::Duration::from_secs(60), |_| {});
    engine.reacquire_store().unwrap();
    let (answer, error) = find(&mut engine, &mut jobs, "gamma");
    assert!(!error, "{}", json::to_string(&answer));
    assert_eq!(
        crate::store::int_field(&answer, "count"),
        1,
        "{}",
        json::to_string(&answer)
    );
    jobs.shutdown();
}

/// S3: in a worktree, `doctor` reports the main index the lookups use and
/// says that the worktree's files are overlaid.
#[test]
fn doctor_in_a_worktree_reports_the_main_index() {
    let project = Project::new("doctor-tree", 0);
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let mut jobs = jobs::Jobs::new();
    let mut overlays = crate::engine::overlay::Overlays::new();
    let tree = project.root.join("elsewhere").display().to_string();
    let (value, _) = reply(&tools_call_in(
        Some(&mut engine),
        &call("doctor", Value::object(vec![])),
        &mut overlays,
        Some(&tree),
        &mut jobs,
    ));
    assert_eq!(string_field(&value, "state"), "ready");
    assert_eq!(string_field(&value, "worktree"), tree);
    assert!(string_field(&value, "worktree_note").starts_with("Lookups answer for this worktree"));
}
