//! 1-to-1 reference constant and enum bijection checker (`diff-constants`, Idea 1.6).
//!
//! Mechanically extracts constants, `#define` scalar macros, `const`/`static`/
//! `constexpr` declarations, and `enum` variants/discriminants from Rust and
//! C/C++ files (stripping comments first so commented-out constants never leak)
//! and compares reference vs target values to catch silent transcription drift.

use crate::contract::{ErrorBody, Response, EXIT_ERROR, EXIT_USAGE};
pub use crate::diff_constants_c::extract_c_cpp;
use crate::diff_constants_eval::{
    canonical_name, eval_value_with, extract_enums_generic, find_top_level_semicolon, is_ident,
    skip_rust_literal_at, EvalInt,
};
use crate::json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

/// One extracted constant or enum discriminant from a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstantEntry {
    pub name: String,
    pub raw_value: String,
    pub normalized: NormalizedValue,
    pub kind: &'static str,
    pub line: u32,
}

/// Comparable representation of a constant value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NormalizedValue {
    Int(i128),
    UInt(u128),
    Bool(bool),
    Text(String),
}

/// Complete bijection comparison between two files.
#[derive(Clone, Debug)]
pub struct DiffReport {
    pub status: &'static str,
    pub ref_path: String,
    pub target_path: String,
    pub matched_count: usize,
    pub missing_in_target: Vec<ConstantEntry>,
    pub extra_in_target: Vec<ConstantEntry>,
    pub value_mismatches: Vec<(ConstantEntry, ConstantEntry)>,
}

impl DiffReport {
    pub fn to_json(&self) -> Value {
        let missing = self
            .missing_in_target
            .iter()
            .map(|c| {
                Value::object(vec![
                    ("name", Value::string(&c.name)),
                    ("ref_value", Value::string(&c.raw_value)),
                    ("kind", Value::string(c.kind)),
                    ("line", Value::Int(c.line as i64)),
                ])
            })
            .collect();
        let extra = self
            .extra_in_target
            .iter()
            .map(|c| {
                Value::object(vec![
                    ("name", Value::string(&c.name)),
                    ("target_value", Value::string(&c.raw_value)),
                    ("kind", Value::string(c.kind)),
                    ("line", Value::Int(c.line as i64)),
                ])
            })
            .collect();
        let mismatches = self
            .value_mismatches
            .iter()
            .map(|(r, t)| {
                Value::object(vec![
                    ("name", Value::string(&r.name)),
                    ("target_name", Value::string(&t.name)),
                    ("ref_value", Value::string(&r.raw_value)),
                    ("target_value", Value::string(&t.raw_value)),
                    ("ref_line", Value::Int(r.line as i64)),
                    ("target_line", Value::Int(t.line as i64)),
                ])
            })
            .collect();
        Value::object(vec![
            ("status", Value::string(self.status)),
            ("ref_path", Value::string(&self.ref_path)),
            ("target_path", Value::string(&self.target_path)),
            ("matched_count", Value::Int(self.matched_count as i64)),
            ("missing_in_target", Value::Array(missing)),
            ("extra_in_target", Value::Array(extra)),
            ("value_mismatches", Value::Array(mismatches)),
        ])
    }
}

/// CLI entrypoint for `stele-context diff-constants --ref <path> --target <path> [--json]`.
pub fn cli(ref_path: Option<&Path>, target_path: Option<&Path>, human: bool) -> Response {
    let (Some(ref_p), Some(target_p)) = (ref_path, target_path) else {
        return Response::failure(
            "diff-constants",
            EXIT_USAGE,
            ErrorBody::new(
                "usage",
                "diff-constants requires both --ref <path> and --target <path>",
                "stele-context diff-constants --ref path/to/ref.h --target path/to/target.rs --json",
            ),
        );
    };
    let report = match compare_files(ref_p, target_p) {
        Ok(report) => report,
        Err(msg) => {
            return Response::failure(
                "diff-constants",
                EXIT_ERROR,
                ErrorBody::new(
                    "io_error",
                    msg,
                    "verify both --ref and --target files exist",
                ),
            );
        }
    };
    let code = if report.status == "match" {
        0
    } else {
        EXIT_ERROR
    };
    if human {
        let text = format!(
            "{}: matched={}, missing={}, extra={}, mismatches={}",
            report.status,
            report.matched_count,
            report.missing_in_target.len(),
            report.extra_in_target.len(),
            report.value_mismatches.len()
        );
        Response::text(code, &text)
    } else {
        Response::text(code, &crate::json::to_string(&report.to_json()))
    }
}

/// Read, extract, and compare constants/enums between `ref_path` and `target_path`.
pub fn compare_files(ref_path: &Path, target_path: &Path) -> Result<DiffReport, String> {
    crate::root::validate_safe_file_path(ref_path)
        .map_err(|e| format!("unsafe --ref '{}': {e}", ref_path.display()))?;
    crate::root::validate_safe_file_path(target_path)
        .map_err(|e| format!("unsafe --target '{}': {e}", target_path.display()))?;
    for (flag, path) in [("--ref", ref_path), ("--target", target_path)] {
        let meta =
            fs::metadata(path).map_err(|e| format!("read {flag} '{}': {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!(
                "read {flag} '{}': path is not a regular file",
                path.display()
            ));
        }
    }
    let ref_src = fs::read_to_string(ref_path)
        .map_err(|e| format!("read --ref '{}': {e}", ref_path.display()))?;
    let target_src = fs::read_to_string(target_path)
        .map_err(|e| format!("read --target '{}': {e}", target_path.display()))?;
    let ref_entries = extract_for_path(ref_path, &ref_src);
    let target_entries = extract_for_path(target_path, &target_src);
    Ok(compare_entries(
        &ref_path.display().to_string(),
        &target_path.display().to_string(),
        &ref_entries,
        &target_entries,
    ))
}

/// Extract constants and enums according to file extension (`.rs` vs C/C++).
pub fn extract_for_path(path: &Path, content: &str) -> Vec<ConstantEntry> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "rs" {
        extract_rust(content)
    } else {
        extract_c_cpp(content)
    }
}

/// Compare extracted reference and target constant tables.
pub fn compare_entries(
    ref_path: &str,
    target_path: &str,
    ref_entries: &[ConstantEntry],
    target_entries: &[ConstantEntry],
) -> DiffReport {
    let mut target_by_exact: BTreeMap<String, ConstantEntry> = BTreeMap::new();
    let mut target_by_norm: HashMap<String, Vec<String>> = HashMap::new();
    for entry in target_entries {
        target_by_exact.insert(entry.name.clone(), entry.clone());
        target_by_norm
            .entry(canonical_name(&entry.name))
            .or_default()
            .push(entry.name.clone());
    }

    let mut matched_target: HashMap<String, bool> = HashMap::new();
    let mut matched_count = 0usize;
    let mut missing_in_target = Vec::new();
    let mut value_mismatches = Vec::new();

    for r in ref_entries {
        let found = if let Some(t) = target_by_exact.get(&r.name) {
            Some(t.clone())
        } else {
            let norm = canonical_name(&r.name);
            target_by_norm.get(&norm).and_then(|names| {
                if names.len() == 1 {
                    target_by_exact.get(&names[0]).cloned()
                } else {
                    None
                }
            })
        };
        match found {
            Some(t) => {
                matched_target.insert(t.name.clone(), true);
                if r.normalized == t.normalized {
                    matched_count += 1;
                } else {
                    value_mismatches.push((r.clone(), t));
                }
            }
            None => missing_in_target.push(r.clone()),
        }
    }

    let extra_in_target: Vec<ConstantEntry> = target_entries
        .iter()
        .filter(|t| !matched_target.contains_key(&t.name))
        .cloned()
        .collect();

    let status = if missing_in_target.is_empty()
        && extra_in_target.is_empty()
        && value_mismatches.is_empty()
    {
        "match"
    } else {
        "drift"
    };

    DiffReport {
        status,
        ref_path: ref_path.to_string(),
        target_path: target_path.to_string(),
        matched_count,
        missing_in_target,
        extra_in_target,
        value_mismatches,
    }
}

/// Extract Rust `const`, `static`, and `enum` variants with discriminants.
pub fn extract_rust(content: &str) -> Vec<ConstantEntry> {
    let clean = crate::symbols::rust_precision::strip_comments_only(content);
    let mut out = Vec::new();
    let mut env: HashMap<String, EvalInt> = HashMap::new();

    // Pass 1: const & static item declarations (`[pub...] const/static [mut] NAME: TYPE = EXPR;`),
    // using literal-aware scanning so `;` inside `";"` or multi-line `r#"..."#` never splits
    // statements or leaks fake items from inside raw string bodies.
    let chars: Vec<(usize, char)> = clean.char_indices().collect();
    let mut line_starts: Vec<(usize, u32)> = vec![(0, 1)];
    let mut line_no = 1u32;
    let mut idx = 0usize;
    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        if ch == '\n' {
            line_no += 1;
            let next_byte = chars.get(idx + 1).map(|(b, _)| *b).unwrap_or(clean.len());
            line_starts.push((next_byte, line_no));
            idx += 1;
            continue;
        }
        if let Some((next_idx, nl)) = skip_rust_literal_at(&chars, idx) {
            line_no += nl;
            idx = next_idx;
            continue;
        }
        // Only match item headers at the start of a line (after leading indentation).
        let at_line_start = line_starts
            .last()
            .is_some_and(|&(ls, _)| clean[ls..byte_pos].bytes().all(|b| b.is_ascii_whitespace()));
        if at_line_start {
            let line_end = clean[byte_pos..]
                .find('\n')
                .map(|off| byte_pos + off)
                .unwrap_or(clean.len());
            let head = clean[byte_pos..line_end].trim();
            if let Some((kind, _)) = strip_rust_const_prefix(head) {
                let start_line = line_no;
                let stmt_end_byte = find_top_level_semicolon(&clean, &chars, idx);
                let raw_stmt = &clean[byte_pos..stmt_end_byte];
                if let Some((_, rest)) = strip_rust_const_prefix(raw_stmt.trim_start()) {
                    if let Some((lhs, rhs_all)) = rest.split_once('=') {
                        let name = lhs.split(':').next().unwrap_or("").trim();
                        let rhs = rhs_all.trim();
                        if is_ident(name) && name != "_" && !rhs.is_empty() {
                            let norm = eval_value_with(rhs, &env, false);
                            match norm {
                                NormalizedValue::Int(v) => {
                                    env.insert(name.to_string(), EvalInt::Signed(v));
                                }
                                NormalizedValue::UInt(v) => {
                                    env.insert(name.to_string(), EvalInt::Unsigned(v));
                                }
                                _ => {}
                            }
                            out.push(ConstantEntry {
                                name: name.to_string(),
                                raw_value: rhs.to_string(),
                                normalized: norm,
                                kind,
                                line: start_line,
                            });
                        }
                    }
                }
                while idx < chars.len() && chars[idx].0 <= stmt_end_byte {
                    if chars[idx].1 == '\n' {
                        line_no += 1;
                        let next_byte = chars.get(idx + 1).map(|(b, _)| *b).unwrap_or(clean.len());
                        line_starts.push((next_byte, line_no));
                    }
                    idx += 1;
                }
                continue;
            }
        }
        idx += 1;
    }

    // Pass 2: enum variants with explicit or auto-incrementing discriminants.
    extract_enums_generic(&clean, false, &mut env, &mut out);
    out.sort_by_key(|c| (c.line, c.name.clone()));
    out
}

fn strip_rust_const_prefix(line: &str) -> Option<(&'static str, &str)> {
    let mut rest = line;
    if let Some(after_pub) = rest.strip_prefix("pub") {
        let after_pub = after_pub.trim_start();
        if let Some(after_paren) = after_pub.strip_prefix('(') {
            let close = after_paren.find(')')?;
            rest = after_paren[close + 1..].trim_start();
        } else if rest.len() > 3 && rest.as_bytes()[3].is_ascii_whitespace() {
            rest = after_pub;
        }
    }
    if let Some(r) = rest.strip_prefix("const ") {
        let r = r.trim_start();
        if r.starts_with("fn ") || r.starts_with("unsafe ") {
            return None;
        }
        return Some(("const", r));
    }
    if let Some(r) = rest.strip_prefix("static ") {
        let r = r.trim_start();
        let r = r.strip_prefix("mut ").map(str::trim_start).unwrap_or(r);
        return Some(("static", r));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_c_header_against_rust_port_and_catches_drift() {
        let c_hdr = r#"
#ifndef PROTO_H
#define PROTO_H
// #define COMMENTED_OUT 999
#define MAX_FRAME_LEN 65536
#define FLAG_MASK (1 << 4)
#define ERR_TIMEOUT 0x04u
enum StatusCode {
    STATUS_OK = 0,
    STATUS_BUSY,
    STATUS_FAIL = 5
};
#endif
"#;
        let rs_match = r#"
pub const MAX_FRAME_LEN: usize = 65_536;
pub const FLAG_MASK: u32 = 16;
pub const ERR_TIMEOUT: u8 = 4;
pub enum StatusCode {
    StatusOk = 0,
    StatusBusy,
    StatusFail = 5,
}
"#;
        let r1 = compare_entries(
            "proto.h",
            "proto.rs",
            &extract_c_cpp(c_hdr),
            &extract_rust(rs_match),
        );
        assert_eq!(r1.status, "match", "{r1:?}");
        assert_eq!(r1.matched_count, 6);
        assert!(r1.missing_in_target.is_empty());
        assert!(r1.extra_in_target.is_empty());
        assert!(r1.value_mismatches.is_empty());

        let rs_drift = r#"
pub const MAX_FRAME_LEN: usize = 65_535;
pub const FLAG_MASK: u32 = 16;
pub enum StatusCode {
    StatusOk = 0,
    StatusBusy,
    StatusFail = 5,
    StatusExtra = 9,
}
"#;
        let r2 = compare_entries(
            "proto.h",
            "proto.rs",
            &extract_c_cpp(c_hdr),
            &extract_rust(rs_drift),
        );
        assert_eq!(r2.status, "drift");
        assert_eq!(r2.value_mismatches.len(), 1);
        assert_eq!(r2.value_mismatches[0].0.name, "MAX_FRAME_LEN");
        assert_eq!(r2.missing_in_target.len(), 1);
        assert_eq!(r2.missing_in_target[0].name, "ERR_TIMEOUT");
        assert_eq!(r2.extra_in_target.len(), 1);
        assert_eq!(r2.extra_in_target[0].name, "StatusExtra");
    }
}
