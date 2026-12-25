//! Dynamic multi-repo routing (`RootPool`), `$HOME` refusal helpers,
//! Velum compact-by-default shaping, and non-error `"indexing"` replies for MCP.
//!
//! First-principles design:
//! - One long-lived `serve-mcp` process may be invoked from `$HOME` (e.g. AGY
//!   workspace[0]) while serving calls across multiple git repositories and
//!   worktrees via per-call `project_root`.
//! - `RootPool` validates every requested `project_root` via `crate::root::resolve_project_root`
//!   (hard-refusing `$HOME` and filesystem roots unless `allow_home_root: true`)
//!   and caches each repo's `Engine`, `Jobs`, and `Overlays` keyed by canonical
//!   root path so warm queries never re-parse unchanged snapshots.
//! - `shape_compact_value` enforces the `<= 3584` B default response ceiling via
//!   `velum::compact::shape_json_object` when `verbose: false` and `full: false`.

use crate::engine::Engine;
use crate::json::Value;
use crate::velum::compact::{shape_json_object, CompactConfig};
use crate::velum::health::{indexing_progress_json, HealthState};
use crate::velum::json::JsonValue;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Default compact MCP response ceiling (3.5 KiB, strictly inside `<= 2–4 KB`).
pub(crate) const COMPACT_MAX_BYTES: usize = 3584;

/// Default synchronous wait budget for read MCP calls (`5000 ms`, Bug 2).
pub(crate) const DEFAULT_WAIT_MS: u64 = 5000;

/// Maximum per-line byte ceiling for stdio MCP JSON-RPC frames (4 MiB).
pub(crate) const MAX_MCP_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum prefix bytes kept when draining an oversized MCP line so a primitive
/// top-level `"id"` can still be echoed in the `-32600` error reply (`C2-CB-1`).
const MAX_ID_PREFIX_BYTES: usize = 8 * 1024;

/// Outcome of reading one newline-delimited MCP frame with a hard byte cap.
pub(crate) enum LineRead {
    Eof,
    Line,
    TooLarge(Option<Value>),
}

/// Returns `true` when `v` is a valid JSON-RPC 2.0 §4.1 `id` value (string,
/// finite number, or null — never an object, array, or boolean).
pub(crate) fn is_valid_jsonrpc_id(v: &Value) -> bool {
    match v {
        Value::Null | Value::Int(_) | Value::String(_) => true,
        Value::Float(f) => f.is_finite(),
        Value::Bool(_) | Value::Array(_) | Value::Object(_) => false,
    }
}

/// Extract a primitive top-level `"id"` (string or finite number, NEVER an
/// object/array/bool/null) from a truncated JSON-RPC prefix without recursion.
pub(crate) fn extract_top_level_primitive_id(raw: &[u8]) -> Option<Value> {
    let b = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let skip_ws = |i: &mut usize| {
        while matches!(b.get(*i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            *i += 1;
        }
    };
    let scan_str = |mut i: usize| -> Option<usize> {
        if b.get(i) != Some(&b'"') {
            return None;
        }
        i += 1;
        while i < b.len() {
            match b[i] {
                b'"' => return Some(i + 1),
                b'\\' => i += 2,
                _ => i += 1,
            }
        }
        None
    };

    let mut i = 0usize;
    skip_ws(&mut i);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    loop {
        skip_ws(&mut i);
        if b.get(i) != Some(&b'"') {
            return None;
        }
        let key_end = scan_str(i)?;
        let key_raw = &b[i..key_end];
        let is_id_key = key_raw == b"\"id\""
            || (key_raw.len() <= 64
                && key_raw.contains(&b'\\')
                && std::str::from_utf8(key_raw)
                    .ok()
                    .and_then(|s| crate::json::parse(s).ok())
                    .is_some_and(|v| matches!(v, Value::String(ref k) if k == "id")));
        i = key_end;
        skip_ws(&mut i);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        skip_ws(&mut i);
        let first = *b.get(i)?;
        if is_id_key {
            if first == b'"' {
                let end = scan_str(i)?;
                let mut after = end;
                skip_ws(&mut after);
                if after < b.len() && !matches!(b[after], b',' | b'}') {
                    return None;
                }
                let s = std::str::from_utf8(&b[i..end]).ok()?;
                let val = crate::json::parse(s).ok()?;
                return matches!(val, Value::String(_)).then_some(val);
            }
            if first == b'-' || first.is_ascii_digit() {
                let start = i;
                while i < b.len()
                    && (b[i].is_ascii_digit() || matches!(b[i], b'-' | b'+' | b'.' | b'e' | b'E'))
                {
                    i += 1;
                }
                // Require an explicit delimiter inside the prefix so a number
                // cut off mid-digit at MAX_ID_PREFIX_BYTES is never echoed.
                if i >= b.len() || !matches!(b[i], b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}') {
                    return None;
                }
                let s = std::str::from_utf8(&b[start..i]).ok()?;
                let val = crate::json::parse(s).ok()?;
                return match val {
                    Value::Int(_) => Some(val),
                    Value::Float(f) if f.is_finite() => Some(val),
                    _ => None,
                };
            }
            return None;
        }
        let mut depth = 0usize;
        loop {
            match *b.get(i)? {
                b'"' => i = scan_str(i)?,
                b'{' | b'[' => {
                    depth += 1;
                    i += 1;
                }
                b'}' | b']' if depth > 0 => {
                    depth -= 1;
                    i += 1;
                }
                b',' | b'}' if depth == 0 => break,
                b']' if depth == 0 => return None,
                _ => i += 1,
            }
        }
        if b[i] == b'}' {
            return None;
        }
        i += 1;
    }
}

/// Reads a single newline-delimited frame into `buf` without exceeding `max_bytes`.
/// When a line exceeds `max_bytes`, preserves only the first `MAX_ID_PREFIX_BYTES`
/// prefix to recover a primitive top-level `"id"` and drains the remainder in
/// constant memory so the stream stays synchronized.
pub(crate) fn read_bounded_line<R: std::io::BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<LineRead> {
    buf.clear();
    let mut overflowed = false;
    let mut prefix: Vec<u8> = Vec::new();
    loop {
        let avail = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if avail.is_empty() {
            return Ok(if overflowed {
                LineRead::TooLarge(extract_top_level_primitive_id(&prefix))
            } else if buf.is_empty() {
                LineRead::Eof
            } else {
                LineRead::Line
            });
        }
        let nl = avail.iter().position(|&b| b == b'\n');
        let take = match nl {
            Some(pos) => pos + 1,
            None => avail.len(),
        };
        let content_len = nl.unwrap_or(take);
        if !overflowed {
            if buf.len().saturating_add(content_len) <= max_bytes {
                buf.extend_from_slice(&avail[..take]);
            } else {
                overflowed = true;
                let keep_from_buf = buf.len().min(MAX_ID_PREFIX_BYTES);
                prefix.extend_from_slice(&buf[..keep_from_buf]);
                if prefix.len() < MAX_ID_PREFIX_BYTES {
                    let need = (MAX_ID_PREFIX_BYTES - prefix.len()).min(content_len);
                    prefix.extend_from_slice(&avail[..need]);
                }
                buf.clear();
                if buf.capacity() > 64 * 1024 {
                    buf.shrink_to(64 * 1024);
                }
            }
        } else if prefix.len() < MAX_ID_PREFIX_BYTES {
            let need = (MAX_ID_PREFIX_BYTES - prefix.len()).min(content_len);
            prefix.extend_from_slice(&avail[..need]);
        }
        reader.consume(take);
        if nl.is_some() {
            return Ok(if overflowed {
                LineRead::TooLarge(extract_top_level_primitive_id(&prefix))
            } else {
                LineRead::Line
            });
        }
    }
}

/// Cached per-repository runtime state for dynamic `project_root` routing.
pub(crate) struct ProjectSlot {
    pub root: PathBuf,
    pub engine: Option<Engine>,
    pub jobs: super::jobs::Jobs,
    pub overlays: crate::engine::overlay::Overlays,
    pub registered: bool,
}

impl ProjectSlot {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            engine: None,
            jobs: super::jobs::Jobs::new(),
            overlays: crate::engine::overlay::Overlays::new(),
            registered: false,
        }
    }
}

/// Pool of warm per-repository slots keyed by canonical project root.
#[derive(Default)]
pub(crate) struct RootPool {
    slots: HashMap<PathBuf, ProjectSlot>,
}

impl RootPool {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn slot_mut(&mut self, root: &Path) -> &mut ProjectSlot {
        let key = crate::root::resolved(root);
        self.slots
            .entry(key.clone())
            .or_insert_with(|| ProjectSlot::new(key))
    }

    /// Graceful shutdown of any background indexing jobs across all active repos.
    pub(crate) fn shutdown(&mut self) {
        for slot in self.slots.values_mut() {
            slot.jobs.shutdown();
        }
    }
}

impl Drop for RootPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Extract optional per-call `wait_ms` from tool arguments, falling back to
/// `jobs.first_wait` (which defaults to `5000 ms` unless `STELE_FIRST_INDEX_WAIT_SECONDS`
/// is explicitly set).
pub(crate) fn call_wait_duration(args: &Value, default_wait: Duration) -> Duration {
    let raw = match super::field(args, "wait_ms") {
        Some(Value::Int(n)) if *n >= 0 => Some(*n as u64),
        Some(Value::Float(f)) if *f >= 0.0 => Some(*f as u64),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    };
    match raw {
        Some(ms) => Duration::from_millis(ms.min(6 * 3600 * 1000)),
        None => default_wait,
    }
}

/// Resolve and validate the target directory for an MCP tool call.
///
/// Hard-refuses `$HOME` and filesystem roots unless `allow_home_root: true` is
/// explicitly passed in `args`. Explicitly supplied empty/whitespace or
/// non-string `project_root` values fail closed instead of falling back to
/// `startup_cwd`.
pub(crate) fn resolve_call_root(
    args: &Value,
    startup_cwd: &Path,
) -> Result<(PathBuf, bool), String> {
    let allow_home = super::flag(args, "allow_home_root");
    let explicit = match super::field(args, "project_root") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("project_root must be a non-empty path string".to_string());
            }
            Some(trimmed.to_string())
        }
        Some(_) => return Err("project_root must be a string path".to_string()),
    };
    let root = crate::root::resolve_project_root(
        explicit.as_deref().map(Path::new),
        startup_cwd,
        allow_home,
    )?;
    Ok((root, explicit.is_some()))
}

/// Build a structured **non-error** (`isError: false`, NO `"error"` field)
/// JSON envelope for cold-start or in-progress indexing (Field Review P0 Bug 2).
pub(crate) fn indexing_envelope(
    tool: &str,
    job_id: &str,
    progress_line: &str,
    hints: &super::hints::Hints,
    extra: Vec<(&str, Value)>,
) -> Value {
    let base = indexing_progress_json("stele", job_id, progress_line);
    let mut val = from_velum_json(base);
    let about = progress_line
        .split_once("about ")
        .and_then(|(_, rest)| rest.strip_suffix(" left"))
        .unwrap_or("a few seconds");
    let tool_name = hints.name(tool);
    if let Value::Object(pairs) = &mut val {
        pairs.push((
            "message".to_string(),
            Value::string(format!(
                "started: about {about}; ask again with {tool_name} (job {job_id}: {progress_line})."
            )),
        ));
        pairs.push((
            "next".to_string(),
            Value::string(format!(
                "{} job_id=\"{job_id}\" waits until it ends (call it once); then call {tool_name} again.",
                hints.name("job_status"),
            )),
        ));
        for (k, v) in extra {
            pairs.push((k.to_string(), v));
        }
    }
    val
}

/// Build a safe, non-crashing diagnostic `doctor` response when the server is
/// rooted in `$HOME` or a filesystem root without `project_root` / `allow_home_root`.
pub(crate) fn refused_home_doctor(reason: &str) -> Value {
    Value::object(vec![
        ("version", Value::string(crate::VERSION)),
        ("ready", Value::Bool(false)),
        ("state", Value::string("error")),
        ("health", Value::string(HealthState::Error.as_str())),
        ("summary", Value::string(reason)),
        (
            "fix",
            Value::string("Pass project_root=\"<path-to-git-repo>\" (or allow_home_root: true)."),
        ),
    ])
}

/// Enforce the compact-by-default byte budget (`<= COMPACT_MAX_BYTES`) via
/// `velum::compact::shape_json_object` unless `verbose: true` or `full: true`
/// is requested.
pub(crate) fn shape_compact_value(tool: &str, args: &Value, value: Value) -> Value {
    if super::compact::wants_full(args) {
        return value;
    }
    // `get_context` explicitly streams cached file chunks and manages its own token cap.
    if tool == "get_context" {
        return value;
    }
    let serialized_len = crate::json::to_string(&value).len();
    if serialized_len <= COMPACT_MAX_BYTES {
        return value;
    }
    let cfg = CompactConfig::compact(COMPACT_MAX_BYTES)
        .with_hint("Pass verbose: true (or full: true) for full output.");
    let shaped = shape_json_object(to_velum_json(&value), &cfg);
    from_velum_json(shaped.value)
}

/// Convert Stele's internal `crate::json::Value` to `velum::json::JsonValue`.
pub(crate) fn to_velum_json(value: &Value) -> JsonValue {
    match value {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Int(n) => JsonValue::Int(*n),
        Value::Float(f) => JsonValue::Float(*f),
        Value::String(s) => JsonValue::Str(s.clone()),
        Value::Array(items) => JsonValue::Array(items.iter().map(to_velum_json).collect()),
        Value::Object(pairs) => JsonValue::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.clone(), to_velum_json(v)))
                .collect(),
        ),
    }
}

/// Convert `velum::json::JsonValue` back to Stele's `crate::json::Value`.
pub(crate) fn from_velum_json(value: JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(b),
        JsonValue::Int(n) => Value::Int(n),
        JsonValue::Float(f) => Value::Float(f),
        JsonValue::Str(s) => Value::String(s),
        JsonValue::Array(items) => Value::Array(items.into_iter().map(from_velum_json).collect()),
        JsonValue::Object(pairs) => Value::Object(
            pairs
                .into_iter()
                .map(|(k, v)| (k, from_velum_json(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_shaper_clips_large_payload_and_respects_verbose() {
        let items: Vec<Value> = (0..120)
            .map(|i| {
                Value::object(vec![
                    ("document_path", Value::string(format!("src/mod_{i:03}.rs"))),
                    ("line_number", Value::Int(i + 1)),
                    (
                        "line",
                        Value::string(format!("pub fn generated_symbol_{i:03}() -> u32 {{ {i} }}")),
                    ),
                ])
            })
            .collect();
        let big = Value::object(vec![
            ("symbol", Value::string("generated_symbol")),
            ("references", Value::Array(items)),
            ("total", Value::Int(120)),
        ]);

        let compact = shape_compact_value("find_references", &Value::object(vec![]), big.clone());
        let compact_str = crate::json::to_string(&compact);
        assert!(
            compact_str.len() <= COMPACT_MAX_BYTES,
            "compact payload was {} bytes",
            compact_str.len()
        );
        assert!(
            compact_str.contains("\"truncated_count\":"),
            "{compact_str}"
        );
        assert!(compact_str.contains("\"verbose_hint\":"), "{compact_str}");

        let verbose = shape_compact_value(
            "find_references",
            &Value::object(vec![("verbose", Value::Bool(true))]),
            big.clone(),
        );
        assert_eq!(
            crate::json::to_string(&verbose).len(),
            crate::json::to_string(&big).len()
        );
    }

    #[test]
    fn resolve_call_root_refuses_home_unless_overridden() {
        let home = PathBuf::from(if cfg!(windows) {
            r"C:\Users\miko5"
        } else {
            "/home/miko5"
        });
        let err = resolve_call_root(&Value::object(vec![]), &home).unwrap_err();
        assert!(err.contains("refusing home directory"), "{err}");

        let ok = resolve_call_root(
            &Value::object(vec![("allow_home_root", Value::Bool(true))]),
            &home,
        );
        assert!(ok.is_ok(), "{ok:?}");
    }
}
