//! Project root and storage directory.
//!
//! The nearest `.git` (file or directory, so worktrees count) or
//! `.stele-context.toml` wins. With neither, storage is `~/.stele-context`.

use crate::config::Config;
use crate::git_autocrlf::system_gitconfig_autocrlf;
pub(crate) use crate::root_guards::{
    confine_config_storage_dir, validate_path_within_root, validate_safe_file_path,
    validate_safe_filename_token, validate_storage_path,
};
use std::env;
use std::path::{Path, PathBuf};

fn strip_verbatim(real: PathBuf) -> PathBuf {
    if cfg!(windows) {
        let text = real.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    real
}

/// `Path.resolve()`: symlinks and Windows 8.3 short names expanded, as
/// 1.5.2 resolves its working directory. The verbatim prefix Windows adds
/// (`\\?\`) is dropped so the text stays an ordinary path. When `path` does
/// not exist yet, resolves its longest existing ancestor and re-attaches the
/// remaining components (so macOS `/tmp/...` matches `/private/tmp/...`).
pub fn resolved(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return strip_verbatim(real);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if let Ok(real_parent) = std::fs::canonicalize(parent) {
            let mut out = strip_verbatim(real_parent);
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        cur = parent;
    }
    path.to_path_buf()
}

pub fn home_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        env::var_os("USERPROFILE").map(PathBuf::from)
    } else {
        env::var_os("HOME").map(PathBuf::from)
    }
}

pub fn detect_project_root(start: &Path) -> Option<PathBuf> {
    let start = if start.is_absolute() {
        start.to_path_buf()
    } else {
        env::current_dir().ok()?.join(start)
    };
    for dir in start.ancestors() {
        if dir.join(".git").exists() || dir.join(".stele-context.toml").is_file() {
            return Some(dir.to_path_buf());
        }
    }
    None
}

/// Returns `true` when `path` is a symlink or a Windows NTFS reparse point / junction.
pub(crate) fn is_symlink_or_junction(path: &Path, file_type: Option<&std::fs::FileType>) -> bool {
    if file_type.is_some_and(std::fs::FileType::is_symlink) {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() || (meta.file_attributes() & 0x0400) != 0 {
                return true;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        if file_type.is_some() {
            return false;
        }
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }
}

pub(crate) fn normalized_slash(path: &Path) -> String {
    let s = crate::velum::root::strip_verbatim_prefix(path)
        .to_string_lossy()
        .replace('\\', "/");
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

/// Segment-aware containment check (`candidate` equals or sits inside `root`),
/// case-insensitive on Windows so drive casing never mismatches and `C:/repo`
/// never matches sibling `C:/repo2`.
pub(crate) fn path_is_within(root: &Path, candidate: &Path) -> bool {
    let r = normalized_slash(root);
    let c = normalized_slash(candidate);
    if cfg!(windows) {
        let rl = r.to_ascii_lowercase();
        let cl = c.to_ascii_lowercase();
        if cl == rl {
            return true;
        }
        let prefix = if rl.ends_with('/') {
            rl
        } else {
            format!("{rl}/")
        };
        cl.starts_with(&prefix)
    } else {
        if c == r {
            return true;
        }
        let prefix = if r.ends_with('/') { r } else { format!("{r}/") };
        c.starts_with(&prefix)
    }
}

/// Canonicalizes `candidate` and returns `Some(resolved)` only when it lies inside `canon_root`.
pub(crate) fn canonical_within_root(canon_root: &Path, candidate: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(candidate).ok()?;
    let clean = resolved(&real);
    path_is_within(canon_root, &clean).then_some(clean)
}

/// Dynamically resolve a validated project root from an optional per-call
/// `candidate` (falling back to `fallback_cwd`), preferring the nearest git
/// repository root via `velum::root::discover_git_root`.
///
/// Hard-refuses `$HOME` (`USERPROFILE`, `HOME`, `C:\Users\*`, `/Users/*`,
/// `/home/*`, `/root`), filesystem roots (`C:\`, `/`), Windows device paths,
/// and Windows NTFS ADS unless `allow_home_root == true` (device paths and
/// ADS remain unconditionally rejected).
pub fn resolve_project_root(
    candidate: Option<&Path>,
    fallback_cwd: &Path,
    allow_home_root: bool,
) -> Result<PathBuf, String> {
    let raw = candidate.unwrap_or(fallback_cwd);
    validate_safe_file_path(raw)?;
    let sanitized =
        crate::velum::root::validate_root_path(raw, allow_home_root).map_err(|e| e.to_string())?;
    match crate::velum::root::discover_git_root(&sanitized, allow_home_root) {
        Ok(git_root) => Ok(git_root),
        Err(crate::velum::root::RootError::NotGitRepo(_)) => {
            // Non-git project directory (e.g. `.stele-context.toml` or explicit folder):
            // prefer nearest `.stele-context.toml` if valid, else return the sanitized dir.
            let abs = if sanitized.is_absolute() {
                sanitized.clone()
            } else {
                env::current_dir()
                    .map(|cwd| crate::velum::root::strip_verbatim_prefix(&cwd.join(&sanitized)))
                    .unwrap_or_else(|_| sanitized.clone())
            };
            crate::velum::root::validate_root_path(&abs, allow_home_root)
                .map_err(|e| e.to_string())?;
            for dir in abs.ancestors() {
                if dir.join(".stele-context.toml").is_file() {
                    return crate::velum::root::validate_root_path(dir, allow_home_root)
                        .map_err(|e| e.to_string());
                }
            }
            Ok(resolved(&abs))
        }
        Err(err) => Err(err.to_string()),
    }
}

/// The git common directory of the checkout that holds `start`: the
/// `.git` directory of a main checkout, or the one a linked worktree's
/// `.git` file points to through its `commondir`. None outside git.
pub fn git_common_dir(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        let git = dir.join(".git");
        let Ok(meta) = std::fs::metadata(&git) else {
            continue;
        };
        if meta.is_dir() {
            return Some(resolved(&git));
        }
        let text = std::fs::read_to_string(&git).ok()?;
        let rest = text.trim().strip_prefix("gitdir:")?;
        let gitdir = PathBuf::from(rest.trim());
        let gitdir = if gitdir.is_absolute() {
            gitdir
        } else {
            dir.join(gitdir)
        };
        return Some(match std::fs::read_to_string(gitdir.join("commondir")) {
            Ok(common) => resolved(&gitdir.join(common.trim())),
            Err(_) => resolved(&gitdir),
        });
    }
    None
}

/// True when the checkout at `root` is a linked git worktree (its `.git`
/// is a file).
pub fn is_linked_worktree(root: &Path) -> bool {
    std::fs::metadata(root.join(".git")).is_ok_and(|meta| meta.is_file())
}

pub fn resolve_storage_dir(
    flag: Option<&Path>,
    config: &Config,
    project_root: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(path) = flag {
        validate_storage_path(path)?;
        return Ok(path.to_path_buf());
    }
    if let Some(path) = &config.storage_dir {
        let root =
            project_root.ok_or_else(|| "config storage_dir requires a project root".to_string())?;
        return confine_config_storage_dir(root, path);
    }
    if let Some(path) = env::var_os("STELE_CONTEXT_STORAGE_DIR") {
        let p = PathBuf::from(path);
        validate_storage_path(&p)?;
        return Ok(p);
    }
    if let Some(root) = project_root {
        let default_dir = root.join(".stele-context");
        if is_symlink_or_junction(&default_dir, None) {
            return Err(format!(
                "unsafe storage_dir '{}': symlink or junction rejected",
                default_dir.display()
            ));
        }
        return Ok(default_dir);
    }
    home_dir()
        .map(|home| home.join(".stele-context"))
        .ok_or_else(|| "HOME is unset and no project root was found".to_string())
}

/// Locate the system `git` binary strictly from fixed trusted OS paths (never
/// consulting `PATH` and never executing `.cmd`/`.bat` shims).
pub(crate) fn system_git() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let sys_dir = windows_system_dir()?;
        let drive = windows_drive_prefix(&sys_dir)?;
        let candidates = [
            format!(r"{drive}\Program Files\Git\cmd\git.exe"),
            format!(r"{drive}\Program Files\Git\mingw64\bin\git.exe"),
            format!(r"{drive}\Program Files\Git\bin\git.exe"),
            format!(r"{drive}\Program Files (x86)\Git\cmd\git.exe"),
            format!(r"{drive}\Program Files (x86)\Git\bin\git.exe"),
        ];
        candidates.into_iter().map(PathBuf::from).find(|cand| {
            std::fs::symlink_metadata(cand)
                .map(|m| !is_symlink_or_junction(cand, Some(&m.file_type())) && m.is_file())
                .unwrap_or(false)
        })
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        const CANDIDATES: &[&str] = &[
            "/usr/bin/git",
            "/bin/git",
            "/usr/local/bin/git",
            "/opt/homebrew/bin/git",
            "/run/current-system/sw/bin/git",
        ];
        for cand in CANDIDATES {
            let path = Path::new(cand);
            if let Ok(meta) = std::fs::metadata(path) {
                if meta.is_file()
                    && meta.uid() == 0
                    && (meta.mode() & 0o022) == 0
                    && (meta.mode() & 0o111) != 0
                {
                    return Some(path.to_path_buf());
                }
            }
        }
        None
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

#[cfg(windows)]
fn windows_system_dir() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
    }

    let mut buf = vec![0u16; 260];
    // SAFETY: `buf` is a writable UTF-16 buffer of `buf.len()` code units.
    let mut len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return None;
    }
    if (len as usize) >= buf.len() {
        buf.resize(len as usize + 1, 0);
        // SAFETY: `buf` was resized to the required UTF-16 length reported by Windows.
        len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || (len as usize) >= buf.len() {
            return None;
        }
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
}

#[cfg(windows)]
fn windows_drive_prefix(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:", bytes[0] as char))
    } else {
        None
    }
}

fn trusted_git_path(git_bin: &Path) -> std::ffi::OsString {
    #[cfg(windows)]
    {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(parent) = git_bin.parent() {
            dirs.push(crate::velum::root::strip_verbatim_prefix(parent));
        }
        if let Some(sys_dir) = windows_system_dir() {
            dirs.push(crate::velum::root::strip_verbatim_prefix(&sys_dir));
        }
        env::join_paths(dirs).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(parent) = git_bin.parent() {
            dirs.push(parent.to_path_buf());
        }
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/bin"));
        env::join_paths(dirs).unwrap_or_default()
    }
}

const fn null_device() -> &'static str {
    #[cfg(windows)]
    {
        "NUL"
    }
    #[cfg(not(windows))]
    {
        "/dev/null"
    }
}

const fn nonexistent_git() -> &'static str {
    #[cfg(windows)]
    {
        r"\\?\nonexistent-trusted-git.exe"
    }
    #[cfg(not(windows))]
    {
        "/nonexistent/trusted/git"
    }
}

/// Build a hardened read-only `git` command using the trusted OS `git` binary:
/// scrubs ALL inherited `GIT_*` env vars case-insensitively, pins `PATH` to
/// trusted OS directories, disables system/global configs and `core.fsmonitor`,
/// preserves safe Windows `core.autocrlf` when unset in local `.git/config`
/// (`C2-E2E-1`), and never falls back to `PATH` `.cmd`/`.bat` shims (`C1-RT-4`).
pub fn git_readonly() -> std::process::Command {
    git_readonly_for(env::current_dir().ok().as_deref())
}

/// Repo-aware variant of [`git_readonly`] that checks `repo_root`'s local
/// `.git/config` (including linked worktrees) before applying the trusted
/// Windows `<GitInstallDir>/etc/gitconfig` `core.autocrlf` fallback (`C2-E2E-1`).
pub fn git_readonly_in(repo_root: &Path) -> std::process::Command {
    git_readonly_for(Some(repo_root))
}

fn git_readonly_for(repo_root: Option<&Path>) -> std::process::Command {
    let git_bin = system_git();
    let mut cmd = match &git_bin {
        Some(path) => std::process::Command::new(crate::velum::root::strip_verbatim_prefix(path)),
        None => std::process::Command::new(nonexistent_git()),
    };
    for (k, _) in env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(&k);
        }
    }
    if let Some(path) = &git_bin {
        cmd.env("PATH", trusted_git_path(path));
    }
    cmd.arg("--no-optional-locks")
        .args(["-c", "core.fsmonitor=false"]);
    #[cfg(windows)]
    if let Some(val) = git_bin
        .as_deref()
        .and_then(|bin| system_gitconfig_autocrlf(bin, repo_root))
    {
        cmd.args(["-c", &format!("core.autocrlf={val}")]);
    }
    #[cfg(not(windows))]
    let _ = (
        repo_root,
        system_gitconfig_autocrlf as fn(&Path, Option<&Path>) -> Option<&'static str>,
    );
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device())
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Prevent git subprocesses spawned from background workers from allocating a console
        // or leaking Windows Terminal ConPTY 0x800700e8 errors.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Ensure a project-local storage cache (e.g. `.stele-context/`) is listed in
/// `<git-common-dir>/info/exclude` so git never flags rebuildable cache files
/// as untracked (#153 / Bonus #9). Only called when writing/opting in to a
/// store; never called on read-only paths.
pub(crate) fn ensure_git_exclude(project_root: &Path, storage: &Path) {
    let Some(common) = git_common_dir(project_root) else {
        return;
    };
    if !common.is_dir() {
        return;
    }
    let rel_str = if let Ok(path) = storage.strip_prefix(project_root) {
        path.to_string_lossy().replace('\\', "/")
    } else {
        let res_root = resolved(project_root);
        let res_storage = resolved(storage);
        match res_storage.strip_prefix(&res_root) {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => return,
        }
    };
    let clean = rel_str.trim_matches('/');
    if clean.is_empty() {
        return;
    }
    let entry = format!("{clean}/");
    let info_dir = common.join("info");
    let exclude = info_dir.join("exclude");
    let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
    let already = existing.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#') && trimmed.trim_matches('/') == clean
    });
    if already {
        return;
    }
    if std::fs::create_dir_all(&info_dir).is_err() {
        return;
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&entry);
    updated.push('\n');
    let _ = std::fs::write(&exclude, updated);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn marker_and_git_walk_up() {
        let root = crate::test_dir("root");
        let _ = fs::remove_dir_all(&root);
        let nested = root.join("a").join("b");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join(".stele-context.toml"), "").unwrap();
        let found = detect_project_root(&nested).unwrap();
        assert_eq!(found, root);
        fs::create_dir_all(nested.join(".git")).unwrap();
        let nearer = detect_project_root(&nested).unwrap();
        assert_eq!(nearer, nested);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_git_exclude_is_idempotent_and_scoped() {
        let root = crate::test_dir("git-exclude");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".git/info")).unwrap();
        let exclude = root.join(".git/info/exclude");
        fs::write(&exclude, "# existing\n*.tmp").unwrap();
        ensure_git_exclude(&root, &root.join(".stele-context"));
        let first = fs::read_to_string(&exclude).unwrap();
        assert_eq!(first, "# existing\n*.tmp\n.stele-context/\n");
        // Calling twice does not duplicate the entry.
        ensure_git_exclude(&root, &root.join(".stele-context"));
        assert_eq!(fs::read_to_string(&exclude).unwrap(), first);
        // External storage directory outside the repo is not added.
        let outside = crate::test_dir("git-exclude-outside");
        ensure_git_exclude(&root, &outside);
        assert_eq!(fs::read_to_string(&exclude).unwrap(), first);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_git_exclude_handles_nonexistent_storage_under_symlinked_parent() {
        let base = crate::test_dir("git-exclude-symlink");
        let _ = fs::remove_dir_all(&base);
        let real_repo = base.join("real-repo");
        fs::create_dir_all(real_repo.join(".git/info")).unwrap();
        let link_repo = base.join("link-repo");
        std::os::unix::fs::symlink(&real_repo, &link_repo).unwrap();

        let canonical_root = resolved(&real_repo);
        let nonexistent_storage = link_repo.join(".stele-context");
        assert!(!nonexistent_storage.exists());

        ensure_git_exclude(&canonical_root, &nonexistent_storage);
        let exclude = fs::read_to_string(real_repo.join(".git/info/exclude")).unwrap();
        assert!(
            exclude.lines().any(|l| l.trim() == ".stele-context/"),
            "expected .stele-context/ in exclude, got: {exclude:?}"
        );
        let _ = fs::remove_dir_all(&base);
    }
}
