//! Index jobs of the MCP server (2.6, the suite's contract C6).
//!
//! `index` runs as a job on its own thread with its own handle on the store,
//! so the server keeps answering while it works. The call still blocks until
//! the job ends by default (the host moves a long call to the background and
//! tells the agent when it returns); `waitSeconds` returns early with the
//! `job_id`, and `job_status {job_id, waitSeconds}` waits for it (until it
//! ends by default) or, with `waitSeconds: 0`, reads its progress at once.
//!
//! One job runs at a time. While it runs, tools that read the index answer
//! with an error naming the job instead of blocking on the store. A job has
//! a time limit (`STELE_JOB_LIMIT_SECONDS`, default 6 hours); at the limit,
//! or when the server shuts down, it stops after the current file and saves
//! what it indexed. Nothing outlives the server: the job is a thread of it.

use crate::engine::progress::Progress;
use crate::engine::Engine;
use crate::json::Value;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Six hours: the cap of a job and of a wait for one.
pub(crate) const LONGEST: Duration = Duration::from_secs(6 * 3600);

/// Finished jobs kept for `job_status`.
const KEPT: usize = 8;

struct Running {
    id: String,
    origin: &'static str,
    progress: Arc<Progress>,
    done: Receiver<Result<Value, String>>,
    handle: Option<JoinHandle<()>>,
}

#[derive(Clone)]
struct Finished {
    id: String,
    origin: &'static str,
    paths: Vec<String>,
    outcome: Result<Value, String>,
    stopped: Option<String>,
    seconds: u64,
    done: usize,
    total: usize,
}

pub(crate) struct Jobs {
    /// How long a first lookup waits for the index it starts.
    pub(crate) first_wait: Duration,
    running: Option<Running>,
    finished: Vec<Finished>,
    counter: u64,
    limit: Duration,
}

/// What a wait saw.
pub(crate) enum Waited {
    Ended,
    StillRunning,
    Unknown,
}

impl Jobs {
    pub(crate) fn new() -> Jobs {
        let limit = std::env::var("STELE_JOB_LIMIT_SECONDS")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .filter(|secs| *secs > 0)
            .map(Duration::from_secs)
            .unwrap_or(LONGEST);
        Jobs {
            first_wait: super::first_index_wait(),
            running: None,
            finished: Vec::new(),
            counter: 0,
            limit,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_limit(limit: Duration) -> Jobs {
        let mut jobs = Jobs::new();
        jobs.limit = limit;
        jobs
    }

    /// The running job's id and progress line.
    pub(crate) fn running(&mut self) -> Option<(String, String)> {
        self.reap();
        self.running
            .as_ref()
            .map(|run| (run.id.clone(), run.progress.line()))
    }

    /// The paths of the running job.
    pub(crate) fn running_paths(&self) -> Vec<String> {
        self.running
            .as_ref()
            .map(|run| run.progress.paths.clone())
            .unwrap_or_default()
    }

    /// Start indexing `paths` for the store `engine` uses. `agent` is the
    /// server's agent id when the index should take its usual index-time
    /// locks (an `index` call), empty for a first-use build. `Err` holds the
    /// id of the job already running.
    pub(crate) fn start(
        &mut self,
        engine: &Engine,
        paths: &[String],
        force: bool,
        agent: &str,
        origin: &'static str,
    ) -> Result<String, String> {
        if let Some((id, _)) = self.running() {
            return Err(id);
        }
        self.counter += 1;
        let id = format!("index-{}-{}", std::process::id(), self.counter);
        let progress = Arc::new(Progress::new(&id, paths, self.limit, Some(&engine.storage)));
        let (sender, done) = mpsc::channel();
        let cwd = engine.cwd.clone();
        let storage = engine.storage.clone();
        let owned_paths = paths.to_vec();
        let agent = agent.to_string();
        let shared = Arc::clone(&progress);
        let handle = std::thread::Builder::new()
            .name(format!("stele-{id}"))
            .spawn(move || {
                let outcome = Engine::open_at(cwd, storage).and_then(|mut engine| {
                    if !agent.is_empty() {
                        engine.remember_server_agent(&agent);
                    }
                    engine.attach_progress(Arc::clone(&shared));
                    engine.index(&owned_paths, force)
                });
                shared.finish();
                let _ = sender.send(outcome);
            })
            .map_err(|err| format!("could not start the index job: {err}"))?;
        self.running = Some(Running {
            id: id.clone(),
            origin,
            progress,
            done,
            handle: Some(handle),
        });
        Ok(id)
    }

    /// Move a job that has ended to the finished list.
    fn reap(&mut self) {
        let ended = match &self.running {
            Some(run) => match run.done.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("the index job stopped without a result".to_string()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            },
            None => None,
        };
        if let Some(outcome) = ended {
            self.finish(outcome);
        }
    }

    fn finish(&mut self, outcome: Result<Value, String>) {
        let Some(mut run) = self.running.take() else {
            return;
        };
        if let Some(handle) = run.handle.take() {
            let _ = handle.join();
        }
        self.finished.push(Finished {
            id: run.id,
            origin: run.origin,
            paths: run.progress.paths.clone(),
            outcome,
            stopped: run.progress.stopped(),
            seconds: run.progress.elapsed().as_secs(),
            done: run.progress.done(),
            total: run.progress.total(),
        });
        if self.finished.len() > KEPT {
            self.finished.remove(0);
        }
    }

    /// Wait up to `max` for job `id`; `tick` runs about once a second with
    /// the job's progress while it runs.
    pub(crate) fn wait(
        &mut self,
        id: &str,
        max: Duration,
        mut tick: impl FnMut(&Progress),
    ) -> Waited {
        self.reap();
        if self.finished.iter().any(|job| job.id == id) {
            return Waited::Ended;
        }
        let is_running = self.running.as_ref().is_some_and(|run| run.id == id);
        if !is_running {
            return Waited::Unknown;
        }
        let until = Instant::now() + max.min(LONGEST);
        loop {
            let now = Instant::now();
            if now >= until {
                return Waited::StillRunning;
            }
            let step = (until - now).min(Duration::from_secs(1));
            let received = match &self.running {
                Some(run) => run.done.recv_timeout(step),
                None => return Waited::Ended,
            };
            match received {
                Ok(outcome) => {
                    self.finish(outcome);
                    return Waited::Ended;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.finish(Err("the index job stopped without a result".to_string()));
                    return Waited::Ended;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(run) = &self.running {
                        tick(&run.progress);
                    }
                }
            }
        }
    }

    /// The C6 answer for job `id`: `job_id`, `status`, `summary`, progress,
    /// and the index result once it completed. `next` is the call to make.
    pub(crate) fn status(&mut self, id: &str, hints: &super::hints::Hints) -> Value {
        self.reap();
        if let Some(run) = self.running.as_ref().filter(|run| run.id == id) {
            let wait = format!(
                "{} job_id=\"{id}\" (waits until it ends; call it once, do not poll)",
                hints.name("job_status")
            );
            return Value::object(vec![
                ("job_id", Value::string(id)),
                ("status", Value::string("running")),
                (
                    "summary",
                    Value::string(format!(
                        "Indexing {}: {}",
                        run.progress.paths.join(", "),
                        run.progress.line()
                    )),
                ),
                (
                    "progress",
                    progress_of(
                        run.progress.done(),
                        run.progress.total(),
                        run.progress.elapsed().as_secs(),
                    ),
                ),
                ("next", Value::string(wait)),
            ]);
        }
        let Some(job) = self.finished.iter().find(|job| job.id == id).cloned() else {
            return Value::object(vec![
                ("job_id", Value::string(id)),
                ("status", Value::string("not_found")),
                (
                    "summary",
                    Value::string(format!(
                        "No job {id} in this server (it keeps the last {KEPT}; a restart forgets them). Check the index with {}.",
                        hints.name("doctor")
                    )),
                ),
            ]);
        };
        let rerun = hints.index_call(&job.paths);
        let mut pairs = vec![("job_id", Value::string(&job.id))];
        match (&job.outcome, &job.stopped) {
            (Err(message), _) => {
                pairs.push(("status", Value::string("failed")));
                pairs.push((
                    "summary",
                    Value::string(format!(
                        "Index failed after {} s: {message}. Fix the cause, then run {rerun}.",
                        job.seconds
                    )),
                ));
            }
            (Ok(result), Some(reason)) => {
                pairs.push(("status", Value::string("cancelled")));
                pairs.push((
                    "summary",
                    Value::string(format!(
                        "Index stopped after {}/{} files ({reason}). What was indexed is saved; run {rerun} to finish (indexed files are skipped).",
                        job.done, job.total
                    )),
                ));
                pairs.push(("result", result.clone()));
            }
            (Ok(result), None) => {
                pairs.push(("status", Value::string("completed")));
                pairs.push(("summary", Value::string(done_line(result, job.seconds))));
                pairs.push(("result", result.clone()));
            }
        }
        pairs.push(("progress", progress_of(job.done, job.total, job.seconds)));
        if job.origin == "first use" {
            pairs.push((
                "started_by",
                Value::string("the first lookup on an empty index"),
            ));
        }
        Value::object(pairs)
    }

    /// Stop the running job after its current file and wait for it to save.
    pub(crate) fn shutdown(&mut self) {
        if let Some(run) = &self.running {
            run.progress.cancel("the server shut down");
        }
        if let Some(mut run) = self.running.take() {
            if let Some(handle) = run.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn progress_of(done: usize, total: usize, seconds: u64) -> Value {
    Value::object(vec![
        ("files_done", Value::Int(done as i64)),
        ("files_total", Value::Int(total as i64)),
        ("elapsed_seconds", Value::Int(seconds as i64)),
    ])
}

fn count(value: &Value, key: &str) -> i64 {
    match crate::store::field_of(value, key) {
        Some(Value::Array(rows)) => rows.len() as i64,
        Some(Value::Int(number)) => *number,
        _ => 0,
    }
}

/// "Indexed 1017 files (7966 chunks) in 129 s; 3 unchanged."
pub(crate) fn done_line(result: &Value, seconds: u64) -> String {
    let indexed = count(result, "indexed").max(count(result, "indexed_count"));
    let skipped = count(result, "skipped").max(count(result, "skipped_count"));
    format!(
        "Indexed {indexed} files ({} chunks) in {seconds} s; {skipped} unchanged.",
        count(result, "total_chunks")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::groups::Selection;

    fn hints() -> super::super::hints::Hints {
        super::super::hints::Hints::with(None, false, Selection::parse(None, None).unwrap(), "lite")
    }

    fn project(tag: &str, files: usize) -> (std::path::PathBuf, Engine) {
        let root = crate::test_dir(&format!("jobs-{tag}"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".stele-context.toml"), "# test\n").unwrap();
        for at in 0..files {
            std::fs::write(
                root.join("src").join(format!("f{at}.rs")),
                format!("pub fn item_{at}() -> u32 {{\n    {at}\n}}\n"),
            )
            .unwrap();
        }
        let mut engine = Engine::open_at(root.clone(), root.join(".stele-context")).unwrap();
        engine.release_store();
        (root, engine)
    }

    #[test]
    fn a_job_runs_reports_and_is_found_afterwards() {
        let (root, mut engine) = project("run", 5);
        let mut jobs = Jobs::new();
        let id = jobs
            .start(&engine, &["src".to_string()], false, "", "index")
            .unwrap();
        // A second start while it runs names the running job.
        if let Err(running) = jobs.start(&engine, &["src".to_string()], false, "", "index") {
            assert_eq!(running, id);
        }
        assert!(matches!(
            jobs.wait(&id, Duration::from_secs(60), |_| {}),
            Waited::Ended
        ));
        let status = jobs.status(&id, &hints());
        assert_eq!(crate::store::string_field(&status, "status"), "completed");
        assert!(crate::store::string_field(&status, "summary").starts_with("Indexed 5 files"));
        // The server's own engine sees the job's work.
        engine.reacquire_store().unwrap();
        assert_eq!(engine.document_count(), 5);
        engine.release_store();
        // No heartbeat is left behind.
        assert!(!engine.storage.join("store").join("job.json").exists());
        let unknown = jobs.status("index-0-0", &hints());
        assert_eq!(crate::store::string_field(&unknown, "status"), "not_found");
        drop(engine);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_job_past_its_limit_is_cancelled_and_keeps_its_work() {
        let (root, engine) = project("limit", 3);
        let mut jobs = Jobs::with_limit(Duration::from_millis(0));
        let id = jobs
            .start(&engine, &["src".to_string()], false, "", "index")
            .unwrap();
        jobs.wait(&id, Duration::from_secs(60), |_| {});
        let status = jobs.status(&id, &hints());
        assert_eq!(crate::store::string_field(&status, "status"), "cancelled");
        let summary = crate::store::string_field(&status, "summary");
        assert!(summary.contains("time limit"), "{summary}");
        assert!(summary.contains("index paths=[\"src\"]"), "{summary}");
        drop(engine);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_early_return_says_running_and_names_job_status() {
        let (root, engine) = project("early", 40);
        let mut jobs = Jobs::new();
        let id = jobs
            .start(&engine, &["src".to_string()], false, "", "index")
            .unwrap();
        let early = jobs.status(&id, &hints());
        let state = crate::store::string_field(&early, "status");
        if state == "running" {
            let next = crate::store::string_field(&early, "next");
            assert!(
                next.starts_with(&format!("job_status job_id=\"{id}\"")),
                "{next}"
            );
        } else {
            assert_eq!(state, "completed");
        }
        jobs.shutdown();
        assert!(jobs.running().is_none());
        drop(engine);
        let _ = std::fs::remove_dir_all(&root);
    }
}
