//! Lexical and on-disk path-safety guards backing `crate::root`.
//!
//! Enforces strict confinement for project files, `.stele-context.toml`
//! `storage_dir` overrides, KV session tokens, and Windows device/ADS/NTFS
//! trailing-dot/junction protections before any OS I/O runs.

use crate::root::{canonical_within_root, is_symlink_or_junction, normalized_slash, resolved};
use std::path::{Path, PathBuf};

/// Returns `true` when a path segment names a forbidden internal directory
/// (`.git` or `.sigillum`), normalizing Windows NTFS trailing dots/spaces and
/// ASCII case (e.g. `.git.`, `.GIT `, `.sigillum.`).
pub(crate) fn is_blocked_internal_segment(seg: &str) -> bool {
    let trimmed = seg.trim_end_matches(['.', ' ']);
    trimmed.eq_ignore_ascii_case(".git") || trimmed.eq_ignore_ascii_case(".sigillum")
}

/// Returns `true` when a real filename segment (not `.` or `..`) ends with a
/// trailing dot or space, which NTFS silently strips to alias sibling paths.
pub(crate) fn has_trailing_dot_or_space(seg: &str) -> bool {
    !seg.is_empty() && seg != "." && seg != ".." && (seg.ends_with('.') || seg.ends_with(' '))
}

pub(crate) fn is_windows_reserved_device_name(seg: &str) -> bool {
    let no_ads = seg.split(':').next().unwrap_or(seg);
    let trimmed = no_ads.trim_end_matches([' ', '.']);
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "CLOCK$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validates a single safe filename token (e.g. KV `session_id` or `chunk_id`):
/// strictly ASCII `[A-Za-z0-9._-]`, non-empty, `<= 128` bytes, no path
/// separators, no `..`, no leading/trailing `.` or space, and no reserved DOS
/// device name.
pub(crate) fn validate_safe_filename_token(token: &str, label: &str) -> Result<(), String> {
    if token.is_empty() || token.len() > 128 {
        return Err(format!(
            "invalid {label}: must be 1..=128 safe filename characters"
        ));
    }
    if token == "."
        || token == ".."
        || token.contains("..")
        || token.starts_with('.')
        || token.ends_with('.')
        || token.ends_with(' ')
    {
        return Err(format!(
            "invalid {label}: traversal or dot-edge token rejected"
        ));
    }
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(format!(
            "invalid {label}: contains disallowed path or control characters"
        ));
    }
    if is_windows_reserved_device_name(token) {
        return Err(format!("invalid {label}: reserved device name rejected"));
    }
    Ok(())
}

/// Purely lexical guard rejecting empty paths, NUL bytes, Windows device namespaces
/// (`\\.\...`, non-filesystem `\\?\CON` / `\\?\GLOBALROOT\...`), reserved DOS device
/// names (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `CLOCK$`, `COM1`..`9`,
/// `LPT1`..`9`), and NTFS ADS BEFORE any OS read/metadata syscall can hang.
pub(crate) fn validate_safe_file_path(path: &Path) -> Result<(), String> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("invalid path: path is empty".to_string());
    }
    if raw.contains('\0') {
        return Err("invalid path: path contains NUL byte".to_string());
    }
    if trimmed.starts_with(r"\\.\") || trimmed.starts_with("//./") {
        return Err(format!(
            "unsafe device path rejected: '{raw}' (Windows device namespace)"
        ));
    }
    if trimmed.starts_with(r"\\?\") || trimmed.starts_with("//?/") {
        let rest = &trimmed[4..];
        let b = rest.as_bytes();
        let is_drive = b.len() >= 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/');
        let is_unc =
            b.len() >= 4 && b[..3].eq_ignore_ascii_case(b"UNC") && (b[3] == b'\\' || b[3] == b'/');
        if !is_drive && !is_unc {
            return Err(format!(
                "unsafe device path rejected: '{raw}' (non-filesystem verbatim namespace)"
            ));
        }
    }
    let looks_windows = cfg!(windows)
        || raw.contains('\\')
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':');
    if looks_windows && crate::velum::root::has_ntfs_ads(path) {
        return Err(format!(
            "unsafe NTFS alternate data stream rejected: '{raw}'"
        ));
    }
    for seg in path_segments_for_scan(path) {
        if !seg.is_empty() && is_windows_reserved_device_name(&seg) {
            return Err(format!(
                "unsafe device path rejected: '{raw}' contains reserved device name '{seg}'"
            ));
        }
    }
    Ok(())
}

fn path_segments_for_scan(path: &Path) -> Vec<String> {
    let stripped = crate::velum::root::strip_verbatim_prefix(path)
        .to_string_lossy()
        .into_owned();
    let scan = if let Some(after) = stripped.strip_prefix(r"\\") {
        after
    } else if stripped.len() >= 2
        && stripped.as_bytes()[0].is_ascii_alphabetic()
        && stripped.as_bytes()[1] == b':'
    {
        &stripped[2..]
    } else {
        stripped.as_str()
    };
    scan.split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Validates that a caller-supplied path stays strictly inside `root` both lexically
/// (no `..` escape, no out-of-root absolute path, no `.git`/`.sigillum` segments)
/// and on disk (no symlink or Windows NTFS junction resolving outside `root`).
pub(crate) fn validate_path_within_root(root: &Path, raw: &str) -> Result<PathBuf, String> {
    if raw.contains('\0') {
        return Err("invalid path: path contains NUL byte".to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(root.to_path_buf());
    }
    validate_safe_file_path(Path::new(trimmed))?;
    for seg in trimmed.split(['/', '\\']) {
        if is_blocked_internal_segment(seg) {
            return Err(format!(
                "path '{raw}' targets forbidden internal directory '{seg}'"
            ));
        }
    }

    let canon_root = resolved(root);
    let p = Path::new(trimmed);
    let candidate = if p.is_absolute() || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        if let Ok(rel) = p.strip_prefix(root) {
            root.join(rel)
        } else if let Some(real) = canonical_within_root(&canon_root, p) {
            let root_s = normalized_slash(&canon_root);
            let real_s = normalized_slash(&real);
            let rel = real_s
                .get(root_s.len()..)
                .map(|s| s.trim_start_matches('/'))
                .unwrap_or("");
            if rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(rel)
            }
        } else {
            return Err(format!(
                "path '{raw}' escapes project root '{}'",
                root.display()
            ));
        }
    } else {
        if trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
        {
            return Err(format!(
                "path '{raw}' escapes project root '{}'",
                root.display()
            ));
        }
        let mut parts: Vec<&str> = Vec::new();
        for seg in trimmed.split(['/', '\\']) {
            if seg.is_empty() || seg == "." {
                continue;
            }
            if seg == ".." {
                if parts.pop().is_none() {
                    return Err(format!(
                        "path traversal '{raw}' escapes project root '{}'",
                        root.display()
                    ));
                }
                continue;
            }
            parts.push(seg);
        }
        let mut joined = root.to_path_buf();
        for seg in parts {
            joined.push(seg);
        }
        joined
    };

    if let Ok(rel) = candidate.strip_prefix(root) {
        for comp in rel.components() {
            let seg = comp.as_os_str().to_string_lossy();
            if is_blocked_internal_segment(&seg) {
                return Err(format!(
                    "path '{raw}' targets forbidden internal directory '{seg}'"
                ));
            }
        }
    }

    // On-disk symlink/junction escape check.
    if candidate.exists() || is_symlink_or_junction(&candidate, None) {
        let Some(real) = canonical_within_root(&canon_root, &candidate) else {
            return Err(format!(
                "path '{raw}' escapes project root '{}' via symlink or junction",
                root.display()
            ));
        };
        if let Ok(rel) = real.strip_prefix(&canon_root) {
            for comp in rel.components() {
                let seg = comp.as_os_str().to_string_lossy();
                if is_blocked_internal_segment(&seg) {
                    return Err(format!(
                        "path '{raw}' resolves into forbidden internal directory '{seg}'"
                    ));
                }
            }
        }
    } else {
        let mut anc = candidate.parent();
        while let Some(dir) = anc {
            if dir.exists() || is_symlink_or_junction(dir, None) {
                let Some(real) = canonical_within_root(&canon_root, dir) else {
                    return Err(format!(
                        "path '{raw}' escapes project root '{}' via symlink or junction",
                        root.display()
                    ));
                };
                if let Ok(rel) = real.strip_prefix(&canon_root) {
                    for comp in rel.components() {
                        let seg = comp.as_os_str().to_string_lossy();
                        if is_blocked_internal_segment(&seg) {
                            return Err(format!(
                                "path '{raw}' resolves into forbidden internal directory '{seg}'"
                            ));
                        }
                    }
                }
                break;
            }
            anc = dir.parent();
        }
    }
    Ok(candidate)
}

/// Validates an operator-supplied `--storage-dir` or `STELE_CONTEXT_STORAGE_DIR`
/// path against device names, ADS, `.git`/`.sigillum` segments, trailing
/// dots/spaces, and symlink/junction targets (including existing ancestors
/// resolving into `.git`/`.sigillum` or reparse points).
pub(crate) fn validate_storage_path(path: &Path) -> Result<(), String> {
    validate_safe_file_path(path)?;
    for seg in path_segments_for_scan(path) {
        if is_blocked_internal_segment(&seg) {
            return Err(format!(
                "unsafe storage_dir '{}': forbidden internal directory segment '{seg}'",
                path.display()
            ));
        }
        if has_trailing_dot_or_space(&seg) {
            return Err(format!(
                "unsafe storage_dir '{}': trailing dot or space in segment '{seg}'",
                path.display()
            ));
        }
    }
    if is_symlink_or_junction(path, None) {
        return Err(format!(
            "unsafe storage_dir '{}': symlink or junction target rejected",
            path.display()
        ));
    }
    let mut deepest_checked = false;
    for anc in path.ancestors() {
        if anc.as_os_str().is_empty() || anc.parent().is_none() {
            break;
        }
        #[cfg(target_os = "macos")]
        if matches!(anc.to_str(), Some("/tmp" | "/var" | "/etc")) {
            continue;
        }
        if is_symlink_or_junction(anc, None) {
            return Err(format!(
                "unsafe storage_dir '{}': symlink or junction ancestor '{}' rejected",
                path.display(),
                anc.display()
            ));
        }
        if !deepest_checked && anc.exists() {
            deepest_checked = true;
            if let Ok(canon) = std::fs::canonicalize(anc) {
                for seg in path_segments_for_scan(&canon) {
                    if is_blocked_internal_segment(&seg) || is_windows_reserved_device_name(&seg) {
                        return Err(format!(
                            "unsafe storage_dir '{}': ancestor resolves through forbidden segment '{seg}'",
                            path.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Strictly confines a repo-controlled `.stele-context.toml` `storage_dir`
/// inside `project_root`: rejects outside/absolute paths, traversal, `.git` /
/// `.sigillum`, trailing dots/spaces, DOS devices, ADS, and any symlink or
/// NTFS junction along every segment from `project_root` to the target.
pub(crate) fn confine_config_storage_dir(
    project_root: &Path,
    raw: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Err(
            "invalid config storage_dir: must be a subdirectory inside project root".into(),
        );
    }
    if raw.ends_with(' ') || raw.ends_with('.') {
        return Err(format!(
            "unsafe config storage_dir '{raw}': trailing dot or space rejected"
        ));
    }
    validate_safe_file_path(Path::new(trimmed))?;
    for seg in trimmed.split(['/', '\\']) {
        if is_blocked_internal_segment(seg) {
            return Err(format!(
                "unsafe config storage_dir '{raw}': forbidden internal directory '{seg}'"
            ));
        }
        if has_trailing_dot_or_space(seg) {
            return Err(format!(
                "unsafe config storage_dir '{raw}': trailing dot or space in segment '{seg}'"
            ));
        }
    }
    let candidate = validate_path_within_root(project_root, trimmed)
        .map_err(|e| format!("unsafe config storage_dir: {e}"))?;
    if candidate == project_root {
        return Err("unsafe config storage_dir: cannot point directly at project root".to_string());
    }
    // Reject symlinks/junctions on EVERY segment between project_root and candidate.
    let rel = candidate
        .strip_prefix(project_root)
        .map_err(|_| format!("unsafe config storage_dir '{raw}': escapes project root"))?;
    let mut cur = project_root.to_path_buf();
    for comp in rel.components() {
        let seg = comp.as_os_str().to_string_lossy();
        if is_blocked_internal_segment(&seg) || has_trailing_dot_or_space(&seg) {
            return Err(format!(
                "unsafe config storage_dir '{raw}': forbidden segment '{seg}'"
            ));
        }
        cur.push(comp);
        if is_symlink_or_junction(&cur, None) {
            return Err(format!(
                "unsafe config storage_dir '{raw}': symlink or junction at '{}'",
                cur.display()
            ));
        }
    }
    Ok(candidate)
}
