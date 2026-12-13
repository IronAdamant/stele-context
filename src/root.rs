//! Project root and storage directory.
//!
//! The nearest `.git` (file or directory, so worktrees count) or
//! `.stele-context.toml` wins. With neither, storage is `~/.stele-context`.

use crate::config::Config;
use std::env;
use std::path::{Path, PathBuf};

/// `Path.resolve()`: symlinks and Windows 8.3 short names expanded, as
/// 1.5.2 resolves its working directory. The verbatim prefix Windows adds
/// (`\\?\`) is dropped so the text stays an ordinary path.
pub fn resolved(path: &Path) -> PathBuf {
    let Ok(real) = std::fs::canonicalize(path) else {
        return path.to_path_buf();
    };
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
        return Ok(path.to_path_buf());
    }
    if let Some(path) = &config.storage_dir {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("STELE_CONTEXT_STORAGE_DIR") {
        return Ok(PathBuf::from(path));
    }
    if let Some(root) = project_root {
        return Ok(root.join(".stele-context"));
    }
    home_dir()
        .map(|home| home.join(".stele-context"))
        .ok_or_else(|| "HOME is unset and no project root was found".to_string())
}

/// Build a read-only `git` command that never takes optional locks or prompts
/// for credentials (`--no-optional-locks` + `GIT_OPTIONAL_LOCKS=0`, PA-03 #144).
pub(crate) fn git_readonly() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("--no-optional-locks")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null());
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
    let rel = storage.strip_prefix(project_root).ok().or_else(|| {
        let res_root = resolved(project_root);
        let res_storage = resolved(storage);
        res_storage
            .strip_prefix(&res_root)
            .ok()
            .map(|_| Path::new(""))
    });
    let rel_str = match rel {
        Some(path) if !path.as_os_str().is_empty() => path.to_string_lossy().replace('\\', "/"),
        Some(_) => {
            let res_root = resolved(project_root);
            let res_storage = resolved(storage);
            match res_storage.strip_prefix(&res_root) {
                Ok(p) if !p.as_os_str().is_empty() => p.to_string_lossy().replace('\\', "/"),
                _ => return,
            }
        }
        None => return,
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
}
