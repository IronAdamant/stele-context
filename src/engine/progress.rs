//! Index jobs (2.6): progress, stopping, the heartbeat file `ready` reads,
//! and the folders a first index covers.
//!
//! A job's thread runs `Engine::index` with a `Progress` attached. Each file
//! ticks the counter; the loop stops early when the job is cancelled or its
//! time limit passes, and what was indexed by then is saved, so the next
//! index call skips those files. About once a second the job writes
//! `store/job.json` (id, process, counts, times); it is removed when the
//! job ends. `ready` reports `building` while that file is fresh.

use crate::json::{self, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The heartbeat file under `<storage>/store/`.
pub const JOB_FILE: &str = "job.json";

/// A heartbeat older than this belongs to a job that is gone (its process
/// was killed): `ready` no longer reports it as building.
pub const HEARTBEAT_FRESH_SECS: f64 = 30.0;

pub struct Progress {
    pub job_id: String,
    pub paths: Vec<String>,
    started: Instant,
    started_at: f64,
    deadline: Instant,
    total: AtomicUsize,
    done: AtomicUsize,
    cancel: AtomicBool,
    reason: Mutex<Option<String>>,
    heartbeat: Option<PathBuf>,
    last_beat: Mutex<Option<Instant>>,
}

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs_f64())
        .unwrap_or(0.0)
}

impl Progress {
    /// `heartbeat` is the storage directory whose `store/job.json` this job
    /// keeps fresh; `None` writes nothing.
    pub fn new(
        job_id: &str,
        paths: &[String],
        limit: Duration,
        heartbeat: Option<&Path>,
    ) -> Progress {
        let started = Instant::now();
        let deadline = started
            .checked_add(limit)
            .unwrap_or_else(|| started + Duration::from_secs(3600));
        Progress {
            job_id: job_id.to_string(),
            paths: paths.to_vec(),
            started,
            started_at: now_secs(),
            deadline,
            total: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            cancel: AtomicBool::new(false),
            reason: Mutex::new(None),
            heartbeat: heartbeat.map(|storage| storage.join("store").join(JOB_FILE)),
            last_beat: Mutex::new(None),
        }
    }

    pub fn set_total(&self, total: usize) {
        self.total.store(total, Ordering::SeqCst);
        self.beat(true);
    }

    pub fn total(&self) -> usize {
        self.total.load(Ordering::SeqCst)
    }

    pub fn done(&self) -> usize {
        self.done.load(Ordering::SeqCst)
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// One file finished.
    pub fn tick(&self) {
        self.done.fetch_add(1, Ordering::SeqCst);
        self.beat(false);
    }

    /// True when the loop must stop now: cancelled, or past the time limit.
    pub fn should_stop(&self) -> bool {
        if !self.cancel.load(Ordering::SeqCst) && Instant::now() >= self.deadline {
            self.cancel(&format!(
                "time limit of {} s reached",
                (self.deadline - self.started).as_secs()
            ));
        }
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn cancel(&self, reason: &str) {
        if let Ok(mut slot) = self.reason.lock() {
            if slot.is_none() {
                *slot = Some(reason.to_string());
            }
        }
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Why the job stopped early, when it did.
    pub fn stopped(&self) -> Option<String> {
        if !self.cancel.load(Ordering::SeqCst) {
            return None;
        }
        self.reason.lock().ok().and_then(|slot| slot.clone())
    }

    /// "340/1017 files, 52 s, about 2 min left" (the estimate once a file
    /// is done: the pace so far over the files still to do).
    pub fn line(&self) -> String {
        let total = self.total();
        let elapsed = self.elapsed();
        let secs = elapsed.as_secs();
        let done = self.done();
        if total == 0 {
            format!("listing files, {secs} s")
        } else if done == 0 || done >= total {
            format!("{done}/{total} files, {secs} s")
        } else {
            let left = elapsed.as_secs_f64() * (total - done) as f64 / done as f64;
            format!(
                "{done}/{total} files, {secs} s, about {} left",
                crate::readiness::ago(left.max(1.0))
            )
        }
    }

    fn beat(&self, force: bool) {
        let Some(path) = &self.heartbeat else {
            return;
        };
        let Ok(mut last) = self.last_beat.lock() else {
            return;
        };
        if !force && last.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
        let body = Value::object(vec![
            ("job_id", Value::string(&self.job_id)),
            ("pid", Value::Int(std::process::id() as i64)),
            (
                "paths",
                Value::Array(self.paths.iter().map(Value::string).collect()),
            ),
            ("started_at", Value::Float(self.started_at)),
            ("updated_at", Value::Float(now_secs())),
            ("done", Value::Int(self.done() as i64)),
            ("total", Value::Int(self.total() as i64)),
        ]);
        let _ = fs::write(path, json::to_string(&body));
    }

    /// The job ended: its heartbeat goes.
    pub fn finish(&self) {
        if let Some(path) = &self.heartbeat {
            let _ = fs::remove_file(path);
        }
    }
}

/// A running job seen through its heartbeat file, for `ready`.
pub struct Heartbeat {
    pub job_id: String,
    pub done: i64,
    pub total: i64,
    pub started_at: f64,
}

/// The heartbeat of `<storage>/store/job.json` when it is fresh.
pub fn read_heartbeat(storage: &Path, now: f64) -> Option<Heartbeat> {
    let text = fs::read_to_string(storage.join("store").join(JOB_FILE)).ok()?;
    let value = json::parse(&text).ok()?;
    let number = |key: &str| match crate::store::field_of(&value, key) {
        Some(Value::Float(at)) => *at,
        Some(Value::Int(at)) => *at as f64,
        _ => 0.0,
    };
    if now - number("updated_at") > HEARTBEAT_FRESH_SECS {
        return None;
    }
    Some(Heartbeat {
        job_id: crate::store::string_field(&value, "job_id"),
        done: number("done") as i64,
        total: number("total") as i64,
        started_at: number("started_at"),
    })
}

/// File extensions of programming languages: a top-level folder holding a
/// tracked file with one of these is a source folder.
const SOURCE_EXTS: &[&str] = &[
    "rs", "py", "pyw", "pyx", "js", "jsx", "ts", "tsx", "mjs", "cjs", "java", "kt", "kts", "scala",
    "c", "h", "cc", "cpp", "cxx", "hpp", "hxx", "cs", "go", "rb", "php", "swift", "sh", "bash",
    "zsh", "lua", "zig", "dart", "ex", "exs", "erl", "hs", "ml", "fs", "vue", "svelte", "sql", "m",
    "mm", "jl", "nim", "wgsl", "glsl", "hlsl",
];

fn is_source(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| SOURCE_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// What a first index covers: the project's top-level folders that hold
/// tracked source files, and its tracked top-level source files, from the
/// git index (read, not run). Without git, or when git tracks no source
/// file, the whole project (`.`).
pub fn source_folders(root: &Path) -> Vec<String> {
    let Some(index) = super::gitindex::GitIndex::read(root) else {
        return vec![".".to_string()];
    };
    let mut out: Vec<String> = Vec::new();
    for path in index.paths() {
        if !is_source(path) {
            continue;
        }
        let top = path.split('/').next().unwrap_or(path);
        if top.starts_with('.') || out.iter().any(|seen| seen == top) {
            continue;
        }
        if root.join(top).exists() {
            out.push(top.to_string());
        }
    }
    if out.is_empty() {
        return vec![".".to_string()];
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_cancel_and_says_why() {
        let progress = Progress::new("j1", &[".".to_string()], Duration::from_secs(60), None);
        progress.set_total(3);
        progress.tick();
        assert!(!progress.should_stop());
        assert_eq!(progress.line().split(',').next(), Some("1/3 files"));
        progress.cancel("cancelled by the caller");
        assert!(progress.should_stop());
        assert_eq!(
            progress.stopped().as_deref(),
            Some("cancelled by the caller")
        );
    }

    #[test]
    fn stops_at_the_time_limit() {
        let progress = Progress::new("j2", &[], Duration::from_millis(0), None);
        assert!(progress.should_stop());
        assert!(progress.stopped().unwrap().contains("time limit"));
    }

    #[test]
    fn heartbeat_is_written_read_and_removed() {
        let storage = crate::test_dir("progress-heartbeat");
        fs::create_dir_all(storage.join("store")).unwrap();
        let progress = Progress::new(
            "j3",
            &["src".to_string()],
            Duration::from_secs(60),
            Some(&storage),
        );
        progress.set_total(10);
        let seen = read_heartbeat(&storage, now_secs()).expect("fresh heartbeat");
        assert_eq!(seen.job_id, "j3");
        assert_eq!(seen.total, 10);
        assert!(
            read_heartbeat(&storage, now_secs() + 120.0).is_none(),
            "stale"
        );
        progress.finish();
        assert!(read_heartbeat(&storage, now_secs()).is_none());
        let _ = fs::remove_dir_all(&storage);
    }

    #[test]
    fn source_folders_come_from_tracked_code() {
        let root = crate::test_dir("progress-sources");
        for dir in ["crates/a/src", "docs", "tools", ".github"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let files = [
            ("crates/a/src/lib.rs", "pub fn a() {}\n"),
            ("docs/guide.md", "# guide\n"),
            ("tools/run.py", "print(1)\n"),
            (".github/ci.sh", "echo\n"),
            ("build.rs", "fn main() {}\n"),
        ];
        let mut entries = Vec::new();
        for (rel, text) in files {
            fs::write(root.join(rel), text).unwrap();
            entries.push((rel, root.join(rel), 1u8));
        }
        assert_eq!(source_folders(&root), vec![".".to_string()], "no git yet");
        fs::create_dir_all(root.join(".git")).unwrap();
        let listed: Vec<(&str, &Path, u8)> = entries
            .iter()
            .map(|(rel, abs, oid)| (*rel, abs.as_path(), *oid))
            .collect();
        super::super::gitindex::write_for_test(&root.join(".git").join("index"), &listed, 0);
        assert_eq!(
            source_folders(&root),
            vec![
                "build.rs".to_string(),
                "crates".to_string(),
                "tools".to_string()
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }
}
