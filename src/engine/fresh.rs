//! Is the index current? (2.7)
//!
//! Before a lookup answers, the MCP server and the CLI compare the index
//! with the project (`Engine::drift`):
//!
//! - git's HEAD, read from the `.git` files (git is not run), with the
//!   commit the index was last built at (`indexed_head`);
//! - every indexed file's size and mtime with the ones it was indexed with,
//!   from one listing of each folder that holds indexed files (no file is
//!   opened: on Windows a stat per file costs about 0.2 ms, a listing a few
//!   microseconds per entry); the same listings show new files in those
//!   folders.
//!
//! Both are `look`, which needs no `Engine`. A CLI lookup runs it on a
//! second thread over the snapshot's document rows while the main thread
//! parses the whole store (`Engine::open_lookup`), and builds no answer
//! before both are done; a server, whose store is already loaded, runs it
//! in full before each lookup.
//!
//! When nothing differs the lookup answers at once. When something does,
//! the index is brought up to date first (`Engine::refresh`): after a commit
//! or checkout, the folders it covers (the incremental index: files whose
//! size and mtime match are skipped, gone files dropped, new ones added);
//! after uncommitted edits, the edited files, the deleted ones and the
//! folders with new files. The reply says so in `index_refreshed`. A refresh
//! that does not finish within the lookup's wait goes on as an index job
//! (MCP) and the lookup answers "building"; a refresh that fails leaves the
//! answer from the old index with `index_behind` first in the reply: what
//! the index was built from, where HEAD is, and the call that fixes it.
//!
//! Not seen until the next commit or `index`: a new uncommitted file in a
//! folder that holds no indexed file yet.

use super::progress::Progress;
use super::{gitindex, mtime_ns, Engine};
use crate::json::Value;
use crate::readiness::{ago, short};
use crate::store::Document;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// What a refresh did.
pub(crate) struct Refreshed {
    /// The line for the reply's `index_refreshed`.
    pub note: String,
    /// What it indexed (to finish it as a job when it ran out of time).
    pub paths: Vec<String>,
    /// False when the time budget ran out first.
    pub finished: bool,
}

/// How the index differs from the project.
#[derive(Debug, Default)]
pub(crate) struct Drift {
    /// The commit the index was built at (empty: not recorded).
    pub indexed_head: String,
    /// git's HEAD now (None: not a git checkout, or unreadable).
    pub head: Option<String>,
    /// Indexed files whose size or mtime differ from the index.
    pub changed: Vec<String>,
    /// Indexed files no longer on disk.
    pub gone: Vec<String>,
    /// Files of an indexed kind, new in a folder that holds indexed files.
    pub added: Vec<String>,
    /// True when the store on disk predates Stele 2.6 (no `summary.json`).
    pub old_format: bool,
    /// True when `snapshot.json` exists on disk but failed JSON validation/parsing.
    pub corrupt: bool,
}

impl Drift {
    /// HEAD is not the commit the index was built at, either way, or the
    /// index never recorded one in a git checkout.
    pub(crate) fn head_moved(&self) -> bool {
        self.head
            .as_deref()
            .is_some_and(|head| head != self.indexed_head)
    }

    pub(crate) fn is_current(&self) -> bool {
        !self.corrupt && !self.head_moved() && !self.old_format && self.files() == 0
    }

    /// "at commit 4885a5da; HEAD is now c52b0047" / "3 files changed on
    /// disk since the index" / both.
    pub(crate) fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.head_moved() {
            let head = self.head.as_deref().unwrap_or_default();
            parts.push(if self.indexed_head.is_empty() {
                format!("the index records no commit; HEAD is {}", short(head))
            } else {
                format!(
                    "the index was built at commit {}; HEAD is now {}",
                    short(&self.indexed_head),
                    short(head)
                )
            });
        } else if self.old_format {
            parts.push("the index is in an older format (before Stele 2.6)".to_string());
        }
        let files = self.files();
        if files > 0 {
            parts.push(format!(
                "{files} file{} changed, deleted or added on disk since",
                if files == 1 { "" } else { "s" }
            ));
        }
        parts.join("; ")
    }

    /// Files changed, gone or added.
    pub(crate) fn files(&self) -> usize {
        self.changed.len() + self.gone.len() + self.added.len()
    }
}

/// What HEAD and the files on disk say beside a list of indexed documents.
#[derive(Debug, Default)]
pub(crate) struct Disk {
    pub head: Option<String>,
    pub changed: Vec<String>,
    pub gone: Vec<String>,
    pub added: Vec<String>,
}

/// Read HEAD in the checkout at `project`, and list each folder that holds
/// one of `docs` (paths as `collect` keys them under `cwd`): which changed
/// size or mtime, which are gone, which files of an indexed kind are new
/// there (less `skipped`). Needs no `Engine`, so a CLI lookup runs it on
/// its own thread while the store loads.
pub(crate) fn look(
    project: &Path,
    cwd: &Path,
    rooted: bool,
    docs: &[Document],
    skipped: &HashSet<String>,
) -> Disk {
    let mut disk = Disk {
        head: gitindex::head_commit(project),
        ..Disk::default()
    };
    // The indexed files of each folder, by file name (borrowed from the
    // document paths: nothing is allocated per document).
    let mut folders: HashMap<&Path, HashMap<&OsStr, &Document>> = HashMap::new();
    for doc in docs {
        let path = Path::new(&doc.path);
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        folders.entry(dir).or_default().insert(name, doc);
    }
    for (dir, mut docs) in folders {
        let dir = cwd.join(dir);
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let Some(doc) = docs.remove(name.as_os_str()) else {
                    if kind.is_file() && new_candidate(&name) {
                        let rel = key_of(cwd, rooted, &dir.join(&name));
                        if !skipped.contains(&rel) {
                            disk.added.push(rel);
                        }
                    }
                    continue;
                };
                // A listing gives a link's own stamp; the index has the
                // target's.
                let meta = if kind.is_symlink() {
                    fs::metadata(dir.join(&name))
                } else {
                    entry.metadata()
                };
                match meta {
                    Ok(meta) if meta.len() == doc.size && mtime_ns(&meta) == doc.mtime_ns => {}
                    Ok(_) => disk.changed.push(doc.path.clone()),
                    Err(_) => disk.gone.push(doc.path.clone()),
                }
            }
        }
        // Not listed (or the folder is gone).
        disk.gone
            .extend(docs.into_values().map(|doc| doc.path.clone()));
    }
    disk
}

/// The document path `collect` gives the file at `abs`.
fn key_of(cwd: &Path, rooted: bool, abs: &Path) -> String {
    if rooted {
        super::rel_of(cwd, abs)
    } else {
        super::absolute_text(cwd, &abs.to_string_lossy())
    }
}

impl Engine {
    /// Compare the index with HEAD and with the files on disk (see the
    /// module notes). An overlay re-checks its worktree on every call and
    /// an empty index is built by the first lookup, so both are current.
    pub(crate) fn drift(&self) -> Drift {
        if self.store.corrupt_error().is_some() {
            return Drift {
                corrupt: true,
                ..Drift::default()
            };
        }
        if self.overlay || self.store.state.documents.is_empty() {
            return Drift {
                indexed_head: self.store.state.indexed_head.clone(),
                ..Drift::default()
            };
        }
        let disk = look(
            &self.project_dir(),
            &self.cwd,
            self.rooted,
            &self.store.state.documents,
            &self.not_indexed.borrow(),
        );
        self.drift_from(disk)
    }

    /// The drift `disk` shows against this index; `disk` was looked at
    /// over this index's own documents (a CLI lookup looks while its store
    /// loads, `Engine::open_lookup`).
    pub(crate) fn drift_from(&self, disk: Disk) -> Drift {
        Drift {
            indexed_head: self.store.state.indexed_head.clone(),
            head: disk.head,
            changed: disk.changed,
            gone: disk.gone,
            added: disk.added,
            old_format: !self.store.is_ephemeral()
                && !self.store.state.documents.is_empty()
                && !self.store.has_summary(),
            corrupt: self.store.corrupt_error().is_some(),
        }
    }

    /// The paths a refresh indexes: after HEAD moved, the folders (and
    /// top-level files) the index covers; else the changed files and the
    /// folders with new files (walked with the index's ignore rules).
    pub(crate) fn refresh_paths(&self, drift: &Drift) -> Vec<String> {
        if drift.corrupt {
            return super::progress::source_folders(&self.project_dir());
        }
        if drift.head_moved() || drift.old_format {
            let roots = self.indexed_roots();
            if !roots.is_empty() {
                return roots;
            }
        }
        let mut paths = drift.changed.clone();
        for added in &drift.added {
            let folder = match Path::new(added).parent() {
                Some(parent) if !parent.as_os_str().is_empty() => {
                    parent.to_string_lossy().into_owned()
                }
                _ => continue,
            };
            if !paths.contains(&folder) {
                paths.push(folder);
            }
        }
        paths
    }

    /// Bring the index up to date with `drift`, within `budget` when one is
    /// given. `Ok` holds the note for the reply (`index_refreshed`) and
    /// whether the refresh finished; one that ran out of time has saved
    /// what it indexed, and the next index of the same paths skips it.
    pub(crate) fn refresh(
        &mut self,
        drift: &Drift,
        budget: Option<Duration>,
    ) -> Result<Refreshed, String> {
        if let Some(err) = self.store.corrupt_error() {
            return Err(format!(
                "corrupt store ({err}); refusing to auto-rebuild (run `stele-context warm --force` or `stele-context index --force`)"
            ));
        }
        let started = Instant::now();
        let paths = self.refresh_paths(drift);
        let mut indexed = 0usize;
        let before: HashSet<String> = self
            .store
            .state
            .documents
            .iter()
            .map(|doc| doc.path.clone())
            .collect();
        if !paths.is_empty() {
            let earlier = self.progress.take();
            if let Some(budget) = budget {
                self.attach_progress(std::sync::Arc::new(Progress::new(
                    "refresh", &paths, budget, None,
                )));
            }
            // Pre-2.6 stores (missing summary.json) force a full re-index so
            // unchanged mtime/size files still re-extract symbols and metadata.
            let result = self.index(&paths, drift.old_format);
            self.progress = earlier;
            let result = result?;
            indexed = count(&result, "indexed");
            if crate::store::field_of(&result, "stopped").is_some() {
                return Ok(Refreshed {
                    note: format!(
                        "{}; indexed {indexed} changed files in {} ms, more remain.",
                        drift.describe(),
                        started.elapsed().as_millis()
                    ),
                    paths,
                    finished: false,
                });
            }
        }
        // Gone files the index call did not drop (a gone top-level file, a
        // folder deleted whole, or no HEAD move).
        let gone: Vec<String> = self
            .store
            .state
            .documents
            .iter()
            .filter(|doc| !self.cwd.join(&doc.path).exists())
            .map(|doc| doc.path.clone())
            .collect();
        if !gone.is_empty() {
            for path in &gone {
                self.drop_path(path);
            }
            self.rebuild_bm25();
            if let Err(err) = self.store.save(
                "refresh",
                &Value::object(vec![("removed", Value::Int(gone.len() as i64))]),
            ) {
                self.rollback_to_disk();
                return Err(err);
            }
        } else if drift.old_format && !self.store.has_summary() {
            // Upgrade pre-2.6 stores on disk even when no file changed.
            if let Err(err) = self.store.save(
                "refresh",
                &Value::object(vec![("upgraded", Value::Bool(true))]),
            ) {
                self.rollback_to_disk();
                return Err(err);
            }
        }
        // New files the walk left out (ignored) are not offered again.
        {
            let have: HashSet<&str> = self
                .store
                .state
                .documents
                .iter()
                .map(|doc| doc.path.as_str())
                .collect();
            let mut skipped = self.not_indexed.borrow_mut();
            for path in &drift.added {
                if !have.contains(path.as_str()) {
                    skipped.insert(path.clone());
                }
            }
        }
        let removed = before.len()
            - self
                .store
                .state
                .documents
                .iter()
                .filter(|doc| before.contains(&doc.path))
                .count();
        let ms = started.elapsed().as_millis();
        let what = if drift.head_moved() {
            if drift.indexed_head.is_empty() {
                "The index recorded no commit".to_string()
            } else {
                format!(
                    "The index was behind HEAD (built at {}, HEAD is {})",
                    short(&drift.indexed_head),
                    short(drift.head.as_deref().unwrap_or_default())
                )
            }
        } else if drift.old_format {
            "The index was in an older format (before Stele 2.6)".to_string()
        } else {
            let files = drift.files();
            format!(
                "{files} file{} changed, deleted or added on disk since the index",
                if files == 1 { "" } else { "s" }
            )
        };
        Ok(Refreshed {
            note: format!(
                "{what}; refreshed it in {ms} ms ({indexed} file{} indexed, {removed} removed).",
                if indexed == 1 { "" } else { "s" }
            ),
            paths,
            finished: true,
        })
    }

    /// The index's facts for a reply that answers from an index behind the
    /// project: what it was built from, where HEAD is, and the fix.
    pub(crate) fn behind_value(&self, drift: &Drift, why: &str, fix: &str) -> Value {
        let summary = self.store.state.summary();
        let indexed_at = match crate::store::field_of(&summary, "indexed_at") {
            Some(Value::Float(at)) => Some(*at),
            _ => None,
        };
        let mut pairs = vec![(
            "warning",
            Value::string(format!(
                "This answer comes from an index that is behind the project ({}): {why}. Do not take a missing result as proof; run {fix}, then ask again.",
                drift.describe()
            )),
        )];
        pairs.push((
            "indexed_head",
            if drift.indexed_head.is_empty() {
                Value::Null
            } else {
                Value::string(short(&drift.indexed_head))
            },
        ));
        pairs.push((
            "indexed_ago",
            indexed_at
                .map(|at| Value::string(ago(super::now_f64() - at)))
                .unwrap_or(Value::Null),
        ));
        pairs.push((
            "head",
            drift
                .head
                .as_deref()
                .map(|head| Value::string(short(head)))
                .unwrap_or(Value::Null),
        ));
        // The names every tool with a map uses for its age and lag.
        pairs.push((
            "analysed_at",
            indexed_at
                .map(|at| Value::string(crate::readiness::iso_utc(at)))
                .unwrap_or(Value::Null),
        ));
        let mut behind_commits = if drift.head_moved() {
            Value::Null
        } else {
            Value::Int(0)
        };
        if drift.head_moved() && !drift.indexed_head.is_empty() {
            if let Some((back, ahead)) = commits_between(
                &self.project_dir(),
                &drift.indexed_head,
                drift.head.as_deref().unwrap_or_default(),
            ) {
                behind_commits = Value::Int(ahead as i64);
                pairs.push(("commits_ahead_of_index", Value::Int(ahead as i64)));
                if back > 0 {
                    pairs.push(("commits_only_in_index", Value::Int(back as i64)));
                }
            }
        }
        pairs.push(("behind_commits", behind_commits));
        pairs.push(("files_changed", Value::Int(drift.files() as i64)));
        pairs.push(("fix", Value::string(fix)));
        Value::object(pairs)
    }
}

/// What a refresh before a lookup adds to the reply.
pub(crate) enum Before {
    /// `index_refreshed`: the note.
    Refreshed(String),
    /// `index_behind`: the refresh failed; the answer is from the old index.
    Behind(Value),
}

impl Before {
    pub(crate) fn apply(self, value: &mut Value) {
        match self {
            Before::Refreshed(note) => {
                if let Value::Object(pairs) = value {
                    pairs.push(("index_refreshed".to_string(), Value::string(note)));
                }
            }
            Before::Behind(behind) => mark_behind(value, behind),
        }
    }
}

impl Engine {
    /// The fix an answer from an index behind names: an index of the
    /// folders it covers (incremental, so it also catches what the stat
    /// pass cannot see).
    pub(crate) fn refresh_fix_paths(&self, drift: &Drift) -> Vec<String> {
        let roots = self.indexed_roots();
        if roots.is_empty() {
            self.refresh_paths(drift)
        } else {
            roots
        }
    }

    /// The CLI and HTTP form: refresh with no time limit before a lookup.
    /// None when the index is current. `fix` renders the index call.
    pub(crate) fn refresh_before(&mut self, fix: impl Fn(&[String]) -> String) -> Option<Before> {
        let drift = self.drift();
        self.refresh_for(drift, fix)
    }

    /// `refresh_before` with the drift already measured (`open_lookup`).
    pub(crate) fn refresh_for(
        &mut self,
        drift: Drift,
        fix: impl Fn(&[String]) -> String,
    ) -> Option<Before> {
        if drift.is_current() {
            return None;
        }
        Some(match self.refresh(&drift, None) {
            Ok(done) => Before::Refreshed(done.note),
            Err(message) => {
                let fix = fix(&self.refresh_fix_paths(&drift));
                Before::Behind(self.behind_value(
                    &drift,
                    &format!("refreshing it failed ({message})"),
                    &fix,
                ))
            }
        })
    }
}

/// Put `index_behind` first in a reply that answers from an index behind
/// the project, and start its `guidance` (a "not found") with the same
/// fact, so neither reads as "this does not exist".
pub(crate) fn mark_behind(value: &mut Value, behind: Value) {
    let Value::Object(pairs) = value else {
        return;
    };
    let warning = crate::store::string_field(&behind, "warning");
    let behind_commits = crate::store::field_of(&behind, "behind_commits").cloned();
    let analysed_at = crate::store::field_of(&behind, "analysed_at").cloned();
    for (key, slot) in pairs.iter_mut() {
        if key == "guidance" {
            if let Value::String(text) = slot {
                *text = format!("{warning} {text}");
            }
        }
    }
    if let Some(at) = analysed_at {
        if !pairs.iter().any(|(k, _)| k == "analysed_at") {
            pairs.insert(0, ("analysed_at".to_string(), at));
        }
    }
    if let Some(commits) = behind_commits {
        if !pairs.iter().any(|(k, _)| k == "behind_commits") {
            pairs.insert(0, ("behind_commits".to_string(), commits));
        }
    }
    pairs.insert(0, ("index_behind".to_string(), behind));
}

/// A file name the index would take: a supported extension, not hidden.
fn new_candidate(name: &OsString) -> bool {
    let name = name.to_string_lossy();
    if name.starts_with('.') {
        return false;
    }
    let ext = crate::chunk::extension_of(&name);
    crate::walk::is_supported_extension(&ext.to_ascii_lowercase())
}

fn count(result: &Value, key: &str) -> usize {
    match crate::store::field_of(result, key) {
        Some(Value::Array(rows)) => rows.len(),
        _ => 0,
    }
}

/// (commits only in `from`, commits only in `to`), from `git rev-list
/// --left-right --count`. Run only for an answer that could not be
/// refreshed; None without git.
pub(crate) fn commits_between(root: &Path, from: &str, to: &str) -> Option<(usize, usize)> {
    let output = crate::root::git_readonly_in(root)
        .arg("-C")
        .arg(root)
        .args(["rev-list", "--left-right", "--count"])
        .arg(format!("{from}...{to}"))
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.split_whitespace();
    let back = parts.next()?.parse().ok()?;
    let ahead = parts.next()?.parse().ok()?;
    Some((back, ahead))
}

#[cfg(test)]
mod tests;
