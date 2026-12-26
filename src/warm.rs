//! Fast incremental `--warm` / `warm` pre-warming for SessionStart and CLI.
//!
//! First-principles design:
//! - Hard-refuses `$HOME` and filesystem roots via `crate::root::resolve_project_root`
//!   unless `--allow-home-root` is explicitly passed.
//! - If another Stele process already holds a fresh build heartbeat (`job.json`),
//!   exits 0 immediately with a structured non-error `status: "indexing"` /
//!   `health: "INDEXING"` envelope instead of contending or erroring.
//! - With `--background`, spawns a detached child `stele-context warm` process
//!   with `Stdio::null()` so `SessionStart` hooks return in milliseconds.
//! - Without `--background`, runs a fast incremental `mtime` / `.git/HEAD`
//!   refresh (or initial source-folder build) bounded by optional `--wait-ms`;
//!   if an initial cold build exceeds `--wait-ms`, hands off cleanly to a
//!   detached background continuation and returns non-error `status: "indexing"`.

use crate::contract::{ErrorBody, Response, EXIT_ERROR};
use crate::engine::progress;
use crate::engine::Engine;
use crate::json::Value;
use crate::velum::health::HealthState;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Options controlling `stele-context warm` / `stele-context --warm`.
pub struct WarmOptions<'a> {
    pub cwd: &'a Path,
    pub project_root: Option<&'a Path>,
    pub allow_home_root: bool,
    pub storage_flag: Option<&'a Path>,
    pub background: bool,
    pub wait_ms: Option<u64>,
    pub force: bool,
    pub human: bool,
}

fn multi_project_container_count(dir: &Path) -> Option<usize> {
    if dir.ancestors().any(|a| a.join(".git").exists()) {
        return None;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return None;
    };
    let mut git_children = 0usize;
    let mut project_children = 0usize;
    for ent in rd.flatten().take(256) {
        let name = ent.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let child = ent.path();
        if child.join(".git").exists() {
            git_children += 1;
            project_children += 1;
        } else if [
            "Cargo.toml",
            "package.json",
            "pyproject.toml",
            "go.mod",
            "pom.xml",
        ]
        .iter()
        .any(|m| child.join(m).is_file())
        {
            project_children += 1;
        }
    }
    if git_children >= 2 || project_children >= 3 {
        Some(project_children)
    } else {
        None
    }
}

struct WarmLockGuard(PathBuf);
impl Drop for WarmLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const WARM_LOCK_STALE_SECS: u64 = 180;

fn try_acquire_warm_lock(storage: &Path) -> Option<WarmLockGuard> {
    use std::io::Write;
    let store_dir = storage.join("store");
    let _ = std::fs::create_dir_all(&store_dir);
    let lock = store_dir.join("warm.lock");
    for attempt in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "pid={}", std::process::id());
                return Some(WarmLockGuard(lock));
            }
            Err(_) if attempt == 0 => {
                let stale = std::fs::metadata(&lock)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age.as_secs() >= WARM_LOCK_STALE_SECS);
                if stale {
                    let _ = std::fs::remove_file(&lock);
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

/// Execute `stele-context warm` / `--warm`.
pub fn run(opts: WarmOptions<'_>) -> Response {
    let started = Instant::now();
    let project = match crate::root::resolve_project_root(
        opts.project_root,
        opts.cwd,
        opts.allow_home_root,
    ) {
        Ok(root) => root,
        Err(msg) => {
            return Response::failure(
                "warm",
                EXIT_ERROR,
                ErrorBody::new(
                    "refused_root",
                    msg,
                    "pass --project-root <git-repo> or --allow-home-root",
                ),
            );
        }
    };

    if let Some(child_count) = multi_project_container_count(&project) {
        return Response::failure(
            "warm",
            EXIT_ERROR,
            ErrorBody::new(
                "container_root",
                format!(
                    "project_root looks like a multi-project container ({child_count} child projects); refusing to walk multiple repositories"
                ),
                "pass --project-root <child-repo>",
            ),
        );
    }

    let config = crate::config::Config::load_at(Some(&project));
    let storage = match crate::root::resolve_storage_dir(opts.storage_flag, &config, Some(&project))
    {
        Ok(path) => path,
        Err(msg) => {
            return Response::failure(
                "warm",
                EXIT_ERROR,
                ErrorBody::new("storage", msg, "pass --storage-dir"),
            );
        }
    };

    // Never duplicate an already running build: report non-error INDEXING.
    if let Some(beat) = progress::read_heartbeat(&storage, progress::now_secs()) {
        let progress_str = if beat.total > 0 {
            format!("{}/{} files", beat.done, beat.total)
        } else {
            "listing files".to_string()
        };
        return emit_warm(
            opts.human,
            indexing_value(
                &project,
                &beat.job_id,
                &progress_str,
                started.elapsed().as_millis() as i64,
            ),
        );
    }

    let Some(warm_lock) = try_acquire_warm_lock(&storage) else {
        return emit_warm(
            opts.human,
            indexing_value(
                &project,
                "warm-locked",
                "another stele-context warm is already running",
                started.elapsed().as_millis() as i64,
            ),
        );
    };

    if opts.background {
        drop(warm_lock);
        return match spawn_detached_warm(
            &project,
            opts.storage_flag,
            opts.allow_home_root,
            opts.force,
        ) {
            Ok(pid) => emit_warm(
                opts.human,
                indexing_value(
                    &project,
                    &format!("warm-{pid}"),
                    "detached background warm started",
                    started.elapsed().as_millis() as i64,
                ),
            ),
            Err(msg) => Response::failure(
                "warm",
                EXIT_ERROR,
                ErrorBody::new("spawn_failed", msg, "run stele-context warm synchronously"),
            ),
        };
    }

    // Clamp wait_ms to 6 hours so `Instant::now() + budget` can never overflow.
    const MAX_WARM_WAIT_MS: u64 = 6 * 3600 * 1000;
    let budget = opts
        .wait_ms
        .map(|ms| Duration::from_millis(ms.min(MAX_WARM_WAIT_MS)));
    let snapshot_path = storage.join("store").join("snapshot.json");
    let snapshot_corrupt = snapshot_path.is_file()
        && crate::store::Store::validate_snapshot_file(&snapshot_path).is_err();
    if snapshot_corrupt {
        if !opts.force {
            return Response::failure(
                "warm",
                EXIT_ERROR,
                ErrorBody::new(
                    "corrupt_store",
                    "corrupt snapshot.json; refusing to overwrite without --force",
                    "run `stele-context warm --force` or `stele-context index --force` to rebuild",
                ),
            );
        }
        // Explicit `--force` rebuild: drop corrupt/truncated snapshot artifacts and rebuild cleanly.
        let store_dir = storage.join("store");
        let _ = std::fs::remove_file(&snapshot_path);
        let _ = std::fs::remove_file(store_dir.join(crate::store::SUMMARY_FILE));
        let _ = std::fs::remove_file(store_dir.join("signatures.bin"));
    }
    let has_store = !snapshot_corrupt && crate::store::Store::exists_on_disk(&storage);

    if has_store {
        let (mut engine, drift) = match Engine::open_lookup(project.clone(), Some(&storage)) {
            Ok(pair) => pair,
            Err(msg) => {
                return Response::failure(
                    "warm",
                    EXIT_ERROR,
                    ErrorBody::new("storage", msg, "check storage permissions"),
                );
            }
        };
        if drift.is_current() {
            let docs = engine.document_count() as i64;
            let health = if docs > 0 {
                HealthState::Ready
            } else {
                HealthState::ReadyEmpty
            };
            let syms = crate::store::int_field(&engine.summary(), "symbols");
            return emit_warm(
                opts.human,
                ready_value(
                    &project,
                    health,
                    docs,
                    syms,
                    false,
                    "index already current",
                    started.elapsed().as_millis() as i64,
                ),
            );
        }
        match engine.refresh(&drift, budget) {
            Ok(done) if done.finished => {
                let docs = engine.document_count() as i64;
                let health = if docs > 0 {
                    HealthState::Ready
                } else {
                    HealthState::ReadyEmpty
                };
                let syms = crate::store::int_field(&engine.summary(), "symbols");
                return emit_warm(
                    opts.human,
                    ready_value(
                        &project,
                        health,
                        docs,
                        syms,
                        true,
                        &done.note,
                        started.elapsed().as_millis() as i64,
                    ),
                );
            }
            Ok(done) => {
                drop(engine);
                drop(warm_lock);
                let job_id = spawn_detached_warm(
                    &project,
                    opts.storage_flag,
                    opts.allow_home_root,
                    opts.force,
                )
                .map(|pid| format!("warm-{pid}"))
                .unwrap_or_else(|_| "warm-partial".to_string());
                return emit_warm(
                    opts.human,
                    indexing_value(
                        &project,
                        &job_id,
                        &done.note,
                        started.elapsed().as_millis() as i64,
                    ),
                );
            }
            Err(msg) => {
                return Response::failure(
                    "warm",
                    EXIT_ERROR,
                    ErrorBody::new("warm_failed", msg, "run stele-context index"),
                );
            }
        }
    }

    // Cold first build: index detected source folders, optionally bounded by wait_ms.
    let folders = progress::source_folders(&project);
    let mut engine = match Engine::open_at(project.clone(), storage.clone()) {
        Ok(engine) => engine,
        Err(msg) => {
            return Response::failure(
                "warm",
                EXIT_ERROR,
                ErrorBody::new("storage", msg, "check storage permissions"),
            );
        }
    };
    crate::root::ensure_git_exclude(&project, &storage);
    let job_id = format!("warm-{}", std::process::id());
    let limit = budget.unwrap_or(Duration::from_secs(3600));
    let prog = std::sync::Arc::new(progress::Progress::new(
        &job_id,
        &folders,
        limit,
        Some(&storage),
    ));
    engine.attach_progress(std::sync::Arc::clone(&prog));
    let res = engine.index(&folders, false);
    prog.finish();

    match res {
        Ok(val) => {
            if crate::store::field_of(&val, "stopped").is_some() {
                drop(engine);
                drop(warm_lock);
                let next_id = spawn_detached_warm(
                    &project,
                    opts.storage_flag,
                    opts.allow_home_root,
                    opts.force,
                )
                .map(|pid| format!("warm-{pid}"))
                .unwrap_or(job_id);
                return emit_warm(
                    opts.human,
                    indexing_value(
                        &project,
                        &next_id,
                        &prog.line(),
                        started.elapsed().as_millis() as i64,
                    ),
                );
            }
            let docs = engine.document_count() as i64;
            let health = if docs > 0 {
                HealthState::Ready
            } else {
                HealthState::ReadyEmpty
            };
            let syms = crate::store::int_field(&engine.summary(), "symbols");
            emit_warm(
                opts.human,
                ready_value(
                    &project,
                    health,
                    docs,
                    syms,
                    true,
                    &format!("built index ({docs} documents, {syms} symbols)"),
                    started.elapsed().as_millis() as i64,
                ),
            )
        }
        Err(msg) => Response::failure(
            "warm",
            EXIT_ERROR,
            ErrorBody::new("warm_failed", msg, "run stele-context index"),
        ),
    }
}

fn spawn_detached_warm(
    project: &Path,
    storage_flag: Option<&Path>,
    allow_home_root: bool,
    force: bool,
) -> Result<u32, String> {
    let exe: PathBuf = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("warm")
        .arg("--project-root")
        .arg(project)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if allow_home_root {
        cmd.arg("--allow-home-root");
    }
    if force {
        cmd.arg("--force");
    }
    if let Some(storage) = storage_flag {
        cmd.arg("--storage-dir").arg(storage);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW (without mutually exclusive DETACHED_PROCESS) avoids console
        // allocation and Windows Terminal ConPTY 0x800700e8 errors on background workers.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("spawn background warm: {e}"))?;
    Ok(child.id())
}

fn indexing_value(project: &Path, job_id: &str, progress: &str, elapsed_ms: i64) -> Value {
    Value::object(vec![
        ("status", Value::string("indexing")),
        ("health", Value::string(HealthState::Indexing.as_str())),
        ("tool", Value::string("stele")),
        ("project_root", Value::string(project.display().to_string())),
        ("job_id", Value::string(job_id)),
        ("progress", Value::string(progress)),
        ("elapsed_ms", Value::Int(elapsed_ms)),
    ])
}

fn ready_value(
    project: &Path,
    health: HealthState,
    documents: i64,
    symbols: i64,
    refreshed: bool,
    summary: &str,
    elapsed_ms: i64,
) -> Value {
    Value::object(vec![
        ("status", Value::string("ready")),
        ("health", Value::string(health.as_str())),
        ("tool", Value::string("stele")),
        ("project_root", Value::string(project.display().to_string())),
        ("documents", Value::Int(documents)),
        ("symbols", Value::Int(symbols)),
        ("refreshed", Value::Bool(refreshed)),
        ("summary", Value::string(summary)),
        ("elapsed_ms", Value::Int(elapsed_ms)),
    ])
}

fn emit_warm(human: bool, value: Value) -> Response {
    if human {
        Response::text(
            0,
            &format!(
                "{} ({}): {}",
                crate::store::string_field(&value, "health"),
                crate::store::string_field(&value, "status"),
                crate::store::string_field(&value, "summary")
                    .if_empty_else(|| crate::store::string_field(&value, "progress"))
            ),
        )
    } else {
        Response::success("warm", value)
    }
}

trait StrFallback {
    fn if_empty_else(self, fallback: impl FnOnce() -> String) -> String;
}

impl StrFallback for String {
    fn if_empty_else(self, fallback: impl FnOnce() -> String) -> String {
        if self.is_empty() {
            fallback()
        } else {
            self
        }
    }
}

/// CLI entrypoint for `stele-context ready [--json] [--project-root PATH] [--allow-home-root]`.
pub fn ready_cli(
    storage_flag: Option<&Path>,
    project_root: Option<&Path>,
    allow_home_root: bool,
    as_json: bool,
) -> Response {
    let fail = |message: String| {
        let mut response = Response::text(1, &message);
        response.code = 1;
        response
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => crate::root::resolved(&cwd),
        Err(err) => return fail(format!("ready: current directory: {err}")),
    };
    let target = match crate::root::resolve_project_root(project_root, &cwd, allow_home_root) {
        Ok(path) => path,
        Err(message) => {
            let err_ready = crate::readiness::Ready::plain(
                "error",
                message.clone(),
                Some("pass --project-root <git-repo> (or --allow-home-root)".to_string()),
            );
            return if as_json {
                Response::text(1, &crate::json::to_string(&err_ready.to_json()))
            } else {
                fail(format!("error: {message}"))
            };
        }
    };
    let root = crate::root::detect_project_root(&target);
    let config = crate::config::Config::load_at(root.as_deref());
    let storage = match crate::root::resolve_storage_dir(storage_flag, &config, root.as_deref()) {
        Ok(path) => path,
        Err(message) => return fail(format!("ready: {message}")),
    };
    let hints = crate::mcp::hints::Hints::current(root.as_deref().unwrap_or(&target));
    let opted_in = crate::engine::Engine::is_opted_in(&target, storage_flag);
    let ready = match crate::engine::overlay::auto_worktree(&target, storage_flag) {
        Some((main, _)) => crate::readiness::of_worktree(&main, &hints),
        None => {
            crate::readiness::of_storage_with(&storage, &root.unwrap_or(target), &hints, opted_in)
        }
    };
    let exit_code = if ready.health() == HealthState::Error {
        1
    } else {
        0
    };
    if as_json {
        Response::text(exit_code, &crate::json::to_string(&ready.to_json()))
    } else {
        let fix = ready
            .fix
            .as_deref()
            .map(|fix| format!("\nfix: {fix}"))
            .unwrap_or_default();
        Response::text(
            exit_code,
            &format!("{}: {}{fix}", ready.state, ready.summary),
        )
    }
}
