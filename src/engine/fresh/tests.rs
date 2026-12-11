use super::*;
use std::path::PathBuf;

/// A git-shaped project (a `.git` directory whose HEAD names a commit; git
/// is not run) with `src/a.rs` and `src/b.rs`, indexed by folder.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new(tag: &str) -> Project {
        let root = crate::test_dir(&format!("fresh-{tag}"));
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(
            &root.join(".git/refs/heads/main"),
            &format!("{}\n", "1".repeat(40)),
        );
        write(
            &root.join("src/a.rs"),
            "pub fn alpha() -> u32 {\n    1\n}\n",
        );
        write(
            &root.join("src/b.rs"),
            "pub fn beta() -> u32 {\n    alpha()\n}\n",
        );
        Project { root }
    }

    fn engine(&self) -> Engine {
        Engine::open_at(self.root.clone(), self.root.join(".stele-context")).unwrap()
    }

    /// A new commit: the branch ref moves.
    fn commit(&self, digit: char) {
        write(
            &self.root.join(".git/refs/heads/main"),
            &format!("{}\n", digit.to_string().repeat(40)),
        );
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn definitions(engine: &Engine, name: &str) -> Vec<String> {
    match crate::store::field_of(&engine.find_definition(name), "definitions") {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|row| crate::store::string_field(row, "document_path").replace('\\', "/"))
            .collect(),
        _ => Vec::new(),
    }
}

/// S2 (2.7): on Windows the stored paths hold `\`, and indexing a folder
/// compared them with "src/", so a deleted file under it was never dropped
/// and `ready` said ready with a ghost in the index. Fails on Windows
/// without the fix in `drop_unseen` and `index_if_unchanged`.
#[test]
fn indexing_a_folder_drops_its_deleted_files() {
    let project = Project::new("ghost");
    {
        let mut engine = project.engine();
        engine.index(&["src".to_string()], false).unwrap();
        assert_eq!(engine.document_count(), 2);
    }
    fs::remove_file(project.root.join("src/b.rs")).unwrap();
    // The CLI opens `index` with document rows only (the unchanged fast
    // path); a gone file must not read as "unchanged".
    {
        let mut engine = Engine::open_detect(
            project.root.clone(),
            Some(&project.root.join(".stele-context")),
        )
        .unwrap();
        engine.index(&["src".to_string()], false).unwrap();
        assert_eq!(engine.document_count(), 1);
    }
    // One engine holds the store at a time.
    let mut engine = project.engine();
    assert_eq!(engine.document_count(), 1);
    assert!(definitions(&engine, "beta").is_empty());
    // And through the full path, a nested folder argument too.
    write(&project.root.join("src/deep/c.rs"), "pub fn gamma() {}\n");
    engine.index(&["src".to_string()], false).unwrap();
    assert_eq!(definitions(&engine, "gamma"), vec!["src/deep/c.rs"]);
    fs::remove_file(project.root.join("src/deep/c.rs")).unwrap();
    engine.index(&["src/deep".to_string()], false).unwrap();
    assert!(definitions(&engine, "gamma").is_empty());
    assert_eq!(engine.document_count(), 1);
}

/// A current index costs a HEAD read and one stat per file, and drifts
/// nowhere.
#[test]
fn a_current_index_does_not_drift() {
    let project = Project::new("current");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    let drift = engine.drift();
    assert!(drift.is_current(), "{drift:?}");
    assert_eq!(drift.head.as_deref(), Some("1".repeat(40).as_str()));
}

/// The CLI looks at HEAD and the folders on a second thread while the store
/// loads (`open_lookup`): it must see exactly what `drift` sees, a commit
/// and every kind of file change included.
#[test]
fn the_look_beside_the_load_sees_what_drift_sees() {
    let project = Project::new("beside");
    let storage = project.root.join(".stele-context");
    let open = || Engine::open_lookup(project.root.clone(), Some(&storage)).unwrap();
    project.engine().index(&["src".to_string()], false).unwrap();
    let (engine, drift) = open();
    assert!(drift.is_current(), "{drift:?}");
    assert_eq!(drift.head.as_deref(), Some("1".repeat(40).as_str()));
    drop(engine);
    project.commit('2');
    write(
        &project.root.join("src/a.rs"),
        "pub fn alpha() -> u32 {\n    12\n}\n",
    );
    fs::remove_file(project.root.join("src/b.rs")).unwrap();
    write(&project.root.join("src/c.rs"), "pub fn gamma() {}\n");
    let (engine, drift) = open();
    let again = engine.drift();
    assert!(drift.head_moved());
    assert_eq!(drift.head, again.head);
    assert_eq!(drift.indexed_head, again.indexed_head);
    let rel =
        |name: &str| super::super::rel_of(&project.root, &project.root.join("src").join(name));
    assert_eq!(drift.changed, vec![rel("a.rs")]);
    assert_eq!(drift.gone, vec![rel("b.rs")]);
    assert_eq!(drift.added, vec![rel("c.rs")]);
    assert_eq!(
        (drift.changed, drift.gone, drift.added),
        (again.changed, again.gone, again.added)
    );
}

/// S1: after a commit, a lookup answers from the files at HEAD, not from the
/// index of the commit before.
#[test]
fn a_commit_is_refreshed_before_the_lookup() {
    let project = Project::new("commit");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    // The commit adds a file, deletes one and edits one.
    write(&project.root.join("src/c.rs"), "pub fn gamma() {}\n");
    fs::remove_file(project.root.join("src/b.rs")).unwrap();
    write(
        &project.root.join("src/a.rs"),
        "pub fn alpha_two() -> u32 {\n    2\n}\n",
    );
    project.commit('2');
    let drift = engine.drift();
    assert!(drift.head_moved());
    assert_eq!(drift.gone.len(), 1);
    let done = engine.refresh(&drift, None).unwrap();
    assert!(done.finished);
    assert!(
        done.note.starts_with(
            "The index was behind HEAD (built at 11111111, HEAD is 22222222); refreshed it in "
        ),
        "{}",
        done.note
    );
    assert!(
        done.note.ends_with("(2 files indexed, 1 removed)."),
        "{}",
        done.note
    );
    assert_eq!(definitions(&engine, "gamma"), vec!["src/c.rs"]);
    assert_eq!(definitions(&engine, "alpha_two"), vec!["src/a.rs"]);
    assert!(definitions(&engine, "beta").is_empty());
    assert!(definitions(&engine, "alpha").is_empty());
    assert!(engine.drift().is_current());
    // Saved: a new engine sees the same (one holds the store at a time).
    drop(engine);
    let again = project.engine();
    assert!(again.drift().is_current());
    assert_eq!(definitions(&again, "gamma"), vec!["src/c.rs"]);
}

/// S1: HEAD moving back (a checkout of an older commit) is behind too.
#[test]
fn a_checkout_of_an_older_commit_is_refreshed() {
    let project = Project::new("back");
    project.commit('9');
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    write(
        &project.root.join("src/a.rs"),
        "pub fn old_alpha() -> u32 {\n    10\n}\n",
    );
    project.commit('3');
    let drift = engine.drift();
    assert!(drift.head_moved());
    engine.refresh(&drift, None).unwrap();
    assert_eq!(definitions(&engine, "old_alpha"), vec!["src/a.rs"]);
}

/// S1: uncommitted edits and deletions are seen by the stat pass and
/// re-indexed without walking the folders.
#[test]
fn uncommitted_edits_are_refreshed() {
    let project = Project::new("edits");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    write(
        &project.root.join("src/a.rs"),
        "pub fn alpha() -> u32 {\n    1\n}\n\npub fn new_helper() {}\n",
    );
    fs::remove_file(project.root.join("src/b.rs")).unwrap();
    let drift = engine.drift();
    assert!(!drift.head_moved());
    assert_eq!(drift.changed.len(), 1);
    assert_eq!(drift.gone.len(), 1);
    let done = engine.refresh(&drift, None).unwrap();
    assert!(
        done.note.starts_with(
            "2 files changed, deleted or added on disk since the index; refreshed it in "
        ),
        "{}",
        done.note
    );
    assert!(
        done.note.ends_with("(1 file indexed, 1 removed)."),
        "{}",
        done.note
    );
    assert_eq!(definitions(&engine, "new_helper"), vec!["src/a.rs"]);
    assert!(definitions(&engine, "beta").is_empty());
    assert!(engine.drift().is_current());
}

/// Indexing one file after a commit does not mark the rest current: the
/// commit is recorded only by a run over every folder the index holds.
#[test]
fn indexing_one_file_does_not_record_the_commit() {
    let project = Project::new("one-file");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    project.commit('4');
    engine.index(&["src/a.rs".to_string()], false).unwrap();
    assert!(engine.drift().head_moved());
    engine.index(&["src".to_string()], false).unwrap();
    assert!(!engine.drift().head_moved());
}

/// A refresh that runs out of its time budget says so and saves what it
/// did; the rest is left for the next index of the same paths.
#[test]
fn a_refresh_out_of_time_reports_unfinished() {
    let project = Project::new("budget");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    write(&project.root.join("src/c.rs"), "pub fn gamma() {}\n");
    project.commit('5');
    let drift = engine.drift();
    let done = engine.refresh(&drift, Some(Duration::ZERO)).unwrap();
    assert!(!done.finished, "{}", done.note);
    assert_eq!(done.paths, vec!["src".to_string()]);
    assert!(
        engine.drift().head_moved(),
        "an unfinished refresh records no commit"
    );
}

/// The facts of an answer that comes from an index behind the project:
/// first in the reply, and a "not found" starts with them.
#[test]
fn an_answer_from_an_index_behind_says_so_first() {
    let project = Project::new("behind");
    let mut engine = project.engine();
    engine.index(&["src".to_string()], false).unwrap();
    project.commit('6');
    let drift = engine.drift();
    let behind = engine.behind_value(
        &drift,
        "refreshing it failed (disk full)",
        "index paths=[\"src\"]",
    );
    let mut reply = engine.find_definition("gamma");
    mark_behind(&mut reply, behind);
    let Value::Object(pairs) = &reply else {
        panic!("object")
    };
    assert_eq!(pairs[0].0, "index_behind");
    let warning = crate::store::string_field(&pairs[0].1, "warning");
    assert!(
        warning.starts_with("This answer comes from an index that is behind the project (the index was built at commit 11111111; HEAD is now 66666666): refreshing it failed (disk full)."),
        "{warning}"
    );
    assert_eq!(
        crate::store::string_field(&pairs[0].1, "indexed_head"),
        "11111111"
    );
    assert_eq!(crate::store::string_field(&pairs[0].1, "head"), "66666666");
    assert_eq!(
        crate::store::string_field(&pairs[0].1, "fix"),
        "index paths=[\"src\"]"
    );
    let guidance = crate::store::string_field(&reply, "guidance");
    assert!(
        guidance.starts_with("This answer comes from an index that is behind"),
        "{guidance}"
    );
}
