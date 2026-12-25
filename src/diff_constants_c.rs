//! C/C++ constant, macro, and raw-string-aware extractor for `crate::diff_constants`.

use crate::diff_constants::{ConstantEntry, NormalizedValue};
use crate::diff_constants_eval::{eval_value_with, extract_enums_generic, is_ident, EvalInt};
use std::collections::HashMap;

/// Blank C/C++ comments (`//`, `/* ... */`) and the interior of C++ raw string
/// literals (`R"delim(...)delim"`, with optional `u8`/`u`/`U`/`L` prefix) while
/// preserving every `\n` so line numbers stay exact and neither comments nor
/// multi-line raw strings can leak fake `#define`/`const`/`enum` entries.
pub(crate) fn strip_cpp_comments_and_raw_strings(content: &str) -> String {
    let chars: Vec<char> = content.chars().collect();
    let mut out = chars.clone();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if let Some((body_start, end)) = match_cpp_raw_string(&chars, i) {
            for slot in &mut out[body_start..end] {
                if *slot != '\n' {
                    *slot = ' ';
                }
            }
            i = end;
            continue;
        }
        if let Some(end) = crate::symbols::rust_cfg::skip_char_literal(&chars, i) {
            i = end;
            continue;
        }
        if ch == '"' {
            let mut at = i + 1;
            while at < chars.len() && chars[at] != '"' {
                if chars[at] == '\\' {
                    at += 1;
                }
                at += 1;
            }
            i = (at + 1).min(chars.len());
            continue;
        }
        if ch == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                out[i] = ' ';
                i += 1;
            }
            continue;
        }
        if ch == '/' && next == Some('*') {
            out[i] = ' ';
            out[i + 1] = ' ';
            i += 2;
            while i < chars.len() {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    out[i] = ' ';
                    out[i + 1] = ' ';
                    i += 2;
                    break;
                }
                if out[i] != '\n' {
                    out[i] = ' ';
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// Detect a C++ raw string literal starting at `i` (`R"d(...)d"`, `u8R"d(...)d"`,
/// `uR"d(...)d"`, `UR"d(...)d"`, `LR"d(...)d"`). Returns `(start_idx, end_idx)`
/// covering the full literal so the caller can blank it while preserving newlines.
fn match_cpp_raw_string(chars: &[char], i: usize) -> Option<(usize, usize)> {
    let prev_ident = i
        .checked_sub(1)
        .is_some_and(|p| chars[p].is_alphanumeric() || chars[p] == '_');
    if prev_ident {
        return None;
    }
    let r_pos = match chars[i] {
        'R' => i,
        'u' if chars.get(i + 1) == Some(&'8') && chars.get(i + 2) == Some(&'R') => i + 2,
        'u' | 'U' | 'L' if chars.get(i + 1) == Some(&'R') => i + 1,
        _ => return None,
    };
    if chars.get(r_pos + 1) != Some(&'"') {
        return None;
    }
    // Delimiter: up to 16 chars before `(` (no whitespace, `(`, `)`, `\`).
    let delim_start = r_pos + 2;
    let mut open_paren = delim_start;
    while open_paren < chars.len() && open_paren - delim_start <= 16 {
        let c = chars[open_paren];
        if c == '(' {
            break;
        }
        if c.is_whitespace() || c == ')' || c == '\\' {
            return None;
        }
        open_paren += 1;
    }
    if chars.get(open_paren) != Some(&'(') {
        return None;
    }
    let delim = &chars[delim_start..open_paren];
    let mut cur = open_paren + 1;
    while cur < chars.len() {
        if chars[cur] == ')'
            && cur + 1 + delim.len() < chars.len()
            && &chars[cur + 1..cur + 1 + delim.len()] == delim
            && chars[cur + 1 + delim.len()] == '"'
        {
            return Some((i, cur + 2 + delim.len()));
        }
        cur += 1;
    }
    Some((i, chars.len()))
}

/// Extract C/C++ `#define` object-like macros, `const`/`constexpr` scalar
/// variables, and `enum` / `enum class` discriminants.
pub fn extract_c_cpp(content: &str) -> Vec<ConstantEntry> {
    let clean = strip_cpp_comments_and_raw_strings(content);
    let mut out = Vec::new();
    let mut env: HashMap<String, EvalInt> = HashMap::new();
    let lines: Vec<&str> = clean.split('\n').collect();
    let mut i = 0usize;

    while i < lines.len() {
        let line_no = i as u32 + 1;
        let trimmed = lines[i].trim();
        if let Some(after_hash) = trimmed.strip_prefix('#') {
            let directive = after_hash.trim_start();
            if let Some(rest) = directive.strip_prefix("define") {
                if rest.starts_with(char::is_whitespace) {
                    let mut full = rest.trim_start().to_string();
                    while full.ends_with('\\') && i + 1 < lines.len() {
                        full.pop();
                        i += 1;
                        full.push(' ');
                        full.push_str(lines[i].trim());
                    }
                    parse_c_define(&full, line_no, &mut env, &mut out);
                }
            }
            i += 1;
            continue;
        }
        if let Some((name, rhs)) = parse_c_const_decl(trimmed) {
            let norm = eval_value_with(rhs, &env, true);
            record_env(&mut env, name, &norm);
            out.push(ConstantEntry {
                name: name.to_string(),
                raw_value: rhs.to_string(),
                normalized: norm,
                kind: "const",
                line: line_no,
            });
        }
        i += 1;
    }

    extract_enums_generic(&clean, true, &mut env, &mut out);
    out.sort_by_key(|c| (c.line, c.name.clone()));
    out
}

fn record_env(env: &mut HashMap<String, EvalInt>, name: &str, norm: &NormalizedValue) {
    match norm {
        NormalizedValue::Int(v) => {
            env.insert(name.to_string(), EvalInt::Signed(*v));
        }
        NormalizedValue::UInt(v) => {
            env.insert(name.to_string(), EvalInt::Unsigned(*v));
        }
        _ => {}
    }
}

fn parse_c_define(
    rest: &str,
    line: u32,
    env: &mut HashMap<String, EvalInt>,
    out: &mut Vec<ConstantEntry>,
) {
    let bytes = rest.as_bytes();
    let mut end = 0usize;
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    if end == 0 || bytes.get(end) == Some(&b'(') {
        return;
    }
    let name = &rest[..end];
    let val = rest[end..].trim();
    if val.is_empty() || !is_ident(name) {
        return;
    }
    let norm = eval_value_with(val, env, true);
    record_env(env, name, &norm);
    out.push(ConstantEntry {
        name: name.to_string(),
        raw_value: val.to_string(),
        normalized: norm,
        kind: "macro",
        line,
    });
}

fn parse_c_const_decl(line: &str) -> Option<(&str, &str)> {
    if !line.ends_with(';') {
        return None;
    }
    let has_const = line
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|w| matches!(w, "const" | "constexpr"));
    if !has_const {
        return None;
    }
    let (lhs, rhs_all) = line.split_once('=')?;
    if lhs.contains('(') {
        return None;
    }
    let rhs = rhs_all.trim().trim_end_matches(';').trim();
    let name = lhs.split_whitespace().last()?.trim_start_matches('*');
    if !is_ident(name) || rhs.is_empty() {
        return None;
    }
    Some((name, rhs))
}
