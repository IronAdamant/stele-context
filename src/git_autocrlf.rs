//! Pure-Rust Windows `core.autocrlf` lookup for hardened read-only git (`C2-E2E-1`).
//!
//! When `GIT_CONFIG_NOSYSTEM=1` disables system gitconfig for security (`C1-RT-4`),
//! standard Git for Windows CRLF checkouts lose `core.autocrlf=true` unless restored
//! safely. This module checks the repo's local `.git/config` (resolving linked
//! worktrees via `.git` `gitdir:` + `commondir` and optional `config.worktree`)
//! first; only when local config omits `core.autocrlf` does it read the allowlisted
//! value (`"true"` | `"false"` | `"input"`) from `<GitInstallDir>/etc/gitconfig`,
//! refusing symlinks/NTFS reparse points and capping file reads.

use crate::root::is_symlink_or_junction;
use std::path::{Path, PathBuf};

const MAX_GITCONFIG_BYTES: u64 = 256 * 1024;
const MAX_GITDIR_POINTER_BYTES: u64 = 8 * 1024;

fn read_regular_lossy_capped(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if is_symlink_or_junction(path, Some(&meta.file_type()))
        || !meta.is_file()
        || meta.len() > max_bytes
    {
        return None;
    }
    std::fs::read(path)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn is_non_reparse_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| !is_symlink_or_junction(path, Some(&m.file_type())) && m.is_dir())
        .unwrap_or(false)
}

fn parse_kv_for_key(line: &str, target_key: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(line.len());
    let mut in_quotes = false;
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if !in_quotes && matches!(ch, '#' | ';') {
            break;
        }
        if in_quotes && ch == '\\' {
            if let Some(next) = chars.next() {
                cleaned.push(next);
            }
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        cleaned.push(ch);
    }
    let trimmed = cleaned.trim();
    if let Some((key, val)) = trimmed.split_once('=') {
        return key
            .trim()
            .eq_ignore_ascii_case(target_key)
            .then(|| val.trim().to_ascii_lowercase());
    }
    // Git config treats a bare key with no `=` as boolean `true`.
    trimmed
        .eq_ignore_ascii_case(target_key)
        .then(|| "true".to_string())
}

/// Pure-Rust parser extracting the last `[section]` `target_key` setting from
/// gitconfig text, stripping leading UTF-8 BOM, ignoring subsections, and
/// supporting bare boolean keys (`MR2-S-15`).
fn parse_gitconfig_key(text: &str, section: &str, target_key: &str) -> Option<String> {
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut in_section = false;
    let mut last_value: Option<String> = None;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(after_open) = line.strip_prefix('[') {
            if let Some(end) = after_open.find(']') {
                in_section = after_open[..end].trim().eq_ignore_ascii_case(section);
                let trailing = after_open[end + 1..].trim();
                if in_section
                    && !trailing.is_empty()
                    && !trailing.starts_with('#')
                    && !trailing.starts_with(';')
                {
                    if let Some(val) = parse_kv_for_key(trailing, target_key) {
                        last_value = Some(val);
                    }
                }
            } else {
                in_section = false;
            }
            continue;
        }
        if in_section {
            if let Some(val) = parse_kv_for_key(line, target_key) {
                last_value = Some(val);
            }
        }
    }
    last_value
}

/// Pure-Rust parser extracting the last `[core]` `autocrlf` setting from gitconfig text.
pub(crate) fn parse_gitconfig_core_autocrlf(text: &str) -> Option<String> {
    parse_gitconfig_key(text, "core", "autocrlf")
}

/// Returns `true` when `[extensions]` enables `worktreeConfig` (`true`/`yes`/`on`/non-zero/bare).
fn parse_gitconfig_worktree_config_enabled(text: &str) -> bool {
    let Some(val) = parse_gitconfig_key(text, "extensions", "worktreeconfig") else {
        return false;
    };
    matches!(val.as_str(), "true" | "yes" | "on") || val.parse::<i64>().is_ok_and(|n| n != 0)
}

/// Returns `true` when the repo's local `.git/config` (resolving linked worktrees
/// via `.git` `gitdir:` + `commondir` and `config.worktree` in linked worktrees
/// or main worktrees when `extensions.worktreeConfig = true`) explicitly sets
/// `core.autocrlf`.
pub(crate) fn local_gitconfig_sets_autocrlf(repo_root: &Path) -> bool {
    for dir in repo_root.ancestors() {
        let dot_git = dir.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dot_git) else {
            continue;
        };
        if is_symlink_or_junction(&dot_git, Some(&meta.file_type())) {
            return false;
        }
        let (git_dir, common_dir) = if meta.is_dir() {
            (dot_git.clone(), dot_git)
        } else if meta.is_file() {
            let Some(text) = read_regular_lossy_capped(&dot_git, MAX_GITDIR_POINTER_BYTES) else {
                return false;
            };
            let trimmed = text.strip_prefix('\u{FEFF}').unwrap_or(&text).trim();
            let Some(rest) = trimmed.strip_prefix("gitdir:") else {
                return false;
            };
            let raw_gd = PathBuf::from(rest.trim());
            let gd = if raw_gd.is_absolute() {
                raw_gd
            } else {
                dir.join(raw_gd)
            };
            if !is_non_reparse_dir(&gd) {
                return false;
            }
            let cd =
                match read_regular_lossy_capped(&gd.join("commondir"), MAX_GITDIR_POINTER_BYTES) {
                    Some(rel) => {
                        let clean = rel.strip_prefix('\u{FEFF}').unwrap_or(&rel).trim();
                        let p = PathBuf::from(clean);
                        let joined = if p.is_absolute() { p } else { gd.join(p) };
                        if is_non_reparse_dir(&joined) {
                            joined
                        } else {
                            gd.clone()
                        }
                    }
                    None => gd.clone(),
                };
            (gd, cd)
        } else {
            return false;
        };
        let common_cfg = read_regular_lossy_capped(&common_dir.join("config"), MAX_GITCONFIG_BYTES);
        if common_cfg
            .as_deref()
            .and_then(parse_gitconfig_core_autocrlf)
            .is_some()
        {
            return true;
        }
        let worktree_cfg_enabled = common_cfg
            .as_deref()
            .is_some_and(parse_gitconfig_worktree_config_enabled);
        if (git_dir != common_dir || worktree_cfg_enabled)
            && read_regular_lossy_capped(&git_dir.join("config.worktree"), MAX_GITCONFIG_BYTES)
                .as_deref()
                .and_then(parse_gitconfig_core_autocrlf)
                .is_some()
        {
            return true;
        }
        return false;
    }
    false
}

/// Returns the allowlisted system `core.autocrlf` value (`"true"` | `"false"` |
/// `"input"`) from `<GitInstallDir>/etc/gitconfig` when `repo_root`'s local
/// `.git/config` does not explicitly set `core.autocrlf`.
pub(crate) fn system_gitconfig_autocrlf(
    git_bin: &Path,
    repo_root: Option<&Path>,
) -> Option<&'static str> {
    if repo_root.is_some_and(local_gitconfig_sets_autocrlf) {
        return None;
    }
    let bin_dir = git_bin.parent()?;
    for base in [bin_dir.parent(), bin_dir.parent().and_then(Path::parent)]
        .into_iter()
        .flatten()
    {
        let etc_dir = base.join("etc");
        if !is_non_reparse_dir(&etc_dir) {
            continue;
        }
        let Some(text) = read_regular_lossy_capped(&etc_dir.join("gitconfig"), MAX_GITCONFIG_BYTES)
        else {
            continue;
        };
        match parse_gitconfig_core_autocrlf(&text).as_deref() {
            Some("true") => return Some("true"),
            Some("false") => return Some("false"),
            Some("input") => return Some("input"),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bom_bare_boolean_and_worktree_extension_configs() {
        assert_eq!(
            parse_gitconfig_core_autocrlf("\u{FEFF}[core]\n\tautocrlf = false\n").as_deref(),
            Some("false")
        );
        assert_eq!(
            parse_gitconfig_core_autocrlf("\u{FEFF}[core]\n\tautocrlf\n").as_deref(),
            Some("true")
        );
        assert_eq!(
            parse_gitconfig_core_autocrlf("[core] autocrlf # inline\n").as_deref(),
            Some("true")
        );
        assert!(parse_gitconfig_worktree_config_enabled(
            "\u{FEFF}[extensions]\n\tworktreeConfig = true\n"
        ));
        assert!(parse_gitconfig_worktree_config_enabled(
            "[extensions]\n\tworktreeConfig\n"
        ));
        assert!(!parse_gitconfig_worktree_config_enabled(
            "[extensions]\n\tworktreeConfig = false\n"
        ));
    }

    #[test]
    fn main_worktree_config_worktree_requires_extensions_worktree_config() {
        let dir = crate::test_dir("mr2-s15-wtcfg");
        let git_dir = dir.join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(
            git_dir.join("config"),
            "[core]\n\trepositoryformatversion = 1\n",
        )
        .unwrap();
        std::fs::write(
            git_dir.join("config.worktree"),
            "\u{FEFF}[core]\n\tautocrlf = false\n",
        )
        .unwrap();
        assert!(
            !local_gitconfig_sets_autocrlf(&dir),
            "stray main-worktree config.worktree must be ignored without extensions.worktreeConfig"
        );

        std::fs::write(
            git_dir.join("config"),
            "\u{FEFF}[core]\n\trepositoryformatversion = 1\n[extensions]\n\tworktreeConfig = true\n",
        )
        .unwrap();
        assert!(
            local_gitconfig_sets_autocrlf(&dir),
            "main-worktree config.worktree must be honored when extensions.worktreeConfig = true"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
